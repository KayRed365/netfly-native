package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.time.Instant;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;

/** Executes active CloudStream providers concurrently and streams each result as it arrives. */
final class ParallelPluginSearch {
    private static final Gson GSON = new GsonBuilder().serializeNulls().create();
    private static final long TTL_MS = TimeUnit.HOURS.toMillis(1);
    private static final ConcurrentHashMap<String, CacheEntry> CACHE = new ConcurrentHashMap<>();

    private ParallelPluginSearch() {}

    static Map<String, Object> search(JsonArray plugins, String query, long timeoutMs,
                                      Consumer<JsonObject> events) {
        long started = System.currentTimeMillis();
        int workers = Math.max(1, Math.min(plugins.size(), 16));
        ExecutorService executor = Executors.newFixedThreadPool(workers);
        List<CompletableFuture<Map<String, Object>>> futures = new ArrayList<>();

        for (JsonElement element : plugins) {
            JsonObject plugin = element.getAsJsonObject();
            CompletableFuture<Map<String, Object>> future = CompletableFuture
                .supplyAsync(() -> searchOne(plugin, query), executor)
                .completeOnTimeout(timeout(plugin, query, timeoutMs), timeoutMs, TimeUnit.MILLISECONDS)
                .exceptionally(error -> failure(plugin, query, error));
            future.thenAccept(result -> events.accept(event("plugin-result", result)));
            futures.add(future);
        }

        CompletableFuture.allOf(futures.toArray(CompletableFuture[]::new)).join();
        executor.shutdownNow();

        List<Map<String, Object>> pluginResults = new ArrayList<>();
        List<Map<String, Object>> allResults = new ArrayList<>();
        for (CompletableFuture<Map<String, Object>> future : futures) {
            Map<String, Object> result = future.join();
            pluginResults.add(result);
            Object value = result.get("results");
            if (value instanceof List<?> list) {
                for (Object row : list) if (row instanceof Map<?, ?> map) {
                    @SuppressWarnings("unchecked") Map<String, Object> item = new LinkedHashMap<>((Map<String, Object>) map);
                    item.put("plugin", result.get("plugin"));
                    item.put("provider", result.get("provider"));
                    allResults.add(item);
                }
            }
        }

        Map<String, Object> summary = new LinkedHashMap<>();
        summary.put("stage", "parallel-searched");
        summary.put("ok", true);
        summary.put("query", query);
        summary.put("pluginCount", plugins.size());
        summary.put("elapsedMs", System.currentTimeMillis() - started);
        summary.put("resultCount", allResults.size());
        summary.put("plugins", pluginResults);
        summary.put("results", allResults);
        return summary;
    }

    private static Map<String, Object> searchOne(JsonObject plugin, String query) {
        String path = string(plugin, "pluginPath");
        String entry = string(plugin, "className");
        String provider = string(plugin, "provider");
        String label = string(plugin, "name");
        if (label == null || label.isBlank()) label = path;
        // Phase 5.13 : le PWA desktop n'envoie que {pluginPath, name}
        // (native-sources.ts) — className ABSENT. Avant ce correctif on
        // appelait PluginExecutor.search(path, null, ...) -> loadClass(null)
        // -> NullPointerException -> TOUTE recherche desktop renvoyait 0
        // résultat (et le cache ne retenait que les ok, donc l'échec
        // répétait à chaque frappe). Retomber sur le manifest.json du .cs3,
        // exactement comme le fait handleSearch pour l'action "search".
        if (path == null || path.isBlank()) {
            Map<String, Object> value = new LinkedHashMap<>();
            value.put("ok", false);
            value.put("stage", "load");
            value.put("error", "searchMany plugin entry without pluginPath");
            value.put("results", Collections.emptyList());
            return value;
        }
        if (entry == null || entry.isBlank()) entry = PluginLoader.manifestClass(path);
        if (entry == null || entry.isBlank()) {
            Map<String, Object> value = new LinkedHashMap<>();
            value.put("ok", false);
            value.put("stage", "load");
            value.put("error", "manifest.json has no pluginClassName: " + path);
            value.put("results", Collections.emptyList());
            return value;
        }
        String key = sha256(path + "\n" + entry + "\n" + provider + "\n" + query.toLowerCase());
        CacheEntry cached = CACHE.get(key);
        if (cached != null && System.currentTimeMillis() - cached.createdAt < TTL_MS) {
            Map<String, Object> copy = new LinkedHashMap<>(cached.value);
            copy.put("cached", true);
            return copy;
        }

        long started = System.currentTimeMillis();
        Map<String, Object> value = PluginExecutor.search(path, entry, provider, query);
        value.put("plugin", label);
        value.put("provider", value.getOrDefault("searchProvider", provider));
        value.put("cached", false);
        value.put("elapsedMs", System.currentTimeMillis() - started);
        if (Boolean.TRUE.equals(value.get("ok"))) CACHE.put(key, new CacheEntry(System.currentTimeMillis(), new LinkedHashMap<>(value)));
        return value;
    }

    private static Map<String, Object> timeout(JsonObject plugin, String query, long timeoutMs) {
        Map<String, Object> value = new LinkedHashMap<>();
        value.put("ok", false);
        value.put("stage", "timeout");
        value.put("plugin", string(plugin, "name"));
        value.put("query", query);
        value.put("timeoutMs", timeoutMs);
        value.put("results", Collections.emptyList());
        return value;
    }

    private static Map<String, Object> failure(JsonObject plugin, String query, Throwable error) {
        Map<String, Object> value = new LinkedHashMap<>();
        value.put("ok", false);
        value.put("stage", "failed");
        value.put("plugin", string(plugin, "name"));
        value.put("query", query);
        value.put("error", String.valueOf(error));
        value.put("results", Collections.emptyList());
        return value;
    }

    private static JsonObject event(String type, Map<String, Object> data) {
        JsonObject event = new JsonObject();
        event.addProperty("event", type);
        event.addProperty("timestamp", Instant.now().toString());
        event.add("data", GSON.toJsonTree(data));
        return event;
    }

    private static String string(JsonObject object, String key) {
        return object.has(key) && !object.get(key).isJsonNull() ? object.get(key).getAsString() : null;
    }

    private static String sha256(String value) {
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(value.getBytes(StandardCharsets.UTF_8));
            StringBuilder out = new StringBuilder();
            for (byte b : digest) out.append(String.format("%02x", b));
            return out.toString();
        } catch (Exception error) { return Integer.toHexString(value.hashCode()); }
    }

    private record CacheEntry(long createdAt, Map<String, Object> value) {}
}
