import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type MediaKind = "Movie" | "TvSeries" | "Anime";

export interface PluginDescriptor {
  name: string;
  version?: string;
  language?: string;
  types: MediaKind[];
  url: string;
  repository: string;
  installedPath?: string;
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
  listPlugins: (repoUrl: string, languages = ["fr", "en"], types: MediaKind[] = ["Movie", "TvSeries", "Anime"]) =>
    invoke<PluginDescriptor[]>("repo_list_plugins", { repoUrl, languages, types }),
  installPlugin: (plugin: PluginDescriptor) =>
    invoke<PluginDescriptor>("repo_install_plugin", { plugin }),
  invokePlugin: <T>(pluginPath: string, className: string, action: string, args: Record<string, unknown> = {}) =>
    invoke<BridgeResponse<T>>("jvm_invoke_plugin", { pluginPath, className, action, args }),
  addTorrent: (source: string) => invoke<TorrentLaunch>("torrent_add", { source }),
  playWithMpv: (url: string, audioUrl?: string) => invoke<void>("mpv_play", { url, audioUrl }),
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
