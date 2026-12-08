// Small shared building blocks and the app context.
import { createContext, useContext, type ReactNode } from "react";
import { Globe, Laptop, Monitor, Smartphone, Terminal, TriangleAlert, Wifi, X } from "lucide-react";
import type { Platform, UpdateInfo, Via } from "../api";
import { dismissWarning, type AppState } from "../lib/state";

export type Screen = "devices" | "clipboard" | "transfers" | "settings";

export interface AppCtx {
  state: AppState;
  setState: (f: (s: AppState) => AppState) => void;
  /** Fetches a fresh snapshot from the core. */
  refresh: () => Promise<void>;
  go: (s: Screen) => void;
  /** Shows a warning toast (e.g. a failed command). */
  warn: (message: string) => void;
  /** A newer release, if the last check found one. */
  update: UpdateInfo | null;
  checkUpdate: () => Promise<UpdateInfo | null>;
}

export const AppContext = createContext<AppCtx | null>(null);

export function useApp(): AppCtx {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error("useApp outside AppContext");
  return ctx;
}

export function PageHeader({ title, sub, children, actionsClass }: { title: string; sub?: ReactNode; children?: ReactNode; actionsClass?: string }) {
  return (
    <div className="ph">
      <div>
        <h3>{title}</h3>
        {sub && <p>{sub}</p>}
      </div>
      {children && <div className={"actions" + (actionsClass ? " " + actionsClass : "")}>{children}</div>}
    </div>
  );
}

export function SectionLabel({ children }: { children: ReactNode }) {
  return (
    <div className="label">
      {children}
      <span className="line" />
    </div>
  );
}

export function Toggle({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      className={"toggle" + (on ? "" : " off")}
      onClick={() => onChange(!on)}
    />
  );
}

/** LAN = sky blue + wifi, Tailscale = violet + globe (as in the drawing). */
export function ViaChip({ via }: { via: Via | null }) {
  if (via === "lan")
    return (
      <span className="chip c-lan">
        <Wifi size={12} strokeWidth={2.2} />
        LAN
      </span>
    );
  if (via === "tailscale")
    return (
      <span className="chip c-ts">
        <Globe size={12} strokeWidth={2.2} />
        Tailscale
      </span>
    );
  return null;
}

export function OnlineStatus({ online }: { online: boolean }) {
  return <span className={"status" + (online ? " on" : "")}>{online ? "Online" : "Offline"}</span>;
}

const PLATFORM: Record<Platform, { cls: string; label: string; Icon: typeof Laptop }> = {
  macos: { cls: "mac", label: "macOS", Icon: Laptop },
  windows: { cls: "win", label: "Windows", Icon: Monitor },
  linux: { cls: "lin", label: "Linux", Icon: Terminal },
  android: { cls: "and", label: "Android", Icon: Smartphone },
  unknown: { cls: "", label: "Không rõ", Icon: Monitor },
};

export function platformLabel(p: Platform): string {
  return (PLATFORM[p] ?? PLATFORM.unknown).label;
}

export function DeviceIcon({ platform, size = 22 }: { platform: Platform; size?: number }) {
  const p = PLATFORM[platform] ?? PLATFORM.unknown;
  return (
    <span className={"dev-ic " + p.cls}>
      <p.Icon size={size} strokeWidth={1.8} />
    </span>
  );
}

export function ProgressBar({ value, tone }: { value: number; tone?: "ok" | "wait" }) {
  return (
    <div className="bar" role="progressbar" aria-valuenow={value} aria-valuemin={0} aria-valuemax={100}>
      <i className={tone === "ok" ? "ok" : tone === "wait" ? "w" : ""} style={{ width: value + "%" }} />
    </div>
  );
}

export function Empty({ icon, title, children }: { icon: ReactNode; title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      {icon}
      <b>{title}</b>
      {children && <span className="small">{children}</span>}
    </div>
  );
}

export function Toasts() {
  const { state, setState } = useApp();
  if (state.warnings.length === 0) return null;
  return (
    <div className="toasts" role="status" aria-live="polite">
      {state.warnings.map((w) => (
        <div className="toast" key={w.id}>
          <TriangleAlert size={16} />
          <span className="grow">{w.message}</span>
          <button
            className="btn ghost icon"
            style={{ width: 22, height: 22 }}
            aria-label="Đóng"
            onClick={() => setState((s) => dismissWarning(s, w.id))}
          >
            <X size={14} />
          </button>
        </div>
      ))}
    </div>
  );
}
