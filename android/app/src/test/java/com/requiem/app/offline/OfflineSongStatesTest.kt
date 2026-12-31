package com.requiem.app.offline

import com.requiem.app.data.api.Song
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class OfflineSongStatesTest {
    private fun song(id: String) = Song(
        id = id, parent = null, title = "t$id", album = null, artist = "a", track = null, year = null,
        genre = null, coverArt = null, duration = 100, bitRate = null, contentType = null, suffix = null,
        size = null, albumId = null, artistId = null, type = null, created = null, starred = null,
    )

    private val album = OfflineCollection("album:1", "A", "x", null, listOf(song("a"), song("b")), 1)

    @Test
    fun `a song of a kept album is on the phone only once it is whole`() {
        val s = offlineSongStates(OfflineCatalog(listOf(album)), mapOf("a" to SongCopy.DONE))
        assertEquals(OfflineSongState.IN_COLLECTION, s["a"])
        assertEquals(OfflineSongState.COLLECTION_DOWNLOADING, s["b"])
        assertEquals(OfflineSongState.COLLECTION_FAILED, offlineSongStates(OfflineCatalog(listOf(album)), mapOf("b" to SongCopy.FAILED))["b"])
        assertEquals(listOf(true, false), listOf(s.getValue("a").here, s.getValue("b").here))
        assertNull(s["z"])
    }

    @Test
    fun `a song kept on its own says how its download goes`() {
        val catalog = OfflineCatalog(listOf(OfflineCollection.forSong(song("z"), now = 2)))
        assertEquals(OfflineSongState.DOWNLOADING, offlineSongStates(catalog, emptyMap())["z"])
        assertEquals(OfflineSongState.DOWNLOADED, offlineSongStates(catalog, mapOf("z" to SongCopy.DONE))["z"])
        assertEquals(OfflineSongState.FAILED, offlineSongStates(catalog, mapOf("z" to SongCopy.FAILED))["z"])
    }

    @Test
    fun `own pin wins over album membership so it stays removable`() {
        val catalog = OfflineCatalog(listOf(album, OfflineCollection.forSong(song("a"), now = 3)))
        val s = offlineSongStates(catalog, mapOf("a" to SongCopy.DONE, "b" to SongCopy.DONE))
        assertEquals(OfflineSongState.DOWNLOADED, s["a"])
        assertEquals(OfflineSongState.IN_COLLECTION, s["b"])
    }

    @Test
    fun `song keys and helpers`() {
        val c = OfflineCollection.forSong(song("q"), now = 9)
        assertEquals("song:q", c.key)
        assertEquals(true, c.isSong)
        assertEquals("q", c.sourceId)
        assertEquals(false, album.isSong)
    }
}
