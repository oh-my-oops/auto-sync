//! Helpers shared by integration tests: run several nodes on 127.0.0.1.
#![allow(dead_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use autosync_core::node::{Node, NodeOptions};
use autosync_core::Event;
use tokio::sync::broadcast::Receiver;

pub const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

pub struct TestNode {
    pub node: Node,
    pub dir: tempfile::TempDir,
    pub events: Receiver<Event>,
}

impl TestNode {
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::new(LOCALHOST, self.node.port())
    }

    pub fn id(&self) -> String {
        self.node.device_id()
    }

    pub fn data_dir(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// Waits for the first event matching `pred` (other events are skipped).
    pub async fn wait_for<F: Fn(&Event) -> bool>(&mut self, pred: F, within: Duration) -> Option<Event> {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(left, self.events.recv()).await {
                Ok(Ok(ev)) if pred(&ev) => return Some(ev),
                Ok(Ok(_)) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                _ => return None,
            }
        }
    }
}

pub fn test_options(dir: &std::path::Path, name: &str) -> NodeOptions {
    let mut o = NodeOptions::for_tests(dir.to_path_buf());
    o.device_name = Some(name.to_string());
    o
}

pub async fn start(name: &str) -> TestNode {
    start_with(name, |_| {}).await
}

pub async fn start_with(name: &str, f: impl FnOnce(&mut NodeOptions)) -> TestNode {
    let dir = tempfile::tempdir().unwrap();
    let mut o = test_options(dir.path(), name);
    f(&mut o);
    let node = Node::start(o).await.expect("node starts");
    let events = node.events();
    TestNode { node, dir, events }
}

/// Stops the node and starts it again on the same data folder.
pub async fn restart(t: TestNode, name: &str) -> TestNode {
    let TestNode { node, dir, .. } = t;
    node.shutdown().await;
    let node = Node::start(test_options(dir.path(), name)).await.expect("node restarts");
    let events = node.events();
    TestNode { node, dir, events }
}

/// Pairs `a` → `b` (both users agree). Panics if it does not succeed.
pub async fn pair(a: &mut TestNode, b: &mut TestNode) {
    let ours = a.node.request_pair(b.addr()).await.expect("pair request sent");
    let ev = b
        .wait_for(|e| matches!(e, Event::PairRequest { .. }), Duration::from_secs(5))
        .await
        .expect("b gets pair request");
    let Event::PairRequest { session, .. } = ev else { unreachable!() };
    a.node.confirm_pair(&ours.session, true);
    b.node.respond_pair(&session, true);
    let ok = a
        .wait_for(|e| matches!(e, Event::PairResult { .. }), Duration::from_secs(5))
        .await
        .expect("a gets pair result");
    assert!(matches!(ok, Event::PairResult { ok: true, .. }), "pairing accepted: {ok:?}");
}

/// Polls `cond` until true or timeout.
pub async fn eventually<F: FnMut() -> bool>(mut cond: F, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    cond()
}
