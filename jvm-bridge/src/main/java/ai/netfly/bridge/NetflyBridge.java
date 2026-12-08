package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * NetflyBridge — JVM process spawned by the Rust shell on desktop.
 * Protocol: one JSON object per stdin line, one JSON object per stdout line.
 */
public final class NetflyBridge {

    private static final Gson GSON = new GsonBuilder().serializeNulls().create();
    private static final AtomicBoolean ALIVE = new AtomicBoolean(true);

    public static void main(String[] args) throws IOException {
        /*
         * Keep a private reference to the original stdout for the JSONL protocol,
         * then redirect process-wide System.out to stderr. CloudStream and plugin
         * code use println/loggers that write to stdout; without this separation a
         * line such as "INFO PluginInstance: Adding …" appears before the JSON and
         * makes the Rust/CI JSON parser fail even though load() succeeded.
         */
        PrintStream protocolOut = new PrintStream(
                new BufferedOutputStream(System.out), true, StandardCharsets.UTF_8);
        PrintStream diagnosticOut = new PrintStream(
                new BufferedOutputStream(System.err), true, StandardCharsets.UTF_8);
        System.setOut(diagnosticOut);

        BufferedReader in = new BufferedReader(
                new InputStreamReader(System.in, StandardCharsets.UTF_8));

        PluginLoader.warmUp();
        log("NetflyBridge ready");

        String line;
        while (ALIVE.get() && (line = in.readLine()) != null) {
            if (line.isBlank()) continue;
            protocolOut.println(handleRequest(line));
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
                case "invoke" -> handleInvoke(req);
                case "quit" -> { ALIVE.set(false); yield ok(id, null); }
                default -> error(id, "UNKNOWN_ACTION", "Unknown action: " + action, null);
            };
            if (!result.has("id") && id != null) result.addProperty("id", id);
            return GSON.toJson(result);
        } catch (Exception ex) {
            return GSON.toJson(error(null, "INTERNAL", ex.getMessage(), stackTrace(ex)));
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
        if (pluginPath == null || pluginPath.isBlank()) {
            return error(id, "MISSING_PARAMS", "inspect requires pluginPath", null);
        }
        return ok(id, GSON.toJsonTree(PluginLoader.inspect(pluginPath)));
    }

    /** Loads the .cs3, executes Plugin.load(), then calls provider.search(query). */
    private static JsonObject handleSearch(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String entryClass = req.has("className") ? req.get("className").getAsString() : null;
        String provider = req.has("provider") ? req.get("provider").getAsString() : null;
        String query = req.has("query") ? req.get("query").getAsString() : null;
        String id = opt(req, "id");

        if (pluginPath == null || pluginPath.isBlank() || query == null || query.isBlank()) {
            return error(id, "MISSING_PARAMS", "search requires pluginPath and query", null);
        }
        if (entryClass == null || entryClass.isBlank()) {
            entryClass = PluginLoader.manifestClass(pluginPath);
        }
        if (entryClass == null || entryClass.isBlank()) {
            return error(id, "INVALID_PLUGIN", "manifest.json has no pluginClassName", null);
        }
        return ok(id, GSON.toJsonTree(PluginExecutor.search(
                pluginPath, entryClass, provider, query)));
    }

    private static JsonObject handleInvoke(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String className = req.has("className") ? req.get("className").getAsString() : null;
        String method = req.has("method") ? req.get("method").getAsString() : null;
        JsonElement args = req.has("args") ? req.get("args") : null;
        String id = opt(req, "id");

        if (pluginPath == null || className == null || method == null) {
            return error(id, "MISSING_PARAMS",
                    "invoke requires pluginPath, className, and method", null);
        }
        try {
            Object result = PluginLoader.invoke(pluginPath, className, method, args);
            return ok(id, GSON.toJsonTree(result));
        } catch (PluginLoader.PluginException pe) {
            return error(id, pe.code(), pe.getMessage(), pe.details());
        }
    }

    static JsonObject ok(String id, JsonElement result) {
        JsonObject o = new JsonObject();
        o.addProperty("ok", true);
        if (id != null) o.addProperty("id", id);
        o.add("result", result != null ? result : com.google.gson.JsonNull.INSTANCE);
        return o;
    }

    static JsonObject error(String id, String code, String message, String details) {
        JsonObject err = new JsonObject();
        err.addProperty("code", code);
        err.addProperty("message", message);
        if (details != null) err.addProperty("details", details);
        JsonObject o = new JsonObject();
        o.addProperty("ok", false);
        if (id != null) o.addProperty("id", id);
        o.add("error", err);
        return o;
    }

    private static String opt(JsonObject o, String key) {
        return o.has(key) && !o.get(key).isJsonNull() ? o.get(key).getAsString() : null;
    }

    private static String stackTrace(Throwable t) {
        StringWriter sw = new StringWriter();
        t.printStackTrace(new PrintWriter(sw));
        return sw.toString();
    }

    static void log(String msg) {
        System.err.println("[NetflyBridge] " + msg);
    }
}
