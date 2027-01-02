package com.requiem.app.playback

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.ResolvingDataSource
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.requiem.app.core.CoreListen
import com.requiem.app.core.CoreTrack
import com.requiem.app.core.PlaybackHost
import com.requiem.app.core.PlaybackView
import com.requiem.app.core.SuggestionRequest
import com.requiem.app.core.Surroundings
import com.requiem.app.data.api.Song
import java.io.ByteArrayOutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.Callable
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.FutureTask
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import okhttp3.OkHttpClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * What a song that fails costs, with the real ExoPlayer, the real Core and HTTP over a socket: how many requests, for
 * how long and what sounds next. Each player has its own server on the device. The measures go to logcat
 * (`RequiemFailures`).
 */
@UnstableApi
@RunWith(AndroidJUnit4::class)
class PlaybackFailuresTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()

    private fun <T> onMain(block: () -> T): T {
        val task = FutureTask(Callable(block))
        instrumentation.runOnMainSync(task)
        return task.get()
    }

    private data class Asked(val path: String, val atMs: Long, val attempt: String?)

    /** One answer per connection. [answer]: the status of a request, 200 for the song, or 0 to hang up. */
    private class Server(private val seconds: (String) -> Int, private val answer: (Asked, Int) -> Int) {
        val asked = CopyOnWriteArrayList<Asked>()
        /** Songs whose first answer breaks off after this many seconds of sound. */
        val cutAfter = HashMap<String, Int>()
        private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
        val base = "http://127.0.0.1:${socket.localPort}"

        init { thread(isDaemon = true) { while (true) { val one = runCatching { socket.accept() }.getOrNull() ?: break; thread(isDaemon = true) { runCatching { one.use(::serve) } } } } }

        fun close() = socket.close()
        fun of(song: String) = asked.filter { it.path == "/$song" }

        private fun serve(connection: Socket) {
            val lines = connection.getInputStream().bufferedReader().let { reader -> generateSequence { reader.readLine()?.takeIf(String::isNotEmpty) }.toList() }
            fun header(name: String) = lines.firstOrNull { it.startsWith("$name:", ignoreCase = true) }?.substringAfter(':')?.trim()
            val request = Asked(lines.first().split(' ')[1], SystemClock.elapsedRealtime(), header("X-Requiem-Intento"))
            asked += request
            val song = request.path.drop(1)
            val status = answer(request, of(song).size)
            val out = connection.getOutputStream()
            if (status == 0) return
            if (status != 200) {
                out.write("HTTP/1.1 $status No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".toByteArray()); out.flush()
                return
            }
            val sound = wav(seconds(song))
            val from = header("Range")?.removePrefix("bytes=")?.substringBefore('-')?.toInt() ?: 0
            out.write(("HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nContent-Length: ${sound.size - from}\r\n" +
                "Content-Range: bytes $from-${sound.size - 1}/${sound.size}\r\nConnection: close\r\n\r\n").toByteArray())
            val until = cutAfter[song]?.takeIf { from == 0 }?.times(BYTES_PER_SECOND) ?: sound.size
            out.write(sound, from, until - from); out.flush()
        }
    }

    /** A player, its Core and its server. [began] is when the list started. */
    private inner class Playing(private val seconds: Map<String, Int>, answer: (Asked, Int) -> Int) {
        val server = Server({ seconds.getValue(it) }, answer)
        val sounded = CopyOnWriteArrayList<Triple<String, Boolean, Long>>()
        var stalls = 0
        var began = 0L
        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        private val handler = Handler(Looper.getMainLooper())
        private val around = object : Surroundings {
            override fun now() = System.currentTimeMillis()
            override fun later(delayMs: Long, task: () -> Unit): () -> Unit {
                val run = Runnable(task)
                handler.postDelayed(run, delayMs)
                return { handler.removeCallbacks(run) }
            }
            override fun suggest(request: SuggestionRequest, exclude: List<String>, answer: (List<Song>) -> Unit) = answer(emptyList())
            override fun nowPlaying(song: Song) = Unit
            override fun listened(listen: CoreListen, song: Song) = Unit
            override fun skippedOffline(songs: Int) = Unit
            override fun save(account: String, core: String, songs: Map<String, Song>) = Unit
            override fun changed(view: PlaybackView) = Unit
        }
        private val host = PlaybackHost(around)
        private lateinit var player: ExoPlayer
        private lateinit var engine: CoreEngine

        fun start() = onMain {
            val source = ResolvingDataSource.Factory(OkHttpDataSource.Factory(OkHttpClient())) { spec ->
                spec.withAdditionalHeaders(mapOf(SongTries.HEADER to SongTries.next(spec.uri.toString()).toString()))
            }
            val context = instrumentation.targetContext
            val errors = SongLoadErrors()
            player = ExoPlayer.Builder(context).setMediaSourceFactory(
                SongMediaSourceFactory(source, DefaultMediaSourceFactory(context).setDataSourceFactory(source)).setLoadErrorHandlingPolicy(errors)).build()
            player.volume = 0f
            player.addListener(errors)
            engine = CoreEngine(player, host, scope, source = { MediaItem.Builder().setMediaId(it.id).setUri("${server.base}/${it.id}").build() },
                mayStart = { true }, online = { true }, unreachable = {}, refused = {}, songEnded = {}, changed = {})
            player.addListener(object : Player.Listener {
                override fun onIsPlayingChanged(isPlaying: Boolean) { sounded += Triple(player.currentMediaItem?.mediaId ?: "-", isPlaying, SystemClock.elapsedRealtime()) }
                override fun onPlaybackStateChanged(state: Int) { if (state == Player.STATE_BUFFERING && player.currentPosition > 500) stalls++ }
                override fun onMediaItemTransition(item: MediaItem?, reason: Int) {
                    if (player.isPlaying) sounded += Triple(item?.mediaId ?: "-", true, SystemClock.elapsedRealtime())
                }
            })
            host.attach(engine)
            host.open("acct", seed = 1, continuation = false)
            began = SystemClock.elapsedRealtime()
            host.replace(seconds.keys.map { PlaybackHost.fallback(CoreTrack("navidrome", it, it, "Mar", null, seconds.getValue(it) * 1000L)) }, 0)
        }

        fun state() = onMain { host.view.playback }
        fun current() = onMain { host.view.current?.id }
        fun started(song: String) = sounded.firstOrNull { it.first == song && it.second }?.third
        /** Milliseconds of silence right before [song]. */
        fun silenceBefore(song: String) = started(song)!!.let { at -> at - sounded.last { !it.second && it.third <= at }.third }
        fun times(song: String) = server.of(song).let { all -> all.map { it.atMs - all.first().atMs } }
        fun close() { onMain { engine.release(); player.release(); host.close(); scope.cancel() }; server.close() }
    }

    private fun await(what: String, seconds: Int, done: () -> Boolean) {
        val until = SystemClock.elapsedRealtime() + seconds * 1000L
        while (!done()) {
            assertTrue("$what: not in $seconds s", SystemClock.elapsedRealtime() < until)
            SystemClock.sleep(50)
        }
    }

    private fun near(expected: List<Long>, real: List<Long>) {
        assertEquals("$real", expected.size, real.size)
        expected.zip(real).forEach { (e, r) -> assertTrue("$real is not $expected", r - e in -100..1_500) }
    }

    @Test fun whatAFailedSongCosts() {
        val always = { status: Int -> { asked: Asked, _: Int -> if (asked.path.startsWith("/bad")) status else 200 } }
        val gone = Playing(linkedMapOf("bad" to 5, "good" to 5), always(410))
        val goneAhead = Playing(linkedMapOf("first" to 5, "bad" to 5, "good" to 5), always(410))
        val down = Playing(linkedMapOf("bad" to 5, "good" to 5), always(503))
        val downAhead = Playing(linkedMapOf("first" to 34, "bad" to 5, "good" to 5), always(503))
        val passing = Playing(linkedMapOf("bad" to 5, "good" to 5)) { asked, n -> if (asked.path == "/bad" && n <= 2) 503 else 200 }
        val five = Playing((1..7).associateTo(linkedMapOf()) { "bad$it" to 5 }, always(410))
        val cable = Playing(linkedMapOf("bad" to 5, "good" to 5), always(0))
        // The server restarts while a song sounds: the connection breaks and Caddy answers 502 for a while.
        val restart = Playing(linkedMapOf("long" to 45)) { asked, n -> if (n in 2..3) 502 else 200 }.also { it.server.cutAfter["long"] = 32 }
        val all = listOf(gone, goneAhead, down, downAhead, passing, five, cable, restart)
        try {
            all.forEach(Playing::start)
            await("the song after one that is gone", 5) { gone.started("good") != null }
            assertEquals(1, gone.server.of("bad").size)
            await("five failures in a row", 10) { five.state() == "failed" }
            SystemClock.sleep(500)
            assertEquals("the queue stops at the fifth", listOf("/bad1", "/bad2", "/bad3", "/bad4", "/bad5"), five.server.asked.map { it.path })
            await("a passing failure that passes", 10) { passing.started("bad") != null }
            near(listOf(0, 1_000, 3_000), passing.times("bad"))
            await("the song after one loaded ahead that is gone", 12) { goneAhead.started("good") != null }
            assertEquals(1, goneAhead.server.of("bad").size)
            val goneGap = goneAhead.silenceBefore("good")
            assertTrue("silence of $goneGap ms", goneGap < 1_500)
            await("the song after one that fails", 15) { down.started("good") != null }
            near(listOf(0, 1_000, 3_000, 8_000), down.times("bad"))
            assertEquals(listOf("1", "2", "3", "4"), down.server.of("bad").map { it.attempt })
            await("the song after one loaded ahead that fails", 45) { downAhead.started("good") != null }
            near(listOf(0, 2_000, 10_000, 28_000), downAhead.times("bad"))
            val downGap = downAhead.silenceBefore("good")
            assertTrue("silence of $downGap ms", downGap < 1_500)
            await("the song after a broken connection", 45) { cable.started("good") != null }
            await("a song through a restart of the server", 20) { restart.server.of("long").size == 4 && restart.state() != "playing" }
            assertEquals("a restart is not heard", 0, restart.stalls)
            Log.i("RequiemFailures", "gone=${gone.times("bad")} ahead=${goneAhead.times("bad")} silence=$goneGap five=${five.server.asked.size} " +
                "down=${down.times("bad")} downAhead=${downAhead.times("bad")} silence=$downGap passing=${passing.times("bad")} " +
                "cable=${cable.times("bad")} restart=${restart.times("long")} stalls=${restart.stalls}")
        } finally {
            all.forEach { playing -> runCatching { playing.close() } }
        }
    }

    private companion object {
        const val BYTES_PER_SECOND = 16_000

        /** [seconds] of silence: 8 kHz, one channel, 16 bits. */
        fun wav(seconds: Int): ByteArray {
            val data = seconds * BYTES_PER_SECOND
            val header = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN).put("RIFF".toByteArray()).putInt(36 + data).put("WAVEfmt ".toByteArray())
                .putInt(16).putShort(1).putShort(1).putInt(8_000).putInt(BYTES_PER_SECOND).putShort(2).putShort(16).put("data".toByteArray()).putInt(data)
            return ByteArrayOutputStream(44 + data).apply { write(header.array()); write(ByteArray(data)) }.toByteArray()
        }
    }
}
