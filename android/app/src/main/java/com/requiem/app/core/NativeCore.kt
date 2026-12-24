package com.requiem.app.core

/**
 * Requiem Core for the playback service (crates/requiem-ffi, #67): the same rules and the same documents as the
 * web player and tests/contracts. JSON in, JSON out.
 *
 * A session is a number. A released one, or a document Core does not understand, is a RuntimeException.
 */
object NativeCore {
    init { System.loadLibrary("requiem_ffi") }

    external fun contractVersion(): Int
    external fun create(config: String): Long
    external fun restore(saved: String): Long
    external fun handle(session: Long, input: String): String
    external fun snapshot(session: Long): String
    /** The snapshot without its queue, plus the queue when [known] is not its number. */
    external fun view(session: Long, known: Long): String
    external fun save(session: Long): String
    external fun upcoming(session: Long, count: Long): String
    external fun release(session: Long)

    external fun copies(): Long
    external fun choose(copies: Long, request: String, now: Long): String
    external fun refused(copies: Long, request: String, variant: String, now: Long): String
    external fun saves(request: String): Boolean
    external fun releaseCopies(copies: Long)
}
