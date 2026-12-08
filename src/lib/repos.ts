import { nativeBridge, type PluginDescriptor } from "./native-bridge";

export interface CsRepo {
  id: string;
  name: string;
  url: string;
  note: string;
  defaultEnabled: boolean;
}

/** Community CloudStream repositories the user can enable from the settings screen. */
export const CLOUDSTREAM_REPOS: CsRepo[] = [
  { id: "cuxplug", name: "CuxPlug", url: "https://raw.githubusercontent.com/ycngmn/CuxPlug/main/repo.json", note: "Anime + FR", defaultEnabled: true },
  { id: "zzikozz", name: "frenchCS (zzikozz)", url: "https://raw.githubusercontent.com/zzikozz/frenchCS/main/repo.json", note: "Contenu FR", defaultEnabled: true },
  { id: "megarepo", name: "MegaRepo", url: "https://raw.githubusercontent.com/self-similarity/MegaRepo/builds/repo.json", note: "Le plus gros", defaultEnabled: false },
  { id: "phisher", name: "Phisher", url: "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/refs/heads/builds/repo.json", note: "Anime + IPTV + Films", defaultEnabled: true },
  { id: "netmirror", name: "NetMirror", url: "https://raw.githubusercontent.com/Sushan64/NetMirror-Extension/main/Netflix.json", note: "Miroirs OTT", defaultEnabled: true },
  { id: "cncverse", name: "CNC Verse", url: "https://raw.githubusercontent.com/NivinCNC/CNCVerse-Cloud-Stream-Extension/main/CNC.json", note: "OTT + MovieBox", defaultEnabled: false },
  { id: "csx", name: "CSX", url: "https://raw.githubusercontent.com/SaurabhKaperwan/CSX/builds/CS.json", note: "CineTmdb + qualité", defaultEnabled: true }
];

/** Plugins shown first, in this order (case-insensitive substring match on the plugin name). */
export const PRIORITY_PLUGINS = ["SenpaiStream", "Crunchyroll", "TorraStream", "NetMirror", "CineTmdb", "StreamPlay"];

const ENABLED_KEY = "netfly.cs.repos.enabled.v1";
const CACHE_KEY = "netfly.cs.repos.cache.v1";
const CACHE_TTL_MS = 60 * 60 * 1000;
const REPO_TIMEOUT_MS = 8000;

export function loadEnabledRepos(): Record<string, boolean> {
  const defaults = Object.fromEntries(CLOUDSTREAM_REPOS.map((r) => [r.id, r.defaultEnabled]));
  try {
    const saved = JSON.parse(localStorage.getItem(ENABLED_KEY) || "{}") as Record<string, boolean>;
    return { ...defaults, ...saved };
  } catch {
    return defaults;
  }
}

export function saveEnabledRepos(state: Record<string, boolean>) {
  localStorage.setItem(ENABLED_KEY, JSON.stringify(state));
}

interface CacheEntry { at: number; plugins: PluginDescriptor[] }

function readCache(url: string): PluginDescriptor[] | null {
  try {
    const all = JSON.parse(localStorage.getItem(CACHE_KEY) || "{}") as Record<string, CacheEntry>;
    const hit = all[url];
    return hit && Date.now() - hit.at < CACHE_TTL_MS ? hit.plugins : null;
  } catch {
    return null;
  }
}

function writeCache(url: string, plugins: PluginDescriptor[]) {
  try {
    const all = JSON.parse(localStorage.getItem(CACHE_KEY) || "{}") as Record<string, CacheEntry>;
    all[url] = { at: Date.now(), plugins };
    localStorage.setItem(CACHE_KEY, JSON.stringify(all));
  } catch {
    /* quota exceeded: cache is best-effort */
  }
}

function withTimeout<T>(p: Promise<T>, ms: number, label: string): Promise<T> {
  return new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error(`${label}: délai de ${ms / 1000}s dépassé`)), ms);
    p.then((v) => { clearTimeout(t); resolve(v); }, (e) => { clearTimeout(t); reject(e); });
  });
}

export function priorityRank(name: string): number {
  const i = PRIORITY_PLUGINS.findIndex((p) => name.toLowerCase().includes(p.toLowerCase()));
  return i === -1 ? PRIORITY_PLUGINS.length : i;
}

export interface RepoResult { repo: CsRepo; plugins: PluginDescriptor[]; error?: string; cached: boolean }

/**
 * Loads every enabled repo in parallel. Each repo has its own timeout, a slow or dead
 * repo never blocks the others, and `onResult` streams each repo as soon as it answers.
 */
export async function loadAllRepos(
  enabled: Record<string, boolean>,
  onResult: (r: RepoResult) => void,
  force = false
): Promise<RepoResult[]> {
  const targets = CLOUDSTREAM_REPOS.filter((r) => enabled[r.id]);
  const jobs = targets.map(async (repo): Promise<RepoResult> => {
    const cached = force ? null : readCache(repo.url);
    if (cached) {
      const r = { repo, plugins: cached, cached: true };
      onResult(r);
      return r;
    }
    try {
      const plugins = await withTimeout(nativeBridge.listPlugins(repo.url), REPO_TIMEOUT_MS, repo.name);
      writeCache(repo.url, plugins);
      const r = { repo, plugins, cached: false };
      onResult(r);
      return r;
    } catch (e) {
      const r = { repo, plugins: [], error: String(e), cached: false };
      onResult(r);
      return r;
    }
  });
  return Promise.all(jobs);
}

export function sortPlugins(plugins: PluginDescriptor[]): PluginDescriptor[] {
  return [...plugins].sort((a, b) => priorityRank(a.name) - priorityRank(b.name) || a.name.localeCompare(b.name));
}
