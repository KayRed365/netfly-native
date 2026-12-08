package com.lagradost.cloudstream3;

import java.util.ArrayList;
import java.util.List;

/**
 * Desktop mock of the newer CloudStream search return type: a page of results
 * plus whether another page exists. The bridge reads {@code getList()}.
 */
public class SearchResponseList {
    public List<SearchResponse> list = new ArrayList<>();
    public boolean hasNext = false;

    public SearchResponseList() {}

    public SearchResponseList(List<SearchResponse> list, boolean hasNext) {
        if (list != null) this.list = list;
        this.hasNext = hasNext;
    }

    public List<SearchResponse> getList() { return list; }
    public boolean getHasNext() { return hasNext; }
}
