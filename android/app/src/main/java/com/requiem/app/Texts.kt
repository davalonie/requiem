package com.requiem.app

import android.app.LocaleManager
import android.content.Context
import android.content.res.Resources
import android.os.Build
import androidx.appcompat.app.AppCompatDelegate
import androidx.core.os.LocaleListCompat

/**
 * The interface language (#17), as the web's lib/i18n.js: the one chosen in Ajustes, or the phone's when
 * «Usar el idioma del sistema» is on; Spanish when the phone's is neither Spanish nor English.
 * Works in services and Android Auto too, where there is no activity to take resources from.
 */
object Texts {
    private const val PREFS = "interface_language"
    private var app: Context? = null

    fun init(context: Context) { app = context.applicationContext }

    /** The choice from Ajustes: "system", "es" or "en". */
    fun apply(choice: String) {
        require(choice in setOf("system", "es", "en"))
        // Before Android 13 AppCompat only reads its stored choice when an activity opens: keep our own copy.
        app?.getSharedPreferences(PREFS, Context.MODE_PRIVATE)?.edit()?.putString("choice", choice)?.apply()
        AppCompatDelegate.setApplicationLocales(
            if (choice == "system") LocaleListCompat.getEmptyLocaleList() else LocaleListCompat.forLanguageTags(choice))
    }

    /** What Ajustes shows as chosen: "system" when the app follows the phone. On Android 13+ it may have
     *  been changed in the phone's settings for the app. */
    fun choice(): String {
        val context = app ?: return "system"
        if (Build.VERSION.SDK_INT >= 33) {
            val chosen = context.getSystemService(LocaleManager::class.java).applicationLocales
            return if (chosen.isEmpty) "system" else chosen[0].language.takeIf { it == "es" || it == "en" } ?: "system"
        }
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString("choice", "system") ?: "system"
    }

    /** The phone's own language, whatever the app has chosen. On Android 13+ the process's resources carry
     *  the app's language, so it is asked to the system. */
    fun system(): String {
        val context = app
        val locales = if (Build.VERSION.SDK_INT >= 33 && context != null) context.getSystemService(LocaleManager::class.java).systemLocales
            else Resources.getSystem().configuration.locales
        return locales[0].toLanguageTag()
    }

    fun english(): Boolean = try {
        when (val chosen = choice()) {
            "system" -> system().substringBefore('-') == "en"
            else -> chosen == "en"
        }
    } catch (_: Throwable) {
        false   // In local JVM tests there is no Android: the texts stay in Spanish, as the tests expect.
    }
}

/** The Spanish text, or the English one when the interface is in English. */
fun t(es: String, en: String): String = if (Texts.english()) en else es
