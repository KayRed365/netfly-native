package com.lagradost.cloudstream3;

import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import kotlin.coroutines.Continuation;

/** Desktop ABI mirror of CloudStream's MainAPI base provider. */
public abstract class MainAPI {
    private String name = "NONE";
    private String mainUrl = "NONE";
    private String sourcePlugin = null;
    private String storedCredentials = null;
    private String lang = "en";
    private boolean canBeOverridden = true;
    private boolean hasMainPage = false;
    private boolean hasQuickSearch = false;
    private boolean hasDownloadSupport = true;
    private List<MainPageData> mainPage = new ArrayList<>();
    private Set<TvType> supportedTypes = new LinkedHashSet<>();

    public String getName() { return name; }
    public void setName(String v) { name = v; }
    public String getMainUrl() { return mainUrl; }
    public void setMainUrl(String v) { mainUrl = v; }
    public String getSourcePlugin() { return sourcePlugin; }
    public void setSourcePlugin(String v) { sourcePlugin = v; }
    public String getStoredCredentials() { return storedCredentials; }
    public void setStoredCredentials(String v) { storedCredentials = v; }
    public String getLang() { return lang; }
    public void setLang(String v) { lang = v; }
    public boolean getCanBeOverridden() { return canBeOverridden; }
    public void setCanBeOverridden(boolean v) { canBeOverridden = v; }
    public boolean getHasMainPage() { return hasMainPage; }
    public boolean getHasQuickSearch() { return hasQuickSearch; }
    public boolean getHasDownloadSupport() { return hasDownloadSupport; }
    public List<MainPageData> getMainPage() { return mainPage; }
    public Set<TvType> getSupportedTypes() { return supportedTypes; }

    public Object search(String query, Continuation<? super List<SearchResponse>> c) { throw new UnsupportedOperationException(); }
    public Object search(String query, int page, Continuation<? super SearchResponseList> c) { return search(query, c); }
    public Object quickSearch(String query, Continuation<? super List<SearchResponse>> c) { return search(query, c); }
    public Object getMainPage(int page, MainPageRequest request, Continuation<? super HomePageResponse> c) { throw new UnsupportedOperationException(); }
    public Object load(String url, Continuation<?> c) { throw new UnsupportedOperationException(); }
}
