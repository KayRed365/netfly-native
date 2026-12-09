import { useEffect, useMemo, useRef, useState } from "react";
import { ExtensionsManager } from "./components/ExtensionsManager";
import { NativePlayer } from "./components/NativePlayer";
import { PluginSearch } from "./components/PluginSearch";
import { UpdatePrompt } from "./components/UpdatePrompt";
import {
  nativeBridge,
  type InstallProgress,
  type ParallelSearchPlugin,
  type PluginDescriptor
} from "./lib/native-bridge";
import {
  allRepos,
  loadCustomRepos,
  loadEnabledRepos,
  priorityRank,
  saveEnabledRepos,
  sortPlugins,
  type CsRepo
} from "./lib/repos";

export default function App() {
  const [platform, setPlatform] = useState("web");
  const [custom, setCustom] = useState<CsRepo[]>(() => loadCustomRepos());
  const repos = useMemo(() => allRepos(custom), [custom]);
  const [enabled, setEnabled] = useState<Record<string, boolean>>(() => loadEnabledRepos());
  // Plugins already on disk (manifest-backed), keyed by name.
  const [installed, setInstalled] = useState<Record<string, PluginDescriptor>>({});
  const [progress, setProgress] = useState<InstallProgress | null>(null);
  const [busyRepos, setBusyRepos] = useState<Record<string, boolean>>({});
  const [message, setMessage] = useState("Active un dépôt : ses plugins se téléchargent tout seuls.");
  const [source, setSource] = useState("https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8");
  const didInitialInstall = useRef(false);

  useEffect(() => {
    nativeBridge.platform().then(setPlatform).catch(() => setPlatform("browser-preview"));
  }, []);

  // Live background-install progress ("Téléchargement des plugins : 4/12…").
  useEffect(() => {
    const unlisten = nativeBridge.onInstallProgress((p) => {
      setProgress(p);
      if (p.done >= p.total && p.total > 0) {
        // Install batch for one repo finished: refresh the on-disk list.
        nativeBridge.installedPlugins().then(indexByName).then(setInstalled).catch(() => undefined);
        setTimeout(() => setProgress((cur) => (cur && cur.done >= cur.total ? null : cur)), 1500);
      }
    });
    return () => {
      unlisten.then((fn) => fn()).catch(() => undefined);
    };
  }, []);

  // Load what's already installed, then auto-install any enabled repo that has
  // nothing on disk yet (first run, or a repo enabled while offline before).
  useEffect(() => {
    let cancelled = false;
    nativeBridge
      .installedPlugins()
      .then((list) => {
        if (cancelled) return;
        setInstalled(indexByName(list));
        if (!didInitialInstall.current) {
          didInitialInstall.current = true;
          if (list.length === 0) void installEnabledRepos();
        }
      })
      .catch(() => {
        // Not running inside the native shell (browser preview): nothing to install.
        setMessage("Aperçu navigateur : l'installation des plugins ne s'exécute que dans l'app native.");
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function indexByName(list: PluginDescriptor[]): Record<string, PluginDescriptor> {
    return Object.fromEntries(list.map((p) => [p.name, p]));
  }

  async function installRepo(repo: CsRepo) {
    setBusyRepos((b) => ({ ...b, [repo.id]: true }));
    setMessage(`Téléchargement des plugins de ${repo.name}…`);
    try {
      await nativeBridge.installAll(repo.url);
      const list = await nativeBridge.installedPlugins();
      setInstalled(indexByName(list));
      setMessage(`${repo.name} : plugins prêts.`);
    } catch (e) {
      setMessage(`Échec sur ${repo.name} : ${String(e)}`);
    } finally {
      setBusyRepos((b) => ({ ...b, [repo.id]: false }));
    }
  }

  async function installEnabledRepos() {
    const active = repos.filter((r) => enabled[r.id]);
    for (const repo of active) {
      // Sequential across repos keeps the progress banner readable; downloads
      // within a repo are already concurrent on the Rust side.
      // eslint-disable-next-line no-await-in-loop
      await installRepo(repo);
    }
  }

  const toggleRepo = (id: string) => {
    const nowOn = !enabled[id];
    const next = { ...enabled, [id]: nowOn };
    setEnabled(next);
    saveEnabledRepos(next);
    const repo = repos.find((r) => r.id === id);
    if (repo && nowOn) void installRepo(repo); // enabling pulls everything in the background
  };

  const onCustomChange = (next: CsRepo[]) => {
    const added = next.find((r) => !custom.some((c) => c.id === r.id));
    setCustom(next);
    setEnabled(loadEnabledRepos(allRepos(next)));
    if (added) void installRepo(added); // a newly added repo installs immediately
  };

  // Every installed plugin is searchable: the JVM bridge loads it from disk.
  const installedForSearch: ParallelSearchPlugin[] = useMemo(
    () =>
      Object.values(installed)
        .filter((p) => !!p.installedPath)
        .map((p) => ({ pluginPath: p.installedPath as string, name: p.name })),
    [installed]
  );

  const installedList = useMemo(
    () => sortPlugins(Object.values(installed)),
    [installed]
  );

  const playSource = (url: string) => {
    if (url.startsWith("magnet:")) {
      nativeBridge
        .addTorrent(url)
        .then((t) => setMessage(`Torrent ajouté : ${t.name ?? t.id}`))
        .catch((e) => setMessage(`Échec torrent : ${String(e)}`));
      return;
    }
    setSource(url);
  };

  const showProgress = progress && progress.total > 0 && progress.done < progress.total;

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
        <ExtensionsManager
          repos={repos}
          enabled={enabled}
          installedCount={installedList.length}
          busyRepos={busyRepos}
          onToggle={toggleRepo}
          onCustomChange={onCustomChange}
        />
        {showProgress && (
          <div className="install-progress" role="status">
            <span className="install-progress__bar">
              <span
                className="install-progress__fill"
                style={{ width: `${Math.round((progress!.done / progress!.total) * 100)}%` }}
              />
            </span>
            <span className="install-progress__label">
              Téléchargement des plugins : {progress!.done}/{progress!.total}
              {progress!.name ? ` · ${progress!.name}` : ""}
            </span>
          </div>
        )}
        <p className="message">{message}</p>
      </section>

      <section>
        <h2>Plugins prêts ({installedList.length})</h2>
        <ul className="plugin-list">
          {installedList.map((plugin) => (
            <li key={plugin.name}>
              <div>
                <strong>{plugin.name}</strong>
                {priorityRank(plugin.name) < 6 && <span className="badge">prioritaire</span>}
                <span className="meta">
                  {(plugin.language || "??").toUpperCase()} · {plugin.types.join(", ")}
                </span>
              </div>
              <span className="badge badge--ready">Prêt</span>
            </li>
          ))}
          {installedList.length === 0 && (
            <li className="plugin-list__empty">
              Aucun plugin pour l'instant. Active un dépôt, le téléchargement démarre tout seul.
            </li>
          )}
        </ul>
      </section>

      <section>
        <h2>Recherche dans les plugins ({installedForSearch.length})</h2>
        <p className="hint">
          Tous les plugins installés sont interrogés en parallèle (5 s maximum chacun). Les résultats
          s'affichent dès qu'un plugin répond, triés 4K, 1080p, 720p puis SD, avec le badge de langue.
        </p>
        {installedForSearch.length === 0 ? (
          <p className="message">Active un dépôt pour installer des plugins, puis lance une recherche.</p>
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
