package com.requiem.app.offline

import com.requiem.app.t
import android.content.Context
import android.util.AtomicFile
import android.net.Uri
import androidx.annotation.MainThread
import androidx.media3.common.util.UnstableApi
import androidx.media3.database.StandaloneDatabaseProvider
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.datasource.cache.CacheDataSource
import androidx.media3.datasource.cache.ContentMetadata
import androidx.media3.datasource.cache.NoOpCacheEvictor
import androidx.media3.datasource.cache.SimpleCache
import androidx.media3.exoplayer.offline.Download
import androidx.media3.exoplayer.offline.DownloadManager
import androidx.media3.exoplayer.offline.DownloadRequest
import androidx.media3.exoplayer.offline.DownloadService
import androidx.media3.exoplayer.scheduler.Requirements
import com.google.gson.Gson
import com.requiem.app.data.api.Song
import com.requiem.app.data.lists.ListSeen
import com.requiem.app.data.lists.PhoneLists
import com.requiem.app.data.repository.LibraryRepository
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.asMusicTrack
import com.requiem.app.homelab.canKeepOffline
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.distinctUntilChanged
import com.requiem.app.playback.StreamCacheKeys
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.concurrent.Executors
import javax.inject.Inject
import javax.inject.Singleton

/** Download state of one pinned collection. */
data class OfflineProgress(val done: Int, val total: Int, val failed: Int, val running: Boolean) {
    val complete: Boolean get() = !running && done == total
}

/** Why the downloads are not moving. */
enum class DownloadWait { WIFI, NETWORK }

/** A download that has just ended: whole, or with [failed] songs missing. */
data class DownloadEnd(val title: String, val failed: Int)

/**
 * Keeps albums and playlists on the phone. Pinned audio lives in its own
 * never-evicted cache (separate from the play-through LRU cache in
 * [com.requiem.app.playback.StreamCache]), filled by Media3's [DownloadManager]
 * through [OfflineDownloadService], so downloads keep going in the background
 * and survive restarts. The list of what is pinned is a JSON catalog in app
 * storage so it can be browsed without the server.
 */
@UnstableApi
@Singleton
class OfflineManager @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LibraryRepository,
    private val gson: Gson,
    private val prefs: PreferencesRepository,
    private val lists: PhoneLists,
    private val musicApi: MusicApi,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    @Volatile private var loadedAccount = ""
    private var catalogWritable = false
    private val _persistenceProblem = MutableStateFlow<String?>(null)
    val persistenceProblem = _persistenceProblem.asStateFlow()
    private val catalogFile get() = File(context.filesDir, "offline_catalog_${loadedAccount}.json")

    // One database provider for everything Media3 stores in SQLite (both caches'
    // indexes and the download index share the file). Separate SQLiteOpenHelper
    // instances on the same file can fail with "database is locked".
    val databaseProvider: StandaloneDatabaseProvider by lazy { StandaloneDatabaseProvider(context) }

    val cache: SimpleCache by lazy {
        SimpleCache(File(context.filesDir, "offline_media"), NoOpCacheEvictor(), databaseProvider)
    }

    private val httpFactory: DataSource.Factory = com.requiem.app.security.AuthenticatedMedia.factory(prefs, download = true)

    val downloadManager: DownloadManager by lazy {
        DownloadManager(context, databaseProvider, cache, httpFactory, Executors.newFixedThreadPool(2)).apply {
            maxParallelDownloads = 2
            minRetryCount = 2
            // Only on Wi-Fi (or another unmetered network): a download is many songs at once (0.5.3).
            requirements = Requirements(Requirements.NETWORK_UNMETERED)
            addListener(object : DownloadManager.Listener {
                override fun onDownloadChanged(dm: DownloadManager, download: Download, finalException: Exception?) = scheduleProgress()
                override fun onDownloadRemoved(dm: DownloadManager, download: Download) = scheduleProgress()
                override fun onIdle(dm: DownloadManager) = scheduleProgress()
                override fun onInitialized(dm: DownloadManager) = scheduleProgress()
                override fun onRequirementsStateChanged(dm: DownloadManager, requirements: Requirements, notMet: Int) {
                    // Back on Wi-Fi: what failed before is asked for again.
                    if (notMet == 0) complete()
                }
            })
        }
    }

    private val _catalog = MutableStateFlow(OfflineCatalog())
    val catalog: StateFlow<OfflineCatalog> = _catalog.asStateFlow()

    private fun ownsCatalog(account: String) =
        account.isNotBlank() && loadedAccount == account && prefs.accountNamespace == account

    fun songStatesFor(account: String): Map<String, OfflineSongState> =
        if (ownsCatalog(account)) songStates.value else emptyMap()

    fun collectionsFor(account: String): List<OfflineCollection> =
        if (ownsCatalog(account))
            catalog.value.collections else emptyList()

    private val _progress = MutableStateFlow<Map<String, OfflineProgress>>(emptyMap())
    val progress: StateFlow<Map<String, OfflineProgress>> = _progress.asStateFlow()

    private val _ends = MutableSharedFlow<DownloadEnd>(extraBufferCapacity = 8)
    val ends: SharedFlow<DownloadEnd> = _ends.asSharedFlow()

    /** What the downloads wait for, or null when nothing holds them. */
    val waiting: DownloadWait? get() = downloadManager.notMetRequirements.let { missing ->
        when {
            // Without any network both are missing.
            missing and Requirements.NETWORK != 0 -> DownloadWait.NETWORK
            missing != 0 -> DownloadWait.WIFI
            else -> null
        }
    }

    /** There is hardly any room left, which is why downloads fail. */
    val noRoom: Boolean get() = context.filesDir.usableSpace < ROOM_BYTES

    private var progressJob: Job? = null
    /** songId -> how its download is, for every song of the catalogue. */
    private val copies = MutableStateFlow<Map<String, SongCopy>>(emptyMap())

    private val _songStates = MutableStateFlow<Map<String, OfflineSongState>>(emptyMap())
    /** songId -> how it's kept on the phone (absent = not on the phone). */
    val songStates: StateFlow<Map<String, OfflineSongState>> = _songStates.asStateFlow()

    init {
        scope.launch { _catalog.collect { refreshSongStates() } }
        scope.launch { copies.collect { refreshSongStates() } }
        scope.launch { lists.seen.collect { follow(it) } }
        scope.launch(Dispatchers.Main) {
            prefs.authState.map { auth ->
                if (auth.sessionId.isBlank() || auth.userId.isBlank()) "" else auth.namespace
            }.distinctUntilChanged().collect { account ->
                downloadManager.pauseDownloads()
                progressJob?.cancel()
                loadedAccount = account
                catalogWritable = false
                _persistenceProblem.value = null
                _catalog.value = if (account.isBlank()) OfflineCatalog() else try {
                    val file = AtomicFile(catalogFile)
                    val value = if (!file.baseFile.exists() && !File(file.baseFile.path + ".bak").exists()) OfflineCatalog()
                        else OfflineCatalog.parseStored(file.readFully().toString(Charsets.UTF_8), gson)
                    catalogWritable = true
                    value
                } catch (_:Exception) {
                    _persistenceProblem.value = t("No se puede leer el catálogo sin conexión. Se conserva el archivo y se bloquean cambios para evitar pérdida de datos.", "The offline catalogue cannot be read. The file is kept and changes are blocked to avoid data loss.")
                    OfflineCatalog()
                }
                _progress.value = emptyMap()
                copies.value = emptyMap()
                // Persist stop reasons before resuming: other accounts stay paused.
                downloadManager.downloadIndex.getDownloads().use { cursor ->
                    while (cursor.moveToNext()) {
                        val id = cursor.download.request.id
                        downloadManager.setStopReason(id, if (account.isNotBlank() && id.startsWith(account + ":")) 0 else 1)
                    }
                }
                if (account.isNotBlank()) {
                    downloadManager.resumeDownloads()
                    complete()
                }
                scheduleProgress()
            }
        }
    }

    /** A read-only data source over the offline cache, to sit in front of the playback chain. */
    fun readOnlyDataSourceFactory(upstream: DataSource.Factory): DataSource.Factory =
        CacheDataSource.Factory()
            .setCache(cache)
            .setUpstreamDataSourceFactory(upstream)
            .setCacheKeyFactory { StreamCacheKeys.keyFor(it.uri.toString(), prefs.accountNamespace) }
            .setCacheWriteDataSinkFactory(null)
            .setFlags(CacheDataSource.FLAG_IGNORE_CACHE_ON_ERROR)

    fun isPinned(key: String): Boolean = _catalog.value.find(key) != null

    private fun cacheKey(songId: String) = StreamCacheKeys.keyFor(repository.getStreamUrl(songId), prefs.accountNamespace)

    /** Disk-backed check — call off the main thread. */
    fun isSongCached(songId: String): Boolean = isKeyCached(cacheKey(songId))

    /** Same check for the address a queue item streams from. Off the main thread. */
    fun isUriCached(uri: String): Boolean = isKeyCached(StreamCacheKeys.keyFor(uri, prefs.accountNamespace))

    private fun isKeyCached(key: String): Boolean {
        val length = ContentMetadata.getContentLength(cache.getContentMetadata(key))
        return length > 0 && cache.getCachedBytes(key, 0, length) == length
    }

    suspend fun cachedSongIds(songs: List<Song>): Set<String> = withContext(Dispatchers.IO) {
        songs.map { it.id }.filter { isSongCached(it) }.toSet()
    }

    suspend fun sizeBytes(): Long = withContext(Dispatchers.IO) { cache.cacheSpace }

    private fun refreshSongStates() {
        _songStates.value = offlineSongStates(_catalog.value, copies.value)
    }

    fun pinSong(song: Song) = pin(OfflineCollection.forSong(song))

    fun unpinSong(songId: String) = unpin(OfflineCollection.songKey(songId))

    @MainThread fun pin(collection: OfflineCollection) {
        if (loadedAccount.isBlank() || loadedAccount != prefs.accountNamespace) return
        val dropped = _catalog.value.find(collection.key)?.songs.orEmpty().map { it.id }.toSet()
        if (!publishCatalog(_catalog.value.upsert(collection))) return
        dropUnneeded(dropped)
        downloadManager.resumeDownloads()
        _progress.update { it + (collection.key to OfflineProgress(0, collection.songs.size, 0, running = true)) }
        complete()
        wakeService()
    }

    @MainThread fun unpin(key: String) {
        if (loadedAccount.isBlank() || loadedAccount != prefs.accountNamespace) return
        val songs = _catalog.value.find(key)?.songs.orEmpty().map { it.id }.toSet()
        if (!publishCatalog(_catalog.value.remove(key))) return
        _progress.update { it - key }
        dropUnneeded(songs)
    }

    /** Removing a download also deletes its bytes from the cache. */
    private fun dropUnneeded(songs: Set<String>) {
        val needed = _catalog.value.allSongs().map { it.id }.toSet()
        (songs - needed).forEach { downloadManager.removeDownload(cacheKey(it)) }
    }

    /**
     * Asks for every song of the downloads that is not here and that nothing is bringing: new ones, those that failed
     * and those whose order was lost with the app. What is already whole is left alone.
     */
    private fun complete() {
        val account = loadedAccount
        if (account.isBlank()) return
        scope.launch {
            val ids = _catalog.value.allSongs().map { it.id }
            val states = downloadStates()
            val missing = songsToAsk(ids, ids.mapNotNull { id -> states[cacheKey(id)]?.let { id to it } }.toMap(), ids.filter(::isSongCached).toSet())
            withContext(Dispatchers.Main) {
                if (account != loadedAccount) return@withContext
                val still = _catalog.value.allSongs().map { it.id }.toSet()
                missing.filter { it in still }.forEach { id ->
                    val url = repository.getStreamUrl(id) + if (id.contains("|")) "?purpose=offline" else ""
                    // Download ids are the cache keys, so a song shared by two pinned collections is fetched once.
                    downloadManager.addDownload(DownloadRequest.Builder(cacheKey(id), Uri.parse(url)).setCustomCacheKey(cacheKey(id)).build())
                }
                scheduleProgress()
            }
        }
    }

    /**
     * Keeps the downloads going with the app in the background, with their notification. Only while the app is on
     * screen: Android does not let it start from behind, and then they go on for as long as the app lives.
     */
    fun wakeService() {
        if (_progress.value.values.none { it.running }) return
        runCatching { DownloadService.start(context, OfflineDownloadService::class.java) }
    }

    /** Finishes the downloads left half done, for as long as [goOn] says. For the job Android runs on Wi-Fi. */
    suspend fun finish(goOn: () -> Boolean) {
        while (goOn() && loadedAccount.isBlank()) delay(500)
        withContext(Dispatchers.Main) { complete() }
        delay(2_000)
        while (goOn() && _progress.value.values.any { it.running } && withContext(Dispatchers.Main) { waiting } == null) delay(2_000)
    }

    /** A kept playlist follows the playlist: its new songs come down, and those taken out go. */
    private suspend fun follow(list: ListSeen) {
        if (!ownsCatalog(list.account)) return
        val kept = _catalog.value.find(list.key) ?: return
        val wanted = list.songs.distinctBy { it.id }
        if (kept.title == list.title && kept.songs.distinctBy { it.id }.map { it.id } == wanted.map { it.id }) return
        val known = kept.songs.associateBy { it.id }
        val auth = prefs.cachedAuth
        // A song from outside the library may not allow a copy. Without an answer it waits for the next time.
        val songs = wanted.mapNotNull { song ->
            known[song.id] ?: song.takeIf { runCatching { musicApi.canKeepOffline(listOf(it.asMusicTrack()), auth) }.getOrDefault(false) }
        }
        withContext(Dispatchers.Main) {
            val now = _catalog.value.find(list.key) ?: return@withContext
            if (!ownsCatalog(list.account) || now.title == list.title && now.songs == songs) return@withContext
            val label = now.subtitle.substringBefore(" · ")
            if (!publishCatalog(_catalog.value.upsert(now.copy(title = list.title, songs = songs, coverArt = now.coverArt ?: songs.firstOrNull()?.coverArt,
                    subtitle = "$label · ${t("${songs.size} canciones", "${songs.size} songs")}")))) return@withContext
            dropUnneeded(known.keys)
            complete()
        }
    }

    suspend fun removeAll() {
        val account = loadedAccount
        if (account.isBlank() || account != prefs.accountNamespace) return
        if (!publishCatalog(OfflineCatalog())) return
        _progress.value = emptyMap()
        // Never remove another account's downloads.
        val ids = withContext(Dispatchers.IO) { downloadStates().keys.filter { it.startsWith("$account:") } }
        withContext(Dispatchers.Main) { ids.forEach(downloadManager::removeDownload) }
        withContext(Dispatchers.IO) { cache.keys.filter { it.startsWith(account + ":") }.forEach { runCatching { cache.removeResource(it) } } }
    }

    /** Recomputes per-collection progress from the download index; coalesces bursts of events. */
    private fun scheduleProgress() {
        progressJob?.cancel()
        progressJob = scope.launch {
            val account = loadedAccount
            delay(250)
            val states = downloadStates()
            val catalog = _catalog.value
            val now = catalog.allSongs().associate { it.id to songCopy(states[cacheKey(it.id)], isSongCached(it.id)) }
            if (account != loadedAccount) return@launch
            val before = _progress.value
            copies.value = now
            _progress.value = catalog.collections.associate { c -> c.key to collectionProgress(c.songs.map { it.id }, now) }
            for (c in catalog.collections) {
                val progress = _progress.value.getValue(c.key)
                if (downloadNews(before[c.key], progress) != null) _ends.tryEmit(DownloadEnd(c.title, progress.failed))
            }
        }
    }

    /** The state of every download by its cache key. Disk-backed. */
    private fun downloadStates(): Map<String, Int> = HashMap<String, Int>().also { states ->
        runCatching {
            downloadManager.downloadIndex.getDownloads().use { cursor ->
                while (cursor.moveToNext()) cursor.download.let { states[it.request.id] = it.state }
            }
        }
    }

    private fun publishCatalog(next: OfflineCatalog): Boolean {
        if (loadedAccount.isBlank() || !catalogWritable) return false
        return try {
            commitCatalog(next, { value ->
                val file = AtomicFile(catalogFile)
                val stream = file.startWrite()
                try {
                    stream.write(value.toJson(gson).toByteArray(Charsets.UTF_8))
                    file.finishWrite(stream)
                } catch (e:Exception) { file.failWrite(stream); throw e }
            }, { _catalog.value = it })
            _persistenceProblem.value = null
            true
        } catch (_:Exception) {
            _persistenceProblem.value = t("No se pudo guardar el catálogo sin conexión. Comprueba el almacenamiento; no se han eliminado descargas.", "Could not save the offline catalogue. Check the storage; no downloads were removed.")
            false
        }
    }

    private companion object {
        const val ROOM_BYTES = 100L * 1024 * 1024
    }
}
