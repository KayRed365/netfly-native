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
//!               Windows (signed updater) and Android (APK intent).

mod jvm_bridge;
mod ota;
mod player;
mod repo;
mod torrent;

use std::sync::Arc;

use tauri::Manager;
use tokio::sync::Mutex as AsyncMutex;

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

fn install_crash_log() {
    std::panic::set_hook(Box::new(|info| {
        let path = std::env::temp_dir().join("netfly-crash.log");
        let body = format!("{info}\n\n{}", std::backtrace::Backtrace::force_capture());
        let _ = std::fs::write(path, body);
    }));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_crash_log();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env().add_directive("info".parse().unwrap()),
        )
        .init();

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_dialog::init());

    #[cfg(target_os = "android")]
    {
        builder = builder.plugin(tauri_plugin_netflyplayer::init());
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
                    tracing::warn!("updater not configured (no signing key at build time): auto-update disabled");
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
            torrent::torrent_add,
            torrent::torrent_stream_url,
            player::mpv_play,
            player::play_with_audio,
            player::probe_audio_tracks,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the Netfly native application");
}
