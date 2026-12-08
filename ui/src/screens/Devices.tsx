// Devices screen (Req 10.1, 10.2, 2.5, 8.4): radar, drop zone, paired devices,
// nearby unknown devices.
import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { checkPermissions, requestPermissions } from "@tauri-apps/plugin-barcode-scanner";
import {
  ClipboardList, FolderOpen, Keyboard, Laptop, Monitor, MonitorSmartphone, QrCode, Radio, RefreshCw, ScanLine, Send, ShieldCheck, Smartphone, Terminal, Unlink, Upload,
} from "lucide-react";
import { api, errorText, type PairSession, type PeerView } from "../api";
import { AddByIpDialog } from "../components/AddByIpDialog";
import { OutgoingPairDialog } from "../components/PairDialog";
import { QrDialog, hostOf } from "../components/QrDialog";
import { QrScanner } from "../components/QrScanner";
import {
  DeviceIcon, Empty, OnlineStatus, PageHeader, SectionLabel, ViaChip, platformLabel, useApp,
} from "../components/ui";
import { formatAgo } from "../lib/format";
import { sortPeers } from "../lib/state";

const SOURCE_LABEL: Record<string, string> = {
  mdns: "mDNS",
  broadcast: "UDP broadcast",
  known: "địa chỉ đã lưu",
  tailscale: "Tailscale",
  manual: "nhập tay",
  pair: "ghép đôi",
};

type DropTarget = string | "zone" | null;

/** Files picked in a dialog: the plugin returns one path, several, or null. */
async function pickFiles(android: boolean): Promise<string[]> {
  if (android) return api.pickFilesAndroid();
  const r = await open({ multiple: true, title: "Chọn file để gửi" });
  if (!r) return [];
  return Array.isArray(r) ? r : [r];
}

export function Devices() {
  const { state, go, warn } = useApp();
  const [dialog, setDialog] = useState<"ip" | "qr" | null>(null);
  const [scanning, setScanning] = useState(false);
  const [pairing, setPairing] = useState<PairSession | null>(null);
  const [over, setOver] = useState<DropTarget>(null);

  const peers = sortPeers(state.peers);
  const paired = peers.filter((p) => p.paired);
  const strangers = peers.filter((p) => !p.paired);
  const reachable = paired.filter((p) => p.online);
  const nearby = strangers.filter((p) => p.online);
  const sources = state.discovery.filter((s) => s.state.state === "running").length;

  const sendTo = useCallback(
    async (to: string, paths: string[]) => {
      if (paths.length === 0) return;
      try {
        await api.sendFiles(to, paths);
        go("transfers");
      } catch (e) {
        warn("Không gửi được file: " + errorText(e));
      }
    },
    [go, warn],
  );

  // Window drag & drop gives real file paths. Hit-test which card is under the pointer.
  const reachableRef = useRef(reachable);
  reachableRef.current = reachable;
  useEffect(() => {
    const targetAt = (x: number, y: number): DropTarget => {
      const r = window.devicePixelRatio || 1;
      const el = document.elementFromPoint(x / r, y / r);
      const card = el?.closest<HTMLElement>("[data-device-id]");
      if (card) return card.dataset.deviceId ?? null;
      return el?.closest("[data-dropzone]") ? "zone" : null;
    };
    let un: (() => void) | undefined;
    let alive = true;
    getCurrentWebview()
      .onDragDropEvent((ev) => {
        const p = ev.payload;
        if (p.type === "enter" || p.type === "over") {
          setOver(targetAt(p.position.x, p.position.y));
        } else if (p.type === "leave") {
          setOver(null);
        } else if (p.type === "drop") {
          setOver(null);
          const t = targetAt(p.position.x, p.position.y);
          const online = reachableRef.current;
          if (t && t !== "zone") void sendTo(t, p.paths);
          else if (online.length === 1) void sendTo(online[0].device_id, p.paths);
          else if (online.length === 0) warn("Chưa có máy đã ghép đôi nào đang online");
          else warn("Thả file lên thẻ máy muốn gửi");
        }
      })
      .then((f) => (alive ? (un = f) : f()))
      .catch(() => {
        /* not running inside Tauri (e.g. plain browser preview) */
      });
    return () => {
      alive = false;
      un?.();
    };
  }, [sendTo, warn]);

  const pickAndSend = async (to?: string) => {
    const target = to ?? (reachable.length === 1 ? reachable[0].device_id : null);
    if (!target) {
      warn(reachable.length === 0 ? "Chưa có máy đã ghép đôi nào đang online" : "Bấm \"Gửi file\" trên thẻ máy muốn gửi");
      return;
    }
    try {
      await sendTo(target, await pickFiles(state.platform === "android"));
    } catch (e) {
      warn("Không mở được hộp chọn file: " + errorText(e));
    }
  };

  const startPair = async (p: PeerView) => {
    if (!p.addr) {
      warn("Chưa biết địa chỉ của " + p.name);
      return;
    }
    try {
      setPairing(await api.requestPair(p.addr));
    } catch (e) {
      warn("Không ghép đôi được với " + p.name + ": " + errorText(e));
    }
  };

  const unpair = async (p: PeerView) => {
    if (!window.confirm("Gỡ ghép đôi với " + p.name + "? Hai máy sẽ không gửi clipboard và file cho nhau nữa.")) return;
    try {
      await api.unpair(p.device_id);
    } catch (e) {
      warn(errorText(e));
    }
  };

  // Android: scan the QR shown by a desktop (Req 3.8).
  const scanQr = async () => {
    try {
      if ((await checkPermissions()) !== "granted" && (await requestPermissions()) !== "granted") {
        warn("Cần quyền camera để quét mã QR");
        return;
      }
      setScanning(true);
    } catch (e) {
      warn("Không mở được camera: " + errorText(e));
    }
  };
  const scanned = async (text: string) => {
    setScanning(false);
    try {
      setPairing(await api.pairFromQr(text));
    } catch (e) {
      warn("Không ghép đôi được: " + errorText(e));
    }
  };
  const scanClosed = (e: unknown) => {
    setScanning(false);
    if (e) warn("Không quét được mã QR: " + errorText(e));
  };

  const sendClipboard = async () => {
    try {
      await api.sendClipboardNow();
    } catch (e) {
      warn("Không gửi được clipboard: " + errorText(e));
    }
  };

  const sub = reachable.length + " máy online · " + nearby.length + " máy lạ ở gần";

  return (
    <>
      <PageHeader title="Thiết bị" sub={sub} actionsClass="quick">
        <button className="btn" onClick={() => setDialog("ip")}>
          <Keyboard size={18} />
          Thêm bằng IP
        </button>
        {state.platform === "android" && (
          <button className="btn" onClick={() => void scanQr()}>
            <ScanLine size={18} />
            Quét QR
          </button>
        )}
        <button className="btn" onClick={() => setDialog("qr")}>
          <QrCode size={18} />
          Mã QR
        </button>
        <button className="btn primary" onClick={() => void sendClipboard()}>
          <ClipboardList size={18} />
          Gửi clipboard
        </button>
      </PageHeader>

      <div className="hero">
        <Radar sources={sources} online={[...reachable, ...nearby]} />
        <div className={"dropzone" + (over === "zone" ? " over" : "")} data-dropzone>
          <div className="bub">
            <Upload size={22} />
          </div>
          <b>Thả file hoặc thư mục vào đây</b>
          <span className="muted small">hoặc kéo thẳng vào một máy bên dưới</span>
          <button className="btn" style={{ marginTop: 6 }} onClick={() => void pickAndSend()}>
            <FolderOpen size={18} />
            Chọn file…
          </button>
        </div>
      </div>

      <SectionLabel>Đã ghép đôi</SectionLabel>
      {paired.length === 0 ? (
        <div className="card">
          <Empty icon={<MonitorSmartphone size={28} />} title="Chưa ghép đôi với máy nào">
            Mở AutoSync trên máy kia: máy đó sẽ hiện ở mục "Máy lạ ở gần" bên dưới. Không thấy thì dùng "Thêm bằng IP" hoặc "Mã QR".
          </Empty>
        </div>
      ) : (
        <div className="grid3">
          {paired.map((p) => (
            <DeviceCard
              key={p.device_id}
              peer={p}
              dragging={over === p.device_id}
              onSend={() => void pickAndSend(p.device_id)}
              onClipboard={() => void sendClipboard()}
              onUnpair={() => void unpair(p)}
            />
          ))}
        </div>
      )}

      <SectionLabel>Máy lạ ở gần</SectionLabel>
      {strangers.length === 0 ? (
        <div className="card">
          <Empty icon={<Radio size={28} />} title="Chưa thấy máy lạ nào">
            Đang dò qua mạng LAN{state.config?.tailscale_discovery ? " và Tailscale" : ""}.
          </Empty>
        </div>
      ) : (
        <div className="stack">
          {strangers.map((p) => (
            <div className="card lrow" style={p.online ? undefined : { opacity: 0.62 }} key={p.device_id}>
              <DeviceIcon platform={p.platform} />
              <div className="grow">
                <b className="trunc">{p.name}</b>
                <div className="muted small">
                  {p.addr && <span className="mono">{hostOf(p.addr)}</span>}
                  {p.addr && " · "}
                  {platformLabel(p.platform)}
                  {p.source && " · tìm thấy qua " + (SOURCE_LABEL[p.source] ?? p.source)}
                </div>
              </div>
              <button className="btn primary" disabled={!p.online || !p.addr} onClick={() => void startPair(p)}>
                <ShieldCheck size={18} />
                Ghép đôi
              </button>
            </div>
          ))}
        </div>
      )}

      {dialog === "qr" && <QrDialog onClose={() => setDialog(null)} />}
      {scanning && <QrScanner onResult={(t) => void scanned(t)} onClose={scanClosed} />}
      {dialog === "ip" && (
        <AddByIpDialog
          onClose={() => setDialog(null)}
          onAdded={(p) => {
            setDialog(null);
            if (!p.paired) void startPair(p);
          }}
        />
      )}
      {pairing && <OutgoingPairDialog session={pairing} onClose={() => setPairing(null)} />}
    </>
  );
}

function DeviceCard({
  peer, dragging, onSend, onClipboard, onUnpair,
}: { peer: PeerView; dragging: boolean; onSend: () => void; onClipboard: () => void; onUnpair: () => void }) {
  const cls = "card dcard" + (dragging ? " drag" : "") + (peer.online ? "" : " off");
  return (
    <div className={cls} data-device-id={peer.online ? peer.device_id : undefined}>
      <div className="top">
        <DeviceIcon platform={peer.platform} />
        <div className="grow">
          <div className="nm trunc">{peer.name}</div>
          {peer.online && peer.addr ? (
            <div className="mono muted trunc">{hostOf(peer.addr)}</div>
          ) : (
            <div className="muted small">{peer.last_seen ? "Thấy lần cuối " + formatAgo(peer.last_seen) : "Chưa thấy online"}</div>
          )}
        </div>
        <button className="btn ghost icon" aria-label={"Gỡ ghép đôi " + peer.name} title="Gỡ ghép đôi" onClick={onUnpair}>
          <Unlink size={16} />
        </button>
      </div>
      <div className="meta">
        <OnlineStatus online={peer.online} />
        {peer.online && <ViaChip via={peer.via} />}
        <span className="chip c-off">{platformLabel(peer.platform)}</span>
      </div>
      <div className="foot">
        {dragging ? (
          <button className="btn primary">
            <Upload size={18} />
            Thả để gửi
          </button>
        ) : peer.online ? (
          <>
            <button className="btn" onClick={onSend}>
              <Send size={18} />
              Gửi file
            </button>
            <button className="btn" onClick={onClipboard}>
              <ClipboardList size={18} />
              Clipboard
            </button>
          </>
        ) : (
          <button className="btn" disabled style={{ cursor: "not-allowed" }}>
            <RefreshCw size={18} />
            Đang thử lại mỗi 10 giây
          </button>
        )}
      </div>
    </div>
  );
}

/** Online devices placed around this one on an ellipse. */
function Radar({ sources, online }: { sources: number; online: PeerView[] }) {
  const shown = online.slice(0, 6);
  return (
    <div className="radar" aria-label="Đang dò thiết bị">
      <div className="ring" style={{ width: 110, height: 110 }} />
      <div className="ring" style={{ width: 220, height: 220 }} />
      <div className="ring" style={{ width: 340, height: 340 }} />
      <div className="sweep" />
      <div className="cap">
        <Radio size={14} />
        Đang dò qua <b>{sources} nguồn</b>
      </div>
      <div className="center">
        <MonitorSmartphone size={22} />
      </div>
      {shown.map((p, i) => {
        const angle = -Math.PI / 2 + Math.PI / 5 + (i * 2 * Math.PI) / Math.max(shown.length, 3);
        const far = i % 2 === 1;
        const dx = Math.cos(angle) * (far ? 150 : 115);
        const dy = Math.sin(angle) * (far ? 85 : 70);
        return (
          <div
            key={p.device_id}
            className="blip"
            style={{
              // Clamped so a blip never sits half outside a narrow radar.
              left: "clamp(25%, calc(50% + " + Math.round(dx) + "px), 75%)",
              top: "calc(55% + " + Math.round(dy) + "px)",
              ...(p.paired ? {} : { borderStyle: "dashed", color: "var(--fg-3)" }),
            }}
          >
            <span className="b">
              <DeviceIconSmall platform={p.platform} />
            </span>
            <span className="trunc">
              {p.name}
              {!p.paired && " · máy lạ"}
            </span>
          </div>
        );
      })}
    </div>
  );
}

/** 13px platform glyph for radar blips (same icons and colours as DeviceIcon). */
function DeviceIconSmall({ platform }: { platform: PeerView["platform"] }) {
  const [Icon, color] = {
    macos: [Laptop, "#e2e8f0"],
    windows: [Monitor, "#38bdf8"],
    linux: [Terminal, "#fbbf24"],
    android: [Smartphone, "#4ade80"],
    unknown: [Monitor, "var(--fg-2)"],
  }[platform] as [typeof Laptop, string];
  return <Icon size={13} color={color} strokeWidth={2} />;
}
