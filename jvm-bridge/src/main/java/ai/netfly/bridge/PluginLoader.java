package ai.netfly.bridge;

import com.google.gson.Gson;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import io.github.kksimp.dex2jvm.DexConverter;

import java.io.*;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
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
 * by the file's last-modified time.
 */
public final class PluginLoader {

    private static final Map<String, Entry> SESSIONS = new ConcurrentHashMap<>();
    private static final Gson GSON = new Gson();

    /** Secondary dex entries in a .cs3 ZIP (double backslash on purpose). */
    private static final Pattern SECONDARY_DEX = Pattern.compile("classes[0-9]+\\.dex");

    private static final ClassLoader PARENT_LOADER = PluginLoader.class.getClassLoader();

    record Entry(long mtime, DexConverter.Session session, ClassLoader loader) {}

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
     * Diagnostic: opens a real .cs3, reads its manifest, tries to load and
     * link the plugin entry class, and reports exactly which class is missing
     * when the Android mocks are incomplete. Never throws: every failure is
     * returned as data so CI can print it.
     */
    public static Map<String, Object> inspect(String cs3Path) {
        Map<String, Object> out = new LinkedHashMap<>();
        Path p = Path.of(cs3Path);
        out.put("file", p.getFileName().toString());
        try {
            out.put("bytes", Files.size(p));
        } catch (IOException e) {
            out.put("stage", "read");
            out.put("error", "cannot stat file: " + e.getMessage());
            return out;
        }

        String pluginClass = null;
        List<String> entries = new ArrayList<>();
        int dexCount = 0;
        try (ZipFile zf = new ZipFile(p.toFile())) {
            java.util.Enumeration<? extends ZipEntry> en = zf.entries();
            while (en.hasMoreElements()) {
                ZipEntry ze = en.nextElement();
                String n = ze.getName();
                if (entries.size() < 12) entries.add(n);
                if (n.equals("classes.dex") || SECONDARY_DEX.matcher(n).matches()) dexCount++;
            }
            ZipEntry me = zf.getEntry("manifest.json");
            if (me != null) {
                try (InputStream in = zf.getInputStream(me)) {
                    String json = new String(in.readAllBytes(), StandardCharsets.UTF_8);
                    JsonObject mo = GSON.fromJson(json, JsonObject.class);
                    out.put("manifest", mo);
                    if (mo.has("pluginClassName") && !mo.get("pluginClassName").isJsonNull()) {
                        pluginClass = mo.get("pluginClassName").getAsString();
                    }
                }
            } else {
                out.put("manifest", null);
            }
        } catch (IOException e) {
            out.put("stage", "zip");
            out.put("error", "not a readable zip: " + e.getMessage());
            return out;
        }
        out.put("zipEntriesSample", entries);
        out.put("dexFiles", dexCount);
        out.put("pluginClassName", pluginClass);
        if (pluginClass == null) {
            out.put("stage", "manifest");
            out.put("error", "manifest.json has no pluginClassName");
            return out;
        }

        long t0 = System.currentTimeMillis();
        try {
            Entry e = sessionFor(cs3Path);
            out.put("sessionOpenMs", System.currentTimeMillis() - t0);
            Class<?> cls = e.loader().loadClass(pluginClass);
            out.put("loaded", cls.getName());
            out.put("superclass", cls.getSuperclass() == null ? null : cls.getSuperclass().getName());
            // Force linking/verification of the method signatures: a missing
            // Android or CloudStream type surfaces here as NoClassDefFoundError.
            Method[] ms = cls.getDeclaredMethods();
            out.put("declaredMethods", ms.length);
            out.put("stage", "linked");
            out.put("ok", true);
        } catch (PluginException pe) {
            out.put("stage", "open");
            out.put("error", pe.code() + ": " + pe.getMessage());
            out.put("ok", false);
        } catch (Throwable t) {
            out.put("stage", "load");
            out.put("ok", false);
            out.put("errorType", t.getClass().getName());
            out.put("error", String.valueOf(t.getMessage()));
            List<String> chain = new ArrayList<>();
            Throwable c = t.getCause();
            while (c != null && chain.size() < 5) {
                chain.add(c.getClass().getName() + ": " + c.getMessage());
                c = c.getCause();
            }
            out.put("causes", chain);
            if (t instanceof NoClassDefFoundError || t instanceof ClassNotFoundException) {
                out.put("missingClass", String.valueOf(t.getMessage()).replace('/', '.'));
            }
        }
        return out;
    }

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

    static Entry sessionFor(String cs3Path) throws PluginException {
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
        Thread t = new Thread(session::prepare, "dex2jvm-prepare");
        t.setDaemon(true);
        t.start();

        ClassLoader loader = new DexLoader(session, PARENT_LOADER);
        Entry entry = new Entry(mtime, session, loader);
        SESSIONS.put(cs3Path, entry);
        return entry;
    }

    private static byte[][] extractDex(Path cs3) throws PluginException {
        List<byte[]> dexes = new ArrayList<>();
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
