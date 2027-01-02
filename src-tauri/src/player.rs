//! Native video playback.
//!
//! - Windows/macOS/Linux: shells out to `mpv` (expects `mpv` resolvable on
//!   PATH, or bundled under `resources/mpv/` and resolved by
//!   `resolve_mpv_binary`). mpv handles H.265/HDR via hardware decode and
//!   accepts a second, independent audio track with `--audio-file`, which is
//!   how a VF track extracted from Uqload gets muxed onto a 4K VO torrent.
//! - Android: `play_with_audio` is a stub. Playback goes through the Kotlin
//!   Tauri plugin (`PlayerPlugin.kt`) and ExoPlayer (MergingMediaSource).
//!
//! `probe_audio_tracks` lists the audio tracks of a stream (language, codec,
//! channels) so the UI can offer them in the Audio menu.

use std::process::{Command, Stdio};

/// Phase 5.3 (P0-5) : chaque `Command::new` d'un binaire console Windows alloue
/// une NOUVELLE fenêtre terminal — l'utilisateur voyait ces fenêtres s'ouvrir et
/// se fermer 2 à 10+ fois (ffprobe à chaque sonde, fallback mpv, pont JVM).
/// `CREATE_NO_WINDOW` (0x08000000) supprime la console sans toucher au
/// comportement des GUI (mpv affiche toujours sa fenêtre vidéo).
#[cfg(windows)]
use std::os::windows::process::CommandExt; // creation_flags (P0-5)

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn hide_console(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(CREATE_NO_WINDOW)
}
#[cfg(not(windows))]
fn hide_console(cmd: &mut Command) -> &mut Command {
    cmd
}

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

fn resolve_ffprobe_binary() -> std::path::PathBuf {
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .map(|d| d.join("resources").join("ffmpeg").join(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" }));

    if let Some(path) = bundled {
        if path.exists() {
            return path;
        }
    }
    std::path::PathBuf::from(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" })
}

#[tauri::command]
pub fn mpv_play(url: String, audio_url: Option<String>, title: Option<String>) -> Result<(), String> {
    play_with_audio(PlayRequest {
        url,
        audio_url,
        audio_delay_ms: None,
        subtitle_url: None,
        title,
        audio_track: None,
        embedded_audio_count: None,
    })
}

/// A playback request that can mix three independent inputs: a video source
/// (torrent stream URL, HLS, local file), an external audio track, and an
/// external subtitle file. Nothing is re-encoded.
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
    /// Embedded audio track to play (1-based, the `aid` returned by
    /// `probe_audio_tracks`). Ignored when an external audio file is given.
    #[serde(default)]
    pub audio_track: Option<u32>,
    /// Number of audio tracks already inside the video. mpv numbers external
    /// tracks after the embedded ones, so the external track is
    /// `embedded_audio_count + 1`. Defaults to 1 when unknown.
    #[serde(default)]
    pub embedded_audio_count: Option<u32>,
}

/// One audio track of a stream.
#[derive(Debug, Serialize, Clone)]
pub struct AudioTrack {
    /// 1-based position among the audio tracks: the value mpv expects in `--aid`.
    pub aid: u32,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<u32>,
    pub default: bool,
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

fn probe_with_ffprobe(video: &str) -> Result<Vec<AudioTrack>, String> {
    let mut cmd = Command::new(resolve_ffprobe_binary());
    hide_console(&mut cmd);
    let out = cmd
        .args([
            "-v",
            "error",
            "-rw_timeout",
            "15000000",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index,codec_name,channels:stream_tags=language,title:stream_disposition=default",
            "-of",
            "json",
            "-i",
        ])
        .arg(video)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ffprobe unavailable: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe exited with {}", out.status));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe json: {e}"))?;
    let streams = v
        .get("streams")
        .and_then(Value::as_array)
        .ok_or_else(|| "ffprobe returned no streams".to_string())?;
    Ok(streams
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let tags = s.get("tags");
            let tag = |k: &str| {
                tags.and_then(|t| t.get(k))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            AudioTrack {
                aid: i as u32 + 1,
                language: tag("language"),
                title: tag("title"),
                codec: s.get("codec_name").and_then(Value::as_str).map(str::to_string),
                channels: s.get("channels").and_then(Value::as_u64).map(|c| c as u32),
                default: s
                    .get("disposition")
                    .and_then(|d| d.get("default"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    == 1,
            }
        })
        .collect())
}

/// Fallback when ffprobe is not installed: ask mpv itself (it is required for
/// playback anyway) to print its `track-list` property as JSON.
fn probe_with_mpv(video: &str) -> Result<Vec<AudioTrack>, String> {
    let mut cmd = Command::new(resolve_mpv_binary());
    hide_console(&mut cmd);
    let out = cmd
        .args([
            "--no-config",
            "--vo=null",
            "--ao=null",
            "--end=0.2",
            "--really-quiet",
            "--term-playing-msg=${=track-list}",
            "--",
        ])
        .arg(video)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("mpv unavailable: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let start = text.find('[').ok_or_else(|| "mpv printed no track-list".to_string())?;
    let end = text.rfind(']').ok_or_else(|| "mpv track-list is truncated".to_string())?;
    if end < start {
        return Err("mpv track-list is malformed".into());
    }
    let v: Value = serde_json::from_str(&text[start..=end]).map_err(|e| format!("mpv json: {e}"))?;
    let arr = v.as_array().ok_or_else(|| "mpv track-list is not an array".to_string())?;
    Ok(arr
        .iter()
        .filter(|t| t.get("type").and_then(Value::as_str) == Some("audio"))
        .map(|t| AudioTrack {
            aid: t.get("id").and_then(Value::as_u64).unwrap_or(0) as u32,
            language: t.get("lang").and_then(Value::as_str).map(str::to_string),
            title: t.get("title").and_then(Value::as_str).map(str::to_string),
            codec: t.get("codec").and_then(Value::as_str).map(str::to_string),
            channels: t.get("demux-channel-count").and_then(Value::as_u64).map(|c| c as u32),
            default: t.get("default").and_then(Value::as_bool).unwrap_or(false),
        })
        .collect())
}

/// Lists the audio tracks (language, codec, channels) of a stream. Tries
/// ffprobe first, then mpv. Runs off the main thread: probing a remote or
/// torrent stream can take several seconds.
#[tauri::command]
pub async fn probe_audio_tracks(url: String) -> Result<Vec<AudioTrack>, String> {
    let video = safe_input(&url)?;
    let joined = tauri::async_runtime::spawn_blocking(move || match probe_with_ffprobe(&video) {
        Ok(tracks) => Ok(tracks),
        Err(e1) => probe_with_mpv(&video).map_err(|e2| format!("{e1}; {e2}")),
    })
    .await
    .map_err(|e| e.to_string())?;
    joined
}

#[tauri::command]
pub fn play_with_audio(req: PlayRequest) -> Result<(), String> {
    if cfg!(target_os = "android") {
        return Err("play_with_audio is desktop-only; Android uses PlayerPlugin.kt + ExoPlayer".into());
    }

    let video = safe_input(&req.url)?;
    let mpv_binary = resolve_mpv_binary();
    let log_path = std::env::temp_dir().join("netfly-mpv-playback.log");
    let mut cmd = Command::new(&mpv_binary);
    hide_console(&mut cmd); // P0-5 : pas de console autour du player mpv
    cmd.arg(&video)
        .arg("--force-window=yes")
        .arg("--hwdec=auto-safe")
        .arg(format!("--log-file={}", log_path.display()))
        .arg("--msg-level=all=info");
    log::info!(
        "[mpv] lancement du lecteur natif : binaire={} log={}",
        mpv_binary.display(),
        log_path.display()
    );

    if let Some(a) = req.audio_url.as_deref() {
        let audio = safe_input(a)?;
        cmd.arg(format!("--audio-file={audio}"));
        // External tracks are numbered after the embedded ones.
        let embedded = req.embedded_audio_count.unwrap_or(1).min(64);
        cmd.arg(format!("--aid={}", embedded + 1));
    } else if let Some(n) = req.audio_track {
        cmd.arg(format!("--aid={}", n.clamp(1, 64)));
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
        .map(|child| {
            log::info!("[mpv] processus lancé pid={} log={}", child.id(), log_path.display());
            drop(child);
        })
        .map_err(|e| format!("could not launch mpv ({}): {e}", mpv_binary.display()))
}
