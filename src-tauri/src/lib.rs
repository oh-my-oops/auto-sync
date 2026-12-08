//! Tauri shell around `autosync_core::Node`: commands for the UI, events to
//! the UI, tray icon, start at login, notifications.
#[cfg(target_os = "android")]
mod android_core;
mod commands;
#[cfg(desktop)]
mod tray;
mod update;

use std::sync::Arc;

use autosync_core::node::Node;
use tauri::{Emitter, Manager};

pub struct AppState {
    pub node: Arc<Node>,
}

pub const EVENT: &str = "autosync://event";

/// Desktop: the core runs inside this app. Android: it already runs on its own
/// (started by Kotlin's `Core.start` before the UI, see `android_core`).
fn start_node(app: &tauri::App) -> Result<Arc<Node>, Box<dyn std::error::Error>> {
    #[cfg(desktop)]
    {
        use autosync_core::node::{DiscoveryOptions, NodeOptions};
        let clipboard = Arc::new(autosync_core::clipboard::desktop::DesktopClipboard::new());
        let mut opts = NodeOptions::new(app.path().app_data_dir()?, clipboard);
        opts.discovery = DiscoveryOptions { mdns: true, broadcast: true, known_peers: true, tailscale: true, ..Default::default() };
        opts.watch_clipboard = true;
        Ok(Arc::new(tauri::async_runtime::block_on(Node::start(opts))?))
    }
    #[cfg(target_os = "android")]
    {
        let _ = app;
        Ok(android_core::node().ok_or("the sync core did not start")?)
    }
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        #[cfg(desktop)]
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Forwards core events to the UI and, on desktop, raises system notifications
/// (Android: `android_core` does, also without the UI).
fn forward_events(app: tauri::AppHandle, node: Arc<Node>) {
    let mut rx = node.events();
    tauri::async_runtime::spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return,
            };
            let _ = app.emit(EVENT, &ev);
            #[cfg(desktop)]
            desktop_notification(&app, &ev);
        }
    });
}

#[cfg(desktop)]
fn desktop_notification(app: &tauri::AppHandle, ev: &autosync_core::Event) {
    use autosync_core::{Direction, Event, TransferState};
    use tauri_plugin_notification::NotificationExt;
    match ev {
        Event::TransferDone { transfer } if transfer.direction == Direction::Receive && transfer.state == TransferState::Done => {
            let what = match transfer.files.as_slice() {
                [one] => one.rel_path.clone(),
                many => format!("{} file", many.len()),
            };
            let _ = app
                .notification()
                .builder()
                .title("Đã nhận file")
                .body(format!("{what} từ {} — mở AutoSync để xem thư mục", transfer.peer_name))
                .show();
        }
        Event::PairRequest { peer, code, .. } => {
            show_main(app);
            let _ = app
                .notification()
                .builder()
                .title("Yêu cầu ghép đôi")
                .body(format!("{} muốn ghép đôi — mã {code}", peer.name))
                .show();
        }
        Event::TransferOffer { transfer } => {
            let _ = app
                .notification()
                .builder()
                .title("Có file gửi đến")
                .body(format!("{} muốn gửi {} file", transfer.peer_name, transfer.files.len()))
                .show();
        }
        _ => {}
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).try_init();

    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_updater::Builder::new().build());

    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(tauri_plugin_android_bridge::init())
        .plugin(tauri_plugin_barcode_scanner::init());

    builder
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let node = start_node(app)?;
            log::info!("AutoSync {} on port {}", node.device_id(), node.port());
            forward_events(app.handle().clone(), node.clone());
            #[cfg(target_os = "android")]
            tauri_plugin_android_bridge::start(app.handle().clone(), node.clone());
            app.manage(AppState { node: node.clone() });

            #[cfg(desktop)]
            {
                tray::create(app.handle())?;
                use tauri_plugin_autostart::ManagerExt;
                let al = app.autolaunch();
                let _ = if node.config().autostart { al.enable() } else { al.disable() };
            }
            let hidden = std::env::args().any(|a| a == "--hidden");
            if !hidden {
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps sync running in the tray (Req 8.1).
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            #[cfg(mobile)]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::set_config,
            commands::add_manual_address,
            commands::request_pair,
            commands::pair_from_qr,
            commands::confirm_pair,
            commands::respond_pair,
            commands::unpair,
            commands::qr_svg,
            commands::send_clipboard_now,
            commands::poll_clipboard,
            commands::copy_from_history,
            commands::clear_history,
            commands::send_files,
            commands::respond_transfer,
            commands::cancel_transfer,
            commands::open_folder,
            commands::take_share,
            commands::share_text,
            commands::pick_files,
            commands::background_allowed,
            commands::allow_background,
            update::check_update,
            update::install_update,
        ])
        .build(tauri::generate_context!())
        .expect("error while running AutoSync")
        .run(|_app, _event| {
            // macOS: clicking the Dock icon brings back the hidden window.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
        });
}
