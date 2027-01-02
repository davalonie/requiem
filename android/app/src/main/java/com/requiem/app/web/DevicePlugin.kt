package com.requiem.app.web

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import app.tauri.plugin.PluginManager

/**
 * Every order the page may give, one function for each. The list is the one of `plugins/tauri-plugin-device`, which
 * is what lets them through. Tauri keeps this object for as long as the process lives while screens come and go, so an
 * order goes to the screen there is now, which refuses it if its page is another account's.
 */
@TauriPlugin
class DevicePlugin(activity: Activity) : Plugin(activity) {
    private inline fun on(invoke: Invoke, order: MainActivity.(Call) -> Unit) {
        val screen = PluginManager.activity as? MainActivity
        if (screen == null || screen.isDestroyed) invoke.reject("The screen is gone") else screen.order(Call(invoke))
    }

    // Signing in
    @Command fun defaults(invoke: Invoke) = on(invoke) { login.defaults(it) }
    @Command fun authentik(invoke: Invoke) = on(invoke) { login.authentik(it) }
    @Command fun setup(invoke: Invoke) = on(invoke) { login.setup(it) }
    @Command fun signIn(invoke: Invoke) = on(invoke) { login.signIn(it) }
    @Command fun browserSignIn(invoke: Invoke) = on(invoke) { login.browserSignIn(it) }

    // The account and its music
    @Command fun compat(invoke: Invoke) = on(invoke) { music.compat(it) }
    @Command fun identity(invoke: Invoke) = on(invoke) { music.identity(it) }
    @Command fun request(invoke: Invoke) = on(invoke) { music.request(it) }
    @Command fun logout(invoke: Invoke) = on(invoke) { music.logout(it) }
    @Command fun command(invoke: Invoke) = on(invoke) { music.command(it) }
    @Command fun snapshot(invoke: Invoke) = on(invoke) { music.snapshot(it) }
    @Command fun deviceSettings(invoke: Invoke) = on(invoke) { music.deviceSettings(it) }
    @Command fun changeDeviceSetting(invoke: Invoke) = on(invoke) { music.changeDeviceSetting(it) }
    @Command fun language(invoke: Invoke) = on(invoke) { music.language(it) }
    @Command fun searchHistory(invoke: Invoke) = on(invoke) { music.searchHistory(it) }
    @Command fun downloads(invoke: Invoke) = on(invoke) { music.downloads(it) }
    @Command fun offlineTracks(invoke: Invoke) = on(invoke) { music.offlineTracks(it) }
    @Command fun playlists(invoke: Invoke) = on(invoke) { music.playlists(it) }
    @Command fun trackDownload(invoke: Invoke) = on(invoke) { music.trackDownload(it) }
    @Command fun librarySongs(invoke: Invoke) = on(invoke) { music.librarySongs(it) }
    @Command fun songDownload(invoke: Invoke) = on(invoke) { music.songDownload(it) }
    @Command fun pin(invoke: Invoke) = on(invoke) { music.pin(it) }
    @Command fun unpin(invoke: Invoke) = on(invoke) { music.unpin(it) }
    @Command fun installUpdate(invoke: Invoke) = on(invoke) { music.installUpdate(it) }

    // Files
    @Command fun openBulkImport(invoke: Invoke) = on(invoke) { files.openBulkImport(it) }
    @Command fun pickCover(invoke: Invoke) = on(invoke) { files.pickCover(it) }
    @Command fun pickManualAudio(invoke: Invoke) = on(invoke) { files.pickManualAudio(it) }
}
