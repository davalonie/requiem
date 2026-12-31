package com.requiem.app.offline

import org.junit.Assert.assertEquals
import org.junit.Test

class OfflineProgressMathTest {
    private val keys = listOf("a", "b", "c", "d")

    @Test
    fun `the bytes decide, not the record`() {
        assertEquals(SongCopy.DONE, songCopy(DownloadStates.QUEUED, whole = true))
        assertEquals(SongCopy.DONE, songCopy(null, whole = true))
        assertEquals(SongCopy.FAILED, songCopy(DownloadStates.COMPLETED, whole = false))
        assertEquals(SongCopy.FAILED, songCopy(DownloadStates.FAILED, whole = false))
        assertEquals(SongCopy.COMING, songCopy(DownloadStates.DOWNLOADING, whole = false))
        assertEquals(SongCopy.COMING, songCopy(null, whole = false))
    }

    @Test
    fun `counts whole, failed and still coming`() {
        val p = collectionProgress(keys, mapOf("a" to SongCopy.DONE, "b" to SongCopy.FAILED, "d" to SongCopy.DONE))
        assertEquals(OfflineProgress(done = 2, total = 4, failed = 1, running = true), p)
        assertEquals(false, p.complete)
        assertEquals(true, collectionProgress(keys, keys.associateWith { SongCopy.DONE }).complete)
    }

    @Test
    fun `asks only for what is missing and nothing is bringing`() {
        val states = mapOf("a" to DownloadStates.QUEUED, "b" to DownloadStates.FAILED, "c" to DownloadStates.COMPLETED)
        assertEquals(listOf("b", "d"), songsToAsk(keys + "d", states, whole = setOf("c")))
        assertEquals(listOf("b", "c", "d"), songsToAsk(keys, states, whole = emptySet()))
    }

    @Test
    fun `the end of a download is told once`() {
        val coming = OfflineProgress(1, 2, 0, running = true)
        val whole = OfflineProgress(2, 2, 0, running = false)
        assertEquals(true, downloadNews(coming, whole))
        assertEquals(false, downloadNews(coming, OfflineProgress(1, 2, 1, running = false)))
        assertEquals(null, downloadNews(whole, whole))
        assertEquals(null, downloadNews(null, whole))
        assertEquals(null, downloadNews(coming, coming))
    }
}
