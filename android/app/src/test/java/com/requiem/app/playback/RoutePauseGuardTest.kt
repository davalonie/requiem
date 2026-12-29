package com.requiem.app.playback

import org.junit.Assert.*
import org.junit.Test

class RoutePauseGuardTest {
    @Test fun disconnectInvalidatesLoadingAndReconnectDoesNotResume() {
        val guard = RoutePauseGuard()
        val loading = guard.explicitPlay()
        guard.disconnect()
        assertFalse(guard.permits(loading))
        assertTrue(guard.blocked)
        // Adding an audio device deliberately has no effect on the guard.
        assertFalse(guard.permits(guard.epoch))
        val newRequest = guard.explicitPlay()
        assertTrue(guard.permits(newRequest))
        assertFalse(guard.permits(loading))
    }
    @Test fun repeatedDisconnectsCannotRestoreOldRequests() {
        val guard = RoutePauseGuard()
        val first = guard.explicitPlay()
        guard.disconnect()
        val second = guard.explicitPlay()
        guard.disconnect()
        assertFalse(guard.permits(first))
        assertFalse(guard.permits(second))
    }

    @Test fun `a Play from the car is obeyed once it is back, not while it leaves`() {
        val guard = RoutePauseGuard()
        guard.disconnect(10_000)
        guard.carAsks(10_500)
        assertTrue(guard.blocked)
        guard.carAsks(12_000)
        assertFalse(guard.blocked)
    }
}
