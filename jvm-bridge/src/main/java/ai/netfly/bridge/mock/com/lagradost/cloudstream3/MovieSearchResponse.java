package com.lagradost.cloudstream3;

/** Desktop mock: a search result that points at a film. */
public class MovieSearchResponse extends SearchResponse {
    public MovieSearchResponse() { super(); }
    public MovieSearchResponse(String name, String url, TvType type) { super(name, url, type); }
}
