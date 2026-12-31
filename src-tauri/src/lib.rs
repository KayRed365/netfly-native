//! Netfly native shell.
//!
//! Subsystems, each isolated behind a module so a failure in one
//! (no JRE installed, no mpv binary, offline) degrades instead of crashing
//! the whole app:
//!
//! - `repo`      CloudStream RepoManager: reads repo.json / plugins.json,
//!               filters by language and media type, downloads .cs3 files
//!               automatically in the background and keeps a local manifest.
//! - `jvm_bridge` Talks to the embedded JRE (EXE only) over stdio JSON-lines,
//!               which hosts dex2jvm + Android mocks + the loaded plugin.
//! - `torrent`   librqbit session wrapper: add a torrent/magnet, expose a
//!               byte-range HTTP stream for sequential playback.
//! - `player`    Launches the platform video backend (mpv on desktop; the
//!               Android side is the `netflyplayer` Kotlin Tauri plugin).
//!               Both paths can mix a separate audio track onto the video at
//!               playback time (4K VO torrent + extracted VF), without
//!               re-encoding anything.
//! - `ota`       Update check/install as app commands, so the remote PWA
//!               (Railway) shown in the window can drive OTA on both
//!               Windows (signed updater) and Android (APK download from R2
//!               into the app cache, then the system package installer).

mod downloads_http;
mod jvm_bridge;
mod ota;
mod player;
mod repo;
mod torrent;

use std::sync::Arc;

use tauri::Manager;
use tokio::sync::Mutex as AsyncMutex;

/// Ouvre l'inspecteur WebView (DevTools) de la fenêtre principale.
/// Exposé à la PWA distante : la PWA branche F12 dessus (native-bootstrap.ts).
/// Sans la feature Cargo `devtools`, `open_devtools` n'existe pas en release.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn open_devtools_impl(app: &tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        window.open_devtools();
        log::info!("devtools ouvertes pour la fenêtre main");
        Ok(())
    } else {
        Err("fenêtre principale introuvable".into())
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn open_devtools_impl(_app: &tauri::AppHandle) -> Result<(), String> {
    Err("les DevTools ne sont pas disponibles sur Android : utilise l'application Windows (F12)".into())
}

#[tauri::command]
fn devtools_open(app: tauri::AppHandle) -> Result<(), String> {
    open_devtools_impl(&app)
}

pub struct AppState {
    pub torrents: Arc<AsyncMutex<Option<torrent::TorrentEngine>>>,
    pub jvm: Arc<AsyncMutex<jvm_bridge::JvmBridge>>,
}

#[tauri::command]
fn native_platform() -> &'static str {
    if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// Version of the installed binary. Reads the bundle version (set by CI to
/// 0.1.<run_number>), not CARGO_PKG_VERSION, so OTA compares the right thing.
#[tauri::command]
fn native_version(app: tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

/// P57 P1-3 (26/12) — PURGE DU CACHE WEBVIEW.
/// Le cache WebView2 (AppData\Roaming\ai.netfly.app\EBWebView : cache HTTP,
/// Cache Storage, IndexedDB) grandissait sans limite — 5,88 Go signalés.
/// La couche web mesure la taille (navigator.storage.estimate) via
/// src/lib/app-cache.ts, garde 500 Mo au boot et propose « Vider le cache »
/// dans Paramètres ; les deux appellent cette commande pour vider le cache
/// DISQUE du shell (au-delà de ce que le web peut atteindre).
/// Les données utilisateur (localStorage profils, IndexedDB avatars/torrents
/// téléchargés) sont préservées : seuls les caches HTTP/Storage sont vidés.
#[tauri::command]
fn purge_cache(app: tauri::AppHandle) -> Result<(), String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "fenêtre principale absente".to_string())?;
    win.clear_all_browsing_data()
        .map_err(|e| format!("purge cache : {e}"))
}

fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let path = std::env::temp_dir().join("netfly-crash.log");
        let body = format!("{info}\n\n{}", std::backtrace::Backtrace::force_capture());
        let _ = std::fs::write(path, body);
    }));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // tauri-driver 2.x (Windows) : msedgedriver lance l'EXE avec des arguments
    // à la Chromium (`--remote-debugging-port=... --user-data-dir=...`) que
    // Tauri n'interprète pas (set_allows_automation est un no-op sur WebView2).
    // Sous TAURI_WEBVIEW_AUTOMATION=true, on transpose UNIQUEMENT les arguments
    // utiles au CDP vers les variables d'environnement du loader WebView2
    // (liste blanche : ne jamais transposer `--version` etc. qui feraient sortir
    // le navigateur immédiatement). Sans cela, la session WebDriver meurt
    // après 60 s (« DevToolsActivePort file doesn't exist »).
    #[cfg(target_os = "windows")]
    if std::env::var("TAURI_WEBVIEW_AUTOMATION").as_deref() == Ok("true") {
        let extra: Vec<String> = std::env::args().skip(1).collect();
        let mut user_data_dir: Option<String> = None;
        let mut rdp: Option<String> = None;
        for a in &extra {
            if let Some(v) = a.strip_prefix("--user-data-dir=") {
                user_data_dir = Some(v.to_string());
            }
            if let Some(v) = a.strip_prefix("--remote-debugging-port=") {
                rdp = Some(format!("--remote-debugging-port={v}"));
            }
        }
        if let Some(dir) = user_data_dir {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir);
        }
        if let Some(args) = rdp {
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", args);
        }
        // Trace de démarrage E2E : preuve que main() s'exécute et avec quels
        // arguments/env quand l'EXE est lancé par msedgedriver.
        let trace = format!(
            "args={:?}\ntauri_webview_automation={:?}\nwebview2_user_data_folder={:?}\nwebview2_additional_browser_arguments={:?}\ncwd={:?}\n",
            extra,
            std::env::var("TAURI_WEBVIEW_AUTOMATION"),
            std::env::var("WEBVIEW2_USER_DATA_FOLDER"),
            std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"),
            std::env::current_dir(),
        );
        if let Ok(temp) = std::env::var("TEMP") {
            let _ = std::fs::write(
                std::path::Path::new(&temp).join("netfly-e2e-start.txt"),
                &trace,
            );
        }
    }

    install_crash_log();

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            // CHANTIER 1 : logs visibles dans l'EXE/APK (fichier + console).
            tauri_plugin_log::Builder::new()
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some("app.log".into()),
                    })
                    .filter(|metadata| metadata.level() <= log::Level::Info),
                ])
                .level(if cfg!(debug_assertions) {
                    log::LevelFilter::Debug
                } else {
                    log::LevelFilter::Info
                })
                // Dépendances trop bavardes : sans ça, app.log est noyé par librqbit.
                .level_for("librqbit", log::LevelFilter::Warn)
                .level_for("rqbit", log::LevelFilter::Warn)
                .level_for("hyper", log::LevelFilter::Warn)
                .level_for("rustls", log::LevelFilter::Warn)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne)
                .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                .build(),
        );

    #[cfg(target_os = "android")]
    {
        builder = builder.plugin(tauri_plugin_netflyplayer::init());
        // CHANTIER OTA R2 : installateur APK système. L'APK est téléchargé
        // depuis Cloudflare R2 dans le cache de l'app (src-tauri/src/ota.rs),
        // puis lancé via Intent.ACTION_VIEW + application/vnd.android.
        // package-archive. REQUEST_INSTALL_PACKAGES et le FileProvider sont
        // fournis par le manifeste du plugin ; la permission Tauri
        // `android-installer:default` vit dans capabilities/android.json.
        builder = builder.plugin(tauri_plugin_android_installer::init());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder.plugin(tauri_plugin_process::init());
    }

    builder
        .setup(|app| {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                if app.config().plugins.0.contains_key("updater") {
                    app.handle()
                        .plugin(tauri_plugin_updater::Builder::new().build())?;
                } else {
                    log::warn!("updater non configuré (pas de clé de signature au build) : mise à jour auto désactivée");
                }
            }

            let data_dir = app.path().app_data_dir().expect("app data dir must resolve");
            std::fs::create_dir_all(&data_dir).ok();

            app.manage(AppState {
                torrents: Arc::new(AsyncMutex::new(None)),
                jvm: Arc::new(AsyncMutex::new(jvm_bridge::JvmBridge::new(
                    &app.handle(),
                    data_dir.clone(),
                ))),
            });
            app.manage(repo::RepoManagerState::new(data_dir));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            native_platform,
            native_version,
            purge_cache,
            devtools_open,
            ota::native_check_update,
            ota::native_install_update,
            repo::repo_list_plugins,
            repo::repo_install_plugin,
            repo::repo_install_all,
            repo::repo_installed_plugins,
            repo::repo_remove_plugin,
            repo::repo_remove_repo,
            jvm_bridge::jvm_bridge_health,
            jvm_bridge::jvm_invoke_plugin,
            jvm_bridge::jvm_search_plugins,
            jvm_bridge::jvm_load_links,
            jvm_bridge::jvm_extract_url,
            torrent::torrent_add,
            torrent::torrent_preview,
            torrent::torrent_prepare,
            torrent::torrent_play_heartbeat,
            torrent::torrent_play_stop,
            torrent::torrent_stream_url,
            torrent::downloads_list,
            torrent::downloads_delete,
            torrent::torrent_files,
            torrent::torrent_update_files,
            torrent::torrent_status,
            torrent::torrent_pause,
            torrent::torrent_resume,
            downloads_http::download_start,
            downloads_http::download_status,
            downloads_http::download_pause,
            downloads_http::download_resume,
            downloads_http::download_hls_start,
            player::mpv_play,
            player::play_with_audio,
            player::probe_audio_tracks,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the Netfly native application");
}
