//! P2P engine built on `librqbit` (pure Rust, no libtorrent/C++ dependency).
//!
//! A torrent is added once per app session (`Session::new_with_opts`, same
//! pattern rqbit's own desktop app uses) and files are served for sequential
//! playback: mpv/ExoPlayer open an HTTP URL and read it with byte-range
//! requests, while librqbit prioritises the pieces that range actually needs
//! instead of downloading the torrent front-to-back.

use std::path::PathBuf;
use std::sync::Arc;

use librqbit::{AddTorrent, AddTorrentOptions, Session, SessionOptions};
use serde::Serialize;
use tauri::State;
use tokio::sync::Mutex as AsyncMutex;

use crate::AppState;

pub struct TorrentEngine {
    pub session: Arc<Session>,
}

#[derive(Debug, Serialize)]
pub struct TorrentLaunch {
    pub id: String,
    pub name: Option<String>,
    pub output_dir: String,
}

async fn ensure_session(
    torrents: &Arc<AsyncMutex<Option<TorrentEngine>>>,
) -> Result<Arc<Session>, String> {
    let mut guard = torrents.lock().await;
    if let Some(engine) = guard.as_ref() {
        return Ok(engine.session.clone());
    }

    let download_dir: PathBuf = dirs::download_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Netfly");
    std::fs::create_dir_all(&download_dir).map_err(|e| e.to_string())?;

    let session = Session::new_with_opts(download_dir, SessionOptions::default())
        .await
        .map_err(|e| format!("could not start librqbit session: {e:#}"))?;

    *guard = Some(TorrentEngine {
        session: session.clone(),
    });
    Ok(session)
}

/// Adds a magnet link or `.torrent` URL/path and returns its id. Sequential
/// (streaming) download mode is librqbit's default piece-priority behaviour
/// for a file being read, so no extra flag is required here; priorities
/// follow whichever byte ranges the player actually requests.
#[tauri::command]
pub async fn torrent_add(
    state: State<'_, AppState>,
    source: String,
) -> Result<TorrentLaunch, String> {
    let session = ensure_session(&state.torrents).await?;

    let add = if source.starts_with("magnet:") {
        AddTorrent::Url(source.clone().into())
    } else if source.starts_with("http://") || source.starts_with("https://") {
        AddTorrent::Url(source.clone().into())
    } else {
        let bytes = std::fs::read(&source).map_err(|e| format!("cannot read {source}: {e}"))?;
        AddTorrent::TorrentFileBytes(bytes.into())
    };

    let response = session
        .add_torrent(add, Some(AddTorrentOptions::default()))
        .await
        .map_err(|e| format!("could not add torrent: {e:#}"))?;

    let id = response.id().map(|id| id.to_string()).unwrap_or_default();
    let name = response.details().ok().map(|d| d.name().to_string());

    Ok(TorrentLaunch {
        id,
        name,
        output_dir: session.output_folder().to_string_lossy().to_string(),
    })
}

/// Local HTTP URL the player should open for sequential/range playback.
/// librqbit's own HTTP API (enabled on the session) serves file bytes with
/// Range support, so this just points at it rather than re-implementing
/// range serving in this crate.
#[tauri::command]
pub fn torrent_stream_url(id: String, file_index: usize) -> String {
    format!("http://127.0.0.1:3030/torrents/{id}/stream/{file_index}")
}
