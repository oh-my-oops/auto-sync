//! UDP broadcast: works on networks that filter multicast (mDNS) but not
//! broadcast. Packets only *announce*; peers are confirmed over HTTPS.
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;

use super::{on_announced, set_status, SourceState};
use crate::node::Inner;
use crate::types::Hello;

#[derive(Serialize, Deserialize)]
struct Packet {
    autosync: String,
    hello: Hello,
}

fn bind(port: u16) -> std::io::Result<UdpSocket> {
    let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port).into())?;
    UdpSocket::from_std(s.into())
}

/// Binds the UDP socket right away (so its port is known when the node starts),
/// then runs sender and receiver in the background.
pub fn start(inner: Arc<Inner>, udp_port: Option<u16>, fixed_targets: Option<Vec<SocketAddr>>) {
    let port = udp_port.unwrap_or_else(|| inner.config().port);
    match bind(port) {
        Ok(s) => {
            let local_port = s.local_addr().map(|a| a.port()).unwrap_or(port);
            inner.discovery.set_udp_port(Some(local_port));
            tokio::spawn(run(inner, Arc::new(s), udp_port, fixed_targets));
        }
        Err(e) => set_status(&inner, "broadcast", SourceState::Failed(format!("không mở được cổng UDP {port}: {e}")), None),
    }
}

async fn run(inner: Arc<Inner>, sock: Arc<UdpSocket>, udp_port: Option<u16>, fixed_targets: Option<Vec<SocketAddr>>) {
    // Peers listen on the configured port number (47820 by default).
    let dest_port = udp_port.filter(|p| *p != 0).unwrap_or_else(|| inner.config().port);

    let sender = {
        let inner = inner.clone();
        let sock = sock.clone();
        async move {
            loop {
                let targets: Vec<SocketAddr> = match &fixed_targets {
                    Some(t) => t.clone(),
                    None => {
                        let mut t = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), dest_port)];
                        t.extend(crate::addresses::broadcast_targets().into_iter().map(|b| SocketAddr::new(IpAddr::V4(b), dest_port)));
                        t
                    }
                };
                let pkt = serde_json::to_vec(&Packet { autosync: "1".into(), hello: inner.hello() }).unwrap_or_default();
                let mut sent = 0;
                let mut last_err = String::new();
                for t in &targets {
                    match sock.send_to(&pkt, t).await {
                        Ok(_) => sent += 1,
                        Err(e) => {
                            log::debug!("broadcast tới {t}: {e}");
                            last_err = format!("{t}: {e}");
                        }
                    }
                }
                let nets = targets.len().saturating_sub(1).max(1);
                let state = if sent > 0 || targets.is_empty() {
                    SourceState::Running
                } else {
                    SourceState::Failed(format!("không gửi được gói broadcast ({last_err})"))
                };
                set_status(&inner, "broadcast", state, Some(format!("Gửi mỗi {} giây trên {nets} mạng", inner.timing.broadcast_interval.as_secs().max(1))));
                tokio::time::sleep(inner.timing.broadcast_interval).await;
            }
        }
    };

    let receiver = {
        let inner = inner.clone();
        async move {
            let mut buf = vec![0u8; 8192];
            loop {
                let Ok((n, from)) = sock.recv_from(&mut buf).await else { continue };
                let Ok(p) = serde_json::from_slice::<Packet>(&buf[..n]) else { continue };
                if p.autosync != "1" || p.hello.device_id == inner.identity.device_id {
                    continue;
                }
                on_announced(&inner, SocketAddr::new(from.ip(), p.hello.port), p.hello.device_id, "broadcast");
            }
        }
    };

    tokio::select! {
        _ = inner.cancel.cancelled() => {}
        _ = sender => {}
        _ = receiver => {}
    }
    inner.discovery.set_udp_port(None);
}
