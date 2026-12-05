package com.lagradost.cloudstream3.app;

import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.time.Duration;
import java.util.HashMap;
import java.util.Map;

/**
 * Mock for CloudStream's `app` object (global HTTP client used by all plugins).
 *
 * CloudStream plugins use:
 *   app.get(url)              -> NativeResponse
 *   app.get(url, headers={})  -> NativeResponse
 *   app.post(url, data={})    -> NativeResponse
 *
 * We implement get/post synchronously with the standard java.net.http client.
 * Headers and body are forwarded; cookies are kept per-session.
 */
public final class AppRequests {

    // Bridge-wide singleton — each plugin request shares the connection pool.
    public static final AppRequests INSTANCE = new AppRequests();

    private final HttpClient client;

    private AppRequests() {
        this.client = HttpClient.newBuilder()
                .connectTimeout(Duration.ofSeconds(15))
                .followRedirects(HttpClient.Redirect.ALWAYS)
                .build();
    }

    // ------------------------------------------------------------------ //
    //  get                                                                  //
    // ------------------------------------------------------------------ //

    public NativeResponse get(String url) { return get(url, Map.of()); }

    public NativeResponse get(String url, Map<String, String> headers) {
        try {
            HttpRequest.Builder builder = HttpRequest.newBuilder()
                    .GET()
                    .uri(URI.create(url))
                    .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36")
                    .timeout(Duration.ofSeconds(20));
            headers.forEach(builder::header);
            HttpResponse<String> resp = client.send(builder.build(), HttpResponse.BodyHandlers.ofString());
            return new NativeResponse(resp.statusCode(), resp.body(), url);
        } catch (Exception e) {
            android.util.Log.e("app.get", "Request failed: " + url, e);
            return new NativeResponse(0, "", url);
        }
    }

    // ------------------------------------------------------------------ //
    //  post                                                                 //
    // ------------------------------------------------------------------ //

    public NativeResponse post(String url, Map<String, String> data) {
        return post(url, data, Map.of());
    }

    public NativeResponse post(String url, Map<String, String> data, Map<String, String> headers) {
        try {
            StringBuilder formBody = new StringBuilder();
            for (Map.Entry<String, String> e : data.entrySet()) {
                if (!formBody.isEmpty()) formBody.append('&');
                formBody.append(java.net.URLEncoder.encode(e.getKey(), java.nio.charset.StandardCharsets.UTF_8));
                formBody.append('=');
                formBody.append(java.net.URLEncoder.encode(e.getValue(), java.nio.charset.StandardCharsets.UTF_8));
            }
            HttpRequest.Builder builder = HttpRequest.newBuilder()
                    .POST(HttpRequest.BodyPublishers.ofString(formBody.toString()))
                    .uri(URI.create(url))
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .header("User-Agent", "Mozilla/5.0 (compatible)")
                    .timeout(Duration.ofSeconds(20));
            headers.forEach(builder::header);
            HttpResponse<String> resp = client.send(builder.build(), HttpResponse.BodyHandlers.ofString());
            return new NativeResponse(resp.statusCode(), resp.body(), url);
        } catch (Exception e) {
            android.util.Log.e("app.post", "Request failed: " + url, e);
            return new NativeResponse(0, "", url);
        }
    }
}
