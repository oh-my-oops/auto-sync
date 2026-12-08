//! Android: the sync core runs in the app process on its own, not inside the
//! UI. Kotlin's `Core.start` (from SyncService, MainActivity or the tile)
//! calls [`Java_tech_autosync_bridge_Core_nativeStart`] once; the Tauri UI
//! then attaches to the running [`Node`]. So sync keeps working after a
//! reboot, with the app swiped away, and when Android restarts the service.
//!
//! The core reaches Android through static Kotlin methods on `Core`:
//! clipboard read/write and notifications.
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, Result};
use autosync_core::clipboard::ClipboardBackend;
use autosync_core::node::{DiscoveryOptions, Node, NodeOptions};
use autosync_core::{ClipContent, Direction, Event, TransferState};
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jstring, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM};

static NODE: OnceLock<Arc<Node>> = OnceLock::new();
static STARTING: Mutex<()> = Mutex::new(());
/// The VM and the Kotlin `Core` class (app classes cannot be looked up from Rust threads).
static JAVA: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

/// The running core; `Core.start` runs before the UI, so it is there once the UI is.
pub fn node() -> Option<Arc<Node>> {
    NODE.get().cloned()
}

fn start(data_dir: PathBuf) -> Result<Arc<Node>> {
    let _once = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = NODE.get() {
        return Ok(n.clone());
    }
    let mut opts = NodeOptions::new(data_dir, Arc::new(JniClipboard));
    opts.discovery = DiscoveryOptions { mdns: true, broadcast: true, known_peers: true, tailscale: false, ..Default::default() };
    // Android only lets the focused app read the clipboard: it is read when the UI resumes.
    opts.watch_clipboard = false;
    let node = Arc::new(tauri::async_runtime::block_on(Node::start(opts))?);
    log::info!("AutoSync {} on port {} (background core)", node.device_id(), node.port());
    notify_events(node.clone());
    let _ = NODE.set(node.clone());
    Ok(node)
}

/// Runs `f` with a JNI env on this thread and the Kotlin `Core` class. Local
/// references are freed afterwards (Rust threads stay attached).
fn with_core<T>(f: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<T>) -> Result<T> {
    let (vm, class) = JAVA.get().ok_or_else(|| anyhow!("core not started from Kotlin"))?;
    let mut env = vm.attach_current_thread_permanently()?;
    let class: &JClass = class.as_obj().into();
    let r = env.with_local_frame(16, |env| f(env, class));
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    r.map_err(|e| anyhow!("{e}"))
}

/// `Core.readClipboard()`: JSON, `{"kind":"none"}` when nothing can be read.
fn read_clipboard_json() -> Result<String> {
    with_core(|env, class| {
        let v = env.call_static_method(class, "readClipboard", "()Ljava/lang/String;", &[])?.l()?;
        Ok(env.get_string(&JString::from(v))?.into())
    })
}

/// A static `Core` method taking only strings and returning nothing.
fn call_void(name: &str, args: &[&str]) -> Result<()> {
    with_core(|env, class| {
        let strings = args.iter().map(|a| env.new_string(a)).collect::<jni::errors::Result<Vec<_>>>()?;
        let values: Vec<JValue> = strings.iter().map(|s| JValue::Object(s)).collect();
        let sig = format!("({})V", "Ljava/lang/String;".repeat(args.len()));
        env.call_static_method(class, name, sig, &values)?;
        Ok(())
    })
}

/// The core's clipboard on Android, through `Core.readClipboard` / `Core.writeClipboard`.
struct JniClipboard;

impl ClipboardBackend for JniClipboard {
    fn read(&self) -> Result<Option<ClipContent>> {
        let v: serde_json::Value = serde_json::from_str(&read_clipboard_json()?)?;
        if v.get("kind").and_then(|k| k.as_str()) == Some("none") {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(v)?))
    }

    fn write(&self, c: &ClipContent) -> Result<()> {
        call_void("writeClipboard", &[&serde_json::to_string(c)?])?;
        Ok(())
    }
}

fn notify(title: &str, body: &str) {
    if let Err(e) = call_void("notify", &[title, body]) {
        log::warn!("notification: {e}");
    }
}

/// System notifications for what arrives in the background (and with the UI open).
fn notify_events(node: Arc<Node>) {
    let mut rx = node.events();
    tauri::async_runtime::spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return,
            };
            match &ev {
                Event::TransferDone { transfer } if transfer.direction == Direction::Receive && transfer.state == TransferState::Done => {
                    let what = match transfer.files.as_slice() {
                        [one] => one.rel_path.clone(),
                        many => format!("{} file", many.len()),
                    };
                    notify("Đã nhận file", &format!("{what} từ {} — mở AutoSync để xem thư mục", transfer.peer_name));
                }
                Event::ClipReceived { clip } => {
                    let from = node.peers().into_iter().find(|p| p.device_id == clip.origin).map(|p| p.name).unwrap_or_default();
                    let what = match &clip.content {
                        ClipContent::Text { text } => text.chars().take(80).collect::<String>(),
                        ClipContent::Image { width, height, .. } => format!("Ảnh {width}×{height}"),
                    };
                    notify(&format!("Clipboard từ {from}"), &what);
                }
                Event::PairRequest { peer, code, .. } => {
                    notify("Yêu cầu ghép đôi", &format!("{} muốn ghép đôi — mã {code}. Bấm để mở AutoSync", peer.name));
                }
                Event::TransferOffer { transfer } => {
                    notify("Có file gửi đến", &format!("{} muốn gửi {} file — bấm để mở AutoSync", transfer.peer_name, transfer.files.len()));
                }
                _ => {}
            }
        }
    });
}

/// `Core.nativeStart(dataDir)`: starts the core once. Returns an error message, or null.
#[no_mangle]
pub extern "system" fn Java_tech_autosync_bridge_Core_nativeStart<'l>(mut env: JNIEnv<'l>, class: JClass<'l>, data_dir: JString<'l>) -> jstring {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).try_init();
    let result = (|| -> Result<()> {
        if JAVA.get().is_none() {
            let vm = env.get_java_vm()?;
            let class = env.new_global_ref(&class)?;
            let _ = JAVA.set((vm, class));
        }
        let dir: String = env.get_string(&data_dir)?.into();
        start(PathBuf::from(dir))?;
        Ok(())
    })();
    match result {
        Ok(()) => JObject::null().into_raw(),
        Err(e) => env.new_string(format!("{e:#}")).map(|s| s.into_raw()).unwrap_or(JObject::null().into_raw()),
    }
}

/// `Core.nativeSendClipboard()`: the tile captured the clipboard; send it to every paired device.
#[no_mangle]
pub extern "system" fn Java_tech_autosync_bridge_Core_nativeSendClipboard<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    let Some(node) = node() else { return };
    tauri::async_runtime::spawn(async move {
        if let Err(e) = node.send_clipboard_now().await {
            log::warn!("tile send clipboard: {e}");
        }
    });
}

/// `Core.nativeBackgroundEnabled()`: the "Chạy nền" setting.
#[no_mangle]
pub extern "system" fn Java_tech_autosync_bridge_Core_nativeBackgroundEnabled<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) -> jboolean {
    match node() {
        Some(n) if n.config().background_service => JNI_TRUE,
        _ => JNI_FALSE,
    }
}
