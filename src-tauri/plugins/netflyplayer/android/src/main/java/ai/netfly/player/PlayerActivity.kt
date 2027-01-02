package ai.netfly.player

import android.net.Uri
import android.os.Bundle
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.appcompat.app.AppCompatActivity
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.MimeTypes
import androidx.media3.common.Tracks
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.source.ClippingMediaSource
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.SingleSampleMediaSource
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.ui.PlayerView
import okhttp3.OkHttpClient
import java.io.IOException
import java.net.Proxy
import java.net.ProxySelector
import java.net.SocketAddress
import java.net.URI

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

        /** Playback actif — les commandes `audioTracks`/`setAudioTrack` du
         * plugin y sont routées (remplacement Android de `probe_audio_tracks`,
         * qui n'a pas de binaire ffprobe sur Android). */
        var activeInstance: PlayerActivity? = null
            private set
    }

    private var player: ExoPlayer? = null
    private var view: PlayerView? = null
    @Volatile private var firstFrameRendered = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        activeInstance = this

        val pv = PlayerView(this)
        pv.layoutParams = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.MATCH_PARENT
        )
        pv.useController = true
        setContentView(pv)
        view = pv

        val url = intent.getStringExtra(EXTRA_URL) ?: run { finish(); return }
        val title = intent.getStringExtra(EXTRA_TITLE) ?: "Netfly"
        val audioUrl = intent.getStringExtra(EXTRA_AUDIO_URL)
        val subtitleUrl = intent.getStringExtra(EXTRA_SUBTITLE_URL)
        val delayMs = intent.getLongExtra(EXTRA_AUDIO_DELAY, 0L)

        // The torrent stream server is plain local HTTP and answers Range
        // requests; allow cross-protocol redirects so a host that bounces to
        // https still resolves.
        val systemProxySelector = ProxySelector.getDefault()
        val loopbackAwareProxySelector = object : ProxySelector() {
            override fun select(uri: URI): List<Proxy> {
                val host = uri.host?.lowercase()
                if (host == "127.0.0.1" || host == "localhost" || host == "::1") {
                    return listOf(Proxy.NO_PROXY)
                }
                return systemProxySelector?.select(uri) ?: listOf(Proxy.NO_PROXY)
            }

            override fun connectFailed(uri: URI, sa: SocketAddress, ioe: IOException) {
                systemProxySelector?.connectFailed(uri, sa, ioe)
            }
        }
        val httpClient = OkHttpClient.Builder()
            .proxySelector(loopbackAwareProxySelector)
            .build()
        val http = OkHttpDataSource.Factory(httpClient)
            .setUserAgent("Netfly/1.0 (Android)")
        android.util.Log.i("NetflyPlayer", "loopback Proxy.NO_PROXY enabled for 127.0.0.1/localhost")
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

        // Le lecteur natif est le secours explicite lorsque le décodeur
        // HTML5/WebView refuse un torrent MKV/HEVC ou un flux lourd.
        val renderers = DefaultRenderersFactory(this)
            .setEnableDecoderFallback(true)
            .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_PREFER)
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(
                15_000, // minBufferMs
                50_000, // maxBufferMs
                2_500,  // bufferForPlaybackMs
                5_000,  // bufferForPlaybackAfterRebufferMs
            )
            .build()
        val p = ExoPlayer.Builder(this, renderers)
            .setLoadControl(loadControl)
            .build()
        val playbackHandler = android.os.Handler(android.os.Looper.getMainLooper())
        playbackHandler.postDelayed({
            if (!firstFrameRendered) {
                android.util.Log.e(
                    "NetflyPlayer",
                    "[torrent] first_frame_timeout state=${p.playbackState} positionMs=${p.currentPosition} bufferedMs=${p.bufferedPosition} isLoading=${p.isLoading} title=$title"
                )
            }
        }, 20_000)
        p.addListener(object : Player.Listener {
            override fun onPlaybackStateChanged(playbackState: Int) {
                val stateName = when (playbackState) {
                    Player.STATE_IDLE -> "IDLE"
                    Player.STATE_BUFFERING -> "BUFFERING"
                    Player.STATE_READY -> "READY"
                    Player.STATE_ENDED -> "ENDED"
                    else -> "UNKNOWN"
                }
                android.util.Log.i(
                    "NetflyPlayer",
                    "[torrent] playback_state=$stateName isPlaying=${p.isPlaying} positionMs=${p.currentPosition} bufferedMs=${p.bufferedPosition} urlHost=${Uri.parse(url).host} title=$title"
                )
            }

            override fun onIsLoadingChanged(isLoading: Boolean) {
                android.util.Log.i(
                    "NetflyPlayer",
                    "[torrent] loading=$isLoading positionMs=${p.currentPosition} bufferedMs=${p.bufferedPosition} title=$title"
                )
            }

            override fun onRenderedFirstFrame() {
                val format = p.videoFormat
                if (!firstFrameRendered) {
                    firstFrameRendered = true
                    val startPosition = p.currentPosition
                    android.util.Log.i(
                        "NetflyPlayer",
                        "[torrent] first_frame positionMs=$startPosition mime=${format?.sampleMimeType} codecs=${format?.codecs} dimensions=${format?.width}x${format?.height} title=$title"
                    )
                    playbackHandler.postDelayed({
                        val endPosition = p.currentPosition
                        android.util.Log.i(
                            "NetflyPlayer",
                            "[torrent] progress_check startMs=$startPosition endMs=$endPosition deltaMs=${endPosition - startPosition} isPlaying=${p.isPlaying} state=${p.playbackState} title=$title"
                        )
                    }, 3_000)
                }
            }

            override fun onTracksChanged(tracks: Tracks) {
                val format = p.videoFormat
                if (format != null) {
                    android.util.Log.i(
                        "NetflyPlayer",
                        "[torrent] video_track title=$title mime=${format.sampleMimeType} codecs=${format.codecs} dimensions=${format.width}x${format.height}"
                    )
                } else {
                    android.util.Log.w("NetflyPlayer", "[torrent] video_track_missing title=$title")
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                val format = p.videoFormat
                val causes = generateSequence(error as Throwable?) { it.cause }
                    .take(6)
                    .joinToString(" <- ") { "${it.javaClass.simpleName}:${it.message}" }
                android.util.Log.e(
                    "NetflyPlayer",
                    "[torrent] exoplayer_error code=${error.errorCodeName} codeNumber=${error.errorCode} mime=${format?.sampleMimeType} codecs=${format?.codecs} dimensions=${format?.width}x${format?.height} file=${Uri.parse(url).lastPathSegment} causes=$causes title=$title",
                    error
                )
            }
        })
        p.setMediaSource(source)
        p.prepare()
        p.playWhenReady = true
        pv.player = p
        player = p
    }

    // Read-only/control hooks used by the Android instrumentation E2E.
    // They expose the real ExoPlayer state; no fake playback state is injected.
    internal fun e2eSnapshot(): Map<String, Any> {
        val p = player
        return mapOf(
            "firstFrameRendered" to firstFrameRendered,
            "positionMs" to (p?.currentPosition ?: -1L),
            "width" to (p?.videoFormat?.width ?: 0),
            "height" to (p?.videoFormat?.height ?: 0),
            "isPlaying" to (p?.isPlaying ?: false),
            "playbackState" to (p?.playbackState ?: Player.STATE_IDLE),
        )
    }

    internal fun e2eSeekTo(positionMs: Long) {
        require(positionMs >= 0L)
        player?.seekTo(positionMs)
    }

    /**
     * PHASE 4.2 (QA 2026-12) — Picture-in-Picture natif (Android 8+).
     *
     * Le manifeste déclare `android:supportsPictureInPicture="true"` : quand
     * l'utilisateur quitte l'activité (Accueil, autre app), la lecture continue
     * dans une fenêtre flottante — comportement YouTube/VLC. Les contrôles
     * système PiP gèrent lecture/pause ; à l'ouverture plein écran, la vidéo
     * reprend l'écran entier sans interruption.
     */
    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        if (player == null) return
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
            val params = android.app.PictureInPictureParams.Builder()
                .setAspectRatio(android.util.Rational(16, 9))
                .build()
            try {
                enterPictureInPictureMode(params)
            } catch (_: IllegalStateException) {
                // PiP indisponible sur cet appareil : le flux reste en lecture
                // normale en arrière-plan jusqu'au onStop qui met en pause.
            }
        }
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: android.content.res.Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        // Les contrôles de PlayerView gênent dans la fenêtre réduite.
        view?.useController = !isInPictureInPictureMode
    }

    override fun onStop() {
        super.onStop()
        // En PiP, onStop() arrive aussi : ne pas mettre en pause pendant le PiP.
        if (!isInPictureInPictureMode) player?.pause()
    }

    override fun onDestroy() {
        super.onDestroy()
        if (activeInstance === this) activeInstance = null
        view?.player = null
        player?.release()
        player = null
    }

    /** Inventaire complet des pistes audio du flux courant
     * ([ExoPlayer.getCurrentTracks]) : langues, labels, codecs, sélection. */
    fun audioTracks(): List<Map<String, Any?>> {
        val p = player ?: return emptyList()
        val out = ArrayList<Map<String, Any?>>()
        for (group in p.currentTracks.groups) {
            if (group.type != C.TRACK_TYPE_AUDIO) continue
            for (i in 0 until group.length) {
                val f = group.getTrackFormat(i)
                out.add(
                    linkedMapOf(
                        "id" to trackIdOf(group, i, f),
                        "language" to f.language,
                        "label" to f.label,
                        "codecs" to f.codecs,
                        "bitrate" to f.bitrate,
                        "channels" to f.channelCount,
                        "selected" to group.isTrackSelected(i),
                    )
                )
            }
        }
        return out
    }

    private fun trackIdOf(group: Tracks.Group, i: Int, f: Format): String =
        f.id ?: "audio:${System.identityHashCode(group.mediaTrackGroup)}:$i"

    /** Sélectionne une piste audio (override de sélection) ; "auto" annule. */
    fun selectAudioTrack(trackId: String): Boolean {
        val p = player ?: return false
        if (trackId == "auto") {
            p.trackSelectionParameters = p.trackSelectionParameters.buildUpon()
                .clearOverridesOfType(C.TRACK_TYPE_AUDIO)
                .build()
            return true
        }
        for (group in p.currentTracks.groups) {
            if (group.type != C.TRACK_TYPE_AUDIO) continue
            for (i in 0 until group.length) {
                if (trackIdOf(group, i, group.getTrackFormat(i)) == trackId) {
                    p.trackSelectionParameters = p.trackSelectionParameters.buildUpon()
                        .setOverrideForType(TrackSelectionOverride(group.mediaTrackGroup, i))
                        .build()
                    return true
                }
            }
        }
        return false
    }
}
