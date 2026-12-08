// UI state: a snapshot from the core, kept current by core events.
import type { ClipItem, Config, CoreEvent, Hello, PeerInfo, PeerView, Snapshot, SourceStatus, TransferView } from "../api";

export interface PairRequest {
  session: string;
  peer: PeerInfo;
  code: string;
}

export interface Warning {
  id: number;
  code: string;
  message: string;
}

export interface AppState {
  me: Hello | null;
  peers: PeerView[];
  config: Config | null;
  discovery: SourceStatus[];
  transfers: TransferView[];
  history: ClipItem[];
  platform: "desktop" | "android";
  /** Incoming pair requests waiting for the user. */
  pairRequests: PairRequest[];
  warnings: Warning[];
}

const MAX_WARNINGS = 5;
let warningSeq = 0;

export function emptyState(): AppState {
  return {
    me: null,
    peers: [],
    config: null,
    discovery: [],
    transfers: [],
    history: [],
    platform: "desktop",
    pairRequests: [],
    warnings: [],
  };
}

/** Takes the core's data; keeps UI-only parts (prompts, warnings). Requests
 * that arrived while no UI was running (Android background service) come
 * with the snapshot and join the prompts. */
export function fromSnapshot(s: AppState, snap: Snapshot): AppState {
  const { pair_requests = [], ...data } = snap;
  const known = new Set(s.pairRequests.map((r) => r.session));
  const added = pair_requests.filter((r) => !known.has(r.session));
  return { ...s, ...data, pairRequests: added.length ? [...s.pairRequests, ...added] : s.pairRequests };
}

/** Events that carry no data: the UI fetches a fresh snapshot. */
export function needsSnapshot(ev: CoreEvent): boolean {
  return ev.type === "peers_changed" || ev.type === "discovery_changed" || ev.type === "config_changed" || ev.type === "pair_result";
}

function upsertTransfer(list: TransferView[], t: TransferView): TransferView[] {
  const i = list.findIndex((x) => x.id === t.id);
  if (i < 0) return [t, ...list];
  const next = list.slice();
  next[i] = t;
  return next;
}

function addClip(s: AppState, clip: ClipItem): ClipItem[] {
  const limit = s.config?.history_limit ?? 200;
  return [clip, ...s.history.filter((c) => c.id !== clip.id)].slice(0, limit);
}

export function applyEvent(s: AppState, ev: CoreEvent): AppState {
  switch (ev.type) {
    case "clip_received":
    case "clip_sent":
      return { ...s, history: addClip(s, ev.clip) };
    case "transfer_offer":
    case "transfer_progress":
    case "transfer_done":
      return { ...s, transfers: upsertTransfer(s.transfers, ev.transfer) };
    case "pair_request":
      return {
        ...s,
        pairRequests: [...s.pairRequests.filter((r) => r.session !== ev.session), { session: ev.session, peer: ev.peer, code: ev.code }],
      };
    case "pair_result":
      return { ...s, pairRequests: s.pairRequests.filter((r) => r.peer.device_id !== ev.peer) };
    case "warning":
      return { ...s, warnings: [...s.warnings, { id: ++warningSeq, code: ev.code, message: ev.message }].slice(-MAX_WARNINGS) };
    default:
      return s;
  }
}

export function dismissWarning(s: AppState, id: number): AppState {
  return { ...s, warnings: s.warnings.filter((w) => w.id !== id) };
}

export function dismissPairRequest(s: AppState, session: string): AppState {
  return { ...s, pairRequests: s.pairRequests.filter((r) => r.session !== session) };
}

const FINAL = new Set(["done", "failed", "cancelled", "rejected"]);

export function isFinished(t: TransferView): boolean {
  return FINAL.has(t.state.state);
}

export function activeTransfers(s: AppState): TransferView[] {
  return s.transfers.filter((t) => !isFinished(t));
}

/** Paired and online first, then other online devices, then offline; by name. */
export function sortPeers(peers: PeerView[]): PeerView[] {
  const rank = (p: PeerView) => (p.online ? (p.paired ? 0 : 1) : 2);
  return peers.slice().sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}
