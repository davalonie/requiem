package com.requiem.app.core

import com.google.gson.JsonObject

// The documents of crates/requiem-contract that the service reads. What it sends is built in PlaybackHost.

data class CoreTrack(
    val source: String,
    val id: String,
    val title: String,
    val artist: String,
    val album: String? = null,
    val durationMs: Long? = null,
) {
    val key: String get() = "$source:$id"
}

data class CoreEntry(val entryId: String, val track: CoreTrack, val origin: String)

data class CoreContinuation(val enabled: Boolean, val queueGeneration: Long = 0, val waitingToAdvance: Boolean = false)

data class CoreError(val code: String, val entryId: String? = null, val retryable: Boolean = false)

data class CoreState(
    val sessionId: String,
    val revision: Long,
    val current: String? = null,
    val positionMs: Long,
    val durationMs: Long? = null,
    val playback: String,
    val playWhenReady: Boolean,
    val preview: CoreTrack? = null,
    val shuffle: String,
    val repeat: String,
    val manual: List<String>,
    val continuation: CoreContinuation,
    val lastError: CoreError? = null,
)

/** What [NativeCore.view] answers. */
data class CoreView(val queue: Long, val entries: List<CoreEntry>? = null, val order: List<String>? = null, val state: CoreState)

data class CoreAck(val result: String)

data class CoreOutput(val actions: List<CoreAction>, val ack: CoreAck? = null)

data class CoreListen(
    val id: String,
    val account: String,
    val track: CoreTrack,
    val startedAtMs: Long,
    val listenedMs: Long,
    val durationMs: Long? = null,
)

data class SuggestionRequest(
    val requestId: String,
    val account: String,
    val queueGeneration: Long,
    val context: JsonObject? = null,
    val seeds: List<CoreTrack>,
)

/** Every action in one shape: each `type` brings only its own fields. */
data class CoreAction(
    val type: String,
    val entryId: String? = null,
    val loadId: String? = null,
    val track: CoreTrack? = null,
    val positionMs: Long = 0,
    val limitMs: Long = 0,
    val play: Boolean = false,
    val request: SuggestionRequest? = null,
    val skipped: com.google.gson.JsonElement? = null,
    val listen: CoreListen? = null,
)
