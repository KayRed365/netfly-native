package com.lagradost.cloudstream3.utils;

import android.content.Context;
import android.content.SharedPreferences;
import com.lagradost.cloudstream3.CloudStreamApp;
import java.util.ArrayList;
import java.util.List;

/**
 * Desktop stand-in for CloudStream's DataStore object. Upstream is defined in
 * the Android {@code app} module as a Kotlin {@code object} with Context
 * extension functions for a simple key/value store. Here, extension functions
 * compile to instance methods on {@link #INSTANCE} with the Context receiver
 * as first parameter — this matches the bytecode that CSX / CineStream and
 * other plugins are linked against.
 *
 * <p>Values are shared with {@link CloudStreamApp}'s process-wide map so inline
 * companion helpers (which inline the DataStore call at the plugin's call
 * site) see the same state as non-inline {@code CloudStreamApp.Companion.setKey}.
 */
public final class DataStore {

    public static final DataStore INSTANCE = new DataStore();

    /** Compose stability marker, same reason as Plugin.$stable. */
    public static final int $stable = 0;

    private DataStore() {}

    public SharedPreferences getSharedPrefs(Context ctx) {
        return ctx.getSharedPreferences("rebuild_preference", Context.MODE_PRIVATE);
    }

    public SharedPreferences getDefaultSharedPrefs(Context ctx) {
        return ctx.getSharedPreferences("default_preferences", Context.MODE_PRIVATE);
    }

    public String getFolderName(String folder, String path) {
        return folder + "/" + path;
    }

    public <T> void setKey(Context ctx, String path, T value) {
        CloudStreamApp.setKey(path, value);
    }

    public <T> void setKey(Context ctx, String folder, String path, T value) {
        CloudStreamApp.setKey(folder, path, value);
    }

    public <T> T getKey(Context ctx, String path, T defVal) {
        return CloudStreamApp.getKey(path, defVal);
    }

    public <T> T getKey(Context ctx, String path) {
        return CloudStreamApp.getKey(path);
    }

    public <T> T getKey(Context ctx, Class<T> type, String path) {
        return CloudStreamApp.getKey(path);
    }

    public <T> T getKey(Context ctx, String folder, String path) {
        return CloudStreamApp.getKey(folder + "/" + path);
    }

    public <T> T getKey(Context ctx, String folder, String path, T defVal) {
        return CloudStreamApp.getKey(folder + "/" + path, defVal);
    }

    public List<String> getKeys(Context ctx, String folder) {
        return new ArrayList<>();
    }

    public void removeKey(Context ctx, String path) {}

    public void removeKey(Context ctx, String folder, String path) {}

    public int removeKeys(Context ctx, String folder) { return 0; }

    public boolean containsKey(Context ctx, String path) { return false; }

    public boolean containsKey(Context ctx, String folder, String path) { return false; }
}
