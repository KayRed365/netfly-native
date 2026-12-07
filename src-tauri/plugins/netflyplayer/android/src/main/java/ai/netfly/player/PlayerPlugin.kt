package ai.netfly.player

import android.app.Activity
import android.content.Intent
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.JSObject
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class PlayArgs {
    lateinit var url: String
    var audioUrl: String? = null
    var audioDelayMs: Long = 0
    var subtitleUrl: String? = null
    var title: String? = null
}

/**
 * Bridge between the Rust command `plugin:netflyplayer|play` and the
 * full-screen ExoPlayer activity.
 *
 * The whole point of this plugin is the `audioUrl` case: a 4K VO video coming
 * from the local torrent HTTP server plus a French audio track extracted from
 * a host. ExoPlayer merges them at playback time; nothing is re-encoded and
 * nothing is written to disk.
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
}
