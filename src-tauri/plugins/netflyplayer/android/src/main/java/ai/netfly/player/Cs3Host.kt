package ai.netfly.player

import android.content.Context
import android.os.Build
import android.util.Log
import dalvik.system.DexClassLoader
import java.io.File
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method
import java.util.Locale
import java.util.concurrent.Callable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.Continuation
import kotlin.coroutines.intrinsics.COROUTINE_SUSPENDED
import kotlin.coroutines.intrinsics.suspendCoroutineUninterceptedOrReturn
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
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
 *
 * CHANTIER CRASHES (test 0.1.204 : crash à l'ouverture d'une fiche, ex.
 * Gravity Falls) — trois durcissements :
 *
 * 1. PURGE du cache odex (`cs3_opt`, l'équivalent de `dexTemp`) AVANT chaque
 *    nouveau chargement d'un `.cs3`. Des artefacts odex produits par une
 *    version antérieure de l'application (compilateur ART/boot classpath
 *    différents) rendent le chargement instable, voire fatal au process :
 *    l'odex périmé est revalidé par dex2oat au pire moment. On supprime donc
 *    systématiquement ce cache avant de créer un nouveau `DexClassLoader`.
 * 2. try/catch TOTAL : aucune erreur de plugin ne peut plus sortir du host.
 *    Toutes les actions (invoke/search/loadLinks/extract) renvoient une carte
 *    JSON `ok=false`, jamais une exception. En plus, une session qui échoue
 *    est retentée une fois après purge du cache (auto-réparation).
 * 4. CRASH 0.1.221 (QA Vikings : 3 crashs puis lecture réussie à la 4e
 *    tentative) — CAUSE RACINE : la purge odex s'attaquait à un RÉPERTOIRE
 *    PARTAGÉ (`cs3_opt`) pendant que le pool d'isolation (2-8 threads)
 *    exécutait en parallèle un AUTRE chargement ou une AUTRE extraction.
 *    Supprimer sous les pieds d'un `DexClassLoader` les artefacts qu'ART est
 *    en train d'écrire (dex2oat) ou de lire (classe déjà chargée) produit un
 *    SIGSEGV natif — invisible pour le try/catch, fatal au process. Les
 *    correctifs appliqués :
 *    - un répertoire odex PAR PLUGIN (`cs3_opt/<hash-du-chemin>/`) : la purge
 *      ne touche jamais les artefacts d'une autre session ;
 *    - un verrou de chargement GLOBAL : openSession/purge/purgeStale ne se
 *      chevauchent plus jamais entre threads ;
 *    - purgeStale ne supprime plus une session VIVANTE (dont le classloader
 *      peut exécuter du code) : seules les sessions orphelines (fichier
 *      .cs3 disparu) sont fermées.
 */
object Cs3Host {
    private const val TAG = "Cs3Host"
    private const val LOAD_LINKS_TIMEOUT_MS = 60_000L
    private const val EXTRACT_TIMEOUT_MS = 45_000L
    // Bound plugin searches on low-memory Android devices (e.g. API 28 phones).
    // Plugin sessions still load under loadLock; this also bounds concurrent
    // provider/network work after loading and avoids one coroutine per plugin
    // executing expensive search code at the same time.
    private const val MAX_PARALLEL_PLUGIN_SEARCHES = 4

    class Session(val loader: DexClassLoader, val entryClass: String, val instance: Any)

    private val sessions = ConcurrentHashMap<String, Session>()

    /**
     * Verrou de chargement : sérialise openSession + purge odex. La purge ne
     * doit JAMAIS concurrencer un autre chargement (SIGSEGV ART, crash 0.1.221).
     */
    private val loadLock = Any()

    // ------------------------------------------------------------------
    // Isolation : pool de threads daemon + Future avec timeout dur.
    // ------------------------------------------------------------------
    private val isolationCounter = AtomicInteger()
    private val isolation = ThreadPoolExecutor(
        2, 8, 30L, TimeUnit.SECONDS,
        LinkedBlockingQueue<Runnable>(),
        { runnable ->
            Thread(runnable).apply {
                isDaemon = true
                name = "cs3-isolated-${isolationCounter.incrementAndGet()}"
            }
        }
    )

    /**
     * Exécute [block] dans un thread isolé. Au-delà de [timeoutMs], le Future
     * est annulé et `null` renvoyé : le thread bloqué par le plugin devient
     * orphelin (daemon), l'appelant reprend la main immédiatement.
     */
    private fun <T> runIsolated(timeoutMs: Long, block: () -> T): T? {
        val future = isolation.submit(Callable { block() })
        return try {
            future.get(timeoutMs, TimeUnit.MILLISECONDS)
        } catch (te: TimeoutException) {
            future.cancel(true)
            Log.w(TAG, "exécution isolée dépassée (${timeoutMs}ms) — thread abandonné")
            null
        } catch (t: Throwable) {
            Log.w(TAG, "exécution isolée interrompue : ${t.javaClass.simpleName}: ${t.message}")
            future.cancel(true)
            null
        }
    }

    // ------------------------------------------------------------------
    // Cache odex : purge systématique avant chaque nouveau chargement.
    // ------------------------------------------------------------------

    /**
     * Cache odex : un sous-répertoire PAR plugin (hash de la clé). `context`
     * peut être null pour purger une session fermée (le dépôt racine a déjà
     * été résolu au premier chargement). La clé inclut le mtime du .cs3 :
     * un plugin re-téléchargé obtient un sous-répertoire neuf, l'ancien
     * devient orphelin.
     */
    private var cacheRoot: File? = null
    private fun odexCacheDir(context: Context?, key: String = ""): File {
        val root = cacheRoot ?: context?.cacheDir?.let { File(it, "cs3_opt") }
        ?: File(System.getProperty("java.io.tmpdir", "/tmp"), "netfly_cs3_opt")
        if (context != null) cacheRoot = root
        if (key.isBlank()) return root
        val digest = java.security.MessageDigest.getInstance("SHA-1")
            .digest(key.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }
        return File(root, digest.take(16))
    }

    /**
     * Vide le cache odex (`dexTemp`) : les .dex optimisés d'une exécution
     * précédente (voire d'une version précédente de l'app) sont supprimés
     * pour que ART recompile depuis les dex du .cs3 lui-même.
     */
    private fun purgeDexCache(dir: File) {
        try {
            val files = dir.listFiles() ?: return
            var purged = 0
            for (f in files) {
                try {
                    if (f.isDirectory) f.deleteRecursively() else f.delete()
                    purged++
                } catch (t: Throwable) {
                    Log.w(TAG, "purge odex impossible pour ${f.name} : ${t.message}")
                }
            }
            Log.i(TAG, "cache odex purgé : $purged artefact(s) dans ${dir.absolutePath}")
        } catch (t: Throwable) {
            Log.w(TAG, "purge odex échouée : ${t.message}")
        }
    }

    // ------------------------------------------------------------------
    // Chargement du plugin
    // ------------------------------------------------------------------

    private fun keyOf(cs3Path: String): String {
        val f = File(cs3Path)
        return "$cs3Path:${if (f.exists()) f.lastModified() else -1}"
    }

    /**
     * Session mise en cache par (chemin, mtime) : load() n'est appelé qu'une fois.
     * Un échec de chargement déclenche une purge du cache odex puis un unique
     * nouvel essai (auto-réparation) avant de remonter l'erreur à l'appelant.
     */
    fun session(context: Context, cs3Path: String, className: String?): Session {
        val key = keyOf(cs3Path)
        sessions[key]?.let { return it }
        synchronized(loadLock) {
            sessions[key]?.let { return it }
            return try {
                openSession(context, cs3Path, className)
            } catch (first: Throwable) {
                Log.w(
                    TAG,
                    "chargement échoué (${first.javaClass.simpleName}: ${first.message}) — purge odex + nouvel essai"
                )
                try { sessions.remove(key) } catch (_: Throwable) {}
                openSession(context, cs3Path, className)
            }
        }
    }

    private fun openSession(context: Context, cs3Path: String, className: String?): Session {
        val key = keyOf(cs3Path)
        sessions[key]?.let { return it }
        val entry = className?.takeIf { it.isNotBlank() } ?: manifestClass(cs3Path)
        if (entry.isNullOrBlank()) {
            throw IllegalArgumentException("manifest.json has no pluginClassName ($cs3Path)")
        }
        // CHANTIER CRASHES 0.1.222 : un répertoire odex PAR PLUGIN. La purge
        // précédente vidait `cs3_opt` ENTIer — y compris les artefacts du dex
        // qu'un autre thread était en train d'optimiser (dex2oat) ou de lire.
        // Chaque session possède désormais son propre sous-répertoire : la
        // purge d'un plugin ne peut plus toucher celui d'un autre.
        val opt = odexCacheDir(context, key).apply { mkdirs() }
        // Purge de CE plugin uniquement (artefacts périmés d'une version
        // antérieure), sous verrou — openSession n'est appelé que par session().
        purgeDexCache(opt)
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

    /**
     * Ferme les sessions orphelines : dont le fichier .cs3 n'existe plus (ou
     * changé de mtime — clé différente). Une session VIVANTE n'est jamais
     * fermée ici : son classloader peut exécuter du code sur un thread
     * orphelin d'un appel précédent, supprimer son odex produirait un SIGSEGV
     * différé (crash 0.1.221). Les odex des sessions fermées sont purgés ;
     * ceux des sessions vivantes sont conservés.
     */
    private fun purgeStale(keepKey: String) {
        val keepFile = keepKey.substringBeforeLast(':')
        val it = sessions.entries.iterator()
        while (it.hasNext()) {
            val e = it.next()
            if (e.key == keepKey) continue
            val path = e.key.substringBeforeLast(':')
            val stale = path != keepFile || !File(path).exists()
            if (!stale) continue
            it.remove()
            try { purgeDexCache(odexCacheDir(null, e.key)) } catch (_: Throwable) {}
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

    /**
     * Premier `data` d'episode d'une LoadResponse serie (reflexion pure, comme
     * le LoadResolver desktop) : getEpisodes()/getItems() -> Iterable ->
     * item.getData(). Retourne null pour un film sans episodes.
     */
    private fun firstEpisodeData(response: Any?): String? {
        if (response == null) return null
        for (getter in arrayOf("getEpisodes", "getItems")) {
            val raw = try {
                val g = response.javaClass.getMethod(getter)
                g.isAccessible = true
                g.invoke(response)
            } catch (t: Throwable) {
                continue
            } ?: continue
            if (raw is Iterable<*>) {
                for (ep in raw) {
                    val d = str(ep, "getData")
                    if (!d.isNullOrBlank()) return d
                }
            } else {
                val d = str(raw, "getData")
                if (!d.isNullOrBlank()) return d
            }
        }
        return null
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
        "stability" to "odex par plugin + verrou de chargement global + thread isolé + timeout dur",
    )

    /**
     * Port de PluginLoader.invoke : invocation générique d'une méthode du
     * provider (ou du point d'entrée). Args JSON en texte, conversion best
     * effort vers les types déclarés. Réponse best-effort (jamais de throw),
     * exécution isolée avec timeout dur.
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
        out["stage"] = "invoke"
        val t0 = System.currentTimeMillis()
        val result = runIsolated(LOAD_LINKS_TIMEOUT_MS) { invokeInner(context, pluginPath, className, method, argsJson) }
        if (result == null) {
            out["timeoutMs"] = LOAD_LINKS_TIMEOUT_MS
            out["elapsedMs"] = System.currentTimeMillis() - t0
            out["ok"] = false
            out["error"] = "invoke '$method' a dépassé ${LOAD_LINKS_TIMEOUT_MS}ms (exécution isolée abandonnée)"
            Log.w(TAG, "invoke $method TIMEOUT après ${out["elapsedMs"]}ms")
            return out
        }
        out["elapsedMs"] = System.currentTimeMillis() - t0
        return result
    }

    private fun invokeInner(
        context: Context,
        pluginPath: String,
        className: String?,
        method: String,
        argsJson: String,
    ): LinkedHashMap<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        out["method"] = method
        out["stage"] = "invoke"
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

    fun searchOne(context: Context, plugin: JSONObject, query: String, timeoutMs: Long = LOAD_LINKS_TIMEOUT_MS): Map<String, Any?> {
        val label = plugin.optString("name").ifBlank { plugin.optString("pluginPath") }
        val t0 = System.currentTimeMillis()
        val result = runIsolated(timeoutMs) { searchOneInner(context, plugin, query) }
        if (result == null) {
            Log.w(TAG, "search \"$query\" sur $label TIMEOUT (${timeoutMs}ms) — plugin abandonné")
            return linkedMapOf(
                "ok" to false,
                "stage" to "timeout",
                "plugin" to label,
                "query" to query,
                "timeoutMs" to timeoutMs,
                "elapsedMs" to System.currentTimeMillis() - t0,
                "results" to emptyList<Any>(),
                "error" to "recherche dépassée (${timeoutMs}ms), plugin abandonné",
            )
        }
        return result
    }

    private fun searchOneInner(context: Context, plugin: JSONObject, query: String): LinkedHashMap<String, Any?> {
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
    fun searchMany(
        context: Context,
        pluginsJson: String,
        query: String,
        timeoutMsIn: Long,
        onPluginResult: ((Map<String, Any?>) -> Unit)? = null,
    ): Map<String, Any?> = runBlocking {
        val t0 = System.currentTimeMillis()
        val timeoutMs = timeoutMsIn.coerceIn(500L, 30_000L)
        val arr = JSONArray(pluginsJson)
        val perPlugin = (0 until arr.length()).map { arr.getJSONObject(it) }
        val searchSemaphore = Semaphore(MAX_PARALLEL_PLUGIN_SEARCHES)
        val results = perPlugin.map { p ->
            async(Dispatchers.IO) {
                // Start the per-plugin timeout only after a slot is acquired:
                // waiting in the queue must not be reported as a plugin timeout.
                val result = searchSemaphore.withPermit {
                    withTimeoutOrNull(timeoutMs) { searchOne(context, p, query, timeoutMs) }
                        ?: linkedMapOf<String, Any?>(
                            "ok" to false, "stage" to "timeout", "plugin" to p.optString("name"),
                            "query" to query, "timeoutMs" to timeoutMs, "results" to emptyList<Any>(),
                        )
                }
                // Stream each provider result as soon as it finishes. The PWA
                // can start loadLinks for this provider while other searches
                // are still running; the semaphore remains the global bound.
                try { onPluginResult?.invoke(result) } catch (t: Throwable) {
                    Log.w(TAG, "search event failed for ${result["plugin"]}: ${t.message}")
                }
                result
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

    /**
     * Port de LinkExtractor.loadLinks : sources directes du provider.
     * Exécution isolée + timeout dur ; une erreur de plugin (même un Error
     * ART) est convertie en réponse `ok=false`, jamais propagée. Les liens
     * déjà émis par les extracteurs restent exploitables après abandon.
     */
    fun loadLinks(
        context: Context,
        pluginPath: String,
        className: String?,
        provider: String?,
        data: String,
        timeoutMsIn: Long = LOAD_LINKS_TIMEOUT_MS,
        onLink: ((Map<String, Any?>) -> Unit)? = null,
    ): Map<String, Any?> {
        val timeoutMs = timeoutMsIn.coerceIn(500L, LOAD_LINKS_TIMEOUT_MS)
        val out = LinkedHashMap<String, Any?>()
        out["stage"] = "loadLinks"
        out["data"] = data
        val links = CopyOnWriteArrayList<Any?>()
        val subs = CopyOnWriteArrayList<Any?>()
        val t0 = System.currentTimeMillis()
        val result = runIsolated(timeoutMs) {
            loadLinksInner(context, pluginPath, className, provider, data, links, subs, onLink)
        }
        if (result == null) {
            out["timeoutMs"] = timeoutMs
            out["elapsedMs"] = System.currentTimeMillis() - t0
            out["ok"] = false
            out["error"] = "loadLinks() a dépassé ${timeoutMs}ms (exécution isolée abandonnée)"
            val partial = describeLinks(links)
            out["sources"] = partial
            out["sourceCount"] = partial.size
            out["extractorsUsed"] = distinctHosts(partial)
            out["subtitles"] = describeSubtitles(subs)
            out["directCount"] = partial.count { it["type"] != "iframe" && it["type"] != "unknown" }
            Log.w(TAG, "loadLinks TIMEOUT data=$data après ${out["elapsedMs"]}ms (sources partielles=${partial.size})")
            return out
        }
        out["elapsedMs"] = System.currentTimeMillis() - t0
        return result
    }

    private fun loadLinksInner(
        context: Context,
        pluginPath: String,
        className: String?,
        provider: String?,
        data: String,
        links: MutableList<Any?>,
        subs: MutableList<Any?>,
        onLink: ((Map<String, Any?>) -> Unit)? = null,
    ): LinkedHashMap<String, Any?> {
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
            // CHANTIER E2E : si `data` est l'URL d'une page (résultat de
            // search), on resout d'abord load(url) pour obtenir le dataUrl
            // jouable (MovieLoadResponse.getDataUrl / episodes[].data) —
            // loadLinks(data, ...) attend un dataUrl d'episode, jamais une URL.
            var playable = data
            if (playable.startsWith("http")) {
                val loadMethod = findMethod(target.javaClass, "load", 1)
                if (loadMethod != null) {
                    val response = runBlocking {
                        withTimeoutOrNull(LOAD_LINKS_TIMEOUT_MS) {
                            callBlocking(target, loadMethod, playable)
                        }
                    }
                    val dataUrl = str(response, "getDataUrl")
                    if (!dataUrl.isNullOrBlank()) {
                        playable = dataUrl
                    } else {
                        val firstEpisodeData = firstEpisodeData(response)
                        if (!firstEpisodeData.isNullOrBlank()) playable = firstEpisodeData
                    }
                    out["resolvedFromUrl"] = (playable != data)
                }
            }
            val subCb: (Any?) -> Unit = { subs.add(it) }
            val linkCb: (Any?) -> Unit = { link ->
                links.add(link)
                logCapture(link)
                // Stream each extractor link immediately; the JS caller can
                // display the first source without waiting for slow siblings.
                try {
                    val described = describeLinks(listOf(link)).firstOrNull()
                    if (described != null) onLink?.invoke(described)
                } catch (t: Throwable) {
                    Log.w(TAG, "loadLinks partial event failed: ${t.message}")
                }
            }
            val m = findMethod(target.javaClass, "loadLinks", 4)
                ?: throw IllegalStateException("provider has no loadLinks(data, isCasting, subCb, cb)")
            val t0 = System.currentTimeMillis()
            val accepted = runBlocking {
                withTimeoutOrNull(LOAD_LINKS_TIMEOUT_MS) {
                    callBlocking(target, m, playable, java.lang.Boolean.FALSE, subCb, linkCb)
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
            // Un échec de plugin NE DOIT JAMAIS planter l'app : réponse d'erreur
            // structurée + sources partielles éventuellement capturées.
            out["ok"] = false
            out["errorType"] = t.javaClass.name
            out["error"] = t.message ?: t.toString()
            missingClass(t)?.let { out["missingClass"] = it }
            val partial = describeLinks(links)
            out["sources"] = partial
            out["sourceCount"] = partial.size
            out["extractorsUsed"] = distinctHosts(partial)
            out["subtitles"] = describeSubtitles(subs)
            out["directCount"] = partial.count { it["type"] != "iframe" && it["type"] != "unknown" }
        }
        Log.i(TAG, "loadLinks provider=${out["provider"]} data=$data -> sources=${out["sourceCount"]} direct=${out["directCount"]} ok=${out["ok"]}")
        return out
    }

    /**
     * Extrait un flux direct depuis n'importe quelle URL (embed/iframe) via le
     * registre d'extracteurs de la librairie (ExtractorApiKt.loadExtractor) :
     * c'est l'action `extractUrl` du protocole pont, appliquée aux sources
     * non-plugin (Uqload, Dood, Voe, ...). Isolé + timeout dur également.
     */
    fun extract(context: Context, url: String, referer: String?): Map<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        out["url"] = url
        out["referer"] = referer
        out["stage"] = "extractUrl"
        val links = CopyOnWriteArrayList<Any?>()
        val subs = CopyOnWriteArrayList<Any?>()
        val t0 = System.currentTimeMillis()
        val result = runIsolated(EXTRACT_TIMEOUT_MS) { extractInner(context, url, referer, links, subs) }
        if (result == null) {
            out["timeoutMs"] = EXTRACT_TIMEOUT_MS
            out["elapsedMs"] = System.currentTimeMillis() - t0
            out["ok"] = false
            out["error"] = "extract a dépassé ${EXTRACT_TIMEOUT_MS}ms (exécution isolée abandonnée)"
            val partial = describeLinks(links)
            out["links"] = partial
            out["linkCount"] = partial.size
            out["extractorsUsed"] = distinctHosts(partial)
            out["directCount"] = partial.count { it["type"] == "hls" || it["type"] == "mp4" }
            Log.w(TAG, "extract $url TIMEOUT après ${out["elapsedMs"]}ms")
            return out
        }
        out["elapsedMs"] = System.currentTimeMillis() - t0
        return result
    }

    private fun extractInner(
        context: Context,
        url: String,
        referer: String?,
        links: MutableList<Any?>,
        subs: MutableList<Any?>,
    ): LinkedHashMap<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        out["url"] = url
        out["referer"] = referer
        out["stage"] = "extractUrl"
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
            val partial = describeLinks(links)
            out["links"] = partial
            out["linkCount"] = partial.size
            out["extractorsUsed"] = distinctHosts(partial)
            out["directCount"] = partial.count { it["type"] == "hls" || it["type"] == "mp4" }
        }
        // Chaîne familiale (règle QA 2026-12) : le premier extracteur choisi par
        // la bibliothèque a échoué -> TOUS les extracteurs dont le domaine couvre
        // l'URL (même famille de domaines : uqload.to ↔ uqload.com) sont essayés,
        // chacun avec deux passes de Referer, avant de conclure à l'iframe.
        if (out["ok"] != true) {
            val family = extractFamily(context, url, referer, links, subs)
            out["familyAttempts"] = family["attempts"]
            out["familyTried"] = family["tried"]
            if (family["ok"] == true) {
                val sources = describeLinks(links)
                out["links"] = sources
                out["linkCount"] = sources.size
                out["extractorsUsed"] = distinctHosts(sources)
                out["directCount"] = sources.count { it["type"] == "hls" || it["type"] == "mp4" }
                out["ok"] = true
                out["extractor"] = family["extractor"]
                out.remove("error")
            } else if (!out.containsKey("error")) {
                out["error"] = "tous les extracteurs du domaine ont échoué (${family["tried"]}) — repli iframe"
            }
        }
        Log.i(TAG, "extract $url -> links=${out["linkCount"]} direct=${out["directCount"]} ok=${out["ok"]}")
        return out
    }

    /** Étiquette de famille : « strm6.uqload.vc » -> « uqload ». */
    private fun familyLabel(host: String): String {
        val parts = host.split('.')
        return if (parts.size >= 2) parts[parts.size - 2] else host
    }

    private fun hostOf(url: String): String = try {
        java.net.URI(url).host?.lowercase(Locale.ROOT)?.removePrefix("www.") ?: ""
    } catch (e: Exception) {
        ""
    }

    /**
     * Chaîne familiale Android : mêmes règles que le résolveur Railway — tous
     * les extracteurs couvrant le domaine, 2 passes de Referer, logs
     * `[extract-attempt]`, budget borné par tentative (8 s) et global.
     */
    private fun extractFamily(
        context: Context,
        url: String,
        referer: String?,
        links: MutableList<Any?>,
        subs: MutableList<Any?>,
    ): LinkedHashMap<String, Any?> {
        val out = LinkedHashMap<String, Any?>()
        val attempts = mutableListOf<Map<String, Any?>>()
        var tried = 0
        try {
            val kt = Class.forName("com.lagradost.cloudstream3.utils.ExtractorApiKt", true, context.classLoader)
            val field = kt.getDeclaredField("extractorApis")
            field.isAccessible = true
            @Suppress("UNCHECKED_CAST")
            val registry = (field.get(null) as? List<Any?>).orEmpty()
            val host = hostOf(url)
            val family = familyLabel(host)
            data class Scored(val api: Any, val score: Int)
            val scored = mutableListOf<Scored>()
            for (raw in registry) {
                val api = raw ?: continue
                val mainUrl = try {
                    val g = api.javaClass.getMethod("getMainUrl")
                    g.isAccessible = true
                    (g.invoke(api) as? String)?.lowercase(Locale.ROOT) ?: ""
                } catch (e: Throwable) {
                    ""
                }
                if (mainUrl.isBlank()) continue
                val score = when {
                    url.lowercase(Locale.ROOT).contains(mainUrl) -> 0
                    else -> {
                        val mh = hostOf(mainUrl)
                        when {
                            mh.isEmpty() -> -1
                            mh == host -> 1
                            host.endsWith(mh) -> 2
                            family.length > 2 && familyLabel(mh) == family -> 3
                            else -> -1
                        }
                    }
                }
                if (score >= 0) scored.add(Scored(api, score))
            }
            scored.sortBy { it.score }
            out["candidates"] = scored.map { it.api.javaClass.simpleName }
            val t0 = System.currentTimeMillis()
            outer@ for ((_, api) in scored) {
                val impl = api.javaClass.simpleName
                val mainUrl = try {
                    val g = api.javaClass.getMethod("getMainUrl")
                    g.isAccessible = true
                    (g.invoke(api) as? String) ?: ""
                } catch (e: Throwable) {
                    ""
                }
                val getSafeUrl = try {
                    api.javaClass.methods.firstOrNull {
                        it.name == "getSafeUrl" && it.parameterTypes.size == 5
                    }
                } catch (e: Throwable) {
                    null
                } ?: continue
                getSafeUrl.isAccessible = true
                val referers = if (referer.isNullOrBlank()) arrayOf("", mainUrl) else arrayOf(referer, mainUrl)
                for ((pass, ref) in referers.withIndex()) {
                    if (System.currentTimeMillis() - t0 > EXTRACT_TIMEOUT_MS) break@outer
                    val passTag = if (pass == 0) "referer-origine" else "referer-hebergeur"
                    Log.i(TAG, "[extract-attempt] source=$host url=$url extractor=$impl pass=$passTag")
                    tried++
                    links.clear()
                    var ok = false
                    var reason: String
                    try {
                        val subCb: (Any?) -> Unit = { subs.add(it) }
                        val linkCb: (Any?) -> Unit = { link ->
                            links.add(link)
                            logCapture(link)
                        }
                        runBlocking {
                            withTimeoutOrNull(8_000L) {
                                callBlocking(api, getSafeUrl, url, ref, subCb, linkCb)
                            }
                        }
                        val sources = describeLinks(links)
                        ok = sources.any { it["type"] == "hls" || it["type"] == "mp4" }
                        reason = if (ok) "ok" else "aucun flux hls/mp4 émis"
                    } catch (t: Throwable) {
                        reason = t.message?.takeIf { it.isNotBlank() } ?: t.javaClass.simpleName
                    }
                    attempts.add(
                        linkedMapOf<String, Any?>(
                            "extractor" to impl,
                            "pass" to passTag,
                            "result" to if (ok) "success" else "fail",
                            "reason" to reason,
                            "links" to links.size,
                        ),
                    )
                    Log.i(TAG, "[extract-attempt] extractor=$impl result=${if (ok) "success" else "fail"} reason=$reason")
                    if (ok) {
                        out["ok"] = true
                        out["extractor"] = impl
                        out["attempts"] = attempts
                        out["tried"] = tried
                        return out
                    }
                }
            }
        } catch (t: Throwable) {
            Log.w(TAG, "chaîne familiale en échec : ${t.message ?: t.toString()}")
        }
        out["ok"] = false
        out["attempts"] = attempts
        out["tried"] = tried
        return out
    }

    private fun List<Map<String, Any?>>.containsAnyDirect(): Boolean =
        any { it["type"] == "hls" || it["type"] == "mp4" }
}
