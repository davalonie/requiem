//! The media keys and the player the system shows (MPRIS). Each press goes to the page, which asks Core.

use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tauri::{AppHandle, Emitter, Manager, State};

use super::audio::Audio;
use super::server::Server;

/// `None` when the system has no session bus: the music plays without its keys.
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

impl Media {
    pub fn start(app: &AppHandle) -> Self {
        let controls = controls(app.clone())
            .inspect_err(|e| eprintln!("without media keys: {e}"))
            .ok();
        Self(Mutex::new(controls))
    }

    fn with(&self, run: impl FnOnce(&mut MediaControls) -> Result<(), souvlaki::Error>) {
        if let Some(controls) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && let Err(e) = run(controls)
        {
            eprintln!("the system's player: {e}");
        }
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

fn controls(app: AppHandle) -> Result<MediaControls, souvlaki::Error> {
    let mut controls = MediaControls::new(PlatformConfig {
        dbus_name: "requiem",
        display_name: "Requiem",
        hwnd: None,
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
        media.with(|c| {
            c.set_metadata(MediaMetadata::default())?;
            c.set_playback(MediaPlayback::Stopped)
        });
        return Ok(());
    };
    let art = match &song.art {
        Some(path) if path.starts_with("/api/") => cover(&app, &server, path).await,
        Some(address) if address.starts_with("https://") => Some(address.clone()),
        _ => None,
    };
    media.with(|c| {
        c.set_metadata(MediaMetadata {
            title: Some(&song.title),
            artist: Some(&song.artist),
            album: Some(&song.album),
            cover_url: art.as_deref(),
            duration: song.duration.and_then(time),
        })
    });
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
    tauri::Url::from_file_path(file).ok().map(String::from)
}

#[tauri::command(async)]
pub fn media_state(media: State<'_, Media>, audio: State<'_, Audio>, playing: bool, position: f64) {
    audio.want(playing);
    media.at(playing, position);
}
