package ai.netfly.bridge;

import com.lagradost.cloudstream3.MainAPI;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Runs loadLinks() on a CloudStream provider and collects the direct streams
 * its extractors emit. CloudStream declares
 * suspend fun loadLinks(data, isCasting, subtitleCallback, callback): Boolean
 * where both callbacks are Kotlin Function1. A dynamic Proxy implementing
 * kotlin.jvm.functions.Function1 captures every object passed to invoke().
 *
 * <p>Every captured link is logged as {@code [extractor] <host> -> <url>} on
 * stderr (stdout is reserved for the JSONL protocol). The distinct hosts are
 * returned in {@code extractorsUsed}: that is the only way to tell from CI
 * whether the extractors bundled in library-jvm actually ran, or whether the
 * provider just handed back an embed page.
 */
public final class LinkExtractor {
    private LinkExtractor() {}

    static Object callbackProxy(ClassLoader loader, List<Object> sink, String tag) throws Exception {
        Class<?> fn1 = Class.forName("kotlin.jvm.functions.Function1", true, loader);
        InvocationHandler handler = (proxy, method, args) -> {
            if ("invoke".equals(method.getName()) && args != null && args.length == 1 && args[0] != null) {
                sink.add(args[0]);
                logCapture(tag, args[0]);
                return kotlin.Unit.INSTANCE;
            }
            return switch (method.getName()) {
                case "toString" -> "NetflyCallback";
                case "hashCode" -> System.identityHashCode(proxy);
                case "equals" -> proxy == args[0];
                default -> null;
            };
        };
        return Proxy.newProxyInstance(loader, new Class<?>[]{fn1}, handler);
    }

    /**
     * One line per source, as it arrives. The emitting class is the extractor
     * CloudStream routed to (UqloadExtractor, VoeExtractor, ...); `source` is
     * the host label that extractor reports.
     */
    private static void logCapture(String tag, Object emitted) {
        try {
            String url = str(emitted, "getUrl");
            String host = firstNonBlank(str(emitted, "getSource"), str(emitted, "getName"));
            String impl = emitted.getClass().getSimpleName();
            System.err.printf("[%s] %s (%s) -> %s%n", tag, host == null ? "?" : host, impl,
                    url == null ? "?" : (url.length() > 160 ? url.substring(0, 160) + "..." : url));
        } catch (Throwable ignored) {
            // logging must never break extraction
        }
    }

    public static Map<String, Object> loadLinks(String cs3Path, String entryClass, String providerName, String dataUrl) {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("stage", "loadLinks");
        out.put("data", dataUrl);
        Map<String, Object> loaded = PluginExecutor.loadPlugin(cs3Path, entryClass);
        if (!Boolean.TRUE.equals(loaded.get("ok"))) return loaded;
        MainAPI target = PluginExecutor.providerNamed(providerName);
        if (target == null) { out.put("ok", false); out.put("error", "no provider registered by load()"); return out; }
        out.put("provider", target.getName());
        out.put("extractorCount", loaded.get("extractorCount"));
        List<Object> links = new CopyOnWriteArrayList<>();
        List<Object> subtitles = new CopyOnWriteArrayList<>();
        try {
            ClassLoader loader = target.getClass().getClassLoader();
            Object subCallback = callbackProxy(loader, subtitles, "subtitle");
            Object linkCallback = callbackProxy(loader, links, "extractor");
            Method m = SuspendCaller.find(target.getClass(), "loadLinks", 4);
            if (m == null) { out.put("ok", false); out.put("error", "provider has no loadLinks(data, isCasting, subCb, cb)"); return out; }
            long t0 = System.currentTimeMillis();
            Object accepted = SuspendCaller.call(target, m, dataUrl, Boolean.FALSE, subCallback, linkCallback);
            out.put("elapsedMs", System.currentTimeMillis() - t0);
            out.put("accepted", accepted);
        } catch (Throwable t) {
            out.put("ok", false);
            out.put("errorType", t.getClass().getName());
            out.put("error", String.valueOf(t.getMessage()));
            for (Throwable x = t; x != null; x = x.getCause()) {
                if (x instanceof NoClassDefFoundError || x instanceof ClassNotFoundException) {
                    out.put("missingClass", String.valueOf(x.getMessage()).replace('/', '.'));
                    break;
                }
            }
            List<Map<String, Object>> partial = describeLinks(links);
            out.put("sources", partial);
            out.put("sourceCount", partial.size());
            out.put("extractorsUsed", distinctHosts(partial));
            return out;
        }
        List<Map<String, Object>> sources = describeLinks(links);
        List<String> hosts = distinctHosts(sources);
        out.put("sources", sources);
        out.put("sourceCount", sources.size());
        out.put("extractorsUsed", hosts);
        out.put("extractorsUsedCount", hosts.size());
        out.put("subtitles", describeSubtitles(subtitles));
        out.put("directCount", sources.stream().filter(s -> !"iframe".equals(s.get("type")) && !"unknown".equals(s.get("type"))).count());
        out.put("ok", !sources.isEmpty());
        if (sources.isEmpty()) out.put("error", "loadLinks() emitted no source");
        return out;
    }

    /**
     * Extracts a direct stream from ANY url (embed/iframe) through the
     * library's extractor registry (ExtractorApiKt.loadExtractor) — the
     * same 295 built-in extractors (Uqload, Dood, Voe, ...) the plugins use
     * internally. This is the `extractUrl` bridge action applied to the
     * non-plugin sources returned by the API (french-stream embeds, ...).
     * No plugin is required: the registry ships inside library-jvm.
     *
     * <p>Règle QA (2026-12, MISSION FINALE) : si le premier extracteur choisi
     * par la bibliothèque échoue, la chaîne familiale essaie TOUS les autres
     * extracteurs dont le domaine couvre l'URL (même famille de domaines),
     * chacun avec deux passes de Referer, et trace chaque tentative
     * {@code [extract-attempt]} — l'iframe n'est un repli que si TOUS ont
     * échoué.
     */
    static Map<String, Object> extractUrl(String url, String referer) {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("stage", "extractUrl");
        out.put("url", url);
        out.put("referer", referer);
        List<Object> links = new CopyOnWriteArrayList<>();
        List<Object> subs = new CopyOnWriteArrayList<>();
        try {
            Class<?> kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt", true, LinkExtractor.class.getClassLoader());
            Method m = null;
            for (Method cand : kt.getDeclaredMethods()) {
                if (!"loadExtractor".equals(cand.getName())) continue;
                if (cand.getParameterTypes().length == 4) { m = cand; break; }
                if (cand.getParameterTypes().length == 3 && m == null) m = cand;
            }
            if (m == null) { out.put("ok", false); out.put("error", "loadExtractor not found in the library"); return out; }
            ClassLoader loader = LinkExtractor.class.getClassLoader();
            Object subCb = callbackProxy(loader, subs, "subtitle");
            Object linkCb = callbackProxy(loader, links, "extractor");
            Object accepted;
            if (m.getParameterTypes().length == 4) accepted = SuspendCaller.call(null, m, url, referer, subCb, linkCb);
            else accepted = SuspendCaller.call(null, m, url, subCb, linkCb);
            out.put("extractorMethod", m.getParameterTypes().length + " params");
            out.put("accepted", String.valueOf(accepted));
            List<Map<String, Object>> sources = describeLinks(links);
            out.put("links", sources);
            out.put("linkCount", sources.size());
            out.put("extractorsUsed", distinctHosts(sources));
            out.put("subtitles", describeSubtitles(subs));
            out.put("directCount", sources.stream().filter(s -> "hls".equals(s.get("type")) || "mp4".equals(s.get("type"))).count());
            out.put("ok", sources.stream().anyMatch(s -> "hls".equals(s.get("type")) || "mp4".equals(s.get("type"))));
            if (!Boolean.TRUE.equals(out.get("ok")) && !out.containsKey("error")) {
                out.put("error", "no extractor matched this URL (kept as embed)");
            }
        } catch (Throwable t) {
            out.put("ok", false);
            out.put("errorType", t.getClass().getName());
            out.put("error", String.valueOf(t.getMessage()));
            for (Throwable x = t; x != null; x = x.getCause()) {
                if (x instanceof NoClassDefFoundError || x instanceof ClassNotFoundException) {
                    out.put("missingClass", String.valueOf(x.getMessage()).replace('/', '.'));
                    break;
                }
            }
        }
        // Chaîne familiale : le premier extracteur choisi par la bibliothèque a
        // échoué (ou n'a rien émis de lisible) -> TOUS les autres candidats du
        // domaine/famille sont essayés avant de conclure à l'iframe.
        if (!Boolean.TRUE.equals(out.get("ok"))) {
            List<Object> familyLinks = new ArrayList<>();
            List<Object> familySubs = new ArrayList<>();
            ExtractorFamily.Outcome fam = ExtractorFamily.run(url, referer, familyLinks, familySubs);
            out.put("familyAttempts", fam.attempts());
            out.put("familyTried", fam.tried());
            if (fam.ok()) {
                List<Map<String, Object>> sources = describeLinks(fam.links());
                out.put("links", sources);
                out.put("linkCount", sources.size());
                out.put("extractorsUsed", distinctHosts(sources));
                out.put("subtitles", describeSubtitles(familySubs));
                out.put("directCount", sources.stream().filter(s -> "hls".equals(s.get("type")) || "mp4".equals(s.get("type"))).count());
                out.put("ok", true);
                out.put("extractor", fam.extractor());
                out.remove("error");
            } else if (!out.containsKey("error")) {
                out.put("error", "tous les extracteurs du domaine ont échoué (" + fam.tried() + " tentatives) — repli iframe");
            }
        }
        return out;
    }

    /** Distinct extractor hosts, in the order they first emitted. */
    private static List<String> distinctHosts(List<Map<String, Object>> sources) {
        Set<String> seen = new LinkedHashSet<>();
        for (Map<String, Object> s : sources) {
            Object h = s.get("host");
            if (h != null && !String.valueOf(h).isBlank()) seen.add(String.valueOf(h));
        }
        return new ArrayList<>(seen);
    }

    private static List<Map<String, Object>> describeLinks(List<Object> links) {
        List<Map<String, Object>> out = new ArrayList<>();
        for (Object link : links) {
            if (link == null) continue;
            Map<String, Object> row = new LinkedHashMap<>();
            String url = str(link, "getUrl");
            String name = str(link, "getName");
            row.put("host", firstNonBlank(str(link, "getSource"), name));
            row.put("impl", link.getClass().getSimpleName());
            row.put("url", url);
            row.put("referer", str(link, "getReferer"));
            row.put("quality", num(link, "getQuality"));
            row.put("lang", languageOf(name == null ? "" : name));
            row.put("type", typeOf(url, str(link, "getType")));
            out.add(row);
            if (out.size() >= 40) break;
        }
        return out;
    }

    private static List<Map<String, Object>> describeSubtitles(List<Object> subs) {
        List<Map<String, Object>> out = new ArrayList<>();
        for (Object s : subs) {
            if (s == null) continue;
            Map<String, Object> row = new LinkedHashMap<>();
            row.put("lang", firstNonBlank(str(s, "getLang"), str(s, "getName")));
            row.put("url", str(s, "getUrl"));
            out.add(row);
            if (out.size() >= 25) break;
        }
        return out;
    }

    private static String typeOf(String url, String declared) {
        String u = url == null ? "" : url.toLowerCase(Locale.ROOT);
        if (u.startsWith("magnet:") || u.endsWith(".torrent")) return "torrent";
        if (u.contains(".m3u8")) return "hls";
        if (u.contains(".mpd")) return "dash";
        if (u.contains(".mp4") || u.contains(".mkv")) return "mp4";
        if (declared != null) {
            String d = declared.toLowerCase(Locale.ROOT);
            if (d.contains("m3u8") || d.contains("hls")) return "hls";
            if (d.contains("dash")) return "dash";
            if (d.contains("video")) return "mp4";
        }
        return u.isEmpty() ? "unknown" : "mp4";
    }

    private static String languageOf(String label) {
        String l = label.toLowerCase(Locale.ROOT);
        if (l.contains("vostfr") || l.contains("subfr")) return "vostfr";
        if (l.contains("multi")) return "multi";
        if (l.contains("vf") || l.contains("french")) return "vf";
        if (l.contains("vo") || l.contains("eng")) return "vo";
        return "unknown";
    }

    private static String firstNonBlank(String a, String b) { return a != null && !a.isBlank() ? a : b; }

    static String str(Object target, String getter) {
        try { Method g = target.getClass().getMethod(getter); g.setAccessible(true); Object v = g.invoke(target); return v == null ? null : String.valueOf(v); }
        catch (Exception ignored) { return null; }
    }

    /** Type d'un flux d'après l'URL seule (aides pour la chaîne multi-extracteurs). */
    static String typeOfUrl(String url) { return typeOf(url, null); }

    private static Integer num(Object target, String getter) {
        try { Method g = target.getClass().getMethod(getter); g.setAccessible(true); Object v = g.invoke(target); return v instanceof Number n ? n.intValue() : null; }
        catch (Exception ignored) { return null; }
    }
}
