package io.github.davalonie.requiem

/** What the classes Tauri generates in this package expect of a module of their own. */
internal object BuildConfig {
    val DEBUG: Boolean get() = com.requiem.app.BuildConfig.DEBUG
}
