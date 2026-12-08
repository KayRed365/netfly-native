package com.lagradost.cloudstream3.plugins;

import android.content.Context;
import android.content.res.Resources;

import kotlin.Unit;
import kotlin.jvm.functions.Function1;

/**
 * Desktop mock of CloudStream's Plugin, the class every .cs3 entry point
 * extends. Mirrors upstream app/src/main/java/com/lagradost/cloudstream3/
 * plugins/Plugin.kt.
 *
 * <p>load(Context) delegates to the cross-platform load() exactly like
 * upstream, so a plugin that overrides either one behaves the same here.
 *
 * <p>The synthetic {@code $stable} field is emitted by the Jetpack Compose
 * compiler plugin when a class is referenced from @Composable code. Plugins
 * like TorraStream are compiled against a Plugin class with this field, so
 * they do a {@code getstatic Plugin.$stable:I} at class load; we must expose
 * it or the plugin fails to resolve on the JVM with
 * "Class ... does not have member field 'int $stable'".
 */
public abstract class Plugin extends BasePlugin {

    /** Compose stability marker. 0 = "unstable", which is a safe default. */
    public static final int $stable = 0;

    /** Resources bundle when the plugin declared requiresResources. */
    public Resources resources = null;

    /**
     * Upstream declares {@code var openSettings: ((Context) -> Unit)? = null}
     * on Plugin. Kotlin compiles that property to getOpenSettings() and
     * setOpenSettings(Function1), and plugins that offer a settings dialog
     * assign it inside load():
     *
     * <pre>
     *   this.openSettings = { ctx: Context -> Settings.showSettingsDialog(ctx) }
     * </pre>
     *
     * Without these accessors the plugin dies at load() with
     * "NoSuchMethodError: void X.setOpenSettings(kotlin.jvm.functions.Function1)".
     *
     * <p>There is no Android dialog to show on desktop, so we only keep the
     * callback. A future native settings screen can invoke it with a Context.
     */
    private Function1<Context, Unit> openSettings = null;

    public Function1<Context, Unit> getOpenSettings() {
        return openSettings;
    }

    public void setOpenSettings(Function1<Context, Unit> openSettings) {
        this.openSettings = openSettings;
    }

    /** Android-flavoured entry point. */
    public void load(Context context) throws Throwable {
        load();
    }
}
