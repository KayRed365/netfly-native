package com.lagradost.cloudstream3;

import java.util.List;

/**
 * Desktop mock of CloudStream's SearchResponse. The bridge reads name, url and
 * posterUrl from it, which is what Netfly needs to show a source result.
 */
public class SearchResponse {
    public String name = "";
    public String url = "";
    public String apiName = "";
    public TvType type = TvType.Movie;
    public String posterUrl = null;
    public Integer year = null;
    public Integer quality = null;
    public Score score = null;
    public List<String> posterHeaders = null;
    public String id = null;

    public SearchResponse() {}

    public SearchResponse(String name, String url, TvType type) {
        this.name = name;
        this.url = url;
        this.type = type;
    }

    public String getName() { return name; }
    public String getUrl() { return url; }
    public String getPosterUrl() { return posterUrl; }
    public TvType getType() { return type; }

    public void setName(String v) { this.name = v; }
    public void setUrl(String v) { this.url = v; }
    public void setPosterUrl(String v) { this.posterUrl = v; }
    public void setScore(Score v) { this.score = v; }
    public void setYear(Integer v) { this.year = v; }

    @Override
    public String toString() { return "SearchResponse(" + name + ", " + url + ")"; }
}
