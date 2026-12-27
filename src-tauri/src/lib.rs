//! Requiem's installed app (#64): the interface is bundled, so it opens without a server, and the playback session
//! lives outside any window: in the playback plugin, or in Android's playback service (#67).

#[cfg(target_os = "linux")]
mod desktop;

/// Plugins and configuration, the same in the real app and in the tests.
pub fn with_plugins<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    let builder = builder.plugin(
        tauri::plugin::Builder::<R>::new("own-page")
            .on_navigation(|_, url| own_page(url))
            .build(),
    );
    #[cfg(target_os = "android")]
    return builder.plugin(tauri_plugin_device::init());
    #[cfg(not(target_os = "android"))]
    builder.plugin(tauri_plugin_playback::init())
}

/// The window shows the interface and nothing else: a link out of it never takes its place. Android opens those in
/// the browser before they come here.
fn own_page(url: &tauri::Url) -> bool {
    let host = url.host_str();
    match url.scheme() {
        "tauri" => host == Some("localhost"),
        #[cfg(target_os = "linux")]
        desktop::SCHEME => host == Some("localhost"),
        "http" | "https" => {
            host == Some("tauri.localhost") || (cfg!(dev) && host == Some("localhost"))
        }
        _ => url.as_str() == "about:blank",
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = with_plugins(tauri::Builder::default());
    #[cfg(target_os = "linux")]
    let builder = desktop::with_server(builder);
    let app = builder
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

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_interface_is_shown_in_the_window() {
        let own = |url: &str| super::own_page(&url.parse().unwrap());
        for page in [
            "tauri://localhost/",
            "https://tauri.localhost/",
            "http://tauri.localhost/index.html?abrir=importar-todo",
            #[cfg(target_os = "linux")]
            "requiem://localhost/#/albumes",
        ] {
            assert!(own(page), "{page}");
        }
        for page in [
            "https://commons.wikimedia.org/wiki/File:X.jpg",
            "https://tauri.localhost.example/",
            "https://example/tauri.localhost",
            "tauri://example/",
            "requiem://example/",
            "file:///etc/passwd",
            "data:text/html,x",
            "javascript:alert(1)",
        ] {
            assert!(!own(page), "{page}");
        }
    }
}
