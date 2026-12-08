import { useEffect, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { open } from "@tauri-apps/plugin-dialog";
import { Check, FolderOpen, Globe, History, Keyboard, Power, Radio, RadioTower, ShieldCheck, SlidersHorizontal, TriangleAlert } from "lucide-react";
import { api, errorText, type Config, type SourceStatus } from "../api";
import { UpdateAction } from "../components/Update";
import { Empty, PageHeader, Toggle, ViaChip, useApp } from "../components/ui";

const MB = 1024 * 1024;
const CLIP_SIZES = [5, 20, 50, 100];
const HISTORY_LIMITS = [50, 100, 200, 500];

const SOURCES: Record<string, { label: string; Icon: typeof Radio; idle: string; tint?: string }> = {
  mdns: { label: "mDNS", Icon: Radio, idle: "Quảng bá và tìm máy trong mạng LAN" },
  broadcast: { label: "UDP broadcast", Icon: RadioTower, idle: "Gửi lời chào định kỳ trong LAN" },
  known: { label: "Địa chỉ đã biết", Icon: History, idle: "Hỏi lại các máy đã ghép đôi" },
  tailscale: { label: "Tailscale", Icon: Globe, idle: "Tìm máy qua tailscale status", tint: "var(--ts)" },
  manual: { label: "Nhập tay / QR", Icon: Keyboard, idle: "Luôn sẵn sàng" },
};

/** Tailscale uses 100.64.0.0/10 and fd7a:115c:a1e0::/48. */
function isTailscale(addr: string): boolean {
  const host = addr.startsWith("[") ? addr.slice(1, addr.indexOf("]")) : addr.split(":")[0];
  if (host.toLowerCase().startsWith("fd7a:115c:a1e0")) return true;
  const parts = host.split(".").map(Number);
  return parts.length === 4 && parts[0] === 100 && parts[1] >= 64 && parts[1] <= 127;
}

/** Android: battery limits can stop background sync; offer the system prompt to lift them. */
function BatteryRow() {
  const { warn } = useApp();
  const [allowed, setAllowed] = useState<boolean | null>(null);
  useEffect(() => {
    const check = () => void api.backgroundAllowed().then(setAllowed, () => setAllowed(null));
    check();
    // Coming back from Android's prompt.
    document.addEventListener("visibilitychange", check);
    return () => document.removeEventListener("visibilitychange", check);
  }, []);
  if (allowed === null) return null;
  return (
    <Row
      title="Không giới hạn pin"
      sub={
        allowed
          ? "Android để AutoSync chạy nền, không tắt để tiết kiệm pin"
          : "Android có thể tắt AutoSync khi máy nghỉ. Máy OPPO, Xiaomi… cũng nên bật Tự khởi chạy cho AutoSync"
      }
    >
      {allowed ? (
        <span className="chip c-on">
          <Check size={12} strokeWidth={2.2} />
          Đã cho phép
        </span>
      ) : (
        <button className="btn" onClick={() => void api.allowBackground().catch((e) => warn("Không mở được cài đặt pin: " + errorText(e)))}>
          Cho phép
        </button>
      )}
    </Row>
  );
}

function Row({ title, sub, children }: { title: string; sub?: ReactNode; children: ReactNode }) {
  return (
    <div className="srow">
      <div className="grow">
        <b>{title}</b>
        {sub && <span>{sub}</span>}
      </div>
      {children}
    </div>
  );
}

function SourceRow({ s }: { s: SourceStatus }) {
  const meta = SOURCES[s.name] ?? { label: s.name, Icon: Radio, idle: "" };
  const failed = s.state.state === "failed" ? s.state.reason : null;
  return (
    <div className="hrow">
      <div className="hic" style={meta.tint ? { color: meta.tint } : undefined}>
        <meta.Icon size={18} strokeWidth={1.8} />
      </div>
      <div className="grow">
        <b>{meta.label}</b>
        {failed ? (
          <div className="small" style={{ color: "var(--warn)" }}>{failed}</div>
        ) : (
          <div className="muted small">{s.state.state === "disabled" ? "Đang tắt" : s.detail ?? meta.idle}</div>
        )}
      </div>
      {failed ? (
        <span className="chip c-err">
          <TriangleAlert size={12} strokeWidth={2.2} />
          Lỗi
        </span>
      ) : s.state.state === "running" ? (
        <span className="chip c-on">{s.name === "manual" ? "Sẵn sàng" : "Đang chạy"}</span>
      ) : (
        <span className="chip c-off">Tắt</span>
      )}
    </div>
  );
}

/** This version, and the newer one if a check found it. */
function UpdateRow() {
  const { update, checkUpdate } = useApp();
  const [version, setVersion] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    getVersion().then(setVersion, () => {});
  }, []);
  const check = async () => {
    setBusy(true);
    setStatus(null);
    try {
      if (!(await checkUpdate())) setStatus("Đang dùng bản mới nhất");
    } catch (e) {
      setStatus("Không kiểm tra được: " + errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Row title={"AutoSync " + version} sub={update ? "Có bản mới " + update.version : (status ?? "Tự kiểm tra mỗi 6 giờ")}>
      {update ? (
        <UpdateAction update={update} />
      ) : (
        <button className="btn" disabled={busy} onClick={() => void check()}>
          {busy ? "Đang kiểm tra…" : "Kiểm tra cập nhật"}
        </button>
      )}
    </Row>
  );
}

export function Settings() {
  const { state, setState, refresh, warn } = useApp();
  const config = state.config;
  const [name, setName] = useState(config?.device_name ?? "");
  useEffect(() => setName(config?.device_name ?? ""), [config?.device_name]);

  if (!config) {
    return (
      <>
        <PageHeader title="Cài đặt" />
        <Empty icon={<SlidersHorizontal size={28} />} title="Đang tải cài đặt" />
      </>
    );
  }

  // Applied at once (Req 10.7): optimistic update, then save in the core.
  const save = (patch: Partial<Config>) => {
    const next = { ...config, ...patch };
    setState((s) => ({ ...s, config: next }));
    api.setConfig(next).catch((e) => {
      warn("Không lưu được cài đặt: " + errorText(e));
      void refresh();
    });
  };

  const saveName = () => {
    const n = name.trim();
    if (!n) setName(config.device_name);
    else if (n !== config.device_name) save({ device_name: n });
  };

  const pickFolder = async () => {
    try {
      const dir = await open({ directory: true, defaultPath: config.download_dir });
      if (typeof dir === "string" && dir) save({ download_dir: dir });
    } catch (e) {
      warn("Không mở được hộp chọn thư mục: " + errorText(e));
    }
  };

  const android = state.platform === "android";
  // Android cannot run `tailscale status`: the computers on Tailscale find the phone instead.
  const sources = android ? state.discovery.filter((s) => s.name !== "tailscale") : state.discovery;
  const onTailscale = (state.me?.addresses ?? []).some(isTailscale);
  const good = sources.filter((s) => s.state.state === "running").length;
  const anyFailed = sources.some((s) => s.state.state === "failed");
  const addrs = state.me?.addresses ?? [];

  return (
    <>
      <PageHeader title="Cài đặt" sub="Thay đổi được áp dụng ngay" />
      <div className="sgrid">
        <div className="card group">
          <h4>Máy này</h4>
          <Row title="Tên máy" sub="Tên hiển thị trên các máy khác">
            <input
              className="input"
              style={{ width: 220 }}
              value={name}
              maxLength={64}
              aria-label="Tên máy"
              onChange={(e) => setName(e.target.value)}
              onBlur={saveName}
              onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            />
          </Row>
          <Row title="Thư mục nhận file" sub={<span className="mono selectable">{config.download_dir}</span>}>
            {!android && (
              <button className="btn" onClick={pickFolder}>
                <FolderOpen size={18} strokeWidth={1.8} />
                Đổi…
              </button>
            )}
          </Row>

          <h4>Clipboard</h4>
          <Row title="Đồng bộ clipboard" sub="Tự gửi khi copy, tự ghi khi nhận">
            <Toggle label="Đồng bộ clipboard" on={config.clipboard_sync} onChange={(v) => save({ clipboard_sync: v })} />
          </Row>
          <Row title="Giới hạn kích thước" sub="Lớn hơn thì gợi ý gửi dạng file">
            <select
              className="input num"
              style={{ width: 110 }}
              aria-label="Giới hạn kích thước clipboard"
              value={Math.round(config.max_clip_bytes / MB)}
              onChange={(e) => save({ max_clip_bytes: Number(e.target.value) * MB })}
            >
              {Array.from(new Set([...CLIP_SIZES, Math.round(config.max_clip_bytes / MB)]))
                .sort((a, b) => a - b)
                .map((n) => (
                  <option key={n} value={n}>
                    {n} MB
                  </option>
                ))}
            </select>
          </Row>
          <Row title="Số mục lịch sử">
            <select
              className="input num"
              style={{ width: 110 }}
              aria-label="Số mục lịch sử"
              value={config.history_limit}
              onChange={(e) => save({ history_limit: Number(e.target.value) })}
            >
              {Array.from(new Set([...HISTORY_LIMITS, config.history_limit]))
                .sort((a, b) => a - b)
                .map((n) => (
                  <option key={n} value={n}>
                    {n}
                  </option>
                ))}
            </select>
          </Row>

          <h4>File</h4>
          <Row title="Tự nhận file từ máy đã ghép đôi" sub="Tắt thì sẽ hỏi trước mỗi lần">
            <Toggle
              label="Tự nhận file"
              on={config.auto_accept_from_paired}
              onChange={(v) => save({ auto_accept_from_paired: v })}
            />
          </Row>

          <h4>Khởi động</h4>
          {android ? (
            <>
              <Row title="Chạy nền" sub="Nhận file và clipboard cả khi đóng app, tự chạy lại sau khi khởi động máy">
                <Toggle label="Chạy nền" on={config.background_service} onChange={(v) => save({ background_service: v })} />
              </Row>
              {config.background_service && <BatteryRow />}
            </>
          ) : (
            <Row title="Chạy khi đăng nhập" sub="Chạy ẩn ở khay hệ thống">
              <Toggle label="Chạy khi đăng nhập" on={config.autostart} onChange={(v) => save({ autostart: v })} />
            </Row>
          )}
          {!android && (
            <Row
              title="Dò máy qua Tailscale"
              sub={
                <>
                  Dùng <span className="mono">tailscale status</span> để tìm máy ở mạng khác
                </>
              }
            >
              <Toggle
                label="Dò máy qua Tailscale"
                on={config.tailscale_discovery}
                onChange={(v) => save({ tailscale_discovery: v })}
              />
            </Row>
          )}

          <h4>Bảo mật</h4>
          <Row title="Mã máy" sub="Các máy khác nhận ra máy này bằng mã này">
            <span className="chip c-pri mono selectable" title={state.me?.device_id}>
              <ShieldCheck size={12} strokeWidth={2.2} />
              {state.me?.device_id.slice(0, 12)}
            </span>
          </Row>

          <h4>Cập nhật</h4>
          <UpdateRow />
        </div>

        <div className="card health">
          <div className="row">
            <h4 className="grow">Tình trạng dò máy</h4>
            {sources.length > 0 && (
              <span className={"chip " + (anyFailed ? "c-warn" : "c-on")}>
                {anyFailed ? <TriangleAlert size={12} strokeWidth={2.2} /> : <Check size={12} strokeWidth={2.2} />}
                {good}/{sources.length} tốt
              </span>
            )}
          </div>
          <div className="port">
            <Power size={18} strokeWidth={1.8} style={{ color: "var(--ok)" }} />
            <div className="grow small">
              Server đang chạy ở cổng{" "}
              <b className="mono" style={{ color: "var(--fg)" }}>
                {state.me?.port ?? config.port}
              </b>
              {addrs.length > 0 && (
                <div className="row" style={{ flexWrap: "wrap", gap: 6, marginTop: 8 }}>
                  {addrs.map((a) => (
                    <span key={a} className="row selectable" style={{ gap: 6 }}>
                      <ViaChip via={isTailscale(a) ? "tailscale" : "lan"} />
                      <span className="mono muted">{a}</span>
                    </span>
                  ))}
                </div>
              )}
            </div>
          </div>
          {sources.map((s) => (
            <SourceRow key={s.name} s={s} />
          ))}
          {android && (
            <div className="hrow">
              <div className="hic" style={{ color: "var(--ts)" }}>
                <Globe size={18} strokeWidth={1.8} />
              </div>
              <div className="grow">
                <b>Tailscale</b>
                <div className="muted small">
                  {onTailscale
                    ? "Máy tính có Tailscale tự tìm thấy máy này; máy đã ghép đôi được gọi qua cả địa chỉ Tailscale"
                    : "Bật app Tailscale trên máy này để đồng bộ khi khác mạng"}
                </div>
              </div>
              <span className={"chip " + (onTailscale ? "c-on" : "c-off")}>{onTailscale ? "Đã kết nối" : "Chưa bật"}</span>
            </div>
          )}
        </div>
      </div>
    </>
  );
}
