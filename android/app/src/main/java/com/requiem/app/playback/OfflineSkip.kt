package com.requiem.app.playback

import com.requiem.app.t

/** What is said when Core goes on without a connection (#70). */
object OfflineSkip {
    fun notice(skipped: Int): String =
        if (skipped == 1) t("Sin conexión: se salta una canción que no está en el teléfono.", "Offline: skipping a song that is not on the phone.")
        else t("Sin conexión: se saltan $skipped canciones que no están en el teléfono.", "Offline: skipping $skipped songs that are not on the phone.")

    fun nothingOnPhone(): String = t("Sin conexión: ninguna de las siguientes canciones está guardada en el teléfono.", "Offline: none of the next songs is saved on the phone.")
}
