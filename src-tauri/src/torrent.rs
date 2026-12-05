//! P2P engine built on `librqbit` (pure Rust, no libtorrent/C++ dependency).
//!
//! A torrent is added once per app session and files are served for sequential
//! playback: mpv/ExoPlayer open an HTTP URL and read it with byte-range
//! requests, while librqbit prioritises the pieces that range actually needs
//! instead of downloading the torrent front-to-back.
//!
//! API shape verified against librqbit 9.x (`crates/librqbit/examples/ubuntu.rs`):
//! `session.add_torrent(AddTorrent, Option<AddTorrentOptions>)` returns an
//! `AddTorrentResponse` enum, not a struct with `.id()`/`.details()`.

use std::path::PathBuf;
use std::sync::Arc;

use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Session, SessionOptions};
use serde::Serialize;
use tauri::State;
use tokio::sync::Mutex as AsyncMutex;

use crate::AppState;

pub struct TorrentEngine {
    pub session: Arc<Session>,
    pub download_dir: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct TorrentLaunch {
    pub id: String,
    pub name: Option<String>,
    pub output_dir: String,
    /// True when this infohash was already in the session (re-opening a title).
    pub already_managed: bool,
}

async fn ensure_engine(
    torrents: &Arc<AsyncMutex<Option<TorrentEngine>>>,
) -> Result<(Arc<Session>, PathBuf), String> {
    let mut guard = torrents.lock().await;
    if let Some(engine) = guard.as_ref() {
        return Ok((engine.session.clone(), engine.download_dir.clone()));
    }

    let download_dir: PathBuf = dirs::download_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Netfly");
    std::fs::create_dir_all(&download_dir).map_err(|e| e.to_string())?;

    let session = Session::new_with_opts(download_dir.clone(), SessionOptions::default())
        .await
        .map_err(|e| format!("could not start librqbit session: {e:#}"))?;

    *guard = Some(TorrentEngine {
        session: session.clone(),
        download_dir: download_dir.clone(),
    });
    Ok((session, download_dir))
}

/// Adds a magnet link, a `.torrent` URL, or a local `.torrent` path.
///
/// `overwrite: true` matches the streaming use case: the same title can be
/// re-opened without librqbit refusing because partial files already exist.
#[tauri::command]
pub async fn torrent_add(
    state: State<'_, AppState>,
    source: String,
) -> Result<TorrentLaunch, String> {
    let (session, download_dir) = ensure_engine(&state.torrents).await?;

    let add = if source.starts_with("magnet:")
        || source.starts_with("http://")
        || source.starts_with("https://")
    {
        AddTorrent::from_url(&source)
    } else {
        let bytes = std::fs::read(&source).map_err(|e| format!("cannot read {source}: {e}"))?;
        AddTorrent::from_bytes(bytes)
    };

    let response = session
        .add_torrent(
            add,
            Some(AddTorrentOptions {
                overwrite: true,
                ..Default::default()
            }),
        )
        .await
        .map_err(|e| format!("could not add torrent: {e:#}"))?;

    let (id, handle, already_managed) = match response {
        AddTorrentResponse::Added(id, handle) => (id, Some(handle), false),
        AddTorrentResponse::AlreadyManaged(id, handle) => (id, Some(handle), true),
        AddTorrentResponse::ListOnly(_) => {
            return Err("torrent was added in list-only mode; no download started".into());
        }
    };

    // Metadata is not available yet for a fresh magnet (it arrives from peers),
    // so a missing name here is normal and must not fail the call.
    let name = handle.and_then(|h| {
        h.with_metadata(|m| m.info.name.as_ref().map(|n| n.to_string()))
            .ok()
            .flatten()
    });

    Ok(TorrentLaunch {
        id: id.to_string(),
        name,
        output_dir: download_dir.to_string_lossy().to_string(),
        already_managed,
    })
}

/// Local HTTP URL the player opens for sequential/range playback.
///
/// This points at librqbit's own HTTP API, which serves torrent file bytes
/// with `Range` support. The API is not started by this crate yet (see
/// README § "Not wired up"): until it is, this returns the URL shape only.
#[tauri::command]
pub fn torrent_stream_url(id: String, file_index: usize) -> String {
    format!("http://127.0.0.1:3030/torrents/{id}/stream/{file_index}")
}
