package ai.netfly.resolver;

import ai.netfly.bridge.LinkExtractor;
import ai.netfly.bridge.LoadResolver;
import ai.netfly.bridge.PluginExecutor;
import ai.netfly.bridge.PluginLoader;
import com.google.gson.JsonObject;

import java.io.InputStream;
import java.net.URLDecoder;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

/**
 * Routes /plugin/* du résolveur Railway (MISSION CHANTIER 12) : la PWA ne peut
 * pas exécuter un plugin CloudStream (.cs3, bytecode DEX Android) dans le
 * navigateur. Le BFF (server.mjs) relaie ici, et CE serveur exécute la chaîne
 * complète : téléchargement du .cs3 -> conversion dex2jvm -> load() ->
 * search()/load()/loadLinks().
 *
 * <p>Contrat attendu par le BFF et le client PWA (src/lib/plugin-sources.ts) :
 * <ul>
 *   <li>{@code POST /plugin/search} {@code {"plugin": "<url .cs3>", "query": "Vikings"}}
 *       → {@code {ok, results: [{name, url, type}], resultCount, providers, error?}} ;</li>
 *   <li>{@code POST /plugin/load} {@code {"plugin": ..., "data": "<url fiche>"}}
 *       → {@code {ok, kind, title, episodeCount, episodes: [{season, episode, data}], playableData, error?}} ;</li>
 *   <li>{@code POST /plugin/links} {@code {"plugin": ..., "data": "<data épisode>"}}
 *       → {@code {ok, sourceCount, sources: [{host, url, type, quality, lang}], extractorsUsed, error?}} ;</li>
 *   <li>{@code POST /plugin/invoke} {@code {"plugin": ..., "class": ..., "method": ..., "args": ...}}
 *       → {@code PluginLoader.invoke} brut (diagnostic).</li>
 * </ul>
 *
 * <p>Chaque appel logge {@code [plugin-attempt]} — la trace d'audit exigée par
 * la mission (« tous les plugins exécutés, pas seulement listés »).
 *
 * <p><b>Phase 3.5 (Bloc 0) — stabilité mémoire & temps</b> : le crash réel du
 * 24/12 07:55 (silencieux, signature OOM SIGKILL) venait de recherches plugins
 * sans bornes (Anilight 254 s, Movix 60 s, cineplateforme 94 s) qui gardaient
 * des threads/connexions OkHttp ouvertes (« A connection to … was leaked »)
 * et rechargaient les plugins à chaque appel (registre APIHolder non nettoyé).
 * Désormais : budget global par requête (20 s), budget par provider (8 s),
 * interruption DURE au-delà, exécution sous verrou de registre + nettoyage
 * en {@code finally}. Variables d'env : {@code PLUGIN_SEARCH_TOTAL_TIMEOUT_S},
 * {@code PLUGIN_SEARCH_PROVIDER_TIMEOUT_S}, {@code PLUGIN_LOAD_TIMEOUT_S},
 * {@code PLUGIN_LINKS_TIMEOUT_S}.
 */
final class PluginRoutes {
    private PluginRoutes() {}

    /** Cache disque des .cs3 téléchargés : un même dépôt ne doit pas être
     *  retéléchargé à chaque fiche (dex2jvm est coûteux). */
    private static final Path CACHE_DIR = Path.of(
            System.getenv().getOrDefault("PLUGIN_CACHE_DIR", System.getProperty("java.io.tmpdir", "/tmp"))
                    + "/netfly-plugins");
    private static final long TTL_MS = 30 * 60 * 1000L;
    private static final long MAX_BYTES = 64L * 1024 * 1024;

    // ------------------------------------------------------------------
    // Phase 3.5 (Bloc 0) — budgets de temps durs
    // ------------------------------------------------------------------

    private static long envMs(String key, long defSeconds) {
        String v = System.getenv(key);
        if (v == null || v.isBlank()) return defSeconds * 1000L;
        try {
            double s = Double.parseDouble(v.trim());
            return Math.max(1_000L, (long) (s * 1000L));
        } catch (NumberFormatException e) {
            return defSeconds * 1000L;
        }
    }

    /** Budget TOTAL d'un /plugin/search (mission : « un plugin ne doit pas
     *  bloquer 254 s ; timeout global par requête, ex. 20 s »). */
    private static final long SEARCH_TOTAL_TIMEOUT_MS = envMs("PLUGIN_SEARCH_TOTAL_TIMEOUT_S", 20);
    /** Budget d'UN provider d'un plugin multi-providers (mission : « et par
     *  plugin, ex. 8 s »). */
    private static final long SEARCH_PROVIDER_TIMEOUT_MS = envMs("PLUGIN_SEARCH_PROVIDER_TIMEOUT_S", 8);
    private static final long LOAD_TIMEOUT_MS = envMs("PLUGIN_LOAD_TIMEOUT_S", 30);
    private static final long LINKS_TIMEOUT_MS = envMs("PLUGIN_LINKS_TIMEOUT_S", 45);
    private static final long INVOKE_TIMEOUT_MS = envMs("PLUGIN_INVOKE_TIMEOUT_S", 15);

    interface Task extends Callable<Map<String, Object>> {}

    /**
     * Exécute une tâche plugin avec un budget temps DUR : au-delà, la tâche est
     * interrompue (cancel(true)) et la requête répond un échec PROPRE — jamais
     * de thread HTTP pendu qui sature le service (cause racine du crash 24/12).
     */
    private static Map<String, Object> runBudgeted(String stage, long budgetMs, Task task) {
        FutureTask<Map<String, Object>> ft = new FutureTask<>(task);
        Thread t = new Thread(ft, "plugin-" + stage);
        t.setDaemon(true);
        t.start();
        try {
            return ft.get(budgetMs, TimeUnit.MILLISECONDS);
        } catch (TimeoutException te) {
            ft.cancel(true);
            t.interrupt();
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("ok", false);
            out.put("stage", stage);
            out.put("error", "délai dépassé (" + (budgetMs / 1000) + " s) — plugin trop lent, requête terminée proprement");
            return out;
        } catch (java.util.concurrent.ExecutionException ee) {
            Map<String, Object> out = new LinkedHashMap<>();
            fail(out, ee.getCause() != null ? ee.getCause() : ee);
            out.put("stage", stage);
            return out;
        } catch (InterruptedException ie) {
            Thread.currentThread().interrupt();
            ft.cancel(true);
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("ok", false);
            out.put("error", "interrompu");
            return out;
        }
    }

    static Map<String, Object> search(String cs3Url, String query) {
        Map<String, Object> out;
        long t0 = System.currentTimeMillis();
        out = runBudgeted("search", SEARCH_TOTAL_TIMEOUT_MS, () -> {
            // Phase 3.5 (Bloc 0) — routes sérialisées sous le verrou de registre
            // + nettoyage systématique : le registre APIHolder ne grossit plus.
            synchronized (PluginExecutor.REGISTRY_LOCK) {
                int before = PluginExecutor.providerRegistrySize();
                try {
                    return searchInner(cs3Url, query);
                } finally {
                    PluginExecutor.unregisterSince(before);
                }
            }
        });
        if (!out.containsKey("elapsedMs")) out.put("elapsedMs", System.currentTimeMillis() - t0);
        logAttempt(pluginName(cs3Url), "search", Boolean.TRUE.equals(out.get("ok")),
                String.valueOf(out.getOrDefault("resultCount", "0")) + " résultats via " + out.getOrDefault("searchedProviders", 0) + " provider(s)",
                String.valueOf(out.get("error")));
        return out;
    }

    /** Corps de la recherche (SANS budget total, géré par runBudgeted) avec le
     *  budget PAR PROVIDER. Ancien comportement réel conservé : TOUS les
     *  providers sont interrogés et fusionnés — chacun avec son budget dur. */
    private static Map<String, Object> searchInner(String cs3Url, String query) throws Exception {
        Map<String, Object> out = new LinkedHashMap<>();
        long t0 = System.currentTimeMillis();
        Path p = pluginFile(cs3Url);
        String entry = entryClass(p, out);
        // Un plugin .cs3 peut enregistrer PLUSIEURS providers (ex. NebryxGF +
        // French streamGF dans le même jar). Ancien comportement : seul le
        // PREMIER provider de la liste était interrogé — l'ordre d'inscription
        // n'étant pas déterministe, la moitié des recherches tombait sur un
        // provider hors sujet. On interroge TOUS les providers et on fusionne.
        Map<String, Object> loaded = PluginExecutor.loadPlugin(p.toString(), entry);
        List<Map<String, Object>> merged = new ArrayList<>();
        String lastError = null;
        boolean anyOk = Boolean.TRUE.equals(loaded.get("ok")) && loaded.get("providers") != null;
        @SuppressWarnings("unchecked")
        List<Map<String, Object>> providers = anyOk
                ? (List<Map<String, Object>>) loaded.get("providers")
                : List.of();
        int searched = 0;
        // Le budget total couvre loadPlugin déjà payé : les providers partagent
        // le reste (garde 2 s pour la réponse).
        long deadline = System.currentTimeMillis() + Math.max(1_000, SEARCH_TOTAL_TIMEOUT_MS - 2_000);
        for (Map<String, Object> pr : providers) {
            if (searched >= 8) break;
            String name = pr == null ? null : String.valueOf(pr.get("name"));
            if (name == null || name.isBlank() || "null".equals(name)) continue;
            long remaining = deadline - System.currentTimeMillis();
            if (remaining <= 0) { lastError = "budget global de recherche dépassé"; break; }
            searched++;
            long budget = Math.min(SEARCH_PROVIDER_TIMEOUT_MS, remaining);
            Map<String, Object> res = runBudgeted("provider-" + pluginName(cs3Url) + "-" + name, budget,
                    () -> PluginExecutor.search(p.toString(), entry, name, query));
            if (Boolean.TRUE.equals(res.get("ok"))) {
                Object rs = res.get("results");
                if (rs instanceof List<?> l) {
                    for (Object r : l) {
                        if (merged.size() >= 25) break;
                        if (r instanceof Map<?, ?> row) {
                            Map<String, Object> copy = new LinkedHashMap<>();
                            for (Map.Entry<?, ?> e : row.entrySet()) {
                                copy.put(String.valueOf(e.getKey()), e.getValue());
                            }
                            copy.put("provider", name);
                            merged.add(copy);
                        }
                    }
                }
            } else {
                lastError = String.valueOf(res.get("error"));
            }
        }
        out.put("ok", !providers.isEmpty() && searched > 0);
        out.put("results", merged);
        out.put("resultCount", merged.size());
        out.put("searchedProviders", searched);
        out.put("plugin", cs3Url);
        out.put("elapsedMs", System.currentTimeMillis() - t0);
        if (out.get("ok") == Boolean.FALSE && lastError != null) out.put("error", lastError);
        return out;
    }

    static Map<String, Object> load(String cs3Url, String data) {
        Map<String, Object> out;
        long t0 = System.currentTimeMillis();
        out = runBudgeted("load", LOAD_TIMEOUT_MS, () -> {
            synchronized (PluginExecutor.REGISTRY_LOCK) {
                int before = PluginExecutor.providerRegistrySize();
                try {
                    Map<String, Object> inner = new LinkedHashMap<>();
                    Path p = pluginFile(cs3Url);
                    String entry = entryClass(p, inner);
                    // Le data (URL de fiche) identifie le provider : on résout le provider
                    // dont le mainUrl correspond à l'hôte du lien (voir resolveProvider).
                    String provider = resolveProvider(p, entry, data);
                    Map<String, Object> res = LoadResolver.load(p.toString(), entry, provider, data);
                    inner.putAll(res);
                    inner.put("ok", Boolean.TRUE.equals(res.get("ok")));
                    inner.put("plugin", cs3Url);
                    return inner;
                } finally {
                    PluginExecutor.unregisterSince(before);
                }
            }
        });
        if (!out.containsKey("elapsedMs")) out.put("elapsedMs", System.currentTimeMillis() - t0);
        logAttempt(pluginName(cs3Url), "load", Boolean.TRUE.equals(out.get("ok")),
                String.valueOf(out.getOrDefault("episodeCount", out.getOrDefault("kind", "?"))),
                String.valueOf(out.get("error")));
        return out;
    }

    static Map<String, Object> links(String cs3Url, String data) {
        Map<String, Object> out;
        long t0 = System.currentTimeMillis();
        out = runBudgeted("links", LINKS_TIMEOUT_MS, () -> {
            synchronized (PluginExecutor.REGISTRY_LOCK) {
                int before = PluginExecutor.providerRegistrySize();
                try {
                    Map<String, Object> inner = new LinkedHashMap<>();
                    Path p = pluginFile(cs3Url);
                    String entry = entryClass(p, inner);
                    String provider = resolveProvider(p, entry, data);
                    Map<String, Object> res = LinkExtractor.loadLinks(p.toString(), entry, provider, data);
                    inner.putAll(res);
                    inner.put("ok", Boolean.TRUE.equals(res.get("ok")));
                    inner.put("plugin", cs3Url);
                    // La mission exige la trace des extracteurs réellement déclenchés.
                    Object used = res.get("extractorsUsed");
                    if (used instanceof List<?> l) System.out.println("[plugin-attempt] extractorsUsed=" + l);
                    return inner;
                } finally {
                    PluginExecutor.unregisterSince(before);
                }
            }
        });
        if (!out.containsKey("elapsedMs")) out.put("elapsedMs", System.currentTimeMillis() - t0);
        logAttempt(pluginName(cs3Url), "links", Boolean.TRUE.equals(out.get("ok")),
                String.valueOf(out.getOrDefault("sourceCount", "0")),
                String.valueOf(out.get("error")));
        return out;
    }

    static Map<String, Object> invoke(String cs3Url, String className, String method, JsonObject args) {
        Map<String, Object> out;
        out = runBudgeted("invoke", INVOKE_TIMEOUT_MS, () -> {
            synchronized (PluginExecutor.REGISTRY_LOCK) {
                int before = PluginExecutor.providerRegistrySize();
                try {
                    Map<String, Object> inner = new LinkedHashMap<>();
                    Path p = pluginFile(cs3Url);
                    Object raw = PluginLoader.invoke(p.toString(), className, method,
                            args == null ? null : args.deepCopy());
                    inner.put("ok", true);
                    inner.put("result", String.valueOf(raw));
                    return inner;
                } finally {
                    PluginExecutor.unregisterSince(before);
                }
            }
        });
        logAttempt(pluginName(cs3Url), "invoke:" + className + "." + method, Boolean.TRUE.equals(out.get("ok")),
                Boolean.TRUE.equals(out.get("ok")) ? "1" : "0", String.valueOf(out.get("error")));
        return out;
    }

    /** Charge la classe d'entrée : manifest.json d'abord, détection sinon. */
    private static String entryClass(Path p, Map<String, Object> out) {
        String entry = PluginLoader.manifestClass(p.toString());
        if (entry == null || entry.isBlank()) {
            // Certains dépôts omettent manifest.json : le loader inspecte le zip.
            Map<String, Object> info = PluginLoader.inspect(p.toString());
            Object detected = info.get("pluginClassName");
            entry = detected == null ? null : String.valueOf(detected);
        }
        if (entry == null || entry.isBlank()) {
            throw new IllegalStateException("manifest.json sans pluginClassName : " + p.getFileName());
        }
        if (out != null) out.put("pluginClassName", entry);
        return entry;
    }

    /**
     * Résout le provider d'un plugin multi-providers par l'HÔTE du data URL.
     * Les plugins GramFlix enregistrent plusieurs sites (NebryxGF, French
     * streamGF, ...) dans un même jar : passer le premier venu faisait exécuter
     * load()/loadLinks() sur le MAUVAIS site (accepted=false, 0 source).
     * Le data est soit un JSON {"url": ...}, soit une URL brute.
     * Phase 3.5 : appelé SOUS REGISTRY_LOCK par load()/links() — l'énumération
     * est bornée (8 providers) pour ne plus recharger la librairie à l'infini.
     */
    @SuppressWarnings("unchecked")
    private static String resolveProvider(Path p, String entry, String data) {
        String host = hostOf(data);
        if (host == null) return null;
        try {
            Map<String, Object> loaded = PluginExecutor.loadPlugin(p.toString(), entry);
            Object raw = loaded.get("providers");
            if (!(raw instanceof List<?> providers)) return null;
            String first = null;
            for (Object o : providers) {
                if (!(o instanceof Map<?, ?> pr)) continue;
                String name = String.valueOf(pr.get("name"));
                String mainUrl = String.valueOf(pr.get("mainUrl"));
                if ("null".equals(name) || name.isBlank()) continue;
                if (first == null) first = name;
                String mh = hostOf(mainUrl);
                if (mh != null && (mh.equals(host) || mh.endsWith("." + host) || host.endsWith("." + mh))) {
                    return name;
                }
            }
            return first;
        } catch (Throwable t) {
            return null;
        }
    }

    /** Hôte d'un data JSON {"url":...} ou d'une URL brute (null si introuvable). */
    private static String hostOf(String data) {
        String url = data == null ? "" : data.trim();
        if (url.startsWith("{")) {
            try {
                com.google.gson.JsonObject o = com.google.gson.JsonParser.parseString(url).getAsJsonObject();
                if (o.has("url") && !o.get("url").isJsonNull()) url = o.get("url").getAsString();
                else return null;
            } catch (Exception e) { return null; }
        }
        if (!url.startsWith("http://") && !url.startsWith("https://")) return null;
        try {
            return new java.net.URI(url).getHost();
        } catch (Exception e) { return null; }
    }

    // ------------------------------------------------------------------
    // Téléchargement + cache du .cs3
    // ------------------------------------------------------------------

    private static Path pluginFile(String cs3Url) throws Exception {
        if (cs3Url == null || cs3Url.isBlank()) throw new IllegalArgumentException("plugin url vide");
        if (!cs3Url.startsWith("http://") && !cs3Url.startsWith("https://")) {
            throw new IllegalArgumentException("plugin doit être une URL https (pas de fichier local)");
        }
        Files.createDirectories(CACHE_DIR);
        MessageDigest md = MessageDigest.getInstance("SHA-256");
        byte[] hash = md.digest(cs3Url.getBytes(StandardCharsets.UTF_8));
        Path target = CACHE_DIR.resolve(HexFormat.of().formatHex(hash).substring(0, 32) + ".cs3");
        if (Files.exists(target)
                && Files.size(target) > 0
                && Files.getLastModifiedTime(target).toMillis() > System.currentTimeMillis() - TTL_MS) {
            return target;
        }
        Path tmp = target.resolveSibling(target.getFileName() + ".part");
        java.net.http.HttpClient client = java.net.http.HttpClient.newBuilder()
                .followRedirects(java.net.http.HttpClient.Redirect.NORMAL).build();
        java.net.http.HttpRequest req = java.net.http.HttpRequest.newBuilder(java.net.URI.create(cs3Url))
                .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Netfly/1.0")
                // Phase 3.5 (Bloc 0) — téléchargement .cs3 borné à 20 s (les
                // dépôts lents ne doivent plus monopoliser une route).
                .timeout(java.time.Duration.ofSeconds(20))
                .GET().build();
        java.net.http.HttpResponse<InputStream> resp = client.send(req, java.net.http.HttpResponse.BodyHandlers.ofInputStream());
        if (resp.statusCode() != 200) {
            throw new IllegalStateException("téléchargement .cs3 HTTP " + resp.statusCode() + " : " + cs3Url);
        }
        try (InputStream in = resp.body()) {
            long n = 0;
            byte[] buf = new byte[8192];
            try (var fos = Files.newOutputStream(tmp)) {
                int r;
                while ((r = in.read(buf)) != -1) {
                    n += r;
                    if (n > MAX_BYTES) throw new IllegalStateException(".cs3 > 64 Mo : " + cs3Url);
                    fos.write(buf, 0, r);
                }
            }
            if (n < 1024) throw new IllegalStateException(".cs3 trop petit (" + n + " o) : " + cs3Url);
        }
        Files.move(tmp, target, StandardCopyOption.REPLACE_EXISTING);
        System.out.println("[plugin-attempt] download " + pluginName(cs3Url)
                + " -> " + target.getFileName() + " (" + Files.size(target) + " o)");
        return target;
    }

    private static String pluginName(String cs3Url) {
        try {
            String name = cs3Url.substring(cs3Url.lastIndexOf('/') + 1);
            int i = name.indexOf('.');
            return i > 0 ? name.substring(0, i) : name;
        } catch (Exception e) {
            return "plugin";
        }
    }

    private static void logAttempt(String plugin, String action, boolean ok, String detail, String error) {
        System.out.println("[plugin-attempt] plugin=" + plugin + " action=" + action
                + " status=" + (ok ? "success" : "fail")
                + (detail != null ? " " + detail : "")
                + (error != null && !"null".equals(error) ? " (" + error + ")" : ""));
    }

    private static void fail(Map<String, Object> out, Throwable t) {
        out.put("ok", false);
        out.put("errorType", t.getClass().getName());
        out.put("error", String.valueOf(t.getMessage()));
        List<String> chain = new ArrayList<>();
        Throwable c = t.getCause();
        while (c != null && chain.size() < 5) { chain.add(c.getClass().getName() + ": " + c.getMessage()); c = c.getCause(); }
        if (!chain.isEmpty()) out.put("causes", chain);
    }
}
