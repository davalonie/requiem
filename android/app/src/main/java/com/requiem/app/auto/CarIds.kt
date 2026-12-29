package com.requiem.app.auto

import com.requiem.app.t

/** The entries the car shows across the top, in order. Android Auto shows four at most, and says how many it takes. */
enum class CarTab(val id: String) { HOME("home"), RECENT("recent"), PLAYLISTS("playlists"), LIBRARY("library") }

fun carTabs(limit: Int?): List<CarTab> = CarTab.entries.take((limit ?: 4).coerceIn(1, 4))

/**
 * A list of songs of the car: [type] says where it comes from ("album", "playlist", "mixed", "generated"…) and [id]
 * which one. It is what a song of the car, or the Shuffle row above it, names to queue everything around it.
 */
data class CarList(val type: String, val id: String = "") {
    /** «Aleatorio», the first row of a list. */
    val shuffleId: String get() = "shuffle|$type|${escape(id)}"
    /** One of its songs: a tap queues the whole list from it. */
    fun songId(song: String): String = "track|$type|${escape(id)}|$song"

    companion object {
        fun ofShuffle(mediaId: String): CarList? {
            val parts = mediaId.split('|')
            return if (parts.size == 3 && parts[0] == "shuffle") CarList(parts[1], unescape(parts[2])) else null
        }

        // `|` separates the parts of an id, and what the server names a list may contain anything.
        fun escape(id: String) = id.replace("%", "%25").replace("|", "%7C")
        fun unescape(id: String) = id.replace("%7C", "|").replace("%25", "%")
    }
}

/** The folders that are one list of songs, by the start of their id. */
private val FOLDERS = mapOf("album_id_" to "album", "playlist_id_" to "playlist", "mixed_id_" to "mixed",
    "generated_id_" to "generated", "release_id_" to "release", "offline_id_" to "offline", "songs_letter_" to "songs_letter")

/** The list behind a folder of the car, or null when the folder holds other folders. */
fun carListOf(folder: String): CarList? {
    if (folder == "favorites" || folder == "songs") return CarList(folder)
    val prefix = FOLDERS.keys.firstOrNull { folder.startsWith(it) } ?: return null
    return CarList(FOLDERS.getValue(prefix), folder.removePrefix(prefix)).takeIf { it.id.isNotBlank() }
}

/** The kind of a list as «Seguir escuchando» remembers it, or null when it is not a playlist. */
fun recentKind(type: String): String? = when (type) {
    "playlist" -> "local"
    "mixed", "generated" -> type
    else -> null
}

private fun genreName(slug: String): String = when (slug) {
    "hip-hop" -> "Hip hop"
    "rnb-soul" -> t("R&B y soul", "R&B and soul")
    "folk" -> t("Folk y cantautores", "Folk and singer-songwriters")
    "reggaeton" -> t("Reguetón", "Reggaeton")
    "latin" -> t("Latina", "Latin")
    "electronic" -> t("Electrónica", "Electronic")
    "classical" -> t("Clásica", "Classical")
    else -> slug.replaceFirstChar { it.uppercase() }
}

/** The name of a generated list in the person's language, as Inicio writes it (frontend/src/lib/home.js). */
fun generatedName(key: String, name: String): String = when (key.substringBefore(':')) {
    "daily" -> t("Mix diario", "Daily mix")
    "weekly" -> t("Requiem semanal", "Requiem weekly")
    "radar" -> t("Radar de novedades", "Release radar")
    "repeat" -> t("En bucle", "On repeat")
    "rediscover" -> t("Vuelve a escuchar", "Listen again")
    "genre" -> genreName(key.substringAfter(':')).let { t("Mix $it", "$it mix") }
    else -> name
}
