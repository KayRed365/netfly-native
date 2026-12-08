package com.lagradost.cloudstream3;

/** Desktop mock: a search result that points at an anime. */
public class AnimeSearchResponse extends SearchResponse {
    public Integer episodes = null;
    public String otherName = null;

    public AnimeSearchResponse() { super(); }
    public AnimeSearchResponse(String name, String url, TvType type) { super(name, url, type); }
}
