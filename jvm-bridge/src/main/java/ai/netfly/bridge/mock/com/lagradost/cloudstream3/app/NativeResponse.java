package com.lagradost.cloudstream3.app;

import org.jsoup.Jsoup;
import org.jsoup.nodes.Document;

/**
 * Mock of CloudStream's Response class returned by {@code app.get()}/{@code app.post()}.
 * Plugins use .text, .document, .parsed, .code on the response.
 */
public class NativeResponse {
    public final int code;
    public final String text;
    public final String url;

    public NativeResponse(int code, String text, String url) {
        this.code = code;
        this.text = text != null ? text : "";
        this.url  = url != null ? url : "";
    }

    /** Shorthand property access that some plugins use (`response.text`). */
    public String getText() { return text; }

    /** Parses the HTML body as a Jsoup Document. */
    public Document getDocument() {
        return Jsoup.parse(text, url);
    }

    /** Convenience alias used by some plugins. */
    public Document getParsed() { return getDocument(); }

    public boolean isSuccessful() { return code >= 200 && code < 300; }

    @Override
    public String toString() {
        return "NativeResponse(code=" + code + ", url=" + url + ", length=" + text.length() + ")";
    }
}
