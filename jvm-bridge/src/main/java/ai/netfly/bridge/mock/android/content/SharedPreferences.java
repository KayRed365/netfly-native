package android.content;

import java.util.HashMap;
import java.util.Map;
import java.util.Set;

/** No-op SharedPreferences mock used by CloudStream plugin storage calls. */
public class SharedPreferences {
    private final Map<String, Object> store = new HashMap<>();

    public String getString(String key, String defValue) {
        return store.containsKey(key) ? String.valueOf(store.get(key)) : defValue;
    }

    public int getInt(String key, int defValue) {
        return store.containsKey(key) ? (Integer) store.get(key) : defValue;
    }

    public boolean getBoolean(String key, boolean defValue) {
        return store.containsKey(key) ? (Boolean) store.get(key) : defValue;
    }

    public boolean contains(String key) { return store.containsKey(key); }
    public Map<String, ?> getAll() { return store; }

    public Editor edit() { return new Editor(store); }

    public static class Editor {
        private final Map<String, Object> target;
        Editor(Map<String, Object> target) { this.target = target; }
        public Editor putString(String key, String value)  { target.put(key, value);  return this; }
        public Editor putInt(String key, int value)        { target.put(key, value);  return this; }
        public Editor putBoolean(String key, boolean value){ target.put(key, value);  return this; }
        public Editor remove(String key)                   { target.remove(key);       return this; }
        public void apply() {}
        public boolean commit() { return true; }
    }

    public void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener l) {}
    public void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener l) {}

    public interface OnSharedPreferenceChangeListener {
        void onSharedPreferenceChanged(SharedPreferences prefs, String key);
    }
}
