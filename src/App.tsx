import { useEffect, useState } from "react";
import { NativePlayer } from "./components/NativePlayer";
import { UpdatePrompt } from "./components/UpdatePrompt";
import { nativeBridge, type PluginDescriptor } from "./lib/native-bridge";

const DEFAULT_REPO = "https://raw.githubusercontent.com/recloudstream/cloudstream-extensions/master/repo.json";

export default function App() {
  const [platform, setPlatform] = useState("web");
  const [repoUrl, setRepoUrl] = useState(DEFAULT_REPO);
  const [plugins, setPlugins] = useState<PluginDescriptor[]>([]);
  const [message, setMessage] = useState("Le dépôt natif est prêt à être initialisé.");
  const [source, setSource] = useState("https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8");

  useEffect(() => {
    nativeBridge.platform().then(setPlatform).catch(() => setPlatform("browser-preview"));
  }, []);

  const refresh = async () => {
    setMessage("Lecture de repo.json et plugins.json…");
    try {
      const result = await nativeBridge.listPlugins(repoUrl);
      setPlugins(result);
      setMessage(`${result.length} plugins FR/EN compatibles trouvés.`);
    } catch (error) {
      setMessage(`Erreur RepoManager : ${String(error)}`);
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

      <NativePlayer source={source} />

      <section className="grid">
        <article>
          <h2>Source de lecture</h2>
          <input value={source} onChange={(event) => setSource(event.target.value)} />
          <p>HLS, MP4, magnet ou fichier pris en charge par le moteur natif.</p>
        </article>
        <article>
          <h2>CloudStream RepoManager</h2>
          <input value={repoUrl} onChange={(event) => setRepoUrl(event.target.value)} />
          <button onClick={refresh}>Charger le dépôt</button>
          <p>{message}</p>
        </article>
      </section>

      <section className="plugins">
        {plugins.slice(0, 12).map((plugin) => (
          <article key={`${plugin.repository}:${plugin.name}`}>
            <strong>{plugin.name}</strong>
            <span>{plugin.language || "?"} · {plugin.types.join(", ")}</span>
            <button onClick={() => nativeBridge.installPlugin(plugin).then(() => setMessage(`${plugin.name} installé`))}>
              Installer
            </button>
          </article>
        ))}
      </section>
    </main>
  );
}
