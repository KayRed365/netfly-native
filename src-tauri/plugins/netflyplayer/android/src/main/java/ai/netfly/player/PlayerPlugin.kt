package ai.netfly.player

import android.app.Activity
import android.content.Intent
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.JSObject
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import org.json.JSONObject

@InvokeArg
class PlayArgs {
    lateinit var url: String
    var audioUrl: String? = null
    var audioDelayMs: Long = 0
    var subtitleUrl: String? = null
    var title: String? = null
}

@InvokeArg
class Cs3SearchArgs {
    /** JSON de la liste {pluginPath, name, className?, provider?} — même forme
     * que l'argument `plugins` du pont desktop (passé en string pour éviter un
     * binding complexe côté InvokeArg). */
    lateinit var pluginsJson: String
    lateinit var query: String
    var timeoutMs: Long = 5000
}

@InvokeArg
class Cs3LoadLinksArgs {
    lateinit var pluginPath: String
    var className: String? = null
    var provider: String? = null
    lateinit var data: String
    var timeoutMs: Long = 60_000
}

@InvokeArg
class Cs3ExtractArgs {
    lateinit var url: String
    var referer: String? = null
}

@InvokeArg
class Cs3InvokeArgs {
    lateinit var pluginPath: String
    var className: String? = null
    lateinit var method: String
    /** JSON array des arguments (string, pour éviter un binding complexe). */
    var argsJson: String = "[]"
}

@InvokeArg
class AudioTrackArgs {
    lateinit var trackId: String
}

/**
 * Bridge between the Rust commands `plugin:netflyplayer|*` and the native
 * pieces :
 *  - `play` : full-screen ExoPlayer activity (the whole point is the
 *    `audioUrl` case: a 4K VO torrent stream + a French audio track merged by
 *    ExoPlayer, nothing re-encoded, nothing written to disk) ;
 *  - `cs3Health/cs3Search/cs3LoadLinks/cs3Extract` : the .cs3 plugin engine
 *    (DexClassLoader, see [Cs3Host]) — the Android port of the desktop
 *    jvm-bridge, same JSON shapes ;
 *  - `audioTracks/setAudioTrack` : ExoPlayer `currentTracks` inventory and
 *    audio override on the ACTIVE playback (Android replacement for the
 *    ffprobe `probe_audio_tracks`, which has no binary on Android).
 */
@TauriPlugin
class PlayerPlugin(private val activity: Activity) : Plugin(activity) {

    @Command
    fun play(invoke: Invoke) {
        val args = invoke.parseArgs(PlayArgs::class.java)

        if (args.url.isBlank()) {
            invoke.reject("url is required")
            return
        }

        val intent = Intent(activity, PlayerActivity::class.java).apply {
            putExtra(PlayerActivity.EXTRA_URL, args.url)
            putExtra(PlayerActivity.EXTRA_AUDIO_URL, args.audioUrl)
            putExtra(PlayerActivity.EXTRA_AUDIO_DELAY, args.audioDelayMs)
            putExtra(PlayerActivity.EXTRA_SUBTITLE_URL, args.subtitleUrl)
            putExtra(PlayerActivity.EXTRA_TITLE, args.title)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }

        try {
            activity.startActivity(intent)
            val res = JSObject()
            res.put("started", true)
            invoke.resolve(res)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "failed to start playback")
        }
    }

    /** Le moteur .cs3 peut bloquer plusieurs secondes : jamais sur le thread invoke. */
    private fun runCs3(invoke: Invoke, block: () -> Map<String, Any?>) {
        Thread {
            try {
                val res = JSObject()
                res.put("ok", true)
                res.put("result", JSONObject.wrap(block()))
                invoke.resolve(res)
            } catch (t: Throwable) {
                invoke.reject(t.message ?: (t.javaClass.simpleName + " (cs3)"))
            }
        }.start()
    }

    @Command
    fun cs3Health(invoke: Invoke) {
        runCs3(invoke) { Cs3Host.health() }
    }

    @Command
    fun cs3Search(invoke: Invoke) {
        val args = invoke.parseArgs(Cs3SearchArgs::class.java)
        runCs3(invoke) {
            Cs3Host.searchMany(activity, args.pluginsJson, args.query, args.timeoutMs) { result ->
                val payload = JSObject()
                payload.put("plugin", result["plugin"])
                payload.put("results", JSONObject.wrap(result["results"]))
                payload.put("ok", result["ok"])
                payload.put("stage", result["stage"])
                trigger("cloudstream-search-result", payload)
            }
        }
    }

    @Command
    fun cs3LoadLinks(invoke: Invoke) {
        val args = invoke.parseArgs(Cs3LoadLinksArgs::class.java)
        runCs3(invoke) {
            Cs3Host.loadLinks(activity, args.pluginPath, args.className, args.provider, args.data, args.timeoutMs) { source ->
                val payload = JSObject()
                payload.put("pluginPath", args.pluginPath)
                payload.put("data", args.data)
                payload.put("source", JSONObject.wrap(source))
                trigger("cloudstream-load-link", payload)
            }
        }
    }

    @Command
    fun cs3Extract(invoke: Invoke) {
        val args = invoke.parseArgs(Cs3ExtractArgs::class.java)
        runCs3(invoke) {
            Cs3Host.extract(activity, args.url, args.referer)
        }
    }

    @Command
    fun cs3Invoke(invoke: Invoke) {
        val args = invoke.parseArgs(Cs3InvokeArgs::class.java)
        runCs3(invoke) {
            Cs3Host.invoke(activity, args.pluginPath, args.className, args.method, args.argsJson)
        }
    }

    // ---- Inventaire des pistes audio du playback ACTIF (ExoPlayer) ----

    @Command
    fun audioTracks(invoke: Invoke) {
        val player = PlayerActivity.activeInstance
        if (player == null) {
            invoke.reject("no active playback")
            return
        }
        try {
            val res = JSObject()
            res.put("ok", true)
            res.put("result", JSONObject.wrap(player.audioTracks()))
            invoke.resolve(res)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "audioTracks failed")
        }
    }

    @Command
    fun setAudioTrack(invoke: Invoke) {
        val args = invoke.parseArgs(AudioTrackArgs::class.java)
        val player = PlayerActivity.activeInstance
        if (player == null) {
            invoke.reject("no active playback")
            return
        }
        try {
            val res = JSObject()
            res.put("ok", player.selectAudioTrack(args.trackId))
            invoke.resolve(res)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "setAudioTrack failed")
        }
    }
}
