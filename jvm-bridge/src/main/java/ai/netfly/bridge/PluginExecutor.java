package ai.netfly.bridge;

import com.lagradost.cloudstream3.APIHolder;
import com.lagradost.cloudstream3.MainAPI;

import java.io.PrintWriter;
import java.io.StringWriter;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** Loads a real .cs3 plugin, calls load(), then executes search(query). */
final class PluginExecutor {
    private PluginExecutor() {}

    static Map<String, Object> loadPlugin(String cs3Path, String entryClass) {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("pluginClassName", entryClass);
        int before = providers().size();
        try {
            ClassLoader loader = PluginLoader.sessionFor(cs3Path).loader();
            Class<?> cls = loader.loadClass(entryClass);
            Object instance = cls.getDeclaredConstructor().newInstance();
            try {
                Field f = findField(cls, "filename");
                if (f != null) { f.setAccessible(true); f.set(instance, cs3Path); }
            } catch (Exception ignored) {}
            out.put("instantiated", true);

            // Try load() with arity 0 first, then arity 1 (Context), then arity 2.
            boolean loaded = false;
            for (int arity : new int[]{0, 1, 2}) {
                Method load = SuspendCaller.find(cls, "load", arity);
                if (load == null) continue;
                try {
                    if (arity == 0) {
                        SuspendCaller.call(instance, load);
                    } else if (arity == 1) {
                        // load(Context) — pass a mock Context
                        SuspendCaller.call(instance, load, new android.content.Context());
                    } else {
                        SuspendCaller.call(instance, load, new android.content.Context(), null);
                    }
                    loaded = true;
                    break;
                } catch (Throwable t2) {
                    // try next arity
                }
            }
            if (!loaded) {
                // last-ditch: try invoking the first method named "load" regardless of params
                for (Method m : cls.getDeclaredMethods()) {
                    if (!"load".equals(m.getName())) continue;
                    m.setAccessible(true);
                    try {
                        Object[] args = new Object[m.getParameterCount()];
                        // fill Context slots
                        Class<?>[] types = m.getParameterTypes();
                        for (int i = 0; i < types.length; i++) {
                            String tn = types[i].getName();
                            if (tn.contains("Context")) args[i] = new android.content.Context();
                        }
                        m.invoke(instance, args);
                        loaded = true;
                        break;
                    } catch (Throwable ignored) {}
                }
            }
            if (!loaded) {
                out.put("stage", "load"); out.put("ok", false);
                out.put("error", "no load() method on " + entryClass); return out;
            }

            out.put("stage", "loaded");
            List<MainAPI> current = providers();
            List<Map<String, Object>> registered = new ArrayList<>();
            for (int i = before; i < current.size(); i++) {
                MainAPI api = current.get(i);
                Map<String, Object> p = new LinkedHashMap<>();
                p.put("name", api.getName());
                p.put("mainUrl", api.getMainUrl());
                p.put("lang", api.getLang());
                p.put("className", api.getClass().getName());
                p.put("hasMainPage", api.getHasMainPage());
                registered.add(p);
            }
            out.put("providers", registered);
            out.put("providerCount", registered.size());
            out.put("extractorCount", extractorCount());
            out.put("ok", true);
        } catch (Throwable t) { fail(out, "load", t); }
        return out;
    }

    static Map<String, Object> search(String cs3Path, String entryClass, String providerName, String query) {
        int before = providers().size();
        Map<String, Object> out = loadPlugin(cs3Path, entryClass);
        if (!Boolean.TRUE.equals(out.get("ok"))) return out;
        MainAPI target = null;
        List<MainAPI> current = providers();
        for (int i = before; i < current.size(); i++) {
            MainAPI api = current.get(i);
            if (providerName == null || providerName.isBlank() || providerName.equalsIgnoreCase(api.getName())) {
                target = api; break;
            }
        }
        if (target == null && !current.isEmpty()) {
            // fall back to the first registered provider regardless of name
            target = current.get(before);
        }
        if (target == null) {
            out.put("stage", "search"); out.put("ok", false);
            out.put("error", "no provider registered after load()"); return out;
        }
        out.put("searchProvider", target.getName()); out.put("query", query);
        try {
            Class<?> cls = target.getClass();
            Method m = SuspendCaller.find(cls, "search", 2);
            Object raw; long t0 = System.currentTimeMillis();
            if (m != null) raw = SuspendCaller.call(target, m, query, 1);
            else {
                m = SuspendCaller.find(cls, "search", 1);
                if (m == null) {
                    out.put("stage", "search"); out.put("ok", false);
                    out.put("error", "provider has no search(String[,int]) method"); return out;
                }
                raw = SuspendCaller.call(target, m, query);
            }
            out.put("searchMs", System.currentTimeMillis() - t0);
            out.put("rawType", raw == null ? null : raw.getClass().getName());
            List<Map<String, Object>> results = describeResults(raw);
            out.put("results", results); out.put("resultCount", results.size());
            out.put("stage", "searched"); out.put("ok", true);
        } catch (Throwable t) { fail(out, "search", t); }
        return out;
    }

    /** Official library-jvm exposes APIHolder as a Kotlin object. */
    @SuppressWarnings("unchecked")
    private static List<MainAPI> providers() {
        try {
            Object value = APIHolder.INSTANCE.getAllProviders();
            if (value instanceof List<?>) return (List<MainAPI>) value;
        } catch (Throwable ignored) {}
        return Collections.emptyList();
    }

    /** extractorApis is a top-level Kotlin property in utils/ExtractorApi.kt. */
    private static int extractorCount() {
        try {
            Class<?> kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt");
            Object value = kt.getMethod("getExtractorApis").invoke(null);
            if (value instanceof Collection<?> collection) return collection.size();
            Method size = value.getClass().getMethod("size");
            Object n = size.invoke(value);
            return n instanceof Number ? ((Number) n).intValue() : -1;
        } catch (Throwable ignored) { return -1; }
    }

    private static List<Map<String, Object>> describeResults(Object raw) {
        List<Map<String, Object>> out = new ArrayList<>(); if (raw == null) return out;
        Object listLike = raw;
        if (!(raw instanceof Iterable)) {
            for (String name : new String[]{"getList", "getItems", "getResults", "component1"}) {
                try { Method g = raw.getClass().getMethod(name); g.setAccessible(true); Object v = g.invoke(raw); if (v instanceof Iterable) { listLike = v; break; } }
                catch (Exception ignored) {}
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
            out.add(m); if (out.size() >= 25) break;
        }
        return out;
    }

    private static String readString(Object target, String getter, String field) {
        try { Method g = target.getClass().getMethod(getter); g.setAccessible(true); Object v = g.invoke(target); if (v != null) return String.valueOf(v); } catch (Exception ignored) {}
        try { Field f = findField(target.getClass(), field); if (f != null) { f.setAccessible(true); Object v = f.get(target); if (v != null) return String.valueOf(v); } } catch (Exception ignored) {}
        return null;
    }
    private static Field findField(Class<?> cls, String name) {
        Class<?> c = cls; while (c != null && c != Object.class) { try { return c.getDeclaredField(name); } catch (NoSuchFieldException ignored) {} c = c.getSuperclass(); } return null;
    }
    private static void fail(Map<String, Object> out, String stage, Throwable t) {
        out.put("stage", stage); out.put("ok", false); out.put("errorType", t.getClass().getName()); out.put("error", String.valueOf(t.getMessage()));
        List<String> chain = new ArrayList<>(); Throwable c = t.getCause();
        while (c != null && chain.size() < 5) { chain.add(c.getClass().getName() + ": " + c.getMessage()); c = c.getCause(); }
        out.put("causes", chain);
        for (Throwable x = t; x != null; x = x.getCause()) if (x instanceof NoClassDefFoundError || x instanceof ClassNotFoundException) { out.put("missingClass", String.valueOf(x.getMessage()).replace('/', '.')); break; }
        StringWriter sw = new StringWriter(); t.printStackTrace(new PrintWriter(sw)); String trace = sw.toString(); out.put("trace", trace.length() > 2500 ? trace.substring(0, 2500) : trace);
    }
}
