//! Shared data models (see design.md → Data Models).
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// SHA-256 hex fingerprint of a device certificate.
pub type DeviceId = String;

pub const DEFAULT_PORT: u16 = 47820;
/// 2: pairing uses the commit–reveal handshake (see `pairing.rs`).
pub const PROTOCOL_VERSION: &str = "2";
/// Devices older than this cannot take part in the pairing handshake.
pub const PAIRING_MIN_PROTOCOL: u32 = 2;
pub const MAX_NAME_CHARS: usize = 64;
/// Same cap as the stored address list.
pub const MAX_HELLO_ADDRS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Linux,
    Windows,
    Macos,
    Android,
    Unknown,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(target_os = "android") {
            Platform::Android
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Macos
        } else {
            Platform::Unknown
        }
    }
}

/// How a peer is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Lan,
    Tailscale,
}

impl Via {
    /// 100.64.0.0/10 (CGNAT range used by Tailscale) or fd7a:115c:a1e0::/48 → Tailscale.
    pub fn of(ip: IpAddr) -> Via {
        let ts = match ip {
            IpAddr::V4(v4) => {
                let o = v4.octets();
                o[0] == 100 && (o[1] & 0b1100_0000) == 0b0100_0000
            }
            IpAddr::V6(v6) => {
                let s = v6.segments();
                s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
            }
        };
        if ts {
            Via::Tailscale
        } else {
            Via::Lan
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device_name: String,
    pub port: u16,
    pub download_dir: PathBuf,
    pub clipboard_sync: bool,
    pub auto_accept_from_paired: bool,
    pub max_clip_bytes: u64,
    pub history_limit: usize,
    pub tailscale_discovery: bool,
    /// Desktop: start at login. Android: keep foreground service running.
    pub autostart: bool,
    pub background_service: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            device_name: default_device_name(),
            port: DEFAULT_PORT,
            download_dir: default_download_dir(),
            clipboard_sync: true,
            auto_accept_from_paired: true,
            max_clip_bytes: 20 * 1024 * 1024,
            history_limit: 200,
            tailscale_discovery: true,
            autostart: true,
            background_service: true,
        }
    }
}

fn default_device_name() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .filter(|h| !h.is_empty() && h != "localhost")
        .unwrap_or_else(|| format!("{:?}-device", Platform::current()).to_lowercase())
}

fn default_download_dir() -> PathBuf {
    if cfg!(target_os = "android") {
        return PathBuf::from("/storage/emulated/0/Download");
    }
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("Downloads"))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnownAddr {
    pub addr: SocketAddr,
    pub via: Via,
    /// Unix millis of the last successful contact.
    pub last_ok: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedPeer {
    pub device_id: DeviceId,
    pub name: String,
    pub platform: Platform,
    #[serde(with = "b64")]
    pub cert_der: Vec<u8>,
    pub known_addrs: Vec<KnownAddr>,
    pub paired_at: i64,
}

/// Answer of `GET /v1/hello`, also used as the broadcast payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub device_id: DeviceId,
    pub name: String,
    pub platform: Platform,
    pub version: String,
    pub port: u16,
    pub addresses: Vec<SocketAddr>,
}

impl Hello {
    /// Protocol number at the start of `version` ("2/0.1.0" → 2).
    pub fn protocol(&self) -> u32 {
        self.version.split('/').next().and_then(|p| p.parse().ok()).unwrap_or(0)
    }

    /// A hello comes from the network, possibly from a device that is not
    /// paired: bound what reaches the UI, notifications and `peers.json`.
    pub fn sanitize(&mut self) {
        self.name = clean_name(&self.name);
        self.version = self.version.chars().filter(|c| !c.is_control()).take(32).collect();
        self.addresses.truncate(MAX_HELLO_ADDRS);
    }
}

/// 64 lowercase hex digits, as produced by `identity::fingerprint`.
pub fn is_device_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Device name fit for display: no control or text-direction characters
/// (they can make one name look like another), at most [`MAX_NAME_CHARS`].
pub fn clean_name(s: &str) -> String {
    let bidi = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let kept: String = s.chars().filter(|c| !c.is_control() && !bidi(*c)).take(MAX_NAME_CHARS).collect();
    match kept.trim() {
        "" => "?".to_string(),
        t => t.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub device_id: DeviceId,
    pub name: String,
    pub platform: Platform,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerView {
    pub device_id: DeviceId,
    pub name: String,
    pub platform: Platform,
    pub paired: bool,
    pub online: bool,
    pub via: Option<Via>,
    pub addr: Option<SocketAddr>,
    /// Unix millis of last successful contact.
    pub last_seen: Option<i64>,
    /// Discovery source that found it (mdns, broadcast, known, tailscale, manual).
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ClipContent {
    Text { text: String },
    Image {
        #[serde(with = "b64")]
        png: Vec<u8>,
        width: u32,
        height: u32,
    },
}

impl ClipContent {
    pub fn byte_len(&self) -> u64 {
        match self {
            ClipContent::Text { text } => text.len() as u64,
            ClipContent::Image { png, .. } => png.len() as u64,
        }
    }

    /// BLAKE3 hex of the content (kind-tagged).
    pub fn hash(&self) -> String {
        let mut h = blake3::Hasher::new();
        match self {
            ClipContent::Text { text } => {
                h.update(b"text:");
                h.update(text.as_bytes());
            }
            ClipContent::Image { png, .. } => {
                h.update(b"image:");
                h.update(png);
            }
        }
        h.finalize().to_hex().to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipItem {
    pub id: Uuid,
    pub origin: DeviceId,
    pub created_at: i64,
    pub content: ClipContent,
    pub hash: String,
}

impl ClipItem {
    pub fn new(origin: DeviceId, content: ClipContent) -> ClipItem {
        let hash = content.hash();
        ClipItem { id: Uuid::new_v4(), origin, created_at: now_millis(), content, hash }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub file_id: u32,
    pub rel_path: String,
    pub size: u64,
    pub blake3: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferOffer {
    pub transfer_id: Uuid,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "reason", rename_all = "lowercase")]
pub enum TransferState {
    Pending,
    Running,
    /// Waiting to reconnect.
    Paused,
    Done,
    Failed(String),
    Cancelled,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferView {
    pub id: Uuid,
    pub peer: DeviceId,
    pub peer_name: String,
    pub direction: Direction,
    pub state: TransferState,
    pub files: Vec<FileEntry>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Bytes per second, smoothed.
    pub speed: u64,
    pub via: Option<Via>,
    /// Folder that holds the received files (receive side, when done).
    pub saved_to: Option<PathBuf>,
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// serde helper: bytes as base64 strings.
pub mod b64 {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}
