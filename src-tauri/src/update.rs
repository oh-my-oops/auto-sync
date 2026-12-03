//! Updates over the air, from the `latest.json` of the newest GitHub Release
//! (written by scripts/release.sh).
//!
//! - macOS, Windows (NSIS installer) and the Linux AppImage: tauri-plugin-updater
//!   downloads the update, checks its signature against the public key in
//!   tauri.conf.json, installs it and the app restarts.
//! - Linux from a package repo (deb/rpm/pacman): only says a new version exists;
//!   the package manager installs it, so the two never fight over the files.
//! - Android: downloads the APK and opens Android's installer. Android accepts it
//!   only if it is signed with the same key as the installed app.
use serde::Serialize;
use tauri::AppHandle;

type R<T> = Result<T, String>;

fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

#[derive(Serialize)]
pub struct UpdateInfo {
    version: String,
    notes: Option<String>,
    /// "install": one click installs it; "package": update with pacman/apt/dnf;
    /// "android": the APK goes to Android's installer.
    how: &'static str,
}

/// Linux not running as an AppImage: installed from a package (or built by hand).
#[cfg(desktop)]
fn packaged_linux() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_none()
}

#[cfg(desktop)]
async fn find(app: &AppHandle) -> R<Option<tauri_plugin_updater::Update>> {
    use tauri_plugin_updater::UpdaterExt;
    let mut b = app.updater_builder();
    if packaged_linux() {
        // Only to learn the version: the manifest lists no deb/rpm entry.
        b = b.target("linux-x86_64-appimage");
    }
    b.build().map_err(e)?.check().await.map_err(e)
}

/// The newest release if it is newer than this app; its APK URL on Android.
#[cfg(target_os = "android")]
async fn find_android(app: &AppHandle) -> R<Option<(String, Option<String>, String)>> {
    use tauri::Manager;
    // Same manifest as the desktop updater (plugins.updater.endpoints in tauri.conf.json).
    let manifest = app.config().plugins.0.get("updater").and_then(|u| u["endpoints"][0].as_str()).ok_or("no update endpoint")?.to_string();
    let bridge = app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>();
    let text = bridge.fetch_text(&manifest).await.map_err(e)?;
    let m: serde_json::Value = serde_json::from_str(&text).map_err(e)?;
    let version = m["version"].as_str().unwrap_or_default().trim_start_matches('v').to_string();
    let newer = semver::Version::parse(&version).map_err(e)? > app.package_info().version;
    let url = m["platforms"]["android-aarch64"]["url"].as_str();
    Ok(match (newer, url) {
        (true, Some(url)) => Some((version, m["notes"].as_str().map(str::to_string), url.to_string())),
        _ => None,
    })
}

/// A newer version, if there is one.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> R<Option<UpdateInfo>> {
    #[cfg(desktop)]
    {
        let how = if packaged_linux() { "package" } else { "install" };
        Ok(find(&app).await?.map(|u| UpdateInfo { version: u.version, notes: u.body, how }))
    }
    #[cfg(target_os = "android")]
    {
        Ok(find_android(&app).await?.map(|(version, notes, _)| UpdateInfo { version, notes, how: "android" }))
    }
}

/// Downloads and installs the newer version. Desktop: restarts into it.
/// Android: `false` means the user first has to allow AutoSync to install apps
/// (that setting is now open); `true` means Android's installer is showing.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> R<bool> {
    #[cfg(desktop)]
    {
        if packaged_linux() {
            return Err("Bản này cài từ kho gói: cập nhật bằng pacman/apt/dnf".into());
        }
        let u = find(&app).await?.ok_or("Đang dùng bản mới nhất")?;
        u.download_and_install(|_, _| {}, || {}).await.map_err(e)?;
        app.restart();
    }
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let (_, _, url) = find_android(&app).await?.ok_or("Đang dùng bản mới nhất")?;
        let bridge = app.state::<tauri_plugin_android_bridge::Bridge<tauri::Wry>>();
        bridge.install_apk(&url).await.map_err(e)
    }
}
