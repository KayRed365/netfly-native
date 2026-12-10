package android.net;

import java.io.ByteArrayOutputStream;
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
            if (kv.length == 2 && kv[0].equals(key)) return decode(kv[1]);
        }
        return null;
    }

    /*
     * ------------------------------------------------------------------
     * Static encode/decode.
     *
     * Android's Uri.encode is deliberately NOT URLEncoder.encode:
     *   - space becomes %20, never '+'
     *   - the unreserved set is  A-Z a-z 0-9 _ - ! . ~ ' ( ) *
     *   - everything else is percent-encoded from its UTF-8 bytes
     * CloudStream providers rely on this exact behaviour when building
     * embed URLs, so a URLEncoder-based shim produces broken links.
     * ------------------------------------------------------------------
     */

    private static final String UNRESERVED =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-!.~'()*";

    private static final char[] HEX = "0123456789ABCDEF".toCharArray();

    public static String encode(String s) {
        return encode(s, null);
    }

    public static String encode(String s, String allow) {
        if (s == null) return null;
        StringBuilder out = new StringBuilder(s.length() + 16);
        byte[] bytes = s.getBytes(StandardCharsets.UTF_8);
        for (byte b : bytes) {
            int c = b & 0xFF;
            boolean safe = c < 0x80
                    && (UNRESERVED.indexOf((char) c) >= 0
                        || (allow != null && allow.indexOf((char) c) >= 0));
            if (safe) {
                out.append((char) c);
            } else {
                out.append('%').append(HEX[(c >> 4) & 0xF]).append(HEX[c & 0xF]);
            }
        }
        return out.toString();
    }

    public static String decode(String s) {
        if (s == null) return null;
        if (s.indexOf('%') < 0) return s;
        ByteArrayOutputStream buf = new ByteArrayOutputStream(s.length());
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '%' && i + 2 < s.length()) {
                int hi = Character.digit(s.charAt(i + 1), 16);
                int lo = Character.digit(s.charAt(i + 2), 16);
                if (hi >= 0 && lo >= 0) {
                    buf.write((hi << 4) | lo);
                    i += 2;
                    continue;
                }
            }
            byte[] raw = String.valueOf(c).getBytes(StandardCharsets.UTF_8);
            buf.write(raw, 0, raw.length);
        }
        return new String(buf.toByteArray(), StandardCharsets.UTF_8);
    }

    public static class Builder {
        private final StringBuilder sb = new StringBuilder();
        private String scheme;
        public Builder scheme(String s)       { this.scheme = s; sb.append(s).append(":"); return this; }
        public Builder authority(String a)    { sb.append("//").append(a); return this; }
        public Builder path(String p)         { sb.append(p); return this; }
        public Builder opaquePart(String p)   { sb.append(p); return this; }
        public Builder appendPath(String p)   { sb.append('/').append(encode(p)); return this; }
        public Builder appendEncodedPath(String p) { sb.append('/').append(p); return this; }
        public Builder appendQueryParameter(String k, String v) {
            sb.append(sb.indexOf("?") >= 0 ? '&' : '?');
            sb.append(encode(k));
            sb.append('=');
            sb.append(encode(v));
            return this;
        }
        public Uri build() { return new Uri(sb.toString()); }
    }
}
