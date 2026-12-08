/**
 * ExtensionsManager — CloudStream repository management, like the Extensions
 * screen of the CloudStream app: list the installed repositories, add one by
 * URL, remove a user-added one. Built-in repositories can be toggled off but
 * never deleted, so the app always keeps a working default set.
 */
import { useState } from "react";
import {
  addCustomRepo,
  removeCustomRepo,
  RepoError,
  type CsRepo,
  type RepoResult
} from "../lib/repos";

interface ExtensionsManagerProps {
  repos: CsRepo[];
  enabled: Record<string, boolean>;
  results: RepoResult[];
  busy: boolean;
  onToggle: (id: string) => void;
  onCustomChange: (next: CsRepo[]) => void;
}

export function ExtensionsManager({
  repos,
  enabled,
  results,
  busy,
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

  const stateLabel = (repo: CsRepo) => {
    if (!enabled[repo.id]) return "désactivé";
    const res = results.find((r) => r.repo.id === repo.id);
    if (res?.error) return "erreur";
    if (res) return `${res.plugins.length} plugins${res.cached ? " (cache)" : ""}`;
    return busy ? "…" : "—";
  };

  return (
    <div className="ext">
      <div className="ext__head">
        <h2>Extensions</h2>
        <button className="ext__add" onClick={() => setAdding((v) => !v)}>
          {adding ? "Annuler" : "+ Ajouter un dépôt"}
        </button>
      </div>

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
        {repos.map((repo) => (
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
            <span className="ext__state">{stateLabel(repo)}</span>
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
        ))}
      </ul>
    </div>
  );
}
