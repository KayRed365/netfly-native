package com.lagradost.cloudstream3;

/**
 * Desktop mock of CloudStream's MainAPI: the provider a plugin registers.
 *
 * <p>Only the fields the registration path reads are modelled. Scraping
 * methods are deliberately absent: a plugin subclass carries its own
 * implementations, and the bridge calls them reflectively.
 */
public abstract class MainAPI {
    public String name = "";
    public String mainUrl = "";
    public String sourcePlugin = null;
    public String lang = "en";
    public boolean hasMainPage = false;
    public boolean hasQuickSearch = false;
    public boolean hasDownloadSupport = true;

    public String getName() { return name; }
    public String getMainUrl() { return mainUrl; }
}
