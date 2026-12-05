import { invoke } from "@tauri-apps/api/core";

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
  playWithMpv: (url: string, audioUrl?: string) => invoke<void>("mpv_play", { url, audioUrl })
};
