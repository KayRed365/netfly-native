package androidx.appcompat.app;

import android.content.Context;

/**
 * Desktop stand-in for androidx AppCompatActivity. Plugins such as TorraStream
 * only reference it as a type (settings screens, casts); there is no UI on the
 * bridge, so an inert Context subclass is enough to link the plugin.
 */
public class AppCompatActivity extends Context {
    public static final int $stable = 0;

    public AppCompatActivity() {}

    public void runOnUiThread(Runnable r) { if (r != null) r.run(); }

    public void finish() {}
}
