package com.lagradost.cloudstream3;

import android.content.Context;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Desktop stand-in for the Android-only CloudStreamApp (app module upstream).
 *
 * <p>Kotlin plugins compile {@code CloudStreamApp.context} to
 * {@code CloudStreamApp.Companion.getContext()} and
 * {@code CloudStreamApp.Companion.setKey("x", value)} to the companion's
 * {@code setKey(String, Object)}, so we expose exactly those shapes.
 *
 * <p>Non-inline setters/getters delegate to a process-wide concurrent map so
 * plugin settings survive for the lifetime of the bridge. Inline {@code getKey}
 * from the upstream companion inlines the body at the call site, so we do not
 * need to reproduce it here; it reaches our DataStore via {@code context}.
 */
public class CloudStreamApp {

    public static final CloudStreamApp.Companion Companion = new Companion();

    // Process-wide key/value store for plugin settings.
    private static final Map<String, Object> STORE = new ConcurrentHashMap<>();

    // Static delegates so plain Java-style calls resolve too
    // (some CSX settings code references CloudStreamApp.setKey directly).
    public static <T> void setKey(String path, T value) {
        if (value == null) STORE.remove(path);
        else STORE.put(path, value);
    }

    public static <T> void setKey(String folder, String path, T value) {
        setKey(folder + "/" + path, value);
    }

    @SuppressWarnings("unchecked")
    public static <T> T getKey(String path, T defVal) {
        Object v = STORE.get(path);
        return v == null ? defVal : (T) v;
    }

    @SuppressWarnings("unchecked")
    public static <T> T getKey(String path) {
        return (T) STORE.get(path);
    }

    public static final class Companion {
        private final Context ctx = new Context();

        Companion() {}

        public Context getContext() { return ctx; }

        public void setContext(Context ignored) {}

        public <T> void setKey(String path, T value) {
            CloudStreamApp.setKey(path, value);
        }

        public <T> void setKey(String folder, String path, T value) {
            CloudStreamApp.setKey(folder, path, value);
        }

        public <T> T getKey(String path, T defVal) {
            return CloudStreamApp.getKey(path, defVal);
        }

        public <T> T getKey(String path) {
            return CloudStreamApp.getKey(path);
        }

        public <T> T getKey(String folder, String path) {
            return CloudStreamApp.getKey(folder + "/" + path);
        }

        public <T> T getKey(String folder, String path, T defVal) {
            return CloudStreamApp.getKey(folder + "/" + path, defVal);
        }

        public <T> T getKeyClass(String path, Class<T> valueType) {
            return getKey(path);
        }

        public <T> void setKeyClass(String path, T value) {
            setKey(path, value);
        }

        public void removeKey(String path) { STORE.remove(path); }

        public void removeKey(String folder, String path) {
            STORE.remove(folder + "/" + path);
        }

        public Integer removeKeys(String folder) {
            String prefix = folder + "/";
            int n = 0;
            for (String k : new ArrayList<>(STORE.keySet())) {
                if (k.startsWith(prefix)) { STORE.remove(k); n++; }
            }
            return n;
        }

        public List<String> getKeys(String folder) {
            String prefix = folder + "/";
            List<String> out = new ArrayList<>();
            for (String k : STORE.keySet()) if (k.startsWith(prefix)) out.add(k);
            return out;
        }
    }
}
