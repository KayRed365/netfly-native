package ai.netfly.resolver;

import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpServer;

import java.io.IOException;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.URLDecoder;
import java.nio.charset.StandardCharsets;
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
        int registrySize = ExtractorChain.registry().size();
        System.out.println("[resolver] registre library-jvm chargé : " + registrySize + " extracteurs");
        HttpServer server = HttpServer.create(new InetSocketAddress(PORT), 128);
        server.setExecutor(java.util.concurrent.Executors.newFixedThreadPool(Math.max(8, MAX_CONCURRENT * 2)));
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

    private static boolean acquire(HttpExchange ex) throws IOException {
        IN_FLIGHT.incrementAndGet();
        try {
            if (!GUARD.tryAcquire(45, java.util.concurrent.TimeUnit.SECONDS)) {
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
