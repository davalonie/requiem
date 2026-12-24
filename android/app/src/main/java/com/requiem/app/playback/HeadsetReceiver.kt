package com.requiem.app.playback

import android.content.Context
import android.content.Intent
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaButtonReceiver

/**
 * Play on the headphones or the car with the app closed: Android wakes the service, which goes on with the kept
 * queue (LibrarySessionCallback.onPlaybackResumption). With nothing to go on with the service is not started, since
 * Android stops an app whose service says it will play and does not.
 */
@UnstableApi
class HeadsetReceiver : MediaButtonReceiver() {
    override fun shouldStartForegroundService(context: Context, intent: Intent): Boolean = PlaybackSession.isKept(context)
}
