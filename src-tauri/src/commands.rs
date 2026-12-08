//! Commands called from the UI (`invoke("name", {...})`).
use std::path::PathBuf;

use autosync_core::discovery::SourceStatus;
use autosync_core::pairing::{PairPrompt, PairSession};
use autosync_core::{ClipItem, Config, Hello, PeerView, TransferView};
use serde::Serialize;
use tauri::State;

use crate::AppState;

type R<T> = Result<T, String>;

fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

#[derive(Serialize)]
pub struct Snapshot {
    me: Hello,
    peers: Vec<PeerView>,
    config: Config,
    discovery: Vec<SourceStatus>,
    transfers: Vec<TransferView>,
    history: Vec<ClipItem>,
    platform: &'static str,
    pair_requests: Vec<PairPrompt>,
}

/// Everything the UI shows; called on start and after events.
#[tauri::command]
pub async fn snapshot(state: State<'_, AppState>) -> R<Snapshot> {
    let n = &state.node;
    Ok(Snapshot {
        me: n.hello(),
        peers: n.peers(),
        config: n.config(),
        discovery: n.discovery_status(),
        transfers: n.transfers(),
        history: n.history(200).map_err(e)?,
        platform: if cfg!(target_os = "android") { "android" } else { "desktop" },
        pair_requests: n.pair_requests(),
    })
}

#[tauri::command]
pub async fn set_config(app: tauri::AppHandle, state: State<'_, AppState>, config: Config) -> R<()> {
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let al = app.autolaunch();
        let _ = if config.autostart { al.enable() } else { al.disable() };
    }
    #[cfg(mobile)]
    let _ = &app;
    state.node.set_config(config).map_err(e)
}

#[tauri::command]
pub async fn add_manual_address(state: State<'_, AppState>, input: String) -> R<PeerView> {
    state.node.add_manual_address(&input).await.map_err(e)
}

#[tauri::command]
pub async fn request_pair(state: State<'_, AppState>, addr: String) -> R<PairSession> {
    let addr = addr.parse().map_err(e)?;
    state.node.request_pair(addr).await.map_err(e)
}

#[tauri::command]
pub async fn pair_from_qr(state: State<'_, AppState>, payload: String) -> R<PairSession> {
    state.node.pair_from_qr(&payload).await.map_err(e)
}

/// Our user compared the code of a pairing started here (`request_pair`).
#[tauri::command]
pub async fn confirm_pair(state: State<'_, AppState>, session: String, confirmed: bool) -> R<()> {
    state.node.confirm_pair(&session, confirmed);
    Ok(())
}

#[tauri::command]
pub fn respond_pair(state: State<'_, AppState>, session: String, accept: bool) {
    state.node.respond_pair(&session, accept);
}

#[tauri::command]
pub fn unpair(state: State<'_, AppState>, device_id: String) -> R<()> {
    state.node.unpair(&device_id).map_err(e)
}

/// QR code (SVG markup) that a phone scans to pair with this device.
#[tauri::command]
pub fn qr_svg(state: State<'_, AppState>) -> R<String> {
    let code = qrcode::QrCode::new(state.node.qr_payload()).map_err(e)?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(qrcode::render::svg::Color("#0b1120"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build())
}

#[tauri::command]
pub async fn send_clipboard_now(state: State<'_, AppState>) -> R<ClipItem> {
    state.node.send_clipboard_now().await.map_err(e)
}

#[tauri::command]
pub async fn poll_clipboard(state: State<'_, AppState>) -> R<()> {
    state.node.poll_clipboard().await;
    Ok(())
}

#[tauri::command]
pub fn copy_from_history(state: State<'_, AppState>, id: String) -> R<()> {
    state.node.copy_from_history(&id).map_err(e)
}

#[tauri::command]
pub fn clear_history(state: State<'_, AppState>) -> R<()> {
    state.node.clear_history().map_err(e)
}

#[tauri::command]
pub async fn send_files(state: State<'_, AppState>, to: String, paths: Vec<String>) -> R<String> {
    let paths = paths.into_iter().map(PathBuf::from).collect();
    state.node.send_files(&to, paths).await.map(|id| id.to_string()).map_err(e)
}

#[tauri::command]
pub fn respond_transfer(state: State<'_, AppState>, id: String, accept: bool) {
    state.node.respond_transfer(&id, accept);
}

#[tauri::command]
pub fn cancel_transfer(state: State<'_, AppState>, id: String) {
    state.node.cancel_transfer(&id);
}

#[tauri::command]
pub fn open_folder(app: tauri::AppHandle, state: State<'_, AppState>, path: String) -> R<()> {
    use tauri_plugin_opener::OpenerExt;
    // Only folders the core itself reported: handing any path to the system
    // opener would launch whatever it points at.
    let wanted = PathBuf::from(&path);
    let root = state.node.config().download_dir;
    let known = wanted == root
        || wanted == root.join("AutoSync")
        || state.node.transfers().iter().any(|t| t.saved_to.as_deref() == Some(wanted.as_path()));
    if !known {
        return Err("không phải thư mục nhận file của AutoSync".into());
    }
    std::fs::create_dir_all(&wanted).ok();
    app.opener().open_path(path, None::<&str>).map_err(e)
}

/// Files/text shared into AutoSync from another Android app (Req 9.2).
#[tauri::command]
pub fn take_share(app: tauri::AppHandle) -> R<Option<serde_json::Value>> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let bridge = app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>();
        let share = bridge.take_share().map_err(e)?;
        return Ok(share.map(|s| serde_json::json!({ "paths": s.paths, "text": s.text })));
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(None)
    }
}

/// Shared text: put it on this device's clipboard and send it to every paired device.
#[tauri::command]
pub async fn share_text(app: tauri::AppHandle, state: State<'_, AppState>, text: String) -> R<ClipItem> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>().write_text(&text).map_err(e)?;
    }
    #[cfg(not(target_os = "android"))]
    let _ = (&app, &text);
    state.node.send_clipboard_now().await.map_err(e)
}

/// Android: does the system let AutoSync run in the background without battery limits?
/// `None` elsewhere.
#[tauri::command]
pub fn background_allowed(app: tauri::AppHandle) -> R<Option<bool>> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        return app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>().battery_unrestricted().map(Some).map_err(e);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(None)
    }
}

/// Android: opens the system prompt to lift the battery limits.
#[tauri::command]
pub fn allow_background(app: tauri::AppHandle) -> R<()> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        return app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>().allow_background().map_err(e);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("chỉ dùng trên Android".into())
    }
}

/// Android file picker (the dialog plugin returns content:// URIs the core cannot open).
#[tauri::command]
pub async fn pick_files(app: tauri::AppHandle) -> R<Vec<String>> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let bridge = app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>();
        return bridge.pick_files().await.map_err(e);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("chỉ dùng trên Android".into())
    }
}
