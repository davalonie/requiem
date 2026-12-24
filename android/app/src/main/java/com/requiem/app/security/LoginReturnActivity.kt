package com.requiem.app.security

import com.requiem.app.t
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import com.requiem.app.AppEntry
import com.requiem.app.data.repository.PreferencesRepository
import dagger.hilt.android.AndroidEntryPoint
import kotlinx.coroutines.launch
import javax.inject.Inject

@AndroidEntryPoint
class LoginReturnActivity : ComponentActivity() {
    @Inject lateinit var prefs: PreferencesRepository

    private fun say(text: String) = Toast.makeText(this, text, Toast.LENGTH_LONG).show()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        lifecycleScope.launch {
            try {
                BrowserLogin.finish(requireNotNull(intent.data), prefs)
            } catch (_: BrowserLogin.Denied) { // Android shows two lines at most
                say(t("Esa cuenta de Authentik no tiene acceso a Requiem", "That Authentik account has no access to Requiem"))
            } catch (_: Exception) {
                say(t("No se pudo completar el acceso con Authentik", "Could not complete the Authentik sign-in"))
            }
            // Signed in or not, the person goes back to the app and not to the browser.
            AppEntry.open(this@LoginReturnActivity)
            finish()
        }
    }
}
