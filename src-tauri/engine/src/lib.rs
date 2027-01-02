//! Netfly torrent engine — cœur isolé du crate Tauri (Lot 1.1).
//!
//! Pourquoi ce crate : `cargo test -p netfly-torrent-engine` exécute les
//! tests d'intégration sur le VRAI librqbit sans compiler le crate Tauri
//! (GTK/WebKit absents du sandbox de CI local). Les commandes Tauri
//! (src-tauri/src/torrent.rs) sont des wrappers minces qui appellent CES
//! fonctions : la logique testée ici est exactement la logique de production.
//!
//! Invariants L1.1 (isolation stricte PLAY / DOWNLOAD) :
//! 1. Une lecture PLAY ne modifie JAMAIS un téléchargement permanent
//!    (aucun update_only_files / pause sur un torrent détenu par DOWNLOAD).
//! 2. Une lecture PLAY n'arrête ni ne supprime JAMAIS un téléchargement
//!    permanent.
//! 3. Une session DOWNLOAD n'est jamais transformée en session PLAY.
//! 4. Une session PLAY a un cycle de vie indépendant (registre propre,
//!    heartbeat, reaper d'inactivité, dossier cache dédié).
//! 5. Collision d'identifiant : le type et le propriétaire de la session
//!    sont identifiés explicitement dans l'erreur.
//! 6. API librqbit 9 : deux usages du même info-hash dans UNE session
//!    retournent le même handle (AlreadyManaged) — l'isolation complète
//!    par sessions séparées n'est donc PAS possible dans une seule session ;
//!    le comportement sûr retenu est le REFUS explicite (aucune mutation de
//!    la session existante), conformément à la mission.

pub mod matching;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use librqbit::api::TorrentIdOrHash;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
};
use librqbit_core::hash_id::Id20;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex as AsyncMutex;

/* ------------------------------------------------------------------ */
/* Registre my-torrents.json (transfert depuis torrent.rs — même        */
/* format, mêmes chemins : <data_dir>/my-torrents.json).                */
/* ------------------------------------------------------------------ */

fn my_torrents_path(data_dir: &Path) -> PathBuf {
    data_dir.join("my-torrents.json")
}

fn read_my_torrents(data_dir: &Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(my_torrents_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| match v {
            serde_json::Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

fn write_my_torrent(data_dir: &Path, id: &str, entry: serde_json::Value) {
    let mut map = read_my_torrents(data_dir);
    map.insert(id.to_string(), entry);
    if let Ok(s) = serde_json::to_string_pretty(&map) {
        let _ = std::fs::write(my_torrents_path(data_dir), s);
        log::info!("my-torrents.json : entrée {id} inscrite");
    }
}

fn remove_my_torrent(data_dir: &Path, id: &str) -> bool {
    let mut map = read_my_torrents(data_dir);
    if map.remove(id).is_some() {
        if let Ok(s) = serde_json::to_string_pretty(&map) {
            let _ = std::fs::write(my_torrents_path(data_dir), s);
        }
        return true;
    }
    false
}

fn set_my_torrent_status(data_dir: &Path, id: &str, status: &str) {
    let mut map = read_my_torrents(data_dir);
    if let Some(entry) = map.get_mut(id) {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert(
                "status".into(),
                serde_json::Value::String(status.to_string()),
            );
            if let Ok(s) = serde_json::to_string_pretty(&map) {
                let _ = std::fs::write(my_torrents_path(data_dir), s);
            }
        }
    }
}

/* ------------------------------------------------------------------ */
/* Types publics                                                        */
/* ------------------------------------------------------------------ */

type TorrentHandle = Arc<ManagedTorrent>;
type Handles = Arc<AsyncMutex<HashMap<String, TorrentHandle>>>;

/// Propriétaire d'un torrent dans la session librqbit (L1.1 point 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Download,
    Play,
}

#[derive(Debug, Clone)]
pub struct Owner {
    pub kind: OwnerKind,
    /// play_id si kind == Play.
    pub play_id: Option<String>,
    pub created_ms: i64,
}

/// Session PLAY active (cycle de vie indépendant, L1.1 point 4).
#[derive(Debug, Clone, Serialize)]
pub struct PlaySession {
    pub play_id: String,
    /// id librqbit (stringifié) — clé du serveur HTTP et des maps.
    pub torrent_id: String,
    pub info_hash: String,
    pub file_index: usize,
    pub file_name: String,
    pub stream_url: String,
    pub title: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub created_ms: i64,
    /// Dernier heartbeat (ms epoch) — le reaper n'arrête la session que
    /// PLAY_IDLE_TIMEOUT_MS après le DERNIER signe de vie (L1.7 : buffering
    /// sans progression n'est pas une inactivité).
    pub last_seen_ms: i64,
}

#[derive(Debug, Serialize)]
pub struct TorrentLaunch {
    pub id: String,
    pub name: Option<String>,
    pub output_dir: String,
    pub already_managed: bool,
    /// URL prête à jouer pour le fichier 0 (le lecteur peut demander un autre index).
    pub stream_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TorrentFileInfo {
    pub index: usize,
    pub name: String,
    pub size_bytes: u64,
}

/// Read-only metadata preview. A newly-created paused handle is deleted before returning.
#[derive(Debug, Clone, Serialize)]
pub struct TorrentPreview {
    pub name: Option<String>,
    pub files: Vec<TorrentFileInfo>,
    /// Auto-sélection uniquement si le titre + S/E donnent un résultat unique.
    pub recommended_index: Option<usize>,
}

/// Candidat de sélection d'épisode (L1.2 : réponse structurée).
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub index: usize,
    pub name: String,
    pub size_bytes: u64,
}

/// Requête PLAY : titre demandé + saison/épisode optionnels.
#[derive(Debug, Clone)]
pub struct PlayRequest {
    pub title: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

/// Résultat structuré de `prepare_play` (L1.2 : le PWA reçoit soit un flux
/// prêt, soit des candidats à sélectionner, soit une erreur explicite).
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PrepareOutcome {
    Ready {
        play_id: String,
        torrent_id: String,
        stream_url: String,
        file_index: usize,
        file_name: String,
        torrent_name: Option<String>,
        /// true si une session PLAY existait déjà pour ce torrent
        /// (retry idempotent — L1.7 : les retries ne créent pas de doublon).
        already_active: bool,
    },
    /// Plusieurs fichiers correspondent au S/E demandé : sélection
    /// utilisateur obligatoire (jamais de choix silencieux).
    Ambiguous {
        candidates: Vec<Candidate>,
        message: String,
    },
    /// Aucun fichier dont le TITRE correspond au titre demandé.
    /// Les fichiers vidéo non annexes sont listés pour sélection manuelle —
    /// jamais de fallback sur le premier candidat (L1.3).
    NotFound {
        candidates: Vec<Candidate>,
        message: String,
    },
    /// Collision PLAY/DOWNLOAD : type et propriétaire identifiés (L1.1 point 5).
    Conflict { owner: String, message: String },
}

#[derive(Debug, Serialize)]
pub struct TorrentStatus {
    pub id: String,
    pub state: String,
    pub paused: bool,
    pub progress_pct: f32,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub download_speed_bps: u64,
    pub eta_seconds: Option<u64>,
    pub finished: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DownloadEntry {
    pub name: String,
    pub size_bytes: u64,
    pub path: String,
    pub added_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_torrent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub magnet: Option<String>,
}

/* ------------------------------------------------------------------ */
/* Constantes de cycle de vie PLAY (L1.7)                               */
/* ------------------------------------------------------------------ */

/// Temps de grâce sans heartbeat AVANT arrêt par le reaper. Le heartbeat PWA
/// part toutes les 10 s tant que le lecteur est monté — un buffering de
/// 2-3 minutes n'interrompt donc PAS la lecture (L1.7 : « une lecture active
/// ne peut pas être supprimée par le reaper simplement parce que le lecteur
/// est temporairement inactif »).
pub const PLAY_IDLE_TIMEOUT_MS: i64 = 180_000;
/// Bornes anti-explosion mémoire (Android) : nombre max de sessions PLAY
/// simultanées — au-delà, préparation refusée avec erreur explicite.
pub const MAX_ACTIVE_PLAYS: usize = 3;
/// Délai d'attente des métadonnées d'un magnet lors d'une préparation PLAY.
pub const PLAY_METADATA_TIMEOUT_SECS: u64 = 60;

static PLAY_COUNTER: AtomicU64 = AtomicU64::new(0);

fn gen_play_id() -> String {
    let n = PLAY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let ms = now_ms();
    format!("play-{ms}-{n}")
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Extrait l'info-hash d'un magnet (xt=urn:btih:<hex40|base32>) pour le
/// nettoyage ciblé L1.4 lors d'un timeout d'add. Retourne None hors magnet
/// (les .torrent renvoient leur métadonnée immédiatement).
fn magnets_info_hash(source: &str) -> Option<Id20> {
    let s = source.trim();
    if !s.starts_with("magnet:") {
        return None;
    }
    let query = s.strip_prefix("magnet:?")?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if !k.eq_ignore_ascii_case("xt") || !v.to_ascii_lowercase().starts_with("urn:btih:") {
            continue;
        }
        let h = &v["urn:btih:".len()..];
        let bytes: Vec<u8> = if h.len() == 40 {
            (0..40)
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok())
                .collect()
        } else if h.len() == 32 {
            // base32 (RFC 4648, A-Z2-7)
            const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
            let mut acc: u64 = 0;
            let mut bits = 0u32;
            let mut out = Vec::new();
            for c in h.to_ascii_uppercase().bytes() {
                let val = ALPHABET.iter().position(|a| *a == c)? as u64;
                acc = (acc << 5) | val;
                bits += 5;
                if bits >= 8 {
                    bits -= 8;
                    out.push(((acc >> bits) & 0xFF) as u8);
                }
            }
            out
        } else {
            return None;
        };
        if bytes.len() != 20 {
            return None;
        }
        let mut arr = [0u8; 20];
        arr.copy_from_slice(&bytes);
        return Some(Id20::new(arr));
    }
    None
}

/* ------------------------------------------------------------------ */
/* Le moteur                                                            */
/* ------------------------------------------------------------------ */

pub struct Engine {
    pub session: Arc<Session>,
    /// Dossier des téléchargements PERMANENTS (<AppData>/Netfly/Downloads).
    pub download_dir: PathBuf,
    /// Dossier cache des lectures PLAY (<AppData>/Netfly/PlayCache/<play_id>)
    /// — un PLAY n'écrit JAMAIS dans Downloads (L1.1).
    pub play_dir: PathBuf,
    pub port: u16,
    pub handles: Handles,
    owners: Arc<AsyncMutex<HashMap<String, Owner>>>,
    plays: Arc<AsyncMutex<HashMap<String, PlaySession>>>,
    /// Per-info-hash gate: a WebView reload can reissue torrent_prepare while
    /// the previous native command is still resolving magnet metadata.
    prepare_locks: Arc<AsyncMutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
}

impl Engine {
    /// Démarre le moteur : session librqbit (listener loopback uniquement,
    /// DHT/LSD désactivés — identique à la config historique), serveur HTTP
    /// Range et reaper de sessions PLAY.
    pub async fn start(download_dir: &Path, play_dir: &Path) -> Result<Arc<Engine>, String> {
        std::fs::create_dir_all(download_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(play_dir).map_err(|e| e.to_string())?;
        let download_dir = download_dir.to_path_buf();
        let play_dir = play_dir.to_path_buf();

        // P1-5 (Phase 5.3) — listener BT/uTP sur 127.0.0.1 uniquement (jamais
        // de popup pare-feu Windows), DHT et LSD désactivés, trackers publics
        // statiques. Comportement HISTORIQUE conservé à l'identique.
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

        let engine = Arc::new(Engine {
            session: session.clone(),
            download_dir: download_dir.clone(),
            play_dir: play_dir.clone(),
            port,
            handles: handles.clone(),
            owners: Arc::new(AsyncMutex::new(HashMap::new())),
            plays: Arc::new(AsyncMutex::new(HashMap::new())),
            prepare_locks: Arc::new(AsyncMutex::new(HashMap::new())),
        });

        // Reaper de sessions PLAY (L1.7) : tourne toutes les 30 s ; il ne
        // s'occupe QUE des sessions PLAY dont le heartbeat a expiré.
        {
            let engine = engine.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    engine.reap_once(now_ms()).await;
                }
            });
        }
        Ok(engine)
    }

    /* ---------------- Ownership (L1.1) ---------------- */

    pub async fn owner_of(&self, torrent_id: &str) -> Option<Owner> {
        self.owners.lock().await.get(torrent_id).cloned()
    }

    async fn set_owner(&self, torrent_id: &str, kind: OwnerKind, play_id: Option<String>) {
        let mut owners = self.owners.lock().await;
        owners.insert(
            torrent_id.to_string(),
            Owner {
                kind,
                play_id,
                created_ms: now_ms(),
            },
        );
    }

    async fn clear_owner(&self, torrent_id: &str) {
        self.owners.lock().await.remove(torrent_id);
    }

    /* ---------------- Sources ---------------- */

    /// Classe la source (magnet / URL http(s) / chemin local .torrent).
    fn make_add(source: &'_ str) -> Result<AddTorrent, String> {
        let s = source.trim();
        if s.is_empty() {
            return Err("PLAY_ERROR_INVALID_SOURCE: source vide".into());
        }
        if s.starts_with("magnet:") || s.starts_with("http://") || s.starts_with("https://") {
            Ok(AddTorrent::from_url(s.to_string()))
        } else {
            let bytes = std::fs::read(s)
                .map_err(|e| format!("PLAY_ERROR_INVALID_SOURCE: cannot read {s}: {e}"))?;
            Ok(AddTorrent::from_bytes(bytes))
        }
    }

    /* ---------------- DOWNLOAD (permanents) ---------------- */

    /// Ajout d'un téléchargement PERMANENT (commande `torrent_add`).
    /// Contrat historique conservé : handle dans la map, my-torrents.json
    /// écrit immédiatement, fichier 0 streamable. Nouveauté L1.1 : si le
    /// torrent est déjà détenu par une session PLAY → REFUS explicite
    /// (une session PLAY n'est jamais adoptée comme téléchargement).
    pub async fn add_download(
        &self,
        data_dir: &Path,
        source: &str,
        file_indices: Option<Vec<usize>>,
    ) -> Result<TorrentLaunch, String> {
        let add = Self::make_add(source)?;
        let response = self
            .session
            .add_torrent(
                add,
                Some(AddTorrentOptions {
                    overwrite: true,
                    only_files: file_indices.clone(),
                    ..Default::default()
                }),
            )
            .await
            .map_err(|e| format!("could not add torrent: {e:#}"))?;

        let (id, handle, already_managed) = match response {
            AddTorrentResponse::Added(id, h) => (id, h, false),
            AddTorrentResponse::AlreadyManaged(id, h) => (id, h, true),
            AddTorrentResponse::ListOnly(_) => {
                return Err("torrent was added in list-only mode; no download started".into());
            }
        };
        let id_s = id.to_string();

        // L1.1 point 3 : une session DOWNLOAD n'est jamais transformée en
        // session PLAY — si le torrent est détenu par PLAY, refus explicite.
        if let Some(owner) = self.owner_of(&id_s).await {
            if owner.kind == OwnerKind::Play {
                let pid = owner.play_id.unwrap_or_default();
                return Err(format!(
                    "DOWNLOAD_CONFLICT_PLAY: le torrent {id_s} (« {} ») est une session PLAY active (play_id={pid}) ; arrêtez la lecture avant de lancer un téléchargement permanent.",
                    handle.name().unwrap_or_default()
                ));
            }
        }

        let name = handle.name();
        self.handles
            .lock()
            .await
            .insert(id_s.clone(), handle.clone());

        // L1.1 : inscription du propriétaire DOWNLOAD.
        self.set_owner(&id_s, OwnerKind::Download, None).await;

        // Registre my-torrents.json — inscription IMMÉDIATE (comportement
        // P5.10 B-2 conservé : l'entrée apparaît avant le premier octet).
        write_my_torrent(
            data_dir,
            &id_s,
            serde_json::json!({
                "id": id_s.clone(),
                "magnet": source,
                "title": name.clone(),
                "added_ms": now_ms(),
                "status": "downloading",
                "progress": 0.0,
            }),
        );

        Ok(TorrentLaunch {
            stream_url: format!("http://127.0.0.1:{}/torrents/{}/stream/0", self.port, id_s),
            id: id_s,
            name,
            output_dir: self.download_dir.to_string_lossy().to_string(),
            already_managed,
        })
    }

    /* ---------------- PLAY (sessions temporaires) ---------------- */

    /// Préparation d'une lecture PLAY (commande `torrent_prepare`).
    ///
    /// Flux L1.4 (chaque échec nettoie UNIQUEMENT les ressources créées par
    /// CETTE tentative) :
    ///   1. création de session (add paused, cache PlayCache/<play_id>)
    ///   2. initialisation (métadonnées)
    ///   3. sélection du fichier (auto stricte ou manuelle validée)
    ///   4. activation de la lecture (update_only_files + unpause)
    ///   5. enregistrement dans le registre PLAY
    ///
    /// `file_index` : Some(i) = sélection MANUELLE (L1.2), None = matching
    /// automatique strict (L1.3). `initial_peers` : paramètre interne de test
    /// (peers locaux pour l'intégration ; la production passe None).
    pub async fn prepare_play(
        self: &Arc<Self>,
        source: &str,
        req: &PlayRequest,
        file_index: Option<usize>,
        initial_peers: Option<Vec<std::net::SocketAddr>>,
    ) -> Result<PrepareOutcome, String> {
        // Deduplicate concurrent requests from a reloaded WebView by BTIH,
        // not by the complete magnet URI (tracker order may differ).
        let prepare_key = magnets_info_hash(source)
            .map(|hash| format!("btih:{hash:?}"))
            .unwrap_or_else(|| format!("source:{}", source.trim()));
        let prepare_lock = {
            let mut locks = self.prepare_locks.lock().await;
            // Keep locks with active holders/waiters; discard idle entries so
            // the map does not grow with every torrent ever opened.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks
                .entry(prepare_key)
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        let _prepare_guard = prepare_lock.lock().await;

        let add = Self::make_add(source)?;
        let play_id = gen_play_id();

        // 1. création de session — paused, cache DÉDIÉ au play (jamais Downloads)
        let opts = AddTorrentOptions {
            paused: true,
            overwrite: true,
            output_folder: Some(self.play_dir.join(&play_id).to_string_lossy().into_owned()),
            initial_peers,
            ..Default::default()
        };
        // Un magnet résout ses métadonnées PENDANT add_torrent (source
        // librqbit 9.1 session.rs) : le timeout borne toute la résolution.
        // L1.4 : en cas d'abandon par timeout, on tente de nettoyer le
        // torrent créé par CETTE tentative via son info-hash (magnet btih).
        let source_info_hash = magnets_info_hash(source);
        let response = match tokio::time::timeout(
            std::time::Duration::from_secs(PLAY_METADATA_TIMEOUT_SECS),
            self.session.add_torrent(add, Some(opts)),
        )
        .await
        {
            Ok(inner) => inner.map_err(|e| format!("PLAY_ERROR_ADD_FAILED: {e:#}"))?,
            Err(_elapsed) => {
                if let Some(hash) = source_info_hash {
                    // le torrent peut exister (créé juste avant le timeout) :
                    // suppression ciblée par hash, jamais par balayage.
                    let _ = self.session.delete(TorrentIdOrHash::Hash(hash), true).await;
                }
                return Err(
                    "PLAY_ERROR_METADATA_TIMEOUT: métadonnées du torrent indisponibles (60 s)"
                        .to_string(),
                );
            }
        };

        let (id, handle, we_created) = match response {
            AddTorrentResponse::Added(id, h) => (id, h, true),
            AddTorrentResponse::AlreadyManaged(id, h) => (id, h, false),
            AddTorrentResponse::ListOnly(_) => {
                return Err("PLAY_ERROR_LIST_ONLY: torrent en mode list-only".into());
            }
        };
        let id_s = id.to_string();
        // Enregistrement du handle pour le serveur HTTP Range (sinon les
        // flux PLAY répondent 404). Retiré par play_stop / cleanup_added.
        self.handles
            .lock()
            .await
            .insert(id_s.clone(), handle.clone());

        // Collisions (L1.1 point 5) : identifier le type et le propriétaire.
        if let Some(owner) = self.owner_of(&id_s).await {
            match owner.kind {
                OwnerKind::Download => {
                    // Comportement sûr : refuser la lecture plutôt que
                    // modifier la session existante.
                    if we_created {
                        self.cleanup_added_torrent(&id_s, &play_id).await;
                    }
                    let name = handle.name().unwrap_or_default();
                    return Ok(PrepareOutcome::Conflict {
                        owner: "download".into(),
                        message: format!(
                            "PLAY_CONFLICT_DOWNLOAD: le torrent {id_s} (« {name} ») est un téléchargement PERMANENT ; une lecture PLAY ne peut pas le modifier. Lisez-le depuis la page Téléchargements (fichier déjà présent)."
                        ),
                    });
                }
                OwnerKind::Play => {
                    // Retry idempotent (L1.7) : retourner la session existante.
                    // Le changement de fichier d'UNE session PLAY qui nous
                    // appartient est autorisé (sélection manuelle d'un pack).
                    let existing = owner.play_id.clone();
                    if we_created {
                        self.cleanup_added_torrent(&id_s, &play_id).await;
                    }
                    let Some(pid) = existing else {
                        return Err("PLAY_ERROR_INTERNAL: session PLAY sans play_id".into());
                    };
                    return self
                        .activate_own_play(&pid, &id_s, handle, req, file_index, true)
                        .await;
                }
            }
        }

        // 2. initialisation — attente des métadonnées (borne PLAY_METADATA_TIMEOUT)
        let files = match tokio::time::timeout(
            std::time::Duration::from_secs(PLAY_METADATA_TIMEOUT_SECS),
            Self::wait_files(&handle),
        )
        .await
        {
            Ok(inner) => inner.map_err(|e| format!("PLAY_ERROR_METADATA: {e:#}"))?,
            Err(_) => {
                // L1.4 : tentative PLAY créée mais jamais initialisée →
                // suppression de ce qui vient d'être créé (jamais une session
                // temporaire orpheline).
                if we_created {
                    self.cleanup_added_torrent(&id_s, &play_id).await;
                }
                return Err("PLAY_ERROR_METADATA_TIMEOUT: métadonnées indisponibles".to_string());
            }
        };

        // 3. sélection du fichier
        let picked: Result<usize, PrepareOutcome> = match file_index {
            Some(idx) => {
                // L1.2 : validation STRICTE de l'index choisi par l'utilisateur.
                let paths: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
                match matching::validate_manual_index(&paths, idx) {
                    Ok(()) => Ok(idx),
                    Err(e) => Err(PrepareOutcome::NotFound {
                        candidates: candidates_of(&files),
                        message: e,
                    }),
                }
            }
            None => {
                // L1.3 : matching STRICT — jamais de fallback « premier candidat ».
                let paths: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
                let torrent_name = handle.name();
                match matching::pick_episode_file(
                    &paths,
                    &matching::EpisodeRef {
                        title: &req.title,
                        season: req.season,
                        episode: req.episode,
                    },
                    torrent_name.as_deref(),
                ) {
                    matching::Pick::Single(i) => Ok(i),
                    matching::Pick::Ambiguous(list) => Err(PrepareOutcome::Ambiguous {
                        candidates: list.iter().map(|i| candidate(&files[*i])).collect(),
                        message: format!(
                            "PLAY_ERROR_AMBIGUOUS_EPISODE: {} fichiers correspondent à « {} » S{}E{} — sélectionnez le fichier.",
                            list.len(),
                            req.title,
                            req.season.unwrap_or(0),
                            req.episode.unwrap_or(0)
                        ),
                    }),
                    matching::Pick::NotFound => Err(PrepareOutcome::NotFound {
                        candidates: candidates_of(&files),
                        message: format!(
                            "PLAY_ERROR_NO_TITLE_MATCH: aucun fichier dont le titre correspond à « {} » (S{}E{}). Sélectionnez manuellement ou choisissez un autre torrent.",
                            req.title,
                            req.season.unwrap_or(0),
                            req.episode.unwrap_or(0)
                        ),
                    }),
                }
            }
        };

        let idx = match picked {
            Ok(i) => i,
            // L1.4 : Ambiguous/NotFound = nettoyage de la tentative PLAY
            // (le torrent paused fraîchement créé est supprimé — aucune
            // session temporaire orpheline). Les candidats restent renvoyés.
            Err(outcome) => {
                if we_created {
                    self.cleanup_added_torrent(&id_s, &play_id).await;
                }
                return Ok(outcome);
            }
        };

        // Propriétaire PLAY avant activation (permet le retry idempotent).
        self.set_owner(&id_s, OwnerKind::Play, Some(play_id.clone()))
            .await;

        // 4+5. activation + enregistrement
        match self
            .activate_play(&play_id, &id_s, handle, idx, req, false)
            .await
        {
            Ok(outcome) => Ok(outcome),
            Err(e) => {
                // L1.4 : échec d'activation → nettoyer la tentative.
                self.cleanup_added_torrent(&id_s, &play_id).await;
                Err(e)
            }
        }
    }

    /// Active (ou ré-active) UNE session PLAY QUI NOUS APPARTIENT.
    #[allow(clippy::too_many_arguments)]
    async fn activate_own_play(
        self: &Arc<Self>,
        play_id: &str,
        torrent_id: &str,
        handle: TorrentHandle,
        req: &PlayRequest,
        file_index: Option<usize>,
        already_active: bool,
    ) -> Result<PrepareOutcome, String> {
        let Some(session) = self.plays.lock().await.get(play_id).cloned() else {
            // session PLAY inconnue alors que le owner dit Play — état incohérent
            return Err(format!(
                "PLAY_ERROR_INTERNAL: play_id {play_id} introuvable"
            ));
        };
        let idx = match file_index {
            Some(i) => {
                let files = Self::wait_files(&handle)
                    .await
                    .map_err(|e| format!("PLAY_ERROR_METADATA: {e:#}"))?;
                let paths: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
                matching::validate_manual_index(&paths, i)?;
                i
            }
            None => session.file_index,
        };
        self.activate_play(play_id, torrent_id, handle, idx, req, already_active)
            .await
    }

    async fn activate_play(
        self: &Arc<Self>,
        play_id: &str,
        torrent_id: &str,
        handle: TorrentHandle,
        file_index: usize,
        req: &PlayRequest,
        already_active: bool,
    ) -> Result<PrepareOutcome, String> {
        // Garde anti-explosion mémoire : bornes de sessions PLAY simultanées.
        let plays = self.plays.lock().await;
        let is_new = !plays.contains_key(play_id);
        if is_new && plays.len() >= MAX_ACTIVE_PLAYS {
            drop(plays);
            return Err(format!(
                "PLAY_ERROR_TOO_MANY_SESSIONS: maximum {MAX_ACTIVE_PLAYS} lectures torrent simultanées"
            ));
        }
        drop(plays);

        // Activation : ne sélectionner que les pièces du fichier choisi.
        // librqbit 9 refuse update_only_files tant que le torrent est en
        // Initializing (création du stockage + vérification) : attente d'état
        // bornée avant d'activer (source session.rs : "can't update
        // initializing torrent").
        Self::wait_not_initializing(&handle).await?;
        let set: std::collections::HashSet<usize> = [file_index].into();
        self.session
            .update_only_files(&handle, &set)
            .await
            .map_err(|e| format!("PLAY_ERROR_ACTIVATE: update files: {e:#}"))?;
        // unpause uniquement si nécessaire (un retry sur une session déjà
        // live ne doit PAS échouer : « torrent is already live »).
        let already_live =
            handle.with_state(|s| matches!(s, librqbit::ManagedTorrentState::Live(_)));
        if !already_live {
            self.session
                .unpause(&handle)
                .await
                .map_err(|e| format!("PLAY_ERROR_ACTIVATE: unpause: {e:#}"))?;
        }

        let (file_name, file_size) = handle
            .with_metadata(|m| {
                m.file_infos.get(file_index).map(|fi| (
                    fi.relative_filename.display().to_string(),
                    fi.len,
                ))
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| (format!("file{file_index}"), 0));
        let info_hash = handle.info_hash().as_string();
        let stream_url = format!(
            "http://127.0.0.1:{}/torrents/{}/stream/{}",
            self.port, torrent_id, file_index
        );
        log::info!(
            "torrent PLAY ready id={} hash={} file_index={} file={} size_bytes={} mime={}",
            torrent_id, info_hash, file_index, file_name, file_size, mime_for(&file_name)
        );
        let now = now_ms();
        let mut plays = self.plays.lock().await;
        let created_ms = if already_active {
            // retry : conserver la création ORIGINALE de la session
            plays.get(play_id).map(|s| s.created_ms).unwrap_or(now)
        } else {
            now
        };
        plays.insert(
            play_id.to_string(),
            PlaySession {
                play_id: play_id.to_string(),
                torrent_id: torrent_id.to_string(),
                info_hash,
                file_index,
                file_name: file_name.clone(),
                stream_url: stream_url.clone(),
                title: req.title.clone(),
                season: req.season,
                episode: req.episode,
                created_ms,
                last_seen_ms: now,
            },
        );
        drop(plays);
        Ok(PrepareOutcome::Ready {
            play_id: play_id.to_string(),
            torrent_id: torrent_id.to_string(),
            stream_url,
            file_index,
            file_name,
            torrent_name: handle.name(),
            already_active,
        })
    }

    /// Heartbeat PLAY (L1.7) : prolonge la vie de la session. Erreur
    /// explicite si le play_id est inconnu.
    pub async fn play_heartbeat(&self, play_id: &str) -> Result<(), String> {
        let mut plays = self.plays.lock().await;
        match plays.get_mut(play_id) {
            Some(s) => {
                s.last_seen_ms = now_ms();
                Ok(())
            }
            None => Err(format!(
                "PLAY_ERROR_UNKNOWN_SESSION: session {play_id} inconnue (déjà arrêtée ?)"
            )),
        }
    }

    /// Arrêt d'UNE session PLAY (commande `torrent_play_stop`).
    /// Ne touche JAMAIS un téléchargement permanent : la garde owner==Play
    /// est re-vérifiée ici. play_id inconnu → Ok(false) (no-op idempotent :
    /// une ancienne instance de lecteur ne peut pas arrêter une session
    /// nouvelle — L1.7).
    pub async fn play_stop(&self, play_id: &str) -> Result<bool, String> {
        let Some(session) = self.plays.lock().await.remove(play_id) else {
            return Ok(false);
        };
        let torrent_id = session.torrent_id.clone();
        // Garde : ne supprimer que si le torrent est TOUJOURS détenu par CETTE session PLAY.
        let owner = self.owner_of(&torrent_id).await;
        let owned_by_this = matches!(
            owner.as_ref(),
            Some(o) if o.kind == OwnerKind::Play && o.play_id.as_deref() == Some(play_id)
        );
        if !owned_by_this {
            // Le propriétaire a changé (download repris ?) : ne rien détruire.
            // On remet la session ? Non : session déjà retirée, mais le
            // torrent reste — c'est le comportement sûr voulu.
            log::warn!("play_stop {play_id} : torrent {torrent_id} n'appartient plus à cette session PLAY — torrent préservé");
            return Ok(false);
        }
        // delete_files = true : le cache PlayCache/<play_id> est ÉPHÉMÈRE par
        // conception (buffers de lecture) — il n'a jamais été présenté comme
        // téléchargement. Les fichiers des téléchargements PERMANENTS ne
        // passent JAMAIS par ce chemin.
        let id = torrent_id
            .parse::<usize>()
            .map_err(|_| "PLAY_ERROR_INTERNAL: id librqbit invalide".to_string())?;
        if let Err(e) = self.session.delete(TorrentIdOrHash::Id(id), true).await {
            // Remettre la session enregistree : l'arrêt a échoué, l'état reste visible.
            self.plays.lock().await.insert(play_id.to_string(), session);
            return Err(format!("PLAY_ERROR_STOP_FAILED: {e:#}"));
        }
        self.clear_owner(&torrent_id).await;
        self.handles.lock().await.remove(&torrent_id);
        // Nettoyage du dossier cache (best effort — delete() de librqbit
        // retire déjà les fichiers écrits).
        let _ = std::fs::remove_dir_all(self.play_dir.join(play_id));
        log::info!("session PLAY {play_id} arrêtée (torrent {torrent_id})");
        Ok(true)
    }

    /// Reaper (L1.7) : arrête les sessions PLAY dont le DERNIER heartbeat
    /// date de plus de PLAY_IDLE_TIMEOUT_MS. Appelable en test avec une
    /// horloge injectée.
    pub async fn reap_once(&self, now_ms_: i64) -> Vec<String> {
        let expired: Vec<String> = self
            .plays
            .lock()
            .await
            .values()
            .filter(|s| now_ms_ - s.last_seen_ms > PLAY_IDLE_TIMEOUT_MS)
            .map(|s| s.play_id.clone())
            .collect();
        let mut stopped = Vec::new();
        for pid in expired {
            match self.play_stop(&pid).await {
                Ok(true) => {
                    log::info!("reaper : session PLAY {pid} arrêtée (inactivité)");
                    stopped.push(pid);
                }
                Ok(false) => {}
                Err(e) => log::warn!("reaper : arrêt {pid} en échec : {e}"),
            }
        }
        stopped
    }

    pub async fn play_session(&self, play_id: &str) -> Option<PlaySession> {
        self.plays.lock().await.get(play_id).cloned()
    }

    pub async fn active_play_count(&self) -> usize {
        self.plays.lock().await.len()
    }

    /// Nettoyage d'une tentative PLAY créée par CETTE préparation (L1.4) :
    /// delete librqbit + owner + handle + cache. JAMAIS appelé sur un torrent
    /// préexistant (we_created=false → non appelé).
    async fn cleanup_added_torrent(&self, torrent_id: &str, play_id: &str) {
        if let Ok(id) = torrent_id.parse::<usize>() {
            if let Err(e) = self.session.delete(TorrentIdOrHash::Id(id), true).await {
                log::warn!("cleanup tentative PLAY {play_id} : delete {torrent_id} échoué : {e:#}");
            }
        }
        self.clear_owner(torrent_id).await;
        self.handles.lock().await.remove(torrent_id);
        let _ = std::fs::remove_dir_all(self.play_dir.join(play_id));
    }

    /// Attend que le torrent ne soit plus en Initializing (borne 30 s) —
    /// état transitoire du premier add (création stockage + vérification).
    async fn wait_not_initializing(handle: &TorrentHandle) -> Result<(), String> {
        use librqbit::ManagedTorrentState;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let initializing =
                handle.with_state(|s| matches!(s, ManagedTorrentState::Initializing(_)));
            if !initializing {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(
                    "PLAY_ERROR_ACTIVATE: torrent toujours en initialisation après 30 s".into(),
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Liste des fichiers (métadonnées prêtes), avec polling borné.
    async fn wait_files(handle: &TorrentHandle) -> Result<Vec<TorrentFileInfo>, String> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            match handle.with_metadata(|m| {
                m.file_infos
                    .iter()
                    .enumerate()
                    .map(|(i, fi)| TorrentFileInfo {
                        index: i,
                        name: fi.relative_filename.display().to_string(),
                        size_bytes: fi.len,
                    })
                    .collect::<Vec<_>>()
            }) {
                Ok(files) => return Ok(files),
                Err(e) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(format!("metadata not ready: {e:#}"));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            }
        }
    }

    /// Inspecte un torrent sans démarrer un téléchargement permanent.
    /// Un handle temporaire est ajouté en pause, ses métadonnées sont lues,
    /// puis il est supprimé s'il a été créé par cet appel.
    pub async fn preview_files(
        &self,
        source: &str,
        title: Option<&str>,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Result<TorrentPreview, String> {
        let add = Self::make_add(source)?;
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(PLAY_METADATA_TIMEOUT_SECS),
            self.session.add_torrent(
                add,
                Some(AddTorrentOptions {
                    paused: true,
                    overwrite: true,
                    ..Default::default()
                }),
            ),
        )
        .await
        .map_err(|_| "TORRENT_PREVIEW_TIMEOUT: métadonnées indisponibles après 60 s".to_string())?
        .map_err(|e| format!("TORRENT_PREVIEW_ADD_FAILED: {e:#}"))?;

        let (id, handle, created) = match response {
            AddTorrentResponse::Added(id, handle) => (id, handle, true),
            AddTorrentResponse::AlreadyManaged(id, handle) => (id, handle, false),
            AddTorrentResponse::ListOnly(_) => {
                return Err("TORRENT_PREVIEW_LIST_ONLY: métadonnées sans handle".into());
            }
        };

        let name = handle.name();
        let files_result = Self::wait_files(&handle).await;
        if created {
            if let Err(e) = self.session.delete(TorrentIdOrHash::Id(id), true).await {
                log::warn!("torrent preview cleanup {id} failed: {e:#}");
            }
        }
        let files = files_result?;
        let recommended_index = title.and_then(|requested_title| {
            let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
            match matching::pick_episode_file(
                &names,
                &matching::EpisodeRef { title: requested_title, season, episode },
                name.as_deref(),
            ) {
                matching::Pick::Single(index) => Some(index),
                matching::Pick::Ambiguous(_) | matching::Pick::NotFound => None,
            }
        });
        Ok(TorrentPreview { name, files, recommended_index })
    }

    /* ---------------- Commandes de gestion DOWNLOAD ---------------- */

    /// Liste des fichiers d'un torrent (lecture seule — autorisé pour PLAY
    /// et DOWNLOAD : aucune mutation).
    pub async fn files(&self, id: &str) -> Result<Vec<TorrentFileInfo>, String> {
        let handle = self
            .handles
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or("unknown torrent id")?;
        Self::wait_files(&handle).await
    }

    /// Remplace la sélection de fichiers d'un torrent DÉJÀ AJOUTÉ —
    /// réservé aux téléchargements PERMANENTS (mix audio VF/VO). REFUSÉ sur
    /// une session PLAY (L1.1 : PLAY ne modifie que par ses propres commandes).
    pub async fn update_files(&self, id: &str, file_indices: Vec<usize>) -> Result<bool, String> {
        let owner = self.owner_of(id).await;
        if let Some(o) = &owner {
            if o.kind == OwnerKind::Play {
                let pid = o.play_id.clone().unwrap_or_default();
                return Err(format!(
                    "PLAY_OWNED: le torrent {id} est une session PLAY ({pid}) — torrent_update_files ne peut pas la modifier ; utilisez torrent_prepare avec fileIndex."
                ));
            }
        }
        let handle = self
            .handles
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or("unknown torrent id")?;
        // [] = tous les fichiers (comportement historique conservé).
        let selected: Vec<usize> = if file_indices.is_empty() {
            handle
                .with_metadata(|m| (0..m.file_infos.len()).collect())
                .map_err(|e| format!("metadata not ready: {e:#}"))?
        } else {
            file_indices
        };
        let set: std::collections::HashSet<usize> = selected.into_iter().collect();
        self.session
            .update_only_files(&handle, &set)
            .await
            .map(|_| true)
            .map_err(|e| format!("update files: {e:#}"))
    }

    /// URL de flux loopback (check non bloquant d'existence — le serveur HTTP
    /// répond de toute façon 404 pour un id inconnu).
    pub fn stream_url(&self, id: &str, file_index: usize) -> Result<String, String> {
        if !blocking_contains(&self.handles, id) {
            return Err("unknown torrent id".into());
        }
        Ok(format!(
            "http://127.0.0.1:{}/torrents/{}/stream/{}",
            self.port, id, file_index
        ))
    }

    /// Statut réel d'un torrent (lecture seule).
    pub async fn status(&self, id: &str) -> Option<TorrentStatus> {
        let handle = self.handles.lock().await.get(id).cloned()?;
        let mut status = stats_to_status(id, handle.stats());
        // librqbit exposes the authoritative pause state on ManagedTorrent.
        // TorrentStats may lag behind pause()/unpause(), so do not make the UI
        // wait for the next statistics snapshot to reflect a user action.
        status.paused = handle.is_paused();
        if status.paused {
            status.state = "paused".to_string();
        } else if status.state == "paused" {
            status.state = "live".to_string();
        }
        Some(status)
    }

    /// Pause d'un téléchargement PERMANENT. REFUSÉE sur une session PLAY
    /// (le lecteur gère son propre cycle de vie).
    pub async fn pause(&self, data_dir: &Path, id: &str) -> Result<bool, String> {
        self.guard_not_play(id, "torrent_pause").await?;
        let handle = self
            .handles
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or("unknown torrent id")?;
        self.session
            .pause(&handle)
            .await
            .map_err(|e| format!("pause: {e:#}"))?;
        set_my_torrent_status(data_dir, id, "paused");
        log::info!("torrent {id} : pause demandée");
        Ok(true)
    }

    /// Reprise d'un téléchargement PERMANENT. REFUSÉE sur une session PLAY.
    pub async fn resume(&self, data_dir: &Path, id: &str) -> Result<bool, String> {
        self.guard_not_play(id, "torrent_resume").await?;
        let handle = self
            .handles
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or("unknown torrent id")?;
        // librqbit peut déjà avoir remis la session à l'état Live entre
        // pause() et resume(). Dans ce cas unpause() renvoie "torrent is
        // already live" : c'est un succès idempotent, pas un échec utilisateur.
        let already_live =
            handle.with_state(|state| matches!(state, librqbit::ManagedTorrentState::Live(_)));
        if !already_live {
            self.session
                .unpause(&handle)
                .await
                .map_err(|e| format!("resume: {e:#}"))?;
        }
        set_my_torrent_status(data_dir, id, "downloading");
        log::info!("torrent {id} : reprise");
        Ok(true)
    }

    async fn guard_not_play(&self, id: &str, cmd: &str) -> Result<(), String> {
        if let Some(o) = self.owner_of(id).await {
            if o.kind == OwnerKind::Play {
                let pid = o.play_id.unwrap_or_default();
                return Err(format!(
                    "PLAY_OWNED: {cmd} refusé — le torrent {id} est une session PLAY ({pid}) ; son cycle de vie est géré par torrent_play_stop."
                ));
            }
        }
        Ok(())
    }

    /* ---------------- Liste & suppression (L1.5) ---------------- */

    /// Liste des téléchargements app-only (fichiers + registre my-torrents.json
    /// fusionnés — comportement historique conservé).
    pub fn list_downloads(&self, data_dir: &Path) -> Vec<DownloadEntry> {
        let mut out: Vec<DownloadEntry> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.download_dir.join(".")) {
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
        for (tid, v) in read_my_torrents(data_dir) {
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
        out
    }

    /// Liste hors moteur (moteur jamais démarré cette exécution) :
    /// fichiers du dossier app-only + registre my-torrents.json.
    pub fn list_downloads_standalone(data_dir: &Path) -> Vec<DownloadEntry> {
        let download_dir = data_dir.join("Downloads");
        let mut out: Vec<DownloadEntry> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&download_dir) {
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
        for (tid, v) in read_my_torrents(data_dir) {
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
        out
    }

    /// Suppression hors moteur : rien n'est actif (aucune session librqbit
    /// en cours d'exécution) — entrée `torrent:<id>` = retrait JSON, fichier
    /// = suppression disque.
    pub fn delete_download_standalone(data_dir: &Path, name: &str) -> Result<bool, String> {
        if name.contains("..") || name.contains('/') || name.contains('\\') {
            return Err("nom de fichier invalide".into());
        }
        if let Some(id) = name.strip_prefix("torrent:") {
            return Ok(remove_my_torrent(data_dir, id));
        }
        let path = data_dir.join("Downloads").join(name);
        if !path.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        log::info!(
            "download supprimé (app-only, moteur non démarré) : {}",
            path.display()
        );
        Ok(true)
    }

    /// Suppression FIABLE (L1.5) :
    /// - entrée `torrent:<id>` : arrêt RÉEL du torrent librqbit AVANT retrait
    ///   de l'entrée JSON ; si l'arrêt échoue → l'entrée est CONSERVÉE et
    ///   l'erreur est exploitable (jamais de session active invisible) ;
    ///   les fichiers téléchargés sont CONSERVÉS (delete_files=false) ;
    ///   REFUS si le torrent est une session PLAY (cycle de vie distinct).
    /// - fichier : suppression du disque (comportement historique).
    pub async fn delete_download(&self, data_dir: &Path, name: &str) -> Result<bool, String> {
        if name.contains("..") || name.contains('/') || name.contains('\\') {
            return Err("nom de fichier invalide".into());
        }
        if let Some(id) = name.strip_prefix("torrent:") {
            let torrent_id = id.to_string();
            // L1.1 : jamais la suppression d'un download sur une session PLAY.
            if let Some(o) = self.owner_of(&torrent_id).await {
                if o.kind == OwnerKind::Play {
                    let pid = o.play_id.unwrap_or_default();
                    return Err(format!(
                        "PLAY_OWNED: le torrent {torrent_id} est une session PLAY ({pid}) — terminez la lecture avant de supprimer le téléchargement."
                    ));
                }
            }
            // Arrêt RÉEL si le torrent existe dans le moteur.
            if self.handles.lock().await.contains_key(&torrent_id) {
                let Ok(num_id) = torrent_id.parse::<usize>() else {
                    return Err(format!("DOWNLOAD_DELETE_INVALID_ID: {torrent_id}"));
                };
                // 1. delete librqbit (files conservés : false)
                if let Err(e) = self
                    .session
                    .delete(TorrentIdOrHash::Id(num_id), false)
                    .await
                {
                    // L1.5 : l'entrée JSON est CONSERVÉE, erreur exploitable.
                    return Err(format!(
                        "DOWNLOAD_DELETE_STOP_FAILED: l'arrêt du torrent a échoué, l'entrée est conservée : {e:#}"
                    ));
                }
                // 2. VÉRIFICATION de l'arrêt réel (session.get → None)
                if self.session.get(TorrentIdOrHash::Id(num_id)).is_some() {
                    return Err(
                        "DOWNLOAD_DELETE_VERIFY_FAILED: le torrent est encore actif après delete — entrée conservée".into(),
                    );
                }
                // 3. seulement maintenant : désinscription complète
                self.clear_owner(&torrent_id).await;
                self.handles.lock().await.remove(&torrent_id);
                let removed = remove_my_torrent(data_dir, &torrent_id);
                log::info!(
                    "torrent {torrent_id} : arrêté puis retiré du registre (fichiers conservés)"
                );
                return Ok(removed);
            }
            // Moteur redémarré / entrée sans session active : retirer le
            // JSON seulement (rien d'actif — pas de session invisible).
            return Ok(remove_my_torrent(data_dir, &torrent_id));
        }
        let path = self.download_dir.join(name);
        if !path.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        log::info!("download supprimé (app-only) : {}", path.display());
        Ok(true)
    }
}

fn blocking_contains(handles: &Handles, id: &str) -> bool {
    // version sans await utilisant try_lock (jamais bloquant) :
    if let Ok(map) = handles.try_lock() {
        map.contains_key(id)
    } else {
        // contended : on ne peut pas vérifier sans await — true pour ne pas
        // casser un flux déjà validé par files/status.
        true
    }
}

fn candidate(fi: &TorrentFileInfo) -> Candidate {
    Candidate {
        index: fi.index,
        name: fi.name.clone(),
        size_bytes: fi.size_bytes,
    }
}

fn candidates_of(files: &[TorrentFileInfo]) -> Vec<Candidate> {
    files
        .iter()
        .filter(|f| matching::is_video(&f.name) && !matching::is_junk(&f.name))
        .map(candidate)
        .collect()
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
    } else {
        0.0
    };
    let live = stats.live.as_ref();
    TorrentStatus {
        id: id.to_string(),
        state: state_name.to_string(),
        paused,
        progress_pct: pct,
        downloaded_bytes: stats.progress_bytes,
        total_bytes: stats.total_bytes,
        download_speed_bps: live.map(|l| l.download_speed.as_bytes()).unwrap_or(0),
        // P5.12 : ETA calculée localement (API publique uniquement) —
        // comportement historique conservé.
        eta_seconds: {
            let speed = live.map(|l| l.download_speed.as_bytes()).unwrap_or(0);
            let remaining = stats.total_bytes.saturating_sub(stats.progress_bytes);
            if !stats.finished && speed > 0 && remaining > 0 {
                Some(remaining / speed)
            } else {
                None
            }
        },
        finished: stats.finished,
        error: stats.error.clone(),
    }
}

/* ------------------------------------------------------------------ */
/* Serveur HTTP Range — code TRANSFÉRÉ À L'IDENTIQUE depuis torrent.rs  */
/* (comportement historique inchangé : 206, MIME réel, HEAD, CORS).     */
/* ------------------------------------------------------------------ */

async fn serve(listener: TcpListener, handles: Handles) {
    loop {
        let Ok((sock, _)) = listener.accept().await else {
            continue;
        };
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
    let end: u64 = if b.is_empty() {
        len - 1
    } else {
        b.parse::<u64>().ok()?.min(len - 1)
    };
    if start > end || start >= len {
        return None;
    }
    Some((start, end))
}

fn mime_for(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".mkv") {
        "video/x-matroska"
    } else if n.ends_with(".mp4") || n.ends_with(".m4v") {
        "video/mp4"
    } else if n.ends_with(".webm") {
        "video/webm"
    } else if n.ends_with(".avi") {
        "video/x-msvideo"
    } else {
        "application/octet-stream"
    }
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
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 1024];
    loop {
        let n = sock.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > 16 * 1024 {
            reply(&mut sock, "431 Request Header Fields Too Large").await?;
            return Ok(());
        }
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
            if k.trim().eq_ignore_ascii_case("range") {
                range_header = Some(v.trim().to_string());
            }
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
    let seg: Vec<&str> = path
        .trim_start_matches('/')
        .split('?')
        .next()
        .unwrap_or("")
        .split('/')
        .collect();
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

    let mut stream = match handle.clone().stream(file_index).await {
        Ok(s) => s,
        Err(e) => {
            log::warn!("flux({file_index}) en échec : {e:#}");
            reply(&mut sock, "503 Service Unavailable").await?;
            return Ok(());
        }
    };
    let len: u64 = stream.len();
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
    log::info!(
        "torrent HTTP request method={} id={} file_index={} file={} len={} range={} mime={}",
        method, id, file_index, disp_name, len,
        range_header.as_deref().unwrap_or("none"), mime
    );

    let (start, end, partial) = match range_header.as_deref().and_then(|r| parse_range(r, len)) {
        Some((s, e)) => (s, e, true),
        None if range_header.is_some() && len > 0 => {
            log::warn!(
                "torrent HTTP unsatisfied range id={} file_index={} len={} range={}",
                id, file_index, len, range_header.as_deref().unwrap_or("")
            );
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
    let mut served = 0u64;
    let mut early_eof = false;
    let mut chunk = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = remaining.min(chunk.len() as u64) as usize;
        let n = match stream.read(&mut chunk[..want]).await {
            Ok(n) => n,
            Err(e) => {
                log::warn!("torrent HTTP read error id={} file_index={} served_bytes={} error={}", id, file_index, served, e);
                return Err(e.into());
            }
        };
        if n == 0 {
            early_eof = true;
            break;
        }
        if sock.write_all(&chunk[..n]).await.is_err() {
            break; // player closed / seeked
        }
        served += n as u64;
        remaining -= n as u64;
    }
    if early_eof {
        log::warn!(
            "torrent HTTP early EOF id={} file_index={} range={} served_bytes={} expected_bytes={} len={}",
            id, file_index, range_header.as_deref().unwrap_or("none"), served, count, len
        );
    } else {
        log::info!(
            "torrent HTTP response id={} file_index={} status={} range_start={} range_end={} served_bytes={}",
            id, file_index, if partial { 206 } else { 200 }, start, end, served
        );
    }
    Ok(())
}
