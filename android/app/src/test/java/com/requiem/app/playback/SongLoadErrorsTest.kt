package com.requiem.app.playback

import org.junit.Assert.*
import org.junit.Test

class SongLoadErrorsTest {
    /** Requests in all, and the milliseconds from the first to the last, while the answer is always [status]. */
    private fun asked(status: Int, sounding: Boolean, retryAfterMs: Long? = null): Pair<Int, Long> {
        var requests = 1
        var at = 0L
        while (requests < 100) {
            at += SongLoadErrors.wait(status, requests, sounding, retryAfterMs) ?: break
            requests++
        }
        return requests to at
    }

    @Test fun aRefusedSongIsAskedForOnce() {
        for (status in listOf(400, 401, 403, 404, 410, 416)) for (sounding in listOf(true, false)) {
            assertEquals(1 to 0L, asked(status, sounding))
        }
    }

    @Test fun aPassingAnswerIsAskedForFourTimesAtMost() {
        for (status in listOf(408, 429, 500, 502, 503, 504)) {
            assertEquals(SongLoadErrors.TRIES to 8_000L, asked(status, sounding = false))
            // Loaded ahead: ExoPlayer had no limit there.
            assertEquals(SongLoadErrors.TRIES to 28_000L, asked(status, sounding = true))
        }
    }

    @Test fun theServerSaysWhen() {
        assertEquals(4 to 11_000L, asked(503, sounding = false, retryAfterMs = 3_000))
        assertEquals(3_000L, SongLoadErrors.wait(503, 1, sounding = false, retryAfterMs = 3_000))
        assertEquals(5_000L, SongLoadErrors.wait(503, 3, sounding = false, retryAfterMs = 3_000))
        // YouTube limits requests for a minute: asking before changes nothing, and the next song may be there.
        assertEquals(1 to 0L, asked(503, sounding = false, retryAfterMs = 60_000))
        assertEquals(1 to 0L, asked(503, sounding = true, retryAfterMs = 60_000))
    }

    @Test fun retryAfterIsReadWhateverItsCase() {
        assertEquals(7_000L, SongLoadErrors.retryAfterMs(mapOf("retry-after" to listOf("7"))))
        assertEquals(7_000L, SongLoadErrors.retryAfterMs(mapOf("Retry-After" to listOf(" 7 "))))
        for (odd in listOf("Wed, 21 Oct 2026 07:28:00 GMT", "-1", "99999999999999999999", ""))
            assertNull(odd, SongLoadErrors.retryAfterMs(mapOf("Retry-After" to listOf(odd))))
        assertNull(SongLoadErrors.retryAfterMs(emptyMap()))
    }

    @Test fun eachRequestSaysWhichTryItIs() {
        val song = "https://music.example.org/api/preview/aaaaaaaaaaa"
        assertEquals(1, SongTries.next(song))
        SongTries.failed(song, 1)
        SongTries.failed(song, 2)
        assertEquals(3, SongTries.next(song))
        assertEquals(1, SongTries.next("$song-other"))
        SongTries.ended(song)
        assertEquals(1, SongTries.next(song))
    }
}
