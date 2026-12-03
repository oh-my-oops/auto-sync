//! mDNS (`_autosync._tcp.local.`): advertise this device and browse for others.
use std::net::SocketAddr;
use std::sync::Arc;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use super::{on_announced, set_status, SourceState};
use crate::node::Inner;

pub const SERVICE: &str = "_autosync._tcp.local.";

pub async fn run(inner: Arc<Inner>) {
    let daemon = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            set_status(&inner, "mdns", SourceState::Failed(format!("không mở được socket mDNS: {e}")), None);
            return;
        }
    };
    let id = inner.identity.device_id.clone();
    let instance = format!("autosync-{}", &id[..12]);
    let host = format!("{instance}.local.");
    let name = inner.config().device_name;
    let props = [("id", id.as_str()), ("name", name.as_str()), ("v", "1")];
    let ips: Vec<std::net::IpAddr> = inner.local_addrs().into_iter().map(|a| a.ip()).collect();
    let info = ServiceInfo::new(SERVICE, &instance, &host, &ips[..], inner.port, &props[..]).map(|i| i.enable_addr_auto());
    let registered = info.and_then(|i| daemon.register(i));
    let browse = daemon.browse(SERVICE);
    let rx = match (registered, browse) {
        (Ok(()), Ok(rx)) => rx,
        (Err(e), _) | (_, Err(e)) => {
            set_status(&inner, "mdns", SourceState::Failed(e.to_string()), None);
            let _ = daemon.shutdown();
            return;
        }
    };
    set_status(&inner, "mdns", SourceState::Running, None);

    loop {
        let ev = tokio::select! {
            _ = inner.cancel.cancelled() => break,
            ev = rx.recv_async() => match ev {
                Ok(ev) => ev,
                Err(_) => {
                    set_status(&inner, "mdns", SourceState::Failed("mDNS dừng".into()), None);
                    break;
                }
            },
        };
        if let ServiceEvent::ServiceResolved(svc) = ev {
            let Some(peer_id) = svc.get_property_val_str("id").map(str::to_string) else { continue };
            if peer_id == id {
                continue;
            }
            let port = svc.get_port();
            for ip in svc.get_addresses().iter().map(|s| s.to_ip_addr()) {
                on_announced(&inner, SocketAddr::new(ip, port), peer_id.clone(), "mdns");
            }
        }
    }
    let _ = daemon.shutdown();
}
