//! Native playback plugin + router towards the .cs3 plugin engine (Android).
//!
//! Desktop has mpv (`play_with_audio` in the main crate) and the jvm-bridge
//! fat-jar for plugins. This plugin exists for Android, where:
//!  - the only way to play a video with a *separate* audio track (4K VO torrent
//!    + extracted VF) is ExoPlayer's `MergingMediaSource` (`play`);
//!  - plugins .cs3 run natively in a `DexClassLoader` ([Cs3Host], Kotlin side)
//!    — the `cs3*` commands forward to it so `jvm_bridge.rs` keeps the exact
//!    PWA contract (`jvm_*` commands) while delegating the execution;
//!  - the ACTIVE playback exposes its `currentTracks` audio inventory
//!    (`audioTracks`/`setAudioTrack`) — the Android replacement for the
//!    ffprobe-based `probe_audio_tracks`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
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

    /// Forward a command to the Kotlin plugin, answer as JSON.
    pub async fn call(&self, command: &str, args: Value) -> Result<Value, String> {
        self.0
            .run_mobile_plugin_async(command, args)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Router towards the Kotlin .cs3 engine (DexClassLoader). `jvm_bridge.rs` on
/// Android delegates here so the PWA keeps invoking the same `jvm_*` commands.
#[cfg(target_os = "android")]
pub async fn cs3_mobile<R: Runtime>(
    app: &tauri::AppHandle<R>,
    command: &str,
    args: Value,
) -> Result<Value, String> {
    use tauri::Manager;
    let state = app.state::<Netflyplayer<R>>();
    state.call(command, args).await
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

#[tauri::command]
async fn cs3_search_plugins<R: Runtime>(
    #[allow(unused_variables)] app: tauri::AppHandle<R>,
    #[allow(unused_variables)] plugins: Value,
    #[allow(unused_variables)] query: String,
    #[allow(unused_variables)] timeout_ms: Option<i64>,
) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        let plugins_json = serde_json::to_string(&plugins).map_err(|e| e.to_string())?;
        cs3_mobile(
            &app,
            "cs3Search",
            serde_json::json!({
                "pluginsJson": plugins_json,
                "query": query,
                "timeoutMs": timeout_ms.unwrap_or(5000),
            }),
        )
        .await
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("moteur .cs3 Android uniquement (desktop : jvm-bridge)".into())
    }
}

#[tauri::command]
async fn cs3_load_links<R: Runtime>(
    #[allow(unused_variables)] app: tauri::AppHandle<R>,
    #[allow(unused_variables)] plugin_path: String,
    #[allow(unused_variables)] class_name: Option<String>,
    #[allow(unused_variables)] provider: Option<String>,
    #[allow(unused_variables)] data: String,
) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        cs3_mobile(
            &app,
            "cs3LoadLinks",
            serde_json::json!({
                "pluginPath": plugin_path,
                "className": class_name,
                "provider": provider,
                "data": data,
            }),
        )
        .await
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("moteur .cs3 Android uniquement (desktop : jvm-bridge)".into())
    }
}

#[tauri::command]
async fn cs3_extract_url<R: Runtime>(
    #[allow(unused_variables)] app: tauri::AppHandle<R>,
    #[allow(unused_variables)] url: String,
    #[allow(unused_variables)] referer: Option<String>,
) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        cs3_mobile(
            &app,
            "cs3Extract",
            serde_json::json!({ "url": url, "referer": referer }),
        )
        .await
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("moteur .cs3 Android uniquement (desktop : jvm-bridge extractUrl)".into())
    }
}

#[tauri::command]
async fn cs3_invoke_plugin<R: Runtime>(
    #[allow(unused_variables)] app: tauri::AppHandle<R>,
    #[allow(unused_variables)] plugin_path: String,
    #[allow(unused_variables)] class_name: Option<String>,
    #[allow(unused_variables)] action: String,
    #[allow(unused_variables)] args: Value,
) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        let args_json = serde_json::to_string(&args).map_err(|e| e.to_string())?;
        cs3_mobile(
            &app,
            "cs3Invoke",
            serde_json::json!({
                "pluginPath": plugin_path,
                "className": class_name,
                "method": action,
                "argsJson": args_json,
            }),
        )
        .await
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("moteur .cs3 Android uniquement (desktop : jvm-bridge)".into())
    }
}

#[tauri::command]
async fn audio_tracks<R: Runtime>(#[allow(unused_variables)] app: tauri::AppHandle<R>) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        cs3_mobile(&app, "audioTracks", serde_json::json!({})).await
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("audio_tracks (ExoPlayer) est Android-only ; desktop : probe_audio_tracks (ffprobe/mpv)".into())
    }
}

#[tauri::command]
async fn set_audio_track<R: Runtime>(
    #[allow(unused_variables)] app: tauri::AppHandle<R>,
    #[allow(unused_variables)] track_id: String,
) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        cs3_mobile(&app, "setAudioTrack", serde_json::json!({ "trackId": track_id })).await
    }
    #[cfg(not(target_os = "android"))]
    {
        Err("set_audio_track (ExoPlayer) est Android-only ; desktop : play_with_audio".into())
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("netflyplayer")
        .invoke_handler(tauri::generate_handler![
            play,
            cs3_search_plugins,
            cs3_load_links,
            cs3_extract_url,
            cs3_invoke_plugin,
            audio_tracks,
            set_audio_track
        ])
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
