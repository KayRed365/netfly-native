package com.lagradost.cloudstream3;

import com.lagradost.cloudstream3.utils.ExtractorApi;

import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Desktop mock of APIHolder. Holds whatever a loaded plugin registered so
 * the bridge can enumerate providers and extractors after calling load().
 */
public final class APIHolder {
    public static final List<MainAPI> allProviders = new CopyOnWriteArrayList<>();
    public static final List<ExtractorApi> extractorApis = new CopyOnWriteArrayList<>();

    public static void addPluginMapping(MainAPI api) {
        // No Android registry on desktop; allProviders is the single source.
    }

    private APIHolder() {}
}
