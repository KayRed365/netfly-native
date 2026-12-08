package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.JsonObject;
import com.lagradost.cloudstream3.MainAPI;

import java.io.InputStream;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

/**
 * Clone Site: repoint a provider's base domain to a live mirror without
 * recompiling its .cs3.
 *
 * <p>CloudStream providers declare {@code open var mainUrl: String}, which
 * Kotlin compiles to {@code getMainUrl()/setMainUrl(String)}. When a source's
 * domain dies and moves to a mirror, we call {@link #applyTo(MainAPI)} right
 * after {@code load()} registers the provider and before {@code search()} /
 * {@code loadLinks()}, so every URL the plugin builds from {@code mainUrl}
 * targets the live mirror.
 *
 * <p>The domain map is read, in priority order, from:
 * <ol>
 *   <li>the {@code NETFLY_REPOS_JSON} env var (a file path; CI refreshes it
 *       daily from R2),</li>
 *   <li>the bundled {@code /netfly-repos.json} resource (last known-good).</li>
 * </ol>
 *
 * <p><b>Limitation</b> (verified against the real NetMirror source): a provider
 * that discovers its API base dynamically rather than from {@code mainUrl} is
 * NOT fixed by Clone Site. NetMirror iterates a hardcoded base64 domain list
 * and resolves its base via {@code checknewtv.php}, ignoring {@code mainUrl}, so
 * overriding the domain here has no effect on its requests.
 */
final class CloneSite {
    private static final Map<String, String> OVERRIDES = new HashMap<>();
    private static volatile boolean loaded = false;

    private CloneSite() {}

    static synchronized void ensureLoaded() {
        if (loaded) return;
        loaded = true;
        String json = null;
        String env = System.getenv("NETFLY_REPOS_JSON");
        if (env != null && !env.isBlank()) {
            try { json = Files.readString(Path.of(env), StandardCharsets.UTF_8); }
            catch (Exception ignored) {}
        }
        if (json == null) {
            try (InputStream in = CloneSite.class.getResourceAsStream("/netfly-repos.json")) {
                if (in != null) json = new String(in.readAllBytes(), StandardCharsets.UTF_8);
            } catch (Exception ignored) {}
        }
        if (json != null) parse(json);
    }

    private static void parse(String json) {
        try {
            JsonObject root = new Gson().fromJson(json, JsonObject.class);
            if (root == null || !root.has("domains") || !root.get("domains").isJsonObject()) return;
            JsonObject domains = root.getAsJsonObject("domains");
            for (String name : domains.keySet()) {
                var el = domains.get(name);
                if (el == null || el.isJsonNull()) continue;
                String base = el.getAsString();
                if (base != null && !base.isBlank()) {
                    OVERRIDES.put(name.toLowerCase(Locale.ROOT), base.trim());
                }
            }
        } catch (Exception ignored) {}
    }

    /**
     * Apply a configured domain override to a provider.
     *
     * @return the base URL that was applied, or {@code null} when no override is
     *         configured for this provider or the setter is unavailable.
     */
    static String applyTo(MainAPI api) {
        if (api == null) return null;
        ensureLoaded();
        if (OVERRIDES.isEmpty()) return null;
        String name;
        try { name = api.getName(); } catch (Throwable t) { return null; }
        if (name == null) return null;
        String base = OVERRIDES.get(name.toLowerCase(Locale.ROOT));
        if (base == null) return null;
        Method set = findSetter(api.getClass());
        if (set == null) return null;
        try { set.setAccessible(true); set.invoke(api, base); return base; }
        catch (Throwable ignored) { return null; }
    }

    private static Method findSetter(Class<?> cls) {
        Class<?> c = cls;
        while (c != null && c != Object.class) {
            try { return c.getDeclaredMethod("setMainUrl", String.class); }
            catch (NoSuchMethodException ignored) {}
            c = c.getSuperclass();
        }
        return null;
    }
}
