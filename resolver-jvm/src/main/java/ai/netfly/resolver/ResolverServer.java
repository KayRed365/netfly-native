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
