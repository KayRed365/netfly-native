package com.lagradost.cloudstream3.network;

import java.io.IOException;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

import okhttp3.Headers;
import okhttp3.Interceptor;
import okhttp3.Response;

/**
 * Desktop stand-in for CloudStream's CloudflareKiller (Android app module
 * upstream, not part of library-jvm). The real one solves Cloudflare challenges
 * in an Android WebView; the desktop bridge has no WebView, so this interceptor
 * passes requests through unchanged. Sites that are not behind an active
 * challenge keep working; challenged ones fail the same way a plain request would.
 */
public class CloudflareKiller implements Interceptor {
    public static final Companion Companion = new Companion();
    public static final String TAG = "CloudflareKiller";

    private final Map<String, Map<String, String>> savedCookies = new ConcurrentHashMap<>();

    public CloudflareKiller() {}

    public Map<String, Map<String, String>> getSavedCookies() { return savedCookies; }

    public Headers getCookieHeaders(String url) {
        Headers.Builder b = new Headers.Builder();
        try {
            String host = java.net.URI.create(url).getHost();
            Map<String, String> cookies = host == null ? null : savedCookies.get(host);
            if (cookies != null && !cookies.isEmpty()) {
                StringBuilder sb = new StringBuilder();
                for (Map.Entry<String, String> e : cookies.entrySet()) {
                    if (sb.length() > 0) sb.append("; ");
                    sb.append(e.getKey()).append('=').append(e.getValue());
                }
                b.add("Cookie", sb.toString());
            }
        } catch (Exception ignored) {}
        return b.build();
    }

    @Override
    public Response intercept(Interceptor.Chain chain) throws IOException {
        return chain.proceed(chain.request());
    }

    public static final class Companion {
        Companion() {}

        public Map<String, String> parseCookieMap(String cookie) {
            Map<String, String> out = new LinkedHashMap<>();
            if (cookie == null) return out;
            for (String part : cookie.split(";")) {
                String[] kv = part.split("=", 2);
                String k = kv[0].trim();
                String v = kv.length > 1 ? kv[1].trim() : "";
                if (!k.isEmpty() && !v.isEmpty()) out.put(k, v);
            }
            return out;
        }
    }
}
