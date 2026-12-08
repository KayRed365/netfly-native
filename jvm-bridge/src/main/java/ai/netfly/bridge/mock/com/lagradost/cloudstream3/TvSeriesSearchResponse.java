package com.lagradost.cloudstream3;

/** Desktop mock: a search result that points at a series. */
public class TvSeriesSearchResponse extends SearchResponse {
    public Integer episodes = null;

    public TvSeriesSearchResponse() { super(); }
    public TvSeriesSearchResponse(String name, String url, TvType type) { super(name, url, type); }
}
