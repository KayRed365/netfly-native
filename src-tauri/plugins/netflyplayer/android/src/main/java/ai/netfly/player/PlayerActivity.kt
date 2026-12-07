package ai.netfly.player

import android.net.Uri
import android.os.Bundle
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.appcompat.app.AppCompatActivity
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ClippingMediaSource
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.SingleSampleMediaSource
import androidx.media3.ui.PlayerView

/**
 * Full-screen player.
 *
 * Video and audio are two independent [MediaSource]s merged with
 * [MergingMediaSource]. ExoPlayer keeps them on a single clock, so the French
 * track stays locked to the original video without any muxing step.
 *
 * Lip-sync correction: ExoPlayer has no per-renderer audio delay, so a
 * positive delay is expressed by clipping the head of the audio source. Only
 * positive offsets can be fixed this way; a negative offset would mean
 * starting the audio before the video exists, which is handled by clipping the
 * video instead.
 */
@UnstableApi
class PlayerActivity : AppCompatActivity() {

    companion object {
        const val EXTRA_URL = "url"
        const val EXTRA_AUDIO_URL = "audioUrl"
        const val EXTRA_AUDIO_DELAY = "audioDelayMs"
        const val EXTRA_SUBTITLE_URL = "subtitleUrl"
        const val EXTRA_TITLE = "title"
    }

    private var player: ExoPlayer? = null
    private var view: PlayerView? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val pv = PlayerView(this)
        pv.layoutParams = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT
        )
        pv.useController = true
        setContentView(pv)
        view = pv

        val url = intent.getStringExtra(EXTRA_URL) ?: run { finish(); return }
        val audioUrl = intent.getStringExtra(EXTRA_AUDIO_URL)
        val subtitleUrl = intent.getStringExtra(EXTRA_SUBTITLE_URL)
        val delayMs = intent.getLongExtra(EXTRA_AUDIO_DELAY, 0L)

        // The torrent stream server is plain local HTTP and answers Range
        // requests; allow cross-protocol redirects so a host that bounces to
        // https still resolves.
        val http = DefaultHttpDataSource.Factory()
            .setAllowCrossProtocolRedirects(true)
            .setUserAgent("Netfly/1.0 (Android)")
        val factory = DefaultMediaSourceFactory(http)

        var video: MediaSource = factory.createMediaSource(MediaItem.fromUri(Uri.parse(url)))

        var source: MediaSource = video
        if (!audioUrl.isNullOrBlank()) {
            var audio: MediaSource =
                factory.createMediaSource(MediaItem.fromUri(Uri.parse(audioUrl)))

            if (delayMs > 0) {
                // Audio runs ahead: drop its first `delayMs`.
                audio = ClippingMediaSource(audio, delayMs * 1000L, Long.MIN_VALUE)
            } else if (delayMs < 0) {
                // Audio lags: drop the head of the video instead.
                video = ClippingMediaSource(video, -delayMs * 1000L, Long.MIN_VALUE)
            }

            source = MergingMediaSource(true, video, audio)
        }

        if (!subtitleUrl.isNullOrBlank()) {
            val mime = when {
                subtitleUrl.endsWith(".vtt", true) -> MimeTypes.TEXT_VTT
                subtitleUrl.endsWith(".ass", true) || subtitleUrl.endsWith(".ssa", true) ->
                    MimeTypes.TEXT_SSA
                else -> MimeTypes.APPLICATION_SUBRIP
            }
            val sub = MediaItem.SubtitleConfiguration.Builder(Uri.parse(subtitleUrl))
                .setMimeType(mime)
                .setLanguage("fr")
                .setSelectionFlags(androidx.media3.common.C.SELECTION_FLAG_DEFAULT)
                .build()
            val subSource = SingleSampleMediaSource.Factory(http)
                .createMediaSource(sub, androidx.media3.common.C.TIME_UNSET)
            source = MergingMediaSource(source, subSource)
        }

        val p = ExoPlayer.Builder(this).build()
        p.setMediaSource(source)
        p.prepare()
        p.playWhenReady = true
        pv.player = p
        player = p
    }

    override fun onStop() {
        super.onStop()
        player?.pause()
    }

    override fun onDestroy() {
        super.onDestroy()
        view?.player = null
        player?.release()
        player = null
    }
}
