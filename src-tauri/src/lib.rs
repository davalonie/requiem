//! Requiem's installed app (#64): the interface is bundled, so it opens without a server, and the playback session
//! lives in the plugin, outside any window.

/// Plugins and configuration, the same in the real app and in the tests.
pub fn with_plugins<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.plugin(tauri_plugin_playback::init())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    with_plugins(tauri::Builder::default())
        .run(tauri::generate_context!())
        .expect("the app could not start");
}
