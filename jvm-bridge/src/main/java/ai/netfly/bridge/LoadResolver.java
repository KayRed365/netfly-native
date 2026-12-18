package ai.netfly.bridge;

import com.lagradost.cloudstream3.MainAPI;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * The missing middle step between search() and loadLinks().
 *
 * <p>search("Vikings") returns a SHOW url. loadLinks() does not take that url:
 * it takes an opaque `data` string that identifies one playable item. The
 * provider produces it in {@code suspend fun load(url): LoadResponse?}:
 *
 * <ul>
 *   <li>a movie answers a MovieLoadResponse whose {@code dataUrl} is the
 *       string to feed to loadLinks();</li>
 *   <li>a series answers a TvSeriesLoadResponse holding a list of Episode,
 *       each carrying its own {@code data}.</li>
 * </ul>
 *
 * <p>Everything is read by reflection so we never depend on the concrete
 * response subclass a given plugin decided to return.
 */
public final class LoadResolver {
    private LoadResolver() {}

    public static Map<String, Object> load(String cs3Path, String entryClass, String providerName, String url) {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("stage", "load");
        out.put("url", url);
        Map<String, Object> loaded = PluginExecutor.loadPlugin(cs3Path, entryClass);
        if (!Boolean.TRUE.equals(loaded.get("ok"))) return loaded;
        MainAPI target = PluginExecutor.providerNamed(providerName);
        if (target == null) { out.put("ok", false); out.put("error", "no provider registered by load()"); return out; }
        out.put("provider", target.getName());
        try {
            Method m = SuspendCaller.find(target.getClass(), "load", 1);
            if (m == null) { out.put("ok", false); out.put("error", "provider has no load(String)"); return out; }
            long t0 = System.currentTimeMillis();
            Object response = SuspendCaller.call(target, m, url);
            out.put("loadMs", System.currentTimeMillis() - t0);
            if (response == null) { out.put("ok", false); out.put("error", "load() returned null"); return out; }
            out.put("responseType", response.getClass().getSimpleName());
            out.put("title", str(response, "getName"));
            out.put("year", str(response, "getYear"));

            String movieData = str(response, "getDataUrl");
            if (movieData != null && !movieData.isBlank()) {
                out.put("kind", "movie");
                out.put("playableData", movieData);
            }

            List<Map<String, Object>> episodes = readEpisodes(response);
            if (!episodes.isEmpty()) {
                out.put("kind", "series");
                out.put("episodes", episodes);
                out.put("episodeCount", episodes.size());
                if (!out.containsKey("playableData")) {
                    Object first = episodes.get(0).get("data");
                    if (first != null) out.put("playableData", String.valueOf(first));
                }
            }
            out.put("ok", out.containsKey("playableData"));
            if (!out.containsKey("playableData")) out.put("error", "load() gave neither dataUrl nor episodes");
        } catch (Throwable t) {
            out.put("ok", false);
            out.put("errorType", t.getClass().getName());
            out.put("error", String.valueOf(t.getMessage()));
            for (Throwable x = t; x != null; x = x.getCause()) {
                if (x instanceof NoClassDefFoundError || x instanceof ClassNotFoundException) {
                    out.put("missingClass", String.valueOf(x.getMessage()).replace('/', '.'));
                    break;
                }
            }
        }
        return out;
    }

    private static List<Map<String, Object>> readEpisodes(Object response) {
        List<Map<String, Object>> out = new ArrayList<>();
        Object raw = null;
        for (String getter : new String[]{"getEpisodes", "getItems"}) {
            try { Method g = response.getClass().getMethod(getter); g.setAccessible(true); raw = g.invoke(response); }
            catch (Exception ignored) { continue; }
            if (raw != null) break;
        }
        if (raw instanceof Map<?, ?> byType) {
            for (Object v : byType.values()) { collect(v, out); if (!out.isEmpty()) break; }
            return out;
        }
        collect(raw, out);
        return out;
    }

    private static void collect(Object listLike, List<Map<String, Object>> out) {
        if (!(listLike instanceof Iterable<?> it)) return;
        for (Object ep : it) {
            if (ep == null) continue;
            Map<String, Object> row = new LinkedHashMap<>();
            row.put("name", str(ep, "getName"));
            row.put("season", str(ep, "getSeason"));
            row.put("episode", str(ep, "getEpisode"));
            row.put("data", str(ep, "getData"));
            if (row.get("data") != null) out.add(row);
            if (out.size() >= 60) break;
        }
    }

    private static String str(Object target, String getter) {
        try { Method g = target.getClass().getMethod(getter); g.setAccessible(true); Object v = g.invoke(target); return v == null ? null : String.valueOf(v); }
        catch (Exception ignored) { return null; }
    }
}
