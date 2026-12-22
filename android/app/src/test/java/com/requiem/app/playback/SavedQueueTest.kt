package com.requiem.app.playback

import com.google.gson.Gson
import com.requiem.app.core.CoreListen
import com.requiem.app.core.PlaybackHost
import com.requiem.app.core.PlaybackView
import com.requiem.app.core.SuggestionRequest
import com.requiem.app.core.Surroundings
import com.requiem.app.data.api.Song
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SavedQueueTest {
    private val gson = Gson()

    private fun songJson(id: String, title: String = "t") =
        """{"id":"$id","title":"$title","artist":"a","duration":120}"""

    @Test
    fun `parses a full saved queue`() {
        val json = """{"songs":[${songJson("1")},${songJson("2")},${songJson("3")}],"currentIndex":1,"positionMs":4500}"""
        val q = SavedQueue.parse(json, gson)!!
        assertEquals(listOf("1", "2", "3"), q.songs.map { it.id })
        assertEquals(1, q.currentIndex)
        assertEquals(4500L, q.positionMs)
    }

    @Test
    fun `keeps which songs were queued by hand and drops positions outside the queue`() {
        val json = """{"songs":[${songJson("1")},${songJson("2")},${songJson("3")}],"currentIndex":0,"handPicked":[1,2]}"""
        assertEquals(setOf(1, 2), SavedQueue.parse(json, gson)!!.handPicked)
        val odd = """{"songs":[${songJson("1")}],"handPicked":[0,5,-1]}"""
        assertEquals(setOf(0), SavedQueue.parse(odd, gson)!!.handPicked)
        val older = """{"songs":[${songJson("1")}]}"""
        assertEquals(emptySet<Int>(), SavedQueue.parse(older, gson)!!.handPicked)
    }

    @Test
    fun `the single-track field of older builds is no longer read`() {
        assertNull(SavedQueue.parse("""{"song":${songJson("42")},"positionMs":10}""", gson))
    }

    @Test
    fun `an update carries it over paused, with the songs queued by hand still first`() {
        val json = """{"songs":[${songJson("1")},${songJson("2")},${songJson("x")},${songJson("3")}],"currentIndex":1,"positionMs":61000,"handPicked":[2]}"""
        val host = PlaybackHost(NoSurroundings)
        host.open("acct")
        SavedQueue.parse(json, gson)!!.resumeIn(host)
        assertEquals(listOf("1", "2", "x", "3"), host.view.queue.map { it.id })
        assertEquals(1, host.view.currentIndex)
        assertEquals(setOf(2), host.view.handPicked)
        assertEquals(61_000L, host.view.positionMs)
        assertEquals(false, host.view.playWhenReady)
        host.close()
    }

    private object NoSurroundings : Surroundings {
        override fun now() = 1_790_000_000_000L
        override fun later(delayMs: Long, task: () -> Unit): () -> Unit = {}
        override fun suggest(request: SuggestionRequest, exclude: List<String>, answer: (List<Song>) -> Unit) = Unit
        override fun nowPlaying(song: Song) = Unit
        override fun listened(listen: CoreListen, song: Song) = Unit
        override fun skippedOffline(songs: Int) = Unit
        override fun save(account: String, core: String, songs: Map<String, Song>) = Unit
        override fun changed(view: PlaybackView) = Unit
    }

    @Test
    fun `clamps an out-of-range index and negative position`() {
        val json = """{"songs":[${songJson("1")},${songJson("2")}],"currentIndex":7,"positionMs":-3}"""
        val q = SavedQueue.parse(json, gson)!!
        assertEquals(1, q.currentIndex)
        assertEquals(0L, q.positionMs)
    }

    @Test
    fun `returns null for empty, malformed, or song-less payloads`() {
        assertNull(SavedQueue.parse(null, gson))
        assertNull(SavedQueue.parse("", gson))
        assertNull(SavedQueue.parse("not json", gson))
        assertNull(SavedQueue.parse("""{"songs":[],"currentIndex":0}""", gson))
        assertNull(SavedQueue.parse("""{"currentIndex":0}""", gson))
    }
}
