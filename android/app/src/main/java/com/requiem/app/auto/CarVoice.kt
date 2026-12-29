package com.requiem.app.auto

import java.text.Normalizer

/** What the Assistant understood of «pon … en Requiem»: the words said and, when it knows them, their parts. */
data class VoiceRequest(
    val query: String = "",
    val focus: Focus = Focus.ANY,
    val title: String? = null,
    val artist: String? = null,
    val album: String? = null,
    val playlist: String? = null,
) {
    enum class Focus { ANY, SONG, ARTIST, ALBUM, PLAYLIST, GENRE }

    /** «Pon música»: nothing in particular. */
    val anything: Boolean get() = query.isBlank() && listOf(title, artist, album, playlist).all { it.isNullOrBlank() }

    /** What to look for in the library: the most precise part, or every word said. */
    val words: String get() = when (focus) {
        Focus.SONG -> title
        Focus.ARTIST -> artist
        Focus.ALBUM -> album
        Focus.PLAYLIST -> playlist
        else -> null
    }?.takeIf { it.isNotBlank() } ?: query
}

/** Something the library has that may be what was asked for. */
data class VoiceMatch(val kind: Kind, val id: String, val name: String, val by: String = "") {
    enum class Kind { SONG, ARTIST, ALBUM, PLAYLIST }
}

/** Without accents, capitals or punctuation: how names are compared when they were said and not written. */
fun spoken(text: String): String = Normalizer.normalize(text, Normalizer.Form.NFD).replace(Regex("\\p{M}+"), "")
    .lowercase().replace(Regex("[^\\p{L}\\p{N}]+"), " ").trim()

private val LIKED = setOf("favoritos", "mis favoritos", "tus favoritos", "favoritas", "mis favoritas", "canciones favoritas",
    "mis canciones favoritas", "canciones que me gustan", "las canciones que me gustan", "mis me gusta",
    "favourites", "my favourites", "favorites", "my favorites", "liked songs", "my liked songs", "my favorite songs",
    "my favourite songs")

fun asksForFavourites(request: VoiceRequest): Boolean = spoken(request.words) in LIKED

/** Words that join a title and its artist, and say nothing by themselves: «Volver de Gardel», «Hello by Adele». */
private val JOINS = setOf("de", "del", "by", "la", "el", "los", "las", "the", "a", "y", "and", "en", "in", "playlist", "lista",
    "album", "disco", "cancion", "song", "mix", "musica", "music", "mi", "mis", "my", "un", "una", "some", "para", "for")

/** The words that say what is wanted: «música de Rosalía» is «rosalia». All of them when none does. */
fun tellingWords(text: String): List<String> = spoken(text).split(' ').let { said -> said.filter { it !in JOINS }.ifEmpty { said } }

/** How well [match] answers [request]: 0 when it does not. */
fun voiceScore(request: VoiceRequest, match: VoiceMatch): Int {
    val wanted = spoken(request.words)
    val name = spoken(match.name)
    if (wanted.isEmpty() || name.isEmpty()) return 0
    val by = spoken(match.by)
    val askedBy = spoken(request.artist.orEmpty())
    // The Assistant said who sings it: a song or an album of somebody else is not the one.
    if (askedBy.isNotEmpty() && match.kind in setOf(VoiceMatch.Kind.SONG, VoiceMatch.Kind.ALBUM) &&
        by.isNotEmpty() && !(" $by ".contains(" $askedBy ") || " $askedBy ".contains(" $by "))) return 0
    val said = wanted.split(' ')
    val named = name.split(' ').toSet()
    val all = named + by.split(' ')
    val telling = tellingWords(wanted)
    val base = when {
        wanted == name -> 100
        // «Volver Carlos Gardel»: the whole name, and the rest is who sings it.
        named.all { it in said } && said.all { it in all || it in JOINS } -> 90
        name.startsWith("$wanted ") -> 70
        telling.all { it in named } -> 60
        telling.all { it in all } -> 50
        else -> return 0
    }
    val focused = when (request.focus) {
        VoiceRequest.Focus.SONG -> match.kind == VoiceMatch.Kind.SONG
        VoiceRequest.Focus.ARTIST -> match.kind == VoiceMatch.Kind.ARTIST
        VoiceRequest.Focus.ALBUM -> match.kind == VoiceMatch.Kind.ALBUM
        VoiceRequest.Focus.PLAYLIST -> match.kind == VoiceMatch.Kind.PLAYLIST
        else -> false
    }
    return base + if (focused) 200 else 0
}

/** With the same score: an artist's name alone means the artist, and then a playlist of the person's own. */
private val ORDER = listOf(VoiceMatch.Kind.ARTIST, VoiceMatch.Kind.PLAYLIST, VoiceMatch.Kind.SONG, VoiceMatch.Kind.ALBUM)

/** What to play, or null when nothing of the library is it. */
fun bestVoiceMatch(request: VoiceRequest, found: List<VoiceMatch>): VoiceMatch? =
    found.map { it to voiceScore(request, it) }.filter { it.second > 0 }
        .sortedWith(compareByDescending<Pair<VoiceMatch, Int>> { it.second }.thenBy { ORDER.indexOf(it.first.kind) })
        .firstOrNull()?.first
