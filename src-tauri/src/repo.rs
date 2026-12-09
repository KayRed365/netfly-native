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

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Movie,
    TvSeries,
    Anime,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, rename = "lang")]
    pub language: Option<String>,
    #[serde(default, rename = "tvTypes")]
    pub types: Vec<MediaKind>,
    pub url: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub installed_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RepoManifest {
    #[serde(default)]
    #[serde(rename = "pluginLists")]
    plugin_lists: Vec<String>,
}

pub struct RepoManagerState {
    pub plugins_dir: PathBuf,
}

impl RepoManagerState {
    pub fn new(data_dir: PathBuf) -> Self {
        let plugins_dir = data_dir.join("plugins");
        std::fs::create_dir_all(&plugins_dir).ok();
        Self { plugins_dir }
    }

    fn manifest_path(&self) -> PathBuf {
        self.plugins_dir.join("installed.json")
    }
}

/// Filesystem-safe file stem for a plugin name: keeps the mapping
/// name -> `<stem>.cs3` stable and collision-light across installs.
fn safe_stem(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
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

fn plugin_matches(plugin: &PluginDescriptor, languages: &[String], types: &[MediaKind]) -> bool {
    let lang_ok = plugin
        .language
        .as_ref()
        .map(|l| languages.iter().any(|want| want.eq_ignore_ascii_case(l)))
        .unwrap_or(true);
    let type_ok = plugin.types.is_empty() || plugin.types.iter().any(|t| types.contains(t));
    lang_ok && type_ok
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("NetflyNative/0.1")
        .build()
        .map_err(|e| e.to_string())
}

/// Resolves a repo.json to the flat, filtered list of plugin descriptors.
async fn resolve_repo(
    client: &reqwest::Client,
    repo_url: &str,
    languages: &[String],
    types: &[MediaKind],
) -> Result<Vec<PluginDescriptor>, String> {
    let manifest: RepoManifest = client
        .get(repo_url)
        .send()
        .await
        .map_err(|e| format!("error fetching repo.json at {repo_url}: {e}"))?
        .json()
        .await
        .map_err(|e| format!("error parsing repo.json at {repo_url}: {e}"))?;

    if manifest.plugin_lists.is_empty() {
        return Err(format!("{repo_url} has no pluginLists entries"));
    }

    let mut out = Vec::new();
    for list_url in manifest.plugin_lists {
        let plugins: Vec<PluginDescriptor> = match client.get(&list_url).send().await {
            Ok(resp) => match resp.json().await {
                Ok(parsed) => parsed,
                Err(e) => {
                    tracing::warn!("skipping {list_url}: parse error {e}");
                    continue;
                }
            },
            Err(e) => {
                tracing::warn!("skipping {list_url}: network error {e}");
                continue;
            }
        };
        for mut plugin in plugins {
            if plugin_matches(&plugin, languages, types) {
                plugin.repository = list_url.clone();
                out.push(plugin);
            }
        }
    }
    Ok(out)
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
    repo_url: String,
    languages: Vec<String>,
    types: Vec<MediaKind>,
) -> Result<Vec<PluginDescriptor>, String> {
    let client = http_client()?;
    resolve_repo(&client, &repo_url, &languages, &types).await
}

/// Downloads one plugin's `.cs3` into `<app-data>/plugins/<name>.cs3` and
/// returns the descriptor with `installed_path` set. Idempotent: re-running
/// with the same URL overwrites the file (picks up plugin updates). Also
/// records the plugin in `installed.json` so it survives a restart.
#[tauri::command]
pub async fn repo_install_plugin(
    state: State<'_, RepoManagerState>,
    mut plugin: PluginDescriptor,
) -> Result<PluginDescriptor, String> {
    let client = http_client()?;
    let dest = state.plugins_dir.join(format!("{}.cs3", safe_stem(&plugin.name)));
    download_to(&client, &plugin.url, &dest).await?;
    plugin.installed_path = Some(dest.to_string_lossy().to_string());

    let mp = state.manifest_path();
    let mut map = read_manifest(&mp);
    map.insert(plugin.name.clone(), plugin.clone());
    write_manifest(&mp, &map)?;
    Ok(plugin)
}

async fn download_to(client: &reqwest::Client, url: &str, dest: &Path) -> Result<(), String> {
    let bytes = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("error downloading {url}: {e}"))?
        .error_for_status()
        .map_err(|e| format!("bad status for {url}: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("error reading body of {url}: {e}"))?;
    if bytes.len() < 1024 {
        return Err(format!("{url} returned only {} bytes (not a .cs3)", bytes.len()));
    }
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
) -> Result<Vec<PluginDescriptor>, String> {
    let client = http_client()?;
    let plugins = resolve_repo(&client, &repo_url, &languages, &types).await?;
    let total = plugins.len();
    let plugins_dir = state.plugins_dir.clone();
    let manifest_path = state.manifest_path();

    let _ = app.emit(
        "plugin-install-progress",
        InstallProgress { repo: &repo_url, name: "", done: 0, total, ok: true, error: None },
    );

    // Bounded concurrency so a big repo doesn't open dozens of sockets at once.
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut set = tokio::task::JoinSet::new();
    for plugin in plugins {
        let client = client.clone();
        let sem = sem.clone();
        let dir = plugins_dir.clone();
        set.spawn(async move {
            let _permit = sem.acquire().await;
            let dest = dir.join(format!("{}.cs3", safe_stem(&plugin.name)));
            let res = download_to(&client, &plugin.url, &dest).await;
            (plugin, dest, res)
        });
    }

    let mut map = read_manifest(&manifest_path);
    let mut installed = Vec::new();
    let mut done = 0usize;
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
                let _ = app.emit(
                    "plugin-install-progress",
                    InstallProgress { repo: &repo_url, name: &plugin.name, done, total, ok: false, error: Some(e) },
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "plugin-install-progress",
                    InstallProgress { repo: &repo_url, name: "", done, total, ok: false, error: Some(e.to_string()) },
                );
            }
        }
    }

    write_manifest(&manifest_path, &map)?;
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
) -> Result<(), String> {
    let mp = state.manifest_path();
    let mut map = read_manifest(&mp);
    if let Some(plugin) = map.remove(&name) {
        if let Some(path) = plugin.installed_path {
            std::fs::remove_file(&path).ok();
        } else {
            std::fs::remove_file(state.plugins_dir.join(format!("{}.cs3", safe_stem(&name)))).ok();
        }
        write_manifest(&mp, &map)?;
    }
    Ok(())
}
