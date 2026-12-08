//! Pairing: Bluetooth-style numeric comparison and the QR payload.
//!
//! Both screens show six digits derived from both certificate fingerprints
//! *and* a fresh nonce from each side. The responder commits to its nonce
//! before it learns the initiator's, so nobody can steer the code: a man in
//! the middle (who necessarily shows a different certificate to each side)
//! gets two unrelated codes and cannot retry without a new prompt appearing.
//! A code made from the fingerprints alone would not do: fingerprints are
//! public, so matching certificates could be searched for offline.
//!
//! ```text
//! A → B  POST /v1/pair/start   { hello }               → { session, commitment }
//! A → B  POST /v1/pair/reveal  { session, nonce }      → { nonce }   both show the code
//! A → B  POST /v1/pair/finish  { session, confirmed }  → { accepted, hello }
//! ```
//!
//! A sends `finish` once its own user confirmed the code (or backed out); B
//! answers when its user did. The pairing is saved only when both agreed.
//!
//! B's "accepted" can get lost on the way, after B has saved A. So B keeps the
//! answer for a while and A asks again when none arrived; and if A gives up or
//! cancels after all, B takes the pairing back.
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::types::{is_device_id, DeviceId, Hello, PeerInfo};

const QR_PREFIX: &str = "autosync:pair:";

pub const NONCE_LEN: usize = 32;
pub type Nonce = [u8; NONCE_LEN];

/// Incoming requests open at once, in total and per remote address: anyone
/// on the network may send one, and each puts a prompt on the screen.
pub const MAX_PENDING: usize = 8;
pub const MAX_PENDING_PER_IP: usize = 2;

/// `reveal` follows `start` at once on an honest device.
const REVEAL_WITHIN: Duration = Duration::from_secs(15);

/// How much longer than the code itself a finished pairing keeps answering
/// `finish`: the initiator may still be waiting for an answer that got lost.
const FINISH_REPLAY_EXTRA: Duration = Duration::from_secs(30);

pub fn new_nonce() -> Nonce {
    let mut n = [0u8; NONCE_LEN];
    rand::rngs::OsRng.fill_bytes(&mut n);
    n
}

pub fn parse_nonce(hex_str: &str) -> Option<Nonce> {
    hex::decode(hex_str).ok()?.try_into().ok()
}

fn digest(domain: &[u8], initiator: &str, responder: &str, nonces: &[&Nonce]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain);
    for id in [initiator, responder] {
        h.update((id.len() as u32).to_be_bytes());
        h.update(id.as_bytes());
    }
    for n in nonces {
        h.update(n);
    }
    h.finalize().into()
}

/// What the responder sends before it learns the initiator's nonce.
pub fn pair_commitment(initiator: &str, responder: &str, responder_nonce: &Nonce) -> String {
    hex::encode(digest(b"autosync/pair/commit/v2", initiator, responder, &[responder_nonce]))
}

/// Six digits shown on both screens.
pub fn pair_code(initiator: &str, responder: &str, initiator_nonce: &Nonce, responder_nonce: &Nonce) -> String {
    let d = digest(b"autosync/pair/code/v2", initiator, responder, &[initiator_nonce, responder_nonce]);
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 1_000_000;
    format!("{n:06}")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairQr {
    #[serde(rename = "d")]
    pub device_id: DeviceId,
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "a")]
    pub addresses: Vec<SocketAddr>,
}

pub fn encode_qr(q: &PairQr) -> String {
    let json = serde_json::to_vec(q).expect("serializable");
    format!("{QR_PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
}

pub fn decode_qr(s: &str) -> Result<PairQr> {
    let Some(rest) = s.trim().strip_prefix(QR_PREFIX) else { bail!("not an AutoSync QR code") };
    let json = URL_SAFE_NO_PAD.decode(rest).map_err(|e| anyhow!("bad QR payload: {e}"))?;
    let q: PairQr = serde_json::from_slice(&json)?;
    if !is_device_id(&q.device_id) || q.addresses.is_empty() {
        bail!("incomplete QR payload");
    }
    Ok(q)
}

/// Returned to the requesting side: show `code` and ask the user to compare
/// it, then call `Node::confirm_pair`. The outcome arrives as a result event.
#[derive(Debug, Clone, Serialize)]
pub struct PairSession {
    pub session: String,
    pub peer: PeerInfo,
    pub code: String,
    /// The peer's certificate was already checked against a scanned QR code,
    /// so this side confirmed by itself; only the other user still has to accept.
    pub verified: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairStartBody {
    pub hello: Hello,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairStartAnswer {
    pub session: String,
    pub commitment: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairRevealBody {
    pub session: String,
    pub nonce: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairRevealAnswer {
    pub nonce: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairFinishBody {
    pub session: String,
    /// False: the initiator's user backed out.
    pub confirmed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PairResponseBody {
    pub accepted: bool,
    pub hello: Option<Hello>,
}

enum Stage {
    /// Committed to our nonce; the initiator's has not arrived yet.
    Started,
    /// Code on screen; the value is the local user's answer.
    Shown(watch::Sender<Option<bool>>),
    /// Both agreed and the device is saved. `fresh`: it was not paired before
    /// this session, so taking the pairing back means removing it.
    Done { fresh: bool },
}

struct Incoming {
    peer: DeviceId,
    cert: Vec<u8>,
    hello: Hello,
    from: IpAddr,
    nonce: Nonce,
    expires: Instant,
    stage: Stage,
    /// The code on screen, once revealed.
    code: String,
    /// Order of arrival.
    seq: u64,
}

impl Incoming {
    fn info(&self) -> PeerInfo {
        PeerInfo { device_id: self.peer.clone(), name: self.hello.name.clone(), platform: self.hello.platform }
    }

    /// Still waiting for something, so it counts against the limits.
    fn open(&self) -> bool {
        !matches!(self.stage, Stage::Done { .. })
    }
}

/// `reveal` succeeded: what to show and what to send back.
pub struct Revealed {
    pub peer: PeerInfo,
    pub code: String,
    pub nonce: String,
}

/// Another device's request waiting for the local user (as in [`crate::Event::PairRequest`]).
#[derive(Debug, Clone, Serialize)]
pub struct PairPrompt {
    pub session: String,
    pub peer: PeerInfo,
    pub code: String,
}

/// Where an incoming session stands when `finish` arrives.
pub enum Progress {
    /// The local user's answer (once given) and when the session ends.
    Waiting(watch::Receiver<Option<bool>>, Instant),
    /// Finished and saved earlier: the caller is asking again.
    Done,
}

/// Result of [`PendingPairs::complete`].
pub enum Completion {
    Saved,
    /// Saved by an earlier `finish` of the same session.
    Already,
    /// The pairing could not be stored.
    Failed,
}

/// An incoming session that just ended without (or after) pairing.
pub struct Closed {
    /// The code was on screen (the UI has a prompt to take down).
    pub shown: bool,
    /// The session had saved the device as newly paired: remove it again.
    pub undo: bool,
}

/// A pairing this device started.
#[derive(Clone)]
pub struct Outgoing {
    pub addr: SocketAddr,
    pub peer: Hello,
    pub cert: Vec<u8>,
    /// Session id on the other device.
    pub remote_session: String,
}

struct OutgoingEntry {
    info: Outgoing,
    expires: Instant,
    confirmed: bool,
}

/// Pairings in progress, in both directions.
#[derive(Default)]
pub struct PendingPairs {
    incoming: Mutex<HashMap<String, Incoming>>,
    outgoing: Mutex<HashMap<String, OutgoingEntry>>,
    seq: AtomicU64,
}

impl PendingPairs {
    /// `peer` (calling from `from`) wants to pair with us (`responder`).
    /// `None`: too many requests are open already.
    pub fn start(&self, peer: &str, cert: Vec<u8>, hello: Hello, from: IpAddr, responder: &str) -> Option<PairStartAnswer> {
        let mut m = self.incoming.lock().unwrap();
        let now = Instant::now();
        m.retain(|_, s| s.expires > now);
        if m.values().filter(|s| s.open() && s.from == from).count() >= MAX_PENDING_PER_IP {
            return None;
        }
        if m.values().filter(|s| s.open()).count() >= MAX_PENDING {
            // Full. A request that shows nothing yet costs its sender nothing to
            // keep open, so the oldest of those makes room: to hold a place, a
            // device has to put a prompt on our screen.
            let silent = m.iter().filter(|(_, s)| matches!(s.stage, Stage::Started)).min_by_key(|(_, s)| s.seq);
            let id = silent.map(|(id, _)| id.clone())?;
            m.remove(&id);
        }
        let nonce = new_nonce();
        let session = uuid::Uuid::new_v4().to_string();
        let commitment = pair_commitment(peer, responder, &nonce);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        m.insert(
            session.clone(),
            Incoming { peer: peer.to_string(), cert, hello, from, nonce, expires: now + REVEAL_WITHIN, stage: Stage::Started, code: String::new(), seq },
        );
        Some(PairStartAnswer { session, commitment })
    }

    /// The initiator's nonce fixes the code. Works once per session, so every
    /// code a caller learns is also a prompt on our screen.
    pub fn reveal(&self, session: &str, peer: &str, initiator_nonce: &str, responder: &str, ttl: Duration) -> Option<Revealed> {
        let theirs = parse_nonce(initiator_nonce)?;
        let mut m = self.incoming.lock().unwrap();
        let now = Instant::now();
        let s = m.get_mut(session).filter(|s| s.peer == peer && s.expires > now && matches!(s.stage, Stage::Started))?;
        s.stage = Stage::Shown(watch::channel(None).0);
        s.expires = now + ttl;
        s.code = pair_code(peer, responder, &theirs, &s.nonce);
        Some(Revealed { peer: s.info(), code: s.code.clone(), nonce: hex::encode(s.nonce) })
    }

    /// Prompts on screen that the local user has not answered yet, oldest first.
    pub fn prompts(&self) -> Vec<PairPrompt> {
        let m = self.incoming.lock().unwrap();
        let now = Instant::now();
        let mut open: Vec<_> = m
            .iter()
            .filter(|(_, s)| s.expires > now && matches!(&s.stage, Stage::Shown(d) if d.borrow().is_none()))
            .map(|(id, s)| (s.seq, PairPrompt { session: id.clone(), peer: s.info(), code: s.code.clone() }))
            .collect();
        open.sort_by_key(|(seq, _)| *seq);
        open.into_iter().map(|(_, p)| p).collect()
    }

    /// The local user answered a prompt. Returns the requesting device.
    pub fn answer(&self, session: &str, accept: bool) -> Option<DeviceId> {
        let mut m = self.incoming.lock().unwrap();
        let s = m.get(session).filter(|s| s.expires > Instant::now())?;
        let Stage::Shown(decision) = &s.stage else { return None };
        decision.send_replace(Some(accept));
        let peer = s.peer.clone();
        if !accept {
            m.remove(session);
        }
        Some(peer)
    }

    /// For `finish`: where the session of `peer` stands. `None` before a code was shown.
    pub fn progress(&self, session: &str, peer: &str) -> Option<Progress> {
        let m = self.incoming.lock().unwrap();
        let s = m.get(session).filter(|s| s.peer == peer && s.expires > Instant::now())?;
        match &s.stage {
            Stage::Shown(decision) => Some(Progress::Waiting(decision.subscribe(), s.expires)),
            Stage::Done { .. } => Some(Progress::Done),
            Stage::Started => None,
        }
    }

    /// Both users agreed: runs `save` and keeps the session as done for the
    /// code's lifetime `ttl` and a little more, to answer `finish` again.
    /// `save` runs under the lock, so a cancel from the caller comes either
    /// before it (nothing is saved) or after it (and is undone by `close`).
    pub fn complete(
        &self,
        session: &str,
        peer: &str,
        fresh: bool,
        ttl: Duration,
        save: impl FnOnce(&Hello, &[u8]) -> bool,
    ) -> Option<Completion> {
        let mut m = self.incoming.lock().unwrap();
        let now = Instant::now();
        let s = m.get_mut(session).filter(|s| s.peer == peer && s.expires > now)?;
        let agreed = match &s.stage {
            Stage::Done { .. } => return Some(Completion::Already),
            Stage::Shown(decision) => *decision.borrow() == Some(true),
            Stage::Started => false,
        };
        if !agreed {
            return None;
        }
        if !save(&s.hello, &s.cert) {
            m.remove(session);
            return Some(Completion::Failed);
        }
        s.stage = Stage::Done { fresh };
        s.expires = now + ttl + FINISH_REPLAY_EXTRA;
        Some(Completion::Saved)
    }

    /// Ends an incoming session of `peer`. `Some` exactly once per session.
    pub fn close(&self, session: &str, peer: &str) -> Option<Closed> {
        let mut m = self.incoming.lock().unwrap();
        if m.get(session)?.peer != peer {
            return None;
        }
        let s = m.remove(session)?;
        Some(match s.stage {
            Stage::Started => Closed { shown: false, undo: false },
            Stage::Shown(_) => Closed { shown: true, undo: false },
            Stage::Done { fresh } => Closed { shown: false, undo: fresh && s.expires > Instant::now() },
        })
    }

    /// Registers a pairing this device started; returns its local session id.
    pub fn open_outgoing(&self, info: Outgoing, ttl: Duration) -> String {
        let mut m = self.outgoing.lock().unwrap();
        let now = Instant::now();
        m.retain(|_, o| o.confirmed || o.expires > now);
        let session = uuid::Uuid::new_v4().to_string();
        m.insert(session.clone(), OutgoingEntry { info, expires: now + ttl, confirmed: false });
        session
    }

    /// The local user confirmed the code. `Some` once, and only in time.
    pub fn confirm_outgoing(&self, session: &str) -> Option<Outgoing> {
        let mut m = self.outgoing.lock().unwrap();
        let o = m.get_mut(session).filter(|o| !o.confirmed && o.expires > Instant::now())?;
        o.confirmed = true;
        Some(o.info.clone())
    }

    /// Not ended yet (by an answer or by the local user).
    pub fn is_outgoing(&self, session: &str) -> bool {
        self.outgoing.lock().unwrap().contains_key(session)
    }

    /// Ends an outgoing session. `Some` exactly once: whoever gets it reports the result.
    pub fn close_outgoing(&self, session: &str) -> Option<Outgoing> {
        self.outgoing.lock().unwrap().remove(session).map(|o| o.info)
    }
}
