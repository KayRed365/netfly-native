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

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::State;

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
}

#[derive(Debug, thiserror::Error, Serialize)]
pub enum RepoError {
    #[error("network error reading {0}: {1}")]
    Network(String, String),
    #[error("could not parse manifest at {0}: {1}")]
    Parse(String, String),
    #[error("io error: {0}")]
    Io(String),
}

impl serde::Serialize for RepoErrorWrapper {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.to_string())
    }
}
struct RepoErrorWrapper(RepoError);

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
    let client = reqwest::Client::builder()
        .user_agent("NetflyNative/0.1")
        .build()
        .map_err(|e| e.to_string())?;

    let manifest: RepoManifest = client
        .get(&repo_url)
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
            let lang_ok = plugin
                .language
                .as_ref()
                .map(|l| languages.iter().any(|want| want.eq_ignore_ascii_case(l)))
                .unwrap_or(true);
            let type_ok = plugin.types.is_empty() || plugin.types.iter().any(|t| types.contains(t));
            if lang_ok && type_ok {
                plugin.repository = list_url.clone();
                out.push(plugin);
            }
        }
    }

    Ok(out)
}

/// Downloads one plugin's `.cs3` into `<app-data>/plugins/<name>.cs3` and
/// returns the descriptor with `installed_path` set. Idempotent: re-running
/// with the same URL overwrites the file (picks up plugin updates).
#[tauri::command]
pub async fn repo_install_plugin(
    state: State<'_, RepoManagerState>,
    mut plugin: PluginDescriptor,
) -> Result<PluginDescriptor, String> {
    let client = reqwest::Client::builder()
        .user_agent("NetflyNative/0.1")
        .build()
        .map_err(|e| e.to_string())?;

    let bytes = client
        .get(&plugin.url)
        .send()
        .await
        .map_err(|e| format!("error downloading {}: {e}", plugin.url))?
        .bytes()
        .await
        .map_err(|e| format!("error reading body of {}: {e}", plugin.url))?;

    let safe_name = plugin
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>();
    let dest = state.plugins_dir.join(format!("{safe_name}.cs3"));
    std::fs::write(&dest, &bytes).map_err(|e| format!("error writing {}: {e}", dest.display()))?;

    plugin.installed_path = Some(dest.to_string_lossy().to_string());
    Ok(plugin)
}
