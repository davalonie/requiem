package com.requiem.app.auto

import android.app.SearchManager
import android.content.ComponentName
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import androidx.activity.ComponentActivity
import androidx.media3.common.MediaItem
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.requiem.app.AppEntry
import com.requiem.app.playback.PlaybackService

/**
 * «Pon … en Requiem» said to the phone while nothing of the app is running. It hands the words to the playback service,
 * which answers them as it does in the car, and opens the app.
 */
class PlayFromSearchActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val query = intent.getStringExtra(SearchManager.QUERY).orEmpty()
        val item = MediaItem.Builder().setRequestMetadata(
            MediaItem.RequestMetadata.Builder().setSearchQuery(query).setExtras(parts()).build()).build()
        val app = applicationContext
        val connection = MediaController.Builder(app, SessionToken(app, ComponentName(app, PlaybackService::class.java))).buildAsync()
        connection.addListener({
            runCatching {
                val player = connection.get()
                player.setMediaItem(item)
                player.prepare()
                player.play()
            }
            // The service keeps itself while it plays; the app opens its own connection.
            AppEntry.open(this)
            Handler(Looper.getMainLooper()).postDelayed({ MediaController.releaseFuture(connection) }, HOLD_MS)
            finish()
        }, app.mainExecutor)
    }

    /** Only what the Assistant says of the words: any app can start this screen, with anything in its extras. */
    private fun parts() = Bundle().apply {
        PARTS.forEach { key -> runCatching { intent.getStringExtra(key) }.getOrNull()?.let { putString(key, it.take(300)) } }
    }

    private companion object {
        const val HOLD_MS = 30_000L
        val PARTS = listOf(MediaStore.EXTRA_MEDIA_FOCUS, MediaStore.EXTRA_MEDIA_TITLE, MediaStore.EXTRA_MEDIA_ARTIST,
            MediaStore.EXTRA_MEDIA_ALBUM, "android.intent.extra.playlist")
    }
}
