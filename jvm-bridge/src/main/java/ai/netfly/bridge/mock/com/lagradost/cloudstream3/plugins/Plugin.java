package com.lagradost.cloudstream3.plugins;

import android.content.Context;
import android.content.res.Resources;

/**
 * Desktop mock of CloudStream's Plugin, the class every .cs3 entry point
 * extends. Mirrors upstream app/src/main/java/com/lagradost/cloudstream3/
 * plugins/Plugin.kt.
 *
 * <p>load(Context) delegates to the cross-platform load() exactly like
 * upstream, so a plugin that overrides either one behaves the same here.
 */
public abstract class Plugin extends BasePlugin {

    /** Resources bundle when the plugin declared requiresResources. */
    public Resources resources = null;

    /** Android-flavoured entry point. */
    public void load(Context context) throws Throwable {
        load();
    }
}
