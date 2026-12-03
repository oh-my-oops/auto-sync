// Updates over the air: the core checks the newest GitHub Release (src-tauri/src/update.rs).
import { useCallback, useEffect, useState } from "react";
import { Download, X } from "lucide-react";
import { api, errorText, type UpdateInfo } from "../api";
import { useApp } from "./ui";

const EVERY = 6 * 60 * 60 * 1000;

/** The newer release, if any: checked shortly after start and every 6 hours. */
export function useUpdateCheck(): [UpdateInfo | null, () => Promise<UpdateInfo | null>] {
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const check = useCallback(async () => {
    const u = await api.checkUpdate();
    setUpdate(u);
    return u;
  }, []);
  useEffect(() => {
    const quiet = () => void check().catch(() => {});
    const first = window.setTimeout(quiet, 10_000);
    const timer = window.setInterval(quiet, EVERY);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [check]);
  return [update, check];
}

/** "Cập nhật" button, or how to update when the app cannot do it itself. */
export function UpdateAction({ update }: { update: UpdateInfo }) {
  const { warn } = useApp();
  const [busy, setBusy] = useState(false);
  if (update.how === "package") {
    return <span className="muted small">Cập nhật bằng pacman / apt / dnf</span>;
  }
  const install = async () => {
    setBusy(true);
    try {
      const started = await api.installUpdate();
      if (!started) warn("Cho phép AutoSync cài ứng dụng (vừa mở phần cài đặt đó), rồi bấm Cập nhật lại");
    } catch (e) {
      warn("Không cập nhật được: " + errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <button className="btn primary" disabled={busy} onClick={() => void install()}>
      <Download size={18} />
      {busy ? "Đang tải…" : "Cập nhật"}
    </button>
  );
}

/** Shown on every screen while a newer version is waiting, until dismissed. */
export function UpdateBanner() {
  const { update } = useApp();
  const [hidden, setHidden] = useState<string | null>(null);
  if (!update || hidden === update.version) return null;
  return (
    <div className="banner info" role="status">
      <Download size={18} />
      <div className="grow">
        <b>Có bản mới AutoSync {update.version}</b>
      </div>
      <UpdateAction update={update} />
      <button className="btn ghost icon" aria-label="Để sau" title="Để sau" onClick={() => setHidden(update.version)}>
        <X size={16} />
      </button>
    </div>
  );
}
