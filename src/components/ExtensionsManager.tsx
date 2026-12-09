/**
 * ExtensionsManager — CloudStream repository management, like the Extensions
 * screen of the CloudStream app: list the installed repositories, add one by
 * URL, remove a user-added one. Built-in repositories can be toggled off but
 * never deleted, so the app always keeps a working default set.
 *
 * Enabling a repository (or adding one) downloads every plugin it lists in the
 * background: there is no per-plugin "Install" button anywhere. A repository
 * being downloaded shows a spinner; once done its plugins appear as "Prêt".
 */
import { useState } from "react";
import {
  addCustomRepo,
  removeCustomRepo,
  RepoError,
  type CsRepo
} from "../lib/repos";

interface ExtensionsManagerProps {
  repos: CsRepo[];
  enabled: Record<string, boolean>;
  /** How many plugins are currently on disk, all repositories combined. */
  installedCount: number;
  /** Repositories whose background download is still running. */
  busyRepos: Record<string, boolean>;
  onToggle: (id: string) => void;
  onCustomChange: (next: CsRepo[]) => void;
}

export function ExtensionsManager({
  repos,
  enabled,
  installedCount,
  busyRepos,
  onToggle,
  onCustomChange
}: ExtensionsManagerProps) {
  const [adding, setAdding] = useState(false);
  const [url, setUrl] = useState("");
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);

  const submit = () => {
    try {
      const next = addCustomRepo(url, name);
      onCustomChange(next);
      setUrl("");
      setName("");
      setError(null);
      setAdding(false);
    } catch (e) {
      setError(e instanceof RepoError ? e.message : String(e));
    }
  };

  const remove = (repo: CsRepo) => {
    onCustomChange(removeCustomRepo(repo.id));
  };

  return (
    <div className="ext">
      <div className="ext__head">
        <h2>Extensions</h2>
        <button className="ext__add" onClick={() => setAdding((v) => !v)}>
          {adding ? "Annuler" : "+ Ajouter un dépôt"}
        </button>
      </div>

      <p className="ext__hint">
        Activer un dépôt télécharge automatiquement tous ses plugins en arrière-plan.
        {installedCount > 0 ? ` ${installedCount} plugins prêts hors ligne.` : ""}
      </p>

      {adding && (
        <div className="ext__form">
          <input
            type="url"
            placeholder="https://raw.githubusercontent.com/…/repo.json"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") submit();
            }}
          />
          <input
            type="text"
            placeholder="Nom (facultatif)"
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") submit();
            }}
          />
          <button onClick={submit}>Ajouter</button>
          {error && <p className="ext__error">{error}</p>}
        </div>
      )}

      <ul className="ext__list">
        {repos.map((repo) => {
          const busy = !!busyRepos[repo.id];
          return (
            <li key={repo.id} className="ext__row">
              <label className="ext__main">
                <input
                  type="checkbox"
                  checked={!!enabled[repo.id]}
                  onChange={() => onToggle(repo.id)}
                />
                <span className="ext__text">
                  <span className="ext__name">
                    {repo.name}
                    {repo.custom && <span className="ext__tag">perso</span>}
                  </span>
                  <span className="ext__url" title={repo.url}>
                    {repo.url}
                  </span>
                </span>
              </label>

              <span className="ext__state">
                {busy ? (
                  <span className="ext__busy">
                    <span className="plugin-search__spinner" aria-hidden="true" />
                    téléchargement…
                  </span>
                ) : enabled[repo.id] ? (
                  <span className="ext__ready">Prêt</span>
                ) : (
                  "désactivé"
                )}
              </span>

              {repo.custom ? (
                <button
                  className="ext__del"
                  onClick={() => remove(repo)}
                  aria-label={`Supprimer ${repo.name}`}
                  title="Supprimer ce dépôt"
                >
                  {/* Trash icon, drawn inline so no icon font is needed. */}
                  <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
                    <path
                      d="M4 7h16M10 11v6M14 11v6M5 7l1 13a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-13M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.8"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  </svg>
                </button>
              ) : (
                <span className="ext__builtin" title="Dépôt fourni avec Netfly">
                  intégré
                </span>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
