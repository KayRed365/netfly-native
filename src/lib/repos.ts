import { nativeBridge, type PluginDescriptor } from "./native-bridge";

export interface CsRepo {
  id: string;
  name: string;
  url: string;
  note: string;
  defaultEnabled: boolean;
  /** User-added repositories can be deleted; built-ins can only be toggled. */
  custom?: boolean;
}

/** Community CloudStream repositories shipped with the app. */
export const CLOUDSTREAM_REPOS: CsRepo[] = [
  { id: "animex", name: "AnimeX", url: "https://raw.githubusercontent.com/HatsuneMikuUwU/AnimeX/master/repo.json", note: "Anime (remplace CuxPlug, dépôt supprimé en amont)", defaultEnabled: true },
  { id: "zzikozz", name: "frenchCS (zzikozz)", url: "https://raw.githubusercontent.com/zzikozz/frenchCS/main/repo.json", note: "Contenu FR", defaultEnabled: true },
  { id: "megarepo", name: "MegaRepo", url: "https://raw.githubusercontent.com/self-similarity/MegaRepo/builds/repo.json", note: "Le plus gros", defaultEnabled: false },
  { id: "phisher", name: "Phisher", url: "https://raw.githubusercontent.com/phisher98/cloudstream-extensions-phisher/refs/heads/builds/repo.json", note: "Anime + IPTV + Films", defaultEnabled: true },
  { id: "netmirror", name: "NetMirror", url: "https://raw.githubusercontent.com/Sushan64/NetMirror-Extension/builds/Netflix.json", note: "Miroirs OTT", defaultEnabled: true },
  { id: "cncverse", name: "CNC Verse", url: "https://raw.githubusercontent.com/NivinCNC/CNCVerse-Cloud-Stream-Extension/refs/heads/builds/CNC.json", note: "OTT + MovieBox (branche builds)", defaultEnabled: false },
  { id: "csx", name: "CSX", url: "https://raw.githubusercontent.com/SaurabhKaperwan/CSX/builds/CS.json", note: "CineTmdb + qualité", defaultEnabled: true }
];

/** Plugins shown first, in this order (case-insensitive substring match on the plugin name). */
export const PRIORITY_PLUGINS = ["SenpaiStream", "Crunchyroll", "TorraStream", "NetMirror", "CineTmdb", "StreamPlay"];

const ENABLED_KEY = "netfly.cs.repos.enabled.v1";
const CUSTOM_KEY = "netfly.cs.repos.custom.v1";
const CACHE_KEY = "netfly.cs.repos.cache.v1";
const CACHE_TTL_MS = 60 * 60 * 1000;
const REPO_TIMEOUT_MS = 8000;

/* ------------------------------------------------------------------ */
/* Custom repositories (Extensions screen)                             */
/* ------------------------------------------------------------------ */

/** Stable id derived from the URL so toggles survive a restart. */
function repoIdFromUrl(url: string): string {
  let h = 0;
  for (let i = 0; i < url.length; i++) h = (h * 31 + url.charCodeAt(i)) | 0;
  return `custom-${(h >>> 0).toString(36)}`;
}

/** Human label guessed from a repo.json URL: owner/file, e.g. "phisher98 · repo". */
function guessRepoName(url: string): string {
  try {
    const u = new URL(url);
    const parts = u.pathname.split("/").filter(Boolean);
    const owner = parts[0] ?? u.hostname;
    const file = (parts[parts.length - 1] ?? "repo.json").replace(/\.json$/i, "");
    return `${owner} · ${file}`;
  } catch {
    return url;
  }
}

export function loadCustomRepos(): CsRepo[] {
  try {
    const raw = JSON.parse(localStorage.getItem(CUSTOM_KEY) || "[]") as CsRepo[];
    return Array.isArray(raw) ? raw.filter((r) => r && typeof r.url === "string") : [];
  } catch {
    return [];
  }
}

export function saveCustomRepos(list: CsRepo[]) {
  localStorage.setItem(CUSTOM_KEY, JSON.stringify(list));
}

/** Every repository the user can enable: the 7 built-ins plus their own. */
export function allRepos(custom: CsRepo[] = loadCustomRepos()): CsRepo[] {
  return [...CLOUDSTREAM_REPOS, ...custom];
}

export class RepoError extends Error {}

/**
 * Validates and adds a repository URL. Throws RepoError with a readable
 * message when the URL is malformed or already present.
 */
export function addCustomRepo(rawUrl: string, name?: string): CsRepo[] {
  const url = rawUrl.trim();
  if (!url) throw new RepoError("Entre une URL de dépôt.");
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw new RepoError("URL invalide.");
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new RepoError("L'URL doit commencer par http:// ou https://");
  }
  const current = loadCustomRepos();
  if (allRepos(current).some((r) => r.url === url)) {
    throw new RepoError("Ce dépôt est déjà dans la liste.");
  }
  const repo: CsRepo = {
    id: repoIdFromUrl(url),
    name: name?.trim() || guessRepoName(url),
    url,
    note: "ajouté par toi",
    defaultEnabled: true,
    custom: true
  };
  const next = [...current, repo];
  saveCustomRepos(next);
  return next;
}

export function removeCustomRepo(id: string): CsRepo[] {
  const next = loadCustomRepos().filter((r) => r.id !== id);
  saveCustomRepos(next);
  return next;
}

/* ------------------------------------------------------------------ */
/* Enabled state + cache                                               */
/* ------------------------------------------------------------------ */

export function loadEnabledRepos(repos: CsRepo[] = allRepos()): Record<string, boolean> {
  const defaults = Object.fromEntries(repos.map((r) => [r.id, r.defaultEnabled]));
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
  repos: CsRepo[],
  enabled: Record<string, boolean>,
  onResult: (r: RepoResult) => void,
  force = false
): Promise<RepoResult[]> {
  const targets = repos.filter((r) => enabled[r.id]);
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
