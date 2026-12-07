//! Native playback plugin.
//!
//! Desktop already has mpv (`play_with_audio` in the main crate). This plugin
//! exists for Android, where the only way to play a video with a *separate*
//! audio track (4K VO torrent + extracted VF) is ExoPlayer's
//! `MergingMediaSource`. The Rust side is a thin router: it forwards to the
//! Kotlin plugin on Android and fails loudly everywhere else so the frontend
//! falls back to `play_with_audio`.

use serde::{Deserialize, Serialize};
use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "ai.netfly.player";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayArgs {
    pub url: String,
    #[serde(default)]
    pub audio_url: Option<String>,
    #[serde(default)]
    pub audio_delay_ms: Option<i64>,
    #[serde(default)]
    pub subtitle_url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayResponse {
    pub started: bool,
}

#[cfg(target_os = "android")]
pub struct Netflyplayer<R: Runtime>(tauri::plugin::PluginHandle<R>);

#[cfg(target_os = "android")]
impl<R: Runtime> Netflyplayer<R> {
    pub fn play(&self, args: PlayArgs) -> Result<PlayResponse, String> {
        self.0
            .run_mobile_plugin("play", args)
            .map_err(|e| e.to_string())
    }
}

#[tauri::command]
async fn play<R: Runtime>(
    #[allow(unused_variables)] app: tauri::AppHandle<R>,
    #[allow(unused_variables)] url: String,
    #[allow(unused_variables)] audio_url: Option<String>,
    #[allow(unused_variables)] audio_delay_ms: Option<i64>,
    #[allow(unused_variables)] subtitle_url: Option<String>,
    #[allow(unused_variables)] title: Option<String>,
) -> Result<PlayResponse, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let state = app.state::<Netflyplayer<R>>();
        state.play(PlayArgs {
            url,
            audio_url,
            audio_delay_ms,
            subtitle_url,
            title,
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("netflyplayer is Android-only; desktop uses play_with_audio (mpv)".into())
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("netflyplayer")
        .invoke_handler(tauri::generate_handler![play])
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = _api.register_android_plugin(PLUGIN_IDENTIFIER, "PlayerPlugin")?;
                _app.manage(Netflyplayer(handle));
            }
            Ok(())
        })
        .build()
}
