package com.requiem.app.core

import com.google.gson.Gson
import com.requiem.app.data.api.Song
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** The service's session with the real Core and a player that only writes down what it is asked. */
class PlaybackHostTest {
    private class FakeEngine : Engine {
        val log = mutableListOf<String>()
        var loaded: String? = null
        var prepared: String? = null
        var second = 0L
        /** As ExoPlayer: some answers come before the call returns. */
        var onPause: ((String) -> Unit)? = null
        override fun load(loadId: String, song: Song, positionMs: Long, play: Boolean) {
            loaded = loadId; second = positionMs
            log += "load ${song.id} at $positionMs${if (play) " playing" else ""}${if (loadId == prepared) " prepared" else ""}"
        }
        override fun preview(loadId: String, song: Song, limitMs: Long) { loaded = loadId; log += "preview ${song.id} $limitMs" }
        override fun preload(loadId: String, song: Song) { prepared = loadId; log += "preload ${song.id}" }
        override fun cancelPreload(loadId: String) { if (prepared == loadId) prepared = null; log += "cancel" }
        override fun play(loadId: String) { log += "play" }
        override fun pause(loadId: String) { log += "pause"; onPause?.invoke(loadId) }
        override fun seek(loadId: String, positionMs: Long) { second = positionMs; log += "seek $positionMs" }
        override fun stop() { loaded = null; prepared = null; log += "stop" }
        override fun position(loadId: String) = second.takeIf { loadId == loaded }
        fun taken(): List<String> = log.toList().also { log.clear() }
    }

    private class Around : Surroundings {
        var time = 1_790_000_000_000L
        val timers = mutableListOf<Pair<Long, () -> Unit>>()
        val asked = mutableListOf<Pair<SuggestionRequest, List<String>>>()
        var answer: ((List<Song>) -> Unit)? = null
        val told = mutableListOf<String>()
        val listens = mutableListOf<CoreListen>()
        var saved: Triple<String, String, Map<String, Song>>? = null
        var saves = 0
        override fun now() = time
        override fun later(delayMs: Long, task: () -> Unit): () -> Unit {
            val timer = time + delayMs to task
            timers += timer
            return { timers -= timer }
        }
        override fun suggest(request: SuggestionRequest, exclude: List<String>, answer: (List<Song>) -> Unit) {
            asked += request to exclude; this.answer = answer
        }
        override fun nowPlaying(song: Song) { told += "now ${song.id}" }
        override fun listened(listen: CoreListen, song: Song) { listens += listen; told += "listen ${song.id}" }
        override fun skippedOffline(songs: Int) { told += "offline $songs" }
        override fun save(account: String, core: String, songs: Map<String, Song>) { saved = Triple(account, core, songs); saves++ }
        override fun changed(view: PlaybackView) = Unit
        fun pass(ms: Long) {
            time += ms
            timers.filter { it.first <= time }.forEach { timers -= it; it.second() }
        }
    }

    private val around = Around()
    private val engine = FakeEngine()
    private val host = PlaybackHost(around)

    private fun song(id: String, seconds: Int = 200) = PlaybackHost.fallback(CoreTrack(
        if (id.startsWith("preview|")) "youtube" else "navidrome", id.substringAfter('|', id), "Canción $id", "Mar", null, seconds * 1000L))

    private fun songs(vararg ids: String) = ids.map { song(it) }
    private fun queue() = host.view.queue.map { it.id }
    private fun played() = host.view.order.map { host.view.queue[it].id }

    @Before fun open() { host.attach(engine); host.open("acct", seed = 1, continuation = false); engine.taken() }

    @Test fun aListPlaysPreparesTheNextAndMovesOnWhenThePlayerDoes() {
        host.replace(songs("a", "b", "c"), 0)
        assertEquals(listOf("load a at 0 playing", "preload b"), engine.taken())
        host.player("ready", engine.loaded!!, "durationMs" to 200_000)
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        assertEquals("playing", host.view.playback)
        assertEquals(listOf("now a"), around.told)
        // The player went on to the prepared song by itself: Core follows, once, and asks for the one after it.
        val next = engine.prepared!!
        host.player("transitioned", next, "fromLoadId" to engine.loaded)
        engine.loaded = next
        assertEquals("b", host.view.current!!.id)
        assertEquals(listOf("preload c"), engine.taken())
        host.player("transitioned", next)
        assertEquals("b", host.view.current!!.id)
    }

    @Test fun nextUsesTheSongAlreadyPrepared() {
        host.replace(songs("a", "b", "c"), 0); engine.taken()
        host.command("next")
        assertEquals(listOf("load b at 0 playing prepared", "preload c"), engine.taken())
    }

    @Test fun previousAsksThePlayerForTheRealSecond() {
        host.replace(songs("a", "b"), 1)
        host.player("playing", engine.loaded!!, "positionMs" to 0); engine.taken()
        engine.second = 40_000
        host.command("previous")
        assertEquals("b", host.view.current!!.id)
        assertEquals(listOf("seek 0"), engine.taken())
        engine.second = 1_000
        host.command("previous")
        assertEquals("a", host.view.current!!.id)
    }

    @Test fun anAnswerInTheMiddleOfAnActionWaitsItsTurn() {
        host.replace(songs("a", "b"), 0)
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        engine.onPause = { host.player("paused", it, "positionMs" to 12_000) }
        host.command("pause")
        assertEquals("paused", host.view.playback)
        assertEquals(12_000L, host.view.positionMs)
        assertTrue(around.saves > 0)
    }

    @Test fun songsQueuedByHandPlayFirstAndUndoTakesBackOnlyThatOne() {
        host.replace(songs("a", "b", "c"), 0)
        val x = host.command("enqueue", "tracks" to listOf(host.known(song("x")))).single()
        host.command("enqueue", "tracks" to listOf(host.known(song("x"))))
        host.command("playNext", "tracks" to listOf(host.known(song("y"))))
        assertEquals(listOf("a", "y", "x", "x", "b", "c"), queue())
        assertEquals(setOf(1, 2, 3), host.view.handPicked)
        host.command("undoQueued", "entryId" to x)
        assertEquals(listOf("a", "y", "x", "b", "c"), queue())
    }

    @Test fun shuffleKeepsTheSongPlayingAndTheListAsItWas() {
        val ids = (1..30).map { "s$it" }.toTypedArray()
        host.replace(songs(*ids), 4)
        host.command("setShuffle", "mode" to PlaybackHost.SHUFFLE)
        assertEquals(ids.toList(), queue())
        assertEquals("s5", played().first())
        assertEquals(ids.toSet(), played().toSet())
        assertNotEquals(ids.toList(), played())
        host.command("setShuffle", "mode" to "off")
        assertEquals(ids.toList(), played())
    }

    @Test fun theShuffleTypeIsThePersonsAndChangesWhatRemainsAtOnce() {
        host.shuffleMode = "smart"
        // Three artists, four songs each, one after another in the list.
        val list = (0 until 12).map { song("s$it").copy(artist = "Artist ${it / 4}") }
        host.replace(list, 0)
        host.setShuffle(true)
        val apart = host.view.order.map { host.view.queue[it].artist }
        assertTrue("$apart", apart.zipWithNext().all { (a, b) -> a != b })
        assertEquals(list.map { it.id }.toSet(), played().toSet())
        host.shuffleMode = PlaybackHost.SHUFFLE
        assertTrue(host.view.shuffle)
        assertEquals("s0", played().first())
        host.setShuffle(false)
        assertEquals(list.map { it.id }, played())
    }

    @Test fun theListsAreTheSameObjectsWhileNothingChanges() {
        host.replace(songs("a", "b", "c"), 0)
        val before = host.view
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        host.player("progress", engine.loaded!!, "positionMs" to 5_000)
        assertSame(before.queue, host.view.queue)
        assertSame(before.order, host.view.order)
        assertSame(before.handPicked, host.view.handPicked)
        assertEquals(5_000L, host.view.positionMs)
        host.command("next")
        assertSame(before.queue, host.view.queue)
    }

    @Test fun theSessionComesBackPausedWhereItWas() {
        host.replace(songs("a", "b", "c"), 1)
        host.command("enqueue", "tracks" to listOf(host.known(song("x").copy(starred = "2026-01-01"))))
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        engine.second = 61_000
        host.detach(engine)
        val (account, core, songs) = around.saved!!
        val text = SavedSession(core, songs).toJson(Gson())

        val again = PlaybackHost(around)
        again.attach(engine); engine.taken()
        again.open(account, SavedSession.parse(text, Gson()), continuation = false)
        assertEquals(listOf("a", "b", "x", "c"), again.view.queue.map { it.id })
        assertEquals("2026-01-01", again.view.queue[2].starred)
        assertEquals(61_000L, again.view.positionMs)
        assertEquals(setOf(2), again.view.handPicked)
        assertFalse(again.view.playWhenReady)
        assertEquals("nothing sounds by itself", emptyList<String>(), engine.taken())
        again.command("play")
        assertEquals("load b at 61000 playing", engine.taken().first())
        again.close()
    }

    @Test fun aSavedSessionOfAnotherAccountOrDamagedIsNotOpened() {
        host.replace(songs("a", "b"), 0); host.save()
        val (_, core, kept) = around.saved!!
        host.open("other", SavedSession(core, kept))
        assertEquals(emptyList<String>(), queue())
        host.open("acct", SavedSession("""{"schema":1}""", kept))
        assertEquals(emptyList<String>(), queue())
        assertNull(SavedSession.parse("{\"core\":", Gson()))
        assertNull(SavedSession.parse("", Gson()))
    }

    @Test fun whenTheServiceGoesTheQueueStaysAndPlayLoadsAgain() {
        host.replace(songs("a", "b"), 0)
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        engine.second = 30_000
        host.detach(engine)
        assertFalse(host.view.playWhenReady)
        assertEquals(30_000L, host.view.positionMs)
        val other = FakeEngine()
        host.attach(other)
        host.command("play")
        assertEquals("load a at 30000 playing", other.taken().first())
    }

    @Test fun aListenCountsOnceAndIsKeptBeforeARestart() {
        host.replace(songs("a", "b"), 0)
        val load = engine.loaded!!
        host.player("ready", load, "durationMs" to 200_000)
        host.player("playing", load, "positionMs" to 0)
        for (second in 1..150) {
            around.time += 1_000
            host.player("progress", load, "positionMs" to second * 1_000)
        }
        assertEquals(1, around.listens.size)
        assertEquals(100_000L, around.listens.single().listenedMs)
        assertTrue(""""listening"""" in around.saved!!.second)
    }

    @Test fun suggestionsLeaveOutWhatIsQueuedHeardOrSkipped() {
        host.command("setContinuation", "enabled" to true)
        host.replace(songs("a"), 0)
        val (request, exclude) = around.asked.single()
        assertEquals(listOf("a"), request.seeds.map { it.id })
        assertEquals(listOf("navidrome:a"), exclude)
        around.answer!!(songs("preview|AAAAAAAAAAA", "r2", "r3", "r4"))
        assertEquals(listOf("a", "preview|AAAAAAAAAAA", "r2", "r3", "r4"), queue())
        assertEquals(setOf("preview|AAAAAAAAAAA", "r2", "r3", "r4"), host.view.automatic)
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        host.command("next"); host.command("next"); host.command("next")
        around.pass(PlaybackHost.SETTLE_MS)
        val later = around.asked.last()
        assertTrue(later.second.containsAll(listOf("youtube:AAAAAAAAAAA", "navidrome:r2")))
        // An answer for an account that is gone does nothing.
        val late = around.answer!!
        host.open("other", continuation = false)
        late(songs("z"))
        assertEquals(emptyList<String>(), queue())
    }

    @Test fun withoutAConnectionOnlySongsOnThePhonePlay() {
        host.replace(songs("a", "b", "c", "d"), 0)
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        host.device(online = false, available = songs("d"))
        engine.taken()
        host.player("error", engine.loaded!!, "code" to "networkUnavailable", "retryable" to true)
        assertEquals("d", host.view.current!!.id)
        assertTrue(around.told.last().startsWith("offline "))
        host.command("previous")
        host.player("error", engine.loaded!!, "code" to "networkUnavailable", "retryable" to true)
        host.device(online = true)
        host.command("play")
        assertTrue(engine.taken().last { it.startsWith("load") }.endsWith("playing"))
    }

    @Test fun aLikeShowsInEveryEntryOfThatSong() {
        host.replace(songs("a", "b", "a"), 0)
        host.update { if (it.id == "a") it.copy(starred = "now") else it }
        assertEquals(listOf("now", null, "now"), host.view.queue.map { it.starred })
    }

    @Test fun aPreviewComesBackToTheSameSecond() {
        host.replace(songs("a", "b"), 0)
        host.player("playing", engine.loaded!!, "positionMs" to 0)
        engine.second = 50_000; engine.taken()
        host.command("preview", "track" to host.known(song("p")), "resumeAfter" to true)
        assertEquals("p", host.view.preview!!.id)
        assertTrue("preview p 10000" in engine.taken())
        host.player("ended", engine.loaded!!)
        assertNull(host.view.preview)
        assertEquals("load a at 50000 playing", engine.taken().first { it.startsWith("load") })
    }

    @Test fun aLongQueueDoesNotTravelWithEveryProgress() {
        host.replace((1..5_000).map { song("s$it") }, 0)
        val load = engine.loaded!!
        host.player("playing", load, "positionMs" to 0)
        val started = System.nanoTime()
        for (i in 1..200) host.player("progress", load, "positionMs" to i * 1_000)
        val ms = (System.nanoTime() - started) / 1_000_000.0 / 200
        println("progress with 5000 songs: %.2f ms".format(ms))
        assertTrue("$ms ms per report", ms < 20)
    }
}
