package com.requiem.app.data

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.os.Build
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import com.requiem.app.t
import java.io.File
import java.io.IOException
import java.security.DigestOutputStream
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response

/**
 * Puts a published version of this app in the phone, when the person asks. The file comes from the project's releases
 * and from nowhere else: whoever asks only says which version. Its checksum is compared, and Android itself refuses a
 * file with another signature or an older version.
 */
class AppUpdate(private val context: Context, private val releases: String = RELEASES) {
    /** What the person reads when it does not work. */
    class Failed(message: String) : Exception(message)

    // Without the session of Requiem, which has no business there.
    private val http = OkHttpClient.Builder().followSslRedirects(false)
        .connectTimeout(15, TimeUnit.SECONDS).readTimeout(30, TimeUnit.SECONDS).build()

    /** Comes back only when it failed: an app that is replaced is closed by Android. [tell]: the phase, and how far. */
    suspend fun install(version: String, tell: (String, Double) -> Unit) {
        if (!VERSION.matches(version)) throw Failed(t("Esa versión no existe.", "That version does not exist."))
        val folder = File(context.cacheDir, "update")
        try {
            val file = withContext(Dispatchers.IO) {
                folder.deleteRecursively()
                folder.mkdirs()
                download(version, File(folder, "Requiem.apk")) { tell("downloading", it) }
            }
            tell("installing", 1.0)
            put(file)
        } catch (_: IOException) {
            throw Failed(t("No se pudo descargar. Comprueba la conexión y el espacio libre.", "Could not download it. Check the connection and the free space."))
        } finally {
            withContext(Dispatchers.IO) { folder.deleteRecursively() }
        }
    }

    private fun open(name: String): Response {
        val response = http.newCall(Request.Builder().url("$releases/$name").build()).execute()
        if (response.isSuccessful) return response
        response.close()
        throw if (response.code == 404) Failed(t("Esa versión todavía no está publicada en GitHub.", "That version is not published on GitHub yet.")) else IOException("HTTP ${response.code}")
    }

    internal suspend fun download(version: String, file: File, tell: (Double) -> Unit): File = withContext(Dispatchers.IO) {
        val name = "v$version/Requiem-$version.apk"
        val expected = open("$name.sha256").use { it.body.source().apply { request(1024) }.buffer.snapshot().utf8() }.trim().substringBefore(' ')
        if (!CHECKSUM.matches(expected)) throw IOException("no checksum")
        val digest = MessageDigest.getInstance("SHA-256")
        open(name).use { response ->
            val size = response.body.contentLength()
            DigestOutputStream(file.outputStream(), digest).use { out ->
                val input = response.body.byteStream()
                val piece = ByteArray(64 * 1024)
                var done = 0L
                var told = 0L
                while (true) {
                    ensureActive()
                    val read = input.read(piece)
                    if (read < 0) break
                    done += read
                    if (done > MOST) throw IOException("too big")
                    out.write(piece, 0, read)
                    if (size > 0 && done - told > size / 50) {
                        told = done
                        tell(done.toDouble() / size)
                    }
                }
                if (size >= 0 && done != size) throw IOException("cut")
            }
        }
        if (digest.digest().joinToString("") { "%02x".format(it) } != expected.lowercase()) {
            throw Failed(t("El archivo no ha llegado bien y no se ha instalado. Inténtalo otra vez.", "The file did not arrive well and was not installed. Try again."))
        }
        file
    }

    /** Hands it to Android, which asks the person when it has to. */
    private suspend fun put(file: File) {
        val installer = context.packageManager.packageInstaller
        val answer = CompletableDeferred<Pair<Int, String?>>()
        val action = "${context.packageName}.UPDATE"
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
                if (status != PackageInstaller.STATUS_PENDING_USER_ACTION) {
                    answer.complete(status to intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE))
                    return
                }
                val question = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java)
                runCatching { this@AppUpdate.context.startActivity(question) }.onFailure { answer.complete(PackageInstaller.STATUS_FAILURE to null) }
            }
        }
        ContextCompat.registerReceiver(context, receiver, IntentFilter(action), ContextCompat.RECEIVER_NOT_EXPORTED)
        var session = -1
        try {
            withContext(Dispatchers.IO) {
                // What an earlier attempt left half done.
                installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
                val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
                params.setAppPackageName(context.packageName)
                params.setSize(file.length())
                // Android asks the first time. After that, it may let the app that installed this one replace it.
                if (Build.VERSION.SDK_INT >= 31) params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
                session = installer.createSession(params)
                installer.openSession(session).use { open ->
                    open.openWrite("Requiem.apk", 0, file.length()).use { out ->
                        file.inputStream().use { it.copyTo(out) }
                        open.fsync(out)
                    }
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                    open.commit(PendingIntent.getBroadcast(context, session, Intent(action).setPackage(context.packageName), flags).intentSender)
                }
            }
            val (status, detail) = withTimeoutOrNull(WAIT_MS) { answer.await() } ?: (PackageInstaller.STATUS_FAILURE_ABORTED to null)
            if (status != PackageInstaller.STATUS_SUCCESS) throw Failed(explain(status, detail))
        } finally {
            context.unregisterReceiver(receiver)
            if (session >= 0) runCatching { installer.abandonSession(session) }
        }
    }

    private fun explain(status: Int, detail: String?) = when (status) {
        PackageInstaller.STATUS_FAILURE_ABORTED -> t("No se ha instalado. Puedes hacerlo cuando quieras.", "It was not installed. You can do it whenever you like.")
        PackageInstaller.STATUS_FAILURE_STORAGE -> t("No hay espacio en el teléfono para instalarla.", "There is no room on the phone to install it.")
        PackageInstaller.STATUS_FAILURE_BLOCKED -> t("El teléfono no deja que Requiem instale aplicaciones.", "The phone does not let Requiem install apps.")
        PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INCOMPATIBLE, PackageInstaller.STATUS_FAILURE_INVALID ->
            t("Android no admite esta versión sobre la instalada. Descárgala desde GitHub.", "Android does not take this version over the installed one. Download it from GitHub.")
        else -> t("Android no ha podido instalarla.", "Android could not install it.") + detail?.let { " ($it)" }.orEmpty()
    }

    private companion object {
        const val RELEASES = "https://github.com/davalonie/requiem/releases/download"
        const val MOST = 300L * 1024 * 1024
        /** How long the question of Android may stay open. */
        const val WAIT_MS = 10 * 60_000L
        val VERSION = Regex("""\d{1,6}\.\d{1,6}\.\d{1,6}(-rc\.\d{1,6})?""")
        val CHECKSUM = Regex("""[0-9a-fA-F]{64}""")
    }
}
