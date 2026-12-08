package com.lagradost.cloudstream3;

import java.util.ArrayList;
import java.util.List;

/** Desktop mock: one titled row of the provider's home page. */
public class HomePageList {
    public String name = "";
    public List<SearchResponse> list = new ArrayList<>();
    public boolean isHorizontalImages = false;

    public HomePageList() {}

    public HomePageList(String name, List<SearchResponse> list) {
        this.name = name;
        if (list != null) this.list = list;
    }

    public String getName() { return name; }
    public List<SearchResponse> getList() { return list; }
}
