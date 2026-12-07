package com.requiem.app.security

import com.requiem.app.t

/** Turns a login HTTP status into something a person can act on. */
fun loginErrorMessage(code: Int): String = when (code) {
    401 -> t("Usuario o contraseña incorrectos", "Wrong user name or password")
    403 -> t("Esta cuenta está desactivada: habla con quien administra el servidor", "This account is disabled: talk to whoever runs the server")
    429 -> t("Demasiados intentos fallidos: espera unos minutos y vuelve a probar", "Too many failed attempts: wait a few minutes and try again")
    502, 503, 504 -> t("Requiem no llega al servidor de música: comprueba que Navidrome está en marcha", "Requiem cannot reach the music server: check that Navidrome is running")
    404 -> t("Esa URL no es un servidor de Requiem", "That URL is not a Requiem server")
    else -> t("No se pudo iniciar sesión (HTTP $code)", "Could not sign in (HTTP $code)")
}
