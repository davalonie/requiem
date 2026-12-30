package com.requiem.app.auto

import com.google.gson.Gson
import com.google.gson.JsonParser
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.MusicTrack
import com.requiem.app.homelab.TrackPreference
import com.requiem.app.homelab.TrackPreferences
import kotlinx.coroutines.runBlocking
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import retrofit2.Retrofit
import retrofit2.converter.gson.GsonConverterFactory

class CarFavouritesTest {
    private val song = MusicTrack("youtube", "abcdefghijk", "Volver", "Carlos Gardel")
    private val other = MusicTrack("youtube", "lmnopqrstuv", "Garza", "Niebla y Sal")

    /** Keeps the preferences as the server does: every PUT replaces both the heart and the stars. */
    private class Server(vararg items: TrackPreference, val reads: Int = 200) {
        val items = items.toMutableList()
        var writes = 0
        val api: MusicApi = Retrofit.Builder().baseUrl("http://server.test/").addConverterFactory(GsonConverterFactory.create())
            .client(OkHttpClient.Builder().addInterceptor { chain ->
                val request = chain.request()
                assertEquals("/api/track-preferences", request.url.encodedPath)
                if (request.method == "PUT") {
                    assertEquals("ana", request.header("X-Music-Owner"))
                    val sent = Gson().fromJson(JsonParser.parseString(Buffer().also { request.body!!.writeTo(it) }.readUtf8()), TrackPreference::class.java)
                    writes++
                    this.items.removeAll { it.track.sourceId == sent.track.sourceId }
                    this.items += sent
                }
                val answer = if (request.method == "PUT") "{}" else Gson().toJson(TrackPreferences(this.items))
                Response.Builder().request(request).protocol(Protocol.HTTP_1_1).message("")
                    .code(if (request.method == "PUT") 200 else reads)
                    .body(answer.toResponseBody("application/json".toMediaType())).build()
            }.build()).build().create(MusicApi::class.java)

        fun of(track: MusicTrack) = items.single { it.track.sourceId == track.sourceId }
    }

    @Test fun `the heart of the car keeps the stars given on the phone`() = runBlocking {
        val server = Server(TrackPreference(other, true, 3), TrackPreference(song, true, 5))
        server.api.likeOutside("ana", song, true)
        assertEquals(TrackPreference(song, true, 5), server.of(song))
        server.api.likeOutside("ana", song, false)
        assertEquals(TrackPreference(song, false, 5), server.of(song))
        assertEquals(TrackPreference(other, true, 3), server.of(other))
    }

    @Test fun `a song without preferences starts with no stars`() = runBlocking {
        val server = Server(TrackPreference(other, true, 3))
        server.api.likeOutside("ana", song, true)
        assertEquals(TrackPreference(song, true, 0), server.of(song))
    }

    @Test fun `nothing is saved when the preferences cannot be read`() = runBlocking {
        val server = Server(TrackPreference(song, true, 5), reads = 503)
        assertTrue(runCatching { server.api.likeOutside("ana", song, false) }.isFailure)
        assertEquals(0, server.writes)
        assertEquals(TrackPreference(song, true, 5), server.of(song))
    }
}
