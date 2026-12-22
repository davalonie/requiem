package com.requiem.app.playback

import android.net.Uri
import android.os.Bundle
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.Timeline
import androidx.media3.common.Tracks
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.requiem.app.core.PlaybackHost
import com.requiem.app.core.PlaybackView
import com.requiem.app.data.api.Song

/**
 * The player the car, the notification, the headset and the watch see (#67): the whole queue in the order Core plays
 * it. Whatever they ask becomes a command for Core, so a press in the car and one on the phone follow the same path.
 * The sound is ExoPlayer's (CoreEngine), which knows only the current song and the next.
 */
@UnstableApi
class CorePlayer(
    private val exo: ExoPlayer,
    private val host: PlaybackHost,
    private val item: (Song) -> MediaItem,
    private val songOf: (MediaItem) -> Song,
    private val message: (PlaybackView) -> String,
    private val shuffleChosen: (Boolean) -> Unit,
    /** After the headphones or the car went away, a Play from outside is not obeyed until the person asks here. */
    private val mayPlay: () -> Boolean,
) : SimpleBasePlayer(Looper.getMainLooper()) {
    private var timeline: QueueTimeline? = null
    private var items: List<MediaItem> = emptyList()
    private var itemsOf: List<Song>? = null

    fun changed() = invalidateState()

    override fun getState(): State {
        val view = host.view
        val builder = State.Builder().setAvailableCommands(COMMANDS)
            .setAudioAttributes(exo.audioAttributes).setVolume(exo.volume)
            .setShuffleModeEnabled(view.shuffle)
            .setRepeatMode(when (view.repeat) {
                "one" -> Player.REPEAT_MODE_ONE
                "all" -> Player.REPEAT_MODE_ALL
                else -> Player.REPEAT_MODE_OFF
            })
        val shown = timeline(view)
        if (shown.windowCount == 0) return builder.setPlaybackState(Player.STATE_IDLE).build()
        val index = if (view.preview != null) 0 else view.currentIndex.coerceAtLeast(0)
        val live = view.playback in SOUNDING || view.preview != null
        val paused = view.playback == "paused" && view.playWhenReady && view.preview == null
        builder.setPlaylist(shown, Tracks.EMPTY, shown.items[index].mediaMetadata)
            .setCurrentMediaItemIndex(index)
            .setPlayWhenReady(view.playWhenReady || view.preview != null, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setPlaybackSuppressionReason(if (paused) Player.PLAYBACK_SUPPRESSION_REASON_TRANSIENT_AUDIO_FOCUS_LOSS
                else Player.PLAYBACK_SUPPRESSION_REASON_NONE)
            .setPlaybackState(when {
                view.preview != null -> if (exo.playbackState == Player.STATE_BUFFERING) Player.STATE_BUFFERING else Player.STATE_READY
                view.playback == "loading" || view.playback == "buffering" -> Player.STATE_BUFFERING
                view.playback == "ended" -> Player.STATE_ENDED
                view.playback == "failed" -> Player.STATE_IDLE
                else -> Player.STATE_READY
            })
            .setIsLoading(live && exo.isLoading)
        if (view.playback == "failed" && view.preview == null) {
            builder.setPlayerError(PlaybackException(message(view), null, PlaybackException.ERROR_CODE_UNSPECIFIED))
        }
        if (live && exo.mediaItemCount > 0) {
            builder.setContentPositionMs { exo.currentPosition.coerceAtLeast(0) }
                .setContentBufferedPositionMs { exo.bufferedPosition.coerceAtLeast(0) }
                .setTotalBufferedDurationMs { exo.totalBufferedDuration.coerceAtLeast(0) }
        } else {
            builder.setContentPositionMs(view.positionMs)
                .setContentBufferedPositionMs { view.positionMs }.setTotalBufferedDurationMs { 0 }
        }
        return builder.build()
    }

    /** The same object while the queue, its order and the length of the song playing do not change: it can be long. */
    private fun timeline(view: PlaybackView): QueueTimeline {
        val queue = view.preview?.let(::listOf) ?: view.queue
        if (queue !== itemsOf && queue != itemsOf) {
            items = queue.mapIndexed { i, song -> item(song).inEntry(if (view.preview != null) PREVIEW else view.entries[i].entryId) }
        }
        itemsOf = queue
        val order = if (view.preview != null) listOf(0) else view.order
        val index = if (view.preview != null) 0 else view.currentIndex
        val duration = if (view.preview != null) null else view.durationMs
        timeline?.let { if (it.items === items && it.order === order && it.current == index && it.durationMs == duration) return it }
        return QueueTimeline(items, order, index, duration).also { timeline = it }
    }

    // ── What they ask ─────────────────────────────────────────────────────────

    private fun ask(type: String, vararg fields: Pair<String, Any?>): ListenableFuture<*> {
        host.command(type, *fields, origin = "mediaButton")
        return DONE
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> =
        if (playWhenReady && !mayPlay()) DONE else ask(if (playWhenReady) "play" else "pause")

    /** A song is loaded when Core says so. */
    override fun handlePrepare(): ListenableFuture<*> = DONE

    override fun handleStop() = ask("stop")

    /** The service releases ExoPlayer; the session stays for the next start. */
    override fun handleRelease(): ListenableFuture<*> = DONE

    override fun handleSetRepeatMode(repeatMode: Int) = ask("setRepeat", "mode" to when (repeatMode) {
        Player.REPEAT_MODE_ONE -> "one"
        Player.REPEAT_MODE_ALL -> "all"
        else -> "off"
    })

    override fun handleSetShuffleModeEnabled(shuffleModeEnabled: Boolean): ListenableFuture<*> {
        shuffleChosen(shuffleModeEnabled)
        return ask("setShuffle", "mode" to if (shuffleModeEnabled) PlaybackHost.SHUFFLE else "off")
    }

    /**
     * Next and previous are Core's: at the end of the queue Next waits for similar songs, and Previous restarts the
     * song or goes back. They name the song they saw, so a press racing the end of a song never advances twice.
     */
    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        val view = host.view
        val seen = view.entries.getOrNull(view.currentIndex)?.entryId
        return when (seekCommand) {
            Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> ask("next", "expectedCurrent" to seen)
            Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> ask("previous", "expectedCurrent" to seen)
            else -> {
                val second = if (positionMs == C.TIME_UNSET) 0 else positionMs.coerceAtLeast(0)
                if (mediaItemIndex != C.INDEX_UNSET && mediaItemIndex != view.currentIndex) {
                    val target = view.entries.getOrNull(mediaItemIndex) ?: return DONE
                    ask("skipTo", "entryId" to target.entryId)
                    if (second == 0L) return DONE
                }
                ask("seek", "positionMs" to second)
            }
        }
    }

    /** A list from the car or a queue to go on with. The one already here is not started again. */
    override fun handleSetMediaItems(mediaItems: List<MediaItem>, startIndex: Int, startPositionMs: Long): ListenableFuture<*> {
        val view = host.view
        val index = if (startIndex == C.INDEX_UNSET) 0 else startIndex
        val second = if (startPositionMs == C.TIME_UNSET) 0 else startPositionMs.coerceAtLeast(0)
        val here = mediaItems.isNotEmpty() && mediaItems.size == view.entries.size &&
            mediaItems.indices.all { mediaItems[it].entry() == view.entries[it].entryId }
        when {
            mediaItems.isEmpty() -> host.clear()
            here -> if (index != view.currentIndex) return handleSeek(index, second, Player.COMMAND_SEEK_TO_MEDIA_ITEM)
            else -> host.replace(mediaItems.map(songOf), index, play = view.playWhenReady, positionMs = second)
        }
        return DONE
    }

    override fun handleAddMediaItems(index: Int, mediaItems: List<MediaItem>): ListenableFuture<*> {
        val tracks = mediaItems.map { host.known(songOf(it)) }
        return ask(if (index >= host.view.queue.size) "append" else "playNext", "tracks" to tracks)
    }

    override fun handleRemoveMediaItems(fromIndex: Int, toIndex: Int): ListenableFuture<*> {
        val entries = host.view.entries
        if (fromIndex == 0 && toIndex >= entries.size) { host.clear(); return DONE }
        return ask("remove", "entryIds" to entries.subList(fromIndex, toIndex.coerceAtMost(entries.size)).map { it.entryId })
    }

    companion object {
        private val DONE: ListenableFuture<*> = Futures.immediateVoidFuture()
        private const val PREVIEW = "preview"
        private val SOUNDING = setOf("loading", "buffering", "playing", "paused", "interrupted")

        val COMMANDS: Player.Commands = Player.Commands.Builder().addAll(
            Player.COMMAND_PLAY_PAUSE, Player.COMMAND_PREPARE, Player.COMMAND_STOP, Player.COMMAND_RELEASE,
            Player.COMMAND_SEEK_TO_DEFAULT_POSITION, Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
            Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM, Player.COMMAND_SEEK_TO_PREVIOUS,
            Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM, Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_MEDIA_ITEM,
            Player.COMMAND_SEEK_BACK, Player.COMMAND_SEEK_FORWARD, Player.COMMAND_SET_SHUFFLE_MODE,
            Player.COMMAND_SET_REPEAT_MODE, Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_GET_TIMELINE,
            Player.COMMAND_GET_METADATA, Player.COMMAND_SET_MEDIA_ITEM, Player.COMMAND_CHANGE_MEDIA_ITEMS,
            Player.COMMAND_GET_AUDIO_ATTRIBUTES, Player.COMMAND_GET_VOLUME, Player.COMMAND_GET_TRACKS).build()
    }
}

private const val ENTRY = "requiem.entry"

/** Marks the item with its entry of Core's queue, so the same song twice is told apart. */
fun MediaItem.inEntry(entryId: String): MediaItem = buildUpon().setMediaMetadata(mediaMetadata.buildUpon().setExtras(
    Bundle(mediaMetadata.extras ?: Bundle()).apply { putString(ENTRY, entryId) }).build()).build()

private fun MediaItem.entry(): String? = mediaMetadata.extras?.getString(ENTRY)

/** Core's queue as Media3 reads it: the list for the screens, the play order for Next and Previous. */
@UnstableApi
class QueueTimeline(val items: List<MediaItem>, val order: List<Int>, val current: Int, val durationMs: Long?) : Timeline() {
    private val place = IntArray(items.size) { -1 }.also { at -> order.forEachIndexed { i, item -> at[item] = i } }
    private val uids = items.mapIndexed { i, item -> item.entry() ?: "$i" }
    private val indices = uids.withIndex().associate { (i, uid) -> uid to i }

    override fun getWindowCount() = items.size
    override fun getPeriodCount() = items.size
    override fun getUidOfPeriod(periodIndex: Int): Any = uids[periodIndex]
    override fun getIndexOfPeriod(uid: Any): Int = indices[uid] ?: C.INDEX_UNSET

    private fun durationUs(index: Int): Long {
        val known = if (index == current) durationMs else null
        val ms = known ?: items[index].mediaMetadata.extras?.getInt("duration")?.takeIf { it > 0 }?.times(1000L)
        return ms?.times(1000) ?: C.TIME_UNSET
    }

    override fun getWindow(windowIndex: Int, window: Window, defaultPositionProjectionUs: Long): Window =
        window.set(uids[windowIndex], items[windowIndex], null, C.TIME_UNSET, C.TIME_UNSET, C.TIME_UNSET, true, false, null,
            0, durationUs(windowIndex), windowIndex, windowIndex, 0)

    override fun getPeriod(periodIndex: Int, period: Period, setIds: Boolean): Period =
        period.set(if (setIds) uids[periodIndex] else null, if (setIds) uids[periodIndex] else null, periodIndex, durationUs(periodIndex), 0)

    override fun getFirstWindowIndex(shuffleModeEnabled: Boolean): Int = when {
        items.isEmpty() -> C.INDEX_UNSET
        shuffleModeEnabled -> order.first()
        else -> 0
    }

    override fun getLastWindowIndex(shuffleModeEnabled: Boolean): Int = when {
        items.isEmpty() -> C.INDEX_UNSET
        shuffleModeEnabled -> order.last()
        else -> items.size - 1
    }

    override fun getNextWindowIndex(windowIndex: Int, repeatMode: Int, shuffleModeEnabled: Boolean): Int = when {
        repeatMode == Player.REPEAT_MODE_ONE -> windowIndex
        windowIndex == getLastWindowIndex(shuffleModeEnabled) ->
            if (repeatMode == Player.REPEAT_MODE_ALL) getFirstWindowIndex(shuffleModeEnabled) else C.INDEX_UNSET
        shuffleModeEnabled -> order[place[windowIndex] + 1]
        else -> windowIndex + 1
    }

    override fun getPreviousWindowIndex(windowIndex: Int, repeatMode: Int, shuffleModeEnabled: Boolean): Int = when {
        repeatMode == Player.REPEAT_MODE_ONE -> windowIndex
        windowIndex == getFirstWindowIndex(shuffleModeEnabled) ->
            if (repeatMode == Player.REPEAT_MODE_ALL) getLastWindowIndex(shuffleModeEnabled) else C.INDEX_UNSET
        shuffleModeEnabled -> order[place[windowIndex] - 1]
        else -> windowIndex - 1
    }
}

/** The song as the car and the notification show it, with what the interface needs to rebuild it. */
@UnstableApi
fun mediaItemOf(song: Song, mediaId: String, artwork: String, musicTrack: String): MediaItem = MediaItem.Builder()
    .setMediaId(mediaId)
    .setMediaMetadata(MediaMetadata.Builder().setIsBrowsable(false).setIsPlayable(true)
        .setTitle(song.title).setArtist(song.artist).setAlbumTitle(song.album ?: "")
        .setArtworkUri(artwork.ifBlank { null }?.let(Uri::parse))
        .setExtras(Bundle().apply {
            putString("coverArt", song.coverArt); putInt("duration", song.duration); putString("starred", song.starred)
            putString("albumId", song.albumId); putString("artistId", song.artistId); putString("musicTrack", musicTrack)
        }).build())
    .build()
