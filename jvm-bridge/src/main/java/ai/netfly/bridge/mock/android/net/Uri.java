package android.net;

import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;

/** Minimal android.net.Uri mock used by CloudStream plugins. */
public class Uri {
    private final String raw;
    private Uri(String raw) { this.raw = raw; }

    public static Uri parse(String uriString) { return new Uri(uriString); }

    public static Builder fromParts(String scheme, String ssp, String fragment) {
        return new Builder().scheme(scheme).opaquePart(ssp);
    }

    public String toString() { return raw; }
    public String getScheme() {
        int colon = raw.indexOf(':');
        return colon >= 0 ? raw.substring(0, colon) : null;
    }
    public String getHost() {
        try { return new java.net.URI(raw).getHost(); } catch (Exception e) { return null; }
    }
    public String getPath() {
        try { return new java.net.URI(raw).getPath(); } catch (Exception e) { return null; }
    }
    public String getQuery() {
        try { return new java.net.URI(raw).getQuery(); } catch (Exception e) { return null; }
    }
    public String getQueryParameter(String key) {
        String q = getQuery();
        if (q == null) return null;
        for (String param : q.split("&")) {
            String[] kv = param.split("=", 2);
            if (kv.length == 2 && kv[0].equals(key)) return kv[1];
        }
        return null;
    }

    public static class Builder {
        private final StringBuilder sb = new StringBuilder();
        private String scheme;
        public Builder scheme(String s)       { this.scheme = s; sb.append(s).append(":"); return this; }
        public Builder authority(String a)    { sb.append("//").append(a); return this; }
        public Builder path(String p)         { sb.append(p); return this; }
        public Builder opaquePart(String p)   { sb.append(p); return this; }
        public Builder appendPath(String p)   { sb.append('/').append(p); return this; }
        public Builder appendQueryParameter(String k, String v) {
            sb.append(sb.indexOf("?") >= 0 ? '&' : '?');
            sb.append(URLEncoder.encode(k, StandardCharsets.UTF_8));
            sb.append('=');
            sb.append(URLEncoder.encode(v, StandardCharsets.UTF_8));
            return this;
        }
        public Uri build() { return new Uri(sb.toString()); }
    }
}
