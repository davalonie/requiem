package com.requiem.app.playback

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.AtomicFile
import android.util.Log
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import com.google.gson.Gson
import com.requiem.app.core.CoreListen
import com.requiem.app.core.PlaybackHost
import com.requiem.app.core.PlaybackView
import com.requiem.app.core.SavedSession
import com.requiem.app.core.SuggestionRequest
import com.requiem.app.core.Surroundings
import com.requiem.app.data.api.Song
import com.requiem.app.data.repository.LibraryRepository
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.ContinueRequest
import com.requiem.app.homelab.ListenOutbox
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.PlayEvent
import com.requiem.app.homelab.asMusicTrack
import com.requiem.app.homelab.checked
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import javax.inject.Inject
import javax.inject.Singleton

/**
 * The one playback session of the process (#67): the service, the interface, the car and the headset all reach the
 * same [host]. It opens the signed-in account's session, keeps it on the phone and connects Core with the server.
 * Main thread only.
 */
@Singleton
class PlaybackSession @Inject constructor(
    @ApplicationContext private val context: Context,
    private val prefs: PreferencesRepository,
    private val gson: Gson,
    private val library: LibraryRepository,
    private val musicApi: MusicApi,
    private val outbox: ListenOutbox,
    private val notices: PlaybackNotices,
    private val network: NetworkMonitor,
    private val streams: StreamCache,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val main = Handler(Looper.getMainLooper())
    private val files = Mutex()
    @Volatile private var writing = 0L
    @Volatile private var opened: String? = null
    private val firstOpened = CompletableDeferred<Unit>()
    /** Epoch milliseconds that never go back, although the phone's clock is corrected. */
    private val bootOffset = System.currentTimeMillis() - SystemClock.elapsedRealtime()

    /** The phone has a network, but the server did not answer after several attempts. */
    private var unreachable = false
    private var toldOffline = false
    private var toldQueue: List<Song>? = null
    private var nothingHere = false

    private val _view = MutableStateFlow(PlaybackView())
    val view: StateFlow<PlaybackView> = _view.asStateFlow()

    val host = PlaybackHost(Phone(), gson)

    // ── The player of the service, as the interface sees it ───────────────────

    /** Whether it sounds, waits for audio, or lost the connection and is trying again. */
    data class Sound(val playing: Boolean = false, val waiting: Boolean = false, val reconnecting: Boolean = false)

    val sound = MutableStateFlow(Sound())
    /** The second really sounding, with what is loaded ahead; null when nothing is loaded. */
    var progress: () -> PlaybackProgress? = { null }
    /** A song played to its end by itself. */
    var songEnded: () -> Unit = {}
    /** The service's player arrived: what was asked before it can start now. */
    var engineReady: () -> Unit = {}

    init {
        scope.launch {
            prefs.authState.collect { auth ->
                val account = auth.namespace.takeIf { auth.sessionId.isNotBlank() }
                if (account != opened || !firstOpened.isCompleted) open(account, auth.userId)
            }
        }
        scope.launch { network.onlineFlow.collect { if (it) unreachable = false; tellConnection() } }
    }

    // ── Without a connection ──────────────────────────────────────────────────

    /** The server did not answer: from here Core goes on with the songs that are on the phone. */
    suspend fun serverUnreachable() {
        unreachable = true
        tellConnection()
        if (host.view.queue.isNotEmpty() && nothingHere) notices.post(OfflineSkip.nothingOnPhone())
    }

    /** The person asked for something: the server is given another chance. */
    fun tryServerAgain() {
        if (!unreachable) return
        unreachable = false
        if (network.online) { toldOffline = false; toldQueue = null; host.device(online = true) }
    }

    private suspend fun tellConnection() {
        while (host.isOpen) {
            if (network.online && !unreachable) {
                if (toldOffline) { toldOffline = false; toldQueue = null; host.device(online = true) }
                return
            }
            val queue = host.view.queue
            val here = withContext(Dispatchers.IO) {
                queue.distinctBy { it.id }.filter { runCatching { streams.isOnPhone(library.getStreamUrl(it.id)) }.getOrDefault(false) }
            }
            if (queue !== host.view.queue) continue // It changed meanwhile: look again.
            if (network.online && !unreachable) continue
            toldOffline = true
            toldQueue = queue
            nothingHere = here.isEmpty()
            host.device(online = false, available = here)
            return
        }
    }

    /** Waits for the account's session: a car or a headset may ask before anything else has started. */
    suspend fun ready(): Boolean {
        firstOpened.await()
        return host.isOpen
    }

    private suspend fun open(account: String?, owner: String) {
        host.close()
        opened = account
        withContext(Dispatchers.IO) { files.withLock { forgetOthers(account) } }
        if (account != null) {
            val saved = withContext(Dispatchers.IO) { files.withLock { read(account) } }
            val shuffle = prefs.shuffle.first()
            val mode = prefs.shuffleMode.first()
            if (account != opened) return
            host.shuffleMode = mode
            host.open(account, saved, shuffle = shuffle)
            toldOffline = false
            tellConnection()
            carryOldQueue()
        }
        firstOpened.complete(Unit)
        if (host.hasEngine) engineReady()
        if (account != null) scope.launch { refreshContinuation(owner) } // The server may take long to answer, or not.
    }

    /**
     * The queue of versions before Core, once: paused, with the songs queued by hand in their place. With a session
     * already kept it is only forgotten, or closing the player would bring it back.
     */
    private suspend fun carryOldQueue() {
        val account = opened
        val old = SavedQueue.parse(prefs.lastTrackJson.first(), gson)
        prefs.clearLastTrack()
        if (old == null || account != opened || host.view.queue.isNotEmpty()) return
        old.resumeIn(host)
        host.save()
    }

    private suspend fun refreshContinuation(owner: String) {
        val account = opened
        val on = runCatching { musicApi.playbackSettings().checked().continueSimilar }.getOrNull() ?: return
        if (account == opened && owner == prefs.cachedUserId) host.command("setContinuation", "enabled" to on)
    }

    // ── On the phone ──────────────────────────────────────────────────────────

    private fun file(account: String) = AtomicFile(File(context.filesDir, "$PREFIX$account.json"))

    private fun read(account: String): SavedSession? {
        val text = runCatching { file(account).readFully().toString(Charsets.UTF_8) }.getOrNull()
        return SavedSession.parse(text, gson)
    }

    /** Signing out or changing account takes its queue away, as it always has. */
    private fun forgetOthers(account: String?) {
        context.filesDir.listFiles { f -> f.name.startsWith(PREFIX) }?.forEach {
            if (account == null || !it.name.startsWith("$PREFIX$account.json")) it.delete()
        }
    }

    /** Without a [session] nothing is kept: there is no queue to go on with. */
    private fun write(account: String, session: SavedSession?, number: Long) = scope.launch(Dispatchers.IO) {
        files.withLock {
            if (number != writing || account != opened) return@withLock // A newer one is on its way, or the account left.
            val file = file(account)
            if (session == null) { file.delete(); return@withLock }
            val stream = runCatching { file.startWrite() }.getOrElse {
                Log.w(TAG, "session not kept: ${it.javaClass.simpleName}")
                return@withLock
            }
            runCatching { stream.write(session.toJson(gson).toByteArray()); file.finishWrite(stream) }.onFailure {
                file.failWrite(stream)
                Log.w(TAG, "session not kept: ${it.javaClass.simpleName}")
            }
        }
    }

    // ── What Core needs ───────────────────────────────────────────────────────

    private inner class Phone : Surroundings {
        override fun now(): Long = bootOffset + SystemClock.elapsedRealtime()

        override fun later(delayMs: Long, task: () -> Unit): () -> Unit {
            val run = Runnable { task() }
            main.postDelayed(run, delayMs)
            return { main.removeCallbacks(run) }
        }

        override fun suggest(request: SuggestionRequest, exclude: List<String>, answer: (List<Song>) -> Unit) {
            val owner = prefs.cachedUserId
            val last = request.seeds.lastOrNull()
            val ended = last?.let { host.song(it).asMusicTrack() }
            scope.launch {
                // Any failure: the queue simply ends.
                val batch = runCatching {
                    musicApi.continueSimilar(owner, ContinueRequest(
                        request.seeds.asReversed().map { it.artist }.filter { it.isNotBlank() }.distinct().take(3),
                        exclude, last?.id?.takeIf { last.source == "youtube" }, ended)).checked()
                }.getOrNull()
                if (owner != prefs.cachedUserId) return@launch
                answer(batch?.takeIf { it.enabled }?.items.orEmpty().map { item ->
                    val cover = item.cover ?: when (item.track.source) {
                        "navidrome" -> library.getCoverArtUrl(item.track.sourceId, 300)
                        "youtube" -> "https://i.ytimg.com/vi/${item.track.sourceId}/mqdefault.jpg"
                        else -> null
                    }
                    item.track.toSong().copy(coverArt = cover)
                })
            }
        }

        override fun nowPlaying(song: Song) {
            if (!song.isPreview()) scope.launch { runCatching { library.scrobble(song.id, false) } }
        }

        override fun listened(listen: CoreListen, song: Song) {
            val owner = prefs.cachedUserId
            val event = PlayEvent(listen.id,
                song.asMusicTrack().copy(duration = listen.durationMs?.takeIf { it > 0 }?.div(1000.0)),
                listen.startedAtMs / 1000, listen.listenedMs / 1000.0)
            scope.launch {
                runCatching { outbox.enqueue(listen.account, owner, event) }
                if (!song.isPreview() && owner == prefs.cachedUserId && listen.account == prefs.accountNamespace)
                    runCatching { library.scrobble(song.id, true) }
            }
        }

        override fun skippedOffline(songs: Int) = notices.post(OfflineSkip.notice(songs))

        override fun save(account: String, core: String, songs: Map<String, Song>) {
            write(account, SavedSession(core, songs).takeIf { host.view.queue.isNotEmpty() }, ++writing)
        }

        override fun changed(view: PlaybackView) {
            _view.value = view
            if (toldOffline && view.queue !== toldQueue) { toldQueue = view.queue; scope.launch { tellConnection() } }
        }
    }

    companion object {
        private const val PREFIX = "session-"
        private const val TAG = "RequiemPlayback"

        /** Whether some queue is kept to go on with. Closing the player and signing out leave none. */
        fun isKept(context: Context): Boolean =
            context.filesDir.list()?.any { it.startsWith(PREFIX) && it.endsWith(".json") } == true
    }
}

/** Puts a queue of before Core in the session, paused. The songs queued by hand play first, as they did. */
fun SavedQueue.resumeIn(host: PlaybackHost) {
    val list = songs.filterIndexed { i, _ -> i == currentIndex || i !in handPicked }
    val byHand = songs.filterIndexed { i, _ -> i != currentIndex && i in handPicked }
    val start = (0 until currentIndex).count { it !in handPicked }
    host.replace(list, start, play = false, positionMs = positionMs)
    if (byHand.isNotEmpty()) host.command("enqueue", "tracks" to byHand.map(host::known))
}

/** The item ExoPlayer reads and the car shows; the same fields for both. */
@UnstableApi
fun playableItem(song: Song, library: LibraryRepository, gson: Gson, mediaId: String = song.id): MediaItem =
    mediaItemOf(song, mediaId, library.getCoverArtUrl(song.coverArt ?: ""), gson.toJson(song.asMusicTrack()))

/** The song behind an item of the car or the phone: its title and the details [mediaItemOf] put in it. */
fun songOf(item: MediaItem, gson: Gson): Song {
    val shown = item.mediaMetadata
    val more = shown.extras
    return Song(id = realTrackId(item.mediaId), parent = null, title = shown.title?.toString() ?: "",
        album = shown.albumTitle?.toString()?.ifBlank { null }, artist = shown.artist?.toString() ?: "", track = null, year = null,
        genre = null, coverArt = more?.getString("coverArt"), duration = more?.getInt("duration") ?: 0, bitRate = null,
        contentType = null, suffix = null, size = null, albumId = more?.getString("albumId"),
        artistId = more?.getString("artistId"), type = null, created = null, starred = more?.getString("starred"),
        musicTrack = more?.getString("musicTrack")?.let {
            runCatching { gson.fromJson(it, com.requiem.app.homelab.MusicTrack::class.java) }.getOrNull()
        })
}
