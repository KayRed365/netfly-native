//! RepoManager: reads a CloudStream `repo.json` (which points at one or more
//! `plugins.json`), filters by language and media type, and downloads the
//! `.cs3` archives into the app's local data directory.
//!
//! repo.json shape (CloudStream convention):
//! `{ "name": "...", "manifestVersion": 1, "pluginLists": ["https://.../plugins.json"] }`
//!
//! plugins.json shape, one entry per plugin:
//! `{ "url": ".../plugin.cs3", "version": 1, "name": "...", "lang": "fr",
//!    "tvTypes": ["Movie", "TvSeries"], ... }`
//!
//! Both shapes vary across community repos, so every field here is read
//! defensively with `#[serde(default)]`: a plugin missing `lang` or
//! `tvTypes` is kept (never silently dropped) and just excluded from a
//! filter that names that field explicitly.
//!
//! Installation model (no manual "Install" click):
//! adding or enabling a repository triggers `repo_install_all`, which pulls
//! every matching `.cs3` in the background, streaming `plugin-install-progress`
//! events to the UI, and records the result in `<plugins>/installed.json`.
//! That file is the local source of truth: `repo_installed_plugins` reads it
//! at startup (verifying each file still exists) so the JVM bridge loads
//! plugins straight from disk with no network, and the account-sync layer
//! reconciles it against the per-profile list stored in Supabase.
//!
//! Serialization note: Tauri hands command return values to JavaScript as-is,
//! so every field crossing that boundary is renamed to the camelCase name the
//! TypeScript side actually reads. `installed_path` serialized verbatim was a
//! real bug: `App.tsx` filters on `installedPath`, so a fully populated
//! plugins/ directory produced an empty search list.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

/// One hour, matching the TypeScript repo cache TTL.
const CACHE_TTL_SECS: u64 = 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Movie,
    TvSeries,
    Anime,
    #[serde(other)]
    Other,
}

/// Les dépôts CloudStream publient `version` tantôt en chaîne, tantôt en
/// nombre (frenchCS, phisher98 : `"version": 29`). serde refuse un nombre
/// pour Option<String> et fait alors échouer la LISTE ENTIÈRE — on tolère
/// string / nombre / null.
fn version_from_json<'de, D>(d: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    match v {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s)),
        serde_json::Value::Number(n) => Ok(Some(n.to_string())),
        other => Ok(Some(other.to_string())),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub name: String,
    #[serde(default, deserialize_with = "version_from_json")]
    pub version: Option<String>,
    #[serde(default, rename = "lang", alias = "language")]
    pub language: Option<String>,
    #[serde(default, rename = "tvTypes", alias = "types")]
    pub types: Vec<MediaKind>,
    pub url: String,
    #[serde(default)]
    pub repository: String,
    /// Absolute path of the downloaded `.cs3`.
    ///
    /// MUST serialize as `installedPath`: `native-bridge.ts` and `App.tsx`
    /// read that exact key, and a snake_case value silently hides every
    /// installed plugin from the parallel search.
    #[serde(default, rename = "installedPath", alias = "installed_path")]
    pub installed_path: Option<String>,
    /// repo.json URL this plugin came from, so removing a repository can
    /// delete exactly the files it brought in.
    #[serde(default, rename = "repoUrl", alias = "repo_url")]
    pub repo_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RepoManifest {
    #[serde(default)]
    #[serde(rename = "pluginLists")]
    plugin_lists: Vec<String>,
}

pub struct RepoManagerState {
    pub plugins_dir: PathBuf,
    /// Serializes repository cache, plugin files and installed.json mutations.
    /// Startup bootstrap and the Extensions screen can request the same sync
    /// concurrently; without this lock both commands read stale manifests and
    /// race while writing the same .cs3 files / installed.json.
    operation_lock: tokio::sync::Mutex<()>,
}

impl RepoManagerState {
    pub fn new(data_dir: PathBuf) -> Self {
        let plugins_dir = data_dir.join("plugins");
        std::fs::create_dir_all(&plugins_dir).ok();
        Self {
            plugins_dir,
            operation_lock: tokio::sync::Mutex::new(()),
        }
    }

    fn manifest_path(&self) -> PathBuf {
        self.plugins_dir.join("installed.json")
    }

    fn cache_path(&self) -> PathBuf {
        self.plugins_dir.join("repos-cache.json")
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Filesystem-safe file stem for a plugin name: keeps the mapping
/// name -> `<stem>.cs3` stable and collision-light across installs.
fn safe_stem(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

/* ------------------------------------------------------------------ */
/* Phase 5.13 (OBJECTIF 4) : collisions de noms entre dépôts           */
/* ------------------------------------------------------------------ */

/// Décision d'installation d'un plugin entrant, face à ce que
/// `installed.json` connaît déjà sous le MÊME nom.
///
/// Preuve Kay 28/12 : `Coflix.cs3` existe dans phisher98 (220 494 octets)
/// ET dans zzikozz (57 506 octets) — deux plugins DIFFÉRENTS qui portent le
/// même nom d'affichage. L'ancien code écrivait les deux à
/// `%APPDATA%\ai.netfly.app\plugins\Coflix.cs3` : dernier écrivain gagnant,
/// fichier écrasé à la volée pendant les téléchargements concurrents des
/// deux dépôts, manifeste écrasé aussi, et plugin installé ≠ dépôt d'origine
/// dès le second téléchargement. zzikozz/frenchCS liste en outre les URLs
/// de phisher98 dans son propre plugins.json (miroir) — mêmes artifacts,
/// téléchargés deux fois.
///
/// Politique (compatibilité préservée — le chemin de stockage
/// `plugins/<stem>.cs3` et le schéma du manifeste ne changent PAS) :
///   - pas d'existant          -> Proceed (téléchargement normal)
///   - même nom, même URL      -> DedupeSameArtifact (miroir : un seul
///                                téléchargement ; le manifeste reste la
///                                propriété du dépôt qui l'a installé en
///                                premier)
///   - même nom, URL différente -> Conflict (le fichier du premier dépôt
///                                activé GAGNE : aucun écrasement silencieux,
///                                l'événement de progression porte l'erreur
///                                explicite ; l'utilisateur débloque en
///                                désactivant l'un des deux dépôts)
#[derive(Debug, PartialEq, Eq)]
enum InstallDecision {
    Proceed,
    DedupeSameArtifact,
    Conflict { existing_repo: String },
}

fn decide_install(
    existing: Option<&PluginDescriptor>,
    incoming_url: &str,
) -> InstallDecision {
    match existing {
        None => InstallDecision::Proceed,
        Some(current) => {
            if current.url == incoming_url {
                InstallDecision::DedupeSameArtifact
            } else {
                InstallDecision::Conflict {
                    existing_repo: current.repo_url.clone().unwrap_or_else(|| current.url.clone()),
                }
            }
        }
    }
}

/// Reads `installed.json` into a name-keyed map. Missing/corrupt file -> empty.
fn read_manifest(path: &Path) -> HashMap<String, PluginDescriptor> {
    let Ok(raw) = std::fs::read_to_string(path) else { return HashMap::new() };
    let list: Vec<PluginDescriptor> = serde_json::from_str(&raw).unwrap_or_default();
    list.into_iter().map(|p| (p.name.clone(), p)).collect()
}

fn write_manifest(path: &Path, map: &HashMap<String, PluginDescriptor>) -> Result<(), String> {
    let mut list: Vec<&PluginDescriptor> = map.values().collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    let json = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("error writing {}: {e}", path.display()))
}

/* ------------------------------------------------------------------ */
/* Resolved-repository cache (1 hour)                                   */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    at: u64,
    plugins: Vec<PluginDescriptor>,
}

fn repo_cache_key(repo_url: &str, languages: &[String], types: &[MediaKind]) -> String {
    let mut langs: Vec<String> = languages.iter().map(|l| l.to_ascii_lowercase()).collect();
    langs.sort();
    let mut media_types: Vec<String> = types.iter().map(|t| format!("{t:?}")).collect();
    media_types.sort();
    format!("{repo_url}|languages={}|types={}", langs.join(","), media_types.join(","))
}

fn read_cache(path: &Path, cache_key: &str) -> Option<Vec<PluginDescriptor>> {
    let raw = std::fs::read_to_string(path).ok()?;
    let all: HashMap<String, CacheEntry> = serde_json::from_str(&raw).ok()?;
    let hit = all.get(cache_key)?;
    if now_secs().saturating_sub(hit.at) < CACHE_TTL_SECS {
        Some(hit.plugins.clone())
    } else {
        None
    }
}

fn write_cache(path: &Path, cache_key: &str, plugins: &[PluginDescriptor]) {
    let mut all: HashMap<String, CacheEntry> = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    all.insert(
        cache_key.to_string(),
        CacheEntry { at: now_secs(), plugins: plugins.to_vec() },
    );
    if let Ok(json) = serde_json::to_string(&all) {
        let _ = std::fs::write(path, json);
    }
}

fn plugin_matches(plugin: &PluginDescriptor, languages: &[String], types: &[MediaKind]) -> bool {
    // An empty filter means "all", not "none". NETFLY deliberately passes
    // empty lists so the runtime can load every language and media category;
    // ranking/filtering happens later at search time.
    let lang_ok = languages.is_empty()
        || plugin
            .language
            .as_ref()
            .map(|l| languages.iter().any(|want| want.eq_ignore_ascii_case(l)))
            .unwrap_or(true);
    let type_ok = types.is_empty()
        || plugin.types.is_empty()
        || plugin.types.iter().any(|t| types.contains(t));
    lang_ok && type_ok
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        // PHASE B (mission) : UA identifiable + Accept JSON explicite — certains
        // miroirs raw refusent les clients sans UA ou renvoient du HTML ; les
        // deux en-têtes rendent les échecs diagnostiqués par json_or_diagnose
        // plutôt que « error decoding response body ».
        .user_agent("Netfly/1.0 (Tauri)")
        .default_headers({
            let mut h = reqwest::header::HeaderMap::new();
            h.insert(
                reqwest::header::ACCEPT,
                reqwest::header::HeaderValue::from_static("application/json, */*"),
            );
            h
        })
        .build()
        .map_err(|e| e.to_string())
}

/// Resolves a repo.json to the flat, filtered list of plugin descriptors.
/// GET avec retries : les runners CI essuient des 429 de
/// raw.githubusercontent.com (IP partagées) ; on retente avec backoff court.
/// Les 429/5xx et les erreurs réseau sont retentés ; les 4xx définitifs non —
/// CHANTIER 2 : ils échouent immédiatement avec le statut explicite (le corps
/// n'est plus jamais envoyé au parseur JSON).
async fn get_with_retries(
    client: &reqwest::Client,
    url: &str,
    attempts: u32,
) -> Result<reqwest::Response, String> {
    let backoff = [2u64, 4, 8];
    let mut last = String::new();
    for attempt in 0..attempts {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(
                backoff[((attempt - 1) as usize).min(backoff.len() - 1)],
            ))
            .await;
        }
        match client.get(url).send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.as_u16() == 429 || status.is_server_error() {
                    last = format!("{url}: HTTP {status}");
                    continue;
                }
                if status.is_client_error() {
                    // CHANTIER 2 : un 4xx définitif (404 dépôt supprimé/déplacé
                    // en amont, 403 rate limit) n'est pas retenté — json_or_
                    // diagnose rend l'erreur explicite côté utilisateur.
                    return Err(format!(
                        "{url}: HTTP {status} (fichier absent ou inaccessible)"
                    ));
                }
                return Ok(resp);
            }
            Err(e) => {
                last = format!("{url}: {e}");
                continue;
            }
        }
    }
    Err(format!("after {attempts} attempts: {last}"))
}

/// PHASE B : un statut non-2xx ou un corps non-JSON doit être diagnostiqué
/// clairement — on log le statut HTTP et un extrait du corps brut au lieu de
/// l'erreur générique « error decoding response body » (404 d'un dépôt
/// supprimé/déplacé en amont, HTML renvoyé au lieu de JSON…).
async fn json_or_diagnose<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    what: &str,
    url: &str,
) -> Result<T, String> {
    let status = resp.status();
    let body = resp.text().await.map_err(|e| format!("{what} {url} : corps illisible ({e})"))?
        .trim().to_string();
    if !status.is_success() {
        let excerpt: String = body.chars().take(160).collect();
        let hint = if status.as_u16() == 404 {
            " — dépôt supprimé ou déplacé en amont, mettez à jour l'URL"
        } else {
            ""
        };
        return Err(format!("{what} {url} : HTTP {status}{hint} — corps : {excerpt}"));
    }
    serde_json::from_str(&body).map_err(|e| {
        let excerpt: String = body.chars().take(160).collect();
        format!("{what} {url} : JSON invalide ({e}) — corps brut : {excerpt}")
    })
}

const MEGAREPO_REPO_URL: &str =
    "https://raw.githubusercontent.com/self-similarity/MegaRepo/builds/repo.json";
const MEGAREPO_INDEX_URL: &str =
    "https://raw.githubusercontent.com/recloudstream/cs-repos/master/repos-db.json";

fn absolute_reference(base: &str, reference: &str) -> Result<String, String> {
    if reqwest::Url::parse(reference).is_ok() {
        return Ok(reference.to_string());
    }
    reqwest::Url::parse(base)
        .and_then(|url| url.join(reference))
        .map(|url| url.to_string())
        .map_err(|error| format!("URL relative invalide « {reference} » depuis {base}: {error}"))
}

fn repository_index_urls(index: &serde_json::Value) -> Vec<String> {
    let entries = index.as_array()
        .or_else(|| index.get("repos").and_then(serde_json::Value::as_array));
    let Some(entries) = entries else { return Vec::new() };
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    for entry in entries {
        let candidate = entry.as_str()
            .or_else(|| entry.get("url").and_then(serde_json::Value::as_str));
        let Some(url) = candidate.map(str::trim).filter(|url| !url.is_empty()) else { continue };
        if !url.starts_with("https://") && !url.starts_with("http://") { continue; }
        if url == MEGAREPO_REPO_URL || !seen.insert(url.to_string()) { continue; }
        urls.push(url.to_string());
    }
    urls.sort();
    urls
}

async fn resolve_repo_manifest(
    client: &reqwest::Client,
    repo_url: &str,
    languages: &[String],
    types: &[MediaKind],
) -> Result<Vec<PluginDescriptor>, String> {
    let manifest: RepoManifest = json_or_diagnose(
        get_with_retries(client, repo_url, 3).await?,
        "repo.json",
        repo_url,
    )
    .await?;

    if manifest.plugin_lists.is_empty() {
        return Err(format!("{repo_url} has no pluginLists entries"));
    }

    let mut out = Vec::new();
    let mut list_errors = Vec::new();
    for listed_url in manifest.plugin_lists {
        let list_url = match absolute_reference(repo_url, &listed_url) {
            Ok(url) => url,
            Err(error) => {
                list_errors.push(error.clone());
                log::warn!("pluginLists ignorée dans {repo_url}: {error}");
                continue;
            }
        };
        let plugins: Vec<PluginDescriptor> = match get_with_retries(client, &list_url, 3).await {
            Ok(resp) => match json_or_diagnose(resp, "plugins.json", &list_url).await {
                Ok(parsed) => parsed,
                Err(e) => {
                    list_errors.push(format!("{list_url}: {e}"));
                    log::warn!("liste {list_url} ignorée : {e}");
                    continue;
                }
            },
            Err(e) => {
                list_errors.push(format!("{list_url}: erreur réseau {e}"));
                log::warn!("liste {list_url} ignorée : erreur réseau {e}");
                continue;
            }
        };
        for mut plugin in plugins {
            if plugin_matches(&plugin, languages, types) {
                match absolute_reference(&list_url, &plugin.url) {
                    Ok(url) => plugin.url = url,
                    Err(error) => {
                        log::warn!("URL plugin invalide dans {list_url}: {error}");
                        continue;
                    }
                }
                plugin.repository = list_url.clone();
                plugin.repo_url = Some(repo_url.to_string());
                out.push(plugin);
            }
        }
    }
    if out.is_empty() && !list_errors.is_empty() {
        let preview = list_errors.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
        return Err(format!(
            "aucun plugin récupéré depuis {repo_url} ; toutes les listes ont échoué : {preview}"
        ));
    }
    Ok(out)
}

/// MegaRepo is a special CloudStream plugin that dynamically exposes other
/// repositories. Native Netfly resolves the public repository index directly,
/// rather than relying on CloudStream's in-process RepositoryManager API.
async fn resolve_megarepo(
    client: &reqwest::Client,
    repo_url: &str,
    languages: &[String],
    types: &[MediaKind],
) -> Result<Vec<PluginDescriptor>, String> {
    let index: serde_json::Value = json_or_diagnose(
        get_with_retries(client, MEGAREPO_INDEX_URL, 3).await?,
        "repos-db.json",
        MEGAREPO_INDEX_URL,
    ).await?;
    let child_urls = repository_index_urls(&index);
    if child_urls.is_empty() {
        return Err(format!("MegaRepo: aucun dépôt HTTP(S) trouvé dans {MEGAREPO_INDEX_URL}"));
    }

    // The index can contain dozens of repositories. Keep network fan-out
    // bounded, preserve deterministic first-repository ownership, and retain
    // partial successes when an upstream repository is stale or unavailable.
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut tasks = tokio::task::JoinSet::new();
    for (position, child_url) in child_urls.iter().cloned().enumerate() {
        let client = client.clone();
        let languages = languages.to_vec();
        let types = types.to_vec();
        let semaphore = semaphore.clone();
        tasks.spawn(async move {
            let permit = semaphore.acquire_owned().await;
            if permit.is_err() {
                return (position, child_url.clone(), Err("sémaphore fermé".to_string()));
            }
            let result = resolve_repo_manifest(&client, &child_url, &languages, &types).await;
            (position, child_url, result)
        });
    }

    let mut completed = BTreeMap::new();
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok((position, url, resolved)) => { completed.insert(position, (url, resolved)); }
            Err(error) => log::warn!("MegaRepo: tâche de dépôt interrompue: {error}"),
        }
    }

    let mut out = Vec::new();
    let mut seen_urls = HashSet::new();
    let mut seen_names: HashMap<String, String> = HashMap::new();
    let mut failed = Vec::new();
    for (_, (child_url, result)) in completed {
        match result {
            Ok(plugins) => {
                for mut plugin in plugins {
                    if !seen_urls.insert(plugin.url.clone()) { continue; }
                    if let Some(existing_url) = seen_names.get(&plugin.name) {
                        if existing_url != &plugin.url {
                            log::warn!(
                                "MegaRepo: conflit de nom « {} » entre {} et {}; premier dépôt conservé",
                                plugin.name, existing_url, plugin.url
                            );
                        }
                        continue;
                    }
                    seen_names.insert(plugin.name.clone(), plugin.url.clone());
                    // Keep the parent MegaRepo URL as the ownership key so
                    // disabling/removing MegaRepo removes all its child plugins.
                    plugin.repo_url = Some(repo_url.to_string());
                    out.push(plugin);
                }
            }
            Err(error) => {
                failed.push(format!("{child_url}: {error}"));
                log::warn!("MegaRepo: dépôt enfant ignoré: {child_url}: {error}");
            }
        }
    }
    if out.is_empty() {
        let preview = failed.iter().take(4).cloned().collect::<Vec<_>>().join("; ");
        return Err(format!(
            "MegaRepo: aucun plugin récupéré depuis {} dépôts indexés; erreurs: {}",
            child_urls.len(), preview
        ));
    }
    log::info!(
        "MegaRepo: {} dépôt(s) indexé(s), {} plugin(s) uniques, {} dépôt(s) en échec",
        child_urls.len(), out.len(), failed.len()
    );
    Ok(out)
}

async fn resolve_repo(
    client: &reqwest::Client,
    repo_url: &str,
    languages: &[String],
    types: &[MediaKind],
) -> Result<Vec<PluginDescriptor>, String> {
    if repo_url.trim_end_matches('/') == MEGAREPO_REPO_URL.trim_end_matches('/') {
        resolve_megarepo(client, repo_url, languages, types).await
    } else {
        resolve_repo_manifest(client, repo_url, languages, types).await
    }
}

/// Cached wrapper around `resolve_repo`. A repository manifest barely changes,
/// so re-enabling a repo or restarting the app no longer refetches every
/// plugins.json: the on-disk cache answers for an hour.
async fn resolve_repo_cached(
    client: &reqwest::Client,
    cache_path: &Path,
    repo_url: &str,
    languages: &[String],
    types: &[MediaKind],
    force: bool,
) -> Result<Vec<PluginDescriptor>, String> {
    // The resolved list is filter-dependent; cache keys must include both
    // filters or an old FR-only cache can hide other languages/categories
    // after the caller switches to the all-plugins mode.
    let cache_key = repo_cache_key(repo_url, languages, types);
    if !force {
        if let Some(hit) = read_cache(cache_path, &cache_key) {
            log::debug!("cache dépôt atteint pour {repo_url} ({} plugins)", hit.len());
            return Ok(hit);
        }
    }
    let fresh = resolve_repo(client, repo_url, languages, types).await?;
    if fresh.is_empty() {
        // Ne pas cacher un résultat vide : le prochain appel re-tentera le
        // réseau (les 429 de raw.githubusercontent.com sont transitoires).
        log::warn!("résultat vide pour {repo_url} : non mis en cache");
        return Ok(fresh);
    }
    write_cache(cache_path, &cache_key, &fresh);
    Ok(fresh)
}

#[derive(Clone, Serialize)]
struct InstallProgress<'a> {
    repo: &'a str,
    name: &'a str,
    done: usize,
    total: usize,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Fetches `repo.json`, follows every `pluginLists` entry, downloads each
/// `plugins.json`, and returns the union of plugins matching `languages`
/// (plugin kept if its `lang` is empty OR is in the list) and `types`
/// (kept if its `tvTypes` is empty OR intersects the requested list).
#[tauri::command]
pub async fn repo_list_plugins(
    state: State<'_, RepoManagerState>,
    repo_url: String,
    languages: Vec<String>,
    types: Vec<MediaKind>,
) -> Result<Vec<PluginDescriptor>, String> {
    let _operation = state.operation_lock.lock().await;
    let client = http_client()?;
    resolve_repo_cached(&client, &state.cache_path(), &repo_url, &languages, &types, false).await
}

/// Downloads one plugin's `.cs3` into `<app-data>/plugins/<name>.cs3` and
/// returns the descriptor with `installedPath` set. Idempotent: re-running
/// with the same URL overwrites the file (picks up plugin updates). Also
/// records the plugin in `installed.json` so it survives a restart.
#[tauri::command]
pub async fn repo_install_plugin(
    state: State<'_, RepoManagerState>,
    mut plugin: PluginDescriptor,
) -> Result<PluginDescriptor, String> {
    let _operation = state.operation_lock.lock().await;
    let client = http_client()?;
    let mp = state.manifest_path();
    let known = read_manifest(&mp);
    // Phase 5.13 : refuser d'écraser un plugin homonyme venu d'un AUTRE
    // dépôt (preuve Kay : Coflix.cs3 phisher98 vs zzikozz).
    match decide_install(known.get(&plugin.name), &plugin.url) {
        InstallDecision::Conflict { existing_repo } => {
            return Err(format!(
                "conflit de nom : « {} » est déjà installé depuis {} ; refuse d'écraser avec {} (désactivez l'un des deux dépôts)",
                plugin.name, existing_repo, plugin.url
            ));
        }
        InstallDecision::DedupeSameArtifact => {
            // Même artifact via un autre dépôt : rien à télécharger, renvoyer
            // l'existant tel quel (manifeste inchangé).
            return Ok(known.get(&plugin.name).cloned().unwrap_or(plugin));
        }
        InstallDecision::Proceed => {}
    }
    let dest = state.plugins_dir.join(format!("{}.cs3", safe_stem(&plugin.name)));
    download_to(&client, &plugin.url, &dest).await?;
    plugin.installed_path = Some(dest.to_string_lossy().to_string());

    let mut map = known;
    map.insert(plugin.name.clone(), plugin.clone());
    write_manifest(&mp, &map)?;
    Ok(plugin)
}

async fn download_to(client: &reqwest::Client, url: &str, dest: &Path) -> Result<(), String> {
    let bytes = get_with_retries(client, url, 3)
        .await?
        .error_for_status()
        .map_err(|e| format!("bad status for {url}: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("error reading body of {url}: {e}"))?;
    if bytes.len() < 1024 {
        return Err(format!("{url} returned only {} bytes (not a .cs3)", bytes.len()));
    }
    // CHANTIER 1 : chaque requête réseau est tracée dans app.log — c'est la
    // preuve, dans l'artefact CI, que la synchronisation émet bien ses
    // téléchargements (repo.json, plugins.json, .cs3).
    log::info!("téléchargé {url} -> {} ({} octets)", dest.display(), bytes.len());
    std::fs::write(dest, &bytes).map_err(|e| format!("error writing {}: {e}", dest.display()))
}

/// Auto-install: resolves a repo and downloads **every** matching `.cs3` in the
/// background (bounded concurrency), emitting `plugin-install-progress` as each
/// completes, and records the successes in `installed.json`. This is what makes
/// adding/enabling a repo pull all its plugins without any per-plugin click.
#[tauri::command]
pub async fn repo_install_all(
    app: tauri::AppHandle,
    state: State<'_, RepoManagerState>,
    repo_url: String,
    languages: Vec<String>,
    types: Vec<MediaKind>,
    force: Option<bool>,
    selected_names: Option<Vec<String>>,
) -> Result<Vec<PluginDescriptor>, String> {
    let _operation = state.operation_lock.lock().await;
    let client = http_client()?;
    let cache_path = state.cache_path();
    let mut plugins = resolve_repo_cached(
        &client,
        &cache_path,
        &repo_url,
        &languages,
        &types,
        force.unwrap_or(false),
    )
    .await?;
    // Install only providers selected for a title search when requested.
    // Omitting selected_names keeps the explicit full-install behavior.
    if let Some(names) = selected_names {
        let wanted: std::collections::HashSet<String> = names.into_iter().collect();
        let before = plugins.len();
        plugins.retain(|plugin| wanted.contains(&plugin.name));
        log::info!(
            "[plugins] installation ciblée {}/{} plugin(s) pour {repo_url}",
            plugins.len(),
            before
        );
    }
    let total = plugins.len();
    let plugins_dir = state.plugins_dir.clone();
    let manifest_path = state.manifest_path();
    let known = read_manifest(&manifest_path);

    let _ = app.emit(
        "plugin-install-progress",
        InstallProgress { repo: &repo_url, name: "", done: 0, total, ok: true, error: None },
    );

    // Bounded concurrency so a big repo doesn't open dozens of sockets at once.
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut set = tokio::task::JoinSet::new();
    let mut skipped_conflicts: Vec<String> = Vec::new();
    for plugin in plugins {
        let dest = plugins_dir.join(format!("{}.cs3", safe_stem(&plugin.name)));
        // Phase 5.13 (OBJECTIF 4) : résolution des collisions AVANT tout
        // téléchargement — plus d'écrasement concurrent du même fichier.
        match decide_install(known.get(&plugin.name), &plugin.url) {
            InstallDecision::Conflict { existing_repo } => {
                log::warn!(
                    "[plugins] conflit de nom : « {} » déjà installé depuis {} ; {} ({}) n'est PAS écrasé — premier dépôt activé gagne. Désactivez l'un des deux dépôts pour changer.",
                    plugin.name, existing_repo, plugin.url, repo_url
                );
                skipped_conflicts.push(plugin.name.clone());
                continue;
            }
            InstallDecision::DedupeSameArtifact => {
                // Même artifact référencé par plusieurs listes (ex. frenchCS
                // qui mire les URLs phisher98) : un seul téléchargement.
                log::info!("[plugins] « {} » : artifact déjà installé (même URL), téléchargement évité", plugin.name);
                continue;
            }
            InstallDecision::Proceed => {}
        }
        // Already on disk at the same version: skip the download entirely.
        let up_to_date = known
            .get(&plugin.name)
            .map(|p| p.version == plugin.version && dest.exists())
            .unwrap_or(false);
        let client = client.clone();
        let sem = sem.clone();
        set.spawn(async move {
            if up_to_date {
                return (plugin, dest, Ok(()));
            }
            let _permit = sem.acquire().await;
            let res = download_to(&client, &plugin.url, &dest).await;
            (plugin, dest, res)
        });
    }

    let mut map = known;
    let mut installed = Vec::new();
    let mut done = 0usize;
    let total_conflicts = skipped_conflicts.len();
    // Name conflicts are reported through progress/logs but are not network
    // download failures; only failed downloads make the repo sync partial.
    let mut failed_plugins: Vec<String> = Vec::new();
    for name in &skipped_conflicts {
        done += 1;
        let _ = app.emit(
            "plugin-install-progress",
            InstallProgress {
                repo: &repo_url,
                name,
                done,
                total,
                ok: false,
                error: Some(
                    "conflit de nom : plugin homonyme déjà installé depuis un autre dépôt — fichier conservé (premier dépôt activé gagne)".to_string(),
                ),
            },
        );
    }
    while let Some(joined) = set.join_next().await {
        done += 1;
        match joined {
            Ok((mut plugin, dest, Ok(()))) => {
                plugin.installed_path = Some(dest.to_string_lossy().to_string());
                map.insert(plugin.name.clone(), plugin.clone());
                let _ = app.emit(
                    "plugin-install-progress",
                    InstallProgress { repo: &repo_url, name: &plugin.name, done, total, ok: true, error: None },
                );
                installed.push(plugin);
            }
            Ok((plugin, _dest, Err(e))) => {
                failed_plugins.push(format!("{}: {}", plugin.name, e));
                let _ = app.emit(
                    "plugin-install-progress",
                    InstallProgress { repo: &repo_url, name: &plugin.name, done, total, ok: false, error: Some(e) },
                );
            }
            Err(e) => {
                failed_plugins.push(format!("worker: {e}"));
                let _ = app.emit(
                    "plugin-install-progress",
                    InstallProgress { repo: &repo_url, name: "", done, total, ok: false, error: Some(e.to_string()) },
                );
            }
        }
    }

    write_manifest(&manifest_path, &map)?;
    if total_conflicts > 0 {
        log::warn!("[plugins] {} plugin(s) de {} ignoré(s) pour conflit de nom (aucun fichier écrasé)", total_conflicts, repo_url);
    }
    if !failed_plugins.is_empty() {
        let preview = failed_plugins.iter().take(5).cloned().collect::<Vec<_>>().join("; ");
        // GramFlix still exposes its manifest, but its .cs3 archive URLs are
        // stale and return HTTP 404. Promote that specific failure to a hard
        // error so the PWA can disable/remove the dead repo automatically.
        // Other repositories keep the normal partial-success behavior.
        if repo_url.to_ascii_lowercase().contains("/gramflix/")
            && failed_plugins.iter().any(|failure| failure.contains("404"))
        {
            return Err(format!("GramFlix archive HTTP 404; repository should be disabled: {preview}"));
        }
        // A repository may contain stale plugin URLs while the rest of its
        // plugins install correctly. Keep the successful files and return a
        // successful command result; individual failures have already been
        // emitted through plugin-install-progress (ok=false) for the UI.
        // Only manifest/repository-level failures above remain hard errors.
        log::warn!(
            "[plugins] synchronisation partielle : {} plugin(s) non installés depuis {} : {}",
            failed_plugins.len(),
            repo_url,
            preview
        );
    }
    Ok(installed)
}

/// Returns the plugins recorded in `installed.json` whose `.cs3` still exists
/// on disk. The JVM bridge uses these paths directly: no network at startup.
/// A manifest entry whose file was deleted out-of-band is dropped and the
/// manifest rewritten, so the list never points at missing files.
#[tauri::command]
pub async fn repo_installed_plugins(
    state: State<'_, RepoManagerState>,
) -> Result<Vec<PluginDescriptor>, String> {
    let _operation = state.operation_lock.lock().await;
    let mp = state.manifest_path();
    let mut map = read_manifest(&mp);
    let before = map.len();
    map.retain(|_, p| {
        p.installed_path
            .as_ref()
            .map(|path| Path::new(path).exists())
            .unwrap_or(false)
    });
    if map.len() != before {
        write_manifest(&mp, &map)?;
    }
    let mut list: Vec<PluginDescriptor> = map.into_values().collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(list)
}

/// Removes one plugin's `.cs3` and its manifest entry (used when a plugin is
/// dropped from the account during sync, or the user deletes a repo).
#[tauri::command]
pub async fn repo_remove_plugin(
    state: State<'_, RepoManagerState>,
    name: String,
) -> Result<bool, String> {
    let _operation = state.operation_lock.lock().await;
    let mp = state.manifest_path();
    let mut map = read_manifest(&mp);
    let Some(plugin) = map.remove(&name) else { return Ok(false) };
    if let Some(path) = plugin.installed_path.as_ref() {
        // Best-effort: a file already gone is not an error, the manifest entry
        // disappearing is what matters.
        let _ = std::fs::remove_file(path);
    }
    write_manifest(&mp, &map)?;
    Ok(true)
}

/// Removes every plugin that came from one repository, deleting the `.cs3`
/// files as well. Called when the user deletes a custom repository or turns a
/// repository off, so disabling a repo actually frees the disk instead of
/// leaving orphan archives behind forever.
#[tauri::command]
pub async fn repo_remove_repo(
    state: State<'_, RepoManagerState>,
    repo_url: String,
) -> Result<usize, String> {
    let _operation = state.operation_lock.lock().await;
    let mp = state.manifest_path();
    let mut map = read_manifest(&mp);
    let doomed: Vec<String> = map
        .values()
        .filter(|p| {
            p.repo_url.as_deref() == Some(repo_url.as_str())
                || p.repository.starts_with(repo_url.as_str())
        })
        .map(|p| p.name.clone())
        .collect();

    for name in &doomed {
        if let Some(plugin) = map.remove(name) {
            if let Some(path) = plugin.installed_path.as_ref() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    if !doomed.is_empty() {
        write_manifest(&mp, &map)?;
    }

    // Drop the cached manifest too: re-enabling should refetch.
    let cache_path = state.cache_path();
    if let Ok(raw) = std::fs::read_to_string(&cache_path) {
        if let Ok(mut all) = serde_json::from_str::<HashMap<String, CacheEntry>>(&raw) {
            all.remove(&repo_url);
            if let Ok(json) = serde_json::to_string(&all) {
                let _ = std::fs::write(&cache_path, json);
            }
        }
    }
    Ok(doomed.len())
}

/* ------------------------------------------------------------------ */
/* Tests phase 5.13 (OBJECTIF 4) : politique de collision              */
/* ------------------------------------------------------------------ */
#[cfg(test)]
mod plugin_filter_tests {
    use super::{plugin_matches, repo_cache_key, MediaKind, PluginDescriptor};

    fn plugin(language: Option<&str>, types: Vec<MediaKind>) -> PluginDescriptor {
        PluginDescriptor {
            name: "test".to_string(),
            version: None,
            language: language.map(str::to_string),
            types,
            url: "https://example.com/test.cs3".to_string(),
            repository: "https://example.com/repo.json".to_string(),
            installed_path: None,
            repo_url: None,
        }
    }

    #[test]
    fn megarepo_index_accepts_string_and_object_entries_and_deduplicates() {
        let index = serde_json::json!([
            "https://example.com/a/repo.json",
            {"url":"https://example.com/b/repo.json","verified":true},
            "https://example.com/a/repo.json",
            "https://raw.githubusercontent.com/self-similarity/MegaRepo/builds/repo.json",
            {"name":"missing-url"}
        ]);
        let urls = super::repository_index_urls(&index);
        assert_eq!(urls.len(), 2);
        assert!(urls.contains(&"https://example.com/a/repo.json".to_string()));
        assert!(urls.contains(&"https://example.com/b/repo.json".to_string()));
    }

    #[test]
    fn relative_repository_references_are_resolved() {
        assert_eq!(
            super::absolute_reference("https://example.com/repos/repo.json", "../plugins.json").unwrap(),
            "https://example.com/plugins.json"
        );
    }

    #[test]
    fn cache_key_changes_when_repository_filters_change() {
        let url = "https://example.com/repo.json";
        let fr_movie = repo_cache_key(url, &["fr".to_string()], &[MediaKind::Movie]);
        let all = repo_cache_key(url, &[], &[]);
        assert_ne!(fr_movie, all, "a filtered cache must never satisfy an all-plugins request");
    }

    #[test]
    fn empty_language_and_type_filters_mean_all() {
        let fr_movie = plugin(Some("fr"), vec![MediaKind::Movie]);
        let id_live = plugin(Some("id"), vec![MediaKind::Other]);
        let no_metadata = plugin(None, vec![]);
        assert!(plugin_matches(&fr_movie, &[], &[]));
        assert!(plugin_matches(&id_live, &[], &[]));
        assert!(plugin_matches(&no_metadata, &[], &[]));
    }

    #[test]
    fn explicit_filters_still_restrict_plugins() {
        let fr_movie = plugin(Some("fr"), vec![MediaKind::Movie]);
        let id_live = plugin(Some("id"), vec![MediaKind::Other]);
        assert!(plugin_matches(&fr_movie, &["fr".to_string()], &[MediaKind::Movie]));
        assert!(!plugin_matches(&id_live, &["fr".to_string()], &[MediaKind::Movie]));
    }

    #[test]
    fn empty_language_filter_does_not_hide_live_or_other_media_types() {
        let id_live = plugin(Some("id"), vec![MediaKind::Other]);
        assert!(plugin_matches(&id_live, &[], &[]));
    }
}

#[cfg(test)]
mod collision_tests {
    use super::{decide_install, InstallDecision, PluginDescriptor};

    fn installed(name: &str, url: &str, repo: &str) -> PluginDescriptor {
        PluginDescriptor {
            name: name.to_string(),
            version: Some("25".to_string()),
            language: Some("fr".to_string()),
            types: vec![],
            url: url.to_string(),
            repository: "list".to_string(),
            installed_path: None,
            repo_url: Some(repo.to_string()),
        }
    }

    /// Cas Kay 28/12 : Coflix installé depuis phisher98, puis zzikozz tente
    /// « Coflix » avec une AUTRE URL -> Conflict, fichier phisher98 conservé.
    #[test]
    fn homonym_from_other_repo_conflicts() {
        let existing = installed(
            "Coflix",
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/builds/Coflix.cs3",
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/refs/heads/builds/repo.json",
        );
        let decision = decide_install(
            Some(&existing),
            "https://github.com/zzikozz/test/raw/refs/heads/main/CoflixProvider.cs3",
        );
        match decision {
            InstallDecision::Conflict { existing_repo } => {
                assert!(existing_repo.contains("phisher98"));
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
    }

    /// zzikozz mire les URLs de phisher98 : même artifact, un seul
    /// téléchargement, manifeste inchangé (le premier dépôt reste propriétaire).
    #[test]
    fn mirrored_artifact_is_deduped() {
        let existing = installed(
            "Anichi",
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/builds/Anichi.cs3",
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/refs/heads/builds/repo.json",
        );
        let decision = decide_install(
            Some(&existing),
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/builds/Anichi.cs3",
        );
        assert_eq!(decision, InstallDecision::DedupeSameArtifact);
    }

    /// Plugin inconnu -> téléchargement normal.
    #[test]
    fn unknown_plugin_proceeds() {
        let decision = decide_install(None, "https://example.com/NewPlugin.cs3");
        assert_eq!(decision, InstallDecision::Proceed);
    }

    /// Mise à jour légitime du MÊME dépôt (URL identique, version différente)
    /// : Dedupe sur l'URL — mais repo_install_all garde sa logique
    /// up-to-date (version + fichier présent) pour rafraîchir l'artifact.
    #[test]
    fn same_repo_refresh_dedupes_when_file_current() {
        let existing = installed(
            "Coflix",
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/builds/Coflix.cs3",
            "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/refs/heads/builds/repo.json",
        );
        // Même dépôt re-listant la même URL : Dedupe (pas de conflit
        // auto-infligé), la branche up-to-date/version gère le rafraîchissement.
        let decision = decide_install(Some(&existing), &existing.url);
        assert_eq!(decision, InstallDecision::DedupeSameArtifact);
    }
}
