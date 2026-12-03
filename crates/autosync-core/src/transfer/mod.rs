//! File transfer: registry of running transfers shared by both sides.
//!
//! Protocol (paired devices only):
//! 1. `POST /v1/transfers` — offer (paths, sizes, BLAKE3). Answer: accepted +
//!    bytes already received per file (for resume), rejected, or cancelled.
//! 2. `PUT /v1/transfers/{tid}/{fid}?offset=N` — stream a file from byte N.
//!    Answer: `done` (hash verified), `partial`, or `hash_mismatch`.
//! 3. `GET /v1/transfers/{tid}/{fid}` — bytes received so far.
//! 4. `DELETE /v1/transfers/{tid}` — cancel (either side may call the other).
//!
//! Resume works on `transfer_id`, not on a connection, so a transfer survives
//! a dropped link, a route change (LAN ↔ Tailscale) and a receiver restart
//! (the `.part` files on disk are the state).
pub mod paths;
pub mod recv;
pub mod send;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::events::Event;
use crate::node::Inner;
use crate::types::{FileEntry, TransferOffer, TransferState, TransferView};

const EMIT_EVERY: Duration = Duration::from_millis(100);
/// Finished transfers kept for the UI; older ones are forgotten.
const KEEP_FINISHED: usize = 200;

#[derive(Debug, Serialize, Deserialize)]
pub struct OfferBody {
    #[serde(flatten)]
    pub offer: TransferOffer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferAnswer {
    /// "accepted" | "rejected" | "cancelled"
    pub state: String,
    #[serde(default)]
    pub offsets: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutAnswer {
    /// "done" | "partial" | "hash_mismatch"
    pub status: String,
    pub received: u64,
}

pub(crate) struct RecvFile {
    pub entry: FileEntry,
    pub target: PathBuf,
    pub part: PathBuf,
    pub received: u64,
    pub done: bool,
    /// Bumped by each PUT; an older writer stops when it sees a newer one.
    pub gen: u64,
    pub hash_failures: u32,
}

pub(crate) struct Entry {
    pub view: TransferView,
    pub created: Instant,
    pub cancel: CancellationToken,
    /// Receive side: user decision (None = waiting).
    pub decision: Option<watch::Sender<Option<bool>>>,
    pub recv_files: Vec<RecvFile>,
    pub sources: Vec<PathBuf>,
    meter: Meter,
    last_emit: Option<Instant>,
}

impl Entry {
    pub fn new(view: TransferView) -> Entry {
        Entry {
            view,
            created: Instant::now(),
            cancel: CancellationToken::new(),
            decision: None,
            recv_files: Vec::new(),
            sources: Vec::new(),
            meter: Meter::default(),
            last_emit: None,
        }
    }
}

#[derive(Default)]
struct Meter {
    last: Option<(Instant, u64)>,
    speed: f64,
}

impl Meter {
    fn update(&mut self, bytes: u64) -> u64 {
        let now = Instant::now();
        match self.last {
            None => self.last = Some((now, bytes)),
            Some((t, b)) => {
                let dt = now.duration_since(t).as_secs_f64();
                if dt >= 0.2 {
                    let inst = bytes.saturating_sub(b) as f64 / dt;
                    self.speed = if self.speed == 0.0 { inst } else { self.speed * 0.6 + inst * 0.4 };
                    self.last = Some((now, bytes));
                }
            }
        }
        self.speed as u64
    }
}

pub fn is_final(s: &TransferState) -> bool {
    matches!(s, TransferState::Done | TransferState::Failed(_) | TransferState::Cancelled | TransferState::Rejected)
}

#[derive(Default)]
pub struct Transfers {
    map: Mutex<HashMap<Uuid, Entry>>,
}

impl Transfers {
    pub(crate) fn insert(&self, e: Entry) {
        let mut m = self.map.lock().unwrap();
        let mut finished: Vec<(Instant, Uuid)> =
            m.values().filter(|x| is_final(&x.view.state)).map(|x| (x.created, x.view.id)).collect();
        if finished.len() >= KEEP_FINISHED {
            finished.sort();
            for (_, id) in &finished[..=finished.len() - KEEP_FINISHED] {
                m.remove(id);
            }
        }
        m.insert(e.view.id, e);
    }

    pub(crate) fn with<R>(&self, id: &Uuid, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        self.map.lock().unwrap().get_mut(id).map(f)
    }

    pub fn view(&self, id: &Uuid) -> Option<TransferView> {
        self.with(id, |e| e.view.clone())
    }

    pub fn list(&self) -> Vec<TransferView> {
        let m = self.map.lock().unwrap();
        let mut v: Vec<(&Entry, TransferView)> = m.values().map(|e| (e, e.view.clone())).collect();
        v.sort_by(|a, b| b.0.created.cmp(&a.0.created));
        v.into_iter().map(|(_, v)| v).collect()
    }

    pub(crate) fn cancel_token(&self, id: &Uuid) -> Option<CancellationToken> {
        self.with(id, |e| e.cancel.clone())
    }
}

/// Changes a transfer and tells the UI. State changes are always emitted,
/// pure progress at most every [`EMIT_EVERY`].
pub(crate) fn update(inner: &Inner, id: &Uuid, f: impl FnOnce(&mut TransferView)) {
    let ev = inner.transfers.with(id, |e| {
        let before = e.view.state.clone();
        if is_final(&before) {
            return None;
        }
        f(&mut e.view);
        e.view.speed = if e.view.state == TransferState::Running { e.meter.update(e.view.bytes_done) } else { 0 };
        let changed = e.view.state != before;
        let due = e.last_emit.is_none_or(|t| t.elapsed() >= EMIT_EVERY);
        if !changed && !due {
            return None;
        }
        e.last_emit = Some(Instant::now());
        Some(event_for(&e.view))
    });
    if let Some(Some(ev)) = ev {
        inner.emit(ev);
    }
}

pub(crate) fn event_for(v: &TransferView) -> Event {
    let transfer = v.clone();
    if is_final(&v.state) {
        Event::TransferDone { transfer }
    } else if v.state == TransferState::Pending && v.direction == crate::types::Direction::Receive {
        Event::TransferOffer { transfer }
    } else {
        Event::TransferProgress { transfer }
    }
}

/// Cancels locally (both directions). Returns the peer to notify, if any.
pub(crate) fn cancel_local(inner: &Inner, id: &Uuid) -> Option<String> {
    let peer = inner.transfers.with(id, |e| {
        if is_final(&e.view.state) {
            return None;
        }
        e.cancel.cancel();
        if let Some(d) = &e.decision {
            let _ = d.send(Some(false));
        }
        for f in e.recv_files.iter_mut().filter(|f| !f.done) {
            f.gen += 1;
            let _ = std::fs::remove_file(&f.part);
        }
        Some(e.view.peer.clone())
    })??;
    update(inner, id, |v| v.state = TransferState::Cancelled);
    Some(peer)
}
