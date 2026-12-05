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
    if cfg!(target_os = "android") {
        return Err("mpv_play is a desktop-only command; Android uses PlayerPlugin.kt + ExoPlayer".into());
    }

    let mut cmd = Command::new(resolve_mpv_binary());
    cmd.arg(&url).arg("--force-window=yes").arg("--hwdec=auto-safe");
    if let Some(audio) = audio_url {
        cmd.arg(format!("--audio-file={audio}"));
    }

    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("could not launch mpv ({}): {e}", resolve_mpv_binary().display()))
}
