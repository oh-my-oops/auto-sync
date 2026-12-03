//! HTTPS API every device serves on its port (see design.md → HTTPS API).
//!
//! Each device is both a server (this file) and a client of the others:
//! there is no central server. TLS gives us the caller's certificate, so every
//! handler knows which device is calling; data endpoints require pairing.
//!
//! The port is reachable by anything on the network, so whatever a caller can
//! make us hold (connections, request bodies, pairing prompts) is bounded.
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::StreamExt;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

use crate::events::Event;
use crate::identity::fingerprint;
use crate::node::Inner;
use crate::pairing::{Completion, PairFinishBody, PairResponseBody, PairRevealAnswer, PairRevealBody, PairStartBody, Progress};
use crate::types::{ClipItem, DeviceId};

pub type AppState = Arc<Inner>;

/// Connections open at once, in total and per remote address.
pub const MAX_CONNECTIONS: usize = 256;
pub const MAX_CONNECTIONS_PER_IP: usize = 32;
/// Hello and pairing bodies are tiny, and their callers are not paired.
const MAX_OPEN_BODY: usize = 64 * 1024;
/// A file offer lists every file of a folder.
const MAX_OFFER_BODY: usize = 32 * 1024 * 1024;
/// An oversized clipboard item is read (and thrown away) up to here, so the
/// sender gets a proper answer instead of a broken connection.
const MAX_CLIP_DRAIN: u64 = 256 * 1024 * 1024;
/// A connection that sends no (complete) request is closed after this long.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Who is calling (from the TLS client certificate).
#[derive(Clone, Debug)]
pub struct Caller {
    pub device_id: Option<DeviceId>,
    pub cert_der: Option<Vec<u8>>,
    pub remote: SocketAddr,
}

pub fn router(state: AppState) -> Router {
    let open = Router::new()
        .route("/v1/hello", get(hello))
        .route("/v1/pair/start", post(pair_start))
        .route("/v1/pair/reveal", post(pair_reveal))
        .route("/v1/pair/finish", post(pair_finish))
        .layer(DefaultBodyLimit::max(MAX_OPEN_BODY));
    let offers = Router::new()
        .route("/v1/transfers", post(crate::transfer::recv::offer))
        .layer(DefaultBodyLimit::max(MAX_OFFER_BODY));
    // `clip` and `put` read their bodies themselves, against their own limits.
    let data = Router::new()
        .route("/v1/clip", post(clip))
        .route("/v1/transfers/{tid}", axum::routing::delete(crate::transfer::recv::delete))
        .route(
            "/v1/transfers/{tid}/{fid}",
            get(crate::transfer::recv::status).put(crate::transfer::recv::put),
        )
        .layer(DefaultBodyLimit::disable());
    let paired = offers.merge(data).layer(middleware::from_fn_with_state(state.clone(), require_paired));
    open.merge(paired).with_state(state)
}

/// Counts open connections so that one address cannot use them all up.
#[derive(Default)]
struct ConnLimiter {
    open: Mutex<(usize, HashMap<IpAddr, usize>)>,
}

struct ConnSlot {
    limiter: Arc<ConnLimiter>,
    ip: IpAddr,
}

impl ConnLimiter {
    fn acquire(self: &Arc<Self>, ip: IpAddr) -> Option<ConnSlot> {
        let mut g = self.open.lock().unwrap();
        let (total, per_ip) = &mut *g;
        let mine = per_ip.get(&ip).copied().unwrap_or(0);
        if *total >= MAX_CONNECTIONS || mine >= MAX_CONNECTIONS_PER_IP {
            return None;
        }
        per_ip.insert(ip, mine + 1);
        *total += 1;
        Some(ConnSlot { limiter: self.clone(), ip })
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        let mut g = self.limiter.open.lock().unwrap();
        let (total, per_ip) = &mut *g;
        *total = total.saturating_sub(1);
        if let Some(n) = per_ip.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                per_ip.remove(&self.ip);
            }
        }
    }
}

/// Accepts TLS connections until `cancel` fires.
pub async fn serve(listener: TcpListener, state: AppState, cancel: CancellationToken) {
    let acceptor = match crate::tls::server_config(&state.identity) {
        Ok(cfg) => TlsAcceptor::from(cfg),
        Err(e) => {
            log::error!("tls config: {e}");
            return;
        }
    };
    let app = router(state);
    let limiter = Arc::new(ConnLimiter::default());
    loop {
        let (tcp, remote) = tokio::select! {
            _ = cancel.cancelled() => break,
            r = listener.accept() => match r {
                Ok(x) => x,
                Err(e) => {
                    log::warn!("accept: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        // Over the limit: dropping the socket closes it.
        let Some(slot) = limiter.acquire(remote.ip().to_canonical()) else { continue };
        let _ = tcp.set_nodelay(true);
        let acceptor = acceptor.clone();
        let app = app.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let tls = match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await {
                Ok(Ok(t)) => t,
                _ => return,
            };
            let cert = tls.get_ref().1.peer_certificates().and_then(|c| c.first()).map(|c| c.as_ref().to_vec());
            let caller = Caller { device_id: cert.as_deref().map(fingerprint), cert_der: cert, remote };
            let svc = TowerToHyperService::new(app.layer(Extension(caller)));
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new()).header_read_timeout(HEADER_READ_TIMEOUT);
            let conn = http.serve_connection(TokioIo::new(tls), svc);
            tokio::select! {
                _ = conn => {}
                _ = cancel.cancelled() => {}
            }
        });
    }
}

async fn require_paired(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    req: Request,
    next: Next,
) -> Response {
    match caller.device_id.as_deref() {
        Some(id) if st.store.peer(id).is_some() => next.run(req).await,
        _ => (StatusCode::FORBIDDEN, "not paired").into_response(),
    }
}

/// A clipboard item from a paired device.
async fn clip(State(st): State<AppState>, Extension(caller): Extension<Caller>, req: Request) -> Response {
    let max = st.config().max_clip_bytes;
    // Room for base64 (images) or JSON escaping (text) on top of the content itself.
    let limit = max.saturating_mul(2).saturating_add(64 * 1024);
    let mut body: Vec<u8> = Vec::new();
    let mut seen: u64 = 0;
    let mut chunks = req.into_body().into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let Ok(chunk) = chunk else {
            return (StatusCode::BAD_REQUEST, "incomplete request").into_response();
        };
        seen = seen.saturating_add(chunk.len() as u64);
        if seen > limit.max(MAX_CLIP_DRAIN) {
            break;
        }
        if seen > limit {
            body = Vec::new();
        } else {
            body.extend_from_slice(&chunk);
        }
    }
    if seen > limit {
        return (StatusCode::PAYLOAD_TOO_LARGE, "clipboard item too large").into_response();
    }
    let Ok(item) = serde_json::from_slice::<ClipItem>(&body) else {
        return (StatusCode::BAD_REQUEST, "not a clipboard item").into_response();
    };
    // Nothing is relayed: an item always comes straight from the device that copied it.
    if Some(item.origin.as_str()) != caller.device_id.as_deref() {
        return (StatusCode::BAD_REQUEST, "origin is not the sender").into_response();
    }
    if item.hash != item.content.hash() {
        return (StatusCode::BAD_REQUEST, "hash mismatch").into_response();
    }
    if item.content.byte_len() > max {
        return Json(serde_json::json!({ "status": "too_large" })).into_response();
    }
    let status = crate::clipboard::net::on_remote(&st, item);
    Json(serde_json::json!({ "status": status })).into_response()
}

async fn hello(State(st): State<AppState>) -> Json<crate::types::Hello> {
    Json(st.hello())
}

fn refused() -> Response {
    Json(PairResponseBody { accepted: false, hello: None }).into_response()
}

/// Pairing, step 1: commit to our nonce. Nothing is shown yet.
async fn pair_start(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<PairStartBody>,
) -> Response {
    let (Some(fp), Some(cert)) = (caller.device_id.clone(), caller.cert_der.clone()) else {
        return (StatusCode::FORBIDDEN, "client certificate required").into_response();
    };
    let mut hello = body.hello;
    if hello.device_id != fp {
        return (StatusCode::BAD_REQUEST, "hello does not match certificate").into_response();
    }
    if fp == st.identity.device_id {
        return (StatusCode::BAD_REQUEST, "cannot pair with itself").into_response();
    }
    hello.sanitize();
    match st.pending.start(&fp, cert, hello, caller.remote.ip().to_canonical(), &st.identity.device_id) {
        Some(answer) => Json(answer).into_response(),
        None => (StatusCode::TOO_MANY_REQUESTS, "too many pairing requests").into_response(),
    }
}

/// Pairing, step 2: the caller's nonce fixes the code; show it and reveal ours.
async fn pair_reveal(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<PairRevealBody>,
) -> Response {
    let revealed = caller.device_id.as_deref().and_then(|fp| {
        st.pending.reveal(&body.session, fp, &body.nonce, &st.identity.device_id, st.timing.pair_timeout)
    });
    let Some(r) = revealed else {
        return (StatusCode::NOT_FOUND, "unknown pairing session").into_response();
    };
    st.emit(Event::PairRequest { session: body.session, peer: r.peer, code: r.code });
    Json(PairRevealAnswer { nonce: r.nonce }).into_response()
}

/// Pairing, step 3: the caller's user confirmed the code (or backed out).
/// Answers once our user decided; saves the pairing only if both agreed.
/// Asked again for a session that already ended in a pairing, it gives the
/// same answer: the first one may not have arrived.
async fn pair_finish(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Json(body): Json<PairFinishBody>,
) -> Response {
    let Some(fp) = caller.device_id.clone() else {
        return (StatusCode::FORBIDDEN, "client certificate required").into_response();
    };
    let gave_up = |st: &AppState| {
        if let Some(closed) = st.pending.close(&body.session, &fp) {
            if closed.undo {
                // We had saved the caller, but it never saved us: our answer did not
                // reach it, or its user cancelled at that very moment.
                let name = st.store.peer(&fp).map(|p| p.name).unwrap_or_default();
                if let Err(e) = st.forget_paired(&fp) {
                    log::warn!("undo pairing: {e}");
                }
                st.emit(Event::Warning {
                    code: "pair_cancelled".into(),
                    message: format!("Ghép đôi với \"{name}\" chưa xong: máy đó đã hủy hoặc không nhận được trả lời. Hãy ghép đôi lại."),
                });
            }
            if closed.shown || closed.undo {
                st.emit(Event::PairResult { peer: fp.clone(), ok: false });
            }
        }
        refused()
    };
    if !body.confirmed {
        return gave_up(&st);
    }
    match st.pending.progress(&body.session, &fp) {
        None => return (StatusCode::NOT_FOUND, "unknown pairing session").into_response(),
        Some(Progress::Done) => {}
        Some(Progress::Waiting(mut decision, deadline)) => {
            let accepted = match tokio::time::timeout_at(deadline, decision.wait_for(|d| d.is_some())).await {
                Ok(Ok(d)) => *d == Some(true),
                _ => false,
            };
            if !accepted {
                return gave_up(&st);
            }
        }
    }
    let fresh = !st.is_paired(&fp);
    let from = caller.remote.ip();
    let done = st.pending.complete(&body.session, &fp, fresh, st.timing.pair_timeout, |hello, cert| {
        let route = SocketAddr::new(from, hello.port);
        match st.save_paired(hello, cert.to_vec(), Some(route)) {
            Ok(()) => {
                st.registry.on_hello(route, hello, "pair");
                true
            }
            Err(e) => {
                log::error!("save paired peer: {e}");
                false
            }
        }
    });
    let accepted = || Json(PairResponseBody { accepted: true, hello: Some(st.hello()) }).into_response();
    match done {
        Some(Completion::Saved) => {
            st.emit(Event::PairResult { peer: fp, ok: true });
            st.emit(Event::PeersChanged);
            accepted()
        }
        // Unless our user removed the device again since.
        Some(Completion::Already) if st.is_paired(&fp) => accepted(),
        Some(Completion::Failed) => {
            st.emit(Event::PairResult { peer: fp, ok: false });
            (StatusCode::INTERNAL_SERVER_ERROR, "storage error").into_response()
        }
        // A cancel from the caller closed the session meanwhile.
        _ => refused(),
    }
}
