package com.lagradost.cloudstream3;

/** Desktop mock: which home-page row the host is asking the provider for. */
public class MainPageRequest {
    public String name = "";
    public String data = "";
    public boolean horizontalImages = false;

    public MainPageRequest() {}

    public MainPageRequest(String name, String data, boolean horizontalImages) {
        this.name = name;
        this.data = data;
        this.horizontalImages = horizontalImages;
    }

    public String getName() { return name; }
    public String getData() { return data; }
}
