/// Every order the interface may give. The Kotlin class behind them (`DevicePlugin` in `android/`) has one function for
/// each, with the same name in camel case.
const COMMANDS: &[&str] = &[
    // Signing in.
    "defaults",
    "authentik",
    "setup",
    "sign_in",
    "browser_sign_in",
    // The account and its server.
    "compat",
    "identity",
    "request",
    "logout",
    // The player.
    "command",
    "snapshot",
    // The phone.
    "device_settings",
    "change_device_setting",
    "language",
    "search_history",
    // On the phone without a connection.
    "downloads",
    "offline_tracks",
    "playlists",
    "track_download",
    "library_songs",
    "song_download",
    "pin",
    "unpin",
    // A newer version of the app.
    "install_update",
    // Files.
    "open_bulk_import",
    "pick_cover",
    "pick_manual_audio",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).build();
}
