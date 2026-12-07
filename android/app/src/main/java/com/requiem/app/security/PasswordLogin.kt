package com.requiem.app.security

import com.requiem.app.t
import com.requiem.app.data.api.ApiCompat
import com.requiem.app.data.api.RequiemApi
import com.requiem.app.data.api.LoginRequest
import com.requiem.app.data.repository.PreferencesRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONObject

/** Sign-in with the music account's password. Each interface only collects the three fields. */
object PasswordLogin {
    private val http = OkHttpClient.Builder().followRedirects(false).followSslRedirects(false).build()

    /** A new install waiting for its first administrator (#20); false when unknown or unreachable. */
    suspend fun needsAdmin(server: String): Boolean = withContext(Dispatchers.IO) {
        val base = BrowserLogin.origin(server) ?: return@withContext false
        runCatching {
            http.newCall(Request.Builder().url("$base/api/setup").build()).execute().use {
                it.isSuccessful && JSONObject(it.body.string()).optBoolean("needsAdmin")
            }
        }.getOrDefault(false)
    }

    /** Null once signed in; otherwise the message to show, as the Kotlin screen always said it. */
    suspend fun signIn(api: RequiemApi, prefs: PreferencesRepository, server: String, username: String, password: String,
                       firstAdmin: Boolean = false): String? {
        val url = server.trim()
        if (url.isEmpty()) return t("Falta la URL del servidor", "The server URL is missing")
        if (BrowserLogin.origin(url) == null) return t("Introduce el origen del servidor con HTTPS (HTTP disponible en debug)", "Enter the server origin with HTTPS (HTTP available in debug)")
        // The app and the server must speak the same API: otherwise say which one to update, before signing in.
        when (val compat = ApiCompat.check(url)) {
            is ApiCompat.Check.Outdated -> return compat.message
            is ApiCompat.Check.Unreachable -> return compat.message
            ApiCompat.Check.Ok -> Unit
        }
        return try {
            prefs.saveServerUrl(url)
            val request = LoginRequest(username, password)
            val response = if (firstAdmin) api.createAdmin(request) else api.login(request)
            if (firstAdmin && response.code() == 409) return t("Ya se ha creado la cuenta de administrador. Inicia sesión.", "The administrator account was already created. Sign in.")
            if (!response.isSuccessful) return loginErrorMessage(response.code())
            val account = response.body()
            val session = account?.sessionId ?: return t("No se pudo iniciar sesión: el servidor no ha devuelto una sesión", "Could not sign in: the server returned no session")
            prefs.saveLogin(url, account.username ?: username, requireNotNull(account.userId), session)
            null
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            t("No se puede conectar con $url (${e.message ?: e.javaClass.simpleName})", "Cannot connect to $url (${e.message ?: e.javaClass.simpleName})")
        }
    }
}
