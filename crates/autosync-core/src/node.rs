//! `Node`: one running AutoSync device. The only entry point the app shell uses.
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::future::select_ok;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::client::{Client, ClientError};
use crate::clipboard::{ClipboardBackend, MemoryClipboard};
use crate::events::Event;
use crate::identity::Identity;
use crate::pairing::{
    decode_qr, encode_qr, new_nonce, pair_code, pair_commitment, parse_nonce, Outgoing, PairFinishBody, PairQr, PairResponseBody,
    PairRevealAnswer, PairRevealBody, PairSession, PairStartAnswer, PairStartBody, PendingPairs,
};
use crate::peers::PeerRegistry;
use crate::store::Store;
use crate::types::{
    now_millis, Config, Hello, KnownAddr, PairedPeer, PeerInfo, PeerView, Platform, Via, DEFAULT_PORT, PAIRING_MIN_PROTOCOL,
    PROTOCOL_VERSION,
};

/// A certificate mismatch is reported once per device in this window: the
/// packets that trigger the check can be sent by anyone on the network.
const MISMATCH_WARN_EVERY: Duration = Duration::from_secs(600);

/// How often `finish` is sent when no answer comes back at all.
const FINISH_TRIES: u32 = 4;

/// Delays; tests shorten them.
#[derive(Debug, Clone)]
pub struct Timing {
    /// How long a pairing code stays valid while the users compare it (Req 3.3).
    pub pair_timeout: Duration,
    /// Connect/TLS/small-request timeout.
    pub request_timeout: Duration,
    pub probe_interval: Duration,
    pub broadcast_interval: Duration,
    pub tailscale_interval: Duration,
    /// Clipboard polling period on desktop.
    pub clip_poll: Duration,
    /// File transfer reconnect: first wait, max wait, give up after.
    pub retry_base: Duration,
    pub retry_max: Duration,
    pub retry_total: Duration,
    /// How long an incoming file offer waits for the user.
    pub offer_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            pair_timeout: Duration::from_secs(60),
            request_timeout: Duration::from_secs(5),
            probe_interval: Duration::from_secs(10),
            broadcast_interval: Duration::from_secs(5),
            tailscale_interval: Duration::from_secs(15),
            clip_poll: Duration::from_millis(500),
            retry_base: Duration::from_secs(1),
            retry_max: Duration::from_secs(30),
            retry_total: Duration::from_secs(600),
            offer_timeout: Duration::from_secs(300),
        }
    }
}

/// Which discovery sources run (tests switch them individually).
#[derive(Debug, Clone, Default)]
pub struct DiscoveryOptions {
    pub mdns: bool,
    pub broadcast: bool,
    pub known_peers: bool,
    pub tailscale: bool,
    /// UDP port for broadcast; `None` = same number as the TCP port.
    pub udp_port: Option<u16>,
    /// Overrides where broadcasts are sent (tests).
    pub broadcast_targets: Option<Vec<SocketAddr>>,
    /// Overrides the `tailscale status` lookup (tests).
    pub tailscale_targets: Option<Vec<SocketAddr>>,
}

pub struct NodeOptions {
    pub data_dir: PathBuf,
    /// Overrides the configured device name (and saves it).
    pub device_name: Option<String>,
    /// Listen address; `::` = dual-stack (IPv4 + IPv6).
    pub bind: IpAddr,
    /// Overrides the configured port; `Some(0)` = any free port.
    pub port: Option<u16>,
    /// Overrides the addresses advertised in hello (tests).
    pub advertise: Option<Vec<IpAddr>>,
    pub clipboard: Arc<dyn ClipboardBackend>,
    /// Poll the clipboard (desktop). Android reads it only in the foreground.
    pub watch_clipboard: bool,
    /// Upload limit in bytes/s (None = unlimited).
    pub max_upload_rate: Option<u64>,
    pub timing: Timing,
    pub discovery: DiscoveryOptions,
}

impl NodeOptions {
    pub fn new(data_dir: PathBuf, clipboard: Arc<dyn ClipboardBackend>) -> Self {
        NodeOptions {
            data_dir,
            device_name: None,
            bind: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            port: None,
            advertise: None,
            clipboard,
            watch_clipboard: true,
            max_upload_rate: None,
            timing: Timing::default(),
            discovery: DiscoveryOptions::default(),
        }
    }

    /// Loopback only, random port, in-memory clipboard.
    pub fn for_tests(data_dir: PathBuf) -> Self {
        let mut o = NodeOptions::new(data_dir, Arc::new(MemoryClipboard::new()));
        o.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        o.port = Some(0);
        o.advertise = Some(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        o
    }
}

/// Shared state of a running node (used by the server handlers too).
pub struct Inner {
    pub identity: Identity,
    pub store: Store,
    pub registry: PeerRegistry,
    pub client: Client,
    pub pending: PendingPairs,
    pub port: u16,
    pub advertise: Option<Vec<IpAddr>>,
    pub timing: Timing,
    pub clipboard: Arc<dyn ClipboardBackend>,
    pub clip: Mutex<crate::clipboard::logic::ClipSync>,
    pub transfers: crate::transfer::Transfers,
    pub max_upload_rate: Option<u64>,
    pub cancel: CancellationToken,
    pub discovery: crate::discovery::DiscoveryState,
    /// Wakes loops that read the config when settings change.
    pub config_changed: tokio::sync::Notify,
    events: broadcast::Sender<Event>,
    warned: Mutex<HashMap<String, Instant>>,
}

impl Inner {
    pub fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    pub fn config(&self) -> Config {
        self.store.config()
    }

    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        match &self.advertise {
            Some(ips) => ips.iter().map(|ip| SocketAddr::new(*ip, self.port)).collect(),
            None => crate::addresses::advertised(self.port),
        }
    }

    pub fn hello(&self) -> Hello {
        Hello {
            device_id: self.identity.device_id.clone(),
            name: self.config().device_name,
            platform: Platform::current(),
            version: format!("{}/{}", PROTOCOL_VERSION, env!("CARGO_PKG_VERSION")),
            port: self.port,
            addresses: self.local_addrs(),
        }
    }

    pub fn is_paired(&self, id: &str) -> bool {
        self.store.peer(id).is_some()
    }

    /// Stores (or refreshes) a paired device and registers it as paired.
    pub fn save_paired(&self, hello: &Hello, cert_der: Vec<u8>, route: Option<SocketAddr>) -> Result<()> {
        let mut addrs: Vec<KnownAddr> = route
            .into_iter()
            .map(|a| KnownAddr { addr: a, via: Via::of(a.ip()), last_ok: Some(now_millis()) })
            .collect();
        addrs.extend(hello.addresses.iter().map(|a| KnownAddr { addr: *a, via: Via::of(a.ip()), last_ok: None }));
        let existing = self.store.peer(&hello.device_id);
        let peer = PairedPeer {
            device_id: hello.device_id.clone(),
            name: hello.name.clone(),
            platform: hello.platform,
            cert_der,
            known_addrs: crate::store::merge_addrs(&addrs, existing.as_ref().map(|p| &p.known_addrs[..]).unwrap_or(&[])),
            paired_at: existing.map(|p| p.paired_at).unwrap_or_else(now_millis),
        };
        self.store.upsert_peer(peer)?;
        self.registry.set_paired(
            PeerInfo { device_id: hello.device_id.clone(), name: hello.name.clone(), platform: hello.platform },
            true,
        );
        Ok(())
    }

    /// Removes a paired device (if it is one) and tells the UI.
    pub fn forget_paired(&self, id: &str) -> Result<()> {
        if let Some(p) = self.store.peer(id) {
            self.store.remove_peer(id)?;
            self.registry.set_paired(PeerInfo { device_id: p.device_id, name: p.name, platform: p.platform }, false);
            self.emit(Event::PeersChanged);
        }
        Ok(())
    }

    fn first_mismatch(&self, id: &str) -> bool {
        let mut w = self.warned.lock().unwrap();
        if w.get(id).is_some_and(|t| t.elapsed() < MISMATCH_WARN_EVERY) {
            return false;
        }
        w.insert(id.to_string(), Instant::now());
        true
    }

    /// Pinned hello to a known device at `addr`; updates registry and stored addresses.
    pub async fn probe(&self, id: &str, addr: SocketAddr, source: &str) -> Result<Hello, ClientError> {
        match self.client.hello(addr, Some(id)).await {
            Ok((hello, _)) => {
                if self.registry.on_hello(addr, &hello, source) {
                    self.emit(Event::PeersChanged);
                }
                if let Some(mut p) = self.store.peer(id) {
                    let mut fresh = vec![KnownAddr { addr, via: Via::of(addr.ip()), last_ok: Some(now_millis()) }];
                    fresh.extend(hello.addresses.iter().map(|a| KnownAddr { addr: *a, via: Via::of(a.ip()), last_ok: None }));
                    let merged = crate::store::merge_addrs(&fresh, &p.known_addrs);
                    if merged != p.known_addrs || p.name != hello.name {
                        p.known_addrs = merged;
                        p.name = hello.name.clone();
                        if let Err(e) = self.store.upsert_peer(p) {
                            log::warn!("save addresses: {e}");
                        }
                    }
                }
                self.warned.lock().unwrap().remove(id);
                crate::clipboard::net::flush_pending(self, id, addr).await;
                Ok(hello)
            }
            Err(e) => {
                if self.registry.on_probe_failed(id, addr) {
                    self.emit(Event::PeersChanged);
                }
                if matches!(e, ClientError::CertMismatch) && self.first_mismatch(id) {
                    let name = self.store.peer(id).map(|p| p.name).unwrap_or_else(|| id[..8.min(id.len())].to_string());
                    self.emit(Event::Warning {
                        code: "cert_mismatch".into(),
                        message: format!(
                            "Thiết bị ở {addr} xưng là \"{name}\" nhưng chứng chỉ không khớp — có thể bị giả mạo hoặc máy đó đã cài lại app. Hãy ghép đôi lại nếu cần."
                        ),
                    });
                }
                Err(e)
            }
        }
    }
}

pub struct Node {
    inner: Arc<Inner>,
}

impl Node {
    pub async fn start(opts: NodeOptions) -> Result<Node> {
        let store = Store::open(&opts.data_dir)?;
        let identity = Identity::load_or_create(&opts.data_dir)?;
        if let Some(name) = &opts.device_name {
            let mut c = store.config();
            if &c.device_name != name {
                c.device_name = name.clone();
                store.save_config(&c)?;
            }
        }
        let wanted = opts.port.unwrap_or_else(|| store.config().port);
        let listener = match bind(opts.bind, wanted) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("port {wanted} unavailable ({e}), using a free port");
                bind(opts.bind, 0).context("bind any port")?
            }
        };
        let port = listener.local_addr()?.port();

        let registry = PeerRegistry::new();
        for p in store.peers() {
            registry.set_paired(PeerInfo { device_id: p.device_id.clone(), name: p.name.clone(), platform: p.platform }, true);
        }
        let (events, _) = broadcast::channel(512);
        let inner = Arc::new(Inner {
            client: Client::new(identity.clone(), opts.timing.request_timeout),
            identity: identity.clone(),
            store,
            registry,
            pending: PendingPairs::default(),
            port,
            advertise: opts.advertise,
            timing: opts.timing,
            clip: Mutex::new(crate::clipboard::logic::ClipSync::new(identity.device_id.clone())),
            clipboard: opts.clipboard,
            transfers: crate::transfer::Transfers::default(),
            max_upload_rate: opts.max_upload_rate,
            cancel: CancellationToken::new(),
            discovery: crate::discovery::DiscoveryState::default(),
            config_changed: tokio::sync::Notify::new(),
            events,
            warned: Mutex::new(HashMap::new()),
        });
        tokio::spawn(crate::server::serve(listener, inner.clone(), inner.cancel.clone()));
        crate::discovery::start(inner.clone(), opts.discovery);
        if opts.watch_clipboard {
            crate::clipboard::net::start_watcher(inner.clone());
        }
        Ok(Node { inner })
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn device_id(&self) -> String {
        self.inner.identity.device_id.clone()
    }

    pub fn hello(&self) -> Hello {
        self.inner.hello()
    }

    pub fn config(&self) -> Config {
        self.inner.config()
    }

    pub async fn shutdown(self) {
        self.inner.cancel.cancel();
        // Let the accept loop drop the listener.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    /// Paired devices plus strangers currently online.
    pub fn peers(&self) -> Vec<PeerView> {
        self.inner.registry.snapshot()
    }

    pub fn paired_peers(&self) -> Vec<PairedPeer> {
        self.inner.store.peers()
    }

    /// "Thêm bằng IP": `ip`, `ip:port`, `host`, `host:port` (MagicDNS names work).
    pub async fn add_manual_address(&self, input: &str) -> Result<PeerView> {
        let candidates = resolve(input).await?;
        let client = &self.inner.client;
        let tries = candidates.into_iter().map(|a| Box::pin(async move { client.hello(a, None).await.map(|h| (a, h)) }));
        let ((addr, (hello, _)), _) = select_ok(tries).await.map_err(|e| anyhow!("không kết nối được tới {input}: {e}"))?;
        if hello.device_id == self.device_id() {
            bail!("đây là chính máy này");
        }
        let source = "manual";
        if self.inner.is_paired(&hello.device_id) {
            let _ = self.inner.probe(&hello.device_id, addr, source).await;
        } else if self.inner.registry.on_hello(addr, &hello, source) {
            self.inner.emit(Event::PeersChanged);
        }
        self.inner.registry.view(&hello.device_id).ok_or_else(|| anyhow!("peer vanished"))
    }

    /// Starts pairing with the device at `addr`. Show `code`, let the user
    /// compare it with the other screen, then call [`Node::confirm_pair`]; the
    /// outcome arrives as [`Event::PairResult`].
    pub async fn request_pair(&self, addr: SocketAddr) -> Result<PairSession> {
        self.request_pair_inner(addr, None).await
    }

    /// Pairs with the device described by a scanned QR code (pinned fingerprint).
    pub async fn pair_from_qr(&self, qr: &str) -> Result<PairSession> {
        let q: PairQr = decode_qr(qr)?;
        let client = &self.inner.client;
        let id = q.device_id.clone();
        let tries = q.addresses.iter().map(|a| {
            let id = id.clone();
            Box::pin(async move { client.hello(*a, Some(&id)).await.map(|_| *a) })
        });
        let (addr, _) = select_ok(tries).await.map_err(|e| anyhow!("không kết nối được tới máy trong mã QR: {e}"))?;
        let session = self.request_pair_inner(addr, Some(id)).await?;
        // The QR already told us which certificate to expect: nothing left to compare on this side.
        self.confirm_pair(&session.session, true);
        Ok(session)
    }

    async fn request_pair_inner(&self, addr: SocketAddr, expected: Option<String>) -> Result<PairSession> {
        let inner = &self.inner;
        let (hello, cert) = inner.client.hello(addr, expected.as_deref()).await?;
        let me = inner.identity.device_id.as_str();
        if hello.device_id == me {
            bail!("đây là chính máy này");
        }
        if hello.protocol() < PAIRING_MIN_PROTOCOL {
            bail!("{} đang chạy bản AutoSync cũ — hãy cập nhật AutoSync trên máy đó rồi ghép đôi lại", hello.name);
        }
        if inner.registry.on_hello(addr, &hello, "manual") {
            inner.emit(Event::PeersChanged);
        }
        // From here on every request is pinned to the certificate that answered the hello.
        let id = hello.device_id.clone();
        let start: PairStartAnswer = inner
            .client
            .post_json(addr, &id, "/v1/pair/start", &PairStartBody { hello: inner.hello() })
            .await
            .map_err(|e| match e {
                ClientError::Status(429, _) => anyhow!("{} đang có quá nhiều yêu cầu ghép đôi chờ trả lời — thử lại sau ít phút", hello.name),
                e => anyhow!(e),
            })?;
        let nonce = new_nonce();
        let reveal = PairRevealBody { session: start.session.clone(), nonce: hex::encode(nonce) };
        let answer: PairRevealAnswer = inner.client.post_json(addr, &id, "/v1/pair/reveal", &reveal).await?;
        // The other side must open the commitment it made before it saw our nonce.
        let Some(theirs) = parse_nonce(&answer.nonce).filter(|n| pair_commitment(me, &id, n) == start.commitment) else {
            bail!("{} trả lời sai ở bước xác thực ghép đôi", hello.name);
        };
        let code = pair_code(me, &id, &nonce, &theirs);
        let peer = PeerInfo { device_id: id, name: hello.name.clone(), platform: hello.platform };
        let outgoing = Outgoing { addr, peer: hello, cert, remote_session: start.session };
        let session = inner.pending.open_outgoing(outgoing, inner.timing.pair_timeout);
        Ok(PairSession { session, peer, code, verified: expected.is_some() })
    }

    /// The local user's verdict on a pairing started here: the code matches
    /// the other screen (`true`) or it does not / they changed their mind.
    pub fn confirm_pair(&self, session: &str, confirmed: bool) {
        let inner = self.inner.clone();
        if confirmed {
            let Some(o) = inner.pending.confirm_outgoing(session) else { return };
            let session = session.to_string();
            let body = finish_body(&o, true);
            let cancel = finish_body(&o, false);
            tokio::spawn(async move {
                let id = o.peer.device_id.clone();
                // The other side answers when its user did, at the latest when the code expires.
                let wait = inner.timing.pair_timeout + inner.timing.request_timeout + Duration::from_secs(5);
                let mut tries = 0;
                let res = loop {
                    tries += 1;
                    let r = inner.client.request_with_timeout(o.addr, Some(&id), "POST", "/v1/pair/finish", Some(body.clone()), Some(wait)).await;
                    // No answer is not a "no": the other side may have agreed and saved
                    // us, with only its answer lost. It keeps that answer for a while.
                    let lost = matches!(r, Err(ClientError::Connect(_) | ClientError::Timeout | ClientError::Tls(_) | ClientError::Http(_)));
                    if !lost || tries == FINISH_TRIES || !inner.pending.is_outgoing(&session) {
                        break r;
                    }
                    tokio::time::sleep(Duration::from_millis(500) * tries).await;
                };
                let theirs = match res {
                    Ok(r) if r.status == 200 => match r.json::<PairResponseBody>() {
                        Ok(PairResponseBody { accepted: true, hello: Some(h) }) if h.device_id == id => Some(h),
                        _ => None,
                    },
                    _ => None,
                };
                // Cancelled here in the meantime: that already reported the result.
                if inner.pending.close_outgoing(&session).is_none() {
                    return;
                }
                let ok = match theirs {
                    Some(mut h) => {
                        h.sanitize();
                        inner.save_paired(&h, o.cert, Some(o.addr)).is_ok()
                    }
                    None => false,
                };
                inner.emit(Event::PairResult { peer: id.clone(), ok });
                inner.emit(Event::PeersChanged);
                if !ok {
                    // Best effort: if the other side did save us, it takes that back.
                    let _ = inner.client.request(o.addr, Some(&id), "POST", "/v1/pair/finish", Some(cancel)).await;
                }
            });
        } else if let Some(o) = inner.pending.close_outgoing(session) {
            inner.emit(Event::PairResult { peer: o.peer.device_id.clone(), ok: false });
            let body = finish_body(&o, false);
            tokio::spawn(async move {
                // Best effort: the other device takes its prompt down, or the pairing back.
                let _ = inner.client.request(o.addr, Some(&o.peer.device_id), "POST", "/v1/pair/finish", Some(body)).await;
            });
        }
    }

    /// Requests from other devices still waiting for the local user's answer.
    pub fn pair_requests(&self) -> Vec<crate::pairing::PairPrompt> {
        self.inner.pending.prompts()
    }

    /// The local user's answer to another device's request ([`Event::PairRequest`]).
    pub fn respond_pair(&self, session: &str, accept: bool) {
        if let Some(peer) = self.inner.pending.answer(session, accept) {
            if !accept {
                self.inner.emit(Event::PairResult { peer, ok: false });
            }
        }
    }

    pub fn unpair(&self, id: &str) -> Result<()> {
        self.inner.forget_paired(id)
    }

    /// Pinned hello to a paired device at `addr` (also used by discovery).
    pub async fn probe_peer(&self, id: &str, addr: SocketAddr) -> Result<(), ClientError> {
        self.inner.probe(id, addr, "known").await.map(|_| ())
    }

    /// Port of the broadcast socket, when that source runs.
    pub fn udp_port(&self) -> Option<u16> {
        self.inner.discovery.udp_port()
    }

    pub fn discovery_status(&self) -> Vec<crate::discovery::SourceStatus> {
        self.inner.discovery.snapshot()
    }

    /// Saves settings and applies them right away (a new port needs a restart).
    pub fn set_config(&self, c: Config) -> Result<()> {
        self.inner.store.save_config(&c)?;
        self.inner.config_changed.notify_waiters();
        self.inner.emit(Event::ConfigChanged);
        Ok(())
    }

    /// "Gửi clipboard": sends the current clipboard to every paired device.
    pub async fn send_clipboard_now(&self) -> Result<crate::types::ClipItem> {
        crate::clipboard::net::send_now(&self.inner).await
    }

    /// Reads the clipboard once and syncs it if it changed (Android foreground).
    pub async fn poll_clipboard(&self) {
        crate::clipboard::net::poll_once(&self.inner).await
    }

    /// Puts a history item back on this device's clipboard.
    pub fn copy_from_history(&self, id: &str) -> Result<()> {
        let Some(item) = self.inner.store.clip(id)? else { bail!("không tìm thấy mục này trong lịch sử") };
        self.inner.clipboard.write(&item.content)
    }

    /// Newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<crate::types::ClipItem>> {
        self.inner.store.history(limit)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.inner.store.clear_history()
    }

    /// Sends files and folders to a paired device. Progress arrives as events.
    pub async fn send_files(&self, to: &str, paths: Vec<PathBuf>) -> Result<uuid::Uuid> {
        crate::transfer::send::start(self.inner.clone(), to, paths).await
    }

    /// Answer to an incoming offer (when auto-accept is off).
    pub fn respond_transfer(&self, id: &str, accept: bool) {
        if let Ok(id) = uuid::Uuid::parse_str(id) {
            crate::transfer::recv::respond(&self.inner, &id, accept);
        }
    }

    /// Cancels on this side and tells the other side.
    pub fn cancel_transfer(&self, id: &str) {
        let Ok(tid) = uuid::Uuid::parse_str(id) else { return };
        let Some(peer) = crate::transfer::cancel_local(&self.inner, &tid) else { return };
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let mut addrs: Vec<SocketAddr> = inner.registry.best_addr(&peer).into_iter().collect();
            addrs.extend(inner.registry.routes(&peer));
            for a in addrs {
                let path = format!("/v1/transfers/{tid}");
                if inner.client.request(a, Some(&peer), "DELETE", &path, None).await.is_ok() {
                    break;
                }
            }
        });
    }

    /// Newest first.
    pub fn transfers(&self) -> Vec<crate::types::TransferView> {
        self.inner.transfers.list()
    }

    pub fn qr_payload(&self) -> String {
        encode_qr(&PairQr {
            device_id: self.device_id(),
            name: self.config().device_name,
            addresses: self.inner.local_addrs(),
        })
    }
}

fn finish_body(o: &Outgoing, confirmed: bool) -> Vec<u8> {
    serde_json::to_vec(&PairFinishBody { session: o.remote_session.clone(), confirmed }).unwrap_or_default()
}

fn bind(ip: IpAddr, port: u16) -> std::io::Result<TcpListener> {
    let addr = SocketAddr::new(ip, port);
    let domain = if ip.is_ipv6() { socket2::Domain::IPV6 } else { socket2::Domain::IPV4 };
    let s = socket2::Socket::new(domain, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    if ip.is_ipv6() {
        // Dual-stack: also accept IPv4 (mapped) connections.
        let _ = s.set_only_v6(false);
    }
    #[cfg(unix)]
    s.set_reuse_address(true)?;
    s.set_nonblocking(true)?;
    s.bind(&addr.into())?;
    s.listen(128)?;
    TcpListener::from_std(s.into())
}

/// Parses user input into candidate socket addresses.
async fn resolve(input: &str) -> Result<Vec<SocketAddr>> {
    let s = input.trim();
    if s.is_empty() {
        bail!("chưa nhập địa chỉ");
    }
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(vec![a]);
    }
    if let Ok(ip) = s.trim_matches(['[', ']']).parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, DEFAULT_PORT)]);
    }
    let with_port = if s.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) {
        s.to_string()
    } else {
        format!("{s}:{DEFAULT_PORT}")
    };
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host(with_port).await.with_context(|| format!("không tìm thấy {s}"))?.collect();
    if addrs.is_empty() {
        bail!("không tìm thấy {s}");
    }
    Ok(addrs)
}
