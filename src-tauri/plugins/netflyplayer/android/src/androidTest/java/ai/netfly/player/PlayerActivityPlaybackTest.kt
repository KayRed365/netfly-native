package ai.netfly.player

import android.content.Intent
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Exercises the real PlayerActivity + ExoPlayer against a development-only
 * loopback HTTP fixture. This is a decoder/transport proof, not yet a proof
 * that Android's librqbit engine supplies the URL.
 */
@RunWith(AndroidJUnit4::class)
class PlayerActivityPlaybackTest {
    @Test
    fun exoPlayerRendersAdvancesAndSeeksOnDevelopmentStream() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val url = InstrumentationRegistry.getArguments().getString("netfly.fixtureUrl")
            ?: error("Missing instrumentation argument: netfly.fixtureUrl")
        require(url.startsWith("http://127.0.0.1:")) {
            "Fixture must use adb-reversed loopback HTTP, got: $url"
        }

        val intent = Intent(instrumentation.targetContext, PlayerActivity::class.java)
            .putExtra(PlayerActivity.EXTRA_URL, url)
            .putExtra(PlayerActivity.EXTRA_TITLE, "Netfly Android playback E2E")

        val scenario = ActivityScenario.launch<PlayerActivity>(intent)
        try {
            fun snapshot(): Map<String, Any> {
                var value: Map<String, Any> = emptyMap()
                scenario.onActivity { value = it.e2eSnapshot() }
                return value
            }

            val firstFrameDeadline = System.currentTimeMillis() + 30_000
            var state = snapshot()
            while (System.currentTimeMillis() < firstFrameDeadline &&
                state["firstFrameRendered"] != true) {
                Thread.sleep(250)
                state = snapshot()
            }
            assertTrue("ExoPlayer did not render its first video frame: $state",
                state["firstFrameRendered"] == true)
            val width = state["width"] as Int
            val height = state["height"] as Int
            assertTrue("Invalid decoded video dimensions: ${width}x${height}",
                width >= 320 && height >= 180)
            val start = state["positionMs"] as Long

            val progressDeadline = System.currentTimeMillis() + 8_000
            while (System.currentTimeMillis() < progressDeadline) {
                Thread.sleep(250)
                state = snapshot()
                val position = state["positionMs"] as Long
                if (position - start >= 2_500L) break
            }
            val end = state["positionMs"] as Long
            assertTrue("ExoPlayer did not advance by 2.5s: start=$start end=$end state=$state",
                end - start >= 2_500L)

            scenario.onActivity { it.e2eSeekTo(8_000L) }
            val seekDeadline = System.currentTimeMillis() + 10_000
            while (System.currentTimeMillis() < seekDeadline) {
                Thread.sleep(250)
                state = snapshot()
                if ((state["positionMs"] as Long) >= 7_500L) break
            }
            val seekPosition = state["positionMs"] as Long
            assertTrue("ExoPlayer did not reach seek target: $state", seekPosition >= 7_500L)
            println("[ANDROID_PLAYBACK_E2E] first_frame=true dimensions=${width}x${height} start_ms=$start end_ms=$end seek_ms=$seekPosition")
        } finally {
            scenario.close()
        }
    }
}
