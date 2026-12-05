package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * NetflyBridge — the JVM process that the Rust shell spawns on Windows/macOS/Linux.
 *
 * <p>Protocol: one JSON object per line on stdin → one JSON object per line on stdout.
 * stderr is left for logs and traces (Rust inherits it and forwards to its own logger).
 *
 * <p>Supported actions:
 * <pre>
 *   { "action": "health" }
 *   { "action": "invoke",
 *     "pluginPath": "/path/to/plugin.cs3",
 *     "className":  "com.example.MyPlugin",
 *     "method":     "search",
 *     "args":       { "query": "...", "page": 1 } }
 * </pre>
 */
public final class NetflyBridge {

    private static final Gson GSON = new GsonBuilder().serializeNulls().create();
    private static final AtomicBoolean ALIVE = new AtomicBoolean(true);

    public static void main(String[] args) throws IOException {
        // Flush stdout after every write; Rust reads line by line and would
        // block forever on a write that stays in the BufferedWriter's buffer.
        PrintStream out = new PrintStream(
                new BufferedOutputStream(System.out), true /* autoFlush */, StandardCharsets.UTF_8);
        BufferedReader in = new BufferedReader(
                new InputStreamReader(System.in, StandardCharsets.UTF_8));

        // Warm the class-hierarchy oracle in the background so the first
        // actual plugin call does not pay the whole startup cost.
        PluginLoader.warmUp();

        log("NetflyBridge ready");

        String line;
        while (ALIVE.get() && (line = in.readLine()) != null) {
            if (line.isBlank()) continue;
            String response = handleRequest(line);
            out.println(response);
        }
    }

    // ------------------------------------------------------------------ //
    //  Request dispatch                                                     //
    // ------------------------------------------------------------------ //

    private static String handleRequest(String rawLine) {
        try {
            JsonObject req = GSON.fromJson(rawLine, JsonObject.class);
            String id     = opt(req, "id");
            String action = opt(req, "action");

            JsonObject result = switch (action == null ? "" : action) {
                case "health" -> handleHealth();
                case "invoke" -> handleInvoke(req);
                case "quit"  -> { ALIVE.set(false); yield ok(id, null); }
                default      -> error(id, "UNKNOWN_ACTION", "Unknown action: " + action, null);
            };
            if (!result.has("id") && id != null) result.addProperty("id", id);
            return GSON.toJson(result);

        } catch (Exception ex) {
            JsonObject err = error(null, "INTERNAL", ex.getMessage(), stackTrace(ex));
            return GSON.toJson(err);
        }
    }

    private static JsonObject handleHealth() {
        JsonObject data = new JsonObject();
        data.addProperty("jvmVersion", System.getProperty("java.version"));
        data.addProperty("os", System.getProperty("os.name"));
        data.addProperty("dex2jvmAvailable", PluginLoader.isDex2jvmAvailable());
        return ok(null, data);
    }

    private static JsonObject handleInvoke(JsonObject req) {
        String pluginPath = req.has("pluginPath") ? req.get("pluginPath").getAsString() : null;
        String className  = req.has("className")  ? req.get("className").getAsString()  : null;
        String method     = req.has("method")     ? req.get("method").getAsString()     : null;
        JsonElement args  = req.has("args")       ? req.get("args")                     : null;
        String id         = opt(req, "id");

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

    // ------------------------------------------------------------------ //
    //  Helpers                                                              //
    // ------------------------------------------------------------------ //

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
