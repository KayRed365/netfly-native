package com.lagradost.cloudstream3.plugins;

import com.lagradost.cloudstream3.APIHolder;
import com.lagradost.cloudstream3.MainAPI;
import com.lagradost.cloudstream3.utils.ExtractorApi;

/**
 * Desktop mock of CloudStream's BasePlugin.
 *
 * <p>Signatures mirror upstream BasePlugin.kt so a .cs3 compiled against the
 * real class links against this one. Registration keeps the instances in
 * process-wide lists instead of touching the Android app.
 */
public abstract class BasePlugin {

    public static final String PLUGIN_TAG = "PluginInstance";

    /** Full file path of the .cs3 this plugin came from. */
    public String filename = null;

    public void registerMainAPI(MainAPI element) {
        System.err.println("I/" + PLUGIN_TAG + ": Adding " + element.getName() + " MainAPI");
        element.setSourcePlugin(this.filename);
        APIHolder.allProviders.add(element);
    }

    public void registerExtractorAPI(ExtractorApi element) {
        System.err.println("I/" + PLUGIN_TAG + ": Adding " + element.getName() + " ExtractorApi");
        element.sourcePlugin = this.filename;
        APIHolder.extractorApis.add(element);
    }

    /** Called when the plugin is unloaded. */
    public void beforeUnload() throws Throwable {
    }

    /** Cross-platform entry point. */
    public void load() throws Throwable {
    }

    /** Mirrors the upstream manifest.json shape. */
    public static class Manifest {
        public String name;
        public String pluginClassName;
        public boolean requiresResources;
        public Integer version;
    }
}
