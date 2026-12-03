mod common;

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use autosync_core::client::Client;
use autosync_core::identity::Identity;
use autosync_core::node::{Node, NodeOptions};
use autosync_core::{Direction, Event, FileEntry, TransferOffer, TransferState, TransferView};
use common::*;
use tokio::net::TcpListener;

const T: Duration = Duration::from_secs(10);

fn fast(o: &mut NodeOptions) {
    o.timing.retry_base = Duration::from_millis(50);
    o.timing.retry_max = Duration::from_millis(200);
    o.timing.retry_total = Duration::from_secs(8);
    o.timing.request_timeout = Duration::from_millis(500);
    o.timing.probe_interval = Duration::from_millis(100);
}

/// Pseudo-random but deterministic content.
fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u32).wrapping_mul(2654435761).wrapping_add(seed as u32) as u8).collect()
}

fn recv_root(t: &TestNode) -> PathBuf {
    t.node.config().download_dir.join("AutoSync")
}

async fn set_download(t: &TestNode) {
    let mut c = t.node.config();
    c.download_dir = t.data_dir().join("downloads");
    t.node.set_config(c).unwrap();
}

async fn pair_with(rate: Option<u64>, recv_opts: impl FnOnce(&mut NodeOptions)) -> (TestNode, TestNode) {
    let mut a = start_with("sender", |o| {
        fast(o);
        o.max_upload_rate = rate;
    })
    .await;
    let mut b = start_with("receiver", |o| {
        fast(o);
        recv_opts(o);
    })
    .await;
    set_download(&b).await;
    pair(&mut a, &mut b).await;
    (a, b)
}

fn src_file(t: &TestNode, name: &str, bytes: &[u8]) -> PathBuf {
    let dir = t.data_dir().join("outbox");
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, bytes).unwrap();
    p
}

fn view_of(e: &Event) -> Option<&TransferView> {
    match e {
        Event::TransferOffer { transfer } | Event::TransferProgress { transfer } | Event::TransferDone { transfer } => Some(transfer),
        _ => None,
    }
}

async fn wait_state(t: &mut TestNode, want: fn(&TransferState) -> bool) -> Option<TransferView> {
    t.wait_for(|e| view_of(e).is_some_and(|v| want(&v.state)), T).await.and_then(|e| view_of(&e).cloned())
}

#[tokio::test]
async fn file_and_folder_arrive_intact_with_structure() {
    let (mut a, mut b) = pair_with(None, |_| {}).await;
    let f = src_file(&a, "report.pdf", &data(300_000, 1));
    let dir = a.data_dir().join("outbox").join("Ảnh Đà Lạt");
    fs::create_dir_all(dir.join("2024")).unwrap();
    fs::write(dir.join("a.jpg"), data(1000, 2)).unwrap();
    fs::write(dir.join("2024").join("b.jpg"), data(2000, 3)).unwrap();

    let tid = a.node.send_files(&b.id(), vec![f, dir]).await.unwrap();
    let done = wait_state(&mut a, |s| matches!(s, TransferState::Done)).await.expect("sender done");
    assert_eq!(done.id, tid);
    assert_eq!(done.direction, Direction::Send);
    assert_eq!(done.files.len(), 3);
    assert_eq!(done.bytes_done, done.bytes_total);
    let rdone = wait_state(&mut b, |s| matches!(s, TransferState::Done)).await.expect("receiver done");
    assert_eq!(rdone.direction, Direction::Receive);

    let root = recv_root(&b);
    assert_eq!(fs::read(root.join("report.pdf")).unwrap(), data(300_000, 1));
    assert_eq!(fs::read(root.join("Ảnh Đà Lạt").join("a.jpg")).unwrap(), data(1000, 2));
    assert_eq!(fs::read(root.join("Ảnh Đà Lạt").join("2024").join("b.jpg")).unwrap(), data(2000, 3));
    assert!(!root.join("report.pdf.part").exists());
    assert!(b.node.transfers().iter().any(|t| t.id == tid && t.state == TransferState::Done));
}

#[tokio::test]
async fn same_name_is_not_overwritten() {
    let (mut a, _b) = pair_with(None, |_| {}).await;
    let b_id = _b.id();
    let f = src_file(&a, "note.txt", b"first");
    a.node.send_files(&b_id, vec![f.clone()]).await.unwrap();
    wait_state(&mut a, |s| matches!(s, TransferState::Done)).await.unwrap();
    fs::write(&f, b"second").unwrap();
    a.node.send_files(&b_id, vec![f]).await.unwrap();
    wait_state(&mut a, |s| matches!(s, TransferState::Done)).await.unwrap();
    let root = recv_root(&_b);
    assert_eq!(fs::read(root.join("note.txt")).unwrap(), b"first");
    assert_eq!(fs::read(root.join("note (1).txt")).unwrap(), b"second");
}

#[tokio::test]
async fn receiver_can_be_asked_and_can_refuse() {
    let (mut a, mut b) = pair_with(None, |_| {}).await;
    let mut c = b.node.config();
    c.auto_accept_from_paired = false;
    b.node.set_config(c).unwrap();

    let f = src_file(&a, "x.bin", &data(1000, 9));
    a.node.send_files(&b.id(), vec![f.clone()]).await.unwrap();
    let offer = wait_state(&mut b, |s| matches!(s, TransferState::Pending)).await.expect("offer shown");
    assert_eq!(offer.bytes_total, 1000);
    b.node.respond_transfer(&offer.id.to_string(), false);
    let res = wait_state(&mut a, |s| matches!(s, TransferState::Rejected)).await;
    assert!(res.is_some(), "sender sees refusal");
    assert!(!recv_root(&b).join("x.bin").exists());

    a.node.send_files(&b.id(), vec![f]).await.unwrap();
    let offer = wait_state(&mut b, |s| matches!(s, TransferState::Pending)).await.unwrap();
    b.node.respond_transfer(&offer.id.to_string(), true);
    assert!(wait_state(&mut a, |s| matches!(s, TransferState::Done)).await.is_some());
    assert_eq!(fs::read(recv_root(&b).join("x.bin")).unwrap(), data(1000, 9));
}

#[tokio::test]
async fn progress_is_reported_with_speed() {
    let (mut a, b) = pair_with(Some(2_000_000), |_| {}).await;
    let f = src_file(&a, "big.bin", &data(1_000_000, 4));
    a.node.send_files(&b.id(), vec![f]).await.unwrap();
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + T;
    while tokio::time::Instant::now() < deadline {
        let Some(e) = a.wait_for(|e| view_of(e).is_some(), T).await else { break };
        let v = view_of(&e).unwrap().clone();
        let done = v.state == TransferState::Done;
        seen.push(v);
        if done {
            break;
        }
    }
    let running: Vec<&TransferView> = seen.iter().filter(|v| v.state == TransferState::Running).collect();
    assert!(running.len() >= 2, "several progress updates: {}", running.len());
    assert!(running.windows(2).all(|w| w[0].bytes_done <= w[1].bytes_done));
    assert!(running.iter().any(|v| v.speed > 0 && v.bytes_done > 0 && v.bytes_done < v.bytes_total));
    assert_eq!(seen.last().unwrap().state, TransferState::Done);
}

#[tokio::test]
async fn cancel_from_sender_stops_both_sides_and_cleans_up() {
    let (mut a, mut b) = pair_with(Some(500_000), |_| {}).await;
    let f = src_file(&a, "movie.mp4", &data(2_000_000, 5));
    let tid = a.node.send_files(&b.id(), vec![f]).await.unwrap();
    assert!(b.wait_for(|e| view_of(e).is_some_and(|v| v.bytes_done > 0), T).await.is_some());
    a.node.cancel_transfer(&tid.to_string());
    assert!(wait_state(&mut a, |s| matches!(s, TransferState::Cancelled)).await.is_some());
    assert!(wait_state(&mut b, |s| matches!(s, TransferState::Cancelled)).await.is_some(), "receiver told");
    let root = recv_root(&b);
    assert!(eventually(|| !root.join("movie.mp4.part").exists(), T).await, ".part removed");
    assert!(!root.join("movie.mp4").exists());
}

#[tokio::test]
async fn cancel_from_receiver_stops_sender() {
    let (mut a, mut b) = pair_with(Some(500_000), |_| {}).await;
    let f = src_file(&a, "movie.mp4", &data(2_000_000, 6));
    a.node.send_files(&b.id(), vec![f]).await.unwrap();
    let v = b.wait_for(|e| view_of(e).is_some_and(|v| v.bytes_done > 0), T).await.unwrap();
    let rid = view_of(&v).unwrap().id;
    b.node.cancel_transfer(&rid.to_string());
    assert!(wait_state(&mut a, |s| matches!(s, TransferState::Cancelled)).await.is_some());
}

#[tokio::test]
async fn interrupted_transfer_resumes_from_where_it_stopped() {
    let free = std::net::TcpListener::bind((LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
    let (mut a, mut b) = pair_with(Some(1_000_000), |o| o.port = Some(free)).await;
    let content = data(2_000_000, 7);
    let f = src_file(&a, "resume.bin", &content);
    a.node.send_files(&b.id(), vec![f]).await.unwrap();
    assert!(b.wait_for(|e| view_of(e).is_some_and(|v| v.bytes_done > 500_000), T).await.is_some());

    // Receiver disappears mid-transfer.
    let TestNode { node, dir, .. } = b;
    node.shutdown().await;
    assert!(wait_state(&mut a, |s| matches!(s, TransferState::Paused)).await.is_some(), "sender waits to reconnect");

    // ... and comes back on the same address.
    let mut o = test_options(dir.path(), "receiver");
    fast(&mut o);
    o.port = Some(free);
    let b2 = Node::start(o).await.unwrap();
    let mut ev = b2.events();
    let first = tokio::time::timeout(T, async {
        loop {
            if let Ok(e) = ev.recv().await {
                if let Some(v) = view_of(&e) {
                    return v.clone();
                }
            }
        }
    })
    .await
    .expect("receiver sees the transfer again");
    assert!(first.bytes_done > 0, "resumed from offset, not from 0: {}", first.bytes_done);
    assert!(wait_state(&mut a, |s| matches!(s, TransferState::Done)).await.is_some());
    let got = fs::read(b2.config().download_dir.join("AutoSync").join("resume.bin")).unwrap();
    assert_eq!(got.len(), content.len());
    assert!(got == content, "file identical after resume");
}

/// Forwards TCP to `to` until aborted (simulates one network path).
async fn proxy(to: SocketAddr) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let l = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
    let addr = l.local_addr().unwrap();
    let h = tokio::spawn(async move {
        let mut conns = tokio::task::JoinSet::new();
        loop {
            let Ok((mut c, _)) = l.accept().await else { return };
            conns.spawn(async move {
                if let Ok(mut s) = tokio::net::TcpStream::connect(to).await {
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut s).await;
                }
            });
        }
    });
    (addr, h)
}

#[tokio::test]
async fn switches_to_another_route_when_one_dies() {
    let mut a = start_with("sender", |o| {
        fast(o);
        o.max_upload_rate = Some(1_000_000);
    })
    .await;
    let mut b = start_with("receiver", fast).await;
    set_download(&b).await;
    let (via_proxy, proxy_task) = proxy(b.addr()).await;
    let ours = a.node.request_pair(via_proxy).await.unwrap();
    let ev = b.wait_for(|e| matches!(e, Event::PairRequest { .. }), T).await.unwrap();
    let Event::PairRequest { session, .. } = ev else { unreachable!() };
    a.node.confirm_pair(&ours.session, true);
    b.node.respond_pair(&session, true);
    assert!(a.wait_for(|e| matches!(e, Event::PairResult { ok: true, .. }), T).await.is_some());

    let content = data(1_500_000, 8);
    let f = src_file(&a, "route.bin", &content);
    a.node.send_files(&b.id(), vec![f]).await.unwrap();
    assert!(b.wait_for(|e| view_of(e).is_some_and(|v| v.bytes_done > 200_000), T).await.is_some());
    proxy_task.abort(); // the first path dies
    assert!(wait_state(&mut a, |s| matches!(s, TransferState::Done)).await.is_some(), "finished over the other path");
    assert_eq!(fs::read(recv_root(&b).join("route.bin")).unwrap(), content);
}

#[tokio::test]
async fn gives_up_after_the_retry_window() {
    let (mut a, b) = pair_with(Some(500_000), |_| {}).await;
    let f = src_file(&a, "lost.bin", &data(2_000_000, 10));
    a.node.send_files(&b.id(), vec![f]).await.unwrap();
    let mut b = b;
    assert!(b.wait_for(|e| view_of(e).is_some_and(|v| v.bytes_done > 0), T).await.is_some());
    b.node.shutdown().await;
    let failed = wait_state(&mut a, |s| matches!(s, TransferState::Failed(_))).await;
    assert!(failed.is_some(), "Failed after retry window (8 s in tests)");
}

#[tokio::test]
async fn changed_source_fails_integrity_check_and_leaves_nothing() {
    let (mut a, b) = pair_with(Some(1_000_000), |_| {}).await;
    let f = src_file(&a, "moving.bin", &data(1_000_000, 11));
    a.node.send_files(&b.id(), vec![f.clone()]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    fs::write(&f, data(1_000_000, 99)).unwrap(); // same size, different bytes
    let failed = wait_state(&mut a, |s| matches!(s, TransferState::Failed(_))).await.expect("integrity failure");
    if let TransferState::Failed(reason) = &failed.state {
        assert!(!reason.is_empty());
    }
    let root = recv_root(&b);
    assert!(eventually(|| !root.join("moving.bin.part").exists(), T).await);
    assert!(!root.join("moving.bin").exists());
}

fn raw_client(t: &TestNode) -> Client {
    Client::new(Identity::load_or_create(&t.data_dir()).unwrap(), Duration::from_secs(3))
}

fn offer(path: &str, size: u64) -> Vec<u8> {
    serde_json::to_vec(&TransferOffer {
        transfer_id: uuid::Uuid::new_v4(),
        files: vec![FileEntry { file_id: 0, rel_path: path.into(), size, blake3: "00".repeat(32) }],
    })
    .unwrap()
}

#[tokio::test]
async fn unsafe_paths_and_oversized_offers_are_refused() {
    let (a, b) = pair_with(None, |_| {}).await;
    let c = raw_client(&a);
    let id = b.id();
    let r = c.request(b.addr(), Some(&id), "POST", "/v1/transfers", Some(offer("../../etc/passwd", 10))).await.unwrap();
    assert_eq!(r.status, 400);
    let r = c.request(b.addr(), Some(&id), "POST", "/v1/transfers", Some(offer("C:/evil.exe", 10))).await.unwrap();
    assert_eq!(r.status, 400);
    let r = c.request(b.addr(), Some(&id), "POST", "/v1/transfers", Some(offer("huge.bin", u64::MAX / 4))).await.unwrap();
    assert_eq!(r.status, 507, "not enough disk space");
    assert!(!Path::new(&recv_root(&b)).join("huge.bin.part").exists());
}
