// Types mirror autosync-core (serde JSON) and wrappers for the Tauri commands.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type DeviceId = string;
export type Platform = "linux" | "windows" | "macos" | "android" | "unknown";
export type Via = "lan" | "tailscale";

export interface Hello {
  device_id: DeviceId;
  name: string;
  platform: Platform;
  version: string;
  port: number;
  addresses: string[];
}

export interface PeerInfo {
  device_id: DeviceId;
  name: string;
  platform: Platform;
}

export interface PeerView {
  device_id: DeviceId;
  name: string;
  platform: Platform;
  paired: boolean;
  online: boolean;
  via: Via | null;
  addr: string | null;
  last_seen: number | null;
  /** Which discovery source saw it last: mdns, broadcast, known, tailscale, manual. */
  source: string | null;
}

export interface Config {
  device_name: string;
  port: number;
  download_dir: string;
  clipboard_sync: boolean;
  auto_accept_from_paired: boolean;
  max_clip_bytes: number;
  history_limit: number;
  tailscale_discovery: boolean;
  autostart: boolean;
  background_service: boolean;
}

export type ClipContent =
  | { kind: "text"; text: string }
  | { kind: "image"; png: string; width: number; height: number };

export interface ClipItem {
  id: string;
  origin: DeviceId;
  created_at: number;
  content: ClipContent;
  hash: string;
}

export interface FileEntry {
  file_id: number;
  rel_path: string;
  size: number;
}

export type TransferState =
  | { state: "pending" }
  | { state: "running" }
  | { state: "paused" }
  | { state: "done" }
  | { state: "failed"; reason: string }
  | { state: "cancelled" }
  | { state: "rejected" };

export interface TransferView {
  id: string;
  peer: DeviceId;
  peer_name: string;
  direction: "send" | "receive";
  state: TransferState;
  files: FileEntry[];
  bytes_done: number;
  bytes_total: number;
  /** Bytes per second. */
  speed: number;
  via: Via | null;
  saved_to: string | null;
}

export type SourceState = { state: "running" } | { state: "disabled" } | { state: "failed"; reason: string };

export interface SourceStatus {
  name: string;
  state: SourceState;
  detail: string | null;
}

export interface PairSession {
  /** Pass to `confirmPair`. */
  session: string;
  peer: PeerInfo;
  code: string;
  /** Paired from a scanned QR code: this side is already confirmed. */
  verified: boolean;
}

export type CoreEvent =
  | { type: "peers_changed" }
  | { type: "pair_request"; session: string; peer: PeerInfo; code: string }
  | { type: "pair_result"; peer: DeviceId; ok: boolean }
  | { type: "clip_received"; clip: ClipItem }
  | { type: "clip_sent"; clip: ClipItem }
  | { type: "transfer_offer"; transfer: TransferView }
  | { type: "transfer_progress"; transfer: TransferView }
  | { type: "transfer_done"; transfer: TransferView }
  | { type: "discovery_changed" }
  | { type: "config_changed" }
  | { type: "warning"; code: string; message: string };

export interface Snapshot {
  me: Hello;
  peers: PeerView[];
  config: Config;
  discovery: SourceStatus[];
  transfers: TransferView[];
  history: ClipItem[];
  platform: "desktop" | "android";
  /** Other devices' requests still waiting for an answer. */
  pair_requests?: { session: string; peer: PeerInfo; code: string }[];
}

/** A newer release (src-tauri/src/update.rs). */
export interface UpdateInfo {
  version: string;
  notes: string | null;
  /** install: one click; package: update with the package manager; android: Android's installer. */
  how: "install" | "package" | "android";
}

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  setConfig: (config: Config) => invoke<void>("set_config", { config }),
  addManualAddress: (input: string) => invoke<PeerView>("add_manual_address", { input }),
  requestPair: (addr: string) => invoke<PairSession>("request_pair", { addr }),
  pairFromQr: (payload: string) => invoke<PairSession>("pair_from_qr", { payload }),
  /** Our user's verdict on the code of a pairing started here. */
  confirmPair: (session: string, confirmed: boolean) => invoke<void>("confirm_pair", { session, confirmed }),
  respondPair: (session: string, accept: boolean) => invoke<void>("respond_pair", { session, accept }),
  unpair: (deviceId: string) => invoke<void>("unpair", { deviceId }),
  qrSvg: () => invoke<string>("qr_svg"),
  sendClipboardNow: () => invoke<ClipItem>("send_clipboard_now"),
  pollClipboard: () => invoke<void>("poll_clipboard"),
  copyFromHistory: (id: string) => invoke<void>("copy_from_history", { id }),
  clearHistory: () => invoke<void>("clear_history"),
  sendFiles: (to: string, paths: string[]) => invoke<string>("send_files", { to, paths }),
  respondTransfer: (id: string, accept: boolean) => invoke<void>("respond_transfer", { id, accept }),
  cancelTransfer: (id: string) => invoke<void>("cancel_transfer", { id }),
  openFolder: (path: string) => invoke<void>("open_folder", { path }),
  // Android only
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  /** false (Android): the user must first allow AutoSync to install apps. */
  installUpdate: () => invoke<boolean>("install_update"),
  takeShare: () => invoke<SharedItems | null>("take_share"),
  shareText: (text: string) => invoke<ClipItem>("share_text", { text }),
  pickFilesAndroid: () => invoke<string[]>("pick_files"),
  /** Android: may AutoSync run in the background without battery limits? `null` elsewhere. */
  backgroundAllowed: () => invoke<boolean | null>("background_allowed"),
  allowBackground: () => invoke<void>("allow_background"),
};

/** Files (copied to the app cache) or text shared into AutoSync from another app. */
export interface SharedItems {
  paths: string[];
  text: string | null;
}

export const SHARE_EVENT = "autosync://share";

export const EVENT = "autosync://event";

export function onCoreEvent(cb: (ev: CoreEvent) => void): Promise<UnlistenFn> {
  return listen<CoreEvent>(EVENT, (e) => cb(e.payload));
}

/** Readable message from a rejected `invoke`. */
export function errorText(err: unknown): string {
  return typeof err === "string" ? err : err instanceof Error ? err.message : String(err);
}
