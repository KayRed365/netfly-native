export type QualityTier = "4K" | "1080p" | "720p" | "SD" | "?";
export type LangBadge = "VF" | "VOSTFR" | "VO" | "Multi" | "?";

export interface RawSource {
  host: string;
  url: string;
  quality?: string | number | null;
  lang?: string | null;
  name?: string | null;
}

export interface SourceMeta {
  tier: QualityTier;
  badge: LangBadge;
  label: string;
}

export interface SortedSource extends RawSource, SourceMeta {}

const TIER_ORDER: QualityTier[] = ["4K", "1080p", "720p", "SD", "?"];

export function qualityTier(q: RawSource["quality"], hint = ""): QualityTier {
  const text = `${q ?? ""} ${hint}`.toLowerCase();
  const n = typeof q === "number" ? q : parseInt(String(q ?? "").replace(/[^0-9]/g, ""), 10);
  if (/2160|4k|uhd/.test(text) || n >= 2000) return "4K";
  if (/1080|fhd|full ?hd/.test(text) || (n >= 1000 && n < 2000)) return "1080p";
  if (/720|\bhd\b/.test(text) || (n >= 700 && n < 1000)) return "720p";
  if (/480|360|240|\bsd\b/.test(text) || (n > 0 && n < 700)) return "SD";
  return "?";
}

export function langBadge(lang: RawSource["lang"], hint = ""): LangBadge {
  const t = `${lang ?? ""} ${hint}`.toLowerCase();
  const vf = /\bvf\b|french|français|francais|\bfr\b|truefrench|vff|vfq/.test(t);
  const vostfr = /vostfr|sub ?fr|st ?fr/.test(t);
  const multi = /multi|dual/.test(t);
  if (multi || (vf && vostfr)) return "Multi";
  if (vostfr) return "VOSTFR";
  if (vf) return "VF";
  if (/\bvo\b|english|\ben\b|original/.test(t)) return "VO";
  return "?";
}

/**
 * Sorts best quality first, then VF > VOSTFR > Multi > VO, and builds labels like `[1080p] VF · Uqload`.
 * Generic: any extra fields on the input objects (plugin, poster, ...) are preserved in the output type.
 */
export function sortSources<T extends RawSource>(sources: T[]): Array<T & SourceMeta> {
  const langOrder: LangBadge[] = ["VF", "VOSTFR", "Multi", "VO", "?"];
  return sources
    .map((s) => {
      const hint = `${s.name ?? ""} ${s.url}`;
      const tier = qualityTier(s.quality, hint);
      const badge = langBadge(s.lang, hint);
      return { ...s, tier, badge, label: `[${tier}] ${badge} · ${s.host}` } as T & SourceMeta;
    })
    .sort(
      (a, b) =>
        TIER_ORDER.indexOf(a.tier) - TIER_ORDER.indexOf(b.tier) ||
        langOrder.indexOf(a.badge) - langOrder.indexOf(b.badge) ||
        a.host.localeCompare(b.host)
    );
}

export function groupByTier<T extends SourceMeta>(sources: T[]): Array<{ tier: QualityTier; items: T[] }> {
  return TIER_ORDER.map((tier) => ({ tier, items: sources.filter((s) => s.tier === tier) })).filter((g) => g.items.length);
}
