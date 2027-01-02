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
import java.util.function.Consumer;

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
        return callbackProxy(loader, sink, tag, null);
    }

    static Object callbackProxy(ClassLoader loader, List<Object> sink, String tag, Consumer<Object> onEmit) throws Exception {
        Class<?> fn1 = Class.forName("kotlin.jvm.functions.Function1", true, loader);
        InvocationHandler handler = (proxy, method, args) -> {
            if ("invoke".equals(method.getName()) && args != null && args.length == 1 && args[0] != null) {
                sink.add(args[0]);
                logCapture(tag, args[0]);
                if (onEmit != null) {
                    try { onEmit.accept(args[0]); } catch (Throwable ignored) { /* streaming must not break extraction */ }
                }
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
            Object linkCallback = callbackProxy(loader, links, "extractor", emitted -> {
                try {
                    List<Map<String, Object>> one = describeLinks(List.of(emitted));
                    if (!one.isEmpty()) {
                        Map<String, Object> event = new LinkedHashMap<>();
                        event.put("event", "load-link");
                        event.put("pluginPath", cs3Path);
                        event.put("data", dataUrl);
                        event.put("source", one.get(0));
                        NetflyBridge.emitEvent(event);
                    }
                } catch (Throwable ignored) {
                    // A partial event is optional; final loadLinks response remains authoritative.
                }
            });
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
        // CHANTIER 11/12 (mission 19/12) : le plugin a répondu mais n'a émis
        // AUCUN flux (Coflix, FrenchStream, Wiflix... émettent via des iframes
        // d'hébergeurs). Règle de mission : TOUT iframe passe par la chaîne
        // d'extracteurs AVANT d'être montré. On découvre les hébergeurs de la
        // page épisode et on exécute la chaîne familiale complète sur chacun —
        // l'iframe n'est un repli que si TOUS les extracteurs ont échoué.
        if (sources.isEmpty() && dataUrl != null && dataUrl.startsWith("http")) {
            try {
                // P0-REG (mission 19/12) : les plugins (FrenchStream, Wiflix,
                // Coflix…) encodent l'épisode sous la forme
                // « https://site/serie|ep=2 » — la partie après le tube est le
                // numéro d'épisode, PAS une URL. pageDiscovery() faisait
                // URI.create() sur la chaîne brute : « Illegal character in
                // path at index N » (mesuré réel, preuve curl /plugin-links
                // 19/12) et le repli découvreur d'hébergeurs mourait avant de
                // chercher les iframes de la page épisode. On découvre la page
                // à partir de la partie URL seule.
                String pageUrl = dataUrl.split("\\|")[0];
                Map<String, Object> disc = pageDiscovery(pageUrl);
                out.put("pageDiscoveryData", dataUrl);
                out.put("pageDiscovery", disc.get("summary"));
                out.put("pageAttempts", disc.get("attempts"));
                @SuppressWarnings("unchecked")
                List<Map<String, Object>> found = (List<Map<String, Object>>) disc.get("sources");
                if (found != null && !found.isEmpty()) {
                    out.put("sources", found);
                    out.put("sourceCount", found.size());
                    out.put("extractorsUsed", distinctHosts(found));
                    out.put("extractorsUsedCount", distinctHosts(found).size());
                    out.put("directCount", found.stream().filter(s -> !"embed".equals(s.get("type"))).count());
                    out.put("ok", true);
                    out.remove("error");
                }
            } catch (Throwable dt) {
                out.put("pageDiscoveryError", String.valueOf(dt.getMessage()));
            }
        }
        return out;
    }

    /**
     * Découverte générique d'hébergeurs sur une page épisode (loadLinks à vide).
     * Récupère le HTML, extrait tous les iframes/liens d'hébergeurs externes,
     * puis exécute la chaîne familiale (ExtractorFamily.run — TOUS les
     * extracteurs du domaine, deux passes de Referer) sur chacun, en parallèle.
     * Une source n'est émise que si au moins un extracteur a produit un flux ;
     * sinon l'iframe est conservé en repli « embed » (type=embed), avec la
     * raison du dernier échec — jamais un « hébergeur HS » sans preuve.
     */
    private static Map<String, Object> pageDiscovery(String pageUrl) throws Exception {
        Map<String, Object> out = new LinkedHashMap<>();
        List<Map<String, Object>> attempts = new ArrayList<>();
        List<Map<String, Object>> sources = new ArrayList<>();
        java.net.http.HttpClient client = java.net.http.HttpClient.newBuilder()
                .followRedirects(java.net.http.HttpClient.Redirect.NORMAL).build();
        java.net.http.HttpRequest request = java.net.http.HttpRequest.newBuilder(java.net.URI.create(pageUrl))
                .timeout(java.time.Duration.ofSeconds(15))
                .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36")
                .header("Accept", "text/html,application/xhtml+xml,*/*")
                .header("Accept-Language", "fr-FR,fr;q=0.9")
                .GET().build();
        java.net.http.HttpResponse<String> resp;
        try {
            resp = client.send(request, java.net.http.HttpResponse.BodyHandlers.ofString());
        } catch (InterruptedException ie) {
            Thread.currentThread().interrupt();
            throw new java.io.IOException("interrompu");
        }
        String html = resp.body() == null ? "" : resp.body();
        out.put("summary", new LinkedHashMap<>(Map.of(
                "page", pageUrl, "http", resp.statusCode(), "bytes", html.length())));
        if (resp.statusCode() / 100 != 2) {
            attempts.add(Map.of("stage", "pageDiscovery", "url", pageUrl, "result", "fail", "reason", "HTTP " + resp.statusCode()));
            out.put("attempts", attempts);
            out.put("sources", sources);
            return out;
        }
        List<String> candidates = hosterCandidates(html, pageUrl);
        ((Map<String, Object>) out.get("summary")).put("candidates", candidates.size());
        if (candidates.isEmpty()) {
            out.put("attempts", attempts);
            out.put("sources", sources);
            return out;
        }
        // Extraction en parallèle (4 fils), budget global 100 s — le BFF
        // appelle /plugin-links avec 130 s.
        java.util.concurrent.ExecutorService pool = java.util.concurrent.Executors.newFixedThreadPool(4);
        try {
            List<java.util.concurrent.Future<Map<String, Object>>> futures = new ArrayList<>();
            for (String cand : candidates) {
                futures.add(pool.submit(() -> {
                    Map<String, Object> row = new LinkedHashMap<>();
                    row.put("candidate", cand);
                    List<Object> famLinks = new ArrayList<>();
                    List<Object> famSubs = new ArrayList<>();
                    try {
                        ExtractorFamily.Outcome fam = ExtractorFamily.run(cand, null, famLinks, famSubs);
                        row.put("tried", fam.tried());
                        row.put("extractor", fam.extractor());
                        if (fam.ok()) {
                            List<Map<String, Object>> rows = describeLinks(fam.links());
                            rows.forEach(r -> r.put("referer", cand));
                            row.put("ok", true);
                            row.put("sources", rows);
                        } else {
                            row.put("ok", false);
                            String reason = fam.attempts().isEmpty() ? "aucun extracteur du domaine"
                                    : String.valueOf(fam.attempts().get(fam.attempts().size() - 1).get("reason"));
                            row.put("reason", reason);
                            row.put("embed", true);
                        }
                        attempts.addAll(fam.attempts());
                    } catch (Throwable t) {
                        row.put("ok", false);
                        row.put("reason", String.valueOf(t.getMessage()));
                    }
                    System.err.printf("[extract-attempt] source=pageDiscovery extractor=chain url=%s status=%s%n",
                            cand, row.get("ok"));
                    return row;
                }));
            }
            long deadline = System.currentTimeMillis() + 100_000L;
            for (var fut : futures) {
                Map<String, Object> row;
                try {
                    row = fut.get(Math.max(1, deadline - System.currentTimeMillis()), java.util.concurrent.TimeUnit.MILLISECONDS);
                } catch (java.util.concurrent.TimeoutException te) {
                    fut.cancel(true);
                    continue;
                }
                if (Boolean.TRUE.equals(row.get("ok"))) {
                    @SuppressWarnings("unchecked")
                    List<Map<String, Object>> rows = (List<Map<String, Object>>) row.get("sources");
                    if (rows != null) sources.addAll(rows);
                } else if (Boolean.TRUE.equals(row.get("embed"))) {
                    Map<String, Object> emb = new LinkedHashMap<>();
                    emb.put("host", hostLabel(String.valueOf(row.get("candidate"))));
                    emb.put("url", row.get("candidate"));
                    emb.put("type", "embed");
                    emb.put("referer", pageUrl);
                    emb.put("reason", row.get("reason"));
                    emb.put("attempts", row.get("tried"));
                    sources.add(emb);
                }
            }
        } finally {
            pool.shutdownNow();
        }
        out.put("attempts", attempts);
        out.put("sources", sources);
        return out;
    }

    /** Tous les liens d'hébergeurs externes d'une page (iframes d'abord). */
    private static List<String> hosterCandidates(String html, String pageUrl) {
        Set<String> seen = new LinkedHashSet<>();
        String pageHost = hostLabel(pageUrl);
        java.util.regex.Matcher m = java.util.regex.Pattern
                .compile("(?:(?:<iframe[^>]+(?:src|data-src)|(?:src|href|data-src))\\s*=\\s*[\"'])([^\"']+)[\"']", java.util.regex.Pattern.CASE_INSENSITIVE)
                .matcher(html);
        while (m.find()) {
            String u = m.group(1).trim();
            if (u.isEmpty() || u.startsWith("#") || u.startsWith("javascript:") || u.startsWith("data:")) continue;
            if (u.startsWith("//")) u = "https:" + u;
            else if (u.startsWith("/")) {
                try { u = new java.net.URI(pageUrl).resolve(u).toString(); } catch (Exception e) { continue; }
            }
            if (!u.startsWith("http")) continue;
            String host = hostLabel(u);
            if (host.isBlank() || host.equals(pageHost)) continue;
            if (!isHosterUrl(u)) continue;
            seen.add(u);
            if (seen.size() >= 24) break;
        }
        return new ArrayList<>(seen);
    }

    /** Vrai si l'URL ressemble à un lecteur d'hébergeur (embed/e/v/d/f, hoster connu). */
    private static boolean isHosterUrl(String u) {
        String low = u.toLowerCase(Locale.ROOT);
        if (low.contains("/player") && low.endsWith(".php")) return true;
        for (String fam : new String[]{
                "uqload", "voe", "vidzy", "dood", "dsvplay", "filemoon", "moonplayer", "streamwish", "wishfast",
                "mixdrop", "vidoza", "multiup", "trakx", "moviez", "ansembed", "vidmoly", "molyto", "molybiz",
                "ok.ru", "okru", "supervideo", "streamtape", "vixcloud", "sendvid", "dailymotion", "youtube",
                "swhg", "oneupload", "pixeldrain", "vmptp", "vmpx", "vipbox", "kulidyb", "fviagx", "teresapoliticallearn",
                "megankiddifference", "caseyseemavoid", "gembed", "hdvid", "upstream", "fembed", "tape", "emturbovid",
                "fastplay", "filelions", "lion", "vidguard", "guce", "bigwarp", "buneydispm", "sibnet"}) {
            if (low.contains(fam)) return true;
        }
        return java.util.regex.Pattern.compile("/(e|v|d|f|embed|video|player)/[\\w.-]+", java.util.regex.Pattern.CASE_INSENSITIVE)
                .matcher(low).find()
                || low.matches(".*embed-[\\w]+\\.html.*");
    }

    private static String hostLabel(String u) {
        try { return new java.net.URI(u).getHost().toLowerCase(Locale.ROOT).replaceFirst("^www\\.", ""); }
        catch (Exception e) { return ""; }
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
            // Phase 5.13 : l'ANCIEN sélecteur prenait la PREMIÈRE méthode
            // nommée loadExtractor à 4 paramètres JVM et l'appelait ensuite
            // via SuspendCaller, qui ajoute une Continuation aux méthodes
            // suspend — d'où « wrong number of arguments: 5 expected: 4 » sur
            // CHAQUE extractUrl (reproduit 29/12 sur le jar réel). La
            // variante suspend à 4 paramètres MÉTIER a une signature JVM de 5
            // (4 + Continuation) : sélectionner en tenant compte du caractère
            // suspend, et passer le bon nombre d'arguments pour chaque forme.
            Method m = null;
            String variant = null;
            boolean withReferer = false;
            Method susp5 = null, plain4 = null, susp4 = null, plain3 = null;
            for (Method cand : kt.getDeclaredMethods()) {
                if (!"loadExtractor".equals(cand.getName())) continue;
                boolean suspend = SuspendCaller.isSuspend(cand);
                int n = cand.getParameterTypes().length;
                if (suspend && n == 5 && susp5 == null) susp5 = cand;      // (url, referer, cb, subCb) + cont
                else if (!suspend && n == 4 && plain4 == null) plain4 = cand;
                else if (suspend && n == 4 && susp4 == null) susp4 = cand; // (url, cb, subCb) + cont
                else if (!suspend && n == 3 && plain3 == null) plain3 = cand;
            }
            if (susp5 != null) { m = susp5; variant = "suspend(url,referer,cb,subCb)+cont"; withReferer = true; }
            else if (plain4 != null) { m = plain4; variant = "plain(url,referer,cb,subCb)"; withReferer = true; }
            else if (susp4 != null) { m = susp4; variant = "suspend(url,cb,subCb)+cont"; }
            else if (plain3 != null) { m = plain3; variant = "plain(url,cb,subCb)"; }
            if (m == null) { out.put("ok", false); out.put("error", "loadExtractor not found in the library"); return out; }
            ClassLoader loader = LinkExtractor.class.getClassLoader();
            Object subCb = callbackProxy(loader, subs, "subtitle");
            Object linkCb = callbackProxy(loader, links, "extractor");
            Object accepted;
            if (withReferer) accepted = SuspendCaller.call(null, m, url, referer, subCb, linkCb);
            else accepted = SuspendCaller.call(null, m, url, subCb, linkCb);
            out.put("extractorMethod", variant);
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
