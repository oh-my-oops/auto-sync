mod common;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use autosync_core::client::{Client, ClientError};
use autosync_core::identity::Identity;
use autosync_core::pairing::{
    decode_qr, encode_qr, pair_code, pair_commitment, parse_nonce, PairFinishBody, PairQr, PairRevealBody, PairStartBody,
    PendingPairs, MAX_PENDING, MAX_PENDING_PER_IP,
};
use autosync_core::{Event, Hello, Platform};
use common::*;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const T: Duration = Duration::from_secs(5);
const SHORT: Duration = Duration::from_millis(300);

/// A device that is not paired with anyone, driven by hand.
struct Outsider {
    _dir: tempfile::TempDir,
    id: String,
    client: Client,
}

fn outsider() -> Outsider {
    let dir = tempfile::tempdir().unwrap();
    let identity = Identity::load_or_create(dir.path()).unwrap();
    Outsider { id: identity.device_id.clone(), client: Client::new(identity, Duration::from_secs(3)), _dir: dir }
}

impl Outsider {
    fn hello(&self, name: &str) -> Hello {
        Hello { device_id: self.id.clone(), name: name.into(), platform: Platform::Linux, version: "2/test".into(), port: 9, addresses: vec![] }
    }

    async fn post<B: serde::Serialize>(&self, addr: SocketAddr, path: &str, body: &B) -> (u16, Value) {
        let r = self.client.request(addr, None, "POST", path, Some(serde_json::to_vec(body).unwrap())).await.expect("request");
        (r.status, serde_json::from_slice(&r.body).unwrap_or(Value::Null))
    }

    /// `start`: returns (session, commitment).
    async fn start(&self, addr: SocketAddr) -> (String, String) {
        let (status, v) = self.post(addr, "/v1/pair/start", &PairStartBody { hello: self.hello("outsider") }).await;
        assert_eq!(status, 200, "{v}");
        (v["session"].as_str().unwrap().to_string(), v["commitment"].as_str().unwrap().to_string())
    }

    async fn reveal(&self, addr: SocketAddr, session: &str, nonce: &[u8; 32]) -> (u16, Value) {
        self.post(addr, "/v1/pair/reveal", &PairRevealBody { session: session.into(), nonce: hex::encode(nonce) }).await
    }

    async fn finish(&self, addr: SocketAddr, session: &str, confirmed: bool) -> (u16, Value) {
        self.post(addr, "/v1/pair/finish", &PairFinishBody { session: session.into(), confirmed }).await
    }
}

/// TCP relay in front of `to`. After `lose_answers(n)`, whatever the server
/// says next never reaches the client on the newest connection and the `n - 1`
/// that follow it. Requests still arrive.
struct LossyProxy {
    addr: SocketAddr,
    seen: Arc<AtomicUsize>,
    lossy_below: Arc<AtomicUsize>,
}

impl LossyProxy {
    fn connections(&self) -> usize {
        self.seen.load(Ordering::SeqCst)
    }

    fn lose_answers(&self, n: usize) {
        self.lossy_below.store(self.connections() - 1 + n, Ordering::SeqCst);
    }
}

async fn lossy_proxy(to: SocketAddr) -> LossyProxy {
    let listener = TcpListener::bind((LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(AtomicUsize::new(0));
    let lossy_below = Arc::new(AtomicUsize::new(0));
    let (count, lossy) = (seen.clone(), lossy_below.clone());
    tokio::spawn(async move {
        loop {
            let Ok((client, _)) = listener.accept().await else { return };
            let n = count.fetch_add(1, Ordering::SeqCst);
            let lossy = lossy.clone();
            tokio::spawn(async move {
                let Ok(server) = TcpStream::connect(to).await else { return };
                let (mut from_client, mut to_client) = client.into_split();
                let (mut from_server, mut to_server) = server.into_split();
                let up = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut from_client, &mut to_server).await;
                });
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(len) = from_server.read(&mut buf).await {
                    if len == 0 || n < lossy.load(Ordering::SeqCst) || to_client.write_all(&buf[..len]).await.is_err() {
                        break;
                    }
                }
                up.abort();
            });
        }
    });
    LossyProxy { addr, seen, lossy_below }
}

async fn pair_request(t: &mut TestNode) -> (String, String) {
    let ev = t.wait_for(|e| matches!(e, Event::PairRequest { .. }), T).await.expect("pair request shown");
    let Event::PairRequest { session, code, .. } = ev else { unreachable!() };
    (session, code)
}

async fn pair_result(t: &mut TestNode) -> bool {
    let ev = t.wait_for(|e| matches!(e, Event::PairResult { .. }), T).await.expect("pair result");
    matches!(ev, Event::PairResult { ok: true, .. })
}

fn client_of(t: &TestNode) -> Client {
    Client::new(Identity::load_or_create(&t.data_dir()).unwrap(), Duration::from_secs(3))
}

async fn status(c: &Client, addr: SocketAddr, method: &str, path: &str) -> u16 {
    c.request(addr, None, method, path, Some(b"{}".to_vec())).await.expect("request").status
}

#[test]
fn pair_code_is_six_digits_and_depends_on_every_input() {
    let (a, b) = ("aa".repeat(32), "bb".repeat(32));
    let (n1, n2) = ([1u8; 32], [2u8; 32]);
    let code = pair_code(&a, &b, &n1, &n2);
    assert_eq!(code.len(), 6);
    assert!(code.chars().all(|c| c.is_ascii_digit()));
    assert_eq!(code, pair_code(&a, &b, &n1, &n2), "both sides compute the same code");
    // Fingerprints are public: the code must not be computable from them alone.
    assert_ne!(code, pair_code(&a, &b, &[3u8; 32], &n2), "initiator nonce");
    assert_ne!(code, pair_code(&a, &b, &n1, &[3u8; 32]), "responder nonce");
    assert_ne!(code, pair_code(&a, &"cc".repeat(32), &n1, &n2), "responder certificate");
    assert_ne!(code, pair_code(&"cc".repeat(32), &b, &n1, &n2), "initiator certificate");
    assert_ne!(code, pair_code(&b, &a, &n1, &n2), "roles");
}

#[test]
fn commitment_binds_the_nonce_and_both_devices() {
    let (a, b) = ("aa".repeat(32), "bb".repeat(32));
    let c = pair_commitment(&a, &b, &[7u8; 32]);
    assert_eq!(c, pair_commitment(&a, &b, &[7u8; 32]));
    assert_ne!(c, pair_commitment(&a, &b, &[8u8; 32]));
    assert_ne!(c, pair_commitment(&a, &"cc".repeat(32), &[7u8; 32]));
    assert_ne!(c, pair_commitment(&"cc".repeat(32), &b, &[7u8; 32]));
    assert!(parse_nonce("zz").is_none());
    assert!(parse_nonce(&"ab".repeat(31)).is_none(), "wrong length");
    assert_eq!(parse_nonce(&"07".repeat(32)), Some([7u8; 32]));
}

#[test]
fn qr_payload_roundtrip() {
    let q = PairQr {
        device_id: "ab".repeat(32),
        name: "Máy Linux".into(),
        addresses: vec!["192.168.1.2:47820".parse().unwrap(), "100.64.0.1:47820".parse().unwrap()],
    };
    let s = encode_qr(&q);
    assert!(s.starts_with("autosync:"));
    assert_eq!(decode_qr(&s).unwrap(), q);
    assert!(decode_qr("https://example.com").is_err());
}

#[tokio::test]
async fn hello_and_manual_address() {
    let a = start("alpha").await;
    let b = start("beta").await;
    let (hello, _cert) = client_of(&a).hello(b.addr(), None).await.unwrap();
    assert_eq!(hello.device_id, b.id());
    assert_eq!(hello.name, "beta");
    assert_eq!(hello.port, b.node.port());
    assert!(hello.addresses.contains(&b.addr()));

    // Req 2.5: add by "ip:port" and by "localhost:port" (name resolution).
    let v = a.node.add_manual_address(&b.addr().to_string()).await.unwrap();
    assert_eq!(v.device_id, b.id());
    assert!(v.online);
    assert!(!v.paired);
    let v2 = a.node.add_manual_address(&format!("localhost:{}", b.node.port())).await.unwrap();
    assert_eq!(v2.device_id, b.id());
    assert!(a.node.peers().iter().any(|p| p.device_id == b.id() && p.online));
}

#[tokio::test]
async fn pairing_with_matching_codes_saves_both_sides() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let session = a.node.request_pair(b.addr()).await.unwrap();
    assert_eq!(session.peer.device_id, b.id());
    assert!(!session.verified, "found by address: our user has to compare the code too");
    let ev = b.wait_for(|e| matches!(e, Event::PairRequest { .. }), T).await.unwrap();
    let Event::PairRequest { session: sid, peer, code } = ev else { unreachable!() };
    assert_eq!(code, session.code, "both screens show the same code");
    assert_eq!(code.len(), 6);
    assert_eq!(peer.device_id, a.id());
    assert_eq!(peer.name, "alpha");
    a.node.confirm_pair(&session.session, true);
    b.node.respond_pair(&sid, true);
    assert!(pair_result(&mut a).await);
    assert!(pair_result(&mut b).await, "the accepting side is told too");

    assert!(a.node.paired_peers().iter().any(|p| p.device_id == b.id()));
    assert!(b.node.paired_peers().iter().any(|p| p.device_id == a.id()));
    assert!(a.node.peers().iter().any(|p| p.device_id == b.id() && p.paired));

    // Survives a restart.
    let a = restart(a, "alpha").await;
    assert!(a.node.paired_peers().iter().any(|p| p.device_id == b.id()));
}

/// A prompt that is still open can be shown again, e.g. by a UI that started
/// after the request arrived (Android: the core runs in the background service).
#[tokio::test]
async fn open_prompts_are_listed_until_answered_or_cancelled() {
    let a = start("alpha").await;
    let mut b = start("beta").await;
    assert!(b.node.pair_requests().is_empty());
    let ours = a.node.request_pair(b.addr()).await.unwrap();
    let (session, code) = pair_request(&mut b).await;
    let open = b.node.pair_requests();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].session, session);
    assert_eq!(open[0].code, code);
    assert_eq!(open[0].peer.device_id, a.id());
    assert_eq!(open[0].peer.name, "alpha");
    b.node.respond_pair(&session, false);
    assert!(b.node.pair_requests().is_empty(), "answered: gone");

    let second = a.node.request_pair(b.addr()).await.unwrap();
    let (s2, _) = pair_request(&mut b).await;
    assert_eq!(b.node.pair_requests().len(), 1);
    b.node.respond_pair(&s2, true);
    assert!(b.node.pair_requests().is_empty(), "accepted: no longer a prompt");
    a.node.confirm_pair(&second.session, false);
    let _ = ours;
}

#[tokio::test]
async fn rejected_pairing_saves_nothing() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let ours = a.node.request_pair(b.addr()).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    b.node.respond_pair(&session, false);
    a.node.confirm_pair(&ours.session, true);
    assert!(!pair_result(&mut a).await);
    assert!(a.node.paired_peers().is_empty());
    assert!(b.node.paired_peers().is_empty());
}

/// The device we ask may be anything that answered at that address. Its
/// "accepted" alone must not make us trust it: our user has to confirm too.
#[tokio::test]
async fn nothing_is_saved_until_both_users_agree() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let ours = a.node.request_pair(b.addr()).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    b.node.respond_pair(&session, true);
    tokio::time::sleep(SHORT).await;
    assert!(a.node.paired_peers().is_empty(), "the other side accepted, we have not confirmed");
    assert!(b.node.paired_peers().is_empty(), "we have not confirmed, so the other side waits");

    a.node.confirm_pair(&ours.session, true);
    assert!(pair_result(&mut a).await);
    assert!(a.node.paired_peers().iter().any(|p| p.device_id == b.id()));
    assert!(b.node.paired_peers().iter().any(|p| p.device_id == a.id()));
}

#[tokio::test]
async fn cancelling_takes_the_prompt_down_and_saves_nothing() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let ours = a.node.request_pair(b.addr()).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    a.node.confirm_pair(&ours.session, false);
    assert!(!pair_result(&mut a).await);
    assert!(!pair_result(&mut b).await, "the other device closes its prompt");
    // A late answer on the other side changes nothing.
    b.node.respond_pair(&session, true);
    a.node.confirm_pair(&ours.session, true);
    tokio::time::sleep(SHORT).await;
    assert!(a.node.paired_peers().is_empty());
    assert!(b.node.paired_peers().is_empty());
}

#[tokio::test]
async fn cancelling_after_confirming_still_cancels() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let ours = a.node.request_pair(b.addr()).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    a.node.confirm_pair(&ours.session, true);
    tokio::time::sleep(Duration::from_millis(100)).await;
    a.node.confirm_pair(&ours.session, false);
    assert!(!pair_result(&mut a).await);
    assert!(!pair_result(&mut b).await);
    b.node.respond_pair(&session, true);
    tokio::time::sleep(SHORT).await;
    assert!(a.node.paired_peers().is_empty());
    assert!(b.node.paired_peers().is_empty());
}

#[tokio::test]
async fn every_attempt_gets_a_fresh_commitment_that_opens_to_the_code() {
    let mut b = start("beta").await;
    let o = outsider();
    let (s1, c1) = o.start(b.addr()).await;
    let (s2, c2) = o.start(b.addr()).await;
    assert_ne!(s1, s2);
    assert_ne!(c1, c2, "a new nonce per attempt");
    assert!(b.wait_for(|e| matches!(e, Event::PairRequest { .. }), SHORT).await.is_none(), "nothing shown before the reveal");

    let mine = [5u8; 32];
    let (status, v) = o.reveal(b.addr(), &s1, &mine).await;
    assert_eq!(status, 200, "{v}");
    let theirs = parse_nonce(v["nonce"].as_str().unwrap()).expect("nonce");
    assert_eq!(pair_commitment(&o.id, &b.id(), &theirs), c1, "the commitment made before our nonce was sent");
    let (_, code) = pair_request(&mut b).await;
    assert_eq!(code, pair_code(&o.id, &b.id(), &mine, &theirs));

    // One code per session: learning another one needs a new prompt on the other screen.
    assert_eq!(o.reveal(b.addr(), &s1, &[6u8; 32]).await.0, 404);
    assert_eq!(o.reveal(b.addr(), &s2, &[9u8; 32]).await.0, 200);
    assert_eq!(o.reveal(b.addr(), "no-such-session", &mine).await.0, 404);
}

#[tokio::test]
async fn pairing_sessions_belong_to_the_certificate_that_started_them() {
    let mut b = start("beta").await;
    let (o, thief) = (outsider(), outsider());
    let (session, _) = o.start(b.addr()).await;
    assert_eq!(thief.reveal(b.addr(), &session, &[1u8; 32]).await.0, 404);
    assert_eq!(o.finish(b.addr(), &session, true).await.0, 404, "no code shown yet, nothing to accept");
    assert_eq!(o.reveal(b.addr(), &session, &[1u8; 32]).await.0, 200);
    let (sid, _) = pair_request(&mut b).await;
    b.node.respond_pair(&sid, true);
    assert_eq!(thief.finish(b.addr(), &session, true).await.0, 404);
    assert!(b.node.paired_peers().is_empty());
    // A hello naming another device is refused outright.
    let (status, _) = thief.post(b.addr(), "/v1/pair/start", &PairStartBody { hello: o.hello("liar") }).await;
    assert_eq!(status, 400);

    let (status, v) = o.finish(b.addr(), &session, true).await;
    assert_eq!((status, v["accepted"].as_bool()), (200, Some(true)));
    assert!(b.node.paired_peers().iter().any(|p| p.device_id == o.id));
}

#[tokio::test]
async fn open_pairing_requests_are_limited_per_address() {
    let b = start("beta").await;
    let o = outsider();
    for _ in 0..MAX_PENDING_PER_IP {
        o.start(b.addr()).await;
    }
    let (status, _) = o.post(b.addr(), "/v1/pair/start", &PairStartBody { hello: o.hello("flood") }).await;
    assert_eq!(status, 429);
}

/// Places are few, because anyone can ask. A device with several addresses
/// must not be able to hold them all without showing anything on our screen.
#[test]
fn a_full_table_makes_room_by_dropping_the_oldest_request_that_shows_nothing() {
    let p = PendingPairs::default();
    let me = "bb".repeat(32);
    let id = |n: usize| format!("{n:064x}");
    let ip = |n: usize| IpAddr::from([10, 0, 0, n as u8]);
    let hello = |n: usize| Hello {
        device_id: id(n),
        name: format!("d{n}"),
        platform: Platform::Linux,
        version: "2/test".into(),
        port: 1,
        addresses: vec![],
    };
    let start = |n: usize, from: usize| p.start(&id(n), vec![], hello(n), ip(from), &me).map(|a| a.session);
    let reveal = |session: &str, n: usize| p.reveal(session, &id(n), &"01".repeat(32), &me, Duration::from_secs(60)).is_some();

    // Four addresses take every place, two each.
    let held: Vec<String> = (0..MAX_PENDING).map(|n| start(n, n / MAX_PENDING_PER_IP).expect("room")).collect();
    assert!(start(90, 0).is_none(), "an address at its own limit gets nothing more");
    assert!(reveal(&held[0], 0), "the first one puts a code on the screen");

    // A newcomer still gets in: the oldest request that shows nothing makes room.
    let newcomer = start(91, 50).expect("room is made");
    assert!(!reveal(&held[1], 1), "dropped");
    assert!(reveal(&held[2], 2), "newer ones are untouched");
    assert!(reveal(&newcomer, 91));

    // Once every place shows a prompt, nothing is pushed out any more.
    for (n, session) in held.iter().enumerate().skip(3) {
        assert!(reveal(session, n));
    }
    assert!(start(92, 51).is_none());
}

/// The answer to `finish` can get lost after the other side has saved us.
/// That must not leave one device paired and the other not.
#[tokio::test]
async fn a_lost_answer_to_finish_is_asked_for_again() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let proxy = lossy_proxy(b.addr()).await;
    let ours = a.node.request_pair(proxy.addr).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    a.node.confirm_pair(&ours.session, true);
    // hello, start, reveal, finish: the fourth connection now waits for b's user.
    assert!(eventually(|| proxy.connections() >= 4, T).await);
    tokio::time::sleep(SHORT).await;
    proxy.lose_answers(1);
    b.node.respond_pair(&session, true);
    assert!(pair_result(&mut b).await, "b agreed and saved a; its answer went nowhere");
    assert!(pair_result(&mut a).await, "a asked again and got the same answer");
    assert!(proxy.connections() >= 5, "over a new connection");
    assert!(a.node.paired_peers().iter().any(|p| p.device_id == b.id()));
    assert_eq!(b.node.paired_peers().len(), 1);
}

/// ... and when asking again does not help either, the side that saved lets go.
#[tokio::test]
async fn giving_up_on_a_lost_answer_unpairs_the_side_that_saved() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let proxy = lossy_proxy(b.addr()).await;
    let ours = a.node.request_pair(proxy.addr).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    a.node.confirm_pair(&ours.session, true);
    assert!(eventually(|| proxy.connections() >= 4, T).await);
    tokio::time::sleep(SHORT).await;
    // Every try of `finish` loses its answer; the cancel that follows gets through.
    proxy.lose_answers(4);
    b.node.respond_pair(&session, true);
    assert!(pair_result(&mut b).await, "b agreed and saved a");
    assert!(!pair_result(&mut a).await, "a never heard it");
    assert!(!pair_result(&mut b).await, "b is told to let go");
    assert!(a.node.paired_peers().is_empty());
    assert!(b.node.paired_peers().is_empty());
}

#[tokio::test]
async fn finish_gives_its_answer_again_but_only_to_the_same_device() {
    let mut b = start("beta").await;
    let (o, thief) = (outsider(), outsider());
    let (session, _) = o.start(b.addr()).await;
    assert_eq!(o.reveal(b.addr(), &session, &[1u8; 32]).await.0, 200);
    let (sid, _) = pair_request(&mut b).await;
    b.node.respond_pair(&sid, true);
    assert_eq!(o.finish(b.addr(), &session, true).await.1["accepted"].as_bool(), Some(true));
    assert!(pair_result(&mut b).await);

    let (status, v) = o.finish(b.addr(), &session, true).await;
    assert_eq!((status, v["accepted"].as_bool()), (200, Some(true)), "same answer when asked again");
    assert_eq!(thief.finish(b.addr(), &session, true).await.0, 404);
    assert_eq!(b.node.paired_peers().len(), 1);

    // Our user removed the device since: asking again is not a way back in.
    b.node.unpair(&o.id).unwrap();
    assert_eq!(o.finish(b.addr(), &session, true).await.1["accepted"].as_bool(), Some(false));
    assert!(b.node.paired_peers().is_empty());
}

/// The initiator cancels, or gives up waiting for our answer, after we saved it.
#[tokio::test]
async fn backing_out_after_the_other_side_agreed_takes_the_pairing_back() {
    let mut b = start("beta").await;
    let o = outsider();
    let (session, _) = o.start(b.addr()).await;
    assert_eq!(o.reveal(b.addr(), &session, &[1u8; 32]).await.0, 200);
    let (sid, _) = pair_request(&mut b).await;
    b.node.respond_pair(&sid, true);
    assert_eq!(o.finish(b.addr(), &session, true).await.1["accepted"].as_bool(), Some(true));
    assert!(pair_result(&mut b).await);
    assert_eq!(b.node.paired_peers().len(), 1);

    assert_eq!(o.finish(b.addr(), &session, false).await.1["accepted"].as_bool(), Some(false));
    assert!(!pair_result(&mut b).await, "the UI is told the pairing is off");
    assert!(b.node.paired_peers().is_empty());
    assert_eq!(status(&o.client, b.addr(), "POST", "/v1/clip").await, 403, "and the device has no access");
    assert_eq!(o.finish(b.addr(), &session, false).await.0, 200, "saying it twice changes nothing");
}

#[tokio::test]
async fn backing_out_of_a_repeated_pairing_keeps_the_earlier_one() {
    let mut b = start("beta").await;
    let o = outsider();
    for again in [false, true] {
        let (session, _) = o.start(b.addr()).await;
        assert_eq!(o.reveal(b.addr(), &session, &[1u8; 32]).await.0, 200);
        let (sid, _) = pair_request(&mut b).await;
        b.node.respond_pair(&sid, true);
        assert_eq!(o.finish(b.addr(), &session, true).await.1["accepted"].as_bool(), Some(true));
        if again {
            // The device was paired before this round, so there is nothing of this round to take back.
            o.finish(b.addr(), &session, false).await;
        }
    }
    assert_eq!(b.node.paired_peers().len(), 1);
}

#[tokio::test]
async fn names_from_strangers_are_cleaned_before_they_are_shown() {
    let mut b = start("beta").await;
    let o = outsider();
    let name = format!("Lap\u{202e}top\n{}", "x".repeat(500));
    let (_, v) = o.post(b.addr(), "/v1/pair/start", &PairStartBody { hello: o.hello(&name) }).await;
    assert_eq!(o.reveal(b.addr(), v["session"].as_str().unwrap(), &[1u8; 32]).await.0, 200);
    let ev = b.wait_for(|e| matches!(e, Event::PairRequest { .. }), T).await.unwrap();
    let Event::PairRequest { peer, .. } = ev else { unreachable!() };
    assert!(peer.name.starts_with("Laptop"), "{:?}", peer.name);
    assert_eq!(peer.name.chars().count(), 64);
    assert!(!peer.name.chars().any(|c| c.is_control()));
}

/// AutoSync 0.1.0 asked with a single request and a code anyone could predict.
#[tokio::test]
async fn the_old_one_step_pairing_request_is_refused() {
    let mut b = start("beta").await;
    let o = outsider();
    let (status, _) = o.post(b.addr(), "/v1/pair", &PairStartBody { hello: o.hello("old") }).await;
    assert!(matches!(status, 403 | 404), "{status}");
    assert!(b.wait_for(|e| matches!(e, Event::PairRequest { .. }), SHORT).await.is_none(), "no prompt");
}

#[tokio::test]
async fn unanswered_pairing_expires() {
    let mut a = start("alpha").await;
    let mut b = start_with("beta", |o| o.timing.pair_timeout = Duration::from_millis(300)).await;
    let ours = a.node.request_pair(b.addr()).await.unwrap();
    let (session, _) = pair_request(&mut b).await;
    a.node.confirm_pair(&ours.session, true);
    assert!(!pair_result(&mut a).await, "expired request is a refusal");
    b.node.respond_pair(&session, true);
    tokio::time::sleep(SHORT).await;
    assert!(a.node.paired_peers().is_empty());
    assert!(b.node.paired_peers().is_empty());
}

#[tokio::test]
async fn unpaired_devices_get_403_on_data_endpoints() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let stranger = outsider().client;
    for (m, p) in [("POST", "/v1/clip"), ("POST", "/v1/transfers"), ("GET", "/v1/transfers/x/1"), ("DELETE", "/v1/transfers/x")] {
        assert_eq!(status(&stranger, b.addr(), m, p).await, 403, "{m} {p}");
    }
    assert_eq!(status(&stranger, b.addr(), "GET", "/v1/hello").await, 200, "hello stays open");

    pair(&mut a, &mut b).await;
    let paired = client_of(&a);
    assert_ne!(status(&paired, b.addr(), "POST", "/v1/clip").await, 403, "paired device allowed");
    assert_eq!(status(&stranger, b.addr(), "POST", "/v1/clip").await, 403);
}

#[tokio::test]
async fn unpairing_revokes_access() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    pair(&mut a, &mut b).await;
    let from_b = client_of(&b);
    assert_ne!(status(&from_b, a.addr(), "POST", "/v1/clip").await, 403);
    a.node.unpair(&b.id()).unwrap();
    assert!(a.node.paired_peers().is_empty());
    assert_eq!(status(&from_b, a.addr(), "POST", "/v1/clip").await, 403);
}

#[tokio::test]
async fn certificate_mismatch_is_refused_and_reported() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let c = start("impostor").await;
    pair(&mut a, &mut b).await;
    // Something else now answers at an address we try for b.
    let err = a.node.probe_peer(&b.id(), c.addr()).await.unwrap_err();
    assert!(matches!(err, ClientError::CertMismatch), "{err:?}");
    let w = a.wait_for(|e| matches!(e, Event::Warning { .. }), T).await.unwrap();
    let Event::Warning { code, .. } = w else { unreachable!() };
    assert_eq!(code, "cert_mismatch");
    // The real b still works.
    a.node.probe_peer(&b.id(), b.addr()).await.unwrap();
}

#[tokio::test]
async fn probing_a_paired_peer_learns_its_addresses() {
    let mut a = start("alpha").await;
    let extra: IpAddr = "10.9.8.7".parse().unwrap();
    let mut b = start_with("beta", |o| o.advertise = Some(vec![LOCALHOST, extra])).await;
    pair(&mut a, &mut b).await;
    a.node.probe_peer(&b.id(), b.addr()).await.unwrap();
    let stored = a.node.paired_peers().into_iter().find(|p| p.device_id == b.id()).unwrap();
    let addrs: Vec<SocketAddr> = stored.known_addrs.iter().map(|k| k.addr).collect();
    assert!(addrs.contains(&b.addr()));
    assert!(addrs.contains(&SocketAddr::new(extra, b.node.port())), "gossiped address stored: {addrs:?}");
}

#[tokio::test]
async fn pairing_from_qr_checks_fingerprint() {
    let mut a = start("alpha").await;
    let mut b = start("beta").await;
    let qr = b.node.qr_payload();
    let decoded = decode_qr(&qr).unwrap();
    assert_eq!(decoded.device_id, b.id());

    // Tampered QR: right address, wrong fingerprint → refused before any request.
    let mut bad = decoded.clone();
    bad.device_id = "00".repeat(32);
    assert!(a.node.pair_from_qr(&encode_qr(&bad)).await.is_err());
    assert!(b.wait_for(|e| matches!(e, Event::PairRequest { .. }), Duration::from_millis(300)).await.is_none());

    // The QR pinned the certificate: the scanning side needs no second confirmation.
    let session = a.node.pair_from_qr(&qr).await.unwrap();
    assert!(session.verified);
    let (sid, code) = pair_request(&mut b).await;
    assert_eq!(code, session.code);
    b.node.respond_pair(&sid, true);
    assert!(pair_result(&mut a).await);
    assert!(a.node.paired_peers().iter().any(|p| p.device_id == b.id()));
    assert!(b.node.paired_peers().iter().any(|p| p.device_id == a.id()));
}

#[tokio::test]
async fn busy_port_falls_back_to_a_free_one() {
    let blocker = std::net::TcpListener::bind((LOCALHOST, 0)).unwrap();
    let busy = blocker.local_addr().unwrap().port();
    let a = start_with("alpha", |o| o.port = Some(busy)).await;
    assert_ne!(a.node.port(), busy);
    assert_ne!(a.node.port(), 0);
    let (hello, _) = outsider().client.hello(a.addr(), None).await.unwrap();
    assert_eq!(hello.port, a.node.port(), "hello advertises the port really used");
    drop(blocker);
}
