package ai.netfly.resolver;

import com.lagradost.cloudstream3.utils.ExtractorApi;
import com.lagradost.cloudstream3.utils.ExtractorApiKt;

import java.io.IOException;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.net.MalformedURLException;
import java.net.URL;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.Callable;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.function.Consumer;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Chaîne d'extraction EXHAUSTIVE d'un lien hébergeur (embed/iframe) vers un
 * flux direct .m3u8 / .mp4, via les 300+ extracteurs CloudStream de library-jvm,
 * complétés par des extracteurs maison (Moviez, …) et un « page-walker » qui
 * découvre les hébergeurs réels cachés dans les pages (iframes, P.A.C.K.E.R.,
 * réponses JSON).
 *
 * <p>Règle QA netfly (2026-12) : l'iframe hébergeur n'est un repli valide que si
 * TOUS les extracteurs compatibles ont été essayés. Contrairement à
 * {@code ExtractorApiKt.loadExtractor} qui s'arrête au PREMIER extracteur dont
 * le mainUrl est contenu dans l'URL, cette chaîne essaie TOUS les candidats,
 * avec un second passage qui force le Referer de l'hébergeur (certains CDN
 * refusent un Referer étranger, d'autres l'exigent).
 *
 * <p>Chaque tentative est tracée au format QA :
 * <pre>
 * [extract-attempt] source=Uqload url=https://uqload.to/embed-abc123
 * [extract-attempt] extractor=UqloadExtractor result=success m3u8=https://strm1.uqload.vc/.../master.m3u8
 * [extract-attempt] extractors-tried=[VidzyExtractor, GenericHlsExtractor] result=fail reason=cloudflare-403
 * </pre>
 */
public final class ExtractorChain {

    /** Budget total d'une extraction (toutes tentatives comprises). */
    public static final long DEADLINE_MS = 60_000;
    /** Budget d'une tentative d'un extracteur. */
    public static final long ATTEMPT_MS = 14_000;
    /** Budget d'un fetch de page (page-walker). */
    public static final long WALKER_MS = 12_000;
    /**
     * QA Partie B (2026-12) : Moviez répond lentement aux IP datacenter —
     * mesure réelle sur Gravity Falls S1E1 : page 21 s puis POST /api/v2/stream
     * 25 s (HLS obtenu à la main). Les anciens budgets (12 s / 25 s) coupaient
     * avant le flux : l'extracteur échouait alors que l'hébergeur est vivant.
     */
    public static final long MOVIEZ_PAGE_MS = 30_000;
    public static final long MOVIEZ_POST_MS = 40_000;

    private ExtractorChain() {}

    /** Exécuteur de tentatives : threads daemon abandonnés au délai (le runBlocking kotlin ne se coupe pas). */
    private static final ExecutorService ATTEMPTS = Executors.newCachedThreadPool(r -> {
        Thread t = new Thread(r, "netfly-extract-attempt");
        t.setDaemon(true);
        return t;
    });

    // ---------------------------------------------------------------------
    // Registre : la liste privée extractorApis de ExtractorApiKt (300+ items)
    // ---------------------------------------------------------------------
    private static volatile List<ExtractorApi> cachedRegistry;

    @SuppressWarnings("unchecked")
    public static List<ExtractorApi> registry() throws Exception {
        List<ExtractorApi> cached = cachedRegistry;
        if (cached != null && !cached.isEmpty()) return cached;
        Class<?> kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt");
        Field f = kt.getDeclaredField("extractorApis");
        f.setAccessible(true);
        Object list = f.get(null);
        if (!(list instanceof List<?> l)) throw new IllegalStateException("extractorApis introuvable");
        List<ExtractorApi> out = new ArrayList<>();
        for (Object o : l) if (o instanceof ExtractorApi api) out.add(api);
        cachedRegistry = out;
        return out;
    }

    private static int registrySize() {
        try {
            return registry().size();
        } catch (Throwable t) {
            return -1;
        }
    }

    // ---------------------------------------------------------------------
    // Aides URL
    // ---------------------------------------------------------------------
    private static String hostOf(String url) {
        try {
            return new URL(url).getHost().toLowerCase(Locale.ROOT).replaceFirst("^www\\.", "");
        } catch (MalformedURLException e) {
            return "";
        }
    }

    /** Étiquette de famille : « strm6.uqload.vc » -> « uqload ». */
    private static String familyLabel(String host) {
        String[] parts = host.split("\\.");
        return parts.length >= 2 ? parts[parts.length - 2] : host;
    }

    private static String mainHostOf(ExtractorApi api) {
        try {
            return hostOf(api.getMainUrl());
        } catch (Throwable ignored) {
            return "";
        }
    }

    // ---------------------------------------------------------------------
    // Candidats : tous les extracteurs dont le domaine couvre l'URL
    // ---------------------------------------------------------------------

    /**
     * Tous les extracteurs plausibles pour cette URL, triés par affinité :
     * 0. mainUrl contenu tel quel dans l'URL (cas classique uqload.co/embed-…),
     * 1. domaine exact de l'hébergeur,
     * 2. domaine de l'hébergeur qui FINIT par le mainUrl de l'extracteur (miroirs),
     * 3. MÊME FAMILLE : l'étiquette avant TLD coïncide (uqload.to ↔ uqload.com,
     *    dood.watch ↔ doodstream.com) — le registre liste plusieurs miroirs par
     *    famille et les hébergeurs tournent leurs domaines en permanence.
     */
    public static List<ExtractorApi> candidatesFor(String url) {
        List<ExtractorApi> all;
        try {
            all = registry();
        } catch (Throwable t) {
            System.err.println("[extract-attempt] registry error: " + t);
            return List.of();
        }
        final String host = hostOf(url);
        if (host.isEmpty()) return List.of();
        final String family = familyLabel(host);
        List<Map.Entry<Integer, ExtractorApi>> scored = new ArrayList<>();
        for (ExtractorApi api : all) {
            try {
                String mainUrl = api.getMainUrl() == null ? "" : api.getMainUrl().toLowerCase(Locale.ROOT);
                if (mainUrl.isBlank()) continue;
                int score;
                if (url.toLowerCase(Locale.ROOT).contains(mainUrl)) {
                    score = 0;
                } else {
                    String mh = mainHostOf(api);
                    if (mh.isEmpty()) continue;
                    if (mh.equals(host)) score = 1;
                    else if (host.endsWith(mh)) score = 2;
                    else if (family.length() > 2 && familyLabel(mh).equals(family)) score = 3;
                    else continue;
                }
                scored.add(Map.entry(score, api));
            } catch (Throwable ignored) {
                // un extracteur défectueux ne doit pas casser la chaîne
            }
        }
        scored.sort(Comparator.comparingInt(Map.Entry::getKey));
        return scored.stream().map(Map.Entry::getValue).toList();
    }

    // ---------------------------------------------------------------------
    // Exécution d'une tentative (getSafeUrl + callbacks capturés)
    // ---------------------------------------------------------------------
    static Object callbackProxy(ClassLoader loader, List<Object> sink) {
        try {
            Class<?> fn1 = Class.forName("kotlin.jvm.functions.Function1", true, loader);
            InvocationHandler handler = (proxy, method, args) -> {
                if ("invoke".equals(method.getName()) && args != null && args.length == 1 && args[0] != null) {
                    sink.add(args[0]);
                    return kotlin.Unit.INSTANCE;
                }
                return switch (method.getName()) {
                    case "toString" -> "NetflyResolverCallback";
                    case "hashCode" -> System.identityHashCode(proxy);
                    case "equals" -> proxy == args[0];
                    default -> null;
                };
            };
            return Proxy.newProxyInstance(loader, new Class<?>[]{fn1}, handler);
        } catch (Throwable t) {
            throw new IllegalStateException("kotlin Function1 introuvable", t);
        }
    }

    static String str(Object target, String getter) {
        try {
            Method g = target.getClass().getMethod(getter);
            g.setAccessible(true);
            Object v = g.invoke(target);
            return v == null ? null : String.valueOf(v);
        } catch (Exception ignored) {
            return null;
        }
    }

    static Integer num(Object target, String getter) {
        try {
            Method g = target.getClass().getMethod(getter);
            g.setAccessible(true);
            Object v = g.invoke(target);
            return v instanceof Number n ? n.intValue() : null;
        } catch (Exception ignored) {
            return null;
        }
    }

    /** Type d'un flux : hls / mp4 / dash / torrent / unknown. */
    static String typeOf(String url) {
        String u = url == null ? "" : url.toLowerCase(Locale.ROOT);
        if (u.startsWith("magnet:") || u.endsWith(".torrent")) return "torrent";
        if (u.contains(".m3u8")) return "hls";
        if (u.contains(".mpd")) return "dash";
        if (u.contains(".mp4") || u.contains(".mkv")) return "mp4";
        if (u.contains("mpegurl") || u.contains("/hls")) return "hls";
        return "unknown";
    }

    /**
     * Type pour les URLs DÉCOUVERTES dans une page (strict) : seuls les motifs
     * vidéo explicites comptent — un ".js" ou un asset quelconque n'est pas un flux.
     */
    static String strictTypeOf(String url) {
        String u = url == null ? "" : url.toLowerCase(Locale.ROOT);
        if (u.contains(".m3u8")) return "hls";
        if (u.contains(".mp4") || u.contains(".mkv")) return "mp4";
        if (u.contains(".mpd")) return "dash";
        if (u.contains("mpegurl") || u.matches(".*hls2/.*[a-z0-9_]+.*") || u.contains("/hls/")) return "hls";
        return "unknown";
    }

    private static boolean directPlayable(String url) {
        String t = typeOf(url);
        return "hls".equals(t) || "mp4".equals(t);
    }

    private static boolean discoveredPlayable(String url) {
        String t = strictTypeOf(url);
        return "hls".equals(t) || "mp4".equals(t);
    }

    static Map<String, Object> linkRow(Object link) {
        Map<String, Object> row = new LinkedHashMap<>();
        String url = str(link, "getUrl");
        row.put("url", url);
        row.put("host", firstNonBlank(str(link, "getSource"), str(link, "getName")));
        row.put("impl", link.getClass().getSimpleName());
        row.put("referer", str(link, "getReferer"));
        row.put("quality", num(link, "getQuality"));
        row.put("lang", langOf(firstNonBlank(str(link, "getName"), "")));
        row.put("type", typeOf(url));
        return row;
    }

    private static String langOf(String label) {
        String l = label.toLowerCase(Locale.ROOT);
        if (l.contains("vostfr") || l.contains("subfr")) return "vostfr";
        if (l.contains("multi")) return "multi";
        if (l.contains("vf") || l.contains("french")) return "vf";
        if (l.contains("vo") || l.contains("eng")) return "vo";
        return "unknown";
    }

    private static String firstNonBlank(String a, String b) {
        return a != null && !a.isBlank() ? a : b;
    }

    /**
     * Une tentative : un extracteur CloudStream, un referer, délai borné.
     * Renvoie les liens directs capturés (hls/mp4 uniquement) ou l'échec motivé.
     */
    private static AttemptOutcome attemptOne(ExtractorApi api, String url, String referer) {
        ClassLoader loader = api.getClass().getClassLoader();
        List<Object> links = new CopyOnWriteArrayList<>();
        List<Object> subs = new CopyOnWriteArrayList<>();
        Future<Object> fut = ATTEMPTS.submit((Callable<Object>) () -> {
            Object subCb = callbackProxy(loader, subs);
            Object linkCb = callbackProxy(loader, links);
            Method m = SuspendCaller.find(api.getClass(), "getSafeUrl", 4);
            if (m == null) throw new IllegalStateException("getSafeUrl(url, referer, subCb, cb) introuvable");
            try {
                return SuspendCaller.call(api, m, url, referer, subCb, linkCb);
            } catch (Throwable t) {
                if (t instanceof Exception ex) throw ex;
                throw new RuntimeException(t);
            }
        });
        try {
            fut.get(ATTEMPT_MS, TimeUnit.MILLISECONDS);
        } catch (TimeoutException te) {
            fut.cancel(true);
            return new AttemptOutcome(false, "timeout-" + ATTEMPT_MS + "ms", List.of());
        } catch (Exception e) {
            return new AttemptOutcome(false, reasonOf(e), List.of());
        }
        List<Map<String, Object>> direct = new ArrayList<>();
        for (Object link : links) {
            if (link == null) continue;
            Map<String, Object> row = linkRow(link);
            Object u = row.get("url");
            if (u == null || String.valueOf(u).isBlank()) continue;
            if (directPlayable(String.valueOf(u))) direct.add(row);
        }
        if (direct.isEmpty()) return new AttemptOutcome(false, "aucun flux hls/mp4 émis", List.of());
        return new AttemptOutcome(true, "ok", direct);
    }

    private record AttemptOutcome(boolean ok, String reason, List<Map<String, Object>> direct) {}

    private static String reasonOf(Exception e) {
        Throwable cause = e.getCause() != null ? e.getCause() : e;
        String msg = String.valueOf(cause.getMessage());
        String full = String.valueOf(cause);
        if (cause instanceof java.net.UnknownHostException) return "dns";
        if (cause instanceof java.net.SocketTimeoutException) return "delai-reseau";
        if (cause instanceof java.net.ConnectException) return "connexion-refusee";
        if (full.contains("403")) return "cloudflare-403";
        if (msg.contains("HTTP 4")) return "http-4xx";
        if (msg.contains("HTTP 5")) return "http-5xx";
        return msg.isBlank() ? cause.getClass().getSimpleName() : msg;
    }

    // ---------------------------------------------------------------------
    // Extracteurs maison (hors registre CloudStream)
    // ---------------------------------------------------------------------
    private static final Pattern P2_TOKEN = Pattern.compile("window\\.P2\\s*=\\s*(\\{[^}]*\\})");
    private static final String BROWSER_UA =
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

    /** Extrait JSON basique {"clé": "valeur", ...} sans dépendance Gson. */
    private static Map<String, String> parseFlatJson(String json) {
        Map<String, String> out = new LinkedHashMap<>();
        Matcher m = Pattern.compile("\"([a-zA-Z_][a-zA-Z0-9_]*)\"\\s*:\\s*\"([^\"]*)\"").matcher(json);
        while (m.find()) out.put(m.group(1), m.group(2));
        return out;
    }

    /** Lit le contenu d'une page (GET) avec UA navigateur, referer optionnel. */
    static String fetchPage(String url, String referer, long timeoutMs) throws Exception {
        var conn = (java.net.HttpURLConnection) new URL(url).openConnection();
        conn.setConnectTimeout(10_000);
        conn.setReadTimeout((int) Math.max(timeoutMs, 20_000));
        conn.setRequestProperty("User-Agent", BROWSER_UA);
        if (referer != null && !referer.isBlank()) {
            conn.setRequestProperty("Referer", referer);
            try {
                URL r = new URL(referer);
                conn.setRequestProperty("Origin", r.getProtocol() + "://" + r.getHost());
            } catch (Throwable ignored) {
            }
        }
        conn.setRequestProperty("Accept", "*/*");
        conn.setInstanceFollowRedirects(true);
        int code = conn.getResponseCode();
        if (code >= 400) throw new IOException("HTTP " + code);
        try (var in = conn.getInputStream()) {
            return new String(in.readAllBytes(), java.nio.charset.StandardCharsets.UTF_8);
        }
    }

    /**
     * Moviez (api.moviez.ac/…) : la page embarque window.P2 = {t: token 15 min} ;
     * POST /api/v2/stream {t} renvoie {hls: "https://…/master.m3u8?…"}.
     */
    private static AttemptOutcome moviezExtractor(String url, String referer) {
        // L'hébergeur répond lentement aux IP datacenter : une seconde tentative
        // après un échec réseau double les chances sans dépasser le budget.
        AttemptOutcome first = moviezOnce(url, referer);
        if (first.ok() || !(first.reason().contains("delai") || first.reason().contains("HTTP"))) return first;
        try {
            Thread.sleep(2_000);
        } catch (InterruptedException ignored) {
        }
        return moviezOnce(url, referer);
    }

    private static AttemptOutcome moviezOnce(String url, String referer) {
        try {
            // QA Partie B (2026-12) : budgets Moviez portés à MOVIEZ_PAGE_MS /
            // MOVIEZ_POST_MS — mesure réelle Gravity Falls S1E1 : page 21 s,
            // POST 25 s. L'ancien budget 12 s (WALKER_MS) coupait avant le flux.
            String html = fetchPage(url, referer, MOVIEZ_PAGE_MS);
            Matcher m = P2_TOKEN.matcher(html);
            if (!m.find()) return new AttemptOutcome(false, "token P2 absent", List.of());
            Map<String, String> cfg = parseFlatJson(m.group(1));
            String token = cfg.get("t");
            if (token == null || token.isBlank()) return new AttemptOutcome(false, "token P2 vide", List.of());
            var conn = (java.net.HttpURLConnection) new URL(absoluteUrl(url, "/api/v2/stream")).openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(10_000);
            conn.setReadTimeout((int) MOVIEZ_POST_MS);
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json");
            conn.setRequestProperty("User-Agent", BROWSER_UA);
            URL bu = new URL(url);
            conn.setRequestProperty("Origin", bu.getProtocol() + "://" + bu.getHost());
            conn.setRequestProperty("Referer", url);
            conn.getOutputStream().write(("{\"t\":\"" + token + "\"}").getBytes(java.nio.charset.StandardCharsets.UTF_8));
            int code = conn.getResponseCode();
            if (code >= 400) return new AttemptOutcome(false, "HTTP " + code, List.of());
            String body;
            try (var in = conn.getInputStream()) {
                body = new String(in.readAllBytes(), java.nio.charset.StandardCharsets.UTF_8);
            }
            Map<String, String> resp = parseFlatJson(body);
            String hls = resp.get("hls");
            if (hls == null || !directPlayable(hls)) return new AttemptOutcome(false, "hls absent", List.of());
            Map<String, Object> row = new LinkedHashMap<>();
            row.put("url", hls);
            row.put("host", hostOf(url));
            row.put("impl", "MoviezApi");
            row.put("type", typeOf(hls));
            return new AttemptOutcome(true, "ok", new ArrayList<>(List.of(row)));
        } catch (Exception e) {
            return new AttemptOutcome(false, reasonOf(e), List.of());
        }
    }

    private static String absoluteUrl(String base, String path) {
        try {
            return new URL(new URL(base), path).toString();
        } catch (MalformedURLException e) {
            return base + path;
        }
    }

    // ---------------------------------------------------------------------
    // Page-walker : découvrir les hébergeurs réels cachés dans la page
    // ---------------------------------------------------------------------
    private static final Pattern URL_IN_HTML = Pattern.compile(
            "https?://[a-zA-Z0-9.-]+/[a-zA-Z0-9/_.?=&%~:+#-]{4,180}");

    /**
     * Lit la page (HTML ou JSON) et renvoie les URLs d'hébergeurs découvertes :
     * iframes/embeds, sorties P.A.C.K.E.R. déballées, liens multi-hébergeurs.
     * Au plus {@code max} URLs, filtrées pour ne garder que des domaines couverts
     * par le registre (ou des flux directs déjà).
     */
    private static List<String> discoverHosterUrls(String pageUrl, String html, int max) {
        Set<String> found = new LinkedHashSet<>();
        if (html == null || html.isEmpty()) return List.of();
        List<ExtractorApi> reg;
        try {
            reg = registry();
        } catch (Throwable t) {
            return List.of();
        }
        Set<String> familyHosts = new LinkedHashSet<>();
        Set<String> familyLabels = new LinkedHashSet<>();
        for (ExtractorApi api : reg) {
            String mh = mainHostOf(api);
            if (!mh.isEmpty()) {
                familyHosts.add(mh);
                String lbl = familyLabel(mh);
                if (lbl.length() > 2) familyLabels.add(lbl);
            }
        }
        Matcher m = URL_IN_HTML.matcher(html);
        while (m.find() && found.size() < max * 4) {
            String u = m.group(0)
                    .replace("\\/", "/")
                    .replaceAll("[\"'<>)]+$", "");
            String h = hostOf(u);
            if (h.isEmpty() || h.equals(hostOf(pageUrl))) continue;
            boolean familyMatch = false;
            for (String lbl : familyLabels) {
                if (familyLabel(h).equals(lbl)) {
                    familyMatch = true;
                    break;
                }
            }
            if (!familyMatch) continue;
            found.add(u);
        }
        // P.A.C.K.E.R. : unpack puis rechasse les flux directs dans le déballé.
        if (html.contains("function(p,a,c,k,e,d)") || html.contains("eval(function(p,a,c")) {
            try {
                String unpacked = (String) SuspendCaller.call(null,
                        ExtractorApiKt.class.getMethod("getAndUnpack", String.class), html);
                Matcher dm = URL_IN_HTML.matcher(unpacked);
                while (dm.find() && found.size() < max * 4) {
                    String u = dm.group(0).replaceAll("[\"'<>)]+$", "");
                    if (discoveredPlayable(u)) found.add(u);
                }
            } catch (Throwable ignored) {
                // packer absent/variant : la marche HTML suffit
            }
        }
        List<String> out = new ArrayList<>();
        for (String u : found) {
            if (out.size() >= max) break;
            out.add(u);
        }
        return out;
    }

    // ---------------------------------------------------------------------
    // Chaîne complète
    // ---------------------------------------------------------------------

    /**
     * Résolution exhaustive. Renvoie :
     * <pre>{ ok, direct, url, type, hoster, extractor, links, attempts[], tried[], elapsedMs }</pre>
     */
    public static Map<String, Object> extract(String rawUrl, String rawReferer, Consumer<String> logger) {
        long t0 = System.currentTimeMillis();
        Map<String, Object> out = new LinkedHashMap<>();
        String url = rawUrl == null ? "" : rawUrl.trim();
        String referer = rawReferer == null ? "" : rawReferer.trim();
        List<Map<String, Object>> attempts = new ArrayList<>();
        Set<String> tried = new LinkedHashSet<>();
        out.put("stage", "extractUrl");
        out.put("url", url);
        out.put("referer", referer.isEmpty() ? null : referer);

        if (url.isEmpty()) {
            out.put("ok", false);
            out.put("error", "url requise");
            return out;
        }

        out.put("extractorCount", registrySize());

        String sourceHost = hostOf(url);
        List<Map<String, Object>> found = new ArrayList<>();
        String winningExtractor = null;

        // 1. Registre CloudStream : tous les candidats du domaine (2 passes referer).
        List<ExtractorApi> candidates = candidatesFor(url);
        out.put("candidates", candidates.stream().map(a -> a.getClass().getSimpleName()).toList());

        outer:
        for (ExtractorApi api : candidates) {
            String impl = api.getClass().getSimpleName();
            String mainUrl = safeMainUrl(api);
            // Tentative 1 : referer d'origine (peut être vide) ; certains hébergeurs
            // exigent LEUR propre referer : tentative 2 = mainUrl de l'extracteur.
            String[] referers = referer.isEmpty()
                    ? new String[]{"", mainUrl}
                    : new String[]{referer, mainUrl};
            for (int pass = 0; pass < referers.length; pass++) {
                if (System.currentTimeMillis() - t0 > DEADLINE_MS) break outer;
                String ref = referers[pass];
                if (tried.contains(impl + "@" + ref)) continue;
                tried.add(impl + "@" + ref);
                String passTag = pass == 0 ? "referer-origine" : "referer-hebergeur";
                if (logger != null) logger.accept(String.format(
                        "[extract-attempt] source=%s url=%s extractor=%s pass=%s",
                        sourceHost, url, impl, passTag));
                AttemptOutcome res = attemptOne(api, url, ref);
                attempts.add(attemptRow(impl, passTag, ref, res, 0));
                if (logger != null && res.ok()) logger.accept(String.format(
                        "[extract-attempt] extractor=%s result=success m3u8=%s", impl, firstDirectUrl(res.direct())));
                if (logger != null && !res.ok()) logger.accept(String.format(
                        "[extract-attempt] extractor=%s result=fail reason=%s", impl, res.reason()));
                if (res.ok()) {
                    found = res.direct();
                    winningExtractor = impl;
                    break outer;
                }
            }
        }

        // 2. Extracteurs maison (hors registre) : Moviez, …
        if (found.isEmpty() && System.currentTimeMillis() - t0 <= DEADLINE_MS
                && (sourceHost.endsWith("moviez.ac") || sourceHost.endsWith("moviez.to") || sourceHost.contains("moviez"))) {
            if (logger != null) logger.accept(String.format(
                    "[extract-attempt] source=%s url=%s extractor=MoviezApi pass=custom", sourceHost, url));
            AttemptOutcome res = moviezExtractor(url, referer.isEmpty() ? url : referer);
            attempts.add(attemptRow("MoviezApi", "custom", referer, res, 0));
            if (logger != null) logger.accept(res.ok()
                    ? String.format("[extract-attempt] extractor=MoviezApi result=success m3u8=%s", firstDirectUrl(res.direct()))
                    : String.format("[extract-attempt] extractor=MoviezApi result=fail reason=%s", res.reason()));
            if (res.ok()) {
                found = res.direct();
                winningExtractor = "MoviezApi";
            }
        }

        // 3. Page-walker : si rien n'a abouti, lire la page et extraire les
        //    hébergeurs réels qu'elle référence (iframes, multi-up, packer).
        if (found.isEmpty() && System.currentTimeMillis() - t0 <= DEADLINE_MS) {
            try {
                String page = fetchPage(url, referer.isEmpty() ? null : referer, WALKER_MS);
                List<String> discovered = discoverHosterUrls(url, page, 5);
                if (logger != null) logger.accept(String.format(
                        "[extract-attempt] source=%s page-walker découvre %d url(s) hébergeur", sourceHost, discovered.size()));
                for (String nested : discovered) {
                    if (System.currentTimeMillis() - t0 > DEADLINE_MS) break;
                    if (discoveredPlayable(nested)) {
                        // flux direct déjà présent dans la page
                        Map<String, Object> row = new LinkedHashMap<>();
                        row.put("url", nested);
                        row.put("host", hostOf(nested));
                        row.put("impl", "PageWalker");
                        row.put("type", typeOf(nested));
                        found = new ArrayList<>(List.of(row));
                        winningExtractor = "PageWalker";
                        break;
                    }
                    List<ExtractorApi> nestedCands = candidatesFor(nested);
                    for (ExtractorApi api : nestedCands) {
                        String impl = api.getClass().getSimpleName();
                        String key = "WALKER>" + impl + ">" + nested;
                        if (tried.contains(key)) continue;
                        tried.add(key);
                        if (logger != null) logger.accept(String.format(
                                "[extract-attempt] source=%s url=%s extractor=%s pass=page-walker", hostOf(nested), nested, impl));
                        AttemptOutcome res = attemptOne(api, nested, safeMainUrl(api));
                        attempts.add(attemptRow(impl, "page-walker", nested, res, 1));
                        if (logger != null) logger.accept(res.ok()
                                ? String.format("[extract-attempt] extractor=%s result=success m3u8=%s", impl, firstDirectUrl(res.direct()))
                                : String.format("[extract-attempt] extractor=%s result=fail reason=%s", impl, res.reason()));
                        if (res.ok()) {
                            found = res.direct();
                            winningExtractor = impl + " (page-walker)";
                            break;
                        }
                    }
                    if (!found.isEmpty()) break;
                }
            } catch (Exception e) {
                if (logger != null) logger.accept(String.format(
                        "[extract-attempt] source=%s page-walker fail reason=%s", sourceHost, reasonOf(e)));
                attempts.add(attemptRow("PageWalker", "walk", url, new AttemptOutcome(false, reasonOf(e), List.of()), 1));
            }
        }

        out.put("elapsedMs", System.currentTimeMillis() - t0);
        out.put("attempts", attempts);
        out.put("tried", tried);
        out.put("links", found);
        if (!found.isEmpty()) {
            String best = bestUrl(found);
            out.put("ok", true);
            out.put("direct", true);
            out.put("url", best);
            out.put("type", typeOf(best));
            out.put("extractor", winningExtractor);
            out.put("hoster", firstNonBlank(sourceHost, hostOf(best)));
            if (logger != null) logger.accept(String.format(
                    "[extract-attempt] source=%s result=SUCCESS extractor=%s url=%s",
                    sourceHost, winningExtractor, best));
        } else {
            out.put("ok", false);
            out.put("direct", false);
            out.put("extractor", null);
            out.put("error", "tous les extracteurs ont échoué (" + tried.size() + " tentatives) — repli iframe");
            if (logger != null) logger.accept(String.format(
                    "[extract-attempt] extractors-tried=%s result=fail reason=tous-echecs url=%s",
                    tried, url));
        }
        return out;
    }

    private static Map<String, Object> attemptRow(String impl, String passTag, String ref, AttemptOutcome res, int depth) {
        Map<String, Object> row = new LinkedHashMap<>();
        row.put("extractor", impl);
        row.put("pass", passTag);
        row.put("referer", ref.isEmpty() ? null : ref);
        row.put("depth", depth);
        row.put("result", res.ok() ? "success" : "fail");
        row.put("reason", res.reason());
        row.put("links", res.direct().size());
        return row;
    }

    private static String bestUrl(List<Map<String, Object>> links) {
        // Priorité : m3u8 (multi-qualité) puis mp4 ; la plus haute qualité d'abord.
        String best = null;
        int bestScore = -1;
        for (Map<String, Object> l : links) {
            String u = String.valueOf(l.get("url"));
            int score = switch (typeOf(u)) {
                case "hls" -> 20;
                case "mp4" -> 10;
                default -> 0;
            };
            Object q = l.get("quality");
            if (q instanceof Number n) score += Math.min(n.intValue(), 2000) / 100;
            if (score > bestScore) {
                bestScore = score;
                best = u;
            }
        }
        return best;
    }

    private static String firstDirectUrl(List<Map<String, Object>> links) {
        String u = bestUrl(links);
        return u == null ? "?" : (u.length() > 140 ? u.substring(0, 140) + "…" : u);
    }

    private static String safeMainUrl(ExtractorApi api) {
        try {
            String m = api.getMainUrl();
            return m == null ? "" : m;
        } catch (Throwable t) {
            return "";
        }
    }
}
