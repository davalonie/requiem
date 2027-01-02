//! The media keys and the player the system shows: MPRIS, the media controls of Windows or Now Playing. Each press goes
//! to the page, which asks Core.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use super::audio::Audio;
use crate::home::server::Server;

/// `None` until there is a window, or when the system has no session bus: the music plays without its keys.
#[derive(Default)]
pub struct Media(Mutex<Option<MediaControls>>);

#[derive(Clone, Serialize)]
struct Pressed {
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds: Option<f64>,
}

/// A button pressed out of the window.
pub fn press(app: &AppHandle, action: &'static str) {
    let seconds = None;
    let _ = app.emit("media", Pressed { action, seconds });
}

pub fn start(app: &AppHandle, window: &WebviewWindow) {
    match controls(app.clone(), window) {
        Ok(controls) => *app.state::<Media>().lock() = Some(controls),
        Err(e) => eprintln!("without media keys: {e}"),
    }
}

impl Media {
    fn lock(&self) -> MutexGuard<'_, Option<MediaControls>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether it was done.
    fn with(&self, run: impl FnOnce(&mut MediaControls) -> Result<(), souvlaki::Error>) -> bool {
        let Some(controls) = &mut *self.lock() else {
            return false;
        };
        run(controls)
            .inspect_err(|e| eprintln!("the system's player: {e}"))
            .is_ok()
    }

    /// The system asks for the second and is told the last one: the player repeats it as it plays.
    pub fn at(&self, playing: bool, position: f64) {
        let progress = time(position).map(MediaPosition);
        self.with(|c| {
            c.set_playback(if playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            })
        });
    }
}

fn controls(
    app: AppHandle,
    _window: &WebviewWindow,
) -> Result<MediaControls, Box<dyn std::error::Error>> {
    #[cfg(windows)]
    let hwnd = Some(_window.hwnd()?.0);
    #[cfg(not(windows))]
    let hwnd = None;
    let mut controls = MediaControls::new(PlatformConfig {
        dbus_name: "requiem",
        display_name: "Requiem",
        hwnd,
    })?;
    controls.attach(move |event| {
        let (action, seconds) = match event {
            MediaControlEvent::Play => ("play", None),
            MediaControlEvent::Pause | MediaControlEvent::Stop => ("pause", None),
            MediaControlEvent::Toggle => ("toggle", None),
            MediaControlEvent::Next => ("nexttrack", None),
            MediaControlEvent::Previous => ("previoustrack", None),
            MediaControlEvent::SetPosition(MediaPosition(at)) => ("seekto", Some(at.as_secs_f64())),
            MediaControlEvent::SeekBy(way, by) => (
                "seekby",
                Some(match way {
                    SeekDirection::Forward => by.as_secs_f64(),
                    SeekDirection::Backward => -by.as_secs_f64(),
                }),
            ),
            MediaControlEvent::Raise => return super::show(&app),
            MediaControlEvent::Quit => return app.exit(0),
            _ => return,
        };
        let _ = app.emit("media", Pressed { action, seconds });
    })?;
    Ok(controls)
}

#[derive(Deserialize)]
pub struct Song {
    title: String,
    artist: String,
    album: String,
    /// A path of the server or an address.
    art: Option<String>,
    duration: Option<f64>,
}

fn time(seconds: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(seconds).ok()
}

#[tauri::command]
pub async fn media_song(
    app: AppHandle,
    media: State<'_, Media>,
    server: State<'_, Server>,
    song: Option<Song>,
) -> Result<(), String> {
    let Some(song) = song else {
        // Windows keeps what it is not told.
        let nothing = cfg!(windows).then_some("");
        media.with(|c| {
            c.set_metadata(MediaMetadata {
                title: nothing,
                artist: nothing,
                album: nothing,
                ..MediaMetadata::default()
            })?;
            c.set_playback(MediaPlayback::Stopped)
        });
        return Ok(());
    };
    let art = match &song.art {
        Some(path) if path.starts_with("/api/") => cover(&app, &server, path).await,
        Some(address) if address.starts_with("https://") => Some(address.clone()),
        _ => None,
    };
    let tell = |cover_url| {
        media.with(|c| {
            c.set_metadata(MediaMetadata {
                title: Some(&song.title),
                artist: Some(&song.artist),
                album: Some(&song.album),
                cover_url,
                duration: song.duration.and_then(time),
            })
        })
    };
    // Windows says nothing of a song when it cannot read its cover.
    if !tell(art.as_deref()) && art.is_some() {
        tell(None);
    }
    Ok(())
}

/// The system reads the cover from a file. Two names in turn: with one it would go on showing the last one.
async fn cover(app: &AppHandle, server: &Server, path: &str) -> Option<String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static OTHER: AtomicBool = AtomicBool::new(false);
    let bytes = server.cover(path).await?;
    let folder = app.path().app_cache_dir().ok()?;
    let name = if OTHER.fetch_xor(true, Ordering::Relaxed) {
        "playing-a"
    } else {
        "playing-b"
    };
    let file = folder.join(name);
    std::fs::create_dir_all(&folder).ok()?;
    std::fs::write(&file, bytes).ok()?;
    // What souvlaki makes of it there is a path, not an address.
    #[cfg(windows)]
    return Some(format!("file://{}", file.display()));
    #[cfg(not(windows))]
    tauri::Url::from_file_path(file).ok().map(String::from)
}

#[tauri::command(async)]
pub fn media_state(media: State<'_, Media>, audio: State<'_, Audio>, playing: bool, position: f64) {
    audio.want(playing);
    media.at(playing, position);
}
