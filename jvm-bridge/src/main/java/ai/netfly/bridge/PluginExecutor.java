package ai.netfly.bridge;

import com.lagradost.cloudstream3.APIHolder;
import com.lagradost.cloudstream3.MainAPI;

import java.io.PrintWriter;
import java.io.StringWriter;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** Loads a real .cs3 plugin, calls load(), then executes search(query). */
public final class PluginExecutor {
    private PluginExecutor() {}

    /** Phase 3.5 (Bloc 0) — VERROU du registre global : loadPlugin enregistre
     *  les providers de la session dans le registre STATIC APIHolder, qui
     *  grossissait à chaque /plugin/search (OOM réel 24/12 07:55 : le
     *  processus est mort silencieusement après des heures de chargements
     *  répétés « Adding Anilight » ×N). Les routes /plugin/* s'exécutent
     *  désormais SOUS ce verrou et le nettoyent en finally. */
    public static final Object REGISTRY_LOCK = new Object();

    /** Taille courante du registre global (pour un diff avant/après). */
    public static int providerRegistrySize() {
        return providers().size();
    }

    /** Phase 3.5 (Bloc 0) — retire du registre global tout ce qui a été ajouté
     *  depuis la taille `before`. Sans lui, chaque /plugin/search laissait les
     *  providers du plugin enregistrés À VIE (instances + classloaders épinglés
     *  → heap + Metaspace). Réflexion CIBLÉE sur le champ Kotlin
     *  « allProviders » de l'objet APIHolder — aucun autre champ n'est touché
     *  (tronquer une collection sans rapport corromprait la librairie). Si la
     *  lib ne l'expose plus, le nettoyage est passé (les bornes
     *  temps/concurrence restent en place — jamais de crash). */
    public static void unregisterSince(int before) {
        if (before < 0) return;
        try {
            Object holder = APIHolder.class.getDeclaredField("INSTANCE").get(null);
            Field f = null;
            for (Field cand : holder.getClass().getDeclaredFields()) {
                if ("allProviders".equals(cand.getName())) { f = cand; break; }
            }
            if (f == null) return;
            f.setAccessible(true);
            Object val = f.get(holder);
            if (val instanceof java.util.List<?> l) {
                while (l.size() > before) l.remove(l.size() - 1);
            }
        } catch (Throwable ignored) {
            // Champ absent / liste immuable : on ne compromet JAMAIS la requête
            // pour un nettoyage best-effort.
        }
    }

    /** Invoke the plugin's own load(...) first; inherited no-arg load() is a fallback. */
    private static String invokeLoad(Class<?> cls, Object instance) throws Throwable {
        for (Method m : cls.getDeclaredMethods()) {
            if (!"load".equals(m.getName()) || m.isBridge() || m.isSynthetic()) continue;
            Class<?>[] types = m.getParameterTypes();
            Object[] args = new Object[types.length];
            boolean supported = true;
            for (int i = 0; i < types.length; i++) {
                if (types[i].getName().equals("android.content.Context")) args[i] = new android.content.Context();
                else if (types[i].getName().equals("kotlin.coroutines.Continuation")) { supported = false; break; }
                else args[i] = null;
            }
            if (!supported) continue;
            m.setAccessible(true);
            try { m.invoke(instance, args); }
            catch (InvocationTargetException ite) { throw ite.getCause() != null ? ite.getCause() : ite; }
            return "declared load(" + types.length + " args)";
        }
        Method load = SuspendCaller.find(cls, "load", 0);
        if (load != null) { SuspendCaller.call(instance, load); return "inherited load()"; }
        return null;
    }

    public static Map<String, Object> loadPlugin(String cs3Path, String entryClass) {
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
            String how = invokeLoad(cls, instance);
            if (how == null) {
                out.put("stage", "load"); out.put("ok", false);
                out.put("error", "no load() method on " + entryClass); return out;
            }
            out.put("loadedVia", how);
            out.put("stage", "loaded");
            List<MainAPI> current = providers();
            List<Map<String, Object>> registered = new ArrayList<>();
            Map<String, String> overrides = new LinkedHashMap<>();
            for (int i = before; i < current.size(); i++) {
                MainAPI api = current.get(i);
                String override = CloneSite.applyTo(api);
                Map<String, Object> p = new LinkedHashMap<>();
                p.put("name", api.getName());
                p.put("mainUrl", safeMainUrl(api));
                p.put("lang", api.getLang());
                p.put("className", api.getClass().getName());
                if (override != null) {
                    p.put("cloneSiteOverride", override);
                    overrides.put(api.getName(), override);
                }
                registered.add(p);
            }
            out.put("providers", registered);
            out.put("providerCount", registered.size());
            out.put("cloneSiteOverrides", overrides);
            out.put("extractorCount", extractorCount());
            out.put("ok", true);
        } catch (Throwable t) { fail(out, "load", t); }
        return out;
    }

    private static String safeMainUrl(MainAPI api) {
        try { return api.getMainUrl(); } catch (Throwable t) { return "<error: " + t.getClass().getSimpleName() + ">"; }
    }

    public static Map<String, Object> search(String cs3Path, String entryClass, String providerName, String query) {
        int before = providers().size();
        Map<String, Object> out = loadPlugin(cs3Path, entryClass);
        if (!Boolean.TRUE.equals(out.get("ok"))) return out;
        MainAPI target = null;
        List<MainAPI> current = providers();
        for (int i = before; i < current.size(); i++) {
            MainAPI api = current.get(i);
            if (providerName == null || providerName.isBlank() || "null".equals(providerName)
                    || providerName.equalsIgnoreCase(api.getName())) { target = api; break; }
        }
        if (target == null && current.size() > before) target = current.get(before);
        if (target == null) {
            out.put("stage", "search"); out.put("ok", false);
            out.put("error", "no provider registered by load()"); return out;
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

    /** Resolve a registered provider by public name, or the first provider. */
    static MainAPI providerNamed(String providerName) {
        List<MainAPI> current = providers();
        if (current.isEmpty()) return null;
        if (providerName == null || providerName.isBlank() || "null".equalsIgnoreCase(providerName)) {
            return current.get(0);
        }
        for (MainAPI api : current) {
            try { if (providerName.equalsIgnoreCase(api.getName())) return api; }
            catch (Throwable ignored) {}
        }
        return current.get(0);
    }

    @SuppressWarnings("unchecked")
    private static List<MainAPI> providers() {
        try {
            Object value = APIHolder.INSTANCE.getAllProviders();
            if (value instanceof List<?>) return (List<MainAPI>) value;
        } catch (Throwable ignored) {}
        return Collections.emptyList();
    }

    private static int extractorCount() {
        try {
            Class<?> kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt");
            Object value = kt.getMethod("getExtractorApis").invoke(null);
            if (value instanceof Collection<?> collection) return collection.size();
            Object n = value.getClass().getMethod("size").invoke(value);
            return n instanceof Number ? ((Number) n).intValue() : -1;
        } catch (Throwable ignored) { return -1; }
    }

    private static List<Map<String, Object>> describeResults(Object raw) {
        List<Map<String, Object>> out = new ArrayList<>(); if (raw == null) return out;
        Object listLike = raw;
        if (!(raw instanceof Iterable)) {
            for (String name : new String[]{"getItems", "getList", "getResults", "component1"}) {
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
