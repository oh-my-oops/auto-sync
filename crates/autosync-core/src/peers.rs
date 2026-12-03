//! In-memory view of every device we know: online state and the best route.
//!
//! A route (address) is alive when its last hello succeeded and it has failed
//! fewer than [`OFFLINE_AFTER_FAILURES`] probes in a row since. A device is
//! online when any route is alive. LAN routes win over Tailscale routes.
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::RwLock;

use crate::types::{now_millis, DeviceId, Hello, PeerInfo, PeerView, Via};

pub const OFFLINE_AFTER_FAILURES: u32 = 3;

/// Strangers are not probed: they stay listed only while discovery keeps
/// hearing them (mDNS/broadcast repeat every few seconds).
pub const STRANGER_TTL_MS: i64 = 60_000;

/// Unpaired devices remembered at once: each one is whatever answered a hello
/// at an address somebody announced.
pub const MAX_STRANGERS: usize = 64;

#[derive(Debug, Clone)]
struct Route {
    via: Via,
    last_ok: Option<i64>,
    failures: u32,
}

impl Route {
    fn alive(&self) -> bool {
        self.last_ok.is_some() && self.failures < OFFLINE_AFTER_FAILURES
    }
}

#[derive(Debug, Clone)]
struct Entry {
    info: PeerInfo,
    paired: bool,
    routes: HashMap<SocketAddr, Route>,
    last_seen: Option<i64>,
    source: Option<String>,
}

impl Entry {
    fn best(&self) -> Option<(SocketAddr, &Route)> {
        self.routes
            .iter()
            .filter(|(_, r)| r.alive())
            // LAN first, then most recently confirmed.
            .max_by_key(|(_, r)| (r.via == Via::Lan, r.last_ok))
            .map(|(a, r)| (*a, r))
    }

    fn online(&self) -> bool {
        self.best().is_some()
    }

    /// What the UI cares about; used to detect changes.
    fn key(&self) -> (bool, Option<SocketAddr>, String, bool) {
        (self.online(), self.best().map(|b| b.0), self.info.name.clone(), self.paired)
    }

    fn view(&self) -> PeerView {
        let best = self.best();
        PeerView {
            device_id: self.info.device_id.clone(),
            name: self.info.name.clone(),
            platform: self.info.platform,
            paired: self.paired,
            online: best.is_some(),
            via: best.map(|(_, r)| r.via),
            addr: best.map(|(a, _)| a),
            last_seen: self.last_seen,
            source: self.source.clone(),
        }
    }
}

#[derive(Default)]
pub struct PeerRegistry {
    inner: RwLock<HashMap<DeviceId, Entry>>,
}

impl PeerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a device from the paired list (or updates its paired flag).
    pub fn set_paired(&self, info: PeerInfo, paired: bool) {
        let mut m = self.inner.write().unwrap();
        let e = m.entry(info.device_id.clone()).or_insert_with(|| Entry {
            info: info.clone(),
            paired,
            routes: HashMap::new(),
            last_seen: None,
            source: None,
        });
        e.info = info;
        e.paired = paired;
    }

    pub fn forget(&self, id: &str) {
        self.inner.write().unwrap().remove(id);
    }

    /// `from` answered (or announced) `hello`. Returns true if the UI should refresh.
    pub fn on_hello(&self, from: SocketAddr, hello: &Hello, source: &str) -> bool {
        let now = now_millis();
        let mut m = self.inner.write().unwrap();
        // An address answers for one device at a time: a reinstalled app (new
        // identity, same IP) must not leave its old identity listed.
        let mut emptied = Vec::new();
        for (id, e) in m.iter_mut().filter(|(id, _)| **id != hello.device_id) {
            if e.paired {
                if let Some(r) = e.routes.get_mut(&from) {
                    r.failures = OFFLINE_AFTER_FAILURES;
                }
            } else if e.routes.remove(&from).is_some() && e.routes.is_empty() {
                emptied.push(id.clone());
            }
        }
        for id in &emptied {
            m.remove(id);
        }
        if !m.contains_key(&hello.device_id) && m.values().filter(|e| !e.paired).count() >= MAX_STRANGERS {
            let oldest = m.iter().filter(|(_, e)| !e.paired).min_by_key(|(_, e)| e.last_seen).map(|(id, _)| id.clone());
            if let Some(id) = oldest {
                m.remove(&id);
            }
        }
        let info = PeerInfo { device_id: hello.device_id.clone(), name: hello.name.clone(), platform: hello.platform };
        let mut is_new = false;
        let e = m.entry(hello.device_id.clone()).or_insert_with(|| {
            is_new = true;
            Entry { info: info.clone(), paired: false, routes: HashMap::new(), last_seen: None, source: None }
        });
        let before = e.key();
        e.info = info;
        e.last_seen = Some(now);
        e.source = Some(source.to_string());
        let r = e.routes.entry(from).or_insert(Route { via: Via::of(from.ip()), last_ok: None, failures: 0 });
        r.last_ok = Some(now);
        r.failures = 0;
        is_new || !emptied.is_empty() || e.key() != before
    }

    /// A probe of `addr` for `id` failed. Returns true if the UI should refresh.
    pub fn on_probe_failed(&self, id: &str, addr: SocketAddr) -> bool {
        let mut m = self.inner.write().unwrap();
        let Some(e) = m.get_mut(id) else { return false };
        let before = e.key();
        if let Some(r) = e.routes.get_mut(&addr) {
            r.failures = r.failures.saturating_add(1);
        }
        e.key() != before
    }

    pub fn best_addr(&self, id: &str) -> Option<SocketAddr> {
        self.inner.read().unwrap().get(id).and_then(|e| e.best().map(|b| b.0))
    }

    pub fn is_online(&self, id: &str) -> bool {
        self.inner.read().unwrap().get(id).is_some_and(|e| e.online())
    }

    pub fn view(&self, id: &str) -> Option<PeerView> {
        self.inner.read().unwrap().get(id).map(|e| e.view())
    }

    /// Paired devices (online or not) and strangers heard from recently.
    pub fn snapshot(&self) -> Vec<PeerView> {
        self.snapshot_at(now_millis())
    }

    pub fn snapshot_at(&self, now: i64) -> Vec<PeerView> {
        let m = self.inner.read().unwrap();
        let fresh = |e: &Entry| e.last_seen.is_some_and(|t| now - t <= STRANGER_TTL_MS);
        let mut v: Vec<PeerView> = m.values().filter(|e| e.paired || (e.online() && fresh(e))).map(|e| e.view()).collect();
        v.sort_by(|a, b| (b.paired, b.online, &a.name).cmp(&(a.paired, a.online, &b.name)));
        v
    }

    /// Every address ever seen for `id` (alive or not).
    pub fn routes(&self, id: &str) -> Vec<SocketAddr> {
        self.inner.read().unwrap().get(id).map(|e| e.routes.keys().copied().collect()).unwrap_or_default()
    }
}
