//! P2P engine built on `librqbit` (pure Rust, no libtorrent/C++ dependency).
//!
//! Flow:
//! 1. `torrent_add` adds a magnet / .torrent URL / local .torrent to a single
//!    librqbit session and remembers the handle under its id.
//! 2. The first time the engine starts, a tiny HTTP/1.1 server is bound on
//!    127.0.0.1 (random free port). It is loopback only, never exposed.
//! 3. `torrent_stream_url(id, file)` returns
//!    `http://127.0.0.1:<port>/torrents/<id>/stream/<file>`.
//! 4. A GET on that URL opens `ManagedTorrent::stream(file)` (AsyncRead +
//!    AsyncSeek). A `Range` header seeks the stream and answers 206, so mpv,
//!    ExoPlayer and `<video>` can scrub. librqbit prioritises the pieces that
//!    the reader actually needs instead of downloading front-to-back.
//!
//! librqbit 9.1: `ManagedTorrentHandle` is crate-private, it is an
//! `Arc<ManagedTorrent>`. `ManagedTorrent::stream` is async and already waits
//! for the torrent to be initialised (metadata + file check).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions};
use serde::Serialize;
use tauri::{Manager, State};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex as AsyncMutex;

use crate::AppState;

type TorrentHandle = Arc<ManagedTorrent>;
type Handles = Arc<AsyncMutex<HashMap<String, TorrentHandle>>>;

/* ------------------------------------------------------------------ */
/* P5.10 B-2 — registre my-torrents.json                                */
/*                                                                      */
/* Les fichiers du torrent n'apparaissent dans Downloads qu'au premier   */
/* octet écrit (pré-allocation librqbit) : avant ce fix, « Télécharger */
/* → rien ne se passait » tant que le disque restait vide. Le registre   */
/* <AppData>/Netfly/my-torrents.json (objet {id → entrée}) est écrit     */
/* IMMÉDIATEMENT à chaque torrent_add et lu par downloads_list pour      */
/* afficher l'entrée avec une barre indéterminée honnête.               */
/* ------------------------------------------------------------------ */

fn my_torrents_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("my-torrents.json")
}

fn read_my_torrents(data_dir: &std::path::Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(my_torrents_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| match v {
            serde_json::Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

fn write_my_torrent(data_dir: &std::path::Path, id: &str, entry: serde_json::Value) {
    let mut map = read_my_torrents(data_dir);
    map.insert(id.to_string(), entry);
    if let Ok(s) = serde_json::to_string_pretty(&map) {
        let _ = std::fs::write(my_torrents_path(data_dir), s);
        log::info!("my-torrents.json : entrée {id} inscrite");
    }
}

fn remove_my_torrent(data_dir: &std::path::Path, id: &str) -> bool {
    let mut map = read_my_torrents(data_dir);
    if map.remove(id).is_some() {
        if let Ok(s) = serde_json::to_string_pretty(&map) {
            let _ = std::fs::write(my_torrents_path(data_dir), s);
        }
        return true;
    }
    false
}

pub struct TorrentEngine {
    pub session: Arc<Session>,
    pub download_dir: PathBuf,
    pub port: u16,
    pub handles: Handles,
}

#[derive(Debug, Serialize)]
pub struct TorrentLaunch {
    pub id: String,
    pub name: Option<String>,
    pub output_dir: String,
    pub already_managed: bool,
    /// Ready-to-play URL for file 0 (the player can ask for another index).
    pub stream_url: String,
}

async fn ensure_engine(
    torrents: &Arc<AsyncMutex<Option<TorrentEngine>>>,
    download_dir: &PathBuf,
) -> Result<(Arc<Session>, PathBuf, u16, Handles), String> {
    let mut guard = torrents.lock().await;
    if let Some(e) = guard.as_ref() {
        return Ok((e.session.clone(), e.download_dir.clone(), e.port, e.handles.clone()));
    }

    // Feature B (mission Phase 2) : stockage APP-ONLY —
    // <AppData>/Netfly/Downloads (Windows) / <filesDir>/Downloads (Android),
    // jamais le dossier Téléchargements système ni la galerie.
    std::fs::create_dir_all(download_dir).map_err(|e| e.to_string())?;
    let download_dir: PathBuf = download_dir.to_path_buf();

    // P1-5 (Phase 5.3) — la popup « Pare-feu Windows Defender a bloqué certaines
    // fonctionnalités de Netfly » venait du LISTENER BitTorrent de librqbit
    // (par défaut [::]:0, toutes interfaces — Windows propose alors d'autoriser
    // les connexions entrantes). Fix :
    //   · listener BT/uTP sur 127.0.0.1 uniquement (loopback ne déclenche
    //     JAMAIS la popup pare-feu) ;
    //   · DHT et LSD désactivés (aucun socket entrant public) ;
    //   · trackers publics statiques pour la découverte de pairs (les magnets
    //     en embarquent déjà — ceux-ci couvrent les liens nus).
    // Les connexions SORTANTES (download/stream) restent intactes : le
    // streaming progressif et le téléchargement fonctionnent comme avant.
    let mut opts = SessionOptions::default();
    opts.listen = Some(librqbit::ListenerOptions {
        listen_addr: std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)),
        ..Default::default()
    });
    opts.dht = None;
    opts.disable_local_service_discovery = true;
    opts.trackers = [
        "udp://tracker.opentrackr.org:1337/announce",
        "udp://open.demonii.com:1337/announce",
        "udp://tracker.openbittorrent.com:6969/announce",
        "udp://exodus.desync.com:6969/announce",
        "http://tracker.openbittorrent.com:80/announce",
        "https://tracker.tamersunion.org:443/announce",
    ]
    .iter()
    .filter_map(|u| url::Url::parse(u).ok())
    .collect();
    let session = Session::new_with_opts(download_dir.clone(), opts)
        .await
        .map_err(|e| format!("could not start librqbit session: {e:#}"))?;

    let handles: Handles = Arc::new(AsyncMutex::new(HashMap::new()));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("could not bind stream server: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    tokio::spawn(serve(listener, handles.clone()));
    log::info!("serveur de flux torrent sur 127.0.0.1:{port}");

    *guard = Some(TorrentEngine {
        session: session.clone(),
        download_dir: download_dir.clone(),
        port,
        handles: handles.clone(),
    });
    Ok((session, download_dir, port, handles))
}

/// Prévisualise un torrent sans lancer le téléchargement (librqbit list_only).
/// La PWA peut donc demander les fichiers choisis AVANT de démarrer le torrent.
#[derive(Debug, Serialize)]
pub struct TorrentPreview {
    pub name: Option<String>,
    pub files: Vec<TorrentFileInfo>,
}

#[tauri::command]
pub async fn torrent_preview(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: String,
) -> Result<TorrentPreview, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let downloads = data_dir.join("Downloads");
    let (session, _, _, _) = ensure_engine(&state.torrents, &downloads).await?;
    let add = if source.starts_with("magnet:") || source.starts_with("http://") || source.starts_with("https://") {
        AddTorrent::from_url(source)
    } else {
        let bytes = std::fs::read(&source).map_err(|e| format!("cannot read {source}: {e}"))?;
        AddTorrent::from_bytes(bytes)
    };
    let response = session
        .add_torrent(add, Some(AddTorrentOptions {
            list_only: true,
            ..Default::default()
        }))
        .await
        .map_err(|e| format!("could not inspect torrent: {e:#}"))?;
    match response {
        AddTorrentResponse::ListOnly(list) => {
            let name = list.info.name().map(|value| value.to_string());
            let files = list.info.iter_file_details().enumerate().map(|(index, file)| TorrentFileInfo {
                index,
                name: file.filename.to_string(),
                size_bytes: file.len,
            }).collect();
            Ok(TorrentPreview { name, files })
        }
        AddTorrentResponse::AlreadyManaged(_, handle) => {
            // list_only can return AlreadyManaged when the magnet is already
            // active. Reuse its metadata without starting or changing a task.
            let name = handle.name();
            let files = handle
                .with_metadata(|m| {
                    m.file_infos
                        .iter()
                        .enumerate()
                        .map(|(index, file)| TorrentFileInfo {
                            index,
                            name: file.relative_filename.display().to_string(),
                            size_bytes: file.len,
                        })
                        .collect::<Vec<_>>()
                })
                .map_err(|e| format!("torrent metadata not ready: {e:#}"))?;
            Ok(TorrentPreview { name, files })
        }
        AddTorrentResponse::Added(_, _) => {
            Err("torrent preview unexpectedly started a download".into())
        }
    }
}

#[tauri::command]
pub async fn torrent_add(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: String,
    /// P1-4/P1-6 (Phase 5.3) : sélection de fichiers AVANT le téléchargement
    /// (mix audio VF/VO = un fichier par release, sous-titres intégrés…).
    /// Vide/null = tout le torrent (comportement historique).
    file_indices: Option<Vec<usize>>,
) -> Result<TorrentLaunch, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir: {e}"))?;
    let downloads = data_dir.join("Downloads");
    let (session, download_dir, port, handles) = ensure_engine(&state.torrents, &downloads).await?;

    let add = if source.starts_with("magnet:") || source.starts_with("http://") || source.starts_with("https://") {
        AddTorrent::from_url(source.clone())
    } else {
        let bytes = std::fs::read(&source).map_err(|e| format!("cannot read {source}: {e}"))?;
        AddTorrent::from_bytes(bytes)
    };

    let response = session
        .add_torrent(add, Some(AddTorrentOptions {
            overwrite: true,
            only_files: file_indices.clone(),
            ..Default::default()
        }))
        .await
        .map_err(|e| format!("could not add torrent: {e:#}"))?;

    let (id, handle, already_managed) = match response {
        AddTorrentResponse::Added(id, h) => (id, h, false),
        AddTorrentResponse::AlreadyManaged(id, h) => (id, h, true),
        AddTorrentResponse::ListOnly(_) => {
            return Err("torrent was added in list-only mode; no download started".into());
        }
    };
    let id = id.to_string();
    let name = handle.name();
    handles.lock().await.insert(id.clone(), handle);

    // P5.10 B-2 : inscription IMMÉDIATE dans my-torrents.json — l'entrée
    // apparaît dans Téléchargements avant même le premier octet écrit.
    write_my_torrent(
        &data_dir,
        &id,
        serde_json::json!({
            "id": id.clone(),
            "magnet": source,
            "title": name.clone(),
            "added_ms": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            "status": "downloading",
            "progress": 0.0,
        }),
    );

    Ok(TorrentLaunch {
        stream_url: format!("http://127.0.0.1:{port}/torrents/{id}/stream/0"),
        id,
        name,
        output_dir: download_dir.to_string_lossy().to_string(),
        already_managed,
    })
}

/// Un fichier du torrent (sélection `file_idx` côté UI — P1-6).
#[derive(Debug, Serialize)]
pub struct TorrentFileInfo {
    pub index: usize,
    pub name: String,
    pub size_bytes: u64,
}

/// Liste les fichiers d'un torrent ajouté (le lecteur choisit son `file_idx`).
#[tauri::command]
pub async fn torrent_files(state: State<'_, AppState>, id: String) -> Result<Vec<TorrentFileInfo>, String> {
    let guard = state.torrents.lock().await;
    let engine = guard.as_ref().ok_or("torrent engine not started")?;
    let handle = engine
        .handles
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or("unknown torrent id")?;
    let files = handle
        .with_metadata(|m| {
            m.file_infos
                .iter()
                .enumerate()
                .map(|(i, fi)| TorrentFileInfo {
                    index: i,
                    name: fi.relative_filename.display().to_string(),
                    size_bytes: fi.len,
                })
                .collect::<Vec<_>>()
        })
        .map_err(|e| format!("metadata not ready: {e:#}"))?;
    Ok(files)
}

/// P1-4 (Phase 5.3) : remplace la sélection de fichiers d'un torrent DÉJÀ
/// ajouté — le mix audio (VF/VO = un fichier par release) change sans
/// re-télécharger ce qui est déjà là. `[]` (vide) = TOUS les fichiers.
#[tauri::command]
pub async fn torrent_update_files(state: State<'_, AppState>, id: String, file_indices: Vec<usize>) -> Result<bool, String> {
    let guard = state.torrents.lock().await;
    let engine = guard.as_ref().ok_or("torrent engine not started")?;
    let handle = engine
        .handles
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or("unknown torrent id")?;
    // [] = tous les fichiers (l'index complet vient des métadonnées).
    let selected: Vec<usize> = if file_indices.is_empty() {
        handle
            .with_metadata(|m| (0..m.file_infos.len()).collect())
            .map_err(|e| format!("metadata not ready: {e:#}"))?
    } else {
        file_indices
    };
    let set: std::collections::HashSet<usize> = selected.into_iter().collect();
    engine.session.update_only_files(&handle, &set).await
        .map(|_| true)
        .map_err(|e| format!("update files: {e:#}"))
}

/// URL served by the local Range server. Errors if the engine is not started.
#[tauri::command]
pub async fn torrent_stream_url(state: State<'_, AppState>, id: String, file_index: usize) -> Result<String, String> {
    let guard = state.torrents.lock().await;
    let engine = guard.as_ref().ok_or("torrent engine not started (call torrent_add first)")?;
    Ok(format!("http://127.0.0.1:{}/torrents/{id}/stream/{file_index}", engine.port))
}

/* ------------------------------------------------------------------ */
/* P0-2 (Phase 5.11) — statut, pause, reprise                          */
/*                                                                      */
/* La page Téléchargements montrait une barre indéterminée éternelle :  */
/* aucune commande ne savait dire OÙ en était un torrent. Trois         */
/* commandes comblent le trou (librqbit 9.1 : Session::pause/unpause     */
/* + ManagedTorrentHandle::stats()) :                                   */
/*   · torrent_status  → % réel, octets, vitesse, ETA, état (paused…)   */
/*   · torrent_pause   → librqbit pause() (l'état est inscrit dans      */
/*                       my-torrents.json pour survivre au redémarrage) */
/*   · torrent_resume  → librqbit unpause()                             */
/* ------------------------------------------------------------------ */

#[derive(Debug, Serialize)]
pub struct TorrentStatus {
    pub id: String,
    /// live | paused | initializing | error | unknown (moteur non démarré)
    pub state: String,
    pub paused: bool,
    /// 0.0-100.0 — pourcentage RÉEL (progress_bytes / total_bytes).
    pub progress_pct: f32,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    /// Vitesse de téléchargement instantanée (octets/s) — 0 si live absent.
    pub download_speed_bps: u64,
    /// Secondes restantes estimées par librqbit (None = inconnu / terminé).
    pub eta_seconds: Option<u64>,
    pub finished: bool,
    pub error: Option<String>,
}

fn stats_to_status(id: &str, stats: librqbit::TorrentStats) -> TorrentStatus {
    use librqbit::TorrentStatsState;
    let (state_name, paused) = match stats.state {
        TorrentStatsState::Initializing { paused } => ("initializing", paused),
        TorrentStatsState::Live => ("live", false),
        TorrentStatsState::Paused => ("paused", true),
        TorrentStatsState::Error => ("error", false),
    };
    let pct = if stats.total_bytes > 0 {
        ((stats.progress_bytes as f64 / stats.total_bytes as f64) * 100.0).min(100.0) as f32
    } else { 0.0 };
    let live = stats.live.as_ref();
    TorrentStatus {
        id: id.to_string(),
        state: state_name.to_string(),
        paused,
        progress_pct: pct,
        downloaded_bytes: stats.progress_bytes,
        total_bytes: stats.total_bytes,
        download_speed_bps: live.map(|l| l.download_speed.as_bytes()).unwrap_or(0),
        // P5.12 : ETA calculée ICI (octets restants / vitesse mesurée) — le
        // champ `time_remaining` de librqbit 9.1 renvoie une structure à champ
        // PRIVÉ (`DurationWithHumanReadable.0` → E0616 sur les 5 derniers runs
        // CI du 28/12 : build-exe/build-apk/CI/e2e rouges, donc P0-2/P0-4
        // jamais livrés dans l'APK/EXE installé). Le calcul local n'utilise que
        // l'API publique, est déterministe et se met à jour à chaque interro.
        eta_seconds: {
            let speed = live.map(|l| l.download_speed.as_bytes()).unwrap_or(0);
            let remaining = stats.total_bytes.saturating_sub(stats.progress_bytes);
            if !stats.finished && speed > 0 && remaining > 0 { Some(remaining / speed) } else { None }
        },
        finished: stats.finished,
        error: stats.error.clone(),
    }
}

/// Progression RÉELLE d'un torrent (% + vitesse + ETA). `None` si le moteur
/// n'a pas démarré ou si l'id est inconnu (ex. après redémarrage de l'app —
/// la session librqbit ne reprend les torrents qu'au prochain torrent_add).
#[tauri::command]
pub async fn torrent_status(state: State<'_, AppState>, id: String) -> Result<Option<TorrentStatus>, String> {
    let guard = state.torrents.lock().await;
    let Some(engine) = guard.as_ref() else { return Ok(None); };
    let Some(handle) = engine.handles.lock().await.get(&id).cloned() else { return Ok(None); };
    Ok(Some(stats_to_status(&id, handle.stats())))
}

/// Met à jour le statut persisté (my-torrents.json) pour refléter pause/reprise.
fn set_my_torrent_status(data_dir: &std::path::Path, id: &str, status: &str) {
    let mut map = read_my_torrents(data_dir);
    if let Some(entry) = map.get_mut(id) {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("status".into(), serde_json::Value::String(status.to_string()));
            if let Ok(s) = serde_json::to_string_pretty(&map) {
                let _ = std::fs::write(my_torrents_path(data_dir), s);
            }
        }
    }
}

/// Pause un torrent actif (les octets écrits restent sur le disque ; la
/// lecture du fichier partiel continue de fonctionner en Range 206).
#[tauri::command]
pub async fn torrent_pause(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let guard = state.torrents.lock().await;
    let engine = guard.as_ref().ok_or("torrent engine not started")?;
    let handle = engine
        .handles
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or("unknown torrent id")?;
    engine.session.pause(&handle).await.map_err(|e| format!("pause: {e:#}"))?;
    set_my_torrent_status(&data_dir, &id, "paused");
    log::info!("torrent {id} : pause demandée");
    Ok(true)
}

/// Reprend un torrent en pause.
#[tauri::command]
pub async fn torrent_resume(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let guard = state.torrents.lock().await;
    let engine = guard.as_ref().ok_or("torrent engine not started")?;
    let handle = engine
        .handles
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or("unknown torrent id")?;
    engine.session.unpause(&handle).await.map_err(|e| format!("resume: {e:#}"))?;
    set_my_torrent_status(&data_dir, &id, "downloading");
    log::info!("torrent {id} : reprise");
    Ok(true)
}


/* ------------------------------------------------------------------ */
/* Minimal HTTP/1.1 Range server                                       */
/* ------------------------------------------------------------------ */

async fn serve(listener: TcpListener, handles: Handles) {
    loop {
        let Ok((sock, _)) = listener.accept().await else { continue };
        let handles = handles.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_conn(sock, handles).await {
                log::debug!("connexion de flux terminée : {e}");
            }
        });
    }
}

fn parse_range(v: &str, len: u64) -> Option<(u64, u64)> {
    let spec = v.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (a, b) = first.split_once('-')?;
    if len == 0 {
        return None;
    }
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        let start = len.saturating_sub(n);
        return Some((start, len - 1));
    }
    let start: u64 = a.parse().ok()?;
    let end: u64 = if b.is_empty() { len - 1 } else { b.parse::<u64>().ok()?.min(len - 1) };
    if start > end || start >= len {
        return None;
    }
    Some((start, end))
}

fn mime_for(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".mkv") { "video/x-matroska" }
    else if n.ends_with(".mp4") || n.ends_with(".m4v") { "video/mp4" }
    else if n.ends_with(".webm") { "video/webm" }
    else if n.ends_with(".avi") { "video/x-msvideo" }
    else { "application/octet-stream" }
}

async fn reply(sock: &mut TcpStream, status: &str) -> std::io::Result<()> {
    let body = status.as_bytes();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(body).await
}

async fn handle_conn(mut sock: TcpStream, handles: Handles) -> anyhow::Result<()> {
    // Read headers (cap 16 KB).
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 1024];
    loop {
        let n = sock.read(&mut tmp).await?;
        if n == 0 { return Ok(()); }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
        if buf.len() > 16 * 1024 { reply(&mut sock, "431 Request Header Fields Too Large").await?; return Ok(()); }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut range_header: Option<String> = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") { range_header = Some(v.trim().to_string()); }
        }
    }

    if method == "OPTIONS" {
        sock.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Range\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    }
    if method != "GET" && method != "HEAD" {
        reply(&mut sock, "405 Method Not Allowed").await?;
        return Ok(());
    }

    // /torrents/{id}/stream/{file}
    let seg: Vec<&str> = path.trim_start_matches('/').split('?').next().unwrap_or("").split('/').collect();
    if seg.len() != 4 || seg[0] != "torrents" || seg[2] != "stream" {
        reply(&mut sock, "404 Not Found").await?;
        return Ok(());
    }
    let id = seg[1].to_string();
    let Ok(file_index) = seg[3].parse::<usize>() else {
        reply(&mut sock, "400 Bad Request").await?;
        return Ok(());
    };

    let handle: Option<TorrentHandle> = { handles.lock().await.get(&id).cloned() };
    let Some(handle) = handle else {
        reply(&mut sock, "404 Not Found").await?;
        return Ok(());
    };

    // `stream` waits for metadata + initial check on a fresh magnet.
    let mut stream = match handle.clone().stream(file_index).await {
        Ok(s) => s,
        Err(e) => {
            log::warn!("flux({file_index}) en échec : {e:#}");
            reply(&mut sock, "503 Service Unavailable").await?;
            return Ok(());
        }
    };
    let len: u64 = stream.len();
    // P1-6 (Phase 5.3) : le VRAI nom de fichier (métadonnées du torrent) —
    // l'ancien code servait tout en « application/octet-stream » (nom
    // fictif « file0 ») : MIME faux, scrubbing hasardeux dans certains
    // lecteurs, et aucun nom lisible pour la télémétrie.
    let name = {
        let via_meta = handle
            .with_metadata(|m| {
                m.file_infos
                    .get(file_index)
                    .map(|fi| fi.relative_filename.display().to_string())
            })
            .ok()
            .flatten();
        via_meta.unwrap_or_else(|| format!("file{file_index}"))
    };
    let mime = mime_for(&name);
    let disp_name = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();

    let (start, end, partial) = match range_header.as_deref().and_then(|r| parse_range(r, len)) {
        Some((s, e)) => (s, e, true),
        None if range_header.is_some() && len > 0 => {
            let head = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n"
            );
            sock.write_all(head.as_bytes()).await?;
            return Ok(());
        }
        None => (0, len.saturating_sub(1), false),
    };
    let count = if len == 0 { 0 } else { end - start + 1 };

    let disp = disp_name
        .replace('\r', "")
        .replace('\n', "")
        .replace('"', "");
    let head = if partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: {mime}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{len}\r\nContent-Length: {count}\r\nContent-Disposition: inline; filename=\"{disp}\"\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Range, Accept-Ranges, Content-Length\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nAccept-Ranges: bytes\r\nContent-Length: {count}\r\nContent-Disposition: inline; filename=\"{disp}\"\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: Content-Range, Accept-Ranges, Content-Length\r\nConnection: close\r\n\r\n"
        )
    };
    sock.write_all(head.as_bytes()).await?;
    if method == "HEAD" || count == 0 {
        return Ok(());
    }

    stream.seek(std::io::SeekFrom::Start(start)).await?;
    let mut remaining = count;
    let mut chunk = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = remaining.min(chunk.len() as u64) as usize;
        let n = stream.read(&mut chunk[..want]).await?;
        if n == 0 { break; }
        if sock.write_all(&chunk[..n]).await.is_err() { break; } // player closed / seeked
        remaining -= n as u64;
    }
    Ok(())
}

/// Feature B (mission Phase 2) : liste des téléchargements app-only.
/// Un SEUL dossier : <AppData>/Netfly/Downloads — invisible de la galerie
/// système, aucun export, aucune partage. Le nom de fichier EST le titre
/// (le moteur librqbit écrit le fichier principal du torrent).
/// P5.10 B-2 : les torrents ACTIFS (registre my-torrents.json) sont fusionnés
/// avec les fichiers — l'entrée apparaît avant le premier octet écrit.
#[derive(Debug, Serialize)]
pub struct DownloadEntry {
    pub name: String,
    pub size_bytes: u64,
    pub path: String,
    pub added_ms: i64,
    // P5.10 B-2 : champs des entrées TORRENT (absents des fichiers —
    // skip_serializing_if garde le JSON compatible avec l'UI existante).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_torrent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub magnet: Option<String>,
}

#[tauri::command]
pub async fn downloads_list(app: tauri::AppHandle) -> Result<Vec<DownloadEntry>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir: {e}"))?;
    let dir = data_dir.join("Downloads");
    let mut out: Vec<DownloadEntry> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let added_ms = meta
                .created()
                .or_else(|_| meta.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            out.push(DownloadEntry {
                name: entry.file_name().to_string_lossy().to_string(),
                size_bytes: meta.len(),
                path: path.to_string_lossy().to_string(),
                added_ms,
                is_torrent: None,
                status: None,
                magnet: None,
            });
        }
    }
    // P5.10 B-2 : fusion du registre my-torrents.json (torrents actifs).
    // path = « torrent:<id> » — la suppression passe par le même identifiant.
    for (tid, v) in read_my_torrents(&data_dir) {
        let title = v
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("Torrent")
            .to_string();
        out.push(DownloadEntry {
            name: format!("[Torrent] {title}"),
            size_bytes: 0,
            path: format!("torrent:{tid}"),
            added_ms: v.get("added_ms").and_then(|x| x.as_i64()).unwrap_or(0),
            is_torrent: Some(true),
            status: v.get("status").and_then(|x| x.as_str()).map(String::from),
            magnet: v.get("magnet").and_then(|x| x.as_str()).map(String::from),
        });
    }
    out.sort_by(|a, b| b.added_ms.cmp(&a.added_ms));
    Ok(out)
}

/// Suppression DÉFINITIVE : le fichier et l'entrée disparaissent du disque
/// (aucune corbeille, aucun export — mission Feature B).
#[tauri::command]
pub async fn downloads_delete(app: tauri::AppHandle, name: String) -> Result<bool, String> {
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return Err("nom de fichier invalide".into());
    }
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir: {e}"))?;
    // P5.10 B-2 : entrée TORRENT (« torrent:<id> ») → retire l'entrée du
    // registre my-torrents.json (pas de fichier disque à supprimer — les
    // fichiers déjà écrits restent listés à part).
    if let Some(id) = name.strip_prefix("torrent:") {
        return Ok(remove_my_torrent(&data_dir, id));
    }
    let path = data_dir.join("Downloads").join(&name);
    if !path.exists() {
        return Ok(false);
    }
    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    log::info!("download supprimé (app-only) : {}", path.display());
    Ok(true)
}
