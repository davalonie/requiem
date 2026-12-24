package com.requiem.app.web

import com.requiem.app.t
import androidx.lifecycle.lifecycleScope
import com.requiem.app.security.BrowserLogin
import com.requiem.app.data.api.ApiCompat
import com.requiem.app.security.PasswordLogin
import app.tauri.plugin.JSObject
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/** What the sign-in page needs from the phone: the last server and user, and the two ways in. */
class SignInCommands(private val screen: MainActivity) {

    fun defaults(call: Call) {
        screen.lifecycleScope.launch {
            call.resolve(JSObject().put("server", screen.prefs.serverUrl.first().orEmpty())
                .put("username", screen.prefs.lastUsername.first().orEmpty()))
        }
    }

    fun authentik(call: Call) {
        screen.lifecycleScope.launch {
            call.resolve(JSObject().put("enabled", BrowserLogin.available(call.getString("server").orEmpty())))
        }
    }

    /** Whether the typed server is a new install still waiting for its first administrator (#20). */
    fun setup(call: Call) {
        screen.lifecycleScope.launch {
            call.resolve(JSObject().put("needsAdmin", PasswordLogin.needsAdmin(call.getString("server").orEmpty())))
        }
    }

    fun signIn(call: Call) {
        screen.lifecycleScope.launch {
            val error = PasswordLogin.signIn(screen.api, screen.prefs, call.getString("server").orEmpty(),
                call.getString("username").orEmpty(), call.getString("password").orEmpty(),
                firstAdmin = call.getBoolean("setup", false) == true)
            if (error != null) call.reject(error)
            else call.resolve() // The page loads again by itself, now with an account (MainActivity).
        }
    }

    fun browserSignIn(call: Call) {
        screen.lifecycleScope.launch {
            val server = call.getString("server").orEmpty()
            when (val compat = ApiCompat.check(server)) {
                is ApiCompat.Check.Outdated -> { call.reject(compat.message); return@launch }
                is ApiCompat.Check.Unreachable -> { call.reject(compat.message); return@launch }
                ApiCompat.Check.Ok -> Unit
            }
            try {
                BrowserLogin.start(screen, server, screen.prefs)
                call.resolve()
            } catch (_: Exception) { call.reject(t("No se ha podido abrir el navegador", "Could not open the browser")) }
        }
    }
}
