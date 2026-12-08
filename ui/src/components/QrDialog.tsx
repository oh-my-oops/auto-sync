// QR code a phone scans to pair with this device (Req 3.8).
import { useEffect, useState } from "react";
import { api, errorText } from "../api";
import { Modal } from "./PairDialog";
import { useApp } from "./ui";

/** "192.168.1.5:47820" / "[fd7a::1]:47820" -> host part. */
export function hostOf(addr: string): string {
  const v6 = addr.match(/^\[(.+)\]:\d+$/);
  if (v6) return v6[1];
  const i = addr.lastIndexOf(":");
  return i > 0 && addr.indexOf(":") === i ? addr.slice(0, i) : addr;
}

export function QrDialog({ onClose }: { onClose: () => void }) {
  const { state } = useApp();
  const [svg, setSvg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    api.qrSvg().then(setSvg, (e) => setErr(errorText(e)));
  }, []);

  const hosts = [...new Set((state.me?.addresses ?? []).map(hostOf))].filter((h) => h !== "127.0.0.1" && h !== "::1");

  return (
    <Modal label="Ghép đôi bằng mã QR" onClose={onClose}>
      <div style={{ fontSize: 17, fontWeight: 600 }}>Quét để ghép đôi</div>
      <div className="muted small">
        {state.platform === "android" ? "Trên điện thoại hoặc máy tính bảng kia" : "Trên điện thoại"}: AutoSync → Thiết bị → Quét QR
      </div>
      <div className="qrbox" aria-label="Mã QR">
        {svg && <div style={{ width: "100%", height: "100%" }} dangerouslySetInnerHTML={{ __html: svg }} />}
      </div>
      {err && <div className="small" style={{ color: "var(--err)" }}>{err}</div>}
      <div style={{ fontWeight: 600 }}>{state.me?.name}</div>
      <div className="mono muted selectable">
        {hosts.join(" · ")}
        {state.me && " · :" + state.me.port}
      </div>
      <div className="act">
        <button className="btn" onClick={onClose}>
          Đóng
        </button>
      </div>
    </Modal>
  );
}
