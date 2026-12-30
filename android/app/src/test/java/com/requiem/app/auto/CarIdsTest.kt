package com.requiem.app.auto

import com.requiem.app.playback.trackContext
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CarIdsTest {
    @Test fun `the car never gets more tabs than it can show`() {
        assertEquals(listOf("home", "recent", "playlists", "library"), carTabs(null).map { it.id })
        assertEquals(4, carTabs(9).size)
        assertEquals(listOf("home", "recent"), carTabs(2).map { it.id })
        assertEquals(1, carTabs(0).size)
    }

    @Test fun `a song's row names its list and keeps ids from outside whole`() {
        for (id in listOf("abc", "similar:a|b", "50%7C", "album:1", "")) {
            val list = CarList("generated", id)
            val song = trackContext(list.songId("preview|dQw4w9WgXcQ"))!!
            assertEquals(list, CarList(song.type, CarList.unescape(song.id)))
            assertEquals("preview|dQw4w9WgXcQ", song.trackId)
            assertEquals(list, CarList.ofShuffle(list.shuffleId))
        }
        assertNull(CarList.ofShuffle("track|album|1|2"))
    }

    @Test fun `folders of songs are told from folders of folders`() {
        assertEquals(CarList("album", "7"), carListOf("album_id_7"))
        assertEquals(CarList("generated", "similar:rosalia"), carListOf("generated_id_similar:rosalia"))
        assertEquals(CarList("offline", "playlist:3"), carListOf("offline_id_playlist:3"))
        assertEquals(CarList("favorites"), carListOf("favorites"))
        for (folder in listOf("home", "albums", "artist_id_3", "albums_letter_A", "album_id_")) assertNull(folder, carListOf(folder))
    }

    @Test fun `only playlists are remembered as recent`() {
        assertEquals("local", recentKind("playlist"))
        assertEquals("generated", recentKind("generated"))
        assertNull(recentKind("album"))
    }

    @Test fun `generated lists have the names of Inicio`() {
        assertEquals("Mix diario", generatedName("daily", "x"))
        assertEquals("Mix R&B y soul", generatedName("genre:rnb-soul", "x"))
        assertEquals("Mix Rosalía", generatedName("similar:1", "Mix Rosalía"))
    }

    @Test fun `only the car counts as the car`() {
        assertTrue(isCar("com.google.android.projection.gearhead"))
        assertFalse(isCar("com.android.bluetooth"))
        assertFalse(isCar("com.android.systemui"))
    }

    @Test fun `a cover's signature belongs to its account and its cover`() {
        val key = ByteArray(32) { it.toByte() }
        val mine = CarCovers.sign(key, "ana", "al-1")
        assertEquals(mine, CarCovers.sign(key, "ana", "al-1"))
        assertNotEquals(mine, CarCovers.sign(key, "bruno", "al-1"))
        assertNotEquals(mine, CarCovers.sign(key, "ana", "al-2"))
        assertNotEquals(mine, CarCovers.sign(ByteArray(32), "ana", "al-1"))
    }
}
