import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errorText, onCoreEvent, SHARE_EVENT, type SharedItems } from "./api";
import { MobileNav } from "./components/MobileNav";
import { PairRequests } from "./components/PairDialog";
import { Sidebar } from "./components/Sidebar";
import { UpdateBanner, useUpdateCheck } from "./components/Update";
import { AppContext, Toasts, type AppCtx, type Screen } from "./components/ui";
import { applyEvent, emptyState, fromSnapshot, needsSnapshot, type AppState } from "./lib/state";
import { Clipboard } from "./screens/Clipboard";
import { Devices } from "./screens/Devices";
import { Settings } from "./screens/Settings";
import { ShareTarget } from "./screens/ShareTarget";
import { Transfers } from "./screens/Transfers";

const SCREENS: Record<Screen, () => React.JSX.Element> = {
  devices: Devices,
  clipboard: Clipboard,
  transfers: Transfers,
  settings: Settings,
};

export default function App() {
  const [state, setStateRaw] = useState<AppState>(emptyState);
  const [screen, setScreen] = useState<Screen>("devices");
  const [share, setShare] = useState<SharedItems | null>(null);
  const setState = useCallback((f: (s: AppState) => AppState) => setStateRaw(f), []);
  const warn = useCallback(
    (message: string) => setStateRaw((s) => applyEvent(s, { type: "warning", code: "ui", message })),
    [],
  );

  const refresh = useCallback(async () => {
    try {
      const snap = await api.snapshot();
      setStateRaw((s) => fromSnapshot(s, snap));
    } catch (e) {
      warn("Không đọc được trạng thái: " + errorText(e));
    }
  }, [warn]);

  // Events without data (peers/discovery/config changed) come in bursts:
  // fetch one snapshot per burst.
  const pending = useRef<number | null>(null);
  const refreshSoon = useCallback(() => {
    if (pending.current !== null) return;
    pending.current = window.setTimeout(() => {
      pending.current = null;
      void refresh();
    }, 150);
  }, [refresh]);

  useEffect(() => {
    void refresh();
    const unlisten = onCoreEvent((ev) => {
      setStateRaw((s) => applyEvent(s, ev));
      if (needsSnapshot(ev)) refreshSoon();
    });
    // Android: something was shared into the app (also checked once at start).
    const takeShare = () =>
      api
        .takeShare()
        .then((s) => s && setShare(s))
        .catch(() => {});
    void takeShare();
    const unShare = listen(SHARE_EVENT, () => void takeShare());
    // "Last seen" times and offline state change without events.
    const timer = window.setInterval(() => void refresh(), 15_000);
    return () => {
      void unlisten.then((f) => f());
      void unShare.then((f) => f());
      window.clearInterval(timer);
    };
  }, [refresh, refreshSoon]);

  const [update, checkUpdate] = useUpdateCheck();
  const ctx: AppCtx = useMemo(
    () => ({ state, setState, refresh, go: setScreen, warn, update, checkUpdate }),
    [state, setState, refresh, warn, update, checkUpdate],
  );
  const Current = SCREENS[screen];

  return (
    <AppContext.Provider value={ctx}>
      <div className="app">
        <Sidebar screen={screen} />
        <main className="content">
          <UpdateBanner />
          <Current />
        </main>
        <MobileNav screen={screen} />
      </div>
      <Toasts />
      <PairRequests />
      {share && <ShareTarget share={share} onClose={() => setShare(null)} />}
    </AppContext.Provider>
  );
}
