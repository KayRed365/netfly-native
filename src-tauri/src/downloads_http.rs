//! Phase 5.4 (P0-3) — téléchargement HTTP des flux directs (VOD).
//!
//! Un flux MP4/MKV direct résolu par la PWA (sources des fiches) est écrit
//! dans le même dossier privé `<AppData>/Netfly/Downloads` que les torrents :
//! invisible de la galerie, lisible PENDANT le téléchargement (le lecteur
//! natif lit le fichier partiel via Range), supprimable depuis la page
//! Téléchargements. Progression exposée par `download_status` (taille écrite
//! vs Content-Length) — la page Téléchargements relit `downloads_list`.
//!
//! P5.12 — durcissement d'honnêteté (tests réels du 28/12 : « fichiers MP4 de
//! quelques Ko présentés comme téléchargés ») :
//!   · une réponse `text/html` / `application/json` (page d'erreur déguisée en
//!     200) est REFUSÉE avec un message explicite — jamais écrite comme .mp4 ;
//!   · un fichier écrit dont la taille ne correspond pas au Content-Length, ou
//!     dont la taille est anormalement petite (< 100 Ko, taille inconnue), est
//!     marqué ÉCHEC et supprimé — jamais « terminé » ;
//!   · un serveur qui ne parle plus (chunk muet > 30 s) fait échouer le
//!     téléchargement — plus de barre qui tourne indéfiniment ;
//!   · `download_pause` / `download_resume` : pause réelle (le fichier partiel
//!     est conservé) et reprise par requête `Range: bytes=<écrits>-` (ou
//!     reprise par segments pour le HLS) ;
//!   · HLS : segment d'initialisation `#EXT-X-MAP` téléchargé en tête, flux
//!     chiffrés AES-128 refusés avec un message clair (au lieu d'un .ts
//!     illisible), 2 essais par segment avant échec.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex as AsyncMutex;

const BFF_REFERER: &str = "https://netfly.netflyapp.workers.dev/";
/// Taille minimale crédible d'une vidéo directe quand le serveur n'annonce
/// pas de Content-Length : en dessous, c'est presque sûr une page d'erreur ou
/// une réponse tronquée — on refuse de l'appeler « téléchargement terminé ».
const MIN_PLAUSIBLE_VIDEO_BYTES: u64 = 100_000;
/// Inactivité maximale d'un serveur avant échec explicite (P5.12).
const IDLE_TIMEOUT_SECS: u64 = 30;

#[derive(Clone, Serialize)]
pub struct HttpDownloadStatus {
    pub name: String,
    /// Octets déjà écrits sur le disque.
    pub downloaded_bytes: u64,
    /// Taille totale annoncée par le serveur (0 = inconnue).
    pub total_bytes: u64,
    /// false = en cours, true = terminé (ou abandonné : voir error).
    pub done: bool,
    /// P5.12 : true après `download_pause` (le fichier partiel est conservé,
    /// `download_resume` reprend là où il s'est arrêté).
    pub paused: bool,
    pub error: Option<String>,
}

type Registry = Arc<AsyncMutex<HashMap<String, HttpDownloadStatus>>>;

/// Registre global (une seule instance par process, quel que soit le shell).
fn registry() -> Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| Arc::new(AsyncMutex::new(HashMap::new()))).clone()
}

type Controls = Arc<AsyncMutex<HashMap<String, Arc<std::sync::atomic::AtomicBool>>>>;

/// P5.12 : drapeau de pause par téléchargement (lu par la tâche d'écriture à
/// chaque chunk ; set par `download_pause`).
fn controls() -> Controls {
    static REG: OnceLock<Controls> = OnceLock::new();
    REG.get_or_init(|| Arc::new(AsyncMutex::new(HashMap::new()))).clone()
}

/// P5.12 : mémoire de reprise par téléchargement — chemin du partiel, URL
/// source et point d'avancement (octets écrits pour DIRECT, segments écrits
/// pour HLS) survivent à la fin de la tâche d'écriture, pour que
/// `download_resume` reprenne, et pour que `finish_download` puisse nettoyer
/// le bon fichier en cas d'échec.
#[derive(Clone)]
struct ResumeInfo {
    path: PathBuf,
    url: String,
    /// Octets écrits (DIRECT) — inutilisé pour HLS.
    bytes: u64,
    /// Segments déjà écrits (HLS) — inutilisé pour DIRECT.
    segments_done: usize,
    /// true = HLS (reprise par segments), false = DIRECT (reprise par Range).
    is_hls: bool,
}

type ResumeMap = Arc<AsyncMutex<HashMap<String, ResumeInfo>>>;

fn resume_map() -> ResumeMap {
    static REG: OnceLock<ResumeMap> = OnceLock::new();
    REG.get_or_init(|| Arc::new(AsyncMutex::new(HashMap::new()))).clone()
}

fn sanitize_name(raw: &str, url: &str) -> String {
    let mut name = raw
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '.' || c == '_' { c } else { '_' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        name = "telechargement".into();
    }
    // Extension honnête dérivée de l'URL (jamais une extension exécutable).
    let ext = url
        .split(['?', '#'])
        .next()
        .and_then(|p| p.rsplit('.').next())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "mp4" | "mkv" | "webm" | "m4v" | "avi" | "ts"))
        .unwrap_or_else(|| "mp4".into());
    if !name.to_ascii_lowercase().ends_with(&format!(".{}", ext)) {
        name.push('.');
        name.push_str(&ext);
    }
    name
}

/// Le serveur a-t-il répondu quelque chose qui N'EST PAS une vidéo ?
/// Les hébergeurs répondent souvent 200 + une page HTML (lien expiré, quota,
/// Cloudflare) : l'ancien code l'écrivait fidèlement dans un .mp4 de 2 Ko et
/// le déclarait « terminé ». Désormais : refus explicite.
fn looks_like_error_payload(ctype: &str) -> bool {
    let c = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    c.starts_with("text/")
        || c == "application/json"
        || c == "application/xhtml+xml"
        || c == "application/xml"
}

/// Issue d'une tâche d'écriture — la mise à jour du registre est centralisée
/// dans `finish_download` pour que pause / échec / succès soient mutuellement
/// exclusifs et honnêtes (un seul état visible par la PWA).
enum Outcome {
    Completed { written: u64, total: u64 },
    Paused { written: u64, total: u64 },
    Failed { written: u64, error: String },
}

async fn finish_download(key: &str, outcome: Outcome, reg: Registry, cleanup_on_fail: bool) {
    let failed = matches!(outcome, Outcome::Failed { .. });
    {
        let mut map = reg.lock().await;
        if let Some(s) = map.get_mut(key) {
            match outcome {
                Outcome::Completed { written, total } => {
                    s.downloaded_bytes = written;
                    s.total_bytes = total;
                    s.done = true;
                    s.paused = false;
                    s.error = None;
                }
                Outcome::Paused { written, total } => {
                    s.downloaded_bytes = written;
                    s.total_bytes = total;
                    s.done = false;
                    s.paused = true;
                    s.error = None;
                }
                Outcome::Failed { written, error } => {
                    s.downloaded_bytes = written;
                    s.done = true;
                    s.paused = false;
                    s.error = Some(error);
                }
            }
        }
    }
    if failed && cleanup_on_fail {
        // Un fichier en échec nette ne traîne pas (l'utilisateur re-télécharge ;
        // un fichier PARTIEL en pause reste sur le disque et reste lisible).
        let path = { let rm_arc = resume_map(); let rm = rm_arc.lock().await; rm.get(key).map(|i| i.path.clone()) };
        if let Some(path) = path {
            let _ = tokio::fs::remove_file(&path).await;
        }
        log::warn!("download échoué : {key}");
    }
}

/// Démarre un téléchargement HTTP en arrière-plan. Répond IMMÉDIATEMENT avec
/// l'entrée (le fichier apparaît dans Téléchargements pendant l'écriture).
#[tauri::command]
pub async fn download_start(
    app: AppHandle,
    url: String,
    name: String,
) -> Result<HttpDownloadStatus, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("URL de téléchargement invalide".into());
    }
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir: {e}"))?;
    let dir = data_dir.join("Downloads");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("mkdir downloads: {e}"))?;

    let file_name = sanitize_name(&name, &url);
    let mut path: PathBuf = dir.join(&file_name);
    // Pas d'écrasement : un second téléchargement du même titre coexiste (2).
    let mut i = 2u32;
    while path.exists() {
        let stem = file_name
            .rsplit_once('.')
            .map(|(s, _)| s.to_string())
            .unwrap_or_else(|| file_name.clone());
        let ext = file_name
            .rsplit_once('.')
            .map(|(_, e)| e.to_string())
            .unwrap_or_else(|| "mp4".into());
        path = dir.join(format!("{} ({}).{}", stem, i, ext));
        i += 1;
    }

    let status = HttpDownloadStatus {
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(file_name),
        downloaded_bytes: 0,
        total_bytes: 0,
        done: false,
        paused: false,
        error: None,
    };
    let reg = registry();
    reg.lock().await.insert(status.name.clone(), status.clone());
    let ctl = Arc::new(std::sync::atomic::AtomicBool::new(false));
    controls().lock().await.insert(status.name.clone(), ctl.clone());
    resume_map().lock().await.insert(
        status.name.clone(),
        ResumeInfo { path: path.clone(), url: url.clone(), bytes: 0, segments_done: 0, is_hls: false },
    );
    let display = path.display().to_string();
    let key = status.name.clone();
    tokio::spawn(async move {
        let outcome = run_download(url, path, reg.clone(), ctl, key.clone(), 0, false).await;
        finish_download(&key, outcome, reg, true).await;
    });

    log::info!("download HTTP démarré (app-only) : → {}", display);
    Ok(status)
}

async fn run_download(
    url: String,
    path: PathBuf,
    reg: Registry,
    ctl: Arc<std::sync::atomic::AtomicBool>,
    key: String,
    start_offset: u64,
    append: bool,
) -> Outcome {
    let client = match reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
        .build()
    {
        Ok(c) => c,
        Err(e) => return Outcome::Failed { written: start_offset, error: e.to_string() },
    };
    let mut req = client
        .get(&url)
        .header("Referer", BFF_REFERER);
    if append && start_offset > 0 {
        req = req.header("Range", format!("bytes={start_offset}-"));
    }
    let resp = match req
        .timeout(std::time::Duration::from_secs(3600))
        .send()
        .await
        .and_then(|r| r.error_for_status())
    {
        Ok(r) => r,
        Err(e) => return Outcome::Failed { written: start_offset, error: e.to_string() },
    };

    // P5.12 — GARDE CONTENT-TYPE : une page HTML/JSON déguisée en 200 ne doit
    // jamais être écrite dans un .mp4 « téléchargé avec succès ».
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if looks_like_error_payload(&ctype) {
        return Outcome::Failed {
            written: start_offset,
            error: format!("le serveur a renvoyé « {ctype} » — pas une vidéo (lien expiré ou bloqué ?) ; téléchargement annulé"),
        };
    }

    // Reprise : le serveur répond 206 (Range accepté) → on complète le partiel.
    // 200 (Range ignoré) → on repart de zéro (le fichier est tronqué).
    let mut offset = start_offset;
    let appending = append && start_offset > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    if append && start_offset > 0 && !appending {
        offset = 0;
    }
    let total = resp
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .map(|len| if appending { offset + len } else { len })
        .unwrap_or(0);

    let open = if appending {
        tokio::fs::OpenOptions::new().append(true).open(&path).await
    } else {
        tokio::fs::File::create(&path).await
    };
    let mut file = match open {
        Ok(f) => f,
        Err(e) => return Outcome::Failed { written: offset, error: format!("ouverture fichier: {e}") },
    };

    let mut stream = resp;
    let mut written = offset;
    let mut last_ping = std::time::Instant::now();
    let mut result: Outcome = Outcome::Completed { written: 0, total: 0 };
    loop {
        // P5.12 — TIMEOUT D'INACTIVITÉ : un serveur muet > 30 s fait échouer le
        // téléchargement (plus de barre qui tourne indéfiniment sur un flux
        // zombie ; un échec explicite est affiché à la place).
        let chunk = match tokio::time::timeout(std::time::Duration::from_secs(IDLE_TIMEOUT_SECS), stream.chunk()).await {
            Ok(Ok(Some(c))) => c,
            Ok(Ok(None)) => {
                result = Outcome::Completed { written, total };
                break;
            }
            Ok(Err(e)) => {
                result = Outcome::Failed { written, error: e.to_string() };
                break;
            }
            Err(_) => {
                result = Outcome::Failed {
                    written,
                    error: "le serveur ne répond plus (30 s sans octet) — téléchargement interrompu".into(),
                };
                break;
            }
        };
        if ctl.load(std::sync::atomic::Ordering::Relaxed) {
            // Pause demandée : on garde le partiel, on sort SANS marquer done.
            result = Outcome::Paused { written, total };
            break;
        }
        if let Err(e) = file.write_all(&chunk).await {
            result = Outcome::Failed { written, error: format!("écriture: {e}") };
            break;
        }
        written += chunk.len() as u64;
        if last_ping.elapsed().as_millis() >= 500 {
            last_ping = std::time::Instant::now();
            let mut map = reg.lock().await;
            if let Some(s) = map.get_mut(&key) {
                s.downloaded_bytes = written;
                s.total_bytes = total;
            }
        }
    }

    // P5.12 — CONTRÔLE D'INTÉGRITÉ : un « succès » mensonger est impossible.
    let verified = match result {
        Outcome::Completed { written, total } => {
            if total > 0 && written != total {
                Outcome::Failed {
                    written,
                    error: format!("téléchargement incomplet : {written}/{total} octets reçus — fichier supprimé"),
                }
            } else if total == 0 && written < MIN_PLAUSIBLE_VIDEO_BYTES {
                Outcome::Failed {
                    written,
                    error: format!("fichier anormalement petit ({written} octets) — contenu probablement incomplet ; téléchargement annulé"),
                }
            } else {
                match file.flush().await {
                    Ok(()) => Outcome::Completed { written, total },
                    Err(e) => Outcome::Failed { written, error: format!("flush: {e}") },
                }
            }
        }
        other => other,
    };
    // Mémoire de reprise (pour download_resume) — point d'arrêt à jour.
    {
        let rm_arc = resume_map();
        let mut rm = rm_arc.lock().await;
        if let Some(info) = rm.get_mut(&key) {
            info.bytes = match &verified {
                Outcome::Paused { written, .. } => *written,
                Outcome::Failed { written, .. } => *written,
                Outcome::Completed { written, .. } => *written,
            };
        }
    }
    verified
}

/// Progression d'un téléchargement HTTP (0 = inconnu / terminé depuis longtemps).
#[tauri::command]
pub async fn download_status(name: String) -> Result<Option<HttpDownloadStatus>, String> {
    let reg = registry();
    let map = reg.lock().await;
    Ok(map.get(&name).cloned())
}

/// P5.12 — PAUSE d'un téléchargement HTTP/HLS : l'écriture s'arrête au prochain
/// chunk, le fichier partiel est conservé, l'entrée reste visible en pause.
#[tauri::command]
pub async fn download_pause(name: String) -> Result<bool, String> {
    let ctl = {
        let ctl_arc = controls();
        let map = ctl_arc.lock().await;
        map.get(&name).cloned()
    };
    let Some(ctl) = ctl else { return Ok(false) };
    ctl.store(true, std::sync::atomic::Ordering::Relaxed);
    let reg = registry();
    let mut map = reg.lock().await;
    if let Some(s) = map.get_mut(&name) {
        if !s.done {
            s.paused = true;
        }
    }
    log::info!("download {name} : pause demandée");
    Ok(true)
}

/// P5.12 — REPRISE d'un téléchargement en pause : DIRECT reprend par requête
/// Range (octets déjà écrits conservés) ; HLS reprend au segment suivant
/// (segments déjà écrits conservés). Le fichier partiel n'est repris depuis
/// zéro que si le serveur refuse Range (200 → reprise complète).
#[tauri::command]
pub async fn download_resume(
    app: AppHandle,
    name: String,
) -> Result<Option<HttpDownloadStatus>, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir: {e}"))?;
    let dir = data_dir.join("Downloads");
    let (info, status, ctl) = {
        let rm_arc = resume_map();
        let rm = rm_arc.lock().await;
        let reg = registry();
        let map = reg.lock().await;
        let ctl_arc2 = controls();
        let ctls = ctl_arc2.lock().await;
        let st = map.get(&name).cloned();
        match (rm.get(&name).cloned(), st) {
            (Some(i), Some(s)) => (i, s, ctls.get(&name).cloned()),
            _ => return Ok(None),
        }
    };
    let Some(ctl) = ctl else { return Ok(None) };
    // Un téléchargement terminé ou en erreur ne se reprend pas (ré-télécharger
    // crée une nouvelle entrée ; « Réessayer » côté PWA appelle download_start).
    if status.done {
        return Ok(Some(status));
    }
    ctl.store(false, std::sync::atomic::Ordering::Relaxed);
    {
        let reg = registry();
        let mut map = reg.lock().await;
        if let Some(s) = map.get_mut(&name) {
            s.paused = false;
            s.error = None;
        }
    }
    let reg = registry();
    let key = name.clone();
    if info.is_hls {
        let path = dir.join(&name);
        let segments_done = info.segments_done;
        tokio::spawn(async move {
            let outcome =
                run_hls_download_resumed(info.url, path, reg.clone(), ctl, key.clone(), segments_done).await;
            finish_download(&key, outcome, reg, true).await;
        });
    } else {
        let path = dir.join(&name);
        let offset = status.downloaded_bytes.max(info.bytes);
        let url = info.url.clone();
        tokio::spawn(async move {
            let outcome = run_download(url, path, reg.clone(), ctl, key.clone(), offset, true).await;
            finish_download(&key, outcome, reg, true).await;
        });
    }
    log::info!("download {name} : reprise");
    let reg = registry();
    let map = reg.lock().await;
    Ok(map.get(&name).cloned())
}

/* ------------------------------------------------------------------ */
/* P0-4 (Phase 5.11) — téléchargement HLS (m3u8)                        */
/*                                                                      */
/* Le modal Télécharger marquait tout .m3u8 « streaming uniquement » :   */
/* l'utilisateur exige « télécharger tout, pas que des torrents, aussi   */
/* tous les flux qu'on possède ». `download_hls_start` fetch le manifeste,*/
/* choisit la variante la plus haute (BANDWIDTH) si master, puis écrit   */
/* chaque segment BOUT À BOUT dans un .ts lisible pendant et après       */
/* (ExoPlayer/mpv lisent .ts nativement ; Range 206 sur le partiel).     */
/* Progression = segments téléchargés / segments annoncés.               */
/* P5.12 : segment d'initialisation #EXT-X-MAP écrit en tête (fMP4),     */
/* flux chiffrés AES-128 refusés avec un message clair, 2 essais par     */
/* segment, pause/reprise par segments (download_pause/download_resume). */
/* ------------------------------------------------------------------ */

fn hls_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
        .build()
        .map_err(|e| e.to_string())
}

/// Résout une URI de playlist/segment (relative ou absolue) contre la base.
fn hls_resolve(base: &reqwest::Url, uri: &str) -> Option<reqwest::Url> {
    base.join(uri.trim()).ok()
}

/// D'un manifeste (master OU média) renvoie l'URL de la PLAYLIST MÉDIA la
/// plus haute (master → variante max-BANDWIDTH ; média → telle quelle).
async fn hls_media_playlist(client: &reqwest::Client, url: reqwest::Url) -> Result<(reqwest::Url, String), String> {
    let text = client
        .get(url.clone())
        .header("Referer", BFF_REFERER)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("manifeste HLS injoignable: {e}"))?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    if !text.contains("#EXTM3U") {
        return Err("le contenu n'est pas un manifeste HLS valide".into());
    }
    if text.contains("#EXT-X-STREAM-INF") {
        let mut best: Option<(u64, String)> = None;
        let mut pending_bw: u64 = 0;
        for line in text.lines() {
            let line = line.trim();
            if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
                pending_bw = attrs
                    .split(',')
                    .find_map(|kv| kv.trim().strip_prefix("BANDWIDTH="))
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(0);
            } else if !line.is_empty() && !line.starts_with('#') && pending_bw > 0 {
                match best.take() {
                    Some((bw, uri)) if bw >= pending_bw => best = Some((bw, uri)),
                    _ => best = Some((pending_bw, line.to_string())),
                }
                pending_bw = 0;
            }
        }
        let variant = best.map(|(_, uri)| uri).ok_or("master HLS sans variante exploitable")?;
        let vurl = hls_resolve(&url, &variant).ok_or("variante HLS invalide")?;
        return Box::pin(hls_media_playlist(client, vurl)).await;
    }
    Ok((url, text))
}

/// D'une playlist média : segment d'initialisation et liste ordonnée des segments.
#[derive(Clone, Debug)]
struct HlsInit {
    uri: String,
    byte_range: Option<(u64, u64)>,
}

#[derive(Clone, Debug)]
struct HlsSegment {
    uri: String,
    byte_range: Option<(u64, u64)>, // inclusive start/end
}

fn parse_hls_range(value: &str, previous_end: Option<u64>) -> Option<(u64, u64)> {
    let value = value.trim();
    let (length_text, explicit_start) = if let Some((length, offset)) = value.split_once('@') {
        (length, Some(offset.trim().parse::<u64>().ok()?))
    } else {
        (value, None)
    };
    let length = length_text.trim().parse::<u64>().ok()?;
    if length == 0 { return None; }
    let start = match explicit_start { Some(v) => v, None => previous_end?.checked_add(1)? };
    Some((start, start.checked_add(length - 1)?))
}

fn hls_parse_media(text: &str) -> Result<(Option<HlsInit>, Vec<HlsSegment>), String> {
    let mut init: Option<HlsInit> = None;
    let mut segments: Vec<HlsSegment> = Vec::new();
    let mut pending_range: Option<String> = None;
    let mut last_end_by_uri: HashMap<String, u64> = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(attrs) = line.strip_prefix("#EXT-X-MAP:") {
            if init.is_none() {
                let uri = attrs.split(',').find_map(|kv| {
                    let kv = kv.trim();
                    kv.strip_prefix("URI=\"").and_then(|v| v.strip_suffix('"').map(String::from))
                });
                if let Some(uri) = uri {
                    let range_text = attrs.split(',').find_map(|kv| {
                        kv.trim().strip_prefix("BYTERANGE=\"").and_then(|v| v.strip_suffix('"'))
                    });
                    let byte_range = match range_text {
                        Some(raw) => Some(parse_hls_range(raw, last_end_by_uri.get(&uri).copied())
                            .ok_or_else(|| format!("BYTERANGE #EXT-X-MAP invalide: {raw}"))?),
                        None => None,
                    };
                    if let Some((_, end)) = byte_range { last_end_by_uri.insert(uri.clone(), end); }
                    init = Some(HlsInit { uri, byte_range });
                } else {
                    return Err("#EXT-X-MAP sans attribut URI valide".into());
                }
            }
        } else if let Some(value) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            if pending_range.replace(value.trim().to_string()).is_some() {
                return Err("directive #EXT-X-BYTERANGE répétée sans URI de segment".into());
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            let range = match pending_range.take() {
                Some(raw) => Some(parse_hls_range(&raw, last_end_by_uri.get(line).copied())
                    .ok_or_else(|| format!("BYTERANGE média invalide pour {line}: {raw}"))?),
                None => None,
            };
            if let Some((_, end)) = range { last_end_by_uri.insert(line.to_string(), end); }
            segments.push(HlsSegment { uri: line.to_string(), byte_range: range });
        }
    }
    if let Some(raw) = pending_range { return Err(format!("BYTERANGE sans URI de segment: {raw}")); }
    Ok((init, segments))
}

/// P5.12 — un flux HLS chiffré (AES-128/SAMPLE-AES) concaténé sans déchiffrement
/// produit un .ts illisible : refus EXPLICITE (source incompatible signalée)
/// au lieu d'un fichier cassé présenté comme téléchargé.
fn hls_encryption_check(text: &str) -> Result<(), String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(attrs) = line.strip_prefix("#EXT-X-KEY:") {
            let method = attrs
                .split(',')
                .find_map(|kv| kv.trim().strip_prefix("METHOD="))
                .unwrap_or("NONE");
            if method != "NONE" && !method.is_empty() {
                return Err(format!(
                    "flux HLS chiffré ({method}) : téléchargement non pris en charge pour cette source"
                ));
            }
        }
    }
    Ok(())
}

async fn fetch_bytes(client: &reqwest::Client, url: reqwest::Url, what: &str) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url)
        .header("Referer", BFF_REFERER)
        .timeout(std::time::Duration::from_secs(60))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{what}: {e}"))?;
    let b = resp
        .bytes()
        .await
        .map_err(|e| format!("lecture {what} échouée: {e}"))?;
    Ok(b.to_vec())
}

/// P5.12 : 2 essais par segment (les hébergeurs HLS lâchent régulièrement une
/// requête isolée ; un échec isolé ne doit pas tuer tout le fichier).
async fn fetch_segment(
    client: &reqwest::Client,
    seg_url: reqwest::Url,
    byte_range: Option<(u64, u64)>,
) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for attempt in 1..=2 {
        let request = client.get(seg_url.clone()).header("Referer", BFF_REFERER);
        let response = if let Some((start, end)) = byte_range {
            request.header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
                .timeout(std::time::Duration::from_secs(60)).send().await
        } else {
            request.timeout(std::time::Duration::from_secs(60)).send().await
        };
        let result = match response.and_then(|r| r.error_for_status()) {
            Ok(resp) => {
                let status = resp.status();
                let content_range = resp.headers().get(reqwest::header::CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok()).map(str::to_string);
                let body = resp.bytes().await.map_err(|e| e.to_string());
                body.and_then(|bytes| {
                    if let Some((start, end)) = byte_range {
                        let expected = (end - start + 1) as usize;
                        if status == reqwest::StatusCode::PARTIAL_CONTENT {
                            let expected_header = format!("bytes {start}-{end}/");
                            if !content_range.as_deref().is_some_and(|value| value.starts_with(&expected_header)) {
                                return Err(format!(
                                    "Content-Range incohérent: reçu {}, attendu {expected_header}<total>",
                                    content_range.as_deref().unwrap_or("absent")
                                ));
                            }
                            if bytes.len() == expected { Ok(bytes.to_vec()) }
                            else { Err(format!("BYTERANGE incomplet: {} octets reçus, {expected} attendus", bytes.len())) }
                        } else if status == reqwest::StatusCode::OK {
                            let from = usize::try_from(start).map_err(|_| "offset BYTERANGE trop grand".to_string())?;
                            let to = usize::try_from(end).ok().and_then(|v| v.checked_add(1))
                                .ok_or_else(|| "fin BYTERANGE trop grande".to_string())?;
                            if bytes.len() >= to { Ok(bytes[from..to].to_vec()) }
                            else { Err("serveur a ignoré Range et la ressource est trop courte".into()) }
                        } else { Err(format!("réponse Range inattendue: {status}")) }
                    } else { Ok(bytes.to_vec()) }
                })
            }
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(bytes) => return Ok(bytes),
            Err(e) => { last = e; if attempt == 1 { tokio::time::sleep(std::time::Duration::from_millis(700)).await; } }
        }
    }
    Err(format!("segment échoué après 2 essais: {last}"))
}

#[tauri::command]
pub async fn download_hls_start(
    app: AppHandle,
    url: String,
    name: String,
) -> Result<HttpDownloadStatus, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("URL de téléchargement HLS invalide".into());
    }
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir: {e}"))?;
    let dir = data_dir.join("Downloads");
    tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("mkdir downloads: {e}"))?;

    // Détecter le conteneur depuis la playlist média, pas depuis l'URL.
    let client = hls_client()?;
    let parsed = reqwest::Url::parse(&url).map_err(|e| format!("URL HLS invalide: {e}"))?;
    let (_, playlist) = hls_media_playlist(&client, parsed).await?;
    hls_encryption_check(&playlist)?;
    let (init, _) = hls_parse_media(&playlist)?;
    let extension = if init.is_some() { "mp4" } else { "ts" };
    let file_name = sanitize_name(&name, &url);
    let mut stem = file_name.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(file_name.clone());
    if stem.is_empty() { stem = "telechargement".into(); }
    let mut path: PathBuf = dir.join(format!("{stem}.{extension}"));
    let mut i = 2u32;
    while path.exists() {
        path = dir.join(format!("{stem} ({i}).{extension}"));
        i += 1;
    }

    let status = HttpDownloadStatus {
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(format!("{stem}.{extension}")),
        downloaded_bytes: 0,
        total_bytes: 0,
        done: false,
        paused: false,
        error: None,
    };
    let reg = registry();
    reg.lock().await.insert(status.name.clone(), status.clone());
    let ctl = Arc::new(std::sync::atomic::AtomicBool::new(false));
    controls().lock().await.insert(status.name.clone(), ctl.clone());
    resume_map().lock().await.insert(
        status.name.clone(),
        ResumeInfo { path: path.clone(), url: url.clone(), bytes: 0, segments_done: 0, is_hls: true },
    );
    let display = path.display().to_string();
    let key = status.name.clone();
    tokio::spawn(async move {
        let outcome = run_hls_download_resumed(url, path, reg.clone(), ctl, key.clone(), 0).await;
        finish_download(&key, outcome, reg, true).await;
    });

    log::info!("download HLS démarré (app-only) : → {}", display);
    Ok(status)
}

/// P5.12 : une seule implémentation pour démarrage ET reprise —
/// `segments_done` segments (téléchargés lors d'une session précédente) sont
/// sautés et l'écriture reprend en APPEND sur le fichier partiel.
async fn run_hls_download_resumed(
    url: String,
    path: PathBuf,
    reg: Registry,
    ctl: Arc<std::sync::atomic::AtomicBool>,
    key: String,
    segments_done: usize,
) -> Outcome {
    let client = match hls_client() {
        Ok(c) => c,
        Err(e) => return Outcome::Failed { written: 0, error: e },
    };
    let parsed_url = match reqwest::Url::parse(&url) {
        Ok(u) => u,
        Err(e) => return Outcome::Failed { written: 0, error: e.to_string() },
    };
    let (media_url, playlist) = match hls_media_playlist(&client, parsed_url).await {
        Ok(v) => v,
        Err(e) => return Outcome::Failed { written: 0, error: e },
    };
    if let Err(e) = hls_encryption_check(&playlist) {
        return Outcome::Failed { written: 0, error: e };
    }
    let (init, segments) = match hls_parse_media(&playlist) {
        Ok(parsed) => parsed,
        Err(e) => return Outcome::Failed { written: 0, error: e },
    };
    if segments.is_empty() {
        return Outcome::Failed { written: 0, error: "playlist HLS sans segment".into() };
    }
    let total_segments = segments.len();
    log::info!("HLS : {total_segments} segments détectés pour {}", media_url.as_str());
    if segments_done >= total_segments {
        return Outcome::Failed { written: 0, error: "reprise HLS incohérente (playlist plus courte qu'avant la pause) — relancez le téléchargement".into() };
    }

    // Segments déjà écrits lors d'une session précédente → on écrit en APPEND.
    let resuming = segments_done > 0;
    let open = if resuming {
        tokio::fs::OpenOptions::new().append(true).open(&path).await
    } else {
        tokio::fs::File::create(&path).await
    };
    let mut file = match open {
        Ok(f) => f,
        Err(e) => return Outcome::Failed { written: 0, error: format!("ouverture fichier: {e}") },
    };

    let mut written: u64 = 0;
    let mut done_segments: usize = segments_done;
    let mut last_ping = std::time::Instant::now();

    // Segment d'initialisation (#EXT-X-MAP, conteneurs fMP4) : écrit UNE fois,
    // tout au début du fichier — sans lui le .ts/fMP4 est illisible.
    if !resuming {
        if let Some(init) = &init {
            let init_url = match hls_resolve(&media_url, &init.uri) {
                Some(u) => u,
                None => return Outcome::Failed { written: 0, error: format!("segment d'initialisation invalide: {}", init.uri) },
            };
            match fetch_segment(&client, init_url, init.byte_range).await {
                Ok(bytes) => {
                    if let Err(e) = file.write_all(&bytes).await {
                        return Outcome::Failed { written: 0, error: format!("écriture init: {e}") };
                    }
                    written += bytes.len() as u64;
                }
                Err(e) => return Outcome::Failed { written: 0, error: e },
            }
        }
    }

    let mut result: Outcome;
    loop {
        if ctl.load(std::sync::atomic::Ordering::Relaxed) {
            // Pause : le nombre de segments écrits est mémorisé pour la reprise.
            {
                let rm_arc = resume_map();
        let mut rm = rm_arc.lock().await;
                if let Some(info) = rm.get_mut(&key) {
                    info.segments_done = done_segments;
                }
            }
            // Estimation cohérente avec l'affichage (segment-moyen × total).
            let est = (written / done_segments.max(1) as u64) * total_segments as u64;
            result = Outcome::Paused { written, total: est };
            break;
        }
        if done_segments >= segments.len() {
            result = Outcome::Completed { written, total: written };
            break;
        }
        let segment = &segments[done_segments];
        let seg_url = match hls_resolve(&media_url, &segment.uri) {
            Some(u) => u,
            None => {
                result = Outcome::Failed { written, error: format!("segment invalide: {}", segment.uri) };
                break;
            }
        };
        let bytes = match fetch_segment(&client, seg_url, segment.byte_range).await {
            Ok(b) => b,
            Err(e) => {
                result = Outcome::Failed { written, error: e };
                break;
            }
        };
        if let Err(e) = file.write_all(&bytes).await {
            result = Outcome::Failed { written, error: format!("écriture segment: {e}") };
            break;
        }
        written += bytes.len() as u64;
        done_segments += 1;
        if last_ping.elapsed().as_millis() >= 500 {
            last_ping = std::time::Instant::now();
            let mut map = reg.lock().await;
            if let Some(s) = map.get_mut(&key) {
                s.downloaded_bytes = written;
                // total_bytes = estimation par segment-moyen × total (la
                // vraie taille n'est connue qu'en fin de flux HLS).
                if done_segments > 0 {
                    s.total_bytes = (written / done_segments as u64) * total_segments as u64;
                }
            }
        }
    }

    // Mémoire de reprise : segments écrits (HLS) — pour download_resume.
    {
        let rm_arc = resume_map();
        let mut rm = rm_arc.lock().await;
        if let Some(info) = rm.get_mut(&key) {
            info.segments_done = done_segments;
        }
    }
    result
}

#[cfg(test)]
mod hls_parser_tests {
    use super::*;
    #[test]
    fn parses_explicit_and_implicit_byte_ranges_for_same_resource() {
        let text = "#EXTM3U\n#EXT-X-BYTERANGE:100@0\nblob.bin\n#EXT-X-BYTERANGE:50\nblob.bin\n";
        let (_, segments) = hls_parse_media(text).unwrap();
        assert_eq!(segments[0].byte_range, Some((0, 99)));
        assert_eq!(segments[1].byte_range, Some((100, 149)));
    }
    #[test]
    fn implicit_range_without_previous_range_is_not_guessed() {
        assert_eq!(parse_hls_range("100", None), None);
    }
    #[test]
    fn explicit_range_can_start_at_zero() {
        assert_eq!(parse_hls_range("16@0", None), Some((0, 15)));
    }
    #[test]
    fn malformed_explicit_offset_is_not_treated_as_implicit() {
        assert_eq!(parse_hls_range("16@bad", Some(99)), None);
    }
    #[test]
    fn map_uri_identifies_fmp4_playlist() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\nsegment.m4s\n";
        let (init, segments) = hls_parse_media(text).unwrap();
        assert_eq!(init.as_ref().map(|v| v.uri.as_str()), Some("init.mp4"));
        assert_eq!(segments[0].uri, "segment.m4s");
    }
    async fn range_fixture_response(status: &str, body: &str) -> reqwest::Url {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_string();
        let body = body.as_bytes().to_vec();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let n = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..n]);
            assert!(request.to_ascii_lowercase().contains("range: bytes=2-4"), "missing Range header: {request}");
            let content_range = if status.starts_with("206") {
                "Content-Range: bytes 2-4/8\r\n"
            } else { "" };
            let response = format!(
                "HTTP/1.1 {status}\r\n{content_range}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        });
        reqwest::Url::parse(&format!("http://{addr}/blob.bin")).unwrap()
    }


    #[test]
    fn parses_map_byterange_and_rejects_malformed_media_range() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"shared.mp4\",BYTERANGE=\"4@0\"\n#EXT-X-BYTERANGE:3@4\nshared.mp4\n";
        let (init, segments) = hls_parse_media(text).unwrap();
        assert_eq!(init.unwrap().byte_range, Some((0, 3)));
        assert_eq!(segments[0].byte_range, Some((4, 6)));
        let malformed = "#EXTM3U\n#EXT-X-BYTERANGE:3@bad\nshared.mp4\n";
        assert!(hls_parse_media(malformed).is_err());
    }

    #[tokio::test]
    async fn fetch_segment_uses_and_validates_http_206_range() {
        let url = range_fixture_response("206 Partial Content", "cde").await;
        let client = reqwest::Client::new();
        let bytes = fetch_segment(&client, url, Some((2, 4))).await.unwrap();
        assert_eq!(bytes, b"cde");
    }

    #[tokio::test]
    async fn fetch_segment_slices_full_body_when_server_ignores_range() {
        let url = range_fixture_response("200 OK", "abcdefgh").await;
        let client = reqwest::Client::new();
        let bytes = fetch_segment(&client, url, Some((2, 4))).await.unwrap();
        assert_eq!(bytes, b"cde");
    }
    #[tokio::test]
    async fn assembles_complete_fmp4_from_map_and_consecutive_byteranges() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let playlist = r#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI="shared.mp4",BYTERANGE="4@0"
#EXTINF:4.0,
#EXT-X-BYTERANGE:3@4
shared.mp4
#EXTINF:4.0,
#EXT-X-BYTERANGE:3
shared.mp4
#EXT-X-ENDLIST
"#.to_string();

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let n = socket.read(&mut chunk).await.unwrap();
                    if n == 0 { break; }
                    request.extend_from_slice(&chunk[..n]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") { break; }
                }
                let request_text = String::from_utf8_lossy(&request);
                let first_line = request_text.lines().next().unwrap_or("");
                let target = first_line.split_whitespace().nth(1).unwrap_or("/");
                let (status, body) = match target {
                    "/index.m3u8" => ("200 OK", playlist.as_bytes().to_vec()),
                    "/shared.mp4" => {
                        let range = request_text.lines()
                            .find_map(|line| line.to_ascii_lowercase().strip_prefix("range:").map(|v| v.trim().to_string()))
                            .expect("init and media requests must include Range");
                        let body = match range.as_str() {
                            "bytes=0-3" => b"INIT".to_vec(),
                            "bytes=4-6" => b"ABC".to_vec(),
                            "bytes=7-9" => b"DEF".to_vec(),
                            other => panic!("unexpected Range header: {other}"),
                        };
                        ("206 Partial Content", body)
                    }
                    other => panic!("unexpected fixture path: {other}"),
                };
                let content_range = if target == "/shared.mp4" {
                    let range = request_text.lines()
                        .find_map(|line| line.to_ascii_lowercase().strip_prefix("range:").map(|v| v.trim().to_string()))
                        .expect("range header must be present");
                    let bounds = range.strip_prefix("bytes=").expect("valid Range header");
                    format!("Content-Range: bytes {bounds}/10\\r\\n")
                } else { String::new() };
                let response = format!(
                    "HTTP/1.1 {status}\r\n{content_range}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
            }
        });

        let url = format!("http://{addr}/index.m3u8");
        let path = std::env::temp_dir().join(format!(
            "netfly-fmp4-integration-{}.mp4",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let reg: Registry = Arc::new(AsyncMutex::new(HashMap::new()));
        let key = "fmp4-integration-test".to_string();
        reg.lock().await.insert(key.clone(), HttpDownloadStatus {
            name: key.clone(), downloaded_bytes: 0, total_bytes: 0,
            done: false, paused: false, error: None,
        });
        let ctl = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let outcome = run_hls_download_resumed(url, path.clone(), reg, ctl, key, 0).await;
        if let Outcome::Failed { error, .. } = &outcome {
            panic!("HLS integration failed: {error}");
        }
        assert!(matches!(&outcome, Outcome::Completed { .. }), "HLS integration unexpectedly paused");
        server.await.unwrap();
        let assembled = tokio::fs::read(&path).await.unwrap();
        assert_eq!(assembled, b"INITABCDEF");
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("mp4"));
        tokio::fs::remove_file(path).await.unwrap();
    }

}