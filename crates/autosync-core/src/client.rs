//! HTTPS client used to call other devices (one TLS connection per request).
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Body;
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::identity::{fingerprint, Identity};
use crate::tls;
use crate::types::Hello;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Largest answer kept in memory. Without a pinned certificate the other end
/// can be anything on the network, and the only thing we ask it is `hello`.
const MAX_REPLY_UNPINNED: usize = 64 * 1024;
const MAX_REPLY: usize = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The device at this address is not the one we paired with.
    #[error("certificate does not match the paired device")]
    CertMismatch,
    #[error("connect: {0}")]
    Connect(String),
    #[error("timed out")]
    Timeout,
    #[error("tls: {0}")]
    Tls(String),
    #[error("http: {0}")]
    Http(String),
    #[error("status {0}: {1}")]
    Status(u16, String),
    #[error("bad response: {0}")]
    Decode(String),
}

pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
    /// DER certificate presented by the other device.
    pub peer_cert: Vec<u8>,
}

impl Resp {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ClientError> {
        serde_json::from_slice(&self.body).map_err(|e| ClientError::Decode(e.to_string()))
    }

    fn ok(self) -> Result<Resp, ClientError> {
        if (200..300).contains(&self.status) {
            Ok(self)
        } else {
            Err(ClientError::Status(self.status, String::from_utf8_lossy(&self.body).into_owned()))
        }
    }
}

#[derive(Clone)]
pub struct Client {
    identity: Identity,
    timeout: Duration,
}

impl Client {
    /// `timeout` bounds connect + TLS + a whole small request.
    pub fn new(identity: Identity, timeout: Duration) -> Client {
        Client { identity, timeout }
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Small request with an optional JSON/bytes body; whole call bounded by the timeout.
    pub async fn request(
        &self,
        addr: SocketAddr,
        expected: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Resp, ClientError> {
        self.request_with_timeout(addr, expected, method, path, body, Some(self.timeout)).await
    }

    pub async fn request_with_timeout(
        &self,
        addr: SocketAddr,
        expected: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        timeout: Option<Duration>,
    ) -> Result<Resp, ClientError> {
        let body = Full::new(Bytes::from(body.unwrap_or_default()));
        let fut = self.send(addr, expected, method, path, body);
        match timeout {
            Some(t) => tokio::time::timeout(t, fut).await.map_err(|_| ClientError::Timeout)?,
            None => fut.await,
        }
    }

    /// Streams `body` (used for file uploads). Only connecting is time-bounded.
    pub async fn send<B>(
        &self,
        addr: SocketAddr,
        expected: Option<&str>,
        method: &str,
        path: &str,
        body: B,
    ) -> Result<Resp, ClientError>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: Into<BoxError>,
    {
        let tcp = tokio::time::timeout(self.timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| ClientError::Timeout)?
            .map_err(|e| ClientError::Connect(e.to_string()))?;
        let _ = tcp.set_nodelay(true);
        set_keepalive(&tcp);
        let cfg = tls::client_config(&self.identity, expected.map(str::to_string))
            .map_err(|e| ClientError::Tls(e.to_string()))?;
        let tls = tokio::time::timeout(self.timeout, TlsConnector::from(cfg).connect(tls::server_name(), tcp))
            .await
            .map_err(|_| ClientError::Timeout)?
            .map_err(map_tls_error)?;
        let peer_cert = tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.as_ref().to_vec())
            .unwrap_or_default();

        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| ClientError::Http(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = hyper::Request::builder()
            .method(method)
            .uri(path)
            .header(hyper::header::HOST, "autosync.local")
            .header(hyper::header::CONTENT_TYPE, "application/json")
            .body(body)
            .map_err(|e| ClientError::Http(e.to_string()))?;
        let resp = sender.send_request(req).await.map_err(|e| ClientError::Http(e.to_string()))?;
        let status = resp.status().as_u16();
        let cap = if expected.is_some() { MAX_REPLY } else { MAX_REPLY_UNPINNED };
        let body = Limited::new(resp.into_body(), cap)
            .collect()
            .await
            .map_err(|e| ClientError::Http(e.to_string()))?
            .to_bytes()
            .to_vec();
        Ok(Resp { status, body, peer_cert })
    }

    /// `GET /v1/hello`; checks the answer really comes from the certificate owner.
    pub async fn hello(&self, addr: SocketAddr, expected: Option<&str>) -> Result<(Hello, Vec<u8>), ClientError> {
        let r = self.request(addr, expected, "GET", "/v1/hello", None).await?.ok()?;
        let mut hello: Hello = r.json()?;
        if fingerprint(&r.peer_cert) != hello.device_id {
            return Err(ClientError::Decode("hello device_id does not match certificate".into()));
        }
        hello.sanitize();
        Ok((hello, r.peer_cert))
    }

    pub async fn get_json<R: DeserializeOwned>(&self, addr: SocketAddr, expected: &str, path: &str) -> Result<R, ClientError> {
        self.request(addr, Some(expected), "GET", path, None).await?.ok()?.json()
    }

    pub async fn post_json<T: Serialize, R: DeserializeOwned>(
        &self,
        addr: SocketAddr,
        expected: &str,
        path: &str,
        body: &T,
    ) -> Result<R, ClientError> {
        let bytes = serde_json::to_vec(body).map_err(|e| ClientError::Decode(e.to_string()))?;
        let r = self.request(addr, Some(expected), "POST", path, Some(bytes)).await?.ok()?;
        if r.body.is_empty() {
            return serde_json::from_slice(b"null").map_err(|e| ClientError::Decode(e.to_string()));
        }
        r.json()
    }
}

fn map_tls_error(e: std::io::Error) -> ClientError {
    if let Some(inner) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        if matches!(inner, rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure)) {
            return ClientError::CertMismatch;
        }
        return ClientError::Tls(inner.to_string());
    }
    ClientError::Tls(e.to_string())
}

/// Detect dead peers during long uploads.
fn set_keepalive(tcp: &TcpStream) {
    let ka = socket2::TcpKeepalive::new().with_time(Duration::from_secs(15)).with_interval(Duration::from_secs(5));
    let _ = socket2::SockRef::from(tcp).set_tcp_keepalive(&ka);
}
