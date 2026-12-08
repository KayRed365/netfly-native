import { useEffect, useState } from "react";
import {
  nativePlatform,
  playNative,
  probeAudioTracks,
  type AudioTrackInfo
} from "../lib/native-playback";
import "../styles-audio.css";

interface Props {
  source: string;
  externalAudio?: string;
}

function trackLabel(t: AudioTrackInfo): string {
  const parts = [
    t.language ? t.language.toUpperCase() : `Piste ${t.aid}`,
    t.title ?? null,
    t.codec ?? null,
    t.channels ? `${t.channels} canaux` : null
  ].filter(Boolean);
  return parts.join(" · ") + (t.default ? " (par défaut)" : "");
}

export function NativePlayer({ source, externalAudio }: Props) {
  const [platform, setPlatform] = useState("web");
  const [status, setStatus] = useState("Prêt");
  const [tracks, setTracks] = useState<AudioTrackInfo[]>([]);
  const [probing, setProbing] = useState(false);
  // "embedded:<aid>" | "external"
  const [choice, setChoice] = useState<string>(externalAudio ? "external" : "embedded:1");
  const [externalUrl, setExternalUrl] = useState(externalAudio ?? "");
  const [delayMs, setDelayMs] = useState(0);

  useEffect(() => {
    nativePlatform().then(setPlatform);
  }, []);

  // A different source means a different set of tracks.
  useEffect(() => {
    setTracks([]);
  }, [source]);

  const isAndroid = platform === "android";

  const probe = async () => {
    setProbing(true);
    setStatus("Analyse des pistes audio…");
    try {
      const found = await probeAudioTracks(source);
      setTracks(found);
      if (found.length > 0 && choice !== "external") {
        const def = found.find((t) => t.default) ?? found[0];
        setChoice(`embedded:${def.aid}`);
      }
      setStatus(
        found.length === 0
          ? "Aucune piste audio détectée dans ce flux."
          : `${found.length} piste(s) audio détectée(s).`
      );
    } catch (error) {
      setStatus(`Analyse impossible : ${String(error)}`);
    } finally {
      setProbing(false);
    }
  };

  const play = async () => {
    const useExternal = choice === "external" && externalUrl.trim().length > 0;
    setStatus("Ouverture du lecteur natif…");
    try {
      await playNative({
        url: source,
        audioUrl: useExternal ? externalUrl.trim() : undefined,
        audioDelayMs: delayMs,
        audioTrack: !useExternal && choice.startsWith("embedded:") ? Number(choice.slice(9)) : undefined,
        embeddedAudioCount: tracks.length > 0 ? tracks.length : undefined
      });
      setStatus(
        useExternal
          ? `Lecture lancée avec la piste externe (décalage ${(delayMs / 1000).toFixed(1)} s)`
          : "Lecture lancée avec la piste d'origine"
      );
    } catch (error) {
      setStatus(`Lecteur natif indisponible : ${String(error)}`);
    }
  };

  return (
    <section className="player-card">
      <div className="player-placeholder">
        <span>NETFLY NATIVE</span>
        <strong>mpv sur Windows · ExoPlayer sur Android</strong>
      </div>

      <div className="audio-mixer">
        <div className="audio-mixer__head">
          <h3>Audio</h3>
          {!isAndroid && (
            <button onClick={probe} disabled={probing}>
              {probing ? "Analyse…" : "Analyser les pistes"}
            </button>
          )}
        </div>

        {isAndroid && (
          <p className="audio-mixer__note">
            Sur Android, l'inventaire des pistes intégrées n'est pas encore disponible. La piste externe
            est bien superposée à la vidéo par ExoPlayer.
          </p>
        )}

        <ul className="audio-mixer__list">
          {tracks.map((t) => (
            <li key={t.aid}>
              <label>
                <input
                  type="radio"
                  name="audio-choice"
                  checked={choice === `embedded:${t.aid}`}
                  onChange={() => setChoice(`embedded:${t.aid}`)}
                />
                <span>{trackLabel(t)}</span>
              </label>
            </li>
          ))}
          <li>
            <label>
              <input
                type="radio"
                name="audio-choice"
                checked={choice === "external"}
                onChange={() => setChoice("external")}
              />
              <span>Ajouter une piste externe</span>
            </label>
          </li>
        </ul>

        {choice === "external" && (
          <div className="audio-mixer__external">
            <input
              type="text"
              value={externalUrl}
              onChange={(e) => setExternalUrl(e.target.value)}
              placeholder="URL du flux audio ou chemin complet du fichier (C:\\...)"
              spellCheck={false}
            />
            <label className="audio-mixer__delay">
              <span>Synchro : {delayMs > 0 ? "+" : ""}{(delayMs / 1000).toFixed(1)} s</span>
              <input
                type="range"
                min={-30000}
                max={30000}
                step={100}
                value={delayMs}
                onChange={(e) => setDelayMs(Number(e.target.value))}
              />
            </label>
          </div>
        )}
      </div>

      <div className="player-actions">
        <button onClick={play}>Lire nativement</button>
        <small>{status}</small>
      </div>
    </section>
  );
}
