package com.requiem.app.data.api

import com.google.gson.GsonBuilder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class SearchResponseDeserializerTest {
    private val gson = GsonBuilder().registerTypeAdapter(SearchResponse::class.java, SearchResponseDeserializer()).create()

    @Test
    fun `reads the songs and artists of this beta`() {
        val r = gson.fromJson("""{"songs":[{"videoId":"s","title":"T","channel":"A","duration":60}],"artists":[{"channelId":"c","name":"A","subscribers":""}]}""", SearchResponse::class.java)
        assertEquals(listOf("s"), r.songs.map { it.videoId })
        assertEquals(1, r.artists.size)
        val empty = gson.fromJson("""{"songs":null}""", SearchResponse::class.java)
        assertEquals(0, empty.songs.size + empty.artists.size)
    }

    @Test
    fun `the old bare list of songs is no longer read`() {
        assertThrows(Exception::class.java) { gson.fromJson("""[{"videoId":"s","title":"T","channel":"A","duration":60}]""", SearchResponse::class.java) }
    }
}
