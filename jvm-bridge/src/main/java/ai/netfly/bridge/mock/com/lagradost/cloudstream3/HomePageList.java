package com.lagradost.cloudstream3;

import java.util.ArrayList;
import java.util.List;

/** Desktop ABI mirror of CloudStream HomePageList. */
public class HomePageList {
    private final String name;
    private final List<SearchResponse> list;
    private final boolean isHorizontalImages;
    public HomePageList(String name, List<SearchResponse> list) { this(name, list, false); }
    public HomePageList(String name, List<SearchResponse> list, boolean horizontal) {
        this.name = name == null ? "" : name;
        this.list = list == null ? new ArrayList<>() : list;
        this.isHorizontalImages = horizontal;
    }
    public String getName() { return name; }
    public List<SearchResponse> getList() { return list; }
    public boolean isHorizontalImages() { return isHorizontalImages; }
}
