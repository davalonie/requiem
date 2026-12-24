package com.requiem.app.web

import com.requiem.app.t
import android.content.Intent
import android.net.Uri
import androidx.lifecycle.lifecycleScope
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.homelab.ManualInboxFailure
import com.requiem.app.homelab.checkedInbox
import com.requiem.app.homelab.manualUploadAccountMatches
import com.requiem.app.homelab.pickedMp3Body
import app.tauri.plugin.JSObject
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

/** The orders that take a file of the phone, or go on in the browser. */
class FileCommands(private val screen: MainActivity) {
    fun openBulkImport(call: Call) {
        runCatching {
            val address = screen.auth().serverUrl.trimEnd('/') + "/?abrir=importar-todo"
            screen.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(address)))
        }.onSuccess { call.resolve() }.onFailure { call.reject(t("No se pudo abrir la importación en el navegador.", "Could not open the import in the browser.")) }
    }

    fun pickCover(call: Call) {
        val kind = call.getString("kind")
        // `artist`: the photo of an artist of the library (#95).
        pick(call, arrayOf("image/jpeg", "image/png", "image/webp"), kind in setOf("local", "mixed", "artist"),
            { if (kind == "artist") t("No se pudo guardar la foto. Elige una imagen JPEG, PNG o WebP de hasta 8 MiB y 24 megapíxeles.", "Could not save the photo. Choose a JPEG, PNG or WebP image of up to 8 MiB and 24 megapixels.")
              else t("No se pudo guardar la portada. Elige una imagen de hasta 8 MiB.", "Could not save the cover. Choose an image of up to 8 MiB.") }) { account, id, uri ->
            val authorized = { manualUploadAccountMatches(account, screen.prefs.cachedAuth) }
            val body = com.requiem.app.homelab.playlistCoverBody { screen.contentResolver.openInputStream(uri) }
            check(authorized())
            val response = if (kind == "artist") screen.musicApi.chooseArtistPhoto(id, account.userId, body, account)
                else screen.musicApi.uploadCover(requireNotNull(kind), id, account.userId, body, account)
            check(response.isSuccessful && authorized())
        }
    }

    fun pickManualAudio(call: Call) {
        val revision = call.getInt("revision")
        pick(call, arrayOf("audio/mpeg", "audio/mp3"), revision != null, { error ->
            (error as? ManualInboxFailure)?.userMessage
                ?: t("No se pudo guardar el MP3. Actualiza la bandeja antes de reintentar.", "Could not save the MP3. Refresh the list before retrying.")
        }) { account, id, uri ->
            val authorized = { manualUploadAccountMatches(account, screen.prefs.cachedAuth) }
            pickedMp3Body(screen.contentResolver, uri, authorized).use { body ->
                withTimeout(330_000) { screen.musicApi.uploadManualInbox(id, requireNotNull(revision), body, account).checkedInbox() }
            }
            check(authorized())
        }
    }

    /** The account that opened the picker is the one that sends the file, or nobody does. */
    private fun pick(call: Call, types: Array<String>, valid: Boolean, problem: (Exception) -> String, send: suspend (AuthSnapshot, String, Uri) -> Unit) {
        screen.lifecycleScope.launch {
            val id = call.getString("id")
            val (account, file) = try {
                require(valid && !id.isNullOrBlank())
                screen.auth() to screen.pickFile(types)
            } catch (_: Exception) {
                call.reject(t("No se pudo abrir el selector de archivos.", "Could not open the file picker."))
                return@launch
            }
            try {
                if (file != null) send(account, id, file)
                call.resolve(JSObject().put("cancelled", file == null))
            } catch (e: Exception) {
                call.reject(problem(e))
            }
        }
    }
}
