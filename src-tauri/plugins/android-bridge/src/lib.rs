//! Android glue for AutoSync. The app's Rust code talks to the Kotlin plugin
//! (`AutoSyncPlugin`) directly; the UI never calls this plugin.
//!
//! - [`AndroidClipboard`]: the core's clipboard backend on Android.
//! - [`start`]: a loop that polls Kotlin for "app resumed" (read the clipboard,
//!   Req 4.10) and "share arrived" (Req 9.2), and keeps the foreground service
//!   in line with the "Chạy nền" setting (Req 9.1). The tile (Req 9.3) calls
//!   the core directly (`Core.sendClipboard`), also without the UI.
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use autosync_core::clipboard::ClipboardBackend;
use autosync_core::node::Node;
use autosync_core::ClipContent;
use serde::Deserialize;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// Event telling the UI that a share is waiting (`take_share`).
pub const SHARE_EVENT: &str = "autosync://share";

pub struct Bridge<R: Runtime>(PluginHandle<R>);

#[derive(Debug, Clone, Default, serde::Serialize, Deserialize)]
pub struct Share {
    pub paths: Vec<String>,
    pub text: Option<String>,
}

#[derive(Deserialize)]
struct Poll {
    resumed: bool,
    share: bool,
}

#[derive(Deserialize)]
struct TakeShare {
    some: bool,
    #[serde(default)]
    paths: Vec<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct DeviceInfo {
    model: String,
}

impl<R: Runtime> Bridge<R> {
    pub fn clipboard(&self) -> AndroidClipboard<R> {
        AndroidClipboard(self.0.clone())
    }

    /// The shared files/text, once (the UI calls this after [`SHARE_EVENT`] and on start).
    pub fn take_share(&self) -> Result<Option<Share>> {
        let t: TakeShare = self.0.run_mobile_plugin("takeShare", ()).map_err(|e| anyhow!("{e}"))?;
        Ok(t.some.then_some(Share { paths: t.paths, text: t.text }))
    }

    /// System document picker; the files are copied to the cache so they have real paths.
    pub async fn pick_files(&self) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Picked {
            paths: Vec<String>,
        }
        let p: Picked = self.0.run_mobile_plugin_async("pickFiles", ()).await.map_err(|e| anyhow!("{e}"))?;
        Ok(p.paths)
    }

    /// GET over HTTPS (the update manifest).
    pub async fn fetch_text(&self, url: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Text {
            text: String,
        }
        let t: Text = self.0.run_mobile_plugin_async("fetchText", serde_json::json!({ "url": url })).await.map_err(|e| anyhow!("{e}"))?;
        Ok(t.text)
    }

    /// Downloads the APK at `url` and opens Android's installer. `false`: the user
    /// first has to allow AutoSync to install apps (that setting was opened).
    pub async fn install_apk(&self, url: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Started {
            #[serde(rename = "needsPermission")]
            needs_permission: bool,
        }
        let s: Started = self.0.run_mobile_plugin_async("installApk", serde_json::json!({ "url": url })).await.map_err(|e| anyhow!("{e}"))?;
        Ok(!s.needs_permission)
    }

    /// Android lets AutoSync run in the background without battery limits.
    pub fn battery_unrestricted(&self) -> Result<bool> {
        #[derive(Deserialize)]
        struct Status {
            unrestricted: bool,
        }
        let s: Status = self.0.run_mobile_plugin("batteryStatus", ()).map_err(|e| anyhow!("{e}"))?;
        Ok(s.unrestricted)
    }

    /// Opens Android's prompt to lift the battery limits.
    pub fn allow_background(&self) -> Result<()> {
        self.0.run_mobile_plugin::<serde_json::Value>("allowBackground", ()).map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }

    pub fn write_text(&self, text: &str) -> Result<()> {
        self.clipboard().write(&ClipContent::Text { text: text.to_string() })
    }
}

pub struct AndroidClipboard<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> ClipboardBackend for AndroidClipboard<R> {
    fn read(&self) -> Result<Option<ClipContent>> {
        let v: serde_json::Value = self.0.run_mobile_plugin("readClipboard", ()).map_err(|e| anyhow!("{e}"))?;
        if v.get("kind").and_then(|k| k.as_str()) == Some("none") {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(v)?))
    }

    fn write(&self, c: &ClipContent) -> Result<()> {
        self.0.run_mobile_plugin::<serde_json::Value>("writeClipboard", c).map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-bridge")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle = api.register_android_plugin("tech.autosync.bridge", "AutoSyncPlugin")?;
                app.manage(Bridge(handle));
            }
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

/// Runs the Android side loop; call once after the node has started.
pub fn start<R: Runtime>(app: AppHandle<R>, node: Arc<Node>) {
    tauri::async_runtime::spawn(async move {
        let handle = app.state::<Bridge<R>>().0.clone();
        fix_defaults(&handle, &node);
        let mut service: Option<bool> = None;
        loop {
            let want = node.config().background_service;
            if service != Some(want) {
                match handle.run_mobile_plugin::<serde_json::Value>("setService", serde_json::json!({ "enabled": want })) {
                    Ok(_) => service = Some(want),
                    Err(e) => log::warn!("foreground service: {e}"),
                }
            }
            match handle.run_mobile_plugin::<Poll>("poll", ()) {
                Ok(p) => {
                    if p.resumed {
                        node.poll_clipboard().await;
                    }
                    if p.share {
                        let _ = app.emit(SHARE_EVENT, ());
                    }
                }
                Err(e) => log::warn!("android poll: {e}"),
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    });
}

/// The hostname on Android is "localhost": name the device after its model.
fn fix_defaults<R: Runtime>(handle: &PluginHandle<R>, node: &Node) {
    let mut cfg = node.config();
    if cfg.device_name.ends_with("-device") || cfg.device_name == "localhost" {
        if let Ok(info) = handle.run_mobile_plugin::<DeviceInfo>("deviceInfo", ()) {
            cfg.device_name = info.model;
            if let Err(e) = node.set_config(cfg) {
                log::warn!("save device name: {e}");
            }
        }
    }
}
