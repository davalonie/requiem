package com.requiem.app.auto

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.Bundle
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaConstants
import com.google.common.collect.ImmutableList
import com.requiem.app.R
import com.requiem.app.data.api.Album
import com.requiem.app.data.api.Artist
import com.requiem.app.data.api.RequiemApi
import com.requiem.app.data.api.SearchRequest
import com.requiem.app.data.api.Song
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.data.repository.LibraryRepository
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.CoverRef
import com.requiem.app.homelab.GeneratedPlaylist
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.MusicTrack
import com.requiem.app.homelab.RadioRequest
import com.requiem.app.homelab.asMusicTrack
import com.requiem.app.homelab.checked
import com.requiem.app.offline.OfflineManager
import com.requiem.app.playback.NetworkMonitor
import com.requiem.app.playback.groupByLetter
import com.requiem.app.playback.letterBucket
import com.requiem.app.playback.realTrackId
import com.requiem.app.t
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import javax.inject.Inject
import javax.inject.Singleton

/** A song with the cover it is shown with: its own, the library's, or the public still of a video. */
fun carSong(track: MusicTrack, cover: String? = null): Song = track.toSong().copy(coverArt = cover ?: coverOf(track.source, track.sourceId))

private fun coverOf(source: String, id: String): String? = when (source) {
    "navidrome" -> id
    "youtube" -> "https://i.ytimg.com/vi/$id/mqdefault.jpg"
    else -> null
}

/** What the car chose to play: [songs] from [index], from [list] when they are one. */
data class CarChoice(val songs: List<Song>, val index: Int = 0, val shuffle: Boolean = false, val list: CarList? = null)

/**
 * What the car browses, searches and asks for by voice. Every row it shows leads back here by its id, which is all a car
 * returns when the person touches it: the songs shown are remembered, so what plays is what was on the screen.
 */
@UnstableApi
@Singleton
class CarLibrary @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LibraryRepository,
    private val api: RequiemApi,
    private val musicApi: MusicApi,
    private val prefs: PreferencesRepository,
    private val offline: OfflineManager,
    private val phoneLists: com.requiem.app.data.lists.PhoneLists,
    private val network: NetworkMonitor,
    private val favourites: CarFavourites,
) {
    // ── What was shown ────────────────────────────────────────────────────────

    private class Kept(val at: Long, val songs: List<Song>)
    private val lock = Any()
    private var account = ""
    private val lists = object : LinkedHashMap<CarList, Kept>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: Map.Entry<CarList, Kept>) = size > LISTS_KEPT
    }
    private val offered = object : LinkedHashMap<String, Song>(256, 0.75f, true) {
        override fun removeEldestEntry(eldest: Map.Entry<String, Song>) = size > SONGS_KEPT
    }

    /** Nothing of one account is ever shown to another. */
    private fun <T> remembered(block: () -> T): T = synchronized(lock) {
        val now = prefs.accountNamespace
        if (now != account) { account = now; lists.clear(); offered.clear() }
        block()
    }

    private fun offer(songs: List<Song>) = remembered { songs.forEach { offered[it.id] = it } }

    /** The library changed: the next time each list is opened it is read again. */
    fun forget() = remembered { lists.clear() }

    /** [block]'s answer, or null when the server fails or takes longer than a driver waits. */
    private suspend fun <T> soon(ms: Long = WAIT_MS, block: suspend () -> T): T? = withTimeoutOrNull(ms) {
        try { block() } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
    }

    // ── Lists of songs ────────────────────────────────────────────────────────

    /** The songs of [list], in its order. [fresh] asks the server again; null when nothing is known of it. */
    suspend fun songs(list: CarList, fresh: Boolean = false): List<Song>? {
        val kept = remembered { lists[list] }
        if (!fresh && kept != null && System.currentTimeMillis() - kept.at < LIST_MS) return kept.songs
        val owner = prefs.accountNamespace
        val read = (if (network.online || list.type == "offline") soon { read(list) } else null)
            ?: kept?.songs ?: onPhone(list) ?: return null
        if (owner != prefs.accountNamespace) return null
        remembered { lists[list] = Kept(System.currentTimeMillis(), read) }
        offer(read)
        return read
    }

    private suspend fun read(list: CarList): List<Song>? = when (list.type) {
        "songs" -> repository.getSongs().getOrNull()
        "songs_letter" -> repository.getSongs().getOrNull()?.filter { letterBucket(it.title) == list.id }?.sortedBy { it.title.lowercase() }
        "favorites" -> favourites.load()
        "artist" -> repository.getArtist(list.id).getOrNull()?.artist?.song.orEmpty()
        "album" -> repository.getAlbum(list.id).getOrNull()?.album?.song
        "playlist" -> repository.getPlaylist(list.id).getOrNull()?.playlist?.let { it.entry.orEmpty() }
        "mixed" -> musicApi.playlist(list.id).checked().items.filterNot { it.pending }.map { carSong(it.track) }
        "generated" -> musicApi.homePlaylist(list.id).checked().items.orEmpty().map { carSong(it.track, it.cover) }
        "release" -> releaseSongs(list.id)
        "recent_songs" -> musicApi.summary("month").checked().recent.map { carSong(it.track) }.distinctBy { it.id }.take(RECENT_SONGS)
        "offline" -> onPhone(list)
        else -> null
    }

    /** The server may still be looking for the songs of a new release: it is asked again for a few seconds. */
    private suspend fun releaseSongs(id: String): List<Song> {
        var answer = musicApi.releaseTracks(id).checked()
        while (answer.preparing) { delay(700); answer = musicApi.releaseTracks(id).checked() }
        return answer.items.map { carSong(it.track, it.cover) }
    }

    /** What the phone knows of a list without asking the server. */
    private suspend fun onPhone(list: CarList): List<Song>? {
        val kept = offline.collectionsFor(prefs.accountNamespace)
        return when (list.type) {
            "offline" -> if (list.id == LOOSE) kept.filter { it.isSong }.flatMap { it.songs } else kept.find { it.key == list.id }?.songs
            "songs" -> known()
            "favorites" -> known().filter { !it.starred.isNullOrEmpty() }
            "artist" -> known().filter { it.artistId == list.id }
            "playlist" -> repository.cachedPlaylist(list.id)?.entry ?: kept.find { it.key == "playlist:${list.id}" }?.songs
            "mixed" -> phoneLists.mixed(list.id) ?: kept.find { it.key == "mixed:${list.id}" }?.songs
            "album" -> kept.find { it.key == "album:${list.id}" }?.songs
            else -> null
        }?.takeIf { it.isNotEmpty() || list.type == "offline" }
    }

    // ── From an id back to its songs ──────────────────────────────────────────

    /** The one song a row names. */
    suspend fun song(mediaId: String): Song? {
        val id = realTrackId(mediaId)
        remembered { offered[id] }?.let { return it }
        com.requiem.app.playback.trackContext(mediaId)?.let { context ->
            songs(CarList(context.type, CarList.unescape(context.id)))?.find { it.id == id }?.let { return it }
        }
        // The service started again after the car drew its rows.
        return repository.savedSongMetadata(prefs.accountNamespace).find { it.id == id }
            ?: soon { repository.getSongs().getOrNull() }?.find { it.id == id }
    }

    /** What a touched row plays. */
    suspend fun choice(mediaId: String): CarChoice? {
        CarList.ofShuffle(mediaId)?.let { return whole(it, shuffle = true) }
        val named = com.requiem.app.playback.trackContext(mediaId) ?: return song(mediaId)?.let { CarChoice(listOf(it)) }
        val list = CarList(named.type, CarList.unescape(named.id))
        val songs = songs(list)
        val index = songs?.indexOfFirst { it.id == named.trackId } ?: -1
        // The list changed meanwhile: better the song that was touched than another one.
        return if (songs != null && index >= 0) CarChoice(songs, index, list = list)
            else song(mediaId)?.let { CarChoice(listOf(it)) }
    }

    private suspend fun whole(list: CarList, shuffle: Boolean = false): CarChoice? =
        songs(list)?.takeIf { it.isNotEmpty() }
            ?.let { CarChoice(it, if (shuffle) it.indices.random() else 0, shuffle, list) }

    /** «Pon música», with nothing to go on with. */
    suspend fun anything(): CarChoice? {
        if (!network.online) return soon { onTheRoad() }
        return whole(CarList("generated", "daily")) ?: whole(CarList("favorites"), shuffle = true)
            ?: whole(CarList("songs"), shuffle = true) ?: onTheRoad()
    }

    private fun onTheRoad(): CarChoice? = offline.collectionsFor(prefs.accountNamespace).flatMap { it.songs }.distinctBy { it.id }
        .takeIf { it.isNotEmpty() }?.let { CarChoice(it, it.indices.random(), shuffle = true) }

    /** A queue of songs that go with [song]; empty when nothing does. */
    suspend fun radio(song: Song): List<Song> = soon(RADIO_MS) {
        musicApi.radio(RadioRequest(song.asMusicTrack())).checked().items.map { carSong(it.track, it.cover) }
    }.orEmpty().filter { it.id != song.id }

    // ── By voice ──────────────────────────────────────────────────────────────

    /** What «pon … en Requiem» plays: something of the library, one of its lists, or else the first song from outside. */
    suspend fun spokenChoice(request: VoiceRequest): CarChoice? = coroutineScope {
        if (asksForFavourites(request)) return@coroutineScope whole(CarList("favorites"), shuffle = true)
        val named = async { playlists() }
        val made = async { generated() }
        val words = request.words
        var found = soon { repository.search(words).getOrNull()?.searchResult3 }
        if (found != null && found.song.isEmpty() && found.album.isEmpty() && found.artist.isEmpty()) {
            // «Volver de Gardel»: without the little words, which are in no title.
            val fewer = tellingWords(words).joinToString(" ")
            if (fewer.isNotBlank() && fewer != spoken(words)) found = soon { repository.search(fewer).getOrNull()?.searchResult3 }
        }
        val songs = found?.song ?: known()
        offer(songs)
        val matches = named.await().map { VoiceMatch(VoiceMatch.Kind.PLAYLIST, it.folder, it.title) } +
            made.await().flatMap { list ->
                setOf(list.name, generatedName(list.key, list.name)).map { VoiceMatch(VoiceMatch.Kind.PLAYLIST, "generated_id_${list.key}", it) }
            } +
            songs.map { VoiceMatch(VoiceMatch.Kind.SONG, it.id, it.title, it.artist) } +
            found?.album.orEmpty().map { VoiceMatch(VoiceMatch.Kind.ALBUM, it.id, it.name, it.artist) } +
            found?.artist.orEmpty().map { VoiceMatch(VoiceMatch.Kind.ARTIST, it.id, it.name) }
        val best = bestVoiceMatch(request, matches)
        when (best?.kind) {
            VoiceMatch.Kind.SONG -> songs.find { it.id == best.id }?.let { CarChoice(listOf(it)) }
            VoiceMatch.Kind.ALBUM -> whole(CarList("album", best.id))
            VoiceMatch.Kind.ARTIST -> whole(CarList("artist", best.id), shuffle = true)
            VoiceMatch.Kind.PLAYLIST -> carListOf(best.id)?.let { whole(it) }
            null -> null
        } ?: outside(listOfNotNull(request.title, request.artist).joinToString(" ").ifBlank { request.query })
            .firstOrNull()?.let { CarChoice(listOf(it)) }
    }

    /** The songs the phone knows by name, for when the server does not answer. */
    private suspend fun known(): List<Song> =
        (offline.collectionsFor(prefs.accountNamespace).flatMap { it.songs } + repository.savedSongMetadata(prefs.accountNamespace))
            .distinctBy { it.id }

    private suspend fun outside(query: String): List<Song> = if (query.isBlank() || !network.online) emptyList() else soon {
        val answer = api.search(SearchRequest(query = query, source = prefs.searchSource.first()))
        answer.body()?.songs.orEmpty().map {
            carSong(MusicTrack("youtube", it.videoId, it.title, it.channel, it.album.orEmpty(), it.duration.takeIf { s -> s > 0 }?.toDouble()),
                it.thumbnail.ifBlank { null })
        }
    }.orEmpty().also(::offer)

    // ── The tree ──────────────────────────────────────────────────────────────

    private class Named(val folder: String, val title: String, val count: Int, val cover: String?)

    /** The person's playlists: Navidrome's and those with songs from outside, as one kind of thing. */
    private suspend fun playlists(): List<Named> = coroutineScope {
        val mixed = async { soon { musicApi.playlists().checked().playlists }.orEmpty() }
        val own = (if (network.online) soon { repository.getPlaylists().getOrNull()?.playlists?.playlist } else null)
            ?: repository.cachedPlaylists().orEmpty()
        own.map { Named("playlist_id_${it.id}", it.name, it.songCount, it.coverArt) } +
            mixed.await().map { Named("mixed_id_${it.id}", it.name, it.itemCount, it.coverArt) }
    }

    private suspend fun generated(): List<GeneratedPlaylist> =
        soon { musicApi.homePlaylists().checked().playlists }.orEmpty().filter { it.state == "ready" && it.count > 0 }

    /** The rows inside [folder]. */
    suspend fun children(folder: String, tabs: Int?): List<MediaItem> = withContext(Dispatchers.Default) { rows(folder, tabs) }

    private suspend fun rows(folder: String, tabs: Int?): List<MediaItem> {
        carListOf(folder)?.let { list ->
            if (list.type != "songs") return songRows(list, songs(list, fresh = true).orEmpty())
            val all = songs(list, fresh = true).orEmpty()
            // A–Z folders instead of one enormous list, which the car cuts short.
            return if (all.size <= FLAT_LIST_MAX) songRows(list, all)
                else listOf(shuffleRow(list)) + letters("songs_letter_", all, Song::title)
        }
        return when (folder) {
            "root" -> carTabs(tabs).map(::tab)
            CarTab.HOME.id -> home()
            CarTab.RECENT.id -> recent()
            CarTab.PLAYLISTS.id -> listOf(favouritesRow()) + playlists().map { row(it.folder, it.title, songCount(it.count), it.cover, R.drawable.ic_car_playlist) }
            CarTab.LIBRARY.id -> listOf(
                category("downloads", t("Descargas", "Downloads"), R.drawable.ic_car_download),
                category("artists", t("Artistas", "Artists"), R.drawable.ic_car_artist, grid = true),
                category("albums", t("Álbumes", "Albums"), R.drawable.ic_car_album, grid = true),
                category("songs", t("Canciones", "Songs"), R.drawable.ic_car_song),
                category("recent_added", t("Añadido recientemente", "Recently added"), R.drawable.ic_car_recent, grid = true))
            "downloads" -> downloads()
            "recent_added" -> albums("newest", 100)
            "albums" -> allAlbums().let { if (it.size <= FLAT_LIST_MAX) it.map(::album) else letters("albums_letter_", it, Album::name) }
            "artists" -> artists().let { if (it.size <= FLAT_LIST_MAX) it.map(::artist) else letters("artists_letter_", it, Artist::name) }
            else -> when {
                folder.startsWith("albums_letter_") -> ofLetter(allAlbums(), folder, Album::name).map(::album)
                folder.startsWith("artists_letter_") -> ofLetter(artists(), folder, Artist::name).map(::artist)
                folder.startsWith("artist_id_") -> artistPage(folder.removePrefix("artist_id_"))
                else -> emptyList()
            }
        }
    }

    /** As Inicio on the phone: where the person was, what is made for them, and what is new. */
    private suspend fun home(): List<MediaItem> = coroutineScope {
        if (!network.online) return@coroutineScope downloads()
        val recent = async { soon { musicApi.recentPlaylists().checked().playlists }.orEmpty().take(HOME_ROW) }
        val made = async { generated() }
        val releases = async { soon { musicApi.releases().checked().items }.orEmpty().filter { !it.upcoming }.take(HOME_ROW) }
        val frequent = async { albums("frequent", HOME_ROW, t("Tus álbumes más escuchados", "Your most played albums")) }
        val newest = async { albums("newest", HOME_ROW, t("Añadido recientemente", "Recently added")) }
        val session = prefs.cachedAuth
        val goOn = t("Seguir escuchando", "Keep listening")
        val rows = recent.await().map { p ->
            val folder = when (p.kind) { "local" -> "playlist_id_"; "mixed" -> "mixed_id_"; else -> "generated_id_" } + p.id
            row(folder, if (p.kind == "generated") generatedName(p.id, p.name) else p.name, null,
                p.coverArt ?: p.covers.cover(), R.drawable.ic_car_playlist, goOn)
        } + made.await().map { list ->
            row("generated_id_${list.key}", generatedName(list.key, list.name), songCount(list.count), list.covers.cover(),
                R.drawable.ic_car_playlist, t("Hecho para ti", "Made for you"))
        } + releases.await().map { release ->
            val cover = if (release.hasCover) "${session.serverUrl.trimEnd('/')}/api/home/releases/${release.id}/cover?account=${session.namespace}" else null
            row("release_id_${release.id}", release.title, release.artist, cover, R.drawable.ic_car_album,
                t("Novedades para ti", "New releases for you"))
        } + frequent.await() + newest.await()
        // Nothing arrived: there is a network, but the server is not there.
        if (rows.isEmpty()) downloads() else listOf(favouritesRow(goOn)) + rows
    }

    private fun List<CoverRef>?.cover(): String? = this?.firstOrNull()?.let { it.cover ?: coverOf(it.source, it.sourceId) }

    private suspend fun recent(): List<MediaItem> = coroutineScope {
        val albums = async { albums("recent", HOME_ROW, t("Álbumes", "Albums")) }
        val list = CarList("recent_songs")
        val songs = songs(list, fresh = true).orEmpty()
        albums.await() + songs.map { songRow(it, list.songId(it.id), t("Canciones", "Songs")) }
    }

    private suspend fun artistPage(id: String): List<MediaItem> {
        val artist = soon { repository.getArtist(id).getOrNull()?.artist } ?: return emptyList()
        val list = CarList("artist", id)
        val songs = artist.song.orEmpty()
        // Left out by the server when there are none, and then Gson leaves it null in spite of its type.
        @Suppress("USELESS_CAST") val albums = (artist.album as List<Album>?).orEmpty()
        remembered { lists[list] = Kept(System.currentTimeMillis(), songs) }
        offer(songs)
        return (if (songs.size > 1) listOf(shuffleRow(list)) else emptyList()) +
            albums.map { album(it, t("Álbumes", "Albums")) } +
            songs.map { songRow(it, list.songId(it.id), t("Canciones", "Songs")) }
    }

    private fun downloads(): List<MediaItem> {
        val kept = offline.collectionsFor(prefs.accountNamespace).sortedByDescending { it.pinnedAt }
        val group = t("Descargas", "Downloads")
        val loose = kept.count { it.isSong }
        return kept.filter { !it.isSong }.map {
            row("offline_id_${it.key}", it.title, it.subtitle, it.coverArt, if (it.isAlbum) R.drawable.ic_car_album else R.drawable.ic_car_playlist, group)
        } + if (loose > 0) listOf(row("offline_id_$LOOSE", t("Canciones descargadas", "Downloaded songs"), songCount(loose), null,
            R.drawable.ic_car_download, group)) else emptyList()
    }

    private suspend fun artists(): List<Artist> =
        soon { repository.getArtists().getOrNull()?.artists?.index?.flatMap { it.artist } }.orEmpty()

    private suspend fun allAlbums(): List<Album> = soon(LONG_MS) {
        val all = mutableListOf<Album>()
        do {
            val page = repository.getAlbumList("alphabeticalByName", size = PAGE, offset = all.size).getOrThrow().albumList2?.album.orEmpty()
            all += page
        } while (page.size == PAGE)
        all
    }.orEmpty()

    private suspend fun albums(type: String, size: Int, group: String? = null): List<MediaItem> =
        soon { repository.getAlbumList(type, size = size).getOrNull()?.albumList2?.album }.orEmpty().map { album(it, group) }

    // ── Search ────────────────────────────────────────────────────────────────

    suspend fun search(query: String): List<MediaItem> = withContext(Dispatchers.Default) {
        val words = query.trim()
        if (words.isBlank()) return@withContext emptyList()
        val outside = async { outside(words) }
        val lists = async { playlists().filter { spoken(words) in spoken(it.title) }.take(5) }
        val found = if (network.online) soon { repository.search(words).getOrNull()?.searchResult3 } else null
        val songs = found?.song ?: known().filter { spoken(words) in spoken("${it.title} ${it.artist} ${it.album.orEmpty()}") }.take(20)
        offer(songs)
        songs.map { songRow(it, it.id, t("Canciones", "Songs")) } +
            found?.artist.orEmpty().map { artist(it, t("Artistas", "Artists")) } +
            found?.album.orEmpty().map { album(it, t("Álbumes", "Albums")) } +
            lists.await().map { row(it.folder, it.title, songCount(it.count), it.cover, R.drawable.ic_car_playlist, "Playlists") } +
            outside.await().map { songRow(it, it.id, "YouTube") }
    }

    // ── Rows ──────────────────────────────────────────────────────────────────

    private fun icon(id: Int): Uri = Uri.Builder().scheme(ContentResolver.SCHEME_ANDROID_RESOURCE)
        .authority(context.packageName).appendPath(id.toString()).build()

    private fun account(): AuthSnapshot = prefs.cachedAuth

    private fun row(id: String, title: String, subtitle: String? = null, cover: String? = null, icon: Int? = null,
                       group: String? = null, extras: Bundle.() -> Unit = {}): MediaItem =
        MediaItem.Builder().setMediaId(id).setMediaMetadata(MediaMetadata.Builder().setIsBrowsable(true).setIsPlayable(false)
            .setTitle(title).setSubtitle(subtitle).setArtworkUri(CarCovers.uri(context, cover, account()) ?: icon?.let(::icon))
            .setExtras(Bundle().apply { group?.let { putString(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_GROUP_TITLE, it) }; extras() })
            .build()).build()

    private fun tab(tab: CarTab): MediaItem {
        val (title, icon) = when (tab) {
            CarTab.HOME -> t("Inicio", "Home") to R.drawable.ic_car_home
            CarTab.RECENT -> t("Recientes", "Recent") to R.drawable.ic_car_recent
            CarTab.PLAYLISTS -> "Playlists" to R.drawable.ic_car_playlist
            CarTab.LIBRARY -> t("Biblioteca", "Library") to R.drawable.ic_car_library
        }
        return row(tab.id, title, icon = icon) {
            putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, when (tab) {
                CarTab.HOME, CarTab.RECENT -> MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM
                CarTab.PLAYLISTS -> MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM
                CarTab.LIBRARY -> MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_CATEGORY_LIST_ITEM
            })
        }
    }

    private fun category(id: String, title: String, icon: Int, grid: Boolean = false) = row(id, title, icon = icon) {
        if (grid) putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
    }

    private fun favouritesRow(group: String? = null) = row("favorites", t("Favoritos", "Favourites"), icon = R.drawable.ic_car_heart, group = group)

    private fun album(album: Album, group: String? = null) =
        row("album_id_${album.id}", album.name, album.artist, album.coverArt, R.drawable.ic_car_album, group)
    private fun album(album: Album) = album(album, null)

    private fun artist(artist: Artist, group: String? = null) = row("artist_id_${artist.id}", artist.name, when {
        artist.albumCount == 1 -> t("1 álbum", "1 album")
        artist.albumCount > 0 -> t("${artist.albumCount} álbumes", "${artist.albumCount} albums")
        artist.songCount > 0 -> songCount(artist.songCount)
        else -> null
    }, artist.coverArt, R.drawable.ic_car_artist, group)
    private fun artist(artist: Artist) = artist(artist, null)

    private fun <T> letters(prefix: String, items: List<T>, name: (T) -> String): List<MediaItem> =
        groupByLetter(items, name).map { (letter, group) -> row(prefix + letter, letter, "${group.size}") }

    private fun <T> ofLetter(items: List<T>, folder: String, name: (T) -> String): List<T> =
        groupByLetter(items, name).find { it.first == folder.substringAfterLast('_') }?.second.orEmpty()

    private fun shuffleRow(list: CarList): MediaItem = MediaItem.Builder().setMediaId(list.shuffleId)
        .setMediaMetadata(MediaMetadata.Builder().setIsBrowsable(false).setIsPlayable(true)
            .setTitle(t("Aleatorio", "Shuffle")).setArtworkUri(icon(R.drawable.ic_car_shuffle)).build()).build()

    private fun songRows(list: CarList, songs: List<Song>): List<MediaItem> =
        (if (songs.size > 1) listOf(shuffleRow(list)) else emptyList()) + songs.map { songRow(it, list.songId(it.id)) }

    /** Only what a row shows: the song itself stays here, or a long list would not fit in what a car takes at once. */
    fun songRow(song: Song, mediaId: String, group: String? = null): MediaItem = MediaItem.Builder().setMediaId(mediaId)
        .setMediaMetadata(MediaMetadata.Builder().setIsBrowsable(false).setIsPlayable(true)
            .setTitle(song.title).setArtist(song.artist).setAlbumTitle(song.album)
            .setArtworkUri(CarCovers.uri(context, song.coverArt, account()) ?: icon(R.drawable.ic_car_song))
            .setSupportedCommands(ImmutableList.of(ROW_QUEUE, ROW_RADIO))
            .setExtras(Bundle().apply {
                group?.let { putString(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_GROUP_TITLE, it) }
                if (offline.songStatesFor(prefs.accountNamespace)[song.id]?.here == true)
                    putLong(MediaConstants.EXTRAS_KEY_DOWNLOAD_STATUS, MediaConstants.EXTRAS_VALUE_STATUS_DOWNLOADED)
            }).build()).build()

    companion object {
        /** What each song's row offers besides playing it. */
        const val ROW_QUEUE = "com.requiem.app.ROW_QUEUE"
        const val ROW_RADIO = "com.requiem.app.ROW_RADIO"
        private const val LOOSE = "songs"
        private const val FLAT_LIST_MAX = 150
        private const val HOME_ROW = 10
        private const val RECENT_SONGS = 30
        private const val PAGE = 500
        private const val LISTS_KEPT = 30
        private const val SONGS_KEPT = 5000
        private const val LIST_MS = 10 * 60_000L
        private const val WAIT_MS = 8_000L
        private const val LONG_MS = 20_000L
        /** The server asks YouTube Music, and may have to start its helper first. */
        private const val RADIO_MS = 25_000L
    }
}

internal fun songCount(n: Int): String = if (n == 1) t("1 canción", "1 song") else t("$n canciones", "$n songs")
