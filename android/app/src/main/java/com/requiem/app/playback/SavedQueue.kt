package com.requiem.app.playback

import com.google.gson.Gson
import com.requiem.app.data.api.Song

/** The queue as versions before Requiem Core kept it. Only read, once, after updating (PlaybackSession). */
data class SavedQueue(
    val songs: List<Song>,
    val currentIndex: Int,
    val positionMs: Long,
    /** Positions of the songs queued by hand, so they keep their turn. */
    val handPicked: Set<Int> = emptySet(),
) {
    // The single `song` of much older builds is not read.
    private data class Payload(
        val songs: List<Song>? = null,
        val currentIndex: Int = 0,
        val positionMs: Long = 0,
        val handPicked: List<Int>? = null,
    )

    companion object {
        /** Returns null when there's nothing usable to restore. */
        fun parse(json: String?, gson: Gson): SavedQueue? {
            if (json.isNullOrBlank()) return null
            val payload = try {
                gson.fromJson(json, Payload::class.java)
            } catch (_: Exception) {
                null
            } ?: return null
            val songs = payload.songs?.takeIf { it.isNotEmpty() } ?: return null
            return SavedQueue(
                songs = songs,
                currentIndex = payload.currentIndex.coerceIn(0, songs.size - 1),
                positionMs = payload.positionMs.coerceAtLeast(0L),
                handPicked = payload.handPicked.orEmpty().filterTo(HashSet()) { it in songs.indices },
            )
        }
    }
}
