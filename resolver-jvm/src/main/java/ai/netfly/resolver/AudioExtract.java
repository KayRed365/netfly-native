package ai.netfly.resolver;

import java.io.IOException;
import java.nio.file.DirectoryStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Extrait la piste audio d'un flux direct (VOD) avec FFmpeg côté serveur
 * (QA 2026-12, CHANTIER 5 — mixage VO/VF) :
 * {@code ffmpeg -i <flux> -map 0:a:0 -vn -c:a copy <fichier .aac>}.
 *
 * <p>Le fichier servi est un flux audio élémentaire (AAC) lisible par un
 * élément {@code <audio>} du navigateur, synchronisé côté PWA avec la vidéo
 * (mixage VF sur VO). Anti-abus : 2 extractions concurrentes max, fichiers
 * plafonnés (2 Go), TTL 2 h puis purge, jobs inline bornés à 25 min.</p>
 */
final class AudioExtract {
    private AudioExtract() {}

    private static final Path AUDIO_DIR = Path.of(
            System.getenv().getOrDefault("AUDIO_CACHE_DIR", System.getProperty("java.io.tmpdir", "/tmp") + "/netfly-audio"));
    private static final long MAX_BYTES = 2L * 1024 * 1024 * 1024;
    private static final long MAX_WALL_MS = 25L * 60 * 1000;

    /** Budget temps d'un job (accesseur pour la boucle de streaming live). */
    static long wallMs() { return MAX_WALL_MS; }

    /** Fichier .part.aac en cours d'écriture par FFmpeg (streaming live). */
    static Path partFile(String id) { return AUDIO_DIR.resolve(id + ".part.aac"); }
    private static final int MAX_CONCURRENT = Integer.parseInt(
            System.getenv().getOrDefault("AUDIO_MAX_CONCURRENT", "2"));
    private static final java.util.concurrent.Semaphore GUARD = new java.util.concurrent.Semaphore(MAX_CONCURRENT);
    private static final java.util.concurrent.atomic.AtomicInteger IN_FLIGHT = new java.util.concurrent.atomic.AtomicInteger();
    private static final Map<String, Job> JOBS = new ConcurrentHashMap<>();
    private static final long FILE_TTL_MS = Duration.ofHours(2).toMillis();

    static final class Job {
        final String id;
        volatile String status = "running"; // running | done | error
        volatile String error;
        volatile long bytes;
        volatile long elapsedMs;
        final long startedAt = System.currentTimeMillis();

        Job(String id) { this.id = id; }

        Path file() { return AUDIO_DIR.resolve(id + ".aac"); }
    }

    /**
     * Lance (ou ré-annonce) l'extraction audio d'un flux. Id stable dérivé de
     * (url + referer + fenêtre 6 h) : un même flux réclamé deux fois dans la
     * fenêtre reprend son job en cours.
     */
    static Job start(String url, String referer) throws Exception {
        String id = "a" + Integer.toHexString((url + "|" + (referer == null ? "" : referer)).hashCode())
                + "-" + Long.toString(System.currentTimeMillis() / Duration.ofHours(6).toMillis(), 36);
        synchronized (JOBS) {
            Job existing = JOBS.get(id);
            if (existing != null && !"error".equals(existing.status)) return existing;
            JOBS.remove(id);
        }
        Job job = new Job(id);
        JOBS.put(id, job);
        Thread t = new Thread(() -> run(job, url, referer), "audio-extract-" + id);
        t.setDaemon(true);
        t.start();
        return job;
    }

    private static void run(Job job, String url, String referer) {
        boolean acquired = false;
        try {
            if (!GUARD.tryAcquire(MAX_WALL_MS, java.util.concurrent.TimeUnit.MILLISECONDS)) {
                job.status = "error";
                job.error = "surchargé (extractions audio concurrentes)";
                return;
            }
            acquired = true;
            IN_FLIGHT.incrementAndGet();
            Files.createDirectories(AUDIO_DIR);
            Path out = job.file();
            Path tmp = AUDIO_DIR.resolve(job.id + ".part.aac");
            // CHANTIER 13 (QA 2026-12-18, preuve curl) : les familles Vidzy
            // signent LEURS PLAYLISTS ET LEURS SEGMENTS par une query (s=…&e=…)
            // portée uniquement par l'URL master — ffmpeg ne la propage pas aux
            // playlists enfants ni aux segments (403 sur a0/index.m3u8 puis sur
            // seg0000.ts, « Stream map matches no streams »). On télécharge la
            // chaîne HLS côté JVM (master -> groupe AUDIO -> playlist), on
            // réécrit chaque URI en URL ABSOLUE avec la query signée, et on
            // donne à ffmpeg ce manifeste local autonome.
            String inputUrl = url;
            Path localPlaylist = null;
            try {
                localPlaylist = rewriteHlsAudio(url, referer, AUDIO_DIR.resolve(job.id + ".playlist.m3u8"));
                if (localPlaylist != null) {
                    inputUrl = localPlaylist.toString();
                    System.out.println("[audio] playlist HLS réécrite (groupe audio signé) pour " + hostOf(url));
                }
            } catch (Exception rewriteErr) {
                System.out.println("[audio] réécriture HLS impossible (" + rewriteErr.getMessage()
                        + ") : ffmpeg tente l'URL d'origine");
                localPlaylist = null;
            }
            // P0-5 (mission régression 19/12) — LE SON DOIT PARTIR < 5 s. Les
            // défauts ffmpeg analysent l'entrée jusqu'à 5 Mo / 5 s avant
            // d'écrire le PREMIER octet de sortie : sur un HLS lent, c'était
            // TOUTE la latence mesurée en E2E prod (6-10 s avant le son).
            // probesize 2 Mo + analyzeduration 2 s font partir les premiers
            // octets ADTS en ~2 s. CAS D'ÉCHEC CONNU (E2E 19/12, Uqload) : sur
            // un TS MUXÉ dont la piste audio n'apparaît que tard dans le
            // segment, l'ADTS ne peut pas s'initialiser (« sample rate not
            // set », exit 234) → REPASSE AUTOMATIQUEMENT aux défauts ffmpeg
            // (analyse complète, plus lente mais fiable).
            List<String> baseOpts;
            if (localPlaylist != null) {
                // Manifeste local : autoriser les requêtes https enfants (les
                // segments signés) ; -user_agent / -referer n'existent que pour
                // l'entrée http(s) — sur « file » ffmpeg les refuse.
                baseOpts = List.of(
                        "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin",
                        "-protocol_whitelist", "file,https,tls,tcp");
            } else {
                List<String> head = new ArrayList<>(List.of(
                        "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin",
                        "-user_agent", FETCH_UA));
                if (referer != null && referer.startsWith("http")) head.add("-referer");
                baseOpts = referer != null && referer.startsWith("http")
                        ? List.of(head.get(0), head.get(1), head.get(2), head.get(3), head.get(4), head.get(5), head.get(6), "-referer", referer)
                        : head;
            }
            // Passe rapide (2 Mo / 2 s) : chemin commun.
            List<String> fastOpts = List.of("-rw_timeout", "15000000", "-probesize", "2000000",
                    "-analyzeduration", "2000000", "-fflags", "nobuffer");
            List<String> slowOpts = List.of("-rw_timeout", "15000000");
            Path errFile = AUDIO_DIR.resolve(job.id + ".ffmpeg.err");
            final String ffInput = inputUrl; // capture lambda (effectively final)
            java.util.function.Function<List<String>, Process> launch = (opts) -> {
                try {
                    List<String> full = new ArrayList<>(baseOpts);
                    full.addAll(opts);
                    full.addAll(List.of("-i", ffInput));
                    full.addAll(List.of("-map", "0:a:0", "-vn", "-c:a", "copy", "-f", "adts", tmp.toString()));
                    ProcessBuilder pb2 = new ProcessBuilder(full);
                    pb2.redirectErrorStream(false);
                    pb2.redirectError(errFile.toFile());
                    return pb2.start();
                } catch (IOException e) {
                    throw new RuntimeException(e);
                }
            };
            Process p = launch.apply(fastOpts);
            long t0 = System.currentTimeMillis();
            boolean finished = p.waitFor(MAX_WALL_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
            job.elapsedMs = System.currentTimeMillis() - t0;
            if (!finished) p.destroyForcibly();
            long tmpBytesNow = 0;
            try { if (Files.isRegularFile(tmp)) tmpBytesNow = Files.size(tmp); } catch (IOException ignored) {}
            boolean exitBad = !finished || p.exitValue() != 0;
            if (exitBad && tmpBytesNow > 0) {
                // Extraction PARTIELLE mais lisible (ex. fin de flux hâtive) :
                // la servir telle quelle — des lecteurs ont DÉJÀ commencé le
                // streaming du .part.aac ; le détruire pour une nouvelle passe
                // remettrait leur flux à zéro (échec E2E 19/12 : 256 Ko servis
                // puis reset → le <audio> ne jouait jamais).
                System.out.println("[audio] " + hostOf(url) + " : extraction partielle servie ("
                        + tmpBytesNow + " o, exit " + (finished ? String.valueOf(p.exitValue()) : "timeout") + ")");
                Files.move(tmp, out, java.nio.file.StandardCopyOption.REPLACE_EXISTING,
                        java.nio.file.StandardCopyOption.ATOMIC_MOVE);
                job.bytes = tmpBytesNow;
                job.status = "done";
                Files.deleteIfExists(errFile);
                return;
            }
            if (exitBad) {
                // Rien n'a encore été servi (0 o) : repli analyse complète
                // (défauts ffmpeg) — le TS muxé à l'audio tardive a besoin de
                // toute la durée d'analyse pour initialiser l'ADTS.
                System.out.println("[audio] " + hostOf(url)
                        + " : analyse rapide insuffisante (exit " + (finished ? String.valueOf(p.exitValue()) : "timeout")
                        + ") — nouvelle tentative avec l'analyse complète");
                Files.deleteIfExists(tmp);
                p = launch.apply(slowOpts);
                t0 = System.currentTimeMillis();
                finished = p.waitFor(MAX_WALL_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
                job.elapsedMs = System.currentTimeMillis() - t0;
                if (!finished) p.destroyForcibly();
            }
            if (p.exitValue() != 0 || !Files.isRegularFile(tmp) || Files.size(tmp) == 0) {
                job.status = "error";
                String stderr = "";
                try { stderr = Files.readString(errFile, java.nio.charset.StandardCharsets.UTF_8); } catch (IOException ignored) {}
                Files.deleteIfExists(errFile);
                job.error = "ffmpeg " + p.exitValue() + " : "
                        + stderr.replaceAll("\n", " ").substring(0, Math.min(stderr.length(), 220));
                Files.deleteIfExists(tmp);
                return;
            }
            if (Files.size(tmp) > MAX_BYTES) {
                job.status = "error";
                job.error = "flux audio trop volumineux";
                Files.deleteIfExists(tmp);
                return;
            }
            Files.move(tmp, out, java.nio.file.StandardCopyOption.REPLACE_EXISTING,
                    java.nio.file.StandardCopyOption.ATOMIC_MOVE);
            job.bytes = Files.size(out);
            job.status = "done";
        } catch (Throwable t) {
            job.status = "error";
            job.error = String.valueOf(t.getMessage() == null ? t.getClass().getSimpleName() : t.getMessage());
        } finally {
            if (acquired) GUARD.release();
            IN_FLIGHT.decrementAndGet();
        }
    }

    /** Job par id (a…) — statut vivant d'abord, puis fichier servi. */
    static Job byFileId(String id) {
        if (id == null || id.isBlank() || !id.matches("a[a-z0-9]+-[a-z0-9]+")) return null;
        Job live = JOBS.get(id);
        if (live != null) return live;
        Path f = AUDIO_DIR.resolve(id + ".aac");
        if (!Files.isRegularFile(f)) return null;
        Job probe = new Job(id);
        try { probe.bytes = Files.size(f); } catch (IOException ignored) {}
        probe.status = "done";
        return probe;
    }

    /** Statut d'un job par sa clé (retournée à start). */
    static Job byKey(String key) { return JOBS.get(key); }

    /** Purge des fichiers périmés (TTL) — appelé à chaque /audio/file. */
    static void purge() {
        try (DirectoryStream<Path> ds = Files.newDirectoryStream(AUDIO_DIR, "*.{aac,part.aac,playlist.m3u8}")) {
            long now = System.currentTimeMillis();
            for (Path p : ds) {
                try {
                    if (now - Files.getLastModifiedTime(p).toMillis() > FILE_TTL_MS) Files.deleteIfExists(p);
                } catch (IOException ignored) {}
            }
        } catch (IOException ignored) {}
    }

    static Map<String, Object> describe(Job job) {
        Map<String, Object> out = new HashMap<>();
        out.put("status", job.status);
        out.put("bytes", job.bytes);
        out.put("elapsedMs", job.elapsedMs);
        out.put("inFlight", IN_FLIGHT.get());
        if (job.error != null) out.put("error", job.error);
        return out;
    }

    /* ------------------------------------------------------------- */
    /* HLS signé : réécriture de la chaîne playlist -> segments       */
    /* ------------------------------------------------------------- */

    private static final java.util.regex.Pattern AUDIO_GROUP_RE = java.util.regex.Pattern.compile(
            "#EXT-X-MEDIA:TYPE=AUDIO[^\r\n]*?URI=\"([^\"]+)\"", java.util.regex.Pattern.CASE_INSENSITIVE);
    private static final java.util.regex.Pattern VARIANT_RE = java.util.regex.Pattern.compile(
            "#EXT-X-STREAM-INF[^\r\n]*\r?\n([^#\r\n][^\r\n]*)");

    /** UA envoyé aux hébergeurs (identique à la commande ffmpeg). */
    private static final String FETCH_UA = "Mozilla/5.0 (NetflyAudio)";

    /**
     * Télécharge la chaîne HLS du flux et écrit un manifeste LOCAL où chaque
     * URI est une URL absolue portant la query signée du parent. Renvoie le
     * chemin du fichier écrit, ou null si le flux n'est pas un HLS en besoin
     * de réécriture (mp4 direct, m3u8 déjà autonome sans query).
     */
    static Path rewriteHlsAudio(String url, String referer, Path target) throws IOException {
        if (!url.toLowerCase().contains(".m3u8")) return null;
        String query = uriQuery(url);
        String master = httpText(url, referer);
        String childUri = null;
        var am = AUDIO_GROUP_RE.matcher(master);
        if (am.find()) childUri = am.group(1).trim();
        if (childUri == null || childUri.isBlank()) {
            var vm = VARIANT_RE.matcher(master);
            if (vm.find()) childUri = vm.group(1).trim();
        }
        if (childUri == null || childUri.isBlank()) return null;
        java.net.URI abs = java.net.URI.create(url).resolve(childUri.replaceAll(" ", "%20"));
        String childUrl = abs.toString();
        // La signature du parent ne porte pas : on l'ajoute aux enfants.
        if (query != null && !query.isBlank() && !childUrl.contains(query)) {
            childUrl = childUrl + (childUrl.contains("?") ? "&" : "?") + query;
        }
        String child = httpText(childUrl, referer);
        StringBuilder sb = new StringBuilder(child.length() + 512);
        boolean changed = false;
        for (String line : child.split("\r?\n", -1)) {
            String t = line.trim();
            if (t.isEmpty()) { sb.append(line).append('\n'); continue; }
            if (t.startsWith("#")) {
                // Les tags EXT-X-KEY/EXT-X-MAP peuvent porter des URI relatives.
                var km = java.util.regex.Pattern.compile("URI=\"([^\"]+)\"").matcher(t);
                StringBuilder fixed = new StringBuilder();
                int last = 0;
                while (km.find()) {
                    String u = km.group(1);
                    if (u.startsWith("http") || u.startsWith("data:")) continue;
                    String nu = java.net.URI.create(childUrl).resolve(u.replaceAll(" ", "%20")).toString();
                    if (query != null && !query.isBlank() && !nu.contains(query)
                            && !nu.toLowerCase().endsWith(".m3u8")) {
                        nu = nu + (nu.contains("?") ? "&" : "?") + query;
                    }
                    fixed.append(t, last, km.start(1)).append(nu);
                    last = km.end(1);
                    changed = true;
                }
                if (last > 0) { fixed.append(t, last, t.length()); sb.append(fixed).append('\n'); }
                else sb.append(line).append('\n');
                continue;
            }
            // URI de segment : URL absolue + signature du parent.
            String nu = java.net.URI.create(childUrl).resolve(t.replaceAll(" ", "%20")).toString();
            if (query != null && !query.isBlank() && !nu.contains(query)) {
                nu = nu + (nu.contains("?") ? "&" : "?") + query;
            }
            sb.append(nu).append('\n');
            changed = true;
        }
        if (!changed) return null;
        Files.writeString(target, sb.toString(), java.nio.charset.StandardCharsets.UTF_8);
        return target;
    }

    /** Query de l'URL (sans le « ? »), null si absente. */
    private static String uriQuery(String url) {
        int q = url.indexOf('?');
        return q < 0 ? null : url.substring(q + 1);
    }

    /** Hôte lisible pour les logs (ex. v6.vidzy.org). */
    private static String hostOf(String url) {
        try { return java.net.URI.create(url).getHost(); }
        catch (Exception e) { return "?"; }
    }

    /** GET texte avec UA + Referer optionnel (gestion d'erreur via IOException). */
    private static String httpText(String url, String referer) throws IOException {
        java.net.http.HttpClient client = java.net.http.HttpClient.newBuilder()
                .followRedirects(java.net.http.HttpClient.Redirect.NORMAL).build();
        var rb = java.net.http.HttpRequest.newBuilder(java.net.URI.create(url))
                .timeout(java.time.Duration.ofSeconds(12))
                .header("User-Agent", FETCH_UA)
                .header("Accept", "*/*");
        if (referer != null && referer.startsWith("http")) rb.header("Referer", referer);
        java.net.http.HttpResponse<String> resp;
        try {
            resp = client.send(rb.build(), java.net.http.HttpResponse.BodyHandlers.ofString());
        } catch (InterruptedException ie) {
            Thread.currentThread().interrupt();
            throw new IOException("interrompu sur " + hostOf(url), ie);
        }
        if (resp.statusCode() / 100 != 2) {
            throw new IOException("HTTP " + resp.statusCode() + " sur " + hostOf(url));
        }
        return resp.body();
    }
}
