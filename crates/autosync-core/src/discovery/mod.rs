//! Device discovery: five sources run side by side and feed the registry.
//!
//! | source      | how                                                     |
//! |-------------|---------------------------------------------------------|
//! | `mdns`      | `_autosync._tcp.local` advertise + browse               |
//! | `broadcast` | UDP hello to every subnet broadcast address, every 5 s  |
//! | `known`     | pinned `GET /v1/hello` to every stored address, 10 s    |
//! | `tailscale` | `tailscale status --json` → hello to online peers       |
//! | `manual`    | user typed an address / scanned a QR (always available) |
//!
//! A source that cannot start is marked failed; the others keep running.
pub mod broadcast;
pub mod known;
pub mod mdns;
pub mod tailscale;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::events::Event;
use crate::node::{DiscoveryOptions, Inner};
use crate::types::{DeviceId, DEFAULT_PORT};

pub const SOURCES: [&str; 5] = ["mdns", "broadcast", "known", "tailscale", "manual"];

/// Addresses checked at once on the word of mDNS/broadcast packets.
const MAX_ANNOUNCED_PROBES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "reason", rename_all = "lowercase")]
pub enum SourceState {
    Running,
    Disabled,
    Failed(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceStatus {
    pub name: String,
    pub state: SourceState,
    pub detail: Option<String>,
}

pub struct DiscoveryState {
    statuses: Mutex<Vec<SourceStatus>>,
    udp_port: Mutex<Option<u16>>,
    probing: Mutex<HashSet<SocketAddr>>,
}

impl Default for DiscoveryState {
    fn default() -> Self {
        let statuses = SOURCES
            .iter()
            .map(|n| SourceStatus {
                name: n.to_string(),
                state: if *n == "manual" { SourceState::Running } else { SourceState::Disabled },
                detail: None,
            })
            .collect();
        DiscoveryState { statuses: Mutex::new(statuses), udp_port: Mutex::new(None), probing: Mutex::new(HashSet::new()) }
    }
}

impl DiscoveryState {
    pub fn snapshot(&self) -> Vec<SourceStatus> {
        self.statuses.lock().unwrap().clone()
    }

    /// Returns true when something changed.
    pub fn set(&self, name: &str, state: SourceState, detail: Option<String>) -> bool {
        let mut st = self.statuses.lock().unwrap();
        match st.iter_mut().find(|s| s.name == name) {
            Some(s) if s.state != state || s.detail != detail => {
                s.state = state;
                s.detail = detail;
                true
            }
            _ => false,
        }
    }

    pub fn udp_port(&self) -> Option<u16> {
        *self.udp_port.lock().unwrap()
    }

    pub(crate) fn set_udp_port(&self, p: Option<u16>) {
        *self.udp_port.lock().unwrap() = p;
    }
}

pub(crate) fn set_status(inner: &Inner, name: &str, state: SourceState, detail: Option<String>) {
    if let SourceState::Failed(reason) = &state {
        log::warn!("discovery source {name} failed: {reason}");
    }
    if inner.discovery.set(name, state, detail) {
        inner.emit(Event::DiscoveryChanged);
    }
}

/// Starts every enabled source.
pub fn start(inner: Arc<Inner>, opts: DiscoveryOptions) {
    if opts.mdns {
        tokio::spawn(mdns::run(inner.clone()));
    }
    if opts.broadcast {
        broadcast::start(inner.clone(), opts.udp_port, opts.broadcast_targets.clone());
    }
    if opts.known_peers {
        tokio::spawn(known::run(inner.clone()));
    }
    if opts.tailscale {
        tokio::spawn(run_tailscale(inner, opts.tailscale_targets));
    }
}

/// Releases its address when the probe ends.
struct ProbeSlot {
    inner: Arc<Inner>,
    addr: SocketAddr,
}

impl Drop for ProbeSlot {
    fn drop(&mut self) {
        self.inner.discovery.probing.lock().unwrap().remove(&self.addr);
    }
}

/// mDNS or broadcast announced `addr`. Anyone on the network can send such
/// packets (with any source address), and each one makes us open a connection:
/// one check per address at a time and a bounded number overall.
pub(crate) fn on_announced(inner: &Arc<Inner>, addr: SocketAddr, claimed: DeviceId, source: &'static str) {
    if addr.port() == 0 || !crate::types::is_device_id(&claimed) {
        return;
    }
    {
        let mut probing = inner.discovery.probing.lock().unwrap();
        if probing.len() >= MAX_ANNOUNCED_PROBES || !probing.insert(addr) {
            return;
        }
    }
    let slot = ProbeSlot { inner: inner.clone(), addr };
    tokio::spawn(async move {
        on_candidate(&slot.inner, slot.addr, Some(claimed), source).await;
    });
}

/// A source saw something at `addr` (claiming to be `claimed`): confirm with a
/// real HTTPS hello before trusting it.
pub(crate) async fn on_candidate(inner: &Inner, addr: SocketAddr, claimed: Option<DeviceId>, source: &str) {
    if claimed.as_deref() == Some(inner.identity.device_id.as_str()) || inner.local_addrs().contains(&addr) {
        return;
    }
    if let Some(id) = claimed.as_deref().filter(|id| inner.is_paired(id)) {
        let _ = inner.probe(id, addr, source).await;
        return;
    }
    let hello = match inner.client.hello(addr, None).await {
        Ok((hello, _)) => hello,
        Err(e) => {
            log::debug!("{source}: {addr} không trả lời hello: {e}");
            return;
        }
    };
    if hello.device_id == inner.identity.device_id {
        return;
    }
    if inner.is_paired(&hello.device_id) {
        let _ = inner.probe(&hello.device_id, addr, source).await;
    } else if inner.registry.on_hello(addr, &hello, source) {
        log::debug!("{source}: máy lạ {} ({addr})", hello.name);
        inner.emit(Event::PeersChanged);
    }
}

async fn run_tailscale(inner: Arc<Inner>, fixed: Option<Vec<SocketAddr>>) {
    loop {
        if inner.config().tailscale_discovery {
            let port = if inner.config().port == 0 { DEFAULT_PORT } else { inner.config().port };
            let found = match &fixed {
                Some(t) => Ok((t.clone(), format!("{} máy", t.len()))),
                None => tailscale::query_status().await.map(|peers| {
                    let online = peers.iter().filter(|p| p.online).count();
                    (tailscale::probe_targets(&peers, port), format!("{} máy trong tailnet · {online} online", peers.len()))
                }),
            };
            match found {
                Ok((targets, detail)) => {
                    set_status(&inner, "tailscale", SourceState::Running, Some(detail));
                    let checks = targets.into_iter().map(|a| {
                        let inner = inner.clone();
                        async move { on_candidate(&inner, a, None, "tailscale").await }
                    });
                    futures_util::future::join_all(checks).await;
                }
                Err(e) => set_status(&inner, "tailscale", SourceState::Failed(e.to_string()), None),
            }
        } else {
            set_status(&inner, "tailscale", SourceState::Disabled, None);
        }
        tokio::select! {
            _ = inner.cancel.cancelled() => return,
            _ = inner.config_changed.notified() => {}
            _ = tokio::time::sleep(inner.timing.tailscale_interval) => {}
        }
    }
}
