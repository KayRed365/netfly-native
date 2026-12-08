package com.lagradost.cloudstream3;

import java.util.ArrayList;
import java.util.List;

/** Desktop mock: everything a provider shows on its home page. */
public class HomePageResponse {
    public List<HomePageList> items = new ArrayList<>();
    public boolean hasNext = false;

    public HomePageResponse() {}

    public HomePageResponse(List<HomePageList> items, boolean hasNext) {
        if (items != null) this.items = items;
        this.hasNext = hasNext;
    }

    public List<HomePageList> getItems() { return items; }
    public boolean getHasNext() { return hasNext; }
}
