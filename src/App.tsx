import { useEffect, useMemo, useState } from "react";
import { NativePlayer } from "./components/NativePlayer";
import { UpdatePrompt } from "./components/UpdatePrompt";
import { nativeBridge, type PluginDescriptor } from "./lib/native-bridge";
import {
  CLOUDSTREAM_REPOS,
  loadAllRepos,
  loadEnabledRepos,
  priorityRank,
  saveEnabledRepos,
  sortPlugins,
  type RepoResult
} from "./lib/repos";
import { groupByTier, sortSources, type RawSource } from "./lib/source-sort";

export default function App() {
  const [platform, setPlatform] = useState("web");
  const [enabled, setEnabled] = useState<Record<string, boolean>>(() => loadEnabledRepos());
  const [results, setResults] = useState<RepoResult[]>([]);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("Active un ou plusieurs dépôts, puis lance la recherche de plugins.");
  const [source, setSource] = useState("https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8");

  useEffect(() => {
    nativeBridge.platform().then(setPlatform).catch(() => setPlatform("browser-preview"));
  }, []);

  const toggleRepo = (id: string) => {
    const next = { ...enabled, [id]: !enabled[id] };
    setEnabled(next);
    saveEnabledRepos(next);
  };

  // Streams each repository as soon as it answers instead of waiting for the
  // slowest one, which is what makes the list feel instant.
  const refresh = async (force = false) => {
    setBusy(true);
    setResults([]);
    const active = CLOUDSTREAM_REPOS.filter((r) => enabled[r.id]).length;
    if (active === 0) {
      setMessage("Aucun dépôt activé.");
      setBusy(false);
      return;
    }
    setMessage(`Interrogation de ${active} dépôts en parallèle…`);
    const all = await loadAllRepos(
      enabled,
      (r) => setResults((prev) => [...prev, r]),
      force
    );
    const total = all.reduce((n, r) => n + r.plugins.length, 0);
    const failed = all.filter((r) => r.error).length;
    setMessage(
      failed === 0
        ? `${total} plugins trouvés sur ${all.length} dépôts.`
        : `${total} plugins trouvés. ${failed} dépôt(s) injoignable(s) ou hors délai.`
    );
    setBusy(false);
  };

  const plugins = useMemo(() => {
    const flat = results.flatMap((r) => r.plugins);
    const seen = new Set<string>();
    const unique = flat.filter((p) => {
      const key = `${p.name}|${p.url}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    return sortPlugins(unique);
  }, [results]);

  // Demo of the shared sorter: the same function the Sources menu uses.
  const demoSources: RawSource[] = useMemo(
    () => [
      { host: "TorraStream", url: "magnet:?xt=urn:btih:demo", quality: 2160, lang: "vf" },
      { host: "SenpaiStream", url: "https://example.org/s.m3u8", quality: 1080, lang: "vostfr" },
      { host: "Uqload", url: "https://example.org/u.mp4", quality: 720, lang: "french" },
      { host: "Vidzy", url: "https://example.org/v.m3u8", quality: 480, lang: "vo" }
    ],
    []
  );
  const tiers = useMemo(() => groupByTier(sortSources(demoSources)), [demoSources]);

  const install = async (plugin: PluginDescriptor) => {
    setMessage(`Installation de ${plugin.name}…`);
    try {
      await nativeBridge.installPlugin(plugin);
      setMessage(`${plugin.name} installé.`);
    } catch (error) {
      setMessage(`Échec de l'installation : ${String(error)}`);
    }
  };

  return (
    <main>
      <UpdatePrompt />

      <header>
        <div>
          <p className="eyebrow">NETFLY</p>
          <h1>Native Runtime</h1>
        </div>
        <span className="platform">{platform}</span>
      </header>

      <section>
        <h2>Dépôts CloudStream</h2>
        <p className="hint">
          Chaque dépôt est interrogé en parallèle avec un délai maximal de 8 secondes et un cache
          local d'une heure.
        </p>
        <ul className="repo-list">
          {CLOUDSTREAM_REPOS.map((repo) => {
            const res = results.find((r) => r.repo.id === repo.id);
            return (
              <li key={repo.id} className="repo-row">
                <label>
                  <input
                    type="checkbox"
                    checked={!!enabled[repo.id]}
                    onChange={() => toggleRepo(repo.id)}
                  />
                  <span className="repo-name">{repo.name}</span>
                  <span className="repo-note">{repo.note}</span>
                </label>
                <span className="repo-state">
                  {!enabled[repo.id]
                    ? "désactivé"
                    : res?.error
                      ? "erreur"
                      : res
                        ? `${res.plugins.length} plugins${res.cached ? " (cache)" : ""}`
                        : busy
                          ? "…"
                          : "—"}
                </span>
              </li>
            );
          })}
        </ul>
        <div className="actions">
          <button onClick={() => refresh(false)} disabled={busy}>
            {busy ? "Recherche…" : "Charger les plugins"}
          </button>
          <button onClick={() => refresh(true)} disabled={busy}>
            Ignorer le cache
          </button>
        </div>
        <p className="message">{message}</p>
      </section>

      <section>
        <h2>Plugins ({plugins.length})</h2>
        <ul className="plugin-list">
          {plugins.map((plugin) => (
            <li key={`${plugin.repository}-${plugin.name}`}>
              <div>
                <strong>{plugin.name}</strong>
                {priorityRank(plugin.name) < 6 && <span className="badge">prioritaire</span>}
                <span className="meta">
                  {(plugin.language || "??").toUpperCase()} · {plugin.types.join(", ")}
                </span>
              </div>
              <button onClick={() => install(plugin)}>Installer</button>
            </li>
          ))}
        </ul>
      </section>

      <section>
        <h2>Tri des sources</h2>
        <p className="hint">
          Ordre appliqué au menu Sources : 4K, puis 1080p, 720p et SD, avec un badge de langue.
        </p>
        {tiers.map((group) => (
          <div key={group.tier} className="tier">
            <h3>{group.tier}</h3>
            <ul>
              {group.items.map((item) => (
                <li key={item.host}>{item.label}</li>
              ))}
            </ul>
          </div>
        ))}
      </section>

      <NativePlayer source={source} onSourceChange={setSource} />
    </main>
  );
}
