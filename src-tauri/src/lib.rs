//! Requiem's installed app (#64): the interface is bundled, so it opens without a server, and the playback session
//! lives outside any window: in the playback plugin, or in Android's playback service (#67).

/// Plugins and configuration, the same in the real app and in the tests.
pub fn with_plugins<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    #[cfg(target_os = "android")]
    return builder.plugin(tauri_plugin_device::init());
    #[cfg(not(target_os = "android"))]
    builder.plugin(tauri_plugin_playback::init())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = with_plugins(tauri::Builder::default())
        .build(tauri::generate_context!())
        .expect("the app could not start");
    app.run(|_app, _event| {
        #[cfg(target_os = "android")]
        screen(_app, _event);
    });
}

/// On Android the screen comes and goes and the process stays: the playback service lives in it.
#[cfg(target_os = "android")]
fn screen(app: &tauri::AppHandle, event: tauri::RunEvent) {
    use tauri::{RunEvent, WebviewWindowBuilder};
    match event {
        // The last screen closed by itself. Leaving here would stop the music.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // Opened again with the process still there: this screen has no page until it gets one.
        RunEvent::ActivityRequested { activity_id, .. } => {
            let window = &app.config().app.windows[0];
            let opened = WebviewWindowBuilder::from_config(app, window)
                .and_then(|page| page.activity_id(activity_id).build());
            if let Err(error) = opened {
                eprintln!("the screen could not open its page: {error}");
            }
        }
        _ => {}
    }
}
