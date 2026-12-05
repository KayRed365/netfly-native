import { useState } from "react";
import { nativeBridge } from "../lib/native-bridge";

interface Props {
  source: string;
  externalAudio?: string;
}

export function NativePlayer({ source, externalAudio }: Props) {
  const [status, setStatus] = useState("Prêt");

  const openNative = async () => {
    setStatus("Ouverture du lecteur natif…");
    try {
      await nativeBridge.playWithMpv(source, externalAudio);
      setStatus("Lecture lancée dans mpv");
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
      <div className="player-actions">
        <button onClick={openNative}>Lire nativement</button>
        <small>{status}</small>
      </div>
    </section>
  );
}
