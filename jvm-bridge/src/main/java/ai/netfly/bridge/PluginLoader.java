package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.JsonElement;
import io.github.kksimp.dex2jvm.DexConverter;

import java.io.*;
import java.lang.reflect.Method;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.regex.Pattern;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/**
 * PluginLoader converts a `.cs3` archive to JVM class bytes via dex2jvm and
 * loads the requested class into an isolated class loader.
 *
 * <p>Conversion: a .cs3 is a ZIP; we extract every {@code classes*.dex} entry,
 * open a dex2jvm {@link DexConverter.Session}, and delegate class loading to
 * it on demand. All Android mock packages live in the shared parent loader so
 * every plugin sees the same mock objects, and so the bridge's own classes
 * (Gson, etc.) don't collide.
 *
 * <p>Caching: we keep one {@link DexConverter.Session} per .cs3 path, keyed
 * by the file's last-modified time. A re-downloaded plugin automatically gets
 * a fresh session. Sessions are cheap to query (a few hundred ns per class)
 * but cost ~0.5-5 s to open depending on DEX size, so the first call after
 * install pays that cost and subsequent calls are free.
 */
public final class PluginLoader {

    // Session cache: cs3 absolute path -> (last-modified, Session, ClassLoader)
    private static final Map<String, Entry> SESSIONS = new ConcurrentHashMap<>();
    private static final Gson GSON = new Gson();

    /**
     * Secondary dex entries in a .cs3 ZIP.
     *
     * <p>Written as a compiled Pattern rather than an inline String.matches
     * argument on purpose: the inline form previously read
     * {@code "classes[0-9]+\.dex"}, and {@code \.} is not a legal escape in a
     * Java string literal, so javac refused the file outright. A constant
     * keeps the double backslash in one reviewable place and compiles the
     * pattern once instead of once per ZIP entry.
     */
    private static final Pattern SECONDARY_DEX = Pattern.compile("classes[0-9]+\\.dex");

    // The Android mocks live in this loader's classpath; every plugin's
    // class loader delegates to it, so there is exactly one copy of each
    // mock object across all loaded plugins.
    private static final ClassLoader PARENT_LOADER = PluginLoader.class.getClassLoader();

    private record Entry(long mtime, DexConverter.Session session, ClassLoader loader) {}

    // ------------------------------------------------------------------ //
    //  Public API                                                           //
    // ------------------------------------------------------------------ //

    public static boolean isDex2jvmAvailable() {
        try {
            Class.forName("io.github.kksimp.dex2jvm.DexConverter");
            return true;
        } catch (ClassNotFoundException e) {
            return false;
        }
    }

    /** Warm the class-hierarchy oracle in a background thread so the first
     *  plugin call does not stall. */
    public static void warmUp() {
        Thread t = new Thread(() -> {
            try {
                Class.forName("io.github.kksimp.dex2jvm.DexConverter");
                NetflyBridge.log("dex2jvm class-hierarchy oracle warmed");
            } catch (Exception ignored) {}
        }, "dex2jvm-warmup");
        t.setDaemon(true);
        t.start();
    }

    /**
     * Loads {@code className} from {@code cs3Path} and invokes {@code methodName}
     * with {@code args} serialised as the first String parameter (JSON).
     *
     * <p>Contract with the plugin side: the bridge always calls a static method
     * whose only parameter is a {@code String} containing the JSON args, and
     * which returns a value that is then serialised back to JSON. This keeps
     * the calling convention trivially reflectable and avoids trying to
     * bind Kotlin coroutines directly.
     */
    public static Object invoke(String cs3Path, String className, String methodName, JsonElement args)
            throws PluginException {
        ClassLoader loader = sessionFor(cs3Path).loader();

        Class<?> cls;
        try {
            cls = loader.loadClass(className);
        } catch (ClassNotFoundException e) {
            throw new PluginException("CLASS_NOT_FOUND",
                    "class " + className + " not found in " + cs3Path, null);
        }

        // Look for a static method named `methodName` with a single String
        // parameter (JSON), falling back to a no-arg method.
        String argsJson = args != null ? GSON.toJson(args) : "{}";
        Method method;
        Object[] callArgs;
        try {
            method   = cls.getMethod(methodName, String.class);
            callArgs = new Object[]{argsJson};
        } catch (NoSuchMethodException e) {
            try {
                method   = cls.getMethod(methodName);
                callArgs = new Object[0];
            } catch (NoSuchMethodException e2) {
                throw new PluginException("METHOD_NOT_FOUND",
                        className + "." + methodName + "(String?) not found", null);
            }
        }

        try {
            return method.invoke(null, callArgs);
        } catch (Exception e) {
            Throwable cause = e.getCause() != null ? e.getCause() : e;
            StringWriter sw = new StringWriter();
            cause.printStackTrace(new PrintWriter(sw));
            throw new PluginException("PLUGIN_ERROR", cause.getMessage(), sw.toString());
        }
    }

    // ------------------------------------------------------------------ //
    //  Session cache                                                        //
    // ------------------------------------------------------------------ //

    private static Entry sessionFor(String cs3Path) throws PluginException {
        Path p = Path.of(cs3Path);
        long mtime;
        try {
            mtime = Files.getLastModifiedTime(p).toMillis();
        } catch (IOException e) {
            throw new PluginException("FILE_NOT_FOUND", ".cs3 not found: " + cs3Path, null);
        }

        Entry existing = SESSIONS.get(cs3Path);
        if (existing != null && existing.mtime() == mtime) return existing;

        byte[][] dexes = extractDex(p);
        DexConverter.Session session = DexConverter.open(dexes);
        // Warm the cross-class repointing plan in the background so the
        // first actual class request doesn't stall in findClass.
        Thread t = new Thread(session::prepare, "dex2jvm-prepare");
        t.setDaemon(true);
        t.start();

        ClassLoader loader = new DexLoader(session, PARENT_LOADER);
        Entry entry = new Entry(mtime, session, loader);
        SESSIONS.put(cs3Path, entry);
        return entry;
    }

    /** Extracts every {@code classes*.dex} from the .cs3 ZIP. */
    private static byte[][] extractDex(Path cs3) throws PluginException {
        java.util.List<byte[]> dexes = new java.util.ArrayList<>();
        try (ZipFile zf = new ZipFile(cs3.toFile())) {
            java.util.Enumeration<? extends ZipEntry> entries = zf.entries();
            while (entries.hasMoreElements()) {
                ZipEntry entry = entries.nextElement();
                if (entry.isDirectory()) continue;
                String name = entry.getName();
                if (name.equals("classes.dex") || SECONDARY_DEX.matcher(name).matches()) {
                    try (InputStream in = zf.getInputStream(entry)) {
                        dexes.add(in.readAllBytes());
                    }
                }
            }
        } catch (IOException e) {
            throw new PluginException("CS3_READ_ERROR", "cannot read " + cs3 + ": " + e.getMessage(), null);
        }
        if (dexes.isEmpty()) {
            throw new PluginException("NO_DEX", "no classes.dex found in " + cs3, null);
        }
        return dexes.toArray(new byte[0][]);
    }

    // ------------------------------------------------------------------ //
    //  On-demand class loader backed by a dex2jvm Session                  //
    // ------------------------------------------------------------------ //

    private static final class DexLoader extends ClassLoader {
        private final DexConverter.Session session;
        private final Map<String, Class<?>> cache = new ConcurrentHashMap<>();

        DexLoader(DexConverter.Session session, ClassLoader parent) {
            super(parent);
            this.session = session;
        }

        @Override
        protected Class<?> findClass(String name) throws ClassNotFoundException {
            Class<?> cached = cache.get(name);
            if (cached != null) return cached;

            byte[] bytes = session.classBytes(name);
            if (bytes == null) throw new ClassNotFoundException(name);

            Class<?> cls = defineClass(name, bytes, 0, bytes.length);
            cache.put(name, cls);
            return cls;
        }
    }

    // ------------------------------------------------------------------ //
    //  Exceptions                                                           //
    // ------------------------------------------------------------------ //

    public static final class PluginException extends Exception {
        private final String code;
        private final String details;

        public PluginException(String code, String message, String details) {
            super(message);
            this.code = code;
            this.details = details;
        }

        public String code() { return code; }
        public String details() { return details; }
    }
}
