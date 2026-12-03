//! What a device on the same network (paired or not) must not be able to do
//! to us: use up memory, connections or disk, or read our files.
mod common;

use std::net::SocketAddr;
use std::time::Duration;

use autosync_core::client::Client;
use autosync_core::identity::Identity;
use autosync_core::peers::{PeerRegistry, MAX_STRANGERS};
use autosync_core::server::MAX_CONNECTIONS_PER_IP;
use autosync_core::transfer::paths::{sanitize_rel_path, validate_offer};
use autosync_core::{clean_name, is_device_id, ClipContent, ClipItem, FileEntry, Hello, PeerInfo, Platform};
use common::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

const T: Duration = Duration::from_secs(5);

fn client_of(t: &TestNode) -> Client {
    Client::new(Identity::load_or_create(&t.data_dir()).unwrap(), Duration::from_secs(3))
}

async fn post_clip(c: &Client, to: &TestNode, item: &ClipItem) -> (u16, String) {
    let body = serde_json::to_vec(item).unwrap();
    let r = c.request(to.addr(), Some(&to.id()), "POST", "/v1/clip", Some(body)).await.expect("request");
    (r.status, String::from_utf8_lossy(&r.body).into_owned())
}

fn text_clip(origin: &str, text: &str) -> ClipItem {
    ClipItem::new(origin.to_string(), ClipContent::Text { text: text.to_string() })
}

#[tokio::test]
async fn clip_must_come_from_the_device_that_sends_it() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let c = start("gamma").await;
    pair(&mut a, &mut b).await;
    let from_a = client_of(&a);

    let (status, _) = post_clip(&from_a, &b, &text_clip(&c.id(), "forged")).await;
    assert_eq!(status, 400, "a paired device cannot speak for another one");
    assert!(b.node.history(10).unwrap().is_empty());

    let (status, body) = post_clip(&from_a, &b, &text_clip(&a.id(), "real")).await;
    assert_eq!(status, 200);
    assert!(body.contains("applied"), "{body}");
}

#[tokio::test]
async fn clip_larger_than_the_receivers_limit_is_not_stored() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    pair(&mut a, &mut b).await;
    let mut cfg = b.node.config();
    cfg.max_clip_bytes = 1000;
    b.node.set_config(cfg).unwrap();
    let from_a = client_of(&a);

    // Over the content limit, but small enough to be read: refused politely.
    let (status, body) = post_clip(&from_a, &b, &text_clip(&a.id(), &"x".repeat(1500))).await;
    assert_eq!(status, 200);
    assert!(body.contains("too_large"), "{body}");
    // Far over it: the body is not even read to the end.
    let (status, _) = post_clip(&from_a, &b, &text_clip(&a.id(), &"x".repeat(1_000_000))).await;
    assert_eq!(status, 413);
    assert!(b.node.history(10).unwrap().is_empty());

    let (status, _) = post_clip(&from_a, &b, &text_clip(&a.id(), "fits")).await;
    assert_eq!(status, 200);
    assert_eq!(b.node.history(10).unwrap().len(), 1);
}

/// TLS server that answers any request with `body_len` bytes of JSON-ish junk.
async fn chatty_server(body_len: usize) -> (tempfile::TempDir, SocketAddr) {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create(dir.path()).unwrap();
    let acceptor = TlsAcceptor::from(autosync_core::tls::server_config(&identity).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                let mut buf = [0u8; 2048];
                let _ = tls.read(&mut buf).await;
                let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {body_len}\r\n\r\n");
                let _ = tls.write_all(head.as_bytes()).await;
                let chunk = vec![b' '; 64 * 1024];
                let mut left = body_len;
                while left > 0 {
                    let n = left.min(chunk.len());
                    if tls.write_all(&chunk[..n]).await.is_err() {
                        return;
                    }
                    left -= n;
                }
                let _ = tls.shutdown().await;
            });
        }
    });
    (dir, addr)
}

#[tokio::test]
async fn answers_from_unknown_hosts_are_read_only_up_to_a_limit() {
    let (_dir, addr) = chatty_server(8 * 1024 * 1024).await;
    let a = start("alpha").await;
    let err = client_of(&a).hello(addr, None).await.expect_err("an endless hello is not a hello");
    assert!(err.to_string().contains("length limit"), "{err}");
}

#[tokio::test]
async fn one_address_cannot_take_every_connection() {
    let a = start("alpha").await;
    let b = start("beta").await;
    let probe = client_of(&b);

    // Connections that never speak TLS still count while they are open.
    let mut idle = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_IP {
        idle.push(TcpStream::connect(a.addr()).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(probe.hello(a.addr(), None).await.is_err(), "over the per-address limit");

    drop(idle);
    assert!(
        eventually_async(|| async { probe.hello(a.addr(), None).await.is_ok() }, T).await,
        "slots come back when connections close"
    );
}

async fn eventually_async<F, Fut>(mut f: F, within: Duration) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if f().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(unix)]
#[test]
fn key_and_data_folder_are_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
    autosync_core::store::Store::open(&data).unwrap();
    Identity::load_or_create(&data).unwrap();
    assert_eq!(mode(&data), 0o700, "clipboard history and pairing list");
    assert_eq!(mode(&data.join("identity")), 0o700);
    assert_eq!(mode(&data.join("identity/key.der")), 0o600);

    // A key file left world-readable by an interrupted first run is tightened, not reused as is.
    let again = dir.path().join("again");
    std::fs::create_dir_all(again.join("identity")).unwrap();
    std::fs::write(again.join("identity/key.der"), b"partial").unwrap();
    std::fs::set_permissions(again.join("identity/key.der"), std::fs::Permissions::from_mode(0o644)).unwrap();
    Identity::load_or_create(&again).unwrap();
    assert_eq!(mode(&again.join("identity/key.der")), 0o600);
}

fn entry(path: &str, size: u64) -> FileEntry {
    FileEntry { file_id: 0, rel_path: path.into(), size, blake3: String::new() }
}

#[test]
fn offers_that_cannot_be_honest_are_refused() {
    assert!(validate_offer(&[]).is_err(), "nothing to receive");
    assert!(validate_offer(&[entry("a.txt", 1), entry("dir/a.txt", 1)]).is_ok());
    assert!(validate_offer(&[entry("a.txt", 1), entry("a.txt", 1)]).is_err(), "same target twice");
    assert!(validate_offer(&[entry("dir/a.txt", 1), entry(r"dir\a.txt", 1)]).is_err(), "same target, other separator");
    // Sizes that wrap around would slip past the free-space check.
    assert!(validate_offer(&[entry("a", u64::MAX), entry("b", 2)]).is_err());
    assert!(validate_offer(&[entry("a", u64::MAX - 1), entry("b", 1)]).is_ok());
}

#[test]
fn more_windows_device_names_are_refused() {
    for bad in ["NUL .txt", "con  .log", "CONIN$", "conout$.txt", "COM¹", "lpt².txt", "dir/AUX .x"] {
        assert!(sanitize_rel_path(bad).is_err(), "{bad:?} must be rejected");
    }
    for ok in ["COM0", "COM10.txt", "NULL.txt", "CONSOLE", "a $ b.txt"] {
        assert!(sanitize_rel_path(ok).is_ok(), "{ok:?} is a normal name");
    }
    assert!(sanitize_rel_path(&"a".repeat(255)).is_ok());
    assert!(sanitize_rel_path(&"a".repeat(256)).is_err(), "longer than any file system allows");
}

#[test]
fn hello_fields_are_bounded() {
    assert!(is_device_id(&"0f".repeat(32)));
    assert!(!is_device_id(&"0F".repeat(32)), "fingerprints are lowercase hex");
    assert!(!is_device_id(&"0f".repeat(31)));
    assert!(!is_device_id(&format!("{}/../", "0f".repeat(30))), "right length, not hex");

    assert_eq!(clean_name("  Máy của Phúc \n"), "Máy của Phúc");
    assert_eq!(clean_name("\u{202e}\u{0}"), "?");
    assert_eq!(clean_name(&"é".repeat(100)).chars().count(), 64);

    let mut h = Hello {
        device_id: "0f".repeat(32),
        name: "a\tb".into(),
        platform: Platform::Linux,
        version: "2/0.1.0".into(),
        port: 1,
        addresses: (0..40).map(|i| SocketAddr::from(([10, 0, 0, i], 1))).collect(),
    };
    assert_eq!(h.protocol(), 2);
    h.sanitize();
    assert_eq!(h.name, "ab");
    assert_eq!(h.addresses.len(), 16);
    h.version = "weird".into();
    assert_eq!(h.protocol(), 0, "unknown version: treated as too old to pair with");
}

#[test]
fn strangers_cannot_fill_the_device_list() {
    let r = PeerRegistry::new();
    let hello = |n: usize| Hello {
        device_id: format!("{n:064x}"),
        name: format!("dev {n}"),
        platform: Platform::Unknown,
        version: "2/x".into(),
        port: 1,
        addresses: vec![],
    };
    r.set_paired(PeerInfo { device_id: "paired".into(), name: "mine".into(), platform: Platform::Macos }, true);
    for n in 0..MAX_STRANGERS + 40 {
        let from = SocketAddr::from(([10, 0, (n / 250) as u8, (n % 250) as u8 + 1], 47820));
        r.on_hello(from, &hello(n), "broadcast");
    }
    let all = r.snapshot();
    assert_eq!(all.iter().filter(|p| !p.paired).count(), MAX_STRANGERS);
    assert!(all.iter().any(|p| p.device_id == "paired"), "paired devices are never pushed out");
    assert!(r.view(&hello(MAX_STRANGERS + 39).device_id).is_some(), "the newest one is kept");
}
