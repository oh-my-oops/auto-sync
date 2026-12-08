import { describe, expect, test } from "bun:test";
import type { ClipItem, Snapshot, TransferView } from "../api";
import { activeTransfers, applyEvent, dismissWarning, emptyState, fromSnapshot, needsSnapshot, sortPeers } from "./state";

const snap: Snapshot = {
  me: { device_id: "me", name: "Linux", platform: "linux", version: "0.1.0", port: 47820, addresses: [] },
  peers: [],
  config: {
    device_name: "Linux", port: 47820, download_dir: "/dl", clipboard_sync: true, auto_accept_from_paired: true,
    max_clip_bytes: 20971520, history_limit: 3, tailscale_discovery: true, autostart: true, background_service: true,
  },
  discovery: [],
  transfers: [],
  history: [],
  platform: "desktop",
};

const clip = (id: string, text = id): ClipItem => ({
  id, origin: "peer", created_at: 1, content: { kind: "text", text }, hash: id,
});

const transfer = (id: string, state: TransferView["state"], done = 0): TransferView => ({
  id, peer: "p", peer_name: "Mac", direction: "send", state, files: [{ file_id: 0, rel_path: "a.txt", size: 100 }],
  bytes_done: done, bytes_total: 100, speed: 0, via: "lan", saved_to: null,
});

describe("snapshot", () => {
  test("fromSnapshot keeps everything and starts with no prompts", () => {
    const s = fromSnapshot(emptyState(), snap);
    expect(s.me?.device_id).toBe("me");
    expect(s.config?.history_limit).toBe(3);
    expect(s.pairRequests).toEqual([]);
  });
  test("refreshing keeps pending pair requests and warnings", () => {
    let s = fromSnapshot(emptyState(), snap);
    s = applyEvent(s, { type: "pair_request", session: "s1", peer: { device_id: "x", name: "Phone", platform: "android" }, code: "123456" });
    s = applyEvent(s, { type: "warning", code: "c", message: "m" });
    s = fromSnapshot(s, snap);
    expect(s.pairRequests.length).toBe(1);
    expect(s.warnings.length).toBe(1);
  });
  test("requests that arrived before the UI started come from the snapshot, once", () => {
    const req = { session: "s1", peer: { device_id: "x", name: "Phone", platform: "android" as const }, code: "123456" };
    let s = fromSnapshot(emptyState(), { ...snap, pair_requests: [req] });
    expect(s.pairRequests).toEqual([req]);
    s = fromSnapshot(s, { ...snap, pair_requests: [req] });
    expect(s.pairRequests.length).toBe(1);
  });
});

describe("events without data ask for a snapshot", () => {
  test("needsSnapshot", () => {
    expect(needsSnapshot({ type: "peers_changed" })).toBe(true);
    expect(needsSnapshot({ type: "discovery_changed" })).toBe(true);
    expect(needsSnapshot({ type: "config_changed" })).toBe(true);
    expect(needsSnapshot({ type: "pair_result", peer: "x", ok: true })).toBe(true);
    expect(needsSnapshot({ type: "clip_received", clip: clip("a") })).toBe(false);
  });
});

describe("clipboard history", () => {
  test("newest first, no duplicates, capped by history_limit", () => {
    let s = fromSnapshot(emptyState(), snap);
    for (const id of ["a", "b", "c", "d"]) s = applyEvent(s, { type: "clip_received", clip: clip(id) });
    s = applyEvent(s, { type: "clip_sent", clip: clip("d") });
    expect(s.history.map((c) => c.id)).toEqual(["d", "c", "b"]);
  });
});

describe("transfers", () => {
  test("offer adds on top, progress and done update in place", () => {
    let s = fromSnapshot(emptyState(), snap);
    s = applyEvent(s, { type: "transfer_progress", transfer: transfer("t1", { state: "running" }, 10) });
    s = applyEvent(s, { type: "transfer_offer", transfer: transfer("t2", { state: "pending" }) });
    expect(s.transfers.map((t) => t.id)).toEqual(["t2", "t1"]);
    s = applyEvent(s, { type: "transfer_progress", transfer: transfer("t1", { state: "running" }, 60) });
    s = applyEvent(s, { type: "transfer_done", transfer: transfer("t2", { state: "done" }, 100) });
    expect(s.transfers.map((t) => t.id)).toEqual(["t2", "t1"]);
    expect(s.transfers[1].bytes_done).toBe(60);
    expect(activeTransfers(s).map((t) => t.id)).toEqual(["t1"]);
  });
  test("failed counts as finished", () => {
    let s = applyEvent(emptyState(), { type: "transfer_done", transfer: transfer("t", { state: "failed", reason: "x" }) });
    expect(activeTransfers(s)).toEqual([]);
  });
});

describe("pairing prompts", () => {
  test("pair_result removes the prompt of that peer", () => {
    let s = emptyState();
    s = applyEvent(s, { type: "pair_request", session: "s1", peer: { device_id: "x", name: "Phone", platform: "android" }, code: "1" });
    s = applyEvent(s, { type: "pair_request", session: "s1", peer: { device_id: "x", name: "Phone", platform: "android" }, code: "1" });
    expect(s.pairRequests.length).toBe(1);
    s = applyEvent(s, { type: "pair_result", peer: "x", ok: false });
    expect(s.pairRequests).toEqual([]);
  });
});

describe("warnings", () => {
  test("kept newest last, at most 5, dismissable", () => {
    let s = emptyState();
    for (let i = 0; i < 7; i++) s = applyEvent(s, { type: "warning", code: "c", message: "m" + i });
    expect(s.warnings.map((w) => w.message)).toEqual(["m2", "m3", "m4", "m5", "m6"]);
    s = dismissWarning(s, s.warnings[0].id);
    expect(s.warnings.length).toBe(4);
  });
});

describe("sortPeers", () => {
  test("paired online, then other online, then offline; by name", () => {
    const p = (name: string, paired: boolean, online: boolean) => ({
      device_id: name, name, platform: "linux" as const, paired, online, via: null, addr: null, last_seen: null, source: null,
    });
    const sorted = sortPeers([p("z", false, false), p("b", false, true), p("c", true, true), p("a", true, true), p("y", true, false)]);
    expect(sorted.map((x) => x.name)).toEqual(["a", "c", "b", "y", "z"]);
  });
});
