package com.requiem.app.data.lists

import android.content.Context
import android.util.AtomicFile
import com.google.gson.Gson
import com.google.gson.JsonObject
import com.requiem.app.data.api.Playlist
import com.requiem.app.data.api.PlaylistDetail
import com.requiem.app.data.api.Song
import com.requiem.app.data.api.SubsonicResponse
import com.requiem.app.data.api.SubsonicResponseWrapper
import com.requiem.app.data.cache.PlaylistCache
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.MixedPlaylist
import com.requiem.app.playback.NetworkMonitor
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.File
import javax.inject.Inject
import javax.inject.Singleton

/** The songs a playlist has now, as the person sees it. [key] as in the downloads: `playlist:ID` or `mixed:ID`. */
data class ListSeen(val account: String, val key: String, val title: String, val songs: List<Song>)

/** [OfflineLists] on this phone: its files, its connection and when to send what is waiting. */
@Singleton
class PhoneLists @Inject constructor(
    @ApplicationContext private val context: Context,
    private val prefs: PreferencesRepository,
    cache: PlaylistCache,
    private val http: OkHttpClient,
    private val network: NetworkMonitor,
    private val gson: Gson,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val messages: SharedFlow<String> = _messages.asSharedFlow()
    private val _seen = MutableSharedFlow<ListSeen>(extraBufferCapacity = 64)
    /** Each list when the phone learns its songs or the person changes them. */
    val seen: SharedFlow<ListSeen> = _seen.asSharedFlow()
    private val unsent = MutableStateFlow("" to emptyList<String>())

    /** `local:ID`, `mixed:ID` and `favourites`: what [account] changed and the server does not have yet. */
    fun unsent(account: String): List<String> = unsent.value.takeIf { it.first == account }?.second.orEmpty()

    private val files = object : DraftShelf {
        private fun file(account: String) = File(context.filesDir, "playlist-changes-$account.json")
        override fun read(account: String): String? {
            if (account.isBlank()) return null
            val file = AtomicFile(file(account))
            if (!file.baseFile.exists() && !File(file.baseFile.path + ".bak").exists()) return null
            return file.readFully().toString(Charsets.UTF_8)
        }
        override fun write(account: String, text: String) {
            check(account.isNotBlank())
            val file = AtomicFile(file(account))
            val stream = file.startWrite()
            try { stream.write(text.toByteArray()); file.finishWrite(stream) }
            catch (e: Exception) { file.failWrite(stream); throw e }
        }
        override fun setAside(account: String) { file(account).renameTo(File(context.filesDir, "playlist-changes-$account.unreadable.json")) }
    }

    private val lists = OfflineLists(cache, files, gson, { prefs.cachedAuth }, { network.online }, ::send,
        seen = { account, kind, list -> toSeen(account, kind, list)?.let(_seen::tryEmit) },
        changed = ::publish, say = { _messages.tryEmit(it) })

    private fun publish(account: String, drafts: ListDrafts) {
        unsent.value = account to drafts.lists.map { "${it.kind}:${it.id}" } + if (drafts.favourites.isEmpty()) emptyList() else listOf("favourites")
    }

    init {
        scope.launch {
            prefs.authState.map { it.namespace to it.sessionId.isNotBlank() }.distinctUntilChanged().collect { (account, signedIn) ->
                if (signedIn) runCatching { publish(account, lists.waiting()) } else unsent.value = "" to emptyList()
            }
        }
        // As soon as there is a network, and now and then while the server does not answer.
        scope.launch {
            network.onlineFlow.collect { online ->
                if (!online) return@collect
                delay(SETTLE_MS)
                lists.retryNow()
                deliver()
            }
        }
        scope.launch { while (true) { delay(EVERY_MS); deliver() } }
    }

    private suspend fun deliver() {
        if (prefs.cachedAuth.sessionId.isNotBlank()) runCatching { lists.deliver() }
    }

    /** One order to the server, as the page gives it. */
    private suspend fun send(session: AuthSnapshot, ask: Ask): Answer = withContext(Dispatchers.IO) {
        val base = session.serverUrl.toHttpUrl()
        val url = requireNotNull(base.resolve(ask.path))
        require(url.scheme == base.scheme && url.host == base.host && url.port == base.port && url.username.isEmpty())
        val body = ask.body?.toRequestBody("application/json".toMediaType())
        val request = Request.Builder().url(url).tag(AuthSnapshot::class.java, session)
            .method(ask.method, body ?: if (ask.method in setOf("POST", "PUT", "PATCH")) "".toRequestBody() else null)
        if (ask.albumGroups) request.header("X-Requiem-Albums", "1")
        http.newCall(request.build()).execute().use { Answer(it.code, it.body.string()) }
    }

    /** What the page asked for: from the server or, about playlists and without it, from this phone. */
    suspend fun answer(ask: Ask, known: List<Song> = emptyList()): Answer {
        val answer = lists.answer(ask, known.filter { it.musicTrack == null || it.musicTrack.source == "navidrome" }.map { gson.toJsonTree(it).asJsonObject })
        if (answer.ok && ask.method == "GET" && ask.path == "/api/mixed-playlists") scope.launch { runCatching { lists.fetchMixed() } }
        return answer
    }

    suspend fun realId(id: String): String = lists.realId(id)

    suspend fun local(): List<Playlist>? = lists.listing(OfflineLists.LOCAL)?.map { gson.fromJson(it, Playlist::class.java) }
    suspend fun local(id: String): PlaylistDetail? = lists.list(OfflineLists.LOCAL, id)?.let { gson.fromJson(it, PlaylistDetail::class.java) }

    /** The songs of a mixed list that can sound here. */
    suspend fun mixed(id: String): List<Song>? = lists.list(OfflineLists.MIXED, id)?.let(::mixedSongs)

    /** The server gave [playlist]: kept, and returned with what the person changed on top. */
    suspend fun saw(owner: AuthSnapshot, playlist: PlaylistDetail): PlaylistDetail =
        lists.sawLocal(owner, gson.toJsonTree(playlist).asJsonObject)?.let { gson.fromJson(it, PlaylistDetail::class.java) } ?: playlist

    suspend fun star(id: String, on: Boolean): SubsonicResponse {
        val got = lists.answer(Ask("GET", "/api/library/${if (on) "star" else "unstar"}?id=${android.net.Uri.encode(id)}"))
        check(got.ok)
        return gson.fromJson(got.text, SubsonicResponseWrapper::class.java).response
    }

    private fun mixedSongs(list: JsonObject): List<Song> = gson.fromJson(list, MixedPlaylist::class.java).items.filterNot { it.pending }.map {
        it.track.toSong().let { song -> if (it.track.source == "navidrome") song.copy(coverArt = it.track.sourceId) else song }
    }

    private fun toSeen(account: String, kind: String, list: JsonObject): ListSeen? = runCatching {
        val local = kind == OfflineLists.LOCAL
        ListSeen(account, (if (local) "playlist:" else "mixed:") + list.text("id"), list.text("name").orEmpty(),
            if (local) gson.fromJson(list, PlaylistDetail::class.java).entry.orEmpty() else mixedSongs(list))
    }.getOrNull()

    private companion object {
        const val SETTLE_MS = 1_500L
        const val EVERY_MS = 30_000L
    }
}
