package android.content;

import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/** In-memory SharedPreferences used by the desktop bridge (one store per name). */
public final class MockSharedPreferences implements SharedPreferences {
    private static final Map<String, MockSharedPreferences> BY_NAME = new ConcurrentHashMap<>();

    public static MockSharedPreferences named(String name) {
        return BY_NAME.computeIfAbsent(name == null ? "default" : name, n -> new MockSharedPreferences());
    }

    private final Map<String, Object> store = new ConcurrentHashMap<>();

    @Override public Map<String, ?> getAll() { return store; }

    @Override public String getString(String key, String defValue) {
        Object v = store.get(key); return v instanceof String s ? s : defValue;
    }

    @SuppressWarnings("unchecked")
    @Override public Set<String> getStringSet(String key, Set<String> defValues) {
        Object v = store.get(key); return v instanceof Set<?> s ? (Set<String>) s : defValues;
    }

    @Override public int getInt(String key, int defValue) {
        Object v = store.get(key); return v instanceof Number n ? n.intValue() : defValue;
    }

    @Override public long getLong(String key, long defValue) {
        Object v = store.get(key); return v instanceof Number n ? n.longValue() : defValue;
    }

    @Override public float getFloat(String key, float defValue) {
        Object v = store.get(key); return v instanceof Number n ? n.floatValue() : defValue;
    }

    @Override public boolean getBoolean(String key, boolean defValue) {
        Object v = store.get(key); return v instanceof Boolean b ? b : defValue;
    }

    @Override public boolean contains(String key) { return store.containsKey(key); }

    @Override public Editor edit() { return new MockEditor(); }

    @Override public void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener l) {}
    @Override public void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener l) {}

    private final class MockEditor implements Editor {
        private void put(String k, Object v) { if (k == null) return; if (v == null) store.remove(k); else store.put(k, v); }
        @Override public Editor putString(String key, String value) { put(key, value); return this; }
        @Override public Editor putStringSet(String key, Set<String> values) { put(key, values); return this; }
        @Override public Editor putInt(String key, int value) { put(key, value); return this; }
        @Override public Editor putLong(String key, long value) { put(key, value); return this; }
        @Override public Editor putFloat(String key, float value) { put(key, value); return this; }
        @Override public Editor putBoolean(String key, boolean value) { put(key, value); return this; }
        @Override public Editor remove(String key) { if (key != null) store.remove(key); return this; }
        @Override public Editor clear() { store.clear(); return this; }
        @Override public boolean commit() { return true; }
        @Override public void apply() {}
    }
}
