import { useEffect, useMemo, useState } from "react";
import { NativePlayer } from "./components/NativePlayer";
import { PluginSearch } from "./components/PluginSearch";
import { UpdatePrompt } from "./components/UpdatePrompt";
import {
  nativeBridge,
  type ParallelSearchPlugin,
  type PluginDescriptor
} from "./lib/native-bridge";
import {
  CLOUDSTREAM_REPOS,
  loadAllRepos,
  loadEnabledRepos,
  priorityRank,
  saveEnabledRepos,
  sortPlugins,
  type RepoResult
} from "./lib/repos";

export default function App() {
  const [platform, setPlatform] = useState("web");
  const [enabled, setEnabled] = useState<Record<string, boolean>>(() => loadEnabledRepos());
  const [results, setResults] = useState<RepoResult[]>([]);
  const [installed, setInstalled] = useState<Record<string, PluginDescriptor>>({});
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

  const install = async (plugin: PluginDescriptor) => {
    setMessage(`Installation de ${plugin.name}…`);
    try {
      const done = await nativeBridge.installPlugin(plugin);
      setInstalled((prev) => ({ ...prev, [`${plugin.repository}|${plugin.name}`]: done }));
      setMessage(`${plugin.name} installé.`);
    } catch (error) {
      setMessage(`Échec de l'installation : ${String(error)}`);
    }
  };

  // Only plugins that have a real local .cs3 path can be executed by the JVM bridge.
  const installedForSearch: ParallelSearchPlugin[] = useMemo(
    () =>
      Object.values(installed)
        .filter((p) => !!p.installedPath)
        .map((p) => ({ pluginPath: p.installedPath as string, name: p.name })),
    [installed]
  );

  const playSource = (url: string) => {
    // Direct HLS/MP4 plays in the embedded player; magnets go through the torrent engine.
    if (url.startsWith("magnet:")) {
      nativeBridge
        .addTorrent(url)
        .then((t) => setMessage(`Torrent ajouté : ${t.name ?? t.id}`))
        .catch((e) => setMessage(`Échec torrent : ${String(e)}`));
      return;
    }
    setSource(url);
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
          {plugins.map((plugin) => {
            const isInstalled = !!installed[`${plugin.repository}|${plugin.name}`];
            return (
              <li key={`${plugin.repository}-${plugin.name}`}>
                <div>
                  <strong>{plugin.name}</strong>
                  {priorityRank(plugin.name) < 6 && <span className="badge">prioritaire</span>}
                  <span className="meta">
                    {(plugin.language || "??").toUpperCase()} · {plugin.types.join(", ")}
                  </span>
                </div>
                <button onClick={() => install(plugin)} disabled={isInstalled}>
                  {isInstalled ? "Installé" : "Installer"}
                </button>
              </li>
            );
          })}
        </ul>
      </section>

      <section>
        <h2>Recherche dans les plugins installés ({installedForSearch.length})</h2>
        <p className="hint">
          Tous les plugins installés sont interrogés en parallèle (5 s maximum chacun). Les résultats
          s'affichent dès qu'un plugin répond, triés 4K, 1080p, 720p puis SD, avec le badge de langue.
        </p>
        {installedForSearch.length === 0 ? (
          <p className="message">Installe au moins un plugin pour lancer une recherche.</p>
        ) : (
          <PluginSearch
            installedPlugins={installedForSearch}
            onSelectSource={(item) => playSource(item.url)}
          />
        )}
      </section>

      <NativePlayer source={source} />
    </main>
  );
}
