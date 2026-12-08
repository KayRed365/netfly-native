package com.lagradost.cloudstream3;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import kotlin.Pair;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;

/**
 * JVM ABI mirror for the top-level helpers compiled from CloudStream MainAPI.kt.
 * Real .cs3 bytecode calls this generated class directly.
 */
public final class MainAPIKt {
    private MainAPIKt() {}

    public static List<MainPageData> mainPageOf(Pair<String, String>[] elements) {
        List<MainPageData> out = new ArrayList<>();
        if (elements != null) for (Pair<String, String> p : elements) {
            if (p != null) out.add(new MainPageData(p.getSecond(), p.getFirst(), false));
        }
        return out;
    }

    public static List<MainPageData> mainPageOf(MainPageData[] elements) {
        return elements == null ? new ArrayList<>() : new ArrayList<>(Arrays.asList(elements));
    }

    public static SearchResponseList newSearchResponseList(List<? extends SearchResponse> list, Boolean hasNext) {
        List<SearchResponse> copy = list == null ? new ArrayList<>() : new ArrayList<>(list);
        return new SearchResponseList(copy, hasNext != null ? hasNext : !copy.isEmpty());
    }

    public static SearchResponseList newSearchResponseList$default(List<? extends SearchResponse> list, Boolean hasNext, int mask, Object marker) {
        if ((mask & 2) != 0) hasNext = null;
        return newSearchResponseList(list, hasNext);
    }

    public static MovieSearchResponse newMovieSearchResponse(MainAPI api, String name, String url, TvType type, Function1<? super MovieSearchResponse, Unit> init) {
        MovieSearchResponse out = new MovieSearchResponse(name, url, type);
        out.setApiName(api == null ? "" : api.getName());
        if (init != null) init.invoke(out);
        return out;
    }

    public static TvSeriesSearchResponse newTvSeriesSearchResponse(MainAPI api, String name, String url, TvType type, Function1<? super TvSeriesSearchResponse, Unit> init) {
        TvSeriesSearchResponse out = new TvSeriesSearchResponse(name, url, type);
        out.setApiName(api == null ? "" : api.getName());
        if (init != null) init.invoke(out);
        return out;
    }

    public static AnimeSearchResponse newAnimeSearchResponse(MainAPI api, String name, String url, TvType type, Function1<? super AnimeSearchResponse, Unit> init) {
        AnimeSearchResponse out = new AnimeSearchResponse(name, url, type);
        out.setApiName(api == null ? "" : api.getName());
        if (init != null) init.invoke(out);
        return out;
    }

    public static HomePageResponse newHomePageResponse(String name, List<? extends SearchResponse> list, Boolean hasNext) {
        List<SearchResponse> copy = list == null ? new ArrayList<>() : new ArrayList<>(list);
        List<HomePageList> rows = new ArrayList<>();
        rows.add(new HomePageList(name, copy, false));
        return new HomePageResponse(rows, hasNext != null ? hasNext : !copy.isEmpty());
    }

    public static HomePageResponse newHomePageResponse$default(String name, List<? extends SearchResponse> list, Boolean hasNext, int mask, Object marker) {
        if ((mask & 4) != 0) hasNext = null;
        return newHomePageResponse(name, list, hasNext);
    }
}
