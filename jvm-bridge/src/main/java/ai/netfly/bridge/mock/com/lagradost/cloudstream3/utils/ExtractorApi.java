package com.lagradost.cloudstream3.utils;

/**
 * Desktop mock of ExtractorApi, the host-specific link resolver a plugin
 * registers (Uqload, Voe, Vidzy, DoodStream...).
 */
public abstract class ExtractorApi {
    public String name = "";
    public String mainUrl = "";
    public boolean requiresReferer = false;
    public String sourcePlugin = null;

    public String getName() { return name; }
    public String getMainUrl() { return mainUrl; }
}
