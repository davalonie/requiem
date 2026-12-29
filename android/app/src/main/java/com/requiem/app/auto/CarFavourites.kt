package com.requiem.app.auto

import com.requiem.app.core.PlaybackHost
import com.requiem.app.data.api.Song
import com.requiem.app.data.repository.LibraryRepository
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.MusicTrack
import com.requiem.app.homelab.TrackPreference
import com.requiem.app.homelab.asMusicTrack
import com.requiem.app.homelab.checked
import com.requiem.app.playback.isPreview
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Likes a song from outside the library, or takes it back. The server keeps its heart and its stars together and is
 * always sent both, so they are read again first: the phone may have changed them since the car did.
 */
internal suspend fun MusicApi.likeOutside(owner: String, track: MusicTrack, on: Boolean) {
    val saved = trackPreferences().checked().items.find { it.track.source == track.source && it.track.sourceId == track.sourceId }
    saveTrackPreference(owner, saved?.copy(favorite = on) ?: TrackPreference(track, on)).checked()
}

/**
 * Which songs the person likes, for the heart of the car. A song that comes from a generated list or a radio does not
 * say it, so the favourites are read apart: those of the library and those from outside it.
 */
@Singleton
class CarFavourites @Inject constructor(
    private val library: LibraryRepository,
    private val musicApi: MusicApi,
    private val prefs: PreferencesRepository,
) {
    private data class Known(val account: String, val songs: List<Song>, val outside: Map<String, TrackPreference>)

    @Volatile private var known: Known? = null
    private val _changes = MutableStateFlow(0)
    /** Rises when the answer of [likes] may be another. */
    val changes: StateFlow<Int> = _changes.asStateFlow()

    private fun mine() = known?.takeIf { it.account == prefs.accountNamespace }

    /** The favourites as the server has them now, or null when it does not answer. */
    suspend fun load(): List<Song>? {
        val account = prefs.accountNamespace
        val songs = library.getFavorites().getOrNull()?.let { it.starred?.song.orEmpty() } ?: return null
        // A server without them, or that fails, does not hide the favourites of the library.
        val outside = runCatching { musicApi.trackPreferences().checked().items }.getOrNull()
            ?: mine()?.outside?.values.orEmpty()
        if (account != prefs.accountNamespace) return null
        known = Known(account, songs, outside.associateBy { it.track.toSong().id })
        _changes.value++
        return songs + outside.filter { it.favorite }.map { carSong(it.track) }
    }

    fun likes(song: Song): Boolean {
        val here = mine() ?: return !song.starred.isNullOrEmpty()
        return if (song.isPreview()) here.outside[song.id]?.favorite == true
            else here.songs.any { it.id == song.id }
    }

    /** Likes [song] or takes it back, at once on the screens and then on the server; false when it refuses. */
    suspend fun toggle(song: Song, host: PlaybackHost): Boolean {
        val before = known
        val account = prefs.cachedAuth
        val on = !likes(song)
        val now = if (on) java.time.Instant.now().toString() else null
        fun show(starred: String?) = host.update { if (it.id == song.id) it.copy(starred = starred) else it }
        mine()?.let { here ->
            known = if (song.isPreview())
                here.copy(outside = here.outside + (song.id to TrackPreference(song.asMusicTrack(), on)))
                else here.copy(songs = if (on) here.songs + song.copy(starred = now) else here.songs.filter { it.id != song.id })
        }
        if (!song.isPreview()) show(now)
        _changes.value++
        val saved = if (song.isPreview())
            runCatching { musicApi.likeOutside(account.userId, song.asMusicTrack(), on) }.isSuccess
        else (if (on) library.star(song.id) else library.unstar(song.id)).isSuccess
        if (account != prefs.cachedAuth) return saved
        if (saved) library.notifyLibraryChanged() else {
            known = before
            if (!song.isPreview()) show(song.starred)
            _changes.value++
        }
        return saved
    }
}
