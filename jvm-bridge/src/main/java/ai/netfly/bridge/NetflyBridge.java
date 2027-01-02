package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;

/** Netfly JVM bridge. Protocol: newline-delimited JSON on stdin/stdout. */
public final class NetflyBridge {
    private static final Gson GSON = new GsonBuilder().serializeNulls().create();
    private static final AtomicBoolean ALIVE = new AtomicBoolean(true);
    private static PrintStream PROTOCOL_OUT;
    private static final Object PROTOCOL_LOCK = new Object();

    /** Emit a non-final JSONL event while a request is still executing. */
    public static void emitEvent(Map<String, Object> event) {
        PrintStream out = PROTOCOL_OUT;
        if (out == null || event == null) return;
        synchronized (PROTOCOL_LOCK) {
            out.println(GSON.toJson(event));
        }
    }

    public static void main(String[] args) throws IOException {
        PROTOCOL_OUT = new PrintStream(new BufferedOutputStream(System.out), true, StandardCharsets.UTF_8);
        PrintStream diagnostics = new PrintStream(new BufferedOutputStream(System.err), true, StandardCharsets.UTF_8);
        System.setOut(diagnostics);
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        PluginLoader.warmUp();
        // PID sur stderr uniquement : le protocole stdout reste du JSONL pur.
        // Le pid permet de corréler, côté Rust, chaque (re)démarrage avec les
        // octets effectivement reçus (phase 5.13 OBJECTIF 2).
        log("NetflyBridge ready (pid=" + ProcessHandle.current().pid()
                + ", protocol=JSONL-on-stdout, diagnostics=stderr)");
        String line;
        while (ALIVE.get() && (line = in.readLine()) != null) {
            if (!line.isBlank()) {
                String response = handleRequest(line);
                synchronized (PROTOCOL_LOCK) {
                    PROTOCOL_OUT.println(response);
                }
            }
        }
    }

    private static String handleRequest(String rawLine) {
        try {
            JsonObject req = GSON.fromJson(rawLine, JsonObject.class);
            String id = opt(req, "id");
            String action = opt(req, "action");
            JsonObject result = switch (action == null ? "" : action) {
                case "health" -> handleHealth();
                case "inspect" -> handleInspect(req);
                case "search" -> handleSearch(req);
                case "searchMany" -> handleSearchMany(req);
                case "load" -> handleLoad(req);
                case "loadLinks" -> handleLoadLinks(req);
                case "extractUrl" -> handleExtractUrl(req);
                case "invoke" -> handleInvoke(req);
                case "quit" -> { ALIVE.set(false); yield ok(id, null); }
                default -> error(id, "UNKNOWN_ACTION", "Unknown action: " + action, null);
            };
            if (!result.has("id") && id != null) result.addProperty("id", id);
            return GSON.toJson(result);
        } catch (Throwable ex) {
            // Throwable, pas seulement Exception : sur le JRE jlink embarqué,
            // une classe manquante (module absent, ex. jdk.crypto.ec) produit
            // un NoClassDefFoundError — un Error, pas une Exception. Avant ce
            // correctif l'Error sortait de main(), TUAIT le processus et
            // déclenchait le cycle redémarrage ×3 -> échec définitif ->
            // extracteurs désactivés. Désormais l'erreur voyage dans
            // l'enveloppe {ok:false} et le pont SURVIT.
            String msg = ex.getClass().getName()
                    + (ex.getMessage() != null ? ": " + ex.getMessage() : "");
            return GSON.toJson(error(null, "INTERNAL", msg, stackTrace(ex)));
        }
    }

    private static JsonObject handleHealth() {
        JsonObject data = new JsonObject();
        data.addProperty("jvmVersion", System.getProperty("java.version"));
        data.addProperty("os", System.getProperty("os.name"));
        data.addProperty("dex2jvmAvailable", PluginLoader.isDex2jvmAvailable());
        return ok(null, data);
    }

    private static JsonObject handleInspect(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String id = opt(req, "id");
        if (pluginPath == null || pluginPath.isBlank()) return error(id, "MISSING_PARAMS", "inspect requires pluginPath", null);
        return ok(id, GSON.toJsonTree(PluginLoader.inspect(pluginPath)));
    }

    private static JsonObject handleSearch(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String entryClass = req.has("className") ? req.get("className").getAsString() : null;
        String provider = req.has("provider") ? req.get("provider").getAsString() : null;
        String query = req.has("query") ? req.get("query").getAsString() : null;
        String id = opt(req, "id");
        if (pluginPath == null || pluginPath.isBlank() || query == null || query.isBlank()) return error(id, "MISSING_PARAMS", "search requires pluginPath and query", null);
        if (entryClass == null || entryClass.isBlank()) entryClass = PluginLoader.manifestClass(pluginPath);
        if (entryClass == null || entryClass.isBlank()) return error(id, "INVALID_PLUGIN", "manifest.json has no pluginClassName", null);
        return ok(id, GSON.toJsonTree(PluginExecutor.search(pluginPath, entryClass, provider, query)));
    }

    private static JsonObject handleSearchMany(JsonObject req) {
        String id = opt(req, "id");
        String query = opt(req, "query");
        JsonArray plugins = req.has("plugins") && req.get("plugins").isJsonArray() ? req.getAsJsonArray("plugins") : null;
        long timeoutMs = req.has("timeoutMs") ? req.get("timeoutMs").getAsLong() : 5000L;
        timeoutMs = Math.max(500L, Math.min(timeoutMs, 30000L));
        if (plugins == null || plugins.isEmpty() || query == null || query.isBlank()) return error(id, "MISSING_PARAMS", "searchMany requires plugins[] and query", null);
        var result = ParallelPluginSearch.search(plugins, query, timeoutMs, event -> {
            synchronized (PROTOCOL_OUT) { PROTOCOL_OUT.println(GSON.toJson(event)); }
        });
        return ok(id, GSON.toJsonTree(result));
    }

    private static JsonObject handleLoad(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String entryClass = req.has("className") ? req.get("className").getAsString() : null;
        String provider = req.has("provider") ? req.get("provider").getAsString() : null;
        String url = req.has("url") ? req.get("url").getAsString() : null;
        String id = opt(req, "id");
        if (pluginPath == null || pluginPath.isBlank() || url == null || url.isBlank()) return error(id, "MISSING_PARAMS", "load requires pluginPath and url", null);
        if (entryClass == null || entryClass.isBlank()) entryClass = PluginLoader.manifestClass(pluginPath);
        if (entryClass == null || entryClass.isBlank()) return error(id, "INVALID_PLUGIN", "manifest.json has no pluginClassName", null);
        return ok(id, GSON.toJsonTree(LoadResolver.load(pluginPath, entryClass, provider, url)));
    }

    private static JsonObject handleLoadLinks(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String entryClass = req.has("className") ? req.get("className").getAsString() : null;
        String provider = req.has("provider") ? req.get("provider").getAsString() : null;
        String data = req.has("data") ? req.get("data").getAsString() : null;
        String id = opt(req, "id");
        if (pluginPath == null || pluginPath.isBlank() || data == null || data.isBlank()) return error(id, "MISSING_PARAMS", "loadLinks requires pluginPath and data", null);
        if (entryClass == null || entryClass.isBlank()) entryClass = PluginLoader.manifestClass(pluginPath);
        if (entryClass == null || entryClass.isBlank()) return error(id, "INVALID_PLUGIN", "manifest.json has no pluginClassName", null);
        return ok(id, GSON.toJsonTree(LinkExtractor.loadLinks(pluginPath, entryClass, provider, data)));
    }

    private static JsonObject handleExtractUrl(JsonObject req) {
        String url = req.has("url") ? req.get("url").getAsString() : null;
        String referer = req.has("referer") && !req.get("referer").isJsonNull() ? req.get("referer").getAsString() : null;
        String id = opt(req, "id");
        if (url == null || url.isBlank()) return error(id, "MISSING_PARAMS", "extractUrl requires url", null);
        return ok(id, GSON.toJsonTree(LinkExtractor.extractUrl(url, referer)));
    }

    private static JsonObject handleInvoke(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String className = req.has("className") ? req.get("className").getAsString() : null;
        String method = req.has("method") ? req.get("method").getAsString() : null;
        JsonElement args = req.has("args") ? req.get("args") : null;
        String id = opt(req, "id");
        if (pluginPath == null || className == null || method == null) return error(id, "MISSING_PARAMS", "invoke requires pluginPath, className, and method", null);
        try { return ok(id, GSON.toJsonTree(PluginLoader.invoke(pluginPath, className, method, args))); }
        catch (PluginLoader.PluginException pe) { return error(id, pe.code(), pe.getMessage(), pe.details()); }
    }

    static JsonObject ok(String id, JsonElement result) {
        JsonObject o = new JsonObject(); o.addProperty("ok", true); if (id != null) o.addProperty("id", id);
        o.add("result", result != null ? result : com.google.gson.JsonNull.INSTANCE); return o;
    }
    static JsonObject error(String id, String code, String message, String details) {
        JsonObject err = new JsonObject(); err.addProperty("code", code); err.addProperty("message", message); if (details != null) err.addProperty("details", details);
        JsonObject o = new JsonObject(); o.addProperty("ok", false); if (id != null) o.addProperty("id", id); o.add("error", err); return o;
    }
    private static String opt(JsonObject o, String key) { return o.has(key) && !o.get(key).isJsonNull() ? o.get(key).getAsString() : null; }
    private static String stackTrace(Throwable t) {
        StringWriter sw = new StringWriter();
        t.printStackTrace(new PrintWriter(sw));
        String s = sw.toString();
        // Un NoClassDefFoundError caché au fond d'une coroutine okhttp peut
        // produire des centaines de frames : plafonner l'enveloppe pour que la
        // ligne du protocole reste raisonnable.
        return s.length() > 8000 ? s.substring(0, 8000) + "...[truncated]" : s;
    }
    static void log(String msg) { System.err.println("[NetflyBridge] " + msg); }
}
