package com.lagradost.cloudstream3;

/** Desktop ABI mirror of CloudStream's MainPageData. */
public class MainPageData {
    private final String name;
    private final String data;
    private final boolean horizontalImages;

    public MainPageData(String name, String data, boolean horizontalImages) {
        this.name = name == null ? "" : name;
        this.data = data == null ? "" : data;
        this.horizontalImages = horizontalImages;
    }

    public String getName() { return name; }
    public String getData() { return data; }
    public boolean getHorizontalImages() { return horizontalImages; }
}
