package com.requiem.app.core

import com.google.gson.Gson
import com.google.gson.JsonArray
import com.google.gson.JsonElement
import com.google.gson.JsonObject
import com.requiem.app.data.api.Song
import com.requiem.app.homelab.asMusicTrack

/**
 * The player behind a session. It does what Core asks and reports what really happened through
 * [PlaybackHost.player], always naming the load.
 */
interface Engine {
    fun load(loadId: String, song: Song, positionMs: Long, play: Boolean)
    fun preview(loadId: String, song: Song, limitMs: Long)
    fun preload(loadId: String, song: Song)
    fun cancelPreload(loadId: String)
    fun play(loadId: String)
    fun pause(loadId: String)
    fun seek(loadId: String, positionMs: Long)
    fun stop()
    /** The second really sounding of [loadId], or null when it is not the loaded one. */
    fun position(loadId: String): Long?
}

/** What a session needs from the phone and the server. */
interface Surroundings {
    /** Epoch milliseconds that never go back (SessionClock). */
    fun now(): Long
    /** Runs [task] on the session's thread after [delayMs]; the answer cancels it. */
    fun later(delayMs: Long, task: () -> Unit): () -> Unit
    /** Asks the server for songs to go on with; [answer] on the session's thread, empty after any failure. */
    fun suggest(request: SuggestionRequest, exclude: List<String>, answer: (List<Song>) -> Unit)
    fun nowPlaying(song: Song)
    fun listened(listen: CoreListen, song: Song)
    fun skippedOffline(songs: Int)
    /** Keeps the session for the next start. [songs] is what the interface knows of its tracks. */
    fun save(account: String, core: String, songs: Map<String, Song>)
    fun changed(view: PlaybackView)
}

/** The state of the session as the app shows it. The lists are the same objects until they change. */
data class PlaybackView(
    val queue: List<Song> = emptyList(),
    val entries: List<CoreEntry> = emptyList(),
    val currentIndex: Int = -1,
    /** Positions of [queue] in the order they play. */
    val order: List<Int> = emptyList(),
    val handPicked: Set<Int> = emptySet(),
    /** Ids of the songs added by the continuation. */
    val automatic: Set<String> = emptySet(),
    val shuffle: Boolean = false,
    val repeat: String = "off",
    val continuation: Boolean = true,
    val preview: Song? = null,
    val playWhenReady: Boolean = false,
    val playback: String = "idle",
    val positionMs: Long = 0,
    val durationMs: Long? = null,
    val error: CoreError? = null,
    /** Rises with each new list, whoever started it. */
    val generation: Long = 0,
) {
    val current: Song? get() = queue.getOrNull(currentIndex)

    /** The place in [queue] of the song before (-1) or after (1) in play order, or -1 with none. */
    fun neighbour(step: Int): Int {
        val at = order.indexOf(currentIndex)
        if (at < 0 || order.size < 2) return -1
        val to = at + step
        return if (to in order.indices) order[to] else if (repeat == "all") order[Math.floorMod(to, order.size)] else -1
    }
}

/**
 * The playback session of the signed-in account (#67). Requiem Core decides the queue, its order, every change of
 * song, what counts as a listen and what to do without a connection; this class only translates, as host.js does in
 * the browser. Nothing here chooses a song.
 *
 * Every call comes from one thread, the main one. Nothing of Android is used, so the tests run it on the computer.
 */
class PlaybackHost(private val around: Surroundings, private val gson: Gson = Gson()) {
    private var session = 0L
    private var account = ""
    private var engine: Engine? = null
    private var activeLoad: String? = null
    private val songs = HashMap<String, Song>()
    private val heard = ArrayDeque<String>()
    private val dismissed = ArrayDeque<String>()
    private var queueNumber = 0L
    private var positions = emptyMap<String, Int>()
    private var state: CoreState? = null
    private var commandSeq = 0L
    private var cancelTick: () -> Unit = {}
    private var cancelSave: (() -> Unit)? = null
    private val waiting = ArrayDeque<JsonObject>()
    private var handling = false

    var view = PlaybackView()
        private set

    val isOpen: Boolean get() = session != 0L

    /** Whether a player is attached: without one nothing can sound. */
    val hasEngine: Boolean get() = engine != null

    // ── Life of a session ─────────────────────────────────────────────────────

    /**
     * Opens the session of [account]: the one kept in [saved], or an empty one when it is missing or damaged,
     * never a half-restored queue. The previous account's stops and is forgotten here. [shuffle] and [continuation]
     * are the person's choices, when known; otherwise the saved ones stay.
     */
    fun open(account: String, saved: SavedSession? = null, seed: Long = System.nanoTime() and 0xFFFFFFFFL,
             shuffle: Boolean? = null, continuation: Boolean? = null) {
        close()
        this.account = account
        val restored = saved?.let { runCatching { NativeCore.restore(it.core) }.getOrNull() }
        if (restored != null) songs.putAll(saved.songs)
        session = restored ?: NativeCore.create(json(
            "sessionId" to "android-${seed.toString(36)}", "account" to account, "seed" to seed,
            "capabilities" to json("gaplessPreload" to true, "backgroundPlayback" to true, "mediaControls" to true,
                "offlineDownloads" to true, "cacheSettings" to true),
        ).toString())
        // Another account's saved session is never opened, whatever file it came from.
        if (restored != null && JsonParsing.account(NativeCore.snapshot(session)) != account) {
            NativeCore.release(session)
            session = 0
            return open(account, null, seed, shuffle, continuation)
        }
        refresh()
        if (shuffle != null && view.shuffle != shuffle) setShuffle(shuffle)
        if (continuation != null && view.continuation != continuation) command("setContinuation", "enabled" to continuation)
        around.changed(view)
    }

    /** «Clásico» or «Inteligente» (Ajustes, #65): how shuffle orders the queue. With it on, what remains changes at once. */
    var shuffleMode: String = SHUFFLE
        set(value) {
            if (field == value) return
            field = value
            if (session != 0L && view.shuffle) setShuffle(true)
        }

    fun setShuffle(on: Boolean) = command("setShuffle", "mode" to if (on) shuffleMode else "off")

    /** Stops the audio and lets the session go, without saving it. */
    fun close() {
        if (session == 0L) return
        cancelTick(); cancelSave?.invoke(); cancelSave = null
        engine?.stop()
        NativeCore.release(session)
        session = 0
        activeLoad = null
        state = null
        queueNumber = 0
        positions = emptyMap()
        songs.clear(); heard.clear(); dismissed.clear(); waiting.clear()
        view = PlaybackView()
        around.changed(view)
    }

    /** The service brought its player. What it was playing before, if anything, starts again with Play. */
    fun attach(engine: Engine) { this.engine = engine }

    /** The service is going: its loads are lost, the queue and the second stay. */
    fun detach(engine: Engine) {
        if (this.engine !== engine) return
        sync()
        this.engine = null
        activeLoad?.let { player("interrupted", it, "reason" to "engineLost") }
        activeLoad = null
        save()
    }

    // ── What the person and the system ask ────────────────────────────────────

    /** Sends a command; the answer is the entries it added. */
    fun command(type: String, vararg fields: Pair<String, Any?>, origin: String = "ui"): List<String> {
        val before = state ?: return emptyList()
        if (type == "previous" || type == "preview") sync() // Both depend on the second really sounding.
        val envelope = json("version" to CONTRACT, "sessionId" to before.sessionId,
            "commandId" to "c${++commandSeq}-${around.now()}", "origin" to origin, "atMs" to around.now(), "type" to type)
        fields.forEach { (name, value) -> envelope.add(name, element(value)) }
        val old = view.entries
        feed(json("input" to "command", "envelope" to envelope))
        if (type == "next" || type == "previous" || type == "skipTo") {
            cancelTick()
            // Grouped skips settle after Core's window (1.5 s): a tick a little later reports them once.
            cancelTick = around.later(SETTLE_MS) { feed(json("input" to "tick", "atMs" to around.now())) }
        }
        if (view.entries === old) return emptyList()
        val known = old.mapTo(HashSet()) { it.entryId }
        return view.entries.map { it.entryId }.filter { it !in known }
    }

    fun replace(list: List<Song>, startIndex: Int, play: Boolean = true, positionMs: Long = 0, context: JsonObject? = null) {
        if (list.isEmpty()) return
        if (view.preview != null) command("endPreview")
        command("replaceQueue", "tracks" to list.map(::known), "startIndex" to startIndex.coerceIn(list.indices),
            "positionMs" to positionMs.coerceAtLeast(0), "play" to play, *listOfNotNull(context?.let { "context" to it }).toTypedArray())
    }

    /** An empty queue of the same account, with the person's choices as they were. */
    fun clear() {
        if (session == 0L) return
        val (shuffle, continuation, repeat) = Triple(view.shuffle, view.continuation, view.repeat)
        open(account, shuffle = shuffle, continuation = continuation)
        if (repeat != "off") command("setRepeat", "mode" to repeat)
        save()
    }

    /** Remembers what the app knows of a song and answers its contract form. */
    fun known(song: Song): JsonObject {
        val track = coreTrack(song)
        songs[track.key] = song
        return gson.toJsonTree(track).asJsonObject
    }

    /** The app changed the details of some songs (a like): every entry of them shows it. */
    fun update(change: (Song) -> Song) {
        var changed = false
        for (track in view.entries.map { it.track }) {
            val before = song(track)
            val after = change(before)
            if (after != before) { songs[track.key] = after; changed = true }
        }
        if (!changed) return
        view = view.copy(queue = view.entries.map { song(it.track) })
        around.changed(view)
        saveSoon()
    }

    /** The connection came or went. Without one, [available] says which songs of the queue are whole on the phone. */
    fun device(online: Boolean, available: List<Song> = emptyList()) {
        feed(json("input" to "device", "online" to online, "atMs" to around.now(),
            "available" to available.map { coreTrack(it) }.map { json("source" to it.source, "id" to it.id) }))
    }

    /** The next [count] songs in the order they will play. */
    fun upcoming(count: Int): List<Song> {
        if (session == 0L) return emptyList()
        return gson.fromJson(NativeCore.upcoming(session, count.toLong()), Array<CoreTrack>::class.java).map(::song)
    }

    // ── What the player reports ───────────────────────────────────────────────

    fun player(type: String, loadId: String, vararg fields: Pair<String, Any?>) {
        val now = state ?: return
        val envelope = json("version" to CONTRACT, "sessionId" to now.sessionId, "atMs" to around.now(), "type" to type,
            (if (type == "transitioned") "toLoadId" else "loadId") to loadId)
        fields.forEach { (name, value) -> envelope.add(name, element(value)) }
        if (type == "transitioned") activeLoad = loadId
        feed(json("input" to "player", "envelope" to envelope))
        if (type == "paused") save()
    }

    /** Tells Core the second really sounding, without waiting for the next report. */
    private fun sync() {
        val load = activeLoad ?: return
        engine?.position(load)?.let { player("progress", load, "positionMs" to it) }
    }

    // ── Core ──────────────────────────────────────────────────────────────────

    /**
     * One input at a time, in the order they came: the player may answer in the middle of an action (a pause that
     * is effective at once), and Core must hear it after the rest of what it asked.
     */
    private fun feed(input: JsonObject) {
        if (session == 0L) return
        waiting.addLast(input)
        if (handling) return
        handling = true
        val before = state?.revision
        try {
            while (session != 0L) {
                val next = waiting.removeFirstOrNull() ?: break
                val out = gson.fromJson(NativeCore.handle(session, next.toString()), CoreOutput::class.java)
                refresh()
                out.actions.forEach(::run)
            }
        } finally {
            handling = false
        }
        if (session == 0L) return
        if (state?.revision != before) saveSoon()
        around.changed(view)
    }

    private fun refresh() {
        val now = gson.fromJson(NativeCore.view(session, queueNumber), CoreView::class.java)
        val entries = now.entries ?: view.entries
        val order = now.order
        val old = view
        if (now.entries != null) {
            queueNumber = now.queue
            positions = entries.withIndex().associate { (i, e) -> e.entryId to i }
            forgetOldSongs(entries, now.state)
        }
        state = now.state
        val s = now.state
        val handPicked = s.manual.mapNotNullTo(LinkedHashSet()) { positions[it] }
        view = PlaybackView(
            queue = if (now.entries != null) entries.map { song(it.track) } else old.queue,
            entries = entries,
            currentIndex = s.current?.let { positions[it] } ?: -1,
            order = order?.mapNotNull { positions[it] } ?: old.order,
            handPicked = if (handPicked == old.handPicked) old.handPicked else handPicked,
            automatic = if (now.entries == null) old.automatic
                else entries.filter { it.origin == "suggestion" }.mapTo(LinkedHashSet()) { song(it.track).id },
            shuffle = s.shuffle != "off", repeat = s.repeat, continuation = s.continuation.enabled,
            preview = s.preview?.let(::song), playWhenReady = s.playWhenReady, playback = s.playback,
            positionMs = s.positionMs, durationMs = s.durationMs, error = s.lastError,
            generation = s.continuation.queueGeneration,
        )
    }

    private fun run(action: CoreAction) {
        val player = engine
        when (action.type) {
            "load" -> {
                val track = action.track ?: return
                remember(heard, track.key, 300)
                activeLoad = action.loadId
                // Without a player there is nothing to load into: the session keeps its place for the next Play.
                if (player == null) player("interrupted", action.loadId!!, "reason" to "engineLost")
                else player.load(action.loadId!!, song(track), action.positionMs, action.play)
            }
            "preview" -> {
                activeLoad = action.loadId
                if (player == null) player("ended", action.loadId!!) else player.preview(action.loadId!!, song(action.track!!), action.limitMs)
            }
            "preload" -> player?.preload(action.loadId!!, song(action.track!!))
            "cancelPreload" -> player?.cancelPreload(action.loadId!!)
            "play" -> player?.play(action.loadId!!)
            "pause" -> player?.pause(action.loadId!!)
            "seek" -> player?.seek(action.loadId!!, action.positionMs)
            "stop" -> { activeLoad = null; player?.stop() }
            "requestSuggestions" -> suggest(action.request!!)
            // A suggestion skipped is not offered again.
            "reportSkips" -> action.skipped!!.asJsonArray.mapNotNull { positions[it.asString] }.map { view.entries[it] }
                .filter { it.origin == "suggestion" }.forEach { remember(dismissed, it.track.key, 200) }
            "nowPlaying" -> around.nowPlaying(song(action.track!!))
            "skippedOffline" -> around.skippedOffline(action.skipped!!.asInt)
            "reportListen" -> {
                around.listened(action.listen!!, song(action.listen.track))
                save() // A restart must not count it again.
            }
        }
    }

    private fun suggest(request: SuggestionRequest) {
        val opened = session
        val exclude = (view.entries.map { it.track.key } + heard + dismissed).distinct().takeLast(600)
        around.suggest(request, exclude) { found ->
            if (session != opened) return@suggest
            val candidates = found.mapIndexed { i, song ->
                json("candidateId" to "${request.requestId}:$i", "track" to known(song), "availability" to "candidate")
            }
            val batch = json("version" to CONTRACT, "requestId" to request.requestId, "account" to request.account,
                "queueGeneration" to request.queueGeneration, "candidates" to candidates)
            request.context?.let { batch.add("context", it) }
            feed(json("input" to "suggestions", "batch" to batch, "atMs" to around.now()))
        }
    }

    // ── Keeping it ────────────────────────────────────────────────────────────

    private fun saveSoon() {
        if (cancelSave == null) cancelSave = around.later(SAVE_MS) { save() }
    }

    fun save() {
        cancelSave?.invoke(); cancelSave = null
        if (session == 0L) return
        val kept = HashMap<String, Song>()
        for (entry in view.entries) songs[entry.track.key]?.let { kept[entry.track.key] = it }
        around.save(account, NativeCore.save(session), kept)
    }

    fun song(track: CoreTrack): Song = songs[track.key] ?: fallback(track)

    private fun forgetOldSongs(entries: List<CoreEntry>, now: CoreState) {
        if (songs.size <= entries.size + 200) return
        val here = entries.mapTo(HashSet()) { it.track.key }
        now.preview?.let { here += it.key }
        songs.keys.retainAll(here)
    }

    private fun remember(list: ArrayDeque<String>, key: String, most: Int) {
        list.addLast(key)
        if (list.size > most) list.removeFirst()
    }

    companion object {
        const val CONTRACT = 1
        const val SHUFFLE = "classic"
        val SHUFFLE_MODES = setOf(SHUFFLE, "smart")
        const val SETTLE_MS = 1_600L
        const val SAVE_MS = 1_000L

        fun coreTrack(song: Song): CoreTrack = song.asMusicTrack().let {
            CoreTrack(it.source, it.sourceId, text(it.title), text(it.artist), it.album.ifBlank { null },
                it.duration?.takeIf { s -> s > 0 }?.let { s -> Math.round(s * 1000) })
        }

        // Gson fills a field the server left out with null, whatever the type says.
        @Suppress("USELESS_ELVIS") private fun text(value: String): String = value ?: "Unknown"

        /** A queue entry whose details were lost still plays: library songs by id, outside ones by their source. */
        fun fallback(track: CoreTrack): Song = Song(
            id = when (track.source) { "youtube" -> "preview|${track.id}"; "authorized_http" -> "external|${track.id}"; else -> track.id },
            parent = null, title = track.title, album = track.album, artist = track.artist, track = null, year = null,
            genre = null, coverArt = track.id.takeIf { track.source == "navidrome" }, duration = ((track.durationMs ?: 0) / 1000).toInt(),
            bitRate = null, contentType = null, suffix = null, size = null, albumId = null, artistId = null, type = null,
            created = null, starred = null)

        private fun json(vararg fields: Pair<String, Any?>) = JsonObject().apply {
            fields.forEach { (name, value) -> add(name, element(value)) }
        }

        private fun element(value: Any?): JsonElement = when (value) {
            null -> com.google.gson.JsonNull.INSTANCE
            is JsonElement -> value
            is String -> com.google.gson.JsonPrimitive(value)
            is Number -> com.google.gson.JsonPrimitive(value)
            is Boolean -> com.google.gson.JsonPrimitive(value)
            is List<*> -> JsonArray().apply { value.forEach { add(element(it)) } }
            else -> error("not a JSON value")
        }
    }
}

private object JsonParsing {
    fun account(snapshot: String): String =
        com.google.gson.JsonParser.parseString(snapshot).asJsonObject.get("account").asString
}
