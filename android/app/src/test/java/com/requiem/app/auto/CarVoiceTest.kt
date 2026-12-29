package com.requiem.app.auto

import com.requiem.app.auto.VoiceMatch.Kind
import com.requiem.app.auto.VoiceRequest.Focus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CarVoiceTest {
    private val library = listOf(
        VoiceMatch(Kind.SONG, "s1", "Volver", "Carlos Gardel"),
        VoiceMatch(Kind.SONG, "s2", "Volver a empezar", "Marta Soto"),
        VoiceMatch(Kind.SONG, "s3", "Volver", "Estrella Morente"),
        VoiceMatch(Kind.SONG, "s4", "Malamente", "Rosalía"),
        VoiceMatch(Kind.ALBUM, "a1", "Motomami", "Rosalía"),
        VoiceMatch(Kind.ARTIST, "r1", "Rosalía"),
        VoiceMatch(Kind.PLAYLIST, "playlist_id_1", "Para el coche"),
        VoiceMatch(Kind.PLAYLIST, "generated_id_genre:rock", "Mix Rock"),
    )
    private fun play(query: String, focus: Focus = Focus.ANY, title: String? = null, artist: String? = null, album: String? = null) =
        bestVoiceMatch(VoiceRequest(query, focus, title, artist, album), library)?.id

    @Test fun `accents, capitals and small words do not matter`() {
        assertEquals("r1", play("rosalia"))
        assertEquals("r1", play("música de Rosalía"))
        assertEquals("playlist_id_1", play("para el coche"))
        assertEquals("playlist_id_1", play("mi lista para el coche"))
        assertEquals("generated_id_genre:rock", play("rock"))
    }

    @Test fun `a title with its artist finds that recording and not another`() {
        assertEquals("s1", play("Volver de Carlos Gardel"))
        assertEquals("s3", play("volver estrella morente"))
        assertEquals("s3", play("volver estrella morente", Focus.SONG, title = "Volver", artist = "Estrella Morente"))
        assertEquals("a1", play("motomami rosalia", Focus.ALBUM, album = "MOTOMAMI", artist = "Rosalia"))
    }

    @Test fun `what is not there is not replaced by something else`() {
        assertNull(play("bohemian rhapsody"))
        assertNull(play("volver de Rocío Jurado", Focus.SONG, title = "Volver", artist = "Rocío Jurado"))
    }

    @Test fun `favourites and nothing in particular`() {
        assertTrue(asksForFavourites(VoiceRequest("Mis favoritos")))
        assertTrue(asksForFavourites(VoiceRequest("canciones que me gustan")))
        assertFalse(asksForFavourites(VoiceRequest("favoritos de Gardel")))
        assertTrue(VoiceRequest("").anything)
        assertFalse(VoiceRequest("", Focus.ARTIST, artist = "Rosalía").anything)
    }
}
