//! Pont Tauri vers le moteur torrent (Lot 1.1).
//!
//! TOUTE la logique vit dans le crate membre `netfly-torrent-engine`
//! (src-tauri/engine) : ces commandes sont des wrappers minces qui gardent
//! les signatures et le contrat JSON existants (aucun changement côté PWA
//! pour les commandes historiques). Les tests d'intégration librqbit
//! (`cargo test -p netfly-torrent-engine`) exécutent exactement les
//! fonctions appelées ici — pas des doublons.
//!
//! Nouvelles commandes Lot 1.1 :
//! - `torrent_prepare`       : préparation PLAY (matching strict d'épisode,
//!                             sélection manuelle, réponse structurée)
//! - `torrent_play_heartbeat`: signe de vie d'une session PLAY
//! - `torrent_play_stop`     : arrêt d'UNE session PLAY (jamais un download)

use crate::AppState;
use netfly_torrent_engine as eng;
use tauri::{Manager, State};

/// Le moteur : le crate fournit Arc<Engine> (cloneable pour le serveur HTTP
/// et le reaper). lib.rs reste inchangé (`Option<torrent::TorrentEngine>`).
pub type TorrentEngine = std::sync::Arc<eng::Engine>;

/// Récupère (ou démarre) le moteur sur les dossiers app-only historiques :
/// Downloads (permanents) et PlayCache (sessions PLAY — L1.1).
async fn ensure(
    app: &tauri::AppHandle,
    state: &State<'_, AppState>,
) -> Result<TorrentEngine, String> {
    let mut guard = state.torrents.lock().await;
    if let Some(engine) = guard.as_ref() {
        return Ok(engine.clone());
    }
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let engine = eng::Engine::start(&data_dir.join("Downloads"), &data_dir.join("PlayCache")).await?;
    *guard = Some(engine.clone());
    Ok(engine)
}

#[tauri::command]
pub async fn torrent_add(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: String,
    /// P1-4/P1-6 (Phase 5.3) : sélection de fichiers AVANT le téléchargement.
    /// Vide/null = tout le torrent (comportement historique).
    file_indices: Option<Vec<usize>>,
) -> Result<eng::TorrentLaunch, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let engine = ensure(&app, &state).await?;
    engine.add_download(&data_dir, &source, file_indices).await
}

/// L1.2/L1.3 — préparation d'une lecture PLAY : add paused, matching STRICT
/// du titre/saison/épisode, candidats structurés si ambiguïté, sélection
/// manuelle via `fileIndex`, validation stricte côté moteur.
/// Inspecte les métadonnées sans démarrer un téléchargement permanent.
#[tauri::command]
pub async fn torrent_preview(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: String,
    title: Option<String>,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<eng::TorrentPreview, String> {
    let engine = ensure(&app, &state).await?;
    engine.preview_files(&source, title.as_deref(), season, episode).await
}

#[tauri::command]
pub async fn torrent_prepare(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    source: String,
    title: String,
    season: Option<u32>,
    episode: Option<u32>,
    /// L1.2 : sélection manuelle du fichier (après candidats Ambiguous/NotFound).
    file_index: Option<usize>,
) -> Result<eng::PrepareOutcome, String> {
    let engine = ensure(&app, &state).await?;
    engine
        .prepare_play(
            &source,
            &eng::PlayRequest { title, season, episode },
            file_index,
            None,
        )
        .await
}

/// L1.7 — signe de vie de la session PLAY (buffering compris). Erreur
/// explicite si la session n'existe plus (le lecteur s'arrête proprement).
#[tauri::command]
pub async fn torrent_play_heartbeat(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    play_id: String,
) -> Result<bool, String> {
    let engine = ensure(&app, &state).await?;
    engine.play_heartbeat(&play_id).await.map(|_| true)
}

/// L1.7 — arrêt de la session PLAY portée par CETTE instance de lecteur.
/// play_id inconnu → Ok(false) (une ancienne instance ne peut pas arrêter
/// une session nouvelle). Ne touche JAMAIS un téléchargement permanent.
#[tauri::command]
pub async fn torrent_play_stop(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    play_id: String,
) -> Result<bool, String> {
    let engine = ensure(&app, &state).await?;
    engine.play_stop(&play_id).await
}

/// Liste les fichiers d'un torrent ajouté (le lecteur choisit son `file_idx`).
#[tauri::command]
pub async fn torrent_files(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<eng::TorrentFileInfo>, String> {
    let engine = ensure(&app, &state).await?;
    engine.files(&id).await
}

/// P1-4 (Phase 5.3) : remplace la sélection de fichiers d'un torrent DÉJÀ
/// ajouté — réservé aux téléchargements permanents (mix audio VF/VO).
/// REFUSÉ sur une session PLAY (L1.1).
#[tauri::command]
pub async fn torrent_update_files(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    file_indices: Vec<usize>,
) -> Result<bool, String> {
    let engine = ensure(&app, &state).await?;
    engine.update_files(&id, file_indices).await
}

/// URL served by the local Range server. Errors if the engine is not started.
#[tauri::command]
pub async fn torrent_stream_url(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    file_index: usize,
) -> Result<String, String> {
    let engine = ensure(&app, &state).await?;
    engine.stream_url(&id, file_index)
}

/// Progression RÉELLE d'un torrent (% + vitesse + ETA). `None` si le moteur
/// n'a pas démarré ou si l'id est inconnu (ex. après redémarrage de l'app).
#[tauri::command]
pub async fn torrent_status(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<eng::TorrentStatus>, String> {
    let engine = ensure(&app, &state).await?;
    Ok(engine.status(&id).await)
}

/// Pause un téléchargement PERMANENT (REFUSÉE sur une session PLAY — L1.1).
#[tauri::command]
pub async fn torrent_pause(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let engine = ensure(&app, &state).await?;
    engine.pause(&data_dir, &id).await
}

/// Reprend un téléchargement PERMANENT (REFUSÉ sur une session PLAY — L1.1).
#[tauri::command]
pub async fn torrent_resume(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let engine = ensure(&app, &state).await?;
    engine.resume(&data_dir, &id).await
}

/// Feature B (mission Phase 2) : liste des téléchargements app-only.
/// N'AFFICHE PAS le moteur : la liste lit fichiers + registre même hors
/// moteur (comportement historique).
#[tauri::command]
pub async fn downloads_list(app: tauri::AppHandle) -> Result<Vec<eng::DownloadEntry>, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    // Lier le State à une variable : le temporaire de app.state() serait
    // libéré en fin d'instruction (E0716 — signalé par la CI Linux).
    let app_state = app.state::<AppState>();
    let mut entries = {
        let state_guard = app_state.torrents.lock().await;
        match state_guard.as_ref() {
            Some(engine) => engine.list_downloads(&data_dir),
            None => eng::Engine::list_downloads_standalone(&data_dir),
        }
    };
    // Le registre librqbit ne contient pas les tâches HTTP/HLS : fusionner
    // explicitement les téléchargements directs et HLS natifs.
    entries.extend(crate::downloads_http::list_http_downloads().await);
    entries.sort_by(|a, b| b.added_ms.cmp(&a.added_ms));
    Ok(entries)
}

/// L1.5 — Suppression FIABLE : arrêt RÉEL du torrent librqbit vérifié AVANT
/// le retrait de l'entrée JSON ; échec d'arrêt = entrée conservée + erreur
/// exploitable ; fichiers téléchargés conservés ; sessions PLAY refusées.
#[tauri::command]
pub async fn downloads_delete(app: tauri::AppHandle, name: String) -> Result<bool, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| format!("app data dir: {e}"))?;
    let app_state = app.state::<AppState>();
    let torrent_deleted = {
        let state_guard = app_state.torrents.lock().await;
        match state_guard.as_ref() {
            Some(engine) => engine.delete_download(&data_dir, &name).await?,
            None => eng::Engine::delete_download_standalone(&data_dir, &name)?,
        }
    };
    if torrent_deleted {
        return Ok(true);
    }
    crate::downloads_http::delete_http_download(&name).await
}
