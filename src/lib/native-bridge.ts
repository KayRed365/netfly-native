import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type MediaKind = "Movie" | "TvSeries" | "Anime";

/**
 * Mirror of `repo::PluginDescriptor`. The Rust side renames every field to
 * these exact camelCase names with serde; `installedPath` in particular is
 * what `App.tsx` filters on before handing a plugin to the parallel search.
 */
export interface PluginDescriptor {
  name: string;
  version?: string;
  language?: string;
  types: MediaKind[];
  url: string;
  repository: string;
  installedPath?: string;
  /** repo.json URL this plugin came from (used to clean up on repo removal). */
  repoUrl?: string;
}

export interface TorrentLaunch {
  id: string;
  name?: string;
  outputDir: string;
}

export interface BridgeResponse<T = unknown> {
  ok: boolean;
  id?: string;
  result?: T;
  error?: { code: string; message: string; details?: string };
}

export interface ParallelSearchPlugin {
  pluginPath: string;
  className?: string;
  provider?: string;
  name?: string;
}

export interface StreamedSearchHandlers {
  onPartial(event: { plugin?: string; results?: Array<Record<string, unknown>> }): void;
}

/** One `.cs3` download finished (or failed) during a background auto-install. */
export interface InstallProgress {
  repo: string;
  name: string;
  done: number;
  total: number;
  ok: boolean;
  error?: string;
}

const DEFAULT_LANGS = ["fr", "en"];
const DEFAULT_TYPES: MediaKind[] = ["Movie", "TvSeries", "Anime"];

async function listenForSearch(handlers: StreamedSearchHandlers) {
  return listen<Record<string, unknown>>("cloudstream-search-result", (payload) => {
    const data = payload.payload?.data as
      | { plugin?: string; results?: Array<Record<string, unknown>> }
      | undefined;
    if (data) handlers.onPartial(data);
  });
}

export const nativeBridge = {
  platform: () => invoke<string>("native_platform"),
  bridgeHealth: () => invoke<BridgeResponse>("jvm_bridge_health"),
  listPlugins: (repoUrl: string, languages = DEFAULT_LANGS, types: MediaKind[] = DEFAULT_TYPES) =>
    invoke<PluginDescriptor[]>("repo_list_plugins", { repoUrl, languages, types }),
  installPlugin: (plugin: PluginDescriptor) =>
    invoke<PluginDescriptor>("repo_install_plugin", { plugin }),

  /**
   * Downloads every plugin of a repository in the background. Resolves with the
   * plugins that landed on disk; per-plugin progress arrives through
   * `onInstallProgress`. The user never clicks "Install".
   *
   * The repository manifest is cached on disk for one hour; pass `force` to
   * bypass the cache when the user explicitly asks for a refresh. A plugin
   * already on disk at the same version is skipped, so re-enabling a repo is
   * near-instant and does not re-download anything.
   */
  installAll: (
    repoUrl: string,
    languages = DEFAULT_LANGS,
    types: MediaKind[] = DEFAULT_TYPES,
    force = false
  ) => invoke<PluginDescriptor[]>("repo_install_all", { repoUrl, languages, types, force, selectedNames: null }),

  /** Plugins already on disk (manifest-backed), usable with zero network. */
  installedPlugins: () => invoke<PluginDescriptor[]>("repo_installed_plugins"),

  /** Deletes a plugin's .cs3 and its manifest entry. */
  removePlugin: (name: string) => invoke<boolean>("repo_remove_plugin", { name }),

  /**
   * Deletes every .cs3 that came from one repository. Used when the user turns
   * a repository off or deletes a custom one, so the disk is actually freed
   * instead of keeping orphan archives.
   */
  removeRepo: (repoUrl: string) => invoke<number>("repo_remove_repo", { repoUrl }),

  /** Subscribes to background install progress. Returns an unlisten function. */
  onInstallProgress: (cb: (p: InstallProgress) => void) =>
    listen<InstallProgress>("plugin-install-progress", (e) => cb(e.payload)),

  invokePlugin: <T>(pluginPath: string, className: string, action: string, args: Record<string, unknown> = {}) =>
    invoke<BridgeResponse<T>>("jvm_invoke_plugin", { pluginPath, className, action, args }),
  addTorrent: (source: string) => invoke<TorrentLaunch>("torrent_add", { source }),
  playWithMpv: (url: string, audioUrl?: string, title?: string) => invoke<void>("mpv_play", { url, audioUrl, title }),
  async searchPlugins(
    plugins: ParallelSearchPlugin[],
    query: string,
    handlers?: StreamedSearchHandlers
  ): Promise<BridgeResponse> {
    const unlisten = handlers ? await listenForSearch(handlers) : null;
    try {
      return await invoke<BridgeResponse>("jvm_search_plugins", { plugins, query });
    } finally {
      unlisten?.();
    }
  }
};
