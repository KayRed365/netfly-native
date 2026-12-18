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
            List<String> cmd = new ArrayList<>(List.of(
                    "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin",
                    "-user_agent", "Mozilla/5.0 (NetflyAudio)",
                    "-i", url));
            if (referer != null && referer.startsWith("http")) cmd.addAll(List.of("-referer", referer));
            cmd.addAll(List.of("-map", "0:a:0", "-vn", "-c:a", "copy", "-f", "adts", tmp.toString()));
            ProcessBuilder pb = new ProcessBuilder(cmd);
            pb.redirectErrorStream(false);
            Process p = pb.start();
            StringBuilder err = new StringBuilder();
            Thread errT = new Thread(() -> {
                try (var in = p.getErrorStream()) {
                    err.append(new String(in.readAllBytes(), java.nio.charset.StandardCharsets.UTF_8));
                } catch (IOException ignored) {}
            }, "ffmpeg-stderr");
            errT.setDaemon(true);
            errT.start();
            long t0 = System.currentTimeMillis();
            boolean finished = p.waitFor(MAX_WALL_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
            job.elapsedMs = System.currentTimeMillis() - t0;
            if (!finished) {
                p.destroyForcibly();
                job.status = "error";
                job.error = "délai dépassé (" + (MAX_WALL_MS / 60000) + " min)";
                Files.deleteIfExists(tmp);
                return;
            }
            if (p.exitValue() != 0 || !Files.isRegularFile(tmp) || Files.size(tmp) == 0) {
                job.status = "error";
                job.error = "ffmpeg " + p.exitValue() + " : "
                        + err.toString().replaceAll("\n", " ").substring(0, Math.min(err.length(), 220));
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
        try (DirectoryStream<Path> ds = Files.newDirectoryStream(AUDIO_DIR, "*.{aac,part.aac}")) {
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
}
