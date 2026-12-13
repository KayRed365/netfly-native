package ai.netfly.player

import android.content.Context
import android.os.Build
import android.util.Log
import dalvik.system.DexClassLoader
import java.io.File
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.Continuation
import kotlin.coroutines.intrinsics.COROUTINE_SUSPENDED
import kotlin.coroutines.intrinsics.suspendCoroutineUninterceptedOrReturn
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject

/**
 * Moteur d'exécution des plugins .cs3 (CloudStream) sur Android, sans JVM
 * desktop : un `DexClassLoader` charge le dex du plugin directement depuis le
 * fichier .cs3 (un APK), avec le classloader de l'app comme parent — qui
 * embarque `library-android` (com.lagradost.cloudstream3.* compilé pour
 * Android, ABI identique à celle des dépôts CloudStream) et le mock
 * `plugins.Plugin`.
 *
 * C'est le port Android du pont desktop jvm-bridge : mêmes étapes
 * load() -> providers -> search()/loadLinks(), mêmes formes de réponse JSON
 * que `NetflyBridge`/`PluginExecutor`/`LinkExtractor` (le PWA consomme la
 * même chose), et les liens émis par les extracteurs sont tracés en logcat
 * (`[extractor] host (Impl) -> url`) pour les preuves CI.
 */
object Cs3Host {
    private const val TAG = "Cs3Host"
    private const val LOAD_LINKS_TIMEOUT_MS = 60_000L
    private const val EXTRACT_TIMEOUT_MS = 45_000L

    class Session(val loader: DexClassLoader, val entryClass: String, val instance: Any)

    private val sessions = ConcurrentHashMap<String, Session>()

    // ------------------------------------------------------------------
    // Chargement du plugin
    // ------------------------------------------------------------------

    private fun keyOf(cs3Path: String): String {
        val f = File(cs3Path)
        return "$cs3Path:${if (f.exists()) f.lastModified() else -1}"
    }

    /** Session mise en cache par (chemin, mtime) : load() n'est appelé qu'une fois. */
    fun session(context: Context, cs3Path: String, className: String?): Session {
        val key = keyOf(cs3Path)
        sessions[key]?.let { return it }
        val entry = className?.takeIf { it.isNotBlank() } ?: manifestClass(cs3Path)
        if (entry.isNullOrBlank()) {
            throw IllegalArgumentException("manifest.json has no pluginClassName ($cs3Path)")
        }
        val opt = File(context.cacheDir, "cs3_opt").apply { mkdirs() }
        // Un .cs3 est un APK (zip contenant classes*.dex) : DexClassLoader lit direct.
        val loader = DexClassLoader(cs3Path, opt.absolutePath, null, context.classLoader)
        val cls = loader.loadClass(entry)
        val instance = cls.getDeclaredConstructor().newInstance()
        setFieldBestEffort(cls, instance, "filename", cs3Path)
        val how = invokeLoad(context, cls, instance)
        if (how == null) throw IllegalStateException("no load() method on $entry")
        Log.i(TAG, "plugin loaded via $how : $entry ($cs3Path)")
        val s = Session(loader, entry, instance)
        sessions[key] = s
        purgeStale(key)
        return s
    }

    private fun purgeStale(keepKey: String) {
        val prefix = keepKey.substringBeforeLast(':')
        for (k in sessions.keys) {
            if (k != keepKey && k.startsWith("$prefix:")) sessions.remove(k)
        }
    }

    private fun manifestClass(cs3Path: String): String? = try {
        java.util.zip.ZipFile(cs3Path).use { zip ->
            val entry = zip.getEntry("manifest.json") ?: return null
            val text = zip.getInputStream(entry).readBytes().toString(Charsets.UTF_8)
            JSONObject(text).optString("pluginClassName").ifBlank { null }
        }
    } catch (t: Throwable) {
        Log.w(TAG, "manifest.json illisible pour $cs3Path : ${t.message}")
        null
    }

    /** Port de PluginExecutor.invokeLoad : load(Context) déclaré d'abord, load() ensuite. */
    /**
     * Affecte un champ du plugin par réflexion, en tolérant l'absence :
     * CloudStream déclare `filename` dans ses versions récentes, pas toujours
     * sur le champ exact ni avec le même type — un échec ne doit jamais
     * empêcher le chargement du plugin (best effort).
     */
    private fun setFieldBestEffort(cls: Class<*>, instance: Any, name: String, value: String) {
        var c: Class<*>? = cls
        while (c != null) {
            try {
                val f = c.getDeclaredField(name)
                f.isAccessible = true
                f.set(instance, value)
                return
            } catch (_: NoSuchFieldException) {
                c = c.superclass
            } catch (t: Throwable) {
                Log.w(TAG, "setField '$name' rejected on ${cls.name}: ${t.message}")
                return
            }
        }
        Log.i(TAG, "no field '$name' on ${cls.name} (best effort, ignoré)")
    }

    private fun invokeLoad(context: Context, cls: Class<*>, instance: Any): String? {
        for (m in cls.declaredMethods) {
            if (m.name != "load" || m.isBridge || m.isSynthetic) continue
            val types = m.parameterTypes
            try {
                if (types.size == 1 && Context::class.java == types[0]) {
                    m.isAccessible = true
                    m.invoke(instance, context)
                    return "declared load(Context)"
                }
                if (types.isEmpty()) {
                    m.isAccessible = true
                    m.invoke(instance)
                    return "declared load()"
                }
            } catch (e: InvocationTargetException) {
                throw (e.cause ?: e)
            }
        }
        val inherited = findMethod(cls, "load", 0) ?: return null
        callBlocking(instance, inherited)
        return "inherited load()"
    }

    // ------------------------------------------------------------------
    // Providers (APIHolder) — chaque plugin a son propre classloader, on
    // retient donc les providers enregistrés par SON dex.
    // ------------------------------------------------------------------

    // Réflexion PURE : aucune classe de la librairie n'est référencée à la
    // compilation (ses métadonnées Kotlin 2.4 seraient illisibles par notre
    // compilateur 2.2.10). Le module tauri-android reste inchangé.
    private fun allProviders(): List<Any> = try {
        val holder = Class.forName("com.lagradost.cloudstream3.APIHolder", true, appClassLoader())
        val instance = holder.getDeclaredField("INSTANCE").get(null)
        @Suppress("UNCHECKED_CAST")
        (instance.javaClass.getMethod("getAllProviders").invoke(instance) as? List<Any>) ?: emptyList()
    } catch (t: Throwable) {
        Log.w(TAG, "APIHolder.getAllProviders indisponible : ${t.message}")
        emptyList()
    }

    private fun appClassLoader(): ClassLoader = this::class.java.classLoader ?: ClassLoader.getSystemClassLoader()

    private fun pluginProviders(session: Session): List<Any> =
        allProviders().filter { it.javaClass.classLoader === session.loader }

    private fun providerNamed(session: Session, providerName: String?): Any? {
        val candidates = pluginProviders(session)
        if (candidates.isEmpty()) return null
        if (providerName.isNullOrBlank() || "null".equals(providerName, ignoreCase = true)) {
            return candidates.first()
        }
        for (api in candidates) {
            val n = str(api, "getName") ?: continue
            if (providerName.equals(n, ignoreCase = true)) return api
        }
        return candidates.first()
    }

    // ------------------------------------------------------------------
    // Appel de fonctions suspend Kotlin par réflexion (port de SuspendCaller)
    // ------------------------------------------------------------------

    private fun isSuspend(m: Method): Boolean {
        val p = m.parameterTypes
        return p.isNotEmpty() && Continuation::class.java.isAssignableFrom(p[p.size - 1])
    }

    private fun findMethod(cls: Class<*>, name: String, argCount: Int): Method? {
        var c: Class<*>? = cls
        var plain: Method? = null
        while (c != null && c != Any::class.java) {
            for (m in c.declaredMethods) {
                if (m.name != name) continue
                val params = m.parameterTypes.size
                if (isSuspend(m)) {
                    if (params - 1 == argCount) return m
                } else if (params == argCount && plain == null) {
                    plain = m
                }
            }
            c = c.superclass
        }
        return plain
    }

    private suspend fun callSuspend(target: Any?, method: Method, vararg args: Any?): Any? {
        method.isAccessible = true
        return suspendCoroutineUninterceptedOrReturn { cont ->
            val full = args.toList() + cont
            try {
                method.invoke(target, *full.toTypedArray())
            } catch (e: InvocationTargetException) {
                throw (e.cause ?: e)
            }
        }
    }

    private fun invokePlain(target: Any?, method: Method, vararg args: Any?): Any? {
        method.isAccessible = true
        return try {
            method.invoke(target, *args)
        } catch (e: InvocationTargetException) {
            throw (e.cause ?: e)
        }
    }

    /** Suspend -> runBlocking ; plain -> invocation directe. */
    private fun callBlocking(target: Any?, method: Method, vararg args: Any?): Any? = runBlocking {
        if (isSuspend(method)) {
            callSuspend(target, method, *args)
        } else {
            invokePlain(target, method, *args)
        }
    }

    // ------------------------------------------------------------------
    // Description des objets (port de LinkExtractor/PluginExecutor)
    // ------------------------------------------------------------------

    private fun str(target: Any?, getter: String): String? = try {
        val g = target?.javaClass?.getMethod(getter) ?: return null
        g.isAccessible = true
        val v = g.invoke(target)
        v?.toString()
    } catch (t: Throwable) {
        null
    }

    private fun num(target: Any?, getter: String): Int? = try {
        val g = target?.javaClass?.getMethod(getter) ?: return null
        g.isAccessible = true
        (g.invoke(target) as? Number)?.toInt()
    } catch (t: Throwable) {
        null
    }

    private fun firstNonBlank(a: String?, b: String?): String? =
        if (!a.isNullOrBlank()) a else b

    private fun typeOf(url: String?, declared: String?): String {
        val u = (url ?: "").lowercase(Locale.ROOT)
        if (u.startsWith("magnet:") || u.endsWith(".torrent")) return "torrent"
        if (u.contains(".m3u8")) return "hls"
        if (u.contains(".mpd")) return "dash"
        if (u.contains(".mp4") || u.contains(".mkv")) return "mp4"
        val d = (declared ?: "").lowercase(Locale.ROOT)
        if (d.contains("m3u8") || d.contains("hls")) return "hls"
        if (d.contains("dash")) return "dash"
        if (d.contains("video")) return "mp4"
        return if (u.isEmpty()) "unknown" else "mp4"
    }

    private fun languageOf(label: String): String {
        val l = label.lowercase(Locale.ROOT)
        if (l.contains("vostfr") || l.contains("subfr")) return "vostfr"
        if (l.contains("multi")) return "multi"
        if (l.contains("vf") || l.contains("french")) return "vf"
        if (l.contains("vo") || l.contains("eng")) return "vo"
        return "unknown"
    }

    /** Une ligne par lien émis : `[extractor] host (Impl) -> url` (preuve CI). */
    private fun logCapture(emitted: Any?) {
        try {
            val url = str(emitted, "getUrl")
            val host = firstNonBlank(str(emitted, "getSource"), str(emitted, "getName"))
            val impl = emitted?.javaClass?.simpleName ?: "null"
            Log.d(TAG, "[extractor] ${host ?: "?"} ($impl) -> ${(url ?: "?").take(160)}")
        } catch (t: Throwable) {
            // le logging ne doit jamais casser l'extraction
        }
    }

    private fun describeLinks(links: List<Any?>): List<Map<String, Any?>> {
        val out = ArrayList<Map<String, Any?>>()
        for (link in links) {
            if (link == null) continue
            val url = str(link, "getUrl")
            val name = str(link, "getName")
            val row = linkedMapOf<String, Any?>(
                "host" to firstNonBlank(str(link, "getSource"), name),
                "impl" to link.javaClass.simpleName,
                "url" to url,
                "referer" to str(link, "getReferer"),
                "quality" to num(link, "getQuality"),
                "lang" to languageOf(name ?: ""),
                "type" to typeOf(url, str(link, "getType")),
            )
            out.add(row)
            if (out.size >= 40) break
        }
        return out
    }

    private fun describeSubtitles(subs: List<Any?>): List<Map<String, Any?>> {
        val out = ArrayList<Map<String, Any?>>()
        for (s in subs) {
            if (s == null) continue
            out.add(
                linkedMapOf<String, Any?>(
                    "lang" to firstNonBlank(str(s, "getLang"), str(s, "getName")),
                    "url" to str(s, "getUrl"),
                )
            )
            if (out.size >= 25) break
        }
        return out
    }

    private fun distinctHosts(sources: List<Map<String, Any?>>): List<String> {
        val seen = LinkedHashSet<String>()
        for (s in sources) {
            val h = s["host"]?.toString()
            if (!h.isNullOrBlank()) seen.add(h)
        }
        return seen.toList()
    }

    private fun missingClass(t: Throwable): String? {
        var x: Throwable? = t
        while (x != null) {
            if (x is NoClassDefFoundError || x is ClassNotFoundException) {
                return x.message?.replace('/', '.')
            }
            x = x.cause
        }
        return null
    }

    private fun describeResults(raw: Any?): List<Map<String, Any?>> {
        val out = ArrayList<Map<String, Any?>>()
        if (raw == null) return out
        var listLike: Any? = raw
        if (raw !is Iterable<*>) {
            for (getter in arrayOf("getItems", "getList", "getResults", "component1")) {
                try {
                    val g = raw.javaClass.getMethod(getter)
                    g.isAccessible = true
                    val v = g.invoke(raw)
                    if (v is Iterable<*>) { listLike = v; break }
                } catch (t: Throwable) { }
            }
        }
        if (listLike !is Iterable<*>) return out
        for (item in listLike) {
            if (item == null) continue
            val row = linkedMapOf<String, Any?>(
                "type" to item.javaClass.simpleName,
                "name" to firstNonBlank(str(item, "getName"), fieldString(item, "name")),
                "url" to firstNonBlank(str(item, "getUrl"), fieldString(item, "url")),
                "posterUrl" to firstNonBlank(str(item, "getPosterUrl"), fieldString(item, "posterUrl")),
            )
            out.add(row)
            if (out.size >= 25) break
        }
        return out
    }

    private fun fieldString(target: Any, field: String): String? = try {
        var c: Class<*>? = target.javaClass
        while (c != null && c != Any::class.java) {
            try {
                val f = c!!.getDeclaredField(field)
                f.isAccessible = true
                val v = f.get(target)
                if (v != null) return v.toString()
            } catch (t: NoSuchFieldException) { }
            c = c.superclass
        }
        null
    } catch (t: Throwable) {
        null
    }

    private fun fail(out: LinkedHashMap<String, Any?>, stage: String, t: Throwable) {
        out["stage"] = stage
        out["ok"] = false
        out["errorType"] = t.javaClass.name
        out["error"] = t.message ?: t.toString()
        missingClass(t)?.let { out["missingClass"] = it }
        Log.w(TAG, "échec $stage : ${t.javaClass.simpleName}: ${t.message}")
    }

    // ------------------------------------------------------------------
    // Actions exposées au pont Rust (mêmes formes que NetflyBridge)
    // ------------------------------------------------------------------

    fun health(): Map<String, Any?> = linkedMapOf(
        "jvmVersion" to "ART ${System.getProperty("java.vm.version")} (dex natif, pas de JVM desktop)",
        "os" to "Android ${Build.VERSION.RELEASE}",
        "dex2jvmAvailable" to false,
        "engine" to "dex",
        "sessionCount" to sessions.size,
    )

    /**
     * Port de PluginLoader.invoke : invocation générique d'une méthode du
     * provider (ou du point d'entrée). Args JSON en texte, conversion best
     * effort vers les types déclarés. Réponse best-effort (jamais de throw).
     */
    fun invoke(
        context: Context,
        pluginPath: String,
        className: String?,
        method: String,
        argsJson: String,
    ): Map<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        out["method"] = method
        try {
            val s = session(context, pluginPath, className)
            val target = providerNamed(s, null) ?: s.instance
            val arr = JSONArray(if (argsJson.isBlank()) "[]" else argsJson)
            val count = arr.length()
            val m = findMethod(target.javaClass, method, count)
                ?: throw IllegalStateException("no method '$method' with $count arg(s) on ${target.javaClass.name}")
            val params = m.parameterTypes
            val converted = (0 until count).map { i -> convertArg(arr.opt(i), params[i]) }.toTypedArray()
            val raw = runBlocking {
                withTimeoutOrNull(LOAD_LINKS_TIMEOUT_MS) { callBlocking(target, m, *converted) }
            }
            out["result"] = raw?.toString()
            out["ok"] = true
        } catch (t: Throwable) {
            out["ok"] = false
            out["errorType"] = t.javaClass.name
            out["error"] = t.message ?: t.toString()
            missingClass(t)?.let { out["missingClass"] = it }
        }
        return out
    }

    private fun convertArg(value: Any?, type: Class<*>): Any? = when (type) {
        String::class.java -> value?.toString()
        java.lang.Integer.TYPE -> (value as? Number)?.toInt()
        java.lang.Long.TYPE -> (value as? Number)?.toLong()
        java.lang.Double.TYPE -> (value as? Number)?.toDouble()
        java.lang.Float.TYPE -> (value as? Number)?.toFloat()
        java.lang.Boolean.TYPE -> (value as? Boolean) ?: value?.toString()?.toBooleanStrictOrNull()
        else -> value
    }

    fun searchOne(context: Context, plugin: JSONObject, query: String): Map<String, Any?> {
        val path = plugin.optString("pluginPath")
        val label = plugin.optString("name").ifBlank { path }
        val className = plugin.optString("className").ifBlank { null }
        val providerName = plugin.optString("provider").ifBlank { null }
        val out = LinkedHashMap<String, Any?>()
        val t0 = System.currentTimeMillis()
        try {
            val s = session(context, path, className)
            val target = providerNamed(s, providerName)
            if (target == null) {
                out["ok"] = false
                out["stage"] = "search"
                out["error"] = "no provider registered by load()"
            } else {
                out["searchProvider"] = str(target, "getName")
                out["query"] = query
                val m = findMethod(target.javaClass, "search", 2)
                val raw = if (m != null) {
                    callBlocking(target, m, query, 1)
                } else {
                    val m1 = findMethod(target.javaClass, "search", 1)
                        ?: throw IllegalStateException("provider has no search(String[,int]) method")
                    callBlocking(target, m1, query)
                }
                out["searchMs"] = System.currentTimeMillis() - t0
                out["rawType"] = raw?.javaClass?.name
                val results = describeResults(raw)
                out["results"] = results
                out["resultCount"] = results.size
                out["stage"] = "searched"
                out["ok"] = true
            }
        } catch (t: Throwable) {
            fail(out, "search", t)
        }
        out["plugin"] = label
        out["elapsedMs"] = System.currentTimeMillis() - t0
        out["results"] = out["results"] ?: emptyList<Any>()
        Log.i(TAG, "search \"$query\" sur $label : ok=${out["ok"]} resultats=${out["resultCount"]} (${out["elapsedMs"]}ms)")
        return out
    }

    /** Port de ParallelPluginSearch : un futur par plugin, timeout par plugin. */
    fun searchMany(context: Context, pluginsJson: String, query: String, timeoutMsIn: Long): Map<String, Any?> = runBlocking {
        val t0 = System.currentTimeMillis()
        val timeoutMs = timeoutMsIn.coerceIn(500L, 30_000L)
        val arr = JSONArray(pluginsJson)
        val perPlugin = (0 until arr.length()).map { arr.getJSONObject(it) }
        val results = perPlugin.map { p ->
            async(Dispatchers.IO) {
                withTimeoutOrNull(timeoutMs) { searchOne(context, p, query) }
                    ?: linkedMapOf<String, Any?>(
                        "ok" to false, "stage" to "timeout", "plugin" to p.optString("name"),
                        "query" to query, "timeoutMs" to timeoutMs, "results" to emptyList<Any>(),
                    )
            }
        }.awaitAll()
        val all = ArrayList<LinkedHashMap<String, Any?>>()
        for (r in results) {
            @Suppress("UNCHECKED_CAST")
            val rows = (r["results"] as? List<Map<String, Any?>>) ?: emptyList()
            for (row in rows) {
                val item = LinkedHashMap(row)
                item["plugin"] = r["plugin"]
                item["provider"] = r["searchProvider"]
                all.add(item)
            }
        }
        linkedMapOf(
            "stage" to "parallel-searched",
            "ok" to true,
            "query" to query,
            "pluginCount" to perPlugin.size,
            "elapsedMs" to System.currentTimeMillis() - t0,
            "resultCount" to all.size,
            "plugins" to results,
            "results" to all,
        )
    }

    /** Port de LinkExtractor.loadLinks : sources directes du provider. */
    fun loadLinks(
        context: Context,
        pluginPath: String,
        className: String?,
        provider: String?,
        data: String,
    ): Map<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        out["stage"] = "loadLinks"
        out["data"] = data
        try {
            val s = session(context, pluginPath, className)
            val target = providerNamed(s, provider)
            if (target == null) {
                out["ok"] = false
                out["error"] = "no provider registered by load()"
                return out
            }
            out["provider"] = str(target, "getName")
            val links = mutableListOf<Any?>()
            val subs = mutableListOf<Any?>()
            val subCb: (Any?) -> Unit = { subs.add(it) }
            val linkCb: (Any?) -> Unit = { link ->
                links.add(link)
                logCapture(link)
            }
            val m = findMethod(target.javaClass, "loadLinks", 4)
                ?: throw IllegalStateException("provider has no loadLinks(data, isCasting, subCb, cb)")
            val t0 = System.currentTimeMillis()
            val accepted = runBlocking {
                withTimeoutOrNull(LOAD_LINKS_TIMEOUT_MS) {
                    callBlocking(target, m, data, java.lang.Boolean.FALSE, subCb, linkCb)
                }
            }
            if (accepted == null && links.isEmpty()) {
                out["timeoutMs"] = LOAD_LINKS_TIMEOUT_MS
                out["error"] = "loadLinks() timed out after ${LOAD_LINKS_TIMEOUT_MS}ms"
            }
            out["elapsedMs"] = System.currentTimeMillis() - t0
            out["accepted"] = accepted?.toString()
            val sources = describeLinks(links)
            out["sources"] = sources
            out["sourceCount"] = sources.size
            out["extractorsUsed"] = distinctHosts(sources)
            out["subtitles"] = describeSubtitles(subs)
            out["directCount"] = sources.count { it["type"] != "iframe" && it["type"] != "unknown" }
            out["ok"] = sources.isNotEmpty()
            if (sources.isEmpty() && !out.containsKey("error")) out["error"] = "loadLinks() emitted no source"
        } catch (t: Throwable) {
            out["ok"] = false
            out["errorType"] = t.javaClass.name
            out["error"] = t.message ?: t.toString()
            missingClass(t)?.let { out["missingClass"] = it }
        }
        Log.i(TAG, "loadLinks provider=${out["provider"]} data=$data -> sources=${out["sourceCount"]} direct=${out["directCount"]} ok=${out["ok"]}")
        return out
    }

    /**
     * Extrait un flux direct depuis n'importe quelle URL (embed/iframe) via le
     * registre d'extracteurs de la librairie (ExtractorApiKt.loadExtractor) :
     * c'est l'action `extractUrl` du protocole pont, appliquée aux sources
     * non-plugin (Uqload, Dood, Voe, ...).
     */
    fun extract(context: Context, url: String, referer: String?): Map<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        out["url"] = url
        out["referer"] = referer
        out["stage"] = "extractUrl"
        val links = mutableListOf<Any?>()
        val subs = mutableListOf<Any?>()
        try {
            val kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt", true, context.classLoader)
            val candidates = kt.declaredMethods.filter { it.name == "loadExtractor" }
            val m = candidates.firstOrNull { it.parameterTypes.size == 4 }
                ?: candidates.firstOrNull { it.parameterTypes.size == 3 }
                ?: throw IllegalStateException("loadExtractor not found in the library")
            m.isAccessible = true
            val subCb: (Any?) -> Unit = { subs.add(it) }
            val linkCb: (Any?) -> Unit = { link ->
                links.add(link)
                logCapture(link)
            }
            val t0 = System.currentTimeMillis()
            val accepted = runBlocking {
                withTimeoutOrNull(EXTRACT_TIMEOUT_MS) {
                    if (m.parameterTypes.size == 4) {
                        callBlocking(null, m, url, referer, subCb, linkCb)
                    } else {
                        callBlocking(null, m, url, subCb, linkCb)
                    }
                }
            }
            if (accepted == null && links.isEmpty()) {
                out["timeoutMs"] = EXTRACT_TIMEOUT_MS
                out["error"] = "extract timed out after ${EXTRACT_TIMEOUT_MS}ms"
            }
            out["extractorMethod"] = "${m.parameterTypes.size} params"
            out["accepted"] = accepted?.toString()
            val sources = describeLinks(links)
            out["links"] = sources
            out["linkCount"] = sources.size
            out["extractorsUsed"] = distinctHosts(sources)
            out["subtitles"] = describeSubtitles(subs)
            out["directCount"] = sources.count { it["type"] == "hls" || it["type"] == "mp4" }
            out["ok"] = sources.any { it["type"] == "hls" || it["type"] == "mp4" }
            if (!out.containsKey("error") && !sources.containsAnyDirect()) {
                out["error"] = "no extractor matched this URL (kept as embed)"
            }
        } catch (t: Throwable) {
            out["ok"] = false
            out["errorType"] = t.javaClass.name
            out["error"] = t.message ?: t.toString()
            missingClass(t)?.let { out["missingClass"] = it }
        }
        Log.i(TAG, "extract $url -> links=${out["linkCount"]} direct=${out["directCount"]} ok=${out["ok"]}")
        return out
    }

    private fun List<Map<String, Any?>>.containsAnyDirect(): Boolean =
        any { it["type"] == "hls" || it["type"] == "mp4" }
}
