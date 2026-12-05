import { useEffect, useState } from "react";
import { applyUpdate, checkForUpdate, type AvailableUpdate } from "../lib/updater";

type Phase = "idle" | "available" | "installing" | "failed";

/**
 * Startup update check.
 *
 * Mounted once by App. Stays invisible when there is nothing to install, so
 * a failed check (offline, no release published yet) costs the user nothing.
 */
export function UpdatePrompt() {
  const [update, setUpdate] = useState<AvailableUpdate | null>(null);
  const [phase, setPhase] = useState<Phase>("idle");
  const [percent, setPercent] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    checkForUpdate().then((found) => {
      if (cancelled || !found) return;
      setUpdate(found);
      setPhase("available");
    });
    return () => {
      cancelled = true;
    };
  }, []);

  if (!update || phase === "idle") return null;

  const install = async () => {
    setPhase("installing");
    setError(null);
    try {
      await applyUpdate(update, setPercent);
    } catch (cause) {
      setPhase("failed");
      setError(String(cause));
    }
  };

  return (
    <div className="update-backdrop" role="dialog" aria-modal="true">
      <div className="update-card">
        <p className="update-eyebrow">MISE À JOUR</p>
        <h2>Une nouvelle version de Netfly est disponible.</h2>
        <p className="update-versions">
          {update.currentVersion} → <strong>{update.version}</strong>
        </p>

        {update.notes ? <p className="update-notes">{update.notes}</p> : null}

        {phase === "installing" ? (
          <>
            <div className="update-bar">
              <span style={{ width: percent === null ? "100%" : `${percent}%` }} />
            </div>
            <p className="update-status">
              {update.kind === "android"
                ? "Ouverture de l'installateur Android…"
                : percent === null
                  ? "Téléchargement…"
                  : `Téléchargement ${percent}%`}
            </p>
          </>
        ) : null}

        {phase === "failed" ? <p className="update-error">{error}</p> : null}

        <div className="update-actions">
          <button
            className="update-ghost"
            onClick={() => setPhase("idle")}
            disabled={phase === "installing"}
          >
            Plus tard
          </button>
          <button className="update-primary" onClick={install} disabled={phase === "installing"}>
            {phase === "failed" ? "Réessayer" : "Mettre à jour maintenant"}
          </button>
        </div>

        {update.kind === "android" ? (
          <p className="update-hint">
            Android demandera d'autoriser l'installation depuis cette source.
          </p>
        ) : (
          <p className="update-hint">L'application redémarrera automatiquement.</p>
        )}
      </div>
    </div>
  );
}
