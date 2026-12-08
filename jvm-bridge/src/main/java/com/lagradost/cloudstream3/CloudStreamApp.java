package com.lagradost.cloudstream3;

/**
 * Minimal stub for CloudStreamApp.
 * Movix calls CloudStreamApp to retrieve a remotely-fetched base URL.
 * On the JVM bridge we just return a sensible empty string so the class
 * is found and the plugin can continue loading.
 */
public class CloudStreamApp {

    private static CloudStreamApp instance;

    /** Kotlin companion / companion-object accessor used by some plugins. */
    public static CloudStreamApp getInstance() {
        if (instance == null) instance = new CloudStreamApp();
        return instance;
    }

    // Some plugins call CloudStreamApp.context to obtain a Context.
    public android.content.Context context = new android.content.Context();

    // Some plugins call getSharedPreferences on the app.
    public android.content.SharedPreferences getSharedPreferences(String name, int mode) {
        return new android.content.SharedPreferences();
    }

    // Allow companion-object-style: CloudStreamApp.Companion.getContext()
    public static class Companion {
        private static final Companion INSTANCE = new Companion();
        public static Companion getINSTANCE() { return INSTANCE; }
        public android.content.Context getContext() { return new android.content.Context(); }
    }
    public static final Companion Companion = Companion.INSTANCE;
}
