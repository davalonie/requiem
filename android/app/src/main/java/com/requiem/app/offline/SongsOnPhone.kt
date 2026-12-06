package com.requiem.app.offline

import com.requiem.app.data.api.Song
import com.requiem.app.homelab.MusicTrack

/** The songs this phone can play without a connection, with the best metadata it knows, by title. */
fun songsOnPhone(available: Set<String>, metadata: Map<String, Song>): List<Song> =
    available.map { id -> metadata[id] ?: MusicTrack("navidrome", id, id, "").toSong() }
        .sortedBy { it.title.lowercase() }
