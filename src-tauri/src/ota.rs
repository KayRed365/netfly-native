//! OTA updates exposed as plain application commands.
//!
//! Why this module exists: the main window loads the PWA from Railway, not the
//! local `dist/`. The local `UpdatePrompt` component therefore never runs, and
//! the remote page cannot call `plugin:updater|*` directly because the updater
//! permission (capabilities/desktop.json) is only granted to local content.
//! Application commands declared here are reachable from the remote origin
//! through the same capability that already serves the repo/JVM commands.
//!
//! - Desktop: tauri-plugin-updater checks the signed `latest.json`, downloads,
//!   verifies the minisign signature, runs the installer, then restarts.
//! - Android: no updater plugin exists. We read `latest-android.json`, compare
//!   versions and hand the APK URL to the system, which runs its own package
//!   installer over the existing app (same signing key, no uninstall).

use serde::Serialize;
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    /// "desktop" or "android".
    pub kind: &'static str,
    /// Android only: the APK to open.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct Progress {
    received: u64,
    total: Option<u64>,
}

/// `0.1.120` > `0.1.99`.
#[allow(dead_code)]
fn is_newer(candidate: &str, current: &str) -> bool {
    let norm = |v: &str| -> Vec<u64> {
        v.trim_start_matches(['v', 'V'])
            .split(['.', '-'])
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let a = norm(candidate);
    let b = norm(current);
    for i in 0..a.len().max(b.len()) {
        let l = a.get(i).copied().unwrap_or(0);
        let r = b.get(i).copied().unwrap_or(0);
        if l != r {
            return l > r;
        }
    }
    false
}

#[tauri::command]
pub async fn native_check_update(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        desktop::check(&app).await
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        mobile::check(&app).await
    }
}

#[tauri::command]
pub async fn native_install_update(app: AppHandle, url: Option<String>) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = url;
        desktop::install(&app).await
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        mobile::install(&app, url).await
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use super::{Progress, UpdateInfo};
    use tauri::{AppHandle, Emitter};
    use tauri_plugin_updater::UpdaterExt;

    /// The updater plugin is only registered when the build had a signing key
    /// (see lib.rs). Calling `app.updater()` without it would panic on a
    /// missing managed state, so we check the config first.
    fn configured(app: &AppHandle) -> bool {
        app.config().plugins.0.contains_key("updater")
    }

    pub async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
        if !configured(app) {
            return Err("mise a jour automatique desactivee dans ce build (pas de cle de signature)".into());
        }
        let updater = app.updater().map_err(|e| e.to_string())?;
        let update = updater.check().await.map_err(|e| e.to_string())?;
        Ok(update.map(|u| UpdateInfo {
            version: u.version.clone(),
            current_version: u.current_version.clone(),
            notes: u.body.clone(),
            kind: "desktop",
            url: None,
        }))
    }

    pub async fn install(app: &AppHandle) -> Result<(), String> {
        if !configured(app) {
            return Err("mise a jour automatique desactivee dans ce build".into());
        }
        let updater = app.updater().map_err(|e| e.to_string())?;
        let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
            return Err("aucune mise a jour disponible".into());
        };
        let handle = app.clone();
        let mut received: u64 = 0;
        update
            .download_and_install(
                move |chunk, total| {
                    received += chunk as u64;
                    let _ = handle.emit("native-update-progress", Progress { received, total });
                },
                || {},
            )
            .await
            .map_err(|e| e.to_string())?;
        // On Windows the installer usually exits the app itself; restart covers
        // the cases where it does not.
        app.restart();
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod mobile {
    use super::{is_newer, UpdateInfo};
    use std::time::Duration;
    use tauri::AppHandle;

    const GITHUB_MANIFEST: &str =
        "https://github.com/KayRed365/netfly-native/releases/download/native-latest/latest-android.json";

    fn manifest_urls() -> Vec<String> {
        let mut urls = Vec::new();
        if let Some(r2) = option_env!("VITE_R2_PUBLIC_URL") {
            let r2 = r2.trim().trim_end_matches('/');
            if !r2.is_empty() {
                urls.push(format!("{r2}/latest-android.json"));
            }
        }
        urls.push(GITHUB_MANIFEST.to_string());
        urls
    }

    pub async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
        let current = app.package_info().version.to_string();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let mut last_error = String::from("aucun manifeste joignable");
        for base in manifest_urls() {
            let response = match client.get(format!("{base}?t={stamp}")).send().await {
                Ok(r) if r.status().is_success() => r,
                Ok(r) => {
                    last_error = format!("{base}: HTTP {}", r.status());
                    continue;
                }
                Err(e) => {
                    last_error = format!("{base}: {e}");
                    continue;
                }
            };
            let manifest: serde_json::Value = match response.json().await {
                Ok(v) => v,
                Err(e) => {
                    last_error = format!("{base}: {e}");
                    continue;
                }
            };
            let version = manifest.get("version").and_then(|v| v.as_str()).unwrap_or_default();
            let url = manifest.get("url").and_then(|v| v.as_str()).unwrap_or_default();
            if version.is_empty() || url.is_empty() {
                continue;
            }
            if !is_newer(version, &current) {
                return Ok(None);
            }
            return Ok(Some(UpdateInfo {
                version: version.to_string(),
                current_version: current,
                notes: manifest.get("notes").and_then(|v| v.as_str()).map(str::to_string),
                kind: "android",
                url: Some(url.to_string()),
            }));
        }
        Err(last_error)
    }

    pub async fn install(app: &AppHandle, url: Option<String>) -> Result<(), String> {
        let url = match url {
            Some(u) if u.starts_with("https://") => u,
            _ => match check(app).await? {
                Some(info) => info.url.unwrap_or_default(),
                None => return Err("aucune mise a jour disponible".into()),
            },
        };
        if !url.starts_with("https://") {
            return Err("URL d'APK invalide".into());
        }
        // The system downloads the APK and runs its installer over the current
        // app; the fixed keystore makes it an in-place upgrade.
        #[allow(deprecated)]
        {
            use tauri_plugin_shell::ShellExt;
            app.shell().open(url, None).map_err(|e| e.to_string())
        }
    }
}
