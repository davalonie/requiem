package com.requiem.app.playback

import com.requiem.app.t

/**
 * When a song cannot be loaded and retrying did not help, playback goes on with the next song
 * of the queue that is already on the phone (downloaded, or kept from having been played).
 */
object OfflineSkip {
    /** How many songs are passed over to reach [target] in [upcoming], the failed one included. */
    data class Jump(val target: Int, val skipped: Int)

    /** [upcoming] is the play order after the failed song; null when none of it is on the phone. */
    fun next(upcoming: List<Int>, onPhone: (Int) -> Boolean): Jump? {
        val at = upcoming.indexOfFirst(onPhone)
        return if (at < 0) null else Jump(upcoming[at], at + 1)
    }

    fun notice(skipped: Int): String =
        if (skipped == 1) t("Sin conexión: se salta una canción que no está en el teléfono.", "Offline: skipping a song that is not on the phone.")
        else t("Sin conexión: se saltan $skipped canciones que no están en el teléfono.", "Offline: skipping $skipped songs that are not on the phone.")

    fun nothingOnPhone(): String = t("Sin conexión: ninguna de las siguientes canciones está guardada en el teléfono.", "Offline: none of the next songs is saved on the phone.")
}
