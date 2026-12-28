//! Phase 5.4 (P0-3) — téléchargement HTTP des flux directs (VOD).
//!
//! Un flux MP4/MKV direct résolu par la PWA (sources des fiches) est écrit
//! dans le même dossier privé `<AppData>/Netfly/Downloads` que les torrents :
//! invisible de la galerie, lisible PENDANT le téléchargement (le lecteur
//! natif lit le fichier partiel via Range), supprimable depuis la page
//! Téléchargements. Progression exposée par `download_status` (taille écrite
//! vs Content-Length) — la page Téléchargements relit `downloads_list`.
//!
//! Limitation honnête : seuls les fichiers directs (mp4/mkv/webm) sont
//! téléchargeables — un manifeste HLS (m3u8) reste en streaming ; la fiche
//! de téléchargement ne propose que les sources directes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex as AsyncMutex;

#[derive(Clone, Serialize)]
pub struct HttpDownloadStatus {
    pub name: String,
    /// Octets déjà écrits sur le disque.
    pub downloaded_bytes: u64,
    /// Taille totale annoncée par le serveur (0 = inconnue).
    pub total_bytes: u64,
    /// false = en cours, true = terminé (ou abandonné : voir error).
    pub done: bool,
    pub error: Option<String>,
}

type Registry = Arc<AsyncMutex<HashMap<String, HttpDownloadStatus>>>;

/// Registre global (une seule instance par process, quel que soit le shell).
fn registry() -> Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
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
        error: None,
    };
    let reg = registry();
    reg.lock().await.insert(status.name.clone(), status.clone());
    let display = path.display().to_string();
    tokio::spawn(async move {
        let _ = run_download(url, path, reg).await;
    });

    log::info!("download HTTP démarré (app-only) : → {}", display);
    Ok(status)
}

async fn run_download(url: String, path: PathBuf, reg: Registry) -> Result<(), String> {
    let key = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(&url)
        .header("Referer", "https://netfly-pwa-temp-production.up.railway.app/")
        .timeout(std::time::Duration::from_secs(3600))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let total = resp.content_length().unwrap_or(0);

    let mut file = tokio::fs::File::create(&path).await.map_err(|e| e.to_string())?;
    let mut stream = resp;
    let mut written: u64 = 0;
    let mut last_ping = std::time::Instant::now();
    let mut buf = [0u8; 64 * 1024];
    let result: Result<(), String> = async {
        while let Some(chunk) = stream.chunk().await.map_err(|e| e.to_string())? {
            file.write_all(&chunk).await.map_err(|e| e.to_string())?;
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
        file.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }
    .await;

    {
        let mut map = reg.lock().await;
        if let Some(s) = map.get_mut(&key) {
            s.downloaded_bytes = written;
            s.total_bytes = total;
            match &result {
                Ok(()) => s.done = true,
                Err(e) => {
                    s.done = true;
                    s.error = Some(e.clone());
                }
            }
        }
    }
    if let Err(e) = &result {
        // Un fichier incomplet en erreur nette ne traîne pas (l'utilisateur
        // re-télécharge ; un fichier PARTIEL toujours en cours reste lisible).
        let _ = tokio::fs::remove_file(&path).await;
        log::warn!("download HTTP échoué : {} ({})", key, e);
    } else {
        log::info!("download HTTP terminé : {} ({} octets)", key, written);
    }
    result
}

/// Progression d'un téléchargement HTTP (0 = inconnu / terminé depuis longtemps).
#[tauri::command]
pub async fn download_status(name: String) -> Result<Option<HttpDownloadStatus>, String> {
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
        .header("Referer", "https://netfly-pwa-temp-production.up.railway.app/")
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

/// D'une playlist média : la liste ordonnée des URIs de segments.
fn hls_segments(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect()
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

    // Extension honnête : un HLS segmenté concaténé est un flux TS brut.
    let file_name = sanitize_name(&name, &url);
    let mut stem = file_name.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(file_name.clone());
    if stem.is_empty() { stem = "telechargement".into(); }
    let mut path: PathBuf = dir.join(format!("{stem}.ts"));
    let mut i = 2u32;
    while path.exists() {
        path = dir.join(format!("{stem} ({i}).ts"));
        i += 1;
    }

    let status = HttpDownloadStatus {
        name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(format!("{stem}.ts")),
        downloaded_bytes: 0,
        total_bytes: 0,
        done: false,
        error: None,
    };
    let reg = registry();
    reg.lock().await.insert(status.name.clone(), status.clone());
    let display = path.display().to_string();
    tokio::spawn(async move {
        let _ = run_hls_download(url, path, reg).await;
    });

    log::info!("download HLS démarré (app-only) : → {}", display);
    Ok(status)
}

async fn run_hls_download(url: String, path: PathBuf, reg: Registry) -> Result<(), String> {
    let key = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let client = hls_client()?;
    let (media_url, playlist) = hls_media_playlist(&client, reqwest::Url::parse(&url).map_err(|e| e.to_string())?).await?;
    let segments = hls_segments(&playlist);
    if segments.is_empty() {
        return Err("playlist HLS sans segment".into());
    }
    let total_segments = segments.len();
    log::info!("HLS : {total_segments} segments détectés pour {}", media_url.as_str());

    let mut file = tokio::fs::File::create(&path).await.map_err(|e| e.to_string())?;
    let mut written: u64 = 0;
    let mut done_segments: usize = 0;
    let mut last_ping = std::time::Instant::now();

    let result: Result<(), String> = async {
        for seg in &segments {
            let seg_url = hls_resolve(&media_url, seg).ok_or_else(|| format!("segment invalide: {seg}"))?;
            let bytes = client
                .get(seg_url)
                .header("Referer", "https://netfly-pwa-temp-production.up.railway.app/")
                .timeout(std::time::Duration::from_secs(60))
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| format!("segment échoué: {e}"))?
                .bytes()
                .await
                .map_err(|e| format!("lecture segment échouée: {e}"))?;
            file.write_all(&bytes).await.map_err(|e| e.to_string())?;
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
        file.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }
    .await;

    {
        let mut map = reg.lock().await;
        if let Some(s) = map.get_mut(&key) {
            s.downloaded_bytes = written;
            if result.is_ok() { s.total_bytes = written; }
            match &result {
                Ok(()) => s.done = true,
                Err(e) => {
                    s.done = true;
                    s.error = Some(e.clone());
                }
            }
        }
    }
    if let Err(e) = &result {
        let _ = tokio::fs::remove_file(&path).await;
        log::warn!("download HLS échoué : {} ({})", key, e);
    } else {
        log::info!("download HLS terminé : {} ({} octets, {total_segments} segments)", key, written);
    }
    result
}
