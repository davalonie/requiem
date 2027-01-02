//! The computer app (#66): its window, the person's server and the sound.
//!
//! The interface is the browser's, with Requiem Core inside. It is served from `requiem://localhost`, which Windows
//! calls `http://requiem.localhost`. Its `/api/` is the person's server: this side adds the session to each request, and
//! the page never sees it. Its audio element is libmpv (`frontend/src/platform/desktop/audio.js`).

mod audio;
mod media;
mod menu;
mod tray;

use std::time::{Duration, Instant};

use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent, Wry};

use crate::home::{downloads, server};

pub const SCHEME: &str = "requiem";

pub fn with_server(builder: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    // The window takes this name, and the desktop finds its icon in `Requiem.desktop` by it.
    #[cfg(target_os = "linux")]
    glib::set_prgname(Some("Requiem"));
    builder
        // First, so that a second start only shows the window of the first.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .register_asynchronous_uri_scheme_protocol(SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(server::answer(&app, request).await);
            });
        })
        .invoke_handler(tauri::generate_handler![
            server::login_defaults,
            server::needs_admin,
            server::sign_in,
            server::server_answers,
            downloads::downloads_state,
            downloads::downloads_keep,
            downloads::downloads_follow,
            downloads::downloads_remove,
            downloads::downloads_songs,
            audio::audio_load,
            audio::audio_play,
            audio::audio_pause,
            audio::audio_seek,
            audio::audio_stop,
            audio::audio_volume,
            media::media_song,
            media::media_state,
            menu::menu_entry,
            menu::menu_entry_keep,
            version,
            quit,
        ])
        .setup(|app| {
            let handle = app.handle();
            app.manage(server::Server::open(handle)?);
            downloads::Downloads::start(handle)?;
            app.manage(audio::Audio::start(handle)?);
            app.manage(media::Media::default());
            let address = format!("{SCHEME}://localhost/").parse()?;
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::CustomProtocol(address))
                    .title("Requiem")
                    .inner_size(1180.0, 780.0)
                    .min_inner_size(800.0, 520.0)
                    // On a small laptop the player of the bottom would be under the taskbar.
                    .prevent_overflow()
                    .center()
                    .on_new_window(|url, _| {
                        open_outside(&url);
                        NewWindowResponse::Deny
                    })
                    .build()?;
            media::start(handle, &window);
            tray::start(handle);
            menu::start(handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window only hides it while there is a tray icon to come back from. Without one, it stays
            // for the music and the downloads, and the system's player or opening the app again show it.
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                let stays = busy(app) || tray::shown();
                if stays || app.state::<audio::Audio>().going_on() {
                    api.prevent_close();
                    let _ = window.hide();
                    if !stays {
                        leave_if_silent(app.clone());
                    }
                }
            }
        })
}

fn busy(app: &AppHandle) -> bool {
    app.state::<audio::Audio>().playing() || app.state::<downloads::Downloads>().busy()
}

/// Closed between two songs, or while one opened: the app stays only if the music does go on.
fn leave_if_silent(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let until = Instant::now() + Duration::from_secs(30);
        while app.state::<audio::Audio>().going_on() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let window = app.get_webview_window("main");
            if busy(&app) || window.is_some_and(|w| w.is_visible().unwrap_or(true)) {
                return;
            }
        }
        app.exit(0);
    });
}

/// The tray went away with the window hidden and nothing playing: nobody could find the app.
#[cfg(target_os = "linux")]
fn leave_if_forgotten(app: &AppHandle) {
    let window = app.get_webview_window("main");
    let seen = window.is_some_and(|w| w.is_visible().unwrap_or(true));
    if !seen && !busy(app) && !app.state::<audio::Audio>().going_on() {
        app.exit(0);
    }
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// So that the page knows whether the server has a newer one.
#[tauri::command]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

/// A link out of the app, in the person's browser.
fn open_outside(url: &tauri::Url) {
    if !matches!(url.scheme(), "https" | "http") {
        return;
    }
    let mut command = browser();
    command.arg(url.as_str());
    if let Ok(mut child) = command.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(windows)]
fn browser() -> std::process::Command {
    let mut command = std::process::Command::new("rundll32.exe");
    command.arg("url.dll,FileProtocolHandler");
    command
}

#[cfg(target_os = "macos")]
fn browser() -> std::process::Command {
    std::process::Command::new("/usr/bin/open")
}

/// Without the libraries the package brings for itself.
#[cfg(target_os = "linux")]
fn browser() -> std::process::Command {
    let mut command = std::process::Command::new("xdg-open");
    if std::env::var_os("APPDIR").is_some() {
        for name in [
            "LD_LIBRARY_PATH",
            "GTK_PATH",
            "GTK_EXE_PREFIX",
            "GTK_DATA_PREFIX",
            "GTK_IM_MODULE_FILE",
            "GDK_PIXBUF_MODULE_FILE",
            "GIO_EXTRA_MODULES",
            "GIO_MODULE_DIR",
            "GI_TYPELIB_PATH",
            "GTK_THEME",
            "GSETTINGS_SCHEMA_DIR",
            "GDK_BACKEND",
            "PYTHONHOME",
            "PYTHONPATH",
        ] {
            command.env_remove(name);
        }
    }
    command
}
