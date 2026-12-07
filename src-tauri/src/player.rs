//! Native video playback.
//!
//! - Windows/macOS/Linux: shells out to `mpv` (expects `mpv` resolvable on
//!   PATH, or bundled under `resources/mpv/` and resolved by
//!   `resolve_mpv_binary`). mpv handles H.265/HDR via hardware decode and
//!   accepts a second, independent audio track with `--audio-file`, which is
//!   how a VF track extracted from Uqload gets muxed onto a 4K VO torrent.
//! - Android: this command is a no-op stub. Playback on Android goes through
//!   the Kotlin Tauri plugin (`PlayerPlugin.kt`) and ExoPlayer, invoked
//!   directly from the frontend, not through this Rust command.

use std::process::Command;

use serde::Deserialize;

fn resolve_mpv_binary() -> std::path::PathBuf {
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .map(|d| d.join("resources").join("mpv").join(if cfg!(windows) { "mpv.exe" } else { "mpv" }));

    if let Some(path) = bundled {
        if path.exists() {
            return path;
        }
    }
    std::path::PathBuf::from(if cfg!(windows) { "mpv.exe" } else { "mpv" })
}

#[tauri::command]
pub fn mpv_play(url: String, audio_url: Option<String>) -> Result<(), String> {
    play_with_audio(PlayRequest { url, audio_url, audio_delay_ms: None, subtitle_url: None, title: None })
}

/// A playback request that can mix three independent inputs: a video source
/// (torrent stream URL, HLS, local file), an external audio track, and an
/// external subtitle file. This is the "4K VO torrent + extracted VF audio"
/// case: mpv muxes them at playback time, nothing is re-encoded.
#[derive(Debug, Deserialize)]
pub struct PlayRequest {
    pub url: String,
    #[serde(default)]
    pub audio_url: Option<String>,
    /// Lip-sync correction in milliseconds; positive delays the audio.
    #[serde(default)]
    pub audio_delay_ms: Option<i64>,
    #[serde(default)]
    pub subtitle_url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

/// Reject anything that is not a plain http(s) URL or an existing local path,
/// and anything that looks like an mpv option, so a crafted "url" cannot turn
/// into an extra command-line flag.
fn safe_input(value: &str) -> Result<String, String> {
    let v = value.trim();
    if v.is_empty() || v.starts_with('-') {
        return Err(format!("invalid media input: {value}"));
    }
    if v.starts_with("http://") || v.starts_with("https://") || v.starts_with("file://") {
        return Ok(v.to_string());
    }
    let p = std::path::Path::new(v);
    if p.is_absolute() && p.exists() {
        return Ok(v.to_string());
    }
    Err(format!("invalid media input: {value}"))
}

#[tauri::command]
pub fn play_with_audio(req: PlayRequest) -> Result<(), String> {
    if cfg!(target_os = "android") {
        return Err("play_with_audio is desktop-only; Android uses PlayerPlugin.kt + ExoPlayer".into());
    }

    let video = safe_input(&req.url)?;
    let mut cmd = Command::new(resolve_mpv_binary());
    cmd.arg(&video).arg("--force-window=yes").arg("--hwdec=auto-safe");

    if let Some(a) = req.audio_url.as_deref() {
        let audio = safe_input(a)?;
        cmd.arg(format!("--audio-file={audio}"));
        // Make the external track the one that plays, not the embedded VO.
        cmd.arg("--aid=2");
    }
    if let Some(ms) = req.audio_delay_ms {
        let ms = ms.clamp(-30_000, 30_000);
        cmd.arg(format!("--audio-delay={:.3}", ms as f64 / 1000.0));
    }
    if let Some(s) = req.subtitle_url.as_deref() {
        let sub = safe_input(s)?;
        cmd.arg(format!("--sub-file={sub}"));
    }
    if let Some(t) = req.title.as_deref() {
        let clean: String = t.chars().filter(|c| !c.is_control()).take(120).collect();
        if !clean.is_empty() {
            cmd.arg(format!("--force-media-title={clean}"));
        }
    }

    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("could not launch mpv ({}): {e}", resolve_mpv_binary().display()))
}
