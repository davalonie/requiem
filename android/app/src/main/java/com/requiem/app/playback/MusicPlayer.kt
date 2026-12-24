package com.requiem.app.playback

import com.requiem.app.t
import android.content.ComponentName
import android.content.Context
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.MoreExecutors
import com.requiem.app.core.CoreError
import com.requiem.app.core.PlaybackHost
import com.requiem.app.core.PlaybackView
import com.requiem.app.data.api.Song
import com.requiem.app.data.repository.LibraryRepository
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.PlaybackSettings
import com.requiem.app.homelab.PlaylistContext
import com.requiem.app.homelab.checked
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import javax.inject.Inject
import javax.inject.Singleton

enum class RepeatMode { OFF, ONE, ALL }

/** Active sleep timer: pause at [endsAtMs] (epoch), or when the current track ends. */
data class SleepTimer(val endsAtMs: Long? = null, val atTrackEnd: Boolean = false) {
    val isActive: Boolean get() = endsAtMs != null || atTrackEnd
}

data class PlaybackProgress(val positionMs: Long, val durationMs: Long, val bufferedMs: Long = 0L)

/**
 * What the interface asks of the music and what it sees (#67). The queue and every decision about it are Requiem
 * Core's (PlaybackSession); here each press becomes a command and the session's state becomes flows.
 */
@Singleton
class MusicPlayer @Inject constructor(
    @ApplicationContext context: Context,
    private val libraryRepo: LibraryRepository,
    private val prefs: PreferencesRepository,
    val routeGuard: RoutePauseGuard,
    private val musicApi: MusicApi,
    private val session: PlaybackSession,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val host: PlaybackHost get() = session.host
    private var progressJob: Job? = null
    /** Keeps the service, and with it the player, alive while the app is open. */
    private val connection = MediaController.Builder(context,
        SessionToken(context, ComponentName(context, PlaybackService::class.java))).buildAsync()
    /** What was asked before the service had its player. Only the last one: each replaces the queue. */
    private var pendingPlay: (() -> Unit)? = null

    // ── State flows ──────────────────────────────────────────────────────────

    private val _queue = MutableStateFlow<List<Song>>(emptyList())
    val queue: StateFlow<List<Song>> = _queue.asStateFlow()

    private val _currentIndex = MutableStateFlow(-1)
    val currentIndex: StateFlow<Int> = _currentIndex.asStateFlow()

    private val _isPlaying = MutableStateFlow(false)
    val isPlaying: StateFlow<Boolean> = _isPlaying.asStateFlow()

    private val _shuffleOn = MutableStateFlow(false)
    val shuffleOn: StateFlow<Boolean> = _shuffleOn.asStateFlow()

    private val _repeatMode = MutableStateFlow(RepeatMode.OFF)
    val repeatMode: StateFlow<RepeatMode> = _repeatMode.asStateFlow()

    private val _progress = MutableStateFlow(PlaybackProgress(0L, 0L))
    val progress: StateFlow<PlaybackProgress> = _progress.asStateFlow()

    /** The player is waiting for audio (start, seek or rebuffer), as opposed to paused. */
    private val _buffering = MutableStateFlow(false)
    val buffering: StateFlow<Boolean> = _buffering.asStateFlow()

    /** Id of the song being previewed for ten seconds, or null. One preview at a time. */
    private val _auditionId = MutableStateFlow<String?>(null)
    val auditionId: StateFlow<String?> = _auditionId.asStateFlow()

    /** Where the queue came from ("Playlist · name"), when the screen that started it said so. */
    private val _playingFrom = MutableStateFlow<String?>(null)
    val playingFrom: StateFlow<String?> = _playingFrom.asStateFlow()

    /** Id of the playlist the queue was started from, so its screen can show Pause instead of Play. */
    private val _playingPlaylistId = MutableStateFlow<String?>(null)
    val playingPlaylistId: StateFlow<String?> = _playingPlaylistId.asStateFlow()

    private var playlistContext: PlaylistContext? = null
    val playingPlaylistKind: String? get() = playlistContext?.kind

    /** Queue indices in the order they will play, so "up next" is truthful with shuffle on. */
    private val _playOrder = MutableStateFlow<List<Int>>(emptyList())
    val playOrder: StateFlow<List<Int>> = _playOrder.asStateFlow()

    /** Queue indices of the songs queued by hand that have not played yet. */
    private val _handPicked = MutableStateFlow<Set<Int>>(emptySet())
    val handPicked: StateFlow<Set<Int>> = _handPicked.asStateFlow()

    /** Ids of queue entries added automatically; the UI labels them «Musica similar». */
    private val _autoSongs = MutableStateFlow<Set<String>>(emptySet())
    val autoSongs: StateFlow<Set<String>> = _autoSongs.asStateFlow()

    private val _continueSimilar = MutableStateFlow(true)
    val continueSimilar: StateFlow<Boolean> = _continueSimilar.asStateFlow()

    /** Human-readable reason the last playback attempt failed; null once dismissed. */
    private val _playbackError = MutableStateFlow<String?>(null)
    val playbackError: StateFlow<String?> = _playbackError.asStateFlow()
    private var shownError: CoreError? = null

    fun dismissPlaybackError() { _playbackError.value = null }

    private fun show(view: PlaybackView) {
        // The car or the watch started another list: it no longer comes from the one chosen here.
        if (view.generation != ownGeneration && playlistContext != null) from(null, null, null)
        _queue.value = view.queue
        _playOrder.value = view.order
        _handPicked.value = view.handPicked
        _autoSongs.value = view.automatic
        _currentIndex.value = view.currentIndex
        _shuffleOn.value = view.shuffle
        _repeatMode.value = when (view.repeat) { "one" -> RepeatMode.ONE; "all" -> RepeatMode.ALL; else -> RepeatMode.OFF }
        _continueSimilar.value = view.continuation
        _auditionId.value = view.preview?.id
        if (view.error != shownError) {
            shownError = view.error
            _playbackError.value = view.error?.let { describePlaybackError(it, view) }
        }
        snapshotProgress()
    }

    private fun show(sound: PlaybackSession.Sound) {
        if (sound.playing && !_isPlaying.value && _auditionId.value == null) playlistContext?.let { context ->
            val owner = prefs.cachedUserId
            scope.launch { runCatching { musicApi.rememberPlaylist(owner, context) } }
        }
        if (sound.reconnecting) _playbackError.value =
            t("Se perdió la conexión con el servidor. Reintentando…", "Lost the connection to the server. Retrying…")
        else if (sound.playing) _playbackError.value = null
        _isPlaying.value = sound.playing
        _buffering.value = sound.waiting
        progressJob?.cancel()
        snapshotProgress()
        if (sound.playing) progressJob = scope.launch { while (isActive) { delay(500); snapshotProgress() } }
    }

    private fun describePlaybackError(error: CoreError, view: PlaybackView): String {
        val song = view.entries.firstOrNull { it.entryId == error.entryId }?.track
        return when (error.code) {
            "sourceUnavailable" -> if (song != null && song.source != "navidrome")
                t("El servidor no ha podido obtener esta canción de la fuente externa", "The server could not get this song from the external source")
                else t("El servidor no ha podido enviar esta canción", "The server could not send this song")
            "sessionExpired" -> t("La sesión ha caducado; vuelve a iniciar sesión", "The session expired; sign in again")
            "trackUnavailable" -> t("Esta canción ya no está en el servidor", "This song is no longer on the server")
            "networkUnavailable" -> t("Error de red; comprueba la conexión", "Network error; check the connection")
            else -> t("No se pudo reproducir esta canción", "Could not play this song")
        }
    }

    private fun snapshotProgress() {
        // Until the player has loaded the song (a queue restored when the app opens) the session knows its place.
        val view = session.view.value
        _progress.value = session.progress()
            ?: PlaybackProgress(view.positionMs, view.durationMs ?: view.current?.duration?.times(1000L) ?: 0L)
    }

    // ── Sleep timer ─────────────────────────────────────────────────────────

    private val _sleepTimer = MutableStateFlow(SleepTimer())
    val sleepTimer: StateFlow<SleepTimer> = _sleepTimer.asStateFlow()
    private var sleepJob: Job? = null

    fun setSleepTimer(minutes: Int) {
        sleepJob?.cancel()
        val endsAt = System.currentTimeMillis() + minutes * 60_000L
        _sleepTimer.value = SleepTimer(endsAtMs = endsAt)
        sleepJob = scope.launch {
            delay(minutes * 60_000L)
            host.command("pause")
            _sleepTimer.value = SleepTimer()
        }
    }

    fun setSleepAtTrackEnd() {
        sleepJob?.cancel()
        sleepJob = null
        _sleepTimer.value = SleepTimer(atTrackEnd = true)
    }

    fun cancelSleepTimer() {
        sleepJob?.cancel()
        sleepJob = null
        _sleepTimer.value = SleepTimer()
    }

    private fun songEnded() {
        if (!_sleepTimer.value.atTrackEnd) return
        host.command("pause")
        _sleepTimer.value = SleepTimer()
    }

    // ── «Continuar con musica similar» ───────────────────────────────────────

    /** Saves the per-user option. Returns false (and keeps the old value) when the server refuses. */
    suspend fun setContinueSimilar(on: Boolean): Boolean {
        val owner = prefs.cachedUserId
        val saved = runCatching { musicApi.savePlaybackSettings(owner, PlaybackSettings(on)).checked() }.isSuccess
        if (!saved || owner != prefs.cachedUserId) return false
        host.command("setContinuation", "enabled" to on)
        return true
    }

    private var lastPrepared = ""

    /**
     * Asks the server to have one external song ready (address resolved and audio in its
     * memory) before the press that is likely to come next; it is not counted as a listen.
     */
    fun prepareSource(videoId: String) {
        if (videoId.isBlank() || videoId == lastPrepared) return
        lastPrepared = videoId
        val owner = prefs.cachedUserId
        scope.launch { runCatching { musicApi.prepare(videoId, owner) } }
    }

    // ── Queue operations ─────────────────────────────────────────────────────

    /** Changes with each list started here, so one started anywhere else is told apart. */
    private var ownGeneration = 0L

    // After every field: what these flows already hold is shown at once, before the constructor ends.
    init {
        session.songEnded = ::songEnded
        session.engineReady = { pendingPlay?.let { pendingPlay = null; it() } }
        connection.addListener({ runCatching { connection.get() } }, MoreExecutors.directExecutor())
        scope.launch { session.view.collect(::show) }
        scope.launch { session.sound.collect(::show) }
        scope.launch {
            var previous = prefs.accountNamespace
            prefs.authState.collect { auth ->
                if (auth.sessionId.isBlank() || auth.namespace != previous) {
                    cancelSleepTimer()
                    from(null, null, null)
                    pendingPlay = null
                    routeGuard.disconnect()
                }
                previous = auth.namespace
            }
        }
    }

    private fun from(context: PlaylistContext?, id: String?, label: String?) {
        playlistContext = context
        _playingPlaylistId.value = id
        _playingFrom.value = label
    }

    fun playQueue(songs: List<Song>, startIndex: Int = 0, requestEpoch: Long = routeGuard.explicitPlay(),
                  playlistId: String? = null, playlistKind: String = "local", from: String? = null) {
        if (!routeGuard.permits(requestEpoch) || songs.isEmpty()) return
        if (!host.isOpen || !host.hasEngine) {
            pendingPlay = { playQueue(songs, startIndex, requestEpoch, playlistId, playlistKind, from) }
            return
        }
        session.tryServerAgain()
        from(null, null, null)
        host.replace(songs, startIndex)
        ownGeneration = host.view.generation
        from(playlistId?.let { PlaylistContext(playlistKind, it) }, playlistId, from)
    }

    /**
     * Ten seconds of a song over the queue, which stays as it was. It ends by itself or with [stopAudition]; with
     * [resumeAfter], music that was playing when it started plays again.
     */
    fun audition(song: Song, resumeAfter: Boolean = false) {
        if (!host.hasEngine) return
        routeGuard.explicitPlay()
        session.tryServerAgain()
        host.command("preview", "track" to host.known(song), "resumeAfter" to resumeAfter)
    }

    fun stopAudition(resume: Boolean = true) {
        if (session.view.value.preview == null) return
        // Pause ends the preview without going back to the music.
        host.command(if (resume) "endPreview" else "pause")
    }

    /**
     * Takes back one insertion by hand, wherever it is now, and not another copy of the same song.
     * Nothing once it has started playing (that one is the user's to skip) or is gone.
     */
    fun undoQueued(token: String) { host.command("undoQueued", "entryId" to token) }

    /** First among the songs queued by hand: right after the one playing. */
    fun playNext(song: Song): String? = queueByHand("playNext", song)

    /**
     * As in Spotify: after the song playing and the songs already queued by hand, ahead of the
     * rest of the list (and of suggestions still waiting). An empty queue just plays it.
     */
    fun addToQueue(song: Song): String? = queueByHand("enqueue", song)

    /** «Añadir al final de la cola»: after the whole list, ahead of suggestions still waiting. */
    fun addToEnd(song: Song): String? = queueByHand("append", song)

    /** The answer is what [undoQueued] takes back. */
    private fun queueByHand(command: String, song: Song): String? {
        stopAudition()
        if (session.view.value.queue.isEmpty()) {
            playQueue(listOf(song))
            return null
        }
        return host.command(command, "tracks" to listOf(host.known(song))).firstOrNull()
    }

    private fun entry(index: Int): String? = session.view.value.entries.getOrNull(index)?.entryId

    fun removeFromQueue(index: Int) {
        entry(index)?.let { host.command("remove", "entryIds" to listOf(it)) }
    }

    /** [from] takes the place of [to] in the order the songs play. */
    fun moveInQueue(from: Int, to: Int) {
        val view = session.view.value
        val moved = entry(from) ?: return
        val order = view.order
        val (start, end) = order.indexOf(from) to order.indexOf(to)
        val current = order.indexOf(view.currentIndex)
        if (from == to || start < 0 || end < 0 || end <= current) return
        // Down, it goes behind the one there; up, ahead of it.
        val after = order.getOrNull(if (start < end) end else end - 1)?.takeIf { it != view.currentIndex }?.let(::entry)
        host.command("move", "entryId" to moved, "after" to after)
    }

    /** Removes everything that would still play after the current track, in play order. */
    fun clearUpcoming() {
        val view = session.view.value
        val upcoming = view.order.drop(view.order.indexOf(view.currentIndex) + 1).mapNotNull(::entry)
        if (view.currentIndex >= 0 && upcoming.isNotEmpty()) host.command("remove", "entryIds" to upcoming)
    }

    // ── Transport controls ──────────────────────────────────────────────────

    fun togglePlayPause() {
        if (_isPlaying.value) { host.command("pause"); return }
        val epoch = routeGuard.explicitPlay()
        if (!host.hasEngine) {
            pendingPlay = { if (routeGuard.permits(epoch)) host.command("play") }
            return
        }
        session.tryServerAgain()
        host.command("play")
    }

    fun next() {
        routeGuard.explicitPlay()
        session.tryServerAgain()
        host.command("next")
    }

    fun prev() {
        routeGuard.explicitPlay()
        session.tryServerAgain()
        host.command("previous")
    }

    fun canStep(step: Int): Boolean = stepIndex(step) >= 0

    /** The queue index a swipe that way lands on (shuffle and repeat included); -1 for none (#16). */
    fun stepIndex(step: Int): Int = session.view.value.neighbour(step)

    /** The swipe over the player: that song, never the start of the same one. */
    fun step(step: Int): Boolean {
        val target = stepIndex(step)
        if (target < 0) return false
        if (step > 0) next() else jumpTo(target)
        return true
    }

    /** Jumps to a specific item in the current queue without rebuilding it. */
    fun jumpTo(index: Int) {
        val target = entry(index) ?: return
        routeGuard.explicitPlay()
        session.tryServerAgain()
        host.command("skipTo", "entryId" to target)
    }

    fun seekFraction(fraction: Float) {
        val duration = _progress.value.durationMs
        if (duration <= 0) return
        host.command("seek", "positionMs" to (fraction.coerceIn(0f, 1f) * duration).toLong())
        snapshotProgress()
    }

    /** The user's choice, kept on the device (#30). */
    fun toggleShuffle() {
        val next = !session.view.value.shuffle
        host.setShuffle(next)
        scope.launch { prefs.saveShuffle(next) }
    }

    fun useShuffleMode(mode: String) { host.shuffleMode = mode }

    fun toggleRepeat() {
        host.command("setRepeat", "mode" to when (_repeatMode.value) {
            RepeatMode.OFF -> "one"
            RepeatMode.ONE -> "all"
            RepeatMode.ALL -> "off"
        })
    }

    /** Likes the song playing at once, and takes it back if the server refuses. */
    fun toggleLike() {
        val song = session.view.value.current ?: return
        if (song.isPreview()) return // Not in the library.
        val wasLiked = !song.starred.isNullOrEmpty()
        fun star(value: String?) = host.update { if (it.id == song.id) it.copy(starred = value) else it }
        star(if (wasLiked) null else java.time.Instant.now().toString())
        scope.launch {
            val result = if (wasLiked) libraryRepo.unstar(song.id) else libraryRepo.star(song.id)
            // Keep the library/favorites screens in sync.
            if (result.isFailure) star(song.starred) else libraryRepo.notifyLibraryChanged()
        }
    }

    /** A favourite changed outside the player (a list or a menu): the queue, notification and car follow it. */
    fun syncStarred(ids: Set<String>, starred: Boolean) {
        val value = if (starred) java.time.Instant.now().toString() else null
        host.update { if (it.id in ids && it.starred.isNullOrEmpty() == starred) it.copy(starred = value) else it }
    }

    fun closePlayer() {
        cancelSleepTimer()
        pendingPlay = null
        from(null, null, null)
        host.clear()
    }
}

/** A song from outside isn't in the library, so it can't be liked or deleted. */
fun Song.isPreview(): Boolean = (id.startsWith("preview|") || id.startsWith("external|"))
