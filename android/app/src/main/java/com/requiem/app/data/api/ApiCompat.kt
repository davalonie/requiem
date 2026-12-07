package com.requiem.app.data.api

import com.requiem.app.t
import com.google.gson.JsonParser
import com.requiem.app.security.BrowserLogin
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/**
 * The API contract this app speaks. The app and the server are updated separately, so before signing in and when
 * it opens with a session the app asks the server's GET /api/version (middleware/main.py) and says which of the
 * two needs updating when they do not work together.
 */
object ApiCompat {
    /** The contract of this app. Raise it with the server's MIN_CLIENT_API when the app's requests change shape. */
    const val CLIENT_API = 1
    /** The oldest server contract this app understands. */
    const val MIN_SERVER_API = 1
    const val RELEASES = "https://github.com/davalonie/requiem/releases"

    enum class Update { APP, SERVER }

    sealed class Check {
        data object Ok : Check()
        data class Outdated(val update: Update, val message: String) : Check()
        data class Unreachable(val message: String) : Check()
    }

    /**
     * From the server's answer: null when both work together. A server without /api/version (404) predates this
     * contract. Throws when the answer is not a version, which [check] reports as a server problem.
     */
    fun verdict(status: Int, body: String?): Update? {
        if (status == 404) return Update.SERVER
        require(status in 200..299) { "HTTP $status" }
        val json = JsonParser.parseString(body.orEmpty()).asJsonObject
        val api = json.get("api")?.asInt ?: 0
        val minClient = json.get("min_client_api")?.asInt ?: 0
        return when {
            api < MIN_SERVER_API -> Update.SERVER
            minClient > CLIENT_API -> Update.APP
            else -> null
        }
    }

    fun message(update: Update): String = when (update) {
        Update.SERVER -> t("El servidor de Requiem es anterior a esta app. Actualiza el servidor para seguir usándola.", "The Requiem server is older than this app. Update the server to keep using it.")
        Update.APP -> t("Esta app es anterior a la que pide el servidor. Actualiza la app de Requiem.", "This app is older than the server needs. Update the Requiem app.")
    }

    private val http = OkHttpClient.Builder().callTimeout(10, TimeUnit.SECONDS).followRedirects(false).build()

    suspend fun check(server: String): Check = withContext(Dispatchers.IO) {
        val base = BrowserLogin.origin(server) ?: return@withContext Check.Unreachable(t("La URL del servidor no es válida", "The server URL is not valid"))
        try {
            http.newCall(Request.Builder().url("$base/api/version").build()).execute().use { response ->
                verdict(response.code, response.body.string())?.let { Check.Outdated(it, message(it)) } ?: Check.Ok
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: java.io.IOException) {
            Check.Unreachable(t("No se puede conectar con $base (${e.message ?: e.javaClass.simpleName})", "Cannot connect to $base (${e.message ?: e.javaClass.simpleName})"))
        } catch (e: Exception) {
            Check.Unreachable(t("El servidor $base no ha respondido como un servidor de Requiem (${e.message ?: e.javaClass.simpleName})", "The server $base did not answer as a Requiem server (${e.message ?: e.javaClass.simpleName})"))
        }
    }
}
