/**
 * PluginSearch — real-time parallel search across installed CloudStream plugins.
 *
 * Uses jvm_search_plugins (Tauri command) + the cloudstream-search-result event
 * emitted by ParallelPluginSearch.java.  Results stream in as each plugin
 * responds; they are sorted by quality tier (4K > 1080p > 720p > SD) and
 * displayed with language badges (VF / VOSTFR / VO / Multi).
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { nativeBridge, type ParallelSearchPlugin } from "../lib/native-bridge";
import { groupByTier, sortSources, type SortedSource } from "../lib/source-sort";

/** Minimal shape returned by the JVM bridge for each search result. */
interface RawPluginResult {
  name?: string;
  url?: string;
  type?: string;
  quality?: string | number;
  lang?: string;
  poster?: string;
  description?: string;
}

interface PluginResult extends SortedSource {
  plugin: string;
  name: string;
  poster?: string;
}

interface SearchState {
  busy: boolean;
  query: string;
  items: PluginResult[];
  errors: { plugin: string; message: string }[];
}

/** Convert a raw bridge result into a typed, sorted PluginResult. */
function toPluginResult(raw: RawPluginResult, plugin: string): PluginResult | null {
  if (!raw.url) return null;
  const sorted = sortSources([{
    host: plugin,
    url: raw.url,
    quality: raw.quality ?? null,
    lang: raw.lang ?? null,
    name: raw.name ?? null,
  }]);
  if (!sorted.length) return null;
  return { ...sorted[0], plugin, name: raw.name ?? raw.url };
}

const SEARCH_DEBOUNCE_MS = 400;

/**
 * Returns the installed plugins that have a valid local path, so the bridge
 * can execute them.  For now we use the repos state surfaced from App.tsx via
 * props; in a full integration this would come from an installedPlugins store.
 */
interface PluginSearchProps {
  installedPlugins: ParallelSearchPlugin[];
  onSelectSource?: (source: PluginResult) => void;
}

export function PluginSearch({ installedPlugins, onSelectSource }: PluginSearchProps) {
  const [state, setState] = useState<SearchState>({
    busy: false,
    query: "",
    items: [],
    errors: [],
  });
  const abortRef = useRef<(() => void) | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const runSearch = useCallback(
    async (query: string) => {
      if (!query.trim() || installedPlugins.length === 0) {
        setState((s) => ({ ...s, busy: false, items: [], errors: [] }));
        return;
      }
      // Cancel any in-flight search.
      abortRef.current?.();

      setState({ busy: true, query, items: [], errors: [] });

      const accumulated: PluginResult[] = [];
      let unlistenFn: (() => void) | null = null;

      const { promise, cancel } = (() => {
        let cancelFn = () => { unlistenFn?.(); };
        const p = nativeBridge.searchPlugins(installedPlugins, query, {
          onPartial(event) {
            const pluginName = event.plugin ?? "?";
            const raw = (event.results ?? []) as RawPluginResult[];
            const added = raw
              .map((r) => toPluginResult(r, pluginName))
              .filter((r): r is PluginResult => r !== null);
            if (added.length) {
              accumulated.push(...added);
              setState((s) => ({ ...s, items: [...accumulated] }));
            }
          },
        });
        return { promise: p, cancel: cancelFn };
      })();

      abortRef.current = cancel;

      try {
        await promise;
      } catch (err) {
        setState((s) => ({
          ...s,
          errors: [...s.errors, { plugin: "bridge", message: String(err) }],
        }));
      } finally {
        setState((s) => ({ ...s, busy: false }));
        abortRef.current = null;
      }
    },
    [installedPlugins]
  );

  const handleInput = (e: React.ChangeEvent<HTMLInputElement>) => {
    const q = e.target.value;
    setState((s) => ({ ...s, query: q }));
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => runSearch(q), SEARCH_DEBOUNCE_MS);
  };

  // Cleanup on unmount.
  useEffect(
    () => () => {
      abortRef.current?.();
      if (timerRef.current) clearTimeout(timerRef.current);
    },
    []
  );

  const tiers = groupByTier(sortSources(state.items));

  return (
    <div className="plugin-search">
      <div className="plugin-search__bar">
        <input
          type="search"
          placeholder="Rechercher un titre dans les plugins…"
          value={state.query}
          onChange={handleInput}
          className="plugin-search__input"
          disabled={state.busy && state.items.length === 0}
        />
        {state.busy && <span className="plugin-search__spinner" aria-label="Recherche en cours" />}
      </div>

      {state.errors.length > 0 && (
        <ul className="plugin-search__errors">
          {state.errors.map((e, i) => (
            <li key={i}>
              <span className="plugin-search__err-plugin">{e.plugin}:</span> {e.message}
            </li>
          ))}
        </ul>
      )}

      {state.items.length > 0 && (
        <div className="plugin-search__results">
          {tiers.map((group) => (
            <div key={group.tier} className="plugin-search__tier">
              <h4 className="plugin-search__tier-label">{group.tier}</h4>
              <ul className="plugin-search__tier-list">
                {group.items.map((item, i) => (
                  <li
                    key={i}
                    className="plugin-search__item"
                    onClick={() => onSelectSource?.(item)}
                    tabIndex={0}
                    role="button"
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") onSelectSource?.(item);
                    }}
                  >
                    <span className="plugin-search__item-label">{item.label}</span>
                    <span className="plugin-search__item-name">{item.name}</span>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
      )}

      {!state.busy && state.query && state.items.length === 0 && (
        <p className="plugin-search__empty">
          Aucun résultat pour « {state.query} » dans les plugins installés.
        </p>
      )}
    </div>
  );
}
