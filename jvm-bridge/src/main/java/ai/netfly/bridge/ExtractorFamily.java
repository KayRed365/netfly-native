package ai.netfly.bridge;

import com.lagradost.cloudstream3.utils.ExtractorApi;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.net.MalformedURLException;
import java.net.URL;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * Chaîne d'extraction exhaustive côté EXE/APK (même règle QA que le résolveur
 * Railway) : l'extracteur que la bibliothèque choisit en premier n'est pas le
 * seul — TOUS les extracteurs dont le domaine couvre l'URL (domaine exact ET
 * famille uqload.to ↔ uqload.com) sont essayés, chacun avec deux passes de
 * Referer (origine puis hébergeur). Chaque tentative est tracée :
 * <pre>
 * [extract-attempt] source=Uqload url=https://uqload.to/embed-abc123
 * [extract-attempt] extractor=UqloadExtractor result=success m3u8=https://...
 * [extract-attempt] extractor=VidzyExtractor result=fail reason=cloudflare-403
 * </pre>
 * L'iframe n'est un repli valide que si TOUS les candidats ont échoué.
 */
final class ExtractorFamily {
    private ExtractorFamily() {}

    record Outcome(boolean ok, String extractor, List<Object> links, List<Map<String, Object>> attempts, int tried) {}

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
            String m = api.getMainUrl();
            return m == null ? "" : hostOf(m);
        } catch (Throwable ignored) {
            return "";
        }
    }

    /** Liste privée extractorApis de ExtractorApiKt (300+ extracteurs). */
    @SuppressWarnings("unchecked")
    private static List<ExtractorApi> registry() throws Exception {
        Class<?> kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt");
        Field f = kt.getDeclaredField("extractorApis");
        f.setAccessible(true);
        Object list = f.get(null);
        if (!(list instanceof List<?> l)) throw new IllegalStateException("extractorApis introuvable");
        List<ExtractorApi> out = new ArrayList<>();
        for (Object o : l) if (o instanceof ExtractorApi api) out.add(api);
        return out;
    }

    static List<ExtractorApi> candidatesFor(String url) {
        List<ExtractorApi> all;
        try {
            all = registry();
        } catch (Throwable t) {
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

    /**
     * Chaîne complète sur une URL : essaie chaque candidat (2 passes de
     * Referer) via {@code getSafeUrl(url, referer, subCb, linkCb)}. Les liens
     * capturés et les tentatives sont renvoyés pour le protocole pont.
     */
    static Outcome run(String url, String referer, List<Object> linksSink, List<Object> subsSink) {
        List<Map<String, Object>> attempts = new ArrayList<>();
        List<ExtractorApi> candidates = candidatesFor(url);
        if (candidates.isEmpty()) {
            return new Outcome(false, null, List.of(), attempts, 0);
        }
        String sourceHost = hostOf(url);
        int tried = 0;
        ClassLoader loader = ExtractorFamily.class.getClassLoader();
        for (ExtractorApi api : candidates) {
            String impl = api.getClass().getSimpleName();
            String mainUrl = "";
            try {
                mainUrl = api.getMainUrl() == null ? "" : api.getMainUrl();
            } catch (Throwable ignored) {
            }
            String[] referers = (referer == null || referer.isBlank())
                    ? new String[]{"", mainUrl}
                    : new String[]{referer, mainUrl};
            for (int pass = 0; pass < referers.length; pass++) {
                String ref = referers[pass];
                try {
                    System.err.printf("[extract-attempt] source=%s url=%s extractor=%s pass=%s%n",
                            sourceHost, url, impl, pass == 0 ? "referer-origine" : "referer-hebergeur");
                } catch (Throwable ignored) {
                }
                tried++;
                linksSink.clear();
                boolean ok;
                String reason;
                try {
                    Object subCb = LinkExtractor.callbackProxy(loader, subsSink, "subtitle");
                    Object linkCb = LinkExtractor.callbackProxy(loader, linksSink, "extractor");
                    Method m = SuspendCaller.find(api.getClass(), "getSafeUrl", 4);
                    if (m == null) throw new IllegalStateException("getSafeUrl introuvable");
                    SuspendCaller.call(api, m, url, ref, subCb, linkCb);
                    ok = linksSink.stream().anyMatch(l -> "hls".equals(LinkExtractor.typeOfUrl(String.valueOf(LinkExtractor.str(l, "getUrl")))) || "mp4".equals(LinkExtractor.typeOfUrl(String.valueOf(LinkExtractor.str(l, "getUrl")))));
                    reason = ok ? "ok" : "aucun flux hls/mp4 émis";
                } catch (Throwable t) {
                    ok = false;
                    reason = String.valueOf(t.getMessage());
                    if (reason.isBlank()) reason = t.getClass().getSimpleName();
                }
                Map<String, Object> row = new LinkedHashMap<>();
                row.put("extractor", impl);
                row.put("pass", pass == 0 ? "referer-origine" : "referer-hebergeur");
                row.put("result", ok ? "success" : "fail");
                row.put("reason", reason);
                row.put("links", linksSink.size());
                attempts.add(row);
                try {
                    System.err.printf("[extract-attempt] extractor=%s result=%s reason=%s%n", impl, ok ? "success" : "fail", reason);
                } catch (Throwable ignored) {
                }
                if (ok) {
                    return new Outcome(true, impl, new ArrayList<>(linksSink), attempts, tried);
                }
            }
        }
        return new Outcome(false, null, List.of(), attempts, tried);
    }
}
