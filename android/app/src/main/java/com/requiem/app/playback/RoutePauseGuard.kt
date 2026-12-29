package com.requiem.app.playback

import javax.inject.Inject
import javax.inject.Singleton

/** A route loss invalidates work requested before it; reconnecting never grants playback. */
@Singleton
class RoutePauseGuard @Inject constructor() {
    @Volatile var epoch: Long = 0; private set
    @Volatile var blocked: Boolean = false; private set
    private var lostAt = 0L
    @Synchronized fun disconnect(nowMs: Long = 0) { epoch++; blocked = true; lostAt = nowMs }
    @Synchronized fun explicitPlay(): Long { blocked = false; return epoch }
    /** The car asks to play. Not while it is leaving, when a last press of it may still be on its way. */
    @Synchronized fun carAsks(nowMs: Long) { if (blocked && nowMs - lostAt >= LEAVING_MS) blocked = false }
    fun permits(request: Long) = request == epoch && !blocked
    private companion object { const val LEAVING_MS = 2_000L }
}
