package com.requiem.app

import android.content.Context
import android.content.Intent

/**
 * The app's own way in, as the launcher opens it. The notification, Android Auto and the return from the browser's
 * sign-in open the app through here: the screen that is already there comes to the front.
 */
object AppEntry {
    fun intent(context: Context): Intent =
        requireNotNull(context.packageManager.getLaunchIntentForPackage(context.packageName)) { "Sin actividad de entrada" }

    /** After signing in with the browser. The screen loads its page again by itself (web.MainActivity). */
    fun open(context: Context) {
        context.startActivity(intent(context).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
