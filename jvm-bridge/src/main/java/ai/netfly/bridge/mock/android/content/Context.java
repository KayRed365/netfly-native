package android.content;

/**
 * Minimal mock of {@link android.content.Context} for CloudStream plugins.
 *
 * CloudStream's plugin API accepts a Context in several places (getString,
 * getSharedPreferences, getCacheDir, etc.). Plugins that actually call these
 * methods at search/extract time will get a reasonable no-op or a sensible
 * default so they don't crash the bridge process.
 */
public class Context {

    public String getString(int resId) { return ""; }
    public String getString(int resId, Object... args) { return ""; }

    public android.content.SharedPreferences getSharedPreferences(String name, int mode) {
        return new SharedPreferences();
    }

    public java.io.File getCacheDir() {
        return java.nio.file.Path.of(System.getProperty("java.io.tmpdir"), "netfly-cs3-cache").toFile();
    }

    public java.io.File getFilesDir() { return getCacheDir(); }

    public android.content.ContentResolver getContentResolver() {
        return new android.content.ContentResolver();
    }
}
