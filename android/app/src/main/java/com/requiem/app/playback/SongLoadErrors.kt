package com.requiem.app.playback

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy.LoadErrorInfo

/**
 * What to do when the server answers a song with an error, for the song playing and for the one loaded ahead.
 *
 * ExoPlayer asks again after any answer: four times for what plays, without end for what is loaded ahead. With
 * [PlaybackRecovery] on top, a song that no longer existed cost 16 requests and 29 seconds of silence (02-01-2027).
 * So the answer decides, here only: a 4xx is final (but 408 and 429), anything else is asked for [TRIES] times at
 * most. A connection that breaks stays as it was: ExoPlayer's own tries and then [PlaybackRecovery].
 */
@UnstableApi
internal class SongLoadErrors : DefaultLoadErrorHandlingPolicy(), Player.Listener {
    /** A song is sounding: what failed is what comes after, and there is time. Written on the main thread. */
    @Volatile private var sounding = false
    /** Media3's loads that failed and go on, with what they ask for. */
    private val loads = HashMap<Long, String>()

    override fun onPlaybackStateChanged(state: Int) { sounding = state == Player.STATE_READY }

    override fun getRetryDelayMsFor(info: LoadErrorInfo): Long {
        val address = info.loadEventInfo.dataSpec.uri.toString()
        loads[info.loadEventInfo.loadTaskId] = address
        SongTries.failed(address, info.errorCount)
        val answer = generateSequence<Throwable>(info.exception) { it.cause }.take(8)
            .filterIsInstance<HttpDataSource.InvalidResponseCodeException>().firstOrNull()
            ?: return super.getRetryDelayMsFor(info)
        return wait(answer.responseCode, info.errorCount, sounding, retryAfterMs(answer.headerFields)) ?: C.TIME_UNSET
    }

    override fun onLoadTaskConcluded(loadTaskId: Long) { loads.remove(loadTaskId)?.let(SongTries::ended) }

    companion object {
        const val TRIES = 4
        /** Somebody is waiting for this song: eight seconds in all. */
        private val WAITING = listOf(1_000L, 2_000L, 5_000L)
        /** There is song in hand (30 s on mobile data): as long as a server takes to restart. */
        private val AHEAD = listOf(2_000L, 8_000L, 18_000L)

        /** An answer that another request may change. */
        fun passing(status: Int): Boolean = status >= 500 || status == 408 || status == 429

        /** Milliseconds until the next request after [errors] of them, or null when there is none. */
        fun wait(status: Int, errors: Int, sounding: Boolean, retryAfterMs: Long? = null): Long? {
            if (!passing(status)) return null
            val delays = if (sounding) AHEAD else WAITING
            val own = delays.getOrNull(errors - 1) ?: return null
            if (retryAfterMs == null) return own
            // The server knows when: later than we would wait, there is no point in asking before.
            return if (retryAfterMs > delays.last()) null else maxOf(own, retryAfterMs)
        }

        fun retryAfterMs(headers: Map<String, List<String>>): Long? = headers.entries
            .firstOrNull { it.key.equals("Retry-After", ignoreCase = true) }
            ?.value?.firstOrNull()?.trim()?.toLongOrNull()?.takeIf { it in 0..86_400 }?.times(1000)
    }
}

/** Which try of a song each request is, for the server's log ([HEADER]). Any thread. */
internal object SongTries {
    const val HEADER = "X-Requiem-Intento"
    private val errors = HashMap<String, Int>()

    @Synchronized fun failed(address: String, count: Int) {
        if (errors.size >= 32) errors.clear()
        errors[address] = count
    }

    @Synchronized fun ended(address: String) { errors.remove(address) }

    /** 1 for the first. */
    @Synchronized fun next(address: String): Int = (errors[address] ?: 0) + 1
}
