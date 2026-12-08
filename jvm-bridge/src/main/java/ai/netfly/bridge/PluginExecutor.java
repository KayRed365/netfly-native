package ai.netfly.bridge;

import com.lagradost.cloudstream3.APIHolder;
import com.lagradost.cloudstream3.MainAPI;

import java.io.PrintWriter;
import java.io.StringWriter;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Runs a real .cs3 plugin: instantiates its entry class, calls {@code load()}
 * so it registers its providers, then calls {@code search(query)} on one of
 * them and converts the result to plain maps the Rust side can serialise.
 *
 * <p>Everything is reported as data, including failures, so CI can print the
 * exact class or method that is still missing instead of dying.
 */
final class PluginExecutor {

    private PluginExecutor() {}

    /**
     * Loads the plugin and returns the providers it registered.
     *
     * @param cs3Path path of the .cs3 on disk
     * @param entryClass value of manifest.pluginClassName
     */
    static Map<String, Object> loadPlugin(String cs3Path, String entryClass) {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("pluginClassName", entryClass);

        int before = APIHolder.allProviders.size();
        try {
            ClassLoader loader = PluginLoader.sessionFor(cs3Path).loader();
            Class<?> cls = loader.loadClass(entryClass);
            Object instance = cls.getDeclaredConstructor().newInstance();

            // filename is what registerMainAPI stamps onto each provider.
            try {
                Field f = findField(cls, "filename");
                if (f != null) { f.setAccessible(true); f.set(instance, cs3Path); }
            } catch (Exception ignored) {}

            out.put("instantiated", true);

            Method load = SuspendCaller.find(cls, "load", 0);
            if (load == null) {
                out.put("stage", "load");
                out.put("ok", false);
                out.put("error", "no load() method on " + entryClass);
                return out;
            }
            SuspendCaller.call(instance, load);
            out.put("stage", "loaded");

            List<Map<String, Object>> providers = new ArrayList<>();
            for (int i = before; i < APIHolder.allProviders.size(); i++) {
                MainAPI api = APIHolder.allProviders.get(i);
                Map<String, Object> p = new LinkedHashMap<>();
                p.put("name", api.name);
                p.put("mainUrl", api.mainUrl);
                p.put("lang", api.lang);
                p.put("className", api.getClass().getName());
                p.put("hasMainPage", api.hasMainPage);
                providers.add(p);
            }
            out.put("providers", providers);
            out.put("providerCount", providers.size());
            out.put("extractorCount", APIHolder.extractorApis.size());
            out.put("ok", true);
        } catch (Throwable t) {
            fail(out, "load", t);
        }
        return out;
    }

    /**
     * Loads the plugin, then runs {@code search(query)} on the provider whose
     * name matches {@code providerName} (or the first one when null).
     */
    static Map<String, Object> search(String cs3Path, String entryClass,
                                      String providerName, String query) {
        Map<String, Object> out = loadPlugin(cs3Path, entryClass);
        if (!Boolean.TRUE.equals(out.get("ok"))) return out;

        MainAPI target = null;
        for (MainAPI api : APIHolder.allProviders) {
            if (providerName == null || providerName.equalsIgnoreCase(api.name)) { target = api; break; }
        }
        if (target == null) {
            out.put("stage", "search");
            out.put("ok", false);
            out.put("error", "no provider named " + providerName);
            return out;
        }
        out.put("searchProvider", target.name);
        out.put("query", query);

        try {
            Class<?> cls = target.getClass();
            // CloudStream has two shapes in the wild: search(query) and
            // search(query, page). Try the two-arg one first, it is the newer.
            Method m = SuspendCaller.find(cls, "search", 2);
            Object raw;
            long t0 = System.currentTimeMillis();
            if (m != null) {
                raw = SuspendCaller.call(target, m, query, 1);
            } else {
                m = SuspendCaller.find(cls, "search", 1);
                if (m == null) {
                    out.put("stage", "search");
                    out.put("ok", false);
                    out.put("error", "provider has no search(String[,int]) method");
                    return out;
                }
                raw = SuspendCaller.call(target, m, query);
            }
            out.put("searchMs", System.currentTimeMillis() - t0);
            out.put("rawType", raw == null ? null : raw.getClass().getName());

            List<Map<String, Object>> results = describeResults(raw);
            out.put("results", results);
            out.put("resultCount", results.size());
            out.put("stage", "searched");
            out.put("ok", true);
        } catch (Throwable t) {
            fail(out, "search", t);
        }
        return out;
    }

    // ------------------------------------------------------------------ //

    /**
     * Turns whatever search() returned into plain maps. Providers return a
     * List directly, or a wrapper object holding one, so both are handled by
     * reflection rather than by assuming a single shape.
     */
    private static List<Map<String, Object>> describeResults(Object raw) {
        List<Map<String, Object>> out = new ArrayList<>();
        if (raw == null) return out;

        Object listLike = raw;
        if (!(raw instanceof Iterable)) {
            for (String name : new String[]{"getList", "getItems", "getResults", "component1"}) {
                try {
                    Method g = raw.getClass().getMethod(name);
                    g.setAccessible(true);
                    Object v = g.invoke(raw);
                    if (v instanceof Iterable) { listLike = v; break; }
                } catch (Exception ignored) {}
            }
        }
        if (!(listLike instanceof Iterable<?> it)) return out;

        for (Object item : it) {
            if (item == null) continue;
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("type", item.getClass().getSimpleName());
            m.put("name", readString(item, "getName", "name"));
            m.put("url", readString(item, "getUrl", "url"));
            m.put("posterUrl", readString(item, "getPosterUrl", "posterUrl"));
            out.add(m);
            if (out.size() >= 25) break;
        }
        return out;
    }

    private static String readString(Object target, String getter, String field) {
        try {
            Method g = target.getClass().getMethod(getter);
            g.setAccessible(true);
            Object v = g.invoke(target);
            if (v != null) return String.valueOf(v);
        } catch (Exception ignored) {}
        try {
            Field f = findField(target.getClass(), field);
            if (f != null) { f.setAccessible(true); Object v = f.get(target); if (v != null) return String.valueOf(v); }
        } catch (Exception ignored) {}
        return null;
    }

    private static Field findField(Class<?> cls, String name) {
        Class<?> c = cls;
        while (c != null && c != Object.class) {
            try { return c.getDeclaredField(name); } catch (NoSuchFieldException ignored) {}
            c = c.getSuperclass();
        }
        return null;
    }

    private static void fail(Map<String, Object> out, String stage, Throwable t) {
        out.put("stage", stage);
        out.put("ok", false);
        out.put("errorType", t.getClass().getName());
        out.put("error", String.valueOf(t.getMessage()));
        List<String> chain = new ArrayList<>();
        Throwable c = t.getCause();
        while (c != null && chain.size() < 5) {
            chain.add(c.getClass().getName() + ": " + c.getMessage());
            c = c.getCause();
        }
        out.put("causes", chain);
        if (t instanceof NoClassDefFoundError || t instanceof ClassNotFoundException) {
            out.put("missingClass", String.valueOf(t.getMessage()).replace('/', '.'));
        } else {
            for (Throwable x = t; x != null; x = x.getCause()) {
                if (x instanceof NoClassDefFoundError || x instanceof ClassNotFoundException) {
                    out.put("missingClass", String.valueOf(x.getMessage()).replace('/', '.'));
                    break;
                }
            }
        }
        StringWriter sw = new StringWriter();
        t.printStackTrace(new PrintWriter(sw));
        String trace = sw.toString();
        out.put("trace", trace.length() > 2500 ? trace.substring(0, 2500) : trace);
    }
}
