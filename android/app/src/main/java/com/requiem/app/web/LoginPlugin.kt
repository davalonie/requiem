package com.requiem.app.web

import com.requiem.app.t
import androidx.lifecycle.lifecycleScope
import com.requiem.app.security.BrowserLogin
import com.requiem.app.data.api.ApiCompat
import com.requiem.app.security.PasswordLogin
import com.getcapacitor.JSObject
import com.getcapacitor.Plugin
import com.getcapacitor.PluginCall
import com.getcapacitor.PluginMethod
import com.getcapacitor.annotation.CapacitorPlugin
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/** What the sign-in page needs from the phone: the last server and user, and the two ways in. */
@CapacitorPlugin(name = "RequiemLogin")
class LoginPlugin : Plugin() {
    private val screen get() = activity as LoginActivity

    @PluginMethod fun defaults(call: PluginCall) {
        screen.lifecycleScope.launch {
            call.resolve(JSObject().put("server", screen.prefs.serverUrl.first().orEmpty())
                .put("username", screen.prefs.lastUsername.first().orEmpty()))
        }
    }

    @PluginMethod fun authentik(call: PluginCall) {
        screen.lifecycleScope.launch {
            call.resolve(JSObject().put("enabled", BrowserLogin.available(call.getString("server").orEmpty())))
        }
    }

    /** Whether the typed server is a new install still waiting for its first administrator (#20). */
    @PluginMethod fun setup(call: PluginCall) {
        screen.lifecycleScope.launch {
            call.resolve(JSObject().put("needsAdmin", PasswordLogin.needsAdmin(call.getString("server").orEmpty())))
        }
    }

    @PluginMethod fun signIn(call: PluginCall) {
        screen.lifecycleScope.launch {
            val error = PasswordLogin.signIn(screen.api, screen.prefs, call.getString("server").orEmpty(),
                call.getString("username").orEmpty(), call.getString("password").orEmpty(),
                firstAdmin = call.getBoolean("setup", false) == true)
            if (error != null) call.reject(error)
            else { call.resolve(); screen.openLibrary() }
        }
    }

    @PluginMethod fun browserSignIn(call: PluginCall) {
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
