package android.content;

/**
 * Minimal mock of android.content.Context for CloudStream plugins.
 * getSharedPreferences returns a persistent in-memory store per name.
 */
public class Context {
    public static final int MODE_PRIVATE = 0;

    public String getString(int resId) { return ""; }
    public String getString(int resId, Object... args) { return ""; }

    public SharedPreferences getSharedPreferences(String name, int mode) {
        return MockSharedPreferences.named(name);
    }

    public Context getApplicationContext() { return this; }

    public String getPackageName() { return "com.lagradost.cloudstream3"; }

    public java.io.File getCacheDir() {
        java.io.File dir = java.nio.file.Path.of(System.getProperty("java.io.tmpdir"), "netfly-cs3-cache").toFile();
        dir.mkdirs();
        return dir;
    }

    public java.io.File getFilesDir() { return getCacheDir(); }

    public ContentResolver getContentResolver() { return new ContentResolver(); }
}
