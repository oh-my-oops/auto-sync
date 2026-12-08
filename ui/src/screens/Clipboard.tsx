import { useMemo, useState } from "react";
import { Check, ClipboardList, Copy, Eye, Laptop, Link, Monitor, Search, Send, Smartphone, Terminal, Trash2, TriangleAlert, Type } from "lucide-react";
import { api, errorText, type ClipItem, type Platform } from "../api";
import { Modal } from "../components/PairDialog";
import { Empty, PageHeader, useApp } from "../components/ui";
import { formatAgo, formatBytes } from "../lib/format";
import { dismissWarning } from "../lib/state";

type Filter = "all" | "text" | "image" | "link";
const FILTERS: { id: Filter; label: string }[] = [
  { id: "all", label: "Tất cả" },
  { id: "text", label: "Text" },
  { id: "image", label: "Ảnh" },
  { id: "link", label: "Link" },
];

const isLink = (c: ClipItem) => c.content.kind === "text" && /^https?:\/\/\S+$/i.test(c.content.text.trim());

/** Bytes of a base64 string without decoding it. */
const b64Size = (s: string) => Math.floor((s.length * 3) / 4) - (s.endsWith("==") ? 2 : s.endsWith("=") ? 1 : 0);

function PlatformIcon({ platform }: { platform: Platform }) {
  const Icon = platform === "macos" ? Laptop : platform === "linux" ? Terminal : platform === "android" ? Smartphone : Monitor;
  return <Icon size={14} />;
}

export function Clipboard() {
  const { state, setState, refresh, warn } = useApp();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [busy, setBusy] = useState(false);
  const [preview, setPreview] = useState<ClipItem | null>(null);

  const items = useMemo(() => {
    const q = query.trim().toLowerCase();
    return state.history.filter((c) => {
      if (filter === "text" && (c.content.kind !== "text" || isLink(c))) return false;
      if (filter === "image" && c.content.kind !== "image") return false;
      if (filter === "link" && !isLink(c)) return false;
      if (q && (c.content.kind !== "text" || !c.content.text.toLowerCase().includes(q))) return false;
      return true;
    });
  }, [state.history, query, filter]);

  const current = state.history[0]?.id;
  const clipWarning = [...state.warnings].reverse().find((w) => w.code === "clip_too_large" || w.code === "clipboard_error");

  const origin = (id: string) => {
    if (id === state.me?.device_id) return { name: "Máy này", platform: state.me.platform };
    const p = state.peers.find((x) => x.device_id === id);
    return p ? { name: p.name, platform: p.platform } : { name: "Máy khác", platform: "unknown" as const };
  };

  const run = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      warn(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const clear = () => {
    if (!window.confirm("Xóa toàn bộ lịch sử clipboard trên máy này?")) return;
    void run(async () => {
      await api.clearHistory();
      await refresh();
    });
  };

  const enableSync = () => {
    if (!state.config) return;
    void run(() => api.setConfig({ ...state.config!, clipboard_sync: true }));
  };

  return (
    <>
      <PageHeader title="Lịch sử clipboard" sub={"Lưu " + (state.config?.history_limit ?? 200) + " mục gần nhất · bấm để copy lại"}>
        <button className="btn" disabled={busy} onClick={() => void run(() => api.sendClipboardNow())}>
          <Send size={18} />
          Gửi clipboard
        </button>
        <button className="btn ghost danger" disabled={busy || state.history.length === 0} onClick={clear}>
          <Trash2 size={18} />
          Xóa lịch sử
        </button>
      </PageHeader>

      <div className="toolbar">
        <label className="input grow row" style={{ gap: 8 }}>
          <Search size={14} className="muted" />
          <input
            className="grow"
            style={{ background: "none", border: 0, outline: "none", color: "inherit", font: "inherit" }}
            placeholder="Tìm trong lịch sử…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            aria-label="Tìm trong lịch sử"
          />
        </label>
        <div className="seg" role="tablist">
          {FILTERS.map((f) => (
            <button key={f.id} role="tab" aria-selected={filter === f.id} className={filter === f.id ? "on" : ""} onClick={() => setFilter(f.id)}>
              {f.label}
            </button>
          ))}
        </div>
      </div>

      {state.config && !state.config.clipboard_sync && (
        <div className="banner" role="status">
          <TriangleAlert size={18} />
          <div className="grow">
            <b style={{ color: "#fde68a" }}>Đồng bộ clipboard đang tắt</b> — copy trên máy này sẽ không gửi sang máy khác.
          </div>
          <button className="btn" disabled={busy} onClick={enableSync}>
            Bật
          </button>
        </div>
      )}
      {clipWarning && (
        <div className="banner" role="status">
          <TriangleAlert size={18} />
          <div className="grow">{clipWarning.message}</div>
          <button className="btn" onClick={() => setState((s) => dismissWarning(s, clipWarning.id))}>
            Đã hiểu
          </button>
        </div>
      )}

      {items.length === 0 ? (
        <Empty icon={<ClipboardList size={28} />} title={state.history.length === 0 ? "Chưa có gì trong lịch sử" : "Không có mục nào khớp"}>
          {state.history.length === 0 && "Copy text hoặc ảnh trên một máy đã ghép đôi, nó sẽ hiện ở đây."}
        </Empty>
      ) : (
        <div className="clist">
          {items.map((c) => {
            const o = origin(c.origin);
            const cur = c.id === current;
            return (
              <div
                key={c.id}
                className={"citem" + (cur ? " cur" : "")}
                role="button"
                tabIndex={0}
                title="Bấm để copy lại"
                onClick={() => void run(() => api.copyFromHistory(c.id))}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    void run(() => api.copyFromHistory(c.id));
                  }
                }}
              >
                {c.content.kind === "image" ? (
                  <img className="cthumb" alt="" src={"data:image/png;base64," + c.content.png} />
                ) : (
                  <div className="ctype" style={isLink(c) ? { color: "var(--lan)" } : undefined}>
                    {isLink(c) ? <Link size={18} /> : <Type size={18} />}
                  </div>
                )}
                <div className="grow">
                  {c.content.kind === "image" ? (
                    <div className="trunc">
                      Ảnh{" "}
                      <span className="muted num">
                        {c.content.width} × {c.content.height} · {formatBytes(b64Size(c.content.png))}
                      </span>
                    </div>
                  ) : (
                    <div className="trunc selectable" style={isLink(c) ? { color: "#7dd3fc" } : undefined}>
                      {c.content.text}
                    </div>
                  )}
                  <div className="cmeta">
                    <PlatformIcon platform={o.platform} />
                    <span className="trunc">{o.name}</span>
                    <span className="sep" />
                    <span>{formatAgo(c.created_at)}</span>
                  </div>
                </div>
                {cur ? (
                  <span className="chip c-on">
                    <Check size={12} strokeWidth={2.2} />
                    Đang trong clipboard
                  </span>
                ) : (
                  <span className="btn hover-act">
                    <Copy size={18} />
                    Copy
                  </span>
                )}
                <button
                  className="btn ghost icon"
                  aria-label="Xem"
                  title="Xem"
                  onClick={(e) => {
                    e.stopPropagation();
                    setPreview(c);
                  }}
                  onKeyDown={(e) => e.stopPropagation()}
                >
                  <Eye size={18} />
                </button>
              </div>
            );
          })}
        </div>
      )}

      {preview && (
        <Modal label="Xem mục clipboard" onClose={() => setPreview(null)}>
          {preview.content.kind === "image" ? (
            <img className="cpreview" alt="Ảnh trong clipboard" src={"data:image/png;base64," + preview.content.png} />
          ) : (
            <div className="cpreview selectable">{preview.content.text}</div>
          )}
          <div className="cmeta">
            <PlatformIcon platform={origin(preview.origin).platform} />
            <span className="trunc">{origin(preview.origin).name}</span>
            <span className="sep" />
            <span>{formatAgo(preview.created_at)}</span>
          </div>
          <div className="act">
            <button className="btn" onClick={() => setPreview(null)}>
              Đóng
            </button>
            <button
              className="btn primary"
              disabled={busy}
              onClick={() => {
                const id = preview.id;
                setPreview(null);
                void run(() => api.copyFromHistory(id));
              }}
            >
              <Copy size={18} />
              Copy
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
