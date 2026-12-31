package com.requiem.app.web

import com.requiem.app.Texts
import com.requiem.app.t
import android.app.ActivityManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.lifecycle.lifecycleScope
import com.requiem.app.auto.controllerLabel
import com.requiem.app.core.PlaybackHost
import com.requiem.app.playback.DataSaver
import com.requiem.app.playback.DataUsage
import com.requiem.app.data.repository.DownloadEvent
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.conflate
import com.requiem.app.data.api.ApiCompat
import com.requiem.app.data.api.Song
import com.requiem.app.data.lists.Ask
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.homelab.asMusicTrack
import com.requiem.app.homelab.canKeepOffline
import com.requiem.app.offline.OfflineSongState
import com.requiem.app.offline.OfflineCollection
import app.tauri.plugin.JSObject
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONArray
import org.json.JSONObject

/** The orders of the library page. Each one is refused when the session is no longer that page's (perform). */
class MusicCommands(private val screen: MainActivity) {
    private var lastQueue: List<Song>? = null
    private var previousDownloads: Map<String, OfflineSongState>? = null
    private var downloadsRevision = 0
    private var lastOrder: List<Int>? = null
    private var lastPicked: Set<Int>? = null
    private var lastAuto: Set<String>? = null
    private var lastPlaylist: Triple<String?, String?, String?>? = null
    private var previousServerDownloads: Map<String, com.requiem.app.data.repository.TrackedDownload>? = null
    private var serverDownloadRevision = 0
    private var revision = 0

    /** What the page hears without asking, while it is open. */
    fun tellPage(scope: CoroutineScope) {
        scope.launch {
            screen.downloadTracker.events.collect { event ->
                if (screen.prefs.accountNamespace == screen.account) {
                    val message = when(event) {
                        is DownloadEvent.Added -> t("«${event.title}» ya está en tu biblioteca", "«${event.title}» is now in your library")
                        is DownloadEvent.Failed -> t("No se pudo descargar «${event.title}»: ${event.reason}", "Could not download «${event.title}»: ${event.reason}")
                    }
                    // As MainScreen: a finished download for a moment (Short), a failed one for longer (Long).
                    screen.tell("notice", JSObject().put("message", message).put("libraryChanged", event is DownloadEvent.Added)
                        .put("long", event !is DownloadEvent.Added))
                }
            }
        }
        scope.launch {
            merge(screen.notices.messages, screen.library.messages, screen.lists.messages).collect { message ->
                if (screen.prefs.accountNamespace == screen.account)
                    screen.tell("notice", JSObject().put("message", message).put("long", true))
            }
        }
        scope.launch {
            screen.offline.wakeService()
            screen.offline.ends.collect { end ->
                if (screen.prefs.accountNamespace != screen.account) return@collect
                val message = when {
                    end.failed == 0 -> t("«${end.title}» ya está en el teléfono", "«${end.title}» is now on the phone")
                    screen.offline.noRoom -> t("No queda espacio en el teléfono para descargar «${end.title}»", "There is no room left on the phone to download «${end.title}»")
                    else -> t("«${end.title}»: canciones sin descargar, ${end.failed}", "«${end.title}»: songs not downloaded, ${end.failed}")
                }
                screen.tell("notice", JSObject().put("message", message).put("long", end.failed > 0))
            }
        }
        // Whether the phone has a network at all (Inicio shows «En el telefono» only without one).
        scope.launch {
            screen.network.onlineFlow.collect { screen.tell("network", JSObject().put("online", it)) }
        }
        // The page asks for the state every 650 ms; a change the person makes (play, pause, another
        // song) is announced at once so the screen follows as quickly as the Kotlin one did.
        scope.launch {
            val player = screen.player
            merge(player.isPlaying, player.currentIndex, player.queue, player.shuffleOn, player.repeatMode,
                player.buffering, player.auditionId, player.playbackError, player.playOrder)
                .conflate().collect { screen.tell("changed") }
        }
    }

    private fun perform(call: Call, checkAfter: Boolean = true, action: suspend () -> JSObject) {
        screen.lifecycleScope.launch {
            try {
                screen.auth()
                val result = action()
                if (checkAfter) screen.auth()
                call.resolve(result)
            } catch (_: Exception) {
                call.reject(t("No se pudo completar la operación en esta cuenta.", "Could not complete the operation on this account."))
            }
        }
    }

    /** Whether this app and the signed-in server speak the same API; when not, which one to update. */
    fun compat(call: Call) = perform(call, checkAfter = false) {
        when (val result = ApiCompat.check(screen.auth().serverUrl)) {
            ApiCompat.Check.Ok -> JSObject().put("ok", true)
            is ApiCompat.Check.Outdated -> JSObject().put("ok", false).put("message", result.message)
                .put("update", if (result.update == ApiCompat.Update.APP) "app" else "server").put("releases", ApiCompat.RELEASES)
            is ApiCompat.Check.Unreachable -> JSObject().put("ok", false).put("offline", true).put("message", result.message)
        }
    }

    fun identity(call: Call) = perform(call) {
        val session = screen.auth()
        JSObject().put("username", session.username).put("userId", session.userId)
            .put("searchSource", screen.prefs.searchSource.first()).put("shuffleMode", screen.prefs.shuffleMode.first())
    }

    fun request(call: Call) = perform(call) {
        val session = screen.auth()
        val method = call.getString("method", "GET")!!
        val base = session.serverUrl.toHttpUrl()
        val path = requireNotNull(call.getString("path"))
        val url = requireNotNull(base.resolve(path))
        require(url.scheme == base.scheme && url.host == base.host && url.port == base.port && url.username.isEmpty())
        require(url.pathSegments.first() == "api" && url.pathSegments.getOrNull(1) !in setOf("login","oidc","logout"))
        require(method in setOf("GET", "POST", "PUT", "PATCH", "DELETE"))
        // Playlists and favourites are answered from the phone when the server is out of reach (OfflineLists).
        val answer = screen.lists.answer(Ask(method, path, call.getString("body"), call.getBoolean("albumGroups") == true),
            screen.player.queue.value + screen.offline.collectionsFor(screen.account).flatMap { it.songs })
        val result = JSObject().put("status", answer.status).put("text", answer.text)
        screen.auth()
        followServerChange(method, url, answer.status, answer.text)
        result
    }

    /**
     * The web changes the library straight on the server; the Kotlin screens did it through
     * LibraryRepository and MusicPlayer, which keep caches the car, the notification and the
     * offline search read. Mirror those side effects here, once the server has accepted the change.
     */
    private fun followServerChange(method: String, url: okhttp3.HttpUrl, status: Int, text: String) {
        if (status !in 200..299) return
        val segments = url.pathSegments
        when {
            method == "DELETE" && segments.size == 3 && segments[1] == "track" ->
                screen.library.deletedOnServer(segments[2])
            // The heart and the stars of a song from outside the library.
            method == "PUT" && segments.size == 2 && segments[1] == "track-preferences" ->
                screen.library.notifyLibraryChanged()
            segments.size == 3 && segments[1] == "library" && segments[2] in setOf("star", "unstar") -> {
                val ok = runCatching {
                    JSONObject(text).getJSONObject("subsonic-response").getString("status") == "ok"
                }.getOrDefault(false)
                val ids = url.queryParameterValues("id").filterNotNull().toSet()
                if (!ok || ids.isEmpty()) return
                screen.player.syncStarred(ids, segments[2] == "star")
                screen.library.notifyLibraryChanged()
            }
        }
    }

    fun logout(call: Call) = perform(call, checkAfter = false) {
        val session = screen.auth()
        withContext(Dispatchers.IO) {
            val req = Request.Builder().url(session.serverUrl.trimEnd('/') + "/api/logout")
                .tag(AuthSnapshot::class.java, session).post("".toRequestBody()).build()
            runCatching { screen.http.newCall(req).execute().close() }
        }
        screen.player.closePlayer()
        screen.prefs.clearSessionIfCurrent(session.sessionId)
        JSObject()
    }

    private fun song(json: JSONObject): Song {
        val gson = screen.gson
        val ref = json.optJSONObject("_musicTrack")
        if (ref != null && ref.optString("source") != "navidrome") {
            val external = TrackRefs.musicTrack(ref.toString()).toSong()
            val thumbnail = json.optString("_previewThumb").ifBlank { return external }
            val path = Uri.parse(thumbnail).path
            val session = screen.auth()
            val cover = if (thumbnail.startsWith("/") && path?.matches(Regex("/api/home/releases/[a-f0-9-]{36}/cover")) == true)
                "${session.serverUrl.trimEnd('/')}$path?account=${session.namespace}" else thumbnail
            return external.copy(coverArt = cover)
        }
        return TrackRefs.song(gson, json.toString()).also {
            require(!it.id.isNullOrBlank() && !it.title.isNullOrBlank())
        }
    }

    fun command(call: Call) = perform(call) {
        val player = screen.player
        val index = call.getInt("index", 0)!!
        fun track() = song(requireNotNull(call.getObject("track")))
        val result = JSObject()
        when (call.getString("action")) {
            "beginPlay" -> result.put("epoch", player.routeGuard.explicitPlay())
            "prepare" -> player.prepareSource(requireNotNull(call.getString("videoId")))
            "step" -> player.step(requireNotNull(call.getInt("direction")).also { require(it == 1 || it == -1) })
            "play" -> {
                val tracks = requireNotNull(call.getArray("tracks"))
                val list = (0 until tracks.length()).map { song(tracks.getJSONObject(it)) }
                val epoch = if (call.data.isNull("epoch")) player.routeGuard.explicitPlay() else call.data.getLong("epoch")
                player.playQueue(list, index, requestEpoch = epoch, playlistId = call.getString("playlistId"),
                    playlistKind = call.getString("kind", "local")!!, from = call.getString("from"))
            }
            "toggle" -> player.togglePlayPause()
            // The tick of SwipeToQueue when a row has been pulled far enough (HapticFeedbackType.LongPress).
            "haptic" -> screen.window.decorView.performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS)
            "next" -> player.next()
            "previous" -> player.prev()
            "seek" -> player.seekFraction(call.getDouble("fraction", 0.0)!!.toFloat())
            "shuffle" -> player.toggleShuffle()
            "repeat" -> player.toggleRepeat()
            "like" -> player.toggleLike()
            "add" -> result.put("token", player.addToQueue(track()))
            "end" -> result.put("token", player.addToEnd(track()))
            "playNext" -> result.put("token", player.playNext(track()))
            "undo" -> player.undoQueued(requireNotNull(call.getString("token")))
            "jump" -> player.jumpTo(index)
            "sleep" -> {
                when (val minutes = call.getInt("minutes")) {
                    null -> player.setSleepAtTrackEnd()
                    0 -> player.cancelSleepTimer()
                    15, 30, 45, 60 -> player.setSleepTimer(minutes)
                    else -> error("Duración no válida")
                }
                result.put("sleep", sleepState())
            }
            "remove" -> player.removeFromQueue(index)
            "move" -> player.moveInQueue(index, call.getInt("to", index)!!)
            "clear" -> player.clearUpcoming()
            "close" -> player.closePlayer()
            "dismissError" -> player.dismissPlaybackError()
            "audition" -> player.audition(track(), resumeAfter = call.getBoolean("resumeAfter") == true)
            "stopAudition" -> player.stopAudition(resume = call.getBoolean("resume", true) == true)
            "similar" -> check(player.setContinueSimilar(call.getBoolean("enabled") == true))
            else -> error("unknown command")
        }
        result
    }

    private fun sleepState(): JSObject {
        val timer = screen.player.sleepTimer.value
        return JSObject().put("endsAt", timer.endsAtMs).put("atEnd", timer.atTrackEnd)
    }

    fun snapshot(call: Call) = perform(call) {
        val player = screen.player
        val queue = player.queue.value
        val order = player.playOrder.value
        val picked = player.handPicked.value
        val automatic = player.autoSongs.value
        val context = Triple(player.playingPlaylistKind, player.playingPlaylistId.value, player.playingFrom.value)
        if (queue !== lastQueue || order !== lastOrder || picked !== lastPicked || automatic !== lastAuto || context != lastPlaylist) {
            revision++
            lastQueue = queue
            lastOrder = order
            lastPicked = picked
            lastAuto = automatic
            lastPlaylist = context
        }
        val result = JSObject()
        if (call.getInt("revision") != revision) {
            result.put("queue", JSONArray(screen.gson.toJson(queue)))
                .put("playOrder", JSONArray(order)).put("handPicked", JSONArray(picked)).put("autoSongs", JSONArray(automatic))
        }
        val states = screen.offline.songStatesFor(screen.account)
        if (states !== previousDownloads) {
            previousDownloads = states
            downloadsRevision++
        }
        result.put("downloadsRevision", downloadsRevision)
        if (call.getInt("downloadsRevision") != downloadsRevision) {
            result.put("songDownloads", JSONObject(screen.gson.toJson(states)))
        }
        result.put("sleep", sleepState())
            .put("auditionId", player.auditionId.value).put("buffering", player.buffering.value)

        val tracked = screen.downloadTracker.downloads.value
        if (tracked !== previousServerDownloads) {
            previousServerDownloads = tracked
            serverDownloadRevision++
        }
        if (call.getInt("serverDownloadRevision") != serverDownloadRevision)
            result.put("serverDownloads", JSONObject(tracked.mapValues { it.value.status }))
        result.put("serverDownloadRevision", serverDownloadRevision)
        result.put("unsent", JSONArray(screen.lists.unsent(screen.account)))
        result.put("offlineProblem", screen.offline.persistenceProblem.value)
        result.put("listenProblem", screen.listenOutbox.persistenceProblem.value)
        val progress = player.progress.value
        result.put("revision", revision).put("index", player.currentIndex.value)
            .put("position", progress.positionMs).put("duration", progress.durationMs).put("buffered", progress.bufferedMs).put("online", screen.network.online)
            .put("playing", player.isPlaying.value).put("canPrevious", player.canStep(-1)).put("canNext", player.canStep(1)).put("previousIndex", player.stepIndex(-1)).put("nextIndex", player.stepIndex(1)).put("shuffle", player.shuffleOn.value)
            .put("repeat", player.repeatMode.value.name.lowercase()).put("similar", player.continueSimilar.value)
            .put("playlistKind", player.playingPlaylistKind).put("playlist", player.playingPlaylistId.value).put("from", player.playingFrom.value)
            .put("error", player.playbackError.value)
    }

    fun deviceSettings(call: Call) = perform(call) {
        val host = screen
        val account = host.auth().namespace
        val prefs = host.prefs
        val stats = withContext(Dispatchers.IO) { DataUsage.thisMonth(host) }
        val connections = JSONArray()
        host.autoConnections.entries.value.take(8).forEach {
            connections.put(JSONObject().put("at", it.timeMillis).put("name", controllerLabel(it.packageName)).put("event", it.event))
        }
        val result = JSObject().put("cacheMb", prefs.cacheMaxMb.first()).put("cacheBytes", host.streamCache.usedBytes())
            .put("wifi", prefs.keepOnWifi.first()).put("saver", prefs.dataSaver.first().pref)
            .put("offlineCount", host.offline.collectionsFor(account).size).put("offlineBytes", host.offline.sizeBytes())
            .put("connections", connections)
            .put("optimized", host.getSystemService(PowerManager::class.java)?.isIgnoringBatteryOptimizations(host.packageName) == false)
            .put("restricted", Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
                host.getSystemService(ActivityManager::class.java)?.isBackgroundRestricted == true)
        if (stats != null) result.put("mobileBytes", stats.mobileBytes).put("wifiBytes", stats.wifiBytes)
        host.auth()
        result
    }

    /** The interface language as Android keeps it, which the page adopts on start (#17): it may have been changed
     *  in the phone's own settings for the app. */
    fun language(call: Call) = perform(call) {
        JSObject().put("choice", Texts.choice()).put("system", Texts.system())
    }

    fun changeDeviceSetting(call: Call) = perform(call) {
        val host = screen
        val result = JSObject()
        when (call.getString("setting")) {
            "cacheMb" -> {
                val limit = requireNotNull(call.getInt("value")).toLong()
                require(limit in setOf(1024L, 2048L, 4096L, 8192L))
                host.prefs.saveCacheMaxMb(limit)
            }
            "wifi" -> host.prefs.saveKeepOnWifi(requireNotNull(call.getBoolean("value")))
            "searchSource" -> {
                val source = requireNotNull(call.getString("value"))
                require(source in setOf("youtube_music", "youtube"))
                host.prefs.saveSearchSource(source)
            }
            "shuffleMode" -> {
                val mode = requireNotNull(call.getString("value"))
                require(mode in PlaybackHost.SHUFFLE_MODES)
                host.prefs.saveShuffleMode(mode)
                host.runOnUiThread { host.player.useShuffleMode(mode) }
            }
            "saver" -> host.prefs.saveDataSaver(DataSaver.entries.first { it.pref == call.getString("value") })
            // As on the web: "system", "es" or "en". Android keeps it and applies it to notifications and Android Auto.
            "language" -> {
                val choice = requireNotNull(call.getString("value"))
                require(choice in setOf("system", "es", "en"))
                host.runOnUiThread { Texts.apply(choice) }
                // The WebView keeps the language it started with: the page needs the phone's own for «system».
                result.put("system", Texts.system())
            }
            "clearCache" -> host.streamCache.clear()
            "removeOffline" -> host.offline.removeAll()
            "appSettings" -> host.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", host.packageName, null)))
            else -> error("Ajuste desconocido")
        }
        result
    }

    fun downloads(call: Call) = perform(call) {
        val offline = screen.offline
        val rows = JSONArray()
        val waiting = offline.waiting?.name?.lowercase()
        offline.collectionsFor(screen.account).sortedByDescending { it.pinnedAt }.forEach { item ->
            // Before the first count nothing is known: it is on its way, not done.
            val progress = offline.progress.value[item.key]
            val running = progress?.running != false
            rows.put(JSONObject().put("id", item.sourceId).put("key", item.key).put("title", item.title)
                .put("subtitle", item.subtitle).put("running", running).put("waiting", if (running) waiting else null)
                .put("noRoom", (progress?.failed ?: 0) > 0 && offline.noRoom)
                .put("coverArt", item.coverArt).put("done", progress?.done ?: 0).put("total", item.songs.size).put("failed", progress?.failed ?: 0))
        }
        JSObject().put("rows", rows)
    }

    fun offlineTracks(call: Call) = perform(call) {
        val key = call.getString("key")
        val account = screen.account
        val collections = screen.offline.collectionsFor(account)
        val songs = if (key == "all") {
            val pinned = collections.flatMap { it.songs }
            val available = screen.offline.cachedSongIds(pinned) + screen.streamCache.completeLibraryIds(account)
            val known = (screen.library.savedSongMetadata(account) + screen.player.queue.value + pinned).associateBy { it.id }
            com.requiem.app.offline.songsOnPhone(available, known)
        } else collections.first { it.key == key }.songs
        screen.auth()
        JSObject().put("songs", JSONArray(screen.gson.toJson(songs)))
    }

    fun playlists(call: Call) = perform(call) {
        val library = screen.library
        val id = call.getString("id")
        val cached = call.getBoolean("cached") == true
        val result = JSObject()
        if (id == null) {
            val list = if (cached) library.cachedPlaylists() else library.getPlaylists().getOrThrow().playlists?.playlist.orEmpty()
            if (list != null) result.put("playlists", JSONArray(screen.gson.toJson(list)))
        } else {
            val list = if (cached) library.cachedPlaylist(id) else library.getPlaylist(id).getOrThrow().playlist
            if (list != null) result.put("playlist", JSONObject(screen.gson.toJson(list)))
        }
        result
    }

    fun searchHistory(call: Call) = perform(call) {
        val prefs = screen.prefs
        when (call.getString("action", "read")) {
            "record" -> prefs.recordSearch(requireNotNull(call.getString("query")))
            "remove" -> prefs.removeSearch(requireNotNull(call.getString("query")))
            "clear" -> prefs.clearSearchHistory()
            "read" -> Unit
            else -> error("Acción desconocida")
        }
        JSObject().put("history", JSONArray(prefs.searchHistory.first()))
    }

    fun trackDownload(call: Call) = perform(call) {
        screen.downloadTracker.track(requireNotNull(call.getString("videoId")), requireNotNull(call.getString("jobId")),
            requireNotNull(call.getString("title")), screen.auth())
        JSObject()
    }

    fun librarySongs(call: Call) = perform(call) {
        val songs = if (call.getBoolean("cached") == true) screen.library.savedSongMetadata(screen.account)
            else screen.library.getSongs(forceRefresh = call.getBoolean("refresh") == true).getOrThrow()
        JSObject().put("songs", JSONArray(screen.gson.toJson(songs)))
    }

    fun songDownload(call: Call) = perform(call) {
        val id = requireNotNull(call.getString("id"))
        val offline = screen.offline
        val state = offline.songStatesFor(screen.account)[id] ?: OfflineSongState.NONE
        when (call.getString("action")) {
            // Asked again, a failed one is downloaded again.
            "save" -> if (state == OfflineSongState.NONE || state == OfflineSongState.FAILED) {
                val track = song(requireNotNull(call.getObject("track")))
                require(track.id == id && !id.startsWith("preview|") && !id.startsWith("external|"))
                offline.pinSong(track)
            }
            "remove" -> offline.unpinSong(id)
            null -> Unit
            else -> error("Acción desconocida")
        }
        JSObject().put("state", (offline.songStatesFor(screen.account)[id] ?: OfflineSongState.NONE).name)
    }

    fun unpin(call: Call) = perform(call) {
        val key = requireNotNull(call.getString("key"))
        if (screen.offline.collectionsFor(screen.account).any { it.key == key }) screen.offline.unpin(key)
        JSObject()
    }

    fun pin(call: Call) = perform(call) {
        val tracks = requireNotNull(call.getArray("tracks"))
        val songs = (0 until tracks.length()).map { song(tracks.getJSONObject(it)) }
        require(songs.isNotEmpty())
        val id = requireNotNull(call.getString("id"))
        val (key, label) = when (call.getString("kind", "playlist")) {
            "album" -> OfflineCollection.albumKey(id) to t("Álbum", "Album")
            "playlist" -> OfflineCollection.playlistKey(id) to "Playlist"
            "mixed" -> "mixed:$id" to t("Playlist mixta", "Mixed playlist")
            else -> error("Tipo de colección desconocido")
        }
        val session = screen.auth()
        // A song that does not allow a copy is left out; it does not stop the others.
        val allowed = songs.filter { screen.musicApi.canKeepOffline(listOf(it.asMusicTrack()), session) }
        if (allowed.isEmpty()) return@perform JSObject().put("restricted", true)
        check(screen.auth() == session)
        val isNew = screen.offline.collectionsFor(screen.account).none { it.key == key }
        screen.offline.pin(OfflineCollection(key, requireNotNull(call.getString("title")),
            "$label · ${t("${allowed.size} canciones", "${allowed.size} songs")}", allowed.first().coverArt, allowed, System.currentTimeMillis()))
        check(screen.offline.collectionsFor(screen.account).any { it.key == key })
        if (isNew) screen.showDownloadNotifications()
        JSObject().put("omitted", songs.size - allowed.size)
    }
}
