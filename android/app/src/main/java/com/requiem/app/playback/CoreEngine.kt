package com.requiem.app.playback

import android.os.SystemClock
import android.util.Log
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import com.requiem.app.core.Engine
import com.requiem.app.core.PlaybackHost
import com.requiem.app.data.api.Song
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * ExoPlayer as Requiem Core's player (#67). It holds the song playing and the one Core said comes next, nothing
 * else: the queue lives in Core. Each item carries the load it belongs to, so a late answer never moves the wrong
 * song. Main thread only.
 */
@UnstableApi
class CoreEngine(
    private val player: ExoPlayer,
    private val host: PlaybackHost,
    private val scope: CoroutineScope,
    private val source: (Song) -> MediaItem,
    /** Whether Android and the audio output let a song start now; false leaves it paused. */
    private val mayStart: () -> Boolean,
    private val online: () -> Boolean,
    /** The server cannot be reached: runs before Core hears of the failure, so it can look for songs on the phone. */
    private val unreachable: suspend () -> Unit,
    private val refused: (HttpDataSource.InvalidResponseCodeException) -> Unit,
    /** A song ended by itself, already told to Core. */
    private val songEnded: () -> Unit,
    private val changed: () -> Unit,
) : Engine, Player.Listener {
    private val recovery = PlaybackRecovery()
    private var recoveryJob: Job? = null
    private var ticker: Job? = null
    private var ready: String? = null

    /** The connection was lost and the same song is being tried again. */
    var reconnecting = false
        private set(value) { if (field != value) { field = value; changed() } }

    init { player.addListener(this) }

    fun release() {
        recoveryJob?.cancel(); ticker?.cancel()
        player.removeListener(this)
    }

    // ── What Core asks ────────────────────────────────────────────────────────

    override fun load(loadId: String, song: Song, positionMs: Long, play: Boolean) {
        begin()
        val prepared = indexOf(loadId)
        if (prepared == C.INDEX_UNSET) player.setMediaItem(source(song).loadedAs(loadId), positionMs)
        else {
            player.seekTo(prepared, positionMs)
            if (prepared > 0) player.removeMediaItems(0, prepared)
        }
        if (player.playbackState == Player.STATE_IDLE) player.prepare()
        start(loadId, play)
    }

    /** Ten seconds from the middle of the song, over the queue. */
    override fun preview(loadId: String, song: Song, limitMs: Long) {
        begin()
        val from = (song.duration * 500L - limitMs / 2).coerceAtLeast(0)
        player.setMediaItem(source(song).loadedAs(loadId).buildUpon()
            .setClippingConfiguration(MediaItem.ClippingConfiguration.Builder()
                .setStartPositionMs(from).setEndPositionMs(from + limitMs).build()).build())
        if (player.playbackState == Player.STATE_IDLE) player.prepare()
        start(loadId, true)
    }

    override fun preload(loadId: String, song: Song) {
        val current = player.currentMediaItemIndex
        if (player.mediaItemCount == 0) return
        if (player.mediaItemCount > current + 1) player.removeMediaItems(current + 1, player.mediaItemCount)
        player.addMediaItem(source(song).loadedAs(loadId))
    }

    override fun cancelPreload(loadId: String) {
        val index = indexOf(loadId)
        if (index > player.currentMediaItemIndex) player.removeMediaItem(index)
    }

    override fun play(loadId: String) {
        if (loadId != currentLoad()) return
        if (player.playbackState == Player.STATE_IDLE) player.prepare() // After a failure play() alone does nothing.
        start(loadId, true)
    }

    override fun pause(loadId: String) {
        recoveryJob?.cancel()
        reconnecting = false
        val answered = player.playWhenReady
        player.pause()
        if (!answered) report("paused") // Already silent: the player has no change to tell.
    }

    override fun seek(loadId: String, positionMs: Long) {
        if (loadId == currentLoad()) player.seekTo(positionMs)
    }

    override fun stop() {
        begin()
        player.stop()
        player.clearMediaItems()
    }

    /** The second sounding and what is loaded ahead, or null with nothing loaded. */
    fun progress(): PlaybackProgress? {
        if (player.mediaItemCount == 0 || player.playbackState == Player.STATE_IDLE) return null
        val duration = player.duration.takeIf { it != C.TIME_UNSET && it > 0 } ?: return null
        return PlaybackProgress(player.currentPosition.coerceAtLeast(0), duration, player.bufferedPosition.coerceAtLeast(0))
    }

    override fun position(loadId: String): Long? =
        if (loadId == currentLoad() && player.playbackState != Player.STATE_IDLE) player.currentPosition.coerceAtLeast(0) else null

    private fun begin() {
        recoveryJob?.cancel()
        reconnecting = false
        ready = null
    }

    private fun start(loadId: String, play: Boolean) {
        if (play && !mayStart()) {
            player.pause()
            host.player("interrupted", loadId, "reason" to "noisy")
        } else player.playWhenReady = play
    }

    private fun currentLoad(): String? = player.currentMediaItem?.loadId()

    private fun indexOf(loadId: String): Int =
        (0 until player.mediaItemCount).firstOrNull { player.getMediaItemAt(it).loadId() == loadId } ?: C.INDEX_UNSET

    // ── What really happened ──────────────────────────────────────────────────

    private fun report(type: String) {
        host.player(type, currentLoad() ?: return, "positionMs" to player.currentPosition.coerceAtLeast(0))
    }

    override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
        if (reason != Player.MEDIA_ITEM_TRANSITION_REASON_AUTO) return
        val to = mediaItem?.loadId() ?: return
        ready = to
        if (player.currentMediaItemIndex > 0) player.removeMediaItems(0, player.currentMediaItemIndex)
        host.player("transitioned", to)
        reportDuration(to)
        if (player.isPlaying) report("playing")
        songEnded()
    }

    override fun onPlaybackStateChanged(state: Int) {
        val load = currentLoad() ?: return
        when (state) {
            Player.STATE_READY -> reportDuration(load)
            Player.STATE_BUFFERING -> if (player.playWhenReady && ready == load) report("buffering")
            Player.STATE_ENDED -> { host.player("ended", load); songEnded() }
            else -> Unit
        }
    }

    private fun reportDuration(load: String) {
        if (player.playbackState != Player.STATE_READY) return
        ready = load
        val duration = player.duration.takeIf { it != C.TIME_UNSET && it > 0 }
        host.player("ready", load, *listOfNotNull(duration?.let { "durationMs" to it }).toTypedArray())
    }

    override fun onIsPlayingChanged(isPlaying: Boolean) {
        ticker?.cancel()
        if (isPlaying) {
            reconnecting = false
            recovery.onPlaying(SystemClock.elapsedRealtime())
            report("playing")
            ticker = scope.launch { while (isActive) { delay(PROGRESS_MS); report("progress") } }
        } else if (player.playWhenReady && player.playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE) {
            report("paused") // Another app speaks for a moment: ExoPlayer goes on by itself afterwards.
        }
    }

    override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
        if (playWhenReady) return
        val load = currentLoad() ?: return
        when (reason) {
            Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS -> lost(load, "focus")
            Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY -> lost(load, "noisy")
            else -> if (player.playbackState != Player.STATE_ENDED) report("paused")
        }
    }

    /** The headphones or the car went away: silence, at this very second. */
    fun routeLost() {
        recoveryJob?.cancel()
        reconnecting = false
        val load = currentLoad() ?: return
        val playing = player.playWhenReady
        player.pause()
        if (playing) lost(load, "noisy")
    }

    private fun lost(load: String, reason: String) {
        report("progress")
        host.player("interrupted", load, "reason" to reason)
    }

    /**
     * A lost connection is tried again from the same second, a few times, before Core hears of it
     * (PlaybackRecovery). Anything else goes to Core at once, which moves on to the next song: an answer of the
     * server was already asked for again, if it was worth it, before the player stopped (SongLoadErrors).
     */
    override fun onPlayerError(error: PlaybackException) {
        val load = currentLoad() ?: return
        val http = error.cause as? HttpDataSource.InvalidResponseCodeException
        if (http?.responseCode == 401) refused(http)
        val again = PlaybackRecovery.retryable(error.errorCode, http?.responseCode)
        val wait = recovery.onError(load, error.errorCode, http?.responseCode, player.playWhenReady, false,
            SystemClock.elapsedRealtime(), online())
        Log.w(TAG, "error code=${error.errorCodeName} http=${http?.responseCode ?: "-"} pos=${player.currentPosition / 1000}s retry_ms=${wait ?: "-"} online=${online()}")
        recoveryJob?.cancel()
        report("progress")
        // Paused, a lost connection is nobody's problem yet: Play prepares the same second again.
        if (again && !player.playWhenReady) return
        recoveryJob = scope.launch {
            if (wait != null) {
                reconnecting = true
                delay(wait)
                if (currentLoad() == load && player.playerError != null) player.prepare()
                return@launch
            }
            // The server answers but not with this song, or it does not answer at all.
            if (again && http == null) unreachable()
            reconnecting = false
            // Tried enough here: Core goes on with the next song, or waits at this one.
            if (currentLoad() == load) host.player("error", load, "code" to code(error, http?.responseCode), "retryable" to false)
        }
    }

    companion object {
        const val PROGRESS_MS = 1_000L
        private const val TAG = "RequiemPlayback"

        /** The contract's name of a failure; the sentence shown is chosen by the interface. */
        fun code(error: PlaybackException, status: Int?): String = when {
            status == 401 -> "sessionExpired"
            status == 404 -> "trackUnavailable"
            status != null -> "sourceUnavailable"
            PlaybackRecovery.retryable(error.errorCode, status) -> "networkUnavailable"
            error.errorCode / 1000 == 3 || error.errorCode / 1000 == 4 -> "decodeFailed"
            else -> "sourceUnavailable"
        }
    }
}

private fun MediaItem.loadedAs(loadId: String): MediaItem = buildUpon().setTag(loadId).build()

private fun MediaItem.loadId(): String? = localConfiguration?.tag as? String
