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
//! - Android (CHANTIER OTA R2): the APK is downloaded from Cloudflare R2 into
//!   the app cache dir (`context.cacheDir`), then the system package installer
//!   is launched through `tauri-plugin-android-installer`
//!   (`Intent.ACTION_VIEW` + MIME `application/vnd.android.package-archive`
//!   via the plugin's FileProvider). No more browser detour through GitHub:
//!   the native "install this update?" dialog appears over the app, and the
//!   fixed signing key makes it an in-place upgrade of the existing install.
//! - iOS: no APK installer exists; the URL is handed to the OS as before.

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
    /// Android only: the APK to download and install.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub received: u64,
    pub total: Option<u64>,
}

/// `0.1.120` > `0.1.99`.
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

    /// Manifeste OTA : Cloudflare R2 en primaire (URL fixe, aucun navigateur),
    /// GitHub Release en secours. VITE_R2_PUBLIC_URL reste supporté au build
    /// pour basculer sur un autre bucket sans modifier le code.
    pub const R2_MANIFEST: &str =
        "https://pub-4f3b6cf109a84c4792dc21f663beede4.r2.dev/latest-android.json";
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
        urls.push(R2_MANIFEST.to_string());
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
        let resolved = match url {
            Some(u) if u.starts_with("https://") => u,
            _ => match check(app).await? {
                Some(info) => info.url.unwrap_or_default(),
                None => return Err("aucune mise a jour disponible".into()),
            },
        };
        if !resolved.starts_with("https://") {
            return Err("URL d'APK invalide".into());
        }

        // Android : téléchargement R2 -> cacheDir puis installateur système.
        #[cfg(target_os = "android")]
        {
            super::android::download_and_install(app, &resolved).await
        }
        // iOS : aucun installateur APK n'existe, on délègue à l'OS.
        #[cfg(not(target_os = "android"))]
        {
            #[allow(deprecated)]
            {
                use tauri_plugin_shell::ShellExt;
                app.shell().open(resolved, None).map_err(|e| e.to_string())
            }
        }
    }
}

/// Android uniquement : téléchargement R2 -> cacheDir, puis installateur
/// système via tauri-plugin-android-installer (ACTION_VIEW + package-archive).
#[cfg(target_os = "android")]
mod android {
    use super::{mobile, Progress};
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::Duration;
    use tauri::{AppHandle, Emitter, Manager};
    use tauri_plugin_android_installer::{AndroidInstallerExt, InstallRequest};

    const APK_FILE: &str = "netfly-update.apk";
    /// Throttle des événements de progression (pont IPC JS <-> Rust).
    const PROGRESS_STEP: u64 = 256 * 1024;
    /// Un APK Netfly fait plusieurs dizaines de Mo : en dessous d'1 Mo, ce
    /// n'est pas un APK valide (réponse d'erreur HTML/JSON d'un proxy, etc.).
    const MIN_APK_BYTES: u64 = 1_048_576;

    fn apk_path(app: &AppHandle) -> Result<PathBuf, String> {
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(|e| format!("cache dir indisponible : {e}"))?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("création du cache impossible : {e}"))?;
        Ok(dir.join(APK_FILE))
    }

    /// Télécharge l'APK depuis R2 dans `context.cacheDir`, avec progression.
    pub async fn download_apk(app: &AppHandle, url: &str, dest: &PathBuf) -> Result<u64, String> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let response = client
            .get(url)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(|e| format!("téléchargement de l'APK impossible : {e}"))?;
        if !response.status().is_success() {
            return Err(format!("téléchargement de l'APK : HTTP {}", response.status()));
        }
        let total = response.content_length();
        let tmp = dest.with_extension("part");
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| format!("écriture du cache impossible : {e}"))?;
        let mut received: u64 = 0;
        let mut last_emit: u64 = 0;
        let handle = app.clone();
        let mut stream = response;
        while let Some(chunk) = stream.chunk().await.map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("téléchargement interrompu : {e}")
        })? {
            file.write_all(&chunk)
                .map_err(|e| format!("écriture de l'APK impossible : {e}"))?;
            received += chunk.len() as u64;
            if received - last_emit >= PROGRESS_STEP {
                last_emit = received;
                let _ = handle.emit("native-update-progress", Progress { received, total });
            }
        }
        file.flush().ok();
        drop(file);
        let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        if size < MIN_APK_BYTES {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("APK téléchargé trop petit ({size} octets), abandon"));
        }
        std::fs::rename(&tmp, dest)
            .map_err(|e| format!("finalisation de l'APK impossible : {e}"))?;
        let _ = handle.emit(
            "native-update-progress",
            Progress { received: size, total: Some(size) },
        );
        log::info!(
            "OTA Android : APK {url} téléchargé dans {} ({size} octets)",
            dest.display()
        );
        Ok(size)
    }

    pub async fn download_and_install(app: &AppHandle, url: &str) -> Result<(), String> {
        let dest = apk_path(app)?;
        // Nettoie un éventuel .part d'un téléchargement interrompu.
        let _ = std::fs::remove_file(dest.with_extension("part"));

        download_apk(app, url, &dest).await?;

        // Permission "installer des applis inconnues" : si refusée, on ouvre
        // l'écran système correspondant puis on abandonne proprement.
        if !app.android_installer().can_install().unwrap_or(false) {
            log::info!("OTA Android : permission d'installation absente, ouverture des réglages");
            app.android_installer()
                .request_install_permission()
                .map_err(|e| format!("ouverture des réglages impossible : {e}"))?;
            if !app.android_installer().can_install().unwrap_or(false) {
                return Err(
                    "installation bloquée : autorisez « Installer des applications inconnues » pour Netfly, puis réessayez"
                        .into(),
                );
            }
        }

        // L'ancienne version est écrasée par l'installateur système (même
        // signature). Résout dès que la boîte de dialogue système s'affiche ;
        // le process est remplacé par Android en cas d'installation réussie.
        app.android_installer()
            .install(InstallRequest { path: dest.display().to_string() })
            .map_err(|e| format!("lancement de l'installateur impossible : {e}"))
    }

    /// Vérifie la mise à jour sans l'installer (statut / débogage).
    #[allow(dead_code)]
    pub async fn check_update(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
        mobile::check(app).await
    }
}
