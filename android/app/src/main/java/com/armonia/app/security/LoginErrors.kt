package com.armonia.app.security

/** Turns a login HTTP status into something a person can act on. */
fun loginErrorMessage(code: Int): String = when (code) {
    401 -> "Usuario o contraseña incorrectos"
    429 -> "Demasiados intentos fallidos: espera unos minutos y vuelve a probar"
    502, 503, 504 -> "Requiem no llega al servidor de musica: comprueba que Navidrome esta en marcha"
    404 -> "Esa URL no es un servidor de Requiem"
    else -> "No se pudo iniciar sesion (HTTP $code)"
}
