//! Clipboard sync over the network: watch the local clipboard, push changes to
//! online paired devices, queue the newest item for offline ones, apply items
//! received on `POST /v1/clip`.
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Result};

use super::logic::{LocalChange, RemoteAction};
use crate::client::ClientError;
use crate::events::Event;
use crate::node::Inner;
use crate::types::{ClipContent, ClipItem};

/// Desktop: polls the clipboard every `timing.clip_poll`.
pub fn start_watcher(inner: Arc<Inner>) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = inner.cancel.cancelled() => return,
                _ = tokio::time::sleep(inner.timing.clip_poll) => {}
            }
            poll_once(&inner).await;
        }
    });
}

async fn read_backend(inner: &Arc<Inner>) -> Result<Option<ClipContent>> {
    let cb = inner.clipboard.clone();
    match tokio::task::spawn_blocking(move || cb.read()).await {
        Ok(r) => r,
        Err(e) => bail!("clipboard task: {e}"),
    }
}

/// Reads the clipboard once and sends it if it changed (also used by Android
/// when the app comes to the foreground).
pub async fn poll_once(inner: &Arc<Inner>) {
    match read_backend(inner).await {
        Ok(content) => {
            let cfg = inner.config();
            let change = {
                let mut s = inner.clip.lock().unwrap();
                s.on_backend_ok();
                s.on_local_read(content, cfg.clipboard_sync, cfg.max_clip_bytes)
            };
            handle_local(inner, change);
        }
        Err(e) => {
            let report = inner.clip.lock().unwrap().on_backend_error(Instant::now());
            if report {
                inner.emit(Event::Warning {
                    code: "clipboard_error".into(),
                    message: format!("Không đọc được clipboard: {e}. App sẽ tiếp tục thử."),
                });
            }
        }
    }
}

/// "Gửi clipboard" button / Android tile.
pub async fn send_now(inner: &Arc<Inner>) -> Result<ClipItem> {
    let Some(content) = read_backend(inner).await? else { bail!("clipboard đang trống") };
    let max = inner.config().max_clip_bytes;
    let change = inner.clip.lock().unwrap().on_manual(content, max);
    match handle_local(inner, change) {
        Some(item) => Ok(item),
        None => bail!("nội dung clipboard quá lớn — hãy gửi dạng file"),
    }
}

fn handle_local(inner: &Arc<Inner>, change: LocalChange) -> Option<ClipItem> {
    match change {
        LocalChange::Send(item) => {
            if let Err(e) = inner.store.add_history(&item) {
                log::warn!("history: {e}");
            }
            inner.emit(Event::ClipSent { clip: item.clone() });
            send_to_all(inner.clone(), item.clone());
            Some(item)
        }
        LocalChange::TooLarge { bytes } => {
            let max = inner.config().max_clip_bytes;
            inner.emit(Event::Warning {
                code: "clip_too_large".into(),
                message: format!(
                    "Nội dung clipboard {} MB vượt giới hạn {} MB nên không được sync — hãy gửi dạng file.",
                    mb(bytes),
                    mb(max)
                ),
            });
            None
        }
        LocalChange::Ignore => None,
    }
}

fn mb(b: u64) -> String {
    format!("{:.1}", b as f64 / 1_048_576.0)
}

/// Sends to every online paired device; offline ones keep it for later.
fn send_to_all(inner: Arc<Inner>, item: ClipItem) {
    for p in inner.store.peers() {
        let id = p.device_id;
        match inner.registry.best_addr(&id) {
            Some(addr) => {
                let inner = inner.clone();
                let item = item.clone();
                tokio::spawn(async move {
                    if deliver(&inner, &id, addr, &item).await.is_err_and(|e| worth_retrying(&e)) {
                        inner.clip.lock().unwrap().queue_for(&id, item);
                    }
                });
            }
            None => inner.clip.lock().unwrap().queue_for(&id, item.clone()),
        }
    }
}

/// A 4xx answer (not paired any more, too large, …) will be the same next
/// time: do not put the same clipboard on the wire again at every probe.
fn worth_retrying(e: &ClientError) -> bool {
    !matches!(e, ClientError::Status(400..=499, _))
}

pub async fn deliver(inner: &Inner, id: &str, addr: SocketAddr, item: &ClipItem) -> Result<(), ClientError> {
    inner.client.post_json::<_, serde_json::Value>(addr, id, "/v1/clip", item).await.map(|_| ())
}

/// Called after a successful probe: hands over the queued item, if any.
pub async fn flush_pending(inner: &Inner, id: &str, addr: SocketAddr) {
    let pending = inner.clip.lock().unwrap().take_pending(id);
    if let Some(item) = pending {
        if deliver(inner, id, addr, &item).await.is_err_and(|e| worth_retrying(&e)) {
            inner.clip.lock().unwrap().queue_for(id, item);
        }
    }
}

/// `POST /v1/clip` from a paired device. Returns what happened.
pub fn on_remote(inner: &Inner, item: ClipItem) -> &'static str {
    let enabled = inner.config().clipboard_sync;
    let action = inner.clip.lock().unwrap().on_remote(&item, enabled);
    match action {
        RemoteAction::Duplicate => "duplicate",
        RemoteAction::Disabled => "disabled",
        RemoteAction::Apply => {
            if let Err(e) = inner.clipboard.write(&item.content) {
                inner.emit(Event::Warning {
                    code: "clipboard_error".into(),
                    message: format!("Không ghi được clipboard: {e}"),
                });
            }
            if let Err(e) = inner.store.add_history(&item) {
                log::warn!("history: {e}");
            }
            inner.emit(Event::ClipReceived { clip: item });
            "applied"
        }
    }
}
