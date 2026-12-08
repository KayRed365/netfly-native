package com.lagradost.cloudstream3;

import java.util.List;

/** Desktop ABI mirror of CloudStream SearchResponse. */
public class SearchResponse {
    private String name = "";
    private String url = "";
    private String apiName = "";
    private TvType type = TvType.Movie;
    private String posterUrl = null;
    private Integer year = null;
    private Integer quality = null;
    private Score score = null;
    private List<String> posterHeaders = null;
    private String id = null;

    public SearchResponse() {}
    public SearchResponse(String name, String url, TvType type) {
        this.name = name; this.url = url; this.type = type;
    }
    public String getName() { return name; }
    public void setName(String v) { name = v; }
    public String getUrl() { return url; }
    public void setUrl(String v) { url = v; }
    public String getApiName() { return apiName; }
    public void setApiName(String v) { apiName = v; }
    public TvType getType() { return type; }
    public void setType(TvType v) { type = v; }
    public String getPosterUrl() { return posterUrl; }
    public void setPosterUrl(String v) { posterUrl = v; }
    public Integer getYear() { return year; }
    public void setYear(Integer v) { year = v; }
    public Integer getQuality() { return quality; }
    public void setQuality(Integer v) { quality = v; }
    public Score getScore() { return score; }
    public void setScore(Score v) { score = v; }
    public List<String> getPosterHeaders() { return posterHeaders; }
    public void setPosterHeaders(List<String> v) { posterHeaders = v; }
    public String getId() { return id; }
    public void setId(String v) { id = v; }
    @Override public String toString() { return "SearchResponse(" + name + ", " + url + ")"; }
}
