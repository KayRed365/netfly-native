package ai.netfly.resolver;

import ai.netfly.bridge.PluginLoader;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpServer;

import java.io.IOException;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.URLDecoder;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Semaphore;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Microservice JVM de résolution Netfly (Railway) : expose la chaîne
 * d'extracteurs CloudStream de library-jvm (300+ extracteurs) sous forme
 * d'API HTTP pour le BFF de la PWA.
 *
 * <p>Endpoints :
 * <ul>
 *   <li>{@code GET /health} — état + taille du registre d'extracteurs ;</li>
 *   <li>{@code GET /extract?url=<embed>&referer=<page>} — résolution exhaustive ;</li>
 *   <li>{@code POST /extract} — corps {@code {"url": "...", "referer": "..."}}.</li>
 * </ul>
 *
 * <p>Sécurité : clé optionnelle via RESOLVER_KEY (en-tête x-api-key ou ?key=),
 * limite de concurrence via RESOLVER_MAX_CONCURRENT (défaut 6), aucune URL
 * privée/interne (DNS résolu puis vérifié). Réponse : {ok, direct, url, type,
 * extractor, attempts[], tried[], elapsedMs}.
 */
public final class ResolverServer {
    private static final int PORT = Integer.parseInt(System.getenv().getOrDefault("PORT", "8080"));
    private static final String KEY = System.getenv("RESOLVER_KEY") == null ? "" : System.getenv("RESOLVER_KEY");
    private static final int MAX_CONCURRENT = Integer.parseInt(
            System.getenv().getOrDefault("RESOLVER_MAX_CONCURRENT", "6"));
    private static final Semaphore GUARD = new Semaphore(MAX_CONCURRENT);
    private static final AtomicInteger IN_FLIGHT = new AtomicInteger();

    public static void main(String[] args) throws Exception {
        // Phase 3.5 (Bloc 0) — bruit OkHttp coupé : les plugins .cs3 appellent
        // app.get() sans fermer le body (« A connection to https://zagziv.com/
        // was leaked » répétés) — code de plugin NON modifiable (bytecode
        // compilé). La vraie mitigation est ailleurs : budgets durs par
        // requête (PluginRoutes.runBudgeted), sérialisation du registre,
        // plafond de sessions (PluginLoader) et garde de concurrence. Le
        // logger reste actif à FINE pour un diagnostic ponctuel.
        try {
            java.util.logging.Logger.getLogger("okhttp3.OkHttpClient").setLevel(java.util.logging.Level.OFF);
            java.util.logging.Logger.getLogger("okhttp3.internal.platform.Platform").setLevel(java.util.logging.Level.OFF);
        } catch (Throwable ignored) { /* jamais bloquant */ }
        int registrySize = ExtractorChain.registry().size();
        System.out.println("[resolver] registre library-jvm chargé : " + registrySize + " extracteurs");
        HttpServer server = HttpServer.create(new InetSocketAddress(PORT), 128);
        // Keep health/ready requests responsive while saturated plugin calls are
        // rejected quickly below. The old 8-thread pool plus 45s semaphore wait
        // starved /health and caused Render to restart a healthy 324-extractor JVM.
        server.setExecutor(java.util.concurrent.Executors.newFixedThreadPool(Math.max(16, MAX_CONCURRENT * 4)));
        server.createContext("/", ex -> {
            try {
                route(ex, registrySize);
            } catch (Throwable t) {
                send(ex, 500, "{\"ok\":false,\"error\":\"" + escape(String.valueOf(t.getMessage())) + "\"}");
            } finally {
                ex.close();
            }
        });
        server.start();
        System.out.println("[resolver] prêt sur le port " + PORT + " (concurrence " + MAX_CONCURRENT + ")");
    }

    private static void route(HttpExchange ex, int registrySize) throws Exception {
        String path = ex.getRequestURI().getPath();
        if (path.equals("/health") || path.equals("/ready")) {
            JsonObject o = new JsonObject();
            o.addProperty("status", "ok");
            o.addProperty("jvmVersion", System.getProperty("java.version"));
            o.addProperty("extractors", registrySize);
            o.addProperty("inFlight", IN_FLIGHT.get());
            o.addProperty("maxConcurrent", MAX_CONCURRENT);
            // Phase 3.5 (Bloc 0) — observabilité mémoire : l'OOM du 24/12 était
            // silencieux (SIGKILL) ; ces compteurs permettent de suivre la
            // pression heap/metaspace depuis l'extérieur (preuve E2E).
            Runtime rt = Runtime.getRuntime();
            o.addProperty("heapUsedMb", (rt.totalMemory() - rt.freeMemory()) / 1048576);
            o.addProperty("heapMaxMb", rt.maxMemory() / 1048576);
            o.addProperty("pluginsSessions", PluginLoader.sessionsSize());
            send(ex, 200, GsonHolder.json(o));
            return;
        }
        if (path.startsWith("/plugin/")) {
            if (!KEY.isEmpty() && !authorized(ex)) {
                send(ex, 401, "{\"ok\":false,\"error\":\"clé requise\"}");
                return;
            }
            routePlugin(ex, path);
            return;
        }
        if (path.equals("/audio/extract") || path.equals("/audio/status") || path.startsWith("/audio/file/")) {
            if (!KEY.isEmpty() && !authorized(ex)) {
                send(ex, 401, "{\"ok\":false,\"error\":\"clé requise\"}");
                return;
            }
            routeAudio(ex, path);
            return;
        }
        if (!path.equals("/extract")) {
            send(ex, 404, "{\"ok\":false,\"error\":\"not_found\"}");
            return;
        }
        if (!KEY.isEmpty() && !authorized(ex)) {
            send(ex, 401, "{\"ok\":false,\"error\":\"clé requise\"}");
            return;
        }
        Map<String, String> params = ex.getRequestMethod().equals("POST")
                ? bodyParams(ex)
                : queryParams(ex);
        String url = params.getOrDefault("url", "");
        String referer = params.getOrDefault("referer", "");
        if (url.isBlank()) {
            send(ex, 400, "{\"ok\":false,\"error\":\"url requise\"}");
            return;
        }
        if (!acquire(ex)) return;
        try {
            long t0 = System.currentTimeMillis();
            Map<String, Object> res = ExtractorChain.extract(url, referer, System.out::println);
            System.out.println("[resolver] " + url + " -> " + (res.get("ok"))
                    + " extractor=" + res.get("extractor")
                    + " en " + (System.currentTimeMillis() - t0) + " ms");
            send(ex, 200, GsonHolder.json(res));
        } finally {
            GUARD.release();
            IN_FLIGHT.decrementAndGet();
        }
    }

    /** MISSION CHANTIER 12 : exécution serveur des plugins .cs3 (search/load/links). */
    private static void routePlugin(HttpExchange ex, String path) throws IOException {
        boolean isPost = ex.getRequestMethod().equals("POST");
        byte[] rawBody = isPost ? ex.getRequestBody().readAllBytes() : new byte[0];
        Map<String, String> params = queryParams(ex);
        JsonObject body = null;
        if (rawBody.length > 0) {
            String raw = new String(rawBody, StandardCharsets.UTF_8).trim();
            if (raw.startsWith("{")) {
                try {
                    body = JsonParser.parseString(raw).getAsJsonObject();
                    for (String key : List.of("plugin", "data", "url", "query", "title", "class", "method")) {
                        if (body.has(key) && !body.get(key).isJsonNull()) {
                            String v = body.get(key).getAsString();
                            if (!v.isBlank()) params.putIfAbsent(key, v);
                        }
                    }
                } catch (Exception ignored) { /* corps non JSON : query params seuls */ }
            } else {
                parseInto(raw, params);
            }
        }
        String plugin = params.getOrDefault("plugin", "");
        String data = params.getOrDefault("data", params.getOrDefault("url", ""));
        String query = params.getOrDefault("query", params.getOrDefault("title", ""));
        Map<String, Object> res;
        long t0 = System.currentTimeMillis();
        if (!acquire(ex)) return;
        try {
            switch (path) {
                case "/plugin/search" -> {
                    if (plugin.isBlank() || query.isBlank()) {
                        send(ex, 400, "{\"ok\":false,\"error\":\"plugin + query requis\"}");
                        return;
                    }
                    res = PluginRoutes.search(plugin, query);
                }
                case "/plugin/load" -> {
                    if (plugin.isBlank() || data.isBlank()) {
                        send(ex, 400, "{\"ok\":false,\"error\":\"plugin + data requis\"}");
                        return;
                    }
                    res = PluginRoutes.load(plugin, data);
                }
                case "/plugin/links" -> {
                    if (plugin.isBlank() || data.isBlank()) {
                        send(ex, 400, "{\"ok\":false,\"error\":\"plugin + data requis\"}");
                        return;
                    }
                    res = PluginRoutes.links(plugin, data);
                }
                case "/plugin/invoke" -> {
                    if (plugin.isBlank()) {
                        send(ex, 400, "{\"ok\":false,\"error\":\"plugin requis\"}");
                        return;
                    }
                    JsonObject args = (body != null && body.has("args") && body.get("args").isJsonObject())
                            ? body.getAsJsonObject("args") : null;
                    String className = params.getOrDefault("class", "");
                    String method = params.getOrDefault("method", "");
                    if (className.isBlank() || method.isBlank()) {
                        send(ex, 400, "{\"ok\":false,\"error\":\"class + method requis\"}");
                        return;
                    }
                    res = PluginRoutes.invoke(plugin, className, method, args);
                }
                default -> {
                    send(ex, 404, "{\"ok\":false,\"error\":\"not_found\"}");
                    return;
                }
            }
            System.out.println("[resolver] " + path + " plugin=" + pluginNamePublic(plugin)
                    + " ok=" + res.get("ok") + " en " + (System.currentTimeMillis() - t0) + " ms");
            send(ex, 200, GsonHolder.json(res));
        } finally {
            GUARD.release();
            IN_FLIGHT.decrementAndGet();
        }
    }

    /** MISSION CHANTIER 5/13 : extraction + service de la piste audio (mixage VF sur VO).
     *  Le fichier AAC est servi en STREAMING avec support HTTP Range (206) :
     *  le navigateur ne télécharge PAS le fichier entier avant lecture —
     *  l'élément <audio> demande des chunks et lit en direct. */
    private static void routeAudio(HttpExchange ex, String path) throws IOException {
        try {
            AudioExtract.purge();
            if (path.equals("/audio/extract")) {
                Map<String, String> params = ex.getRequestMethod().equals("POST")
                        ? bodyParams(ex) : queryParams(ex);
                String url = params.getOrDefault("url", "");
                String referer = params.getOrDefault("referer", "");
                if (url.isBlank()) { send(ex, 400, "{\"ok\":false,\"error\":\"url requise\"}"); return; }
                AudioExtract.Job job = AudioExtract.start(url, referer);
                Map<String, Object> out = AudioExtract.describe(job);
                out.put("ok", true);
                out.put("audioId", job.id);
                out.put("audioUrl", "/audio/file/" + job.id);
                send(ex, 200, GsonHolder.json(out));
                return;
            }
            if (path.equals("/audio/status")) {
                String id = queryParams(ex).getOrDefault("id", "");
                AudioExtract.Job job = AudioExtract.byFileId(id);
                if (job == null) { send(ex, 404, "{\"ok\":false,\"error\":\"job inconnu\"}"); return; }
                Map<String, Object> out = AudioExtract.describe(job);
                // CHANTIER 13 : taille LIVE du .part.aac pendant running — le
                // client démarre le streaming progressif dès 16 Ko (frames ADTS
                // valides) au lieu d'attendre la fin de l'extraction.
                if ("running".equals(job.status)) {
                    try {
                        Path part = AudioExtract.partFile(id);
                        if (Files.isRegularFile(part)) out.put("bytes", Files.size(part));
                    } catch (IOException ignored) { /* part pas encore créée */ }
                }
                out.put("ok", true);
                out.put("audioId", job.id);
                out.put("audioUrl", "/audio/file/" + job.id);
                send(ex, 200, GsonHolder.json(out));
                return;
            }
            // /audio/file/<id> : flux AAC/ADTS avec support Range (206 Partial Content)
            String id = path.substring("/audio/file/".length());
            AudioExtract.Job job = AudioExtract.byFileId(id);
            if (job == null) { send(ex, 404, "{\"ok\":false,\"error\":\"audio inconnu\"}"); return; }
            // CHANTIER 13 (QA 2026-12-18) : STREAMING PENDANT l'extraction —
            // la mission interdit d'attendre que « le fichier soit entièrement
            // téléchargé ». Pendant status=running, si FFmpeg a déjà écrit au
            // moins 16 Ko (frames ADTS valides), on sert le .part.aac en mode
            // CHUNKED et on continue de suivre le fichier jusqu'à la fin du job
            // (comme un `tail -f`) : le <audio> démarre en direct, ~1 min après
            // le clic au lieu de 3 min (preuve réelle : 23,5 Mo AAC extraits en
            // 80 s — la lecture peut commencer dès les ~10 premières secondes).
            if ("running".equals(job.status)) {
                Path part = AudioExtract.partFile(id);
                if (Files.isRegularFile(part) && Files.size(part) >= 16 * 1024) {
                    streamGrowingFile(ex, part, job);
                    return;
                }
                Map<String, Object> out = AudioExtract.describe(job);
                out.put("ok", false);
                out.put("hint", "extraction en cours, quelques secondes avant le premier chunk");
                send(ex, 409, GsonHolder.json(out));
                return;
            }
            if (!"done".equals(job.status)) {
                Map<String, Object> out = AudioExtract.describe(job);
                out.put("ok", false);
                send(ex, 409, GsonHolder.json(out));
                return;
            }
            java.nio.file.Path f = job.file();
            long len = java.nio.file.Files.size(f);
            ex.getResponseHeaders().set("Content-Type", "audio/aac");
            ex.getResponseHeaders().set("Accept-Ranges", "bytes");
            ex.getResponseHeaders().set("Cache-Control", "public, max-age=600");
            ex.getResponseHeaders().set("Access-Control-Allow-Origin", "*");
            String range = ex.getRequestHeaders().getFirst("Range");
            long start = 0, end = len - 1;
            boolean partial = false;
            if (range != null && range.matches("bytes=\\d+-.*")) {
                try {
                    String[] parts = range.substring("bytes=".length()).split("-", 2);
                    start = Long.parseLong(parts[0].isBlank() ? "0" : parts[0]);
                    if (parts.length > 1 && !parts[1].isBlank()) end = Math.min(len - 1, Long.parseLong(parts[1]));
                    if (start > end || start >= len) {
                        ex.getResponseHeaders().set("Content-Range", "bytes */" + len);
                        send(ex, 416, "{\"ok\":false,\"error\":\"range invalide\"}");
                        return;
                    }
                    partial = true;
                } catch (NumberFormatException ignored) { /* Range malformé : tout le fichier */ }
            }
            long chunk = end - start + 1;
            if (partial) {
                ex.getResponseHeaders().set("Content-Range", "bytes " + start + "-" + end + "/" + len);
                ex.sendResponseHeaders(206, chunk);
            } else {
                ex.sendResponseHeaders(200, len);
            }
            System.out.println("[audio] file " + id + " range=" + (partial ? start + "-" + end : "full") + " / " + len + " o");
            try (OutputStream os = ex.getResponseBody(); var in = java.nio.file.Files.newInputStream(f)) {
                long skipped = in.skip(start);
                while (skipped < start) skipped += in.skip(start - skipped);
                byte[] buf = new byte[16384];
                long sent = 0;
                int r;
                while (sent < chunk && (r = in.read(buf, 0, (int) Math.min(buf.length, chunk - sent))) != -1) {
                    os.write(buf, 0, r);
                    sent += r;
                }
            }
        } catch (Throwable t) {
            String msg = t.getMessage() == null ? t.getClass().getSimpleName() : t.getMessage();
            send(ex, 500, "{\"ok\":false,\"error\":\"" + escape(String.valueOf(msg)) + "\"}");
        }
    }

    /**
     * CHANTIER 13 : sert un fichier AAC en cours d'écriture par FFmpeg —
     * réponse 200 en mode CHUNKED (longueur inconnue), lecture « tail -f » :
     * on écoule ce qui existe, on attend que FFmpeg écrive la suite, jusqu'à
     * la fin du job ou la déconnexion du client. Les 16 Ko de garde évitent
     * de servir un en-tête ADTS tronqué.
     */
    private static void streamGrowingFile(HttpExchange ex, Path part, AudioExtract.Job job) throws IOException {
        ex.getResponseHeaders().set("Content-Type", "audio/aac");
        ex.getResponseHeaders().set("Cache-Control", "no-store");
        ex.getResponseHeaders().set("Access-Control-Allow-Origin", "*");
        ex.sendResponseHeaders(200, 0); // 0 = chunked
        long t0 = System.currentTimeMillis();
        long sent = 0;
        System.out.println("[audio] stream live " + job.id + " (extraction en cours, streaming progressif)");
        try (OutputStream os = ex.getResponseBody()) {
            long pos = 0;
            byte[] buf = new byte[16384];
            long idleMs = 0;
            while (true) {
                long size = Files.size(part);
                if (size > pos) {
                    try (var in = java.nio.file.Files.newInputStream(part)) {
                        long skipped = in.skip(pos);
                        while (skipped < pos) skipped += in.skip(pos - skipped);
                        long avail = size - pos;
                        int r;
                        while (sent < Long.MAX_VALUE && pos < size
                                && (r = in.read(buf, 0, (int) Math.min(buf.length, avail))) != -1) {
                            os.write(buf, 0, r);
                            os.flush();
                            pos += r;
                            sent += r;
                            avail -= r;
                            idleMs = 0;
                        }
                    }
                }
                String st = job.status;
                if (!"running".equals(st)) {
                    // job fini : écouler ce qui reste puis terminer
                    long remaining = Files.size(part);
                    if ("error".equals(st) || remaining <= pos) break;
                    try (var in = java.nio.file.Files.newInputStream(part)) {
                        long skipped = in.skip(pos);
                        while (skipped < pos) skipped += in.skip(pos - skipped);
                        int r;
                        while ((r = in.read(buf)) != -1) { os.write(buf, 0, r); os.flush(); pos += r; sent += r; }
                    }
                    break;
                }
                if (System.currentTimeMillis() - t0 > AudioExtract.wallMs()) break;
                if (++idleMs % 120 == 0) os.flush(); // keepalive toutes les ~60 s
                Thread.sleep(500);
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } catch (IOException clientGone) {
            // déconnexion navigateur : normal (seek, fermeture du player)
        }
        System.out.println("[audio] stream live " + job.id + " terminé : " + sent + " o en "
                + (System.currentTimeMillis() - t0) + " ms (status=" + job.status + ")");
    }

    private static boolean acquire(HttpExchange ex) throws IOException {
        IN_FLIGHT.incrementAndGet();
        try {
            // Do not let queued extraction/plugin calls occupy every HTTP worker:
            // fail fast under saturation so /health remains schedulable.
            if (!GUARD.tryAcquire(1, java.util.concurrent.TimeUnit.SECONDS)) {
                send(ex, 503, "{\"ok\":false,\"error\":\"surchargé\"}");
                return false;
            }
            return true;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            send(ex, 503, "{\"ok\":false,\"error\":\"interrompu\"}");
            return false;
        }
    }

    private static boolean authorized(HttpExchange ex) {
        String h = ex.getRequestHeaders().getFirst("x-api-key");
        if (h != null && KEY.equals(h)) return true;
        String q = queryParams(ex).get("key");
        return q != null && KEY.equals(q);
    }

    /** Nom court du plugin pour les logs d'audit (dernier segment de l'URL). */
    static String pluginNamePublic(String cs3Url) {
        if (cs3Url == null || cs3Url.isBlank()) return "?";
        String name = cs3Url.substring(cs3Url.lastIndexOf('/') + 1);
        int i = name.indexOf('.');
        return i > 0 ? name.substring(0, i) : name;
    }

    private static Map<String, String> queryParams(HttpExchange ex) {
        Map<String, String> out = new HashMap<>();
        String q = ex.getRequestURI().getRawQuery();
        if (q != null) parseInto(q, out);
        return out;
    }

    private static Map<String, String> bodyParams(HttpExchange ex) throws IOException {
        byte[] body = ex.getRequestBody().readAllBytes();
        String raw = new String(body, StandardCharsets.UTF_8).trim();
        Map<String, String> out = new HashMap<>();
        if (raw.startsWith("{")) {
            JsonObject o = JsonParser.parseString(raw).getAsJsonObject();
            if (o.has("url")) out.put("url", o.get("url").getAsString());
            if (o.has("referer") && !o.get("referer").isJsonNull()) out.put("referer", o.get("referer").getAsString());
            return out;
        }
        parseInto(raw, out);
        return out;
    }

    private static void parseInto(String q, Map<String, String> out) {
        for (String pair : q.split("&")) {
            int eq = pair.indexOf('=');
            if (eq <= 0) continue;
            String k = URLDecoder.decode(pair.substring(0, eq), StandardCharsets.UTF_8);
            String v = URLDecoder.decode(pair.substring(eq + 1), StandardCharsets.UTF_8);
            out.put(k, v);
        }
    }

    private static String escape(String s) {
        return s == null ? "" : s.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", " ");
    }

    private static void send(HttpExchange ex, int status, String json) throws IOException {
        ex.getResponseHeaders().set("Content-Type", "application/json; charset=utf-8");
        ex.getResponseHeaders().set("Cache-Control", "no-store");
        ex.getResponseHeaders().set("Access-Control-Allow-Origin", "*");
        byte[] bytes = json.getBytes(StandardCharsets.UTF_8);
        ex.sendResponseHeaders(status, bytes.length);
        try (OutputStream os = ex.getResponseBody()) {
            os.write(bytes);
        }
    }
}
