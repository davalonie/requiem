//! The audio element of the page, played by libmpv. The page numbers each load, and what is told of another is ignored.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_playback::desktop::{Engine, EntryId, Event, Failure, Finish, Media, Output};

use super::media::Media as SystemPlayer;
use crate::home::downloads::Downloads;
use crate::home::server::Server;

const HEARD: &str = "audio";
/// What the server is told the network carries, in kbit/s. Without it a lossless song arrives slower than it plays.
/// Not measured yet: a slower network only fills more slowly.
const RATE: &str = "8000";
const TICK: Duration = Duration::from_millis(250);

struct Current {
    load: u64,
    entry: EntryId,
    path: String,
    /// It plays from the file kept on this computer.
    kept: bool,
    duration_ms: Option<u64>,
    position_ms: u64,
    whole: bool,
    waiting: bool,
    moved: Instant,
}

#[derive(Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Told {
    Ready {
        load: u64,
        duration: Option<f64>,
    },
    Positioned {
        load: u64,
        position: f64,
    },
    Tick {
        load: u64,
        position: f64,
    },
    Waiting {
        load: u64,
        waiting: bool,
    },
    Ended {
        load: u64,
    },
    /// The numbers of a page's `MediaError`: 2 the network, 3 it is not a song, 4 it cannot be had.
    Failed {
        load: u64,
        code: u8,
    },
}

struct Shared {
    engine: Engine,
    current: Mutex<Option<Current>>,
    playing: AtomicBool,
    /// The page means to play, also while a song opens and nothing sounds yet.
    wanted: AtomicBool,
    /// When the last song had nothing more to play.
    ended: Mutex<Option<Instant>>,
}

impl Shared {
    fn current(&self) -> MutexGuard<'_, Option<Current>> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Audio(Arc<Shared>);

impl Audio {
    pub fn start(app: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        // For tests on a computer without sound.
        let silent = std::env::var_os("REQUIEM_SILENT").is_some();
        let engine = engine(
            app,
            if silent {
                Output::Silent
            } else {
                Output::System
            },
        )?;
        let shared = Arc::new(Shared {
            engine,
            current: Mutex::new(None),
            playing: AtomicBool::new(false),
            wanted: AtomicBool::new(false),
            ended: Mutex::new(None),
        });
        let (mine, app) = (shared.clone(), app.clone());
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                let mut second = 0;
                loop {
                    let event = mine.engine.wait(TICK);
                    for told in hear(&mine, &app, event) {
                        if let Told::Tick { position, .. } = told
                            && position as u64 != second
                        {
                            second = position as u64;
                            if let Some(player) = app.try_state::<SystemPlayer>() {
                                player.at(true, position);
                            }
                        }
                        let _ = app.emit(HEARD, told);
                    }
                }
            })?;
        Ok(Self(shared))
    }

    pub fn playing(&self) -> bool {
        self.0.playing.load(Ordering::Relaxed)
    }

    pub fn want(&self, playing: bool) {
        self.0.wanted.store(playing, Ordering::Relaxed);
    }

    /// Nothing sounds, but it may at once: a song opens, or one has just ended and the page has not said what follows.
    pub fn going_on(&self) -> bool {
        let ended = *self.0.ended.lock().unwrap_or_else(|e| e.into_inner());
        self.0.wanted.load(Ordering::Relaxed)
            || ended.is_some_and(|at| at.elapsed() < Duration::from_secs(1))
    }

    /// Runs only when that load is still the one of the page.
    fn on(&self, load: u64, run: impl FnOnce(&Shared, &mut Current)) {
        if let Some(current) = self.0.current().as_mut().filter(|c| c.load == load) {
            run(&self.0, current);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn engine(_: &AppHandle, output: Output) -> Result<Engine, Box<dyn std::error::Error>> {
    Ok(Engine::new(output)?)
}

/// Its libmpv is told whom to trust: whom the rest of the app does.
#[cfg(target_os = "macos")]
fn engine(app: &AppHandle, output: Output) -> Result<Engine, Box<dyn std::error::Error>> {
    let folder = app.path().app_cache_dir()?;
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("authorities.pem");
    match tauri_plugin_playback::desktop::write_authorities(&file) {
        Ok(()) => Ok(Engine::trusting(output, &file)?),
        Err(e) => {
            eprintln!("nothing will play over HTTPS: {e}");
            Ok(Engine::new(output)?)
        }
    }
}

fn seconds(ms: u64) -> f64 {
    ms as f64 / 1_000.0
}

fn hear(shared: &Shared, app: &AppHandle, event: Option<Event>) -> Vec<Told> {
    let mut slot = shared.current();
    let Some(c) = slot.as_mut() else {
        return Vec::new();
    };
    let load = c.load;
    let mut told = Vec::new();
    match event {
        Some(Event::Ready { entry, duration_ms }) if entry == c.entry => {
            c.duration_ms = duration_ms;
            told.push(Told::Ready {
                load,
                duration: duration_ms.map(seconds),
            });
        }
        Some(Event::Positioned { entry }) if entry == c.entry => {
            c.position_ms = shared.engine.position_ms().unwrap_or(c.position_ms);
            c.moved = Instant::now();
            c.waiting = false;
            told.push(Told::Positioned {
                load,
                position: seconds(c.position_ms),
            });
        }
        Some(Event::Starved { entry, waiting }) if entry == c.entry && waiting != c.waiting => {
            c.waiting = waiting;
            c.moved = Instant::now();
            told.push(Told::Waiting { load, waiting });
        }
        Some(Event::Finished { entry, how }) if entry == c.entry && how != Finish::Stopped => {
            if how == Finish::End {
                // Before it stops playing: a window closed in between must find one of the two.
                *shared.ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            }
            shared.playing.store(false, Ordering::Relaxed);
            match how {
                // The page asks for it again, and then it comes from the server.
                Finish::Failed(Failure::Source | Failure::Decode) if c.kept => {
                    if let Some(id) = song_id(&c.path) {
                        app.state::<Downloads>().broken(id);
                    }
                    told.push(Told::Failed { load, code: 2 });
                }
                Finish::Failed(Failure::Source) => {
                    // Asked apart: this thread goes on listening.
                    let (app, path) = (app.clone(), c.path.clone());
                    tauri::async_runtime::spawn(async move {
                        let code = match app.state::<Server>().status_of(&path).await {
                            None => 2,
                            Some(s) if s.is_server_error() && s != 503 => 2,
                            Some(_) => 4,
                        };
                        let _ = app.emit(HEARD, Told::Failed { load, code });
                    });
                }
                Finish::Failed(Failure::Decode) => told.push(Told::Failed { load, code: 3 }),
                Finish::Failed(_) => told.push(Told::Failed { load, code: 4 }),
                _ if cut(c) => told.push(Told::Failed { load, code: 2 }),
                _ => told.push(Told::Ended { load }),
            }
        }
        _ => {}
    }
    if shared.playing.load(Ordering::Relaxed)
        && let Some(position) = shared.engine.position_ms()
    {
        c.whole |= shared.engine.read_to_the_end();
        if position != c.position_ms {
            c.position_ms = position;
            c.moved = Instant::now();
            if std::mem::take(&mut c.waiting) {
                told.push(Told::Waiting {
                    load,
                    waiting: false,
                });
            }
            told.push(Told::Tick {
                load,
                position: seconds(position),
            });
        } else if !c.waiting
            && c.duration_ms.is_some()
            && c.moved.elapsed() > Duration::from_secs(1)
        {
            // libmpv does not say that it waits while it connects again.
            c.waiting = true;
            told.push(Told::Waiting {
                load,
                waiting: true,
            });
        }
    }
    told
}

/// libmpv tells a cut connection as the end of the song.
fn cut(c: &Current) -> bool {
    !c.whole && c.duration_ms.is_some_and(|d| c.position_ms + 3_000 < d)
}

/// Only the songs of the person's server, by their path.
fn playable(path: &str) -> bool {
    ["/api/stream/", "/api/preview/", "/api/external/"]
        .iter()
        .any(|start| {
            path.strip_prefix(start)
                .is_some_and(|rest| !rest.is_empty())
        })
        && !path.contains("..")
}

fn song_id(path: &str) -> Option<&str> {
    path.strip_prefix("/api/stream/")?.split('?').next()
}

/// Opens it paused. The page says when to start, once it has chosen the second.
#[tauri::command(async)]
pub fn audio_load(
    audio: State<'_, Audio>,
    server: State<'_, Server>,
    downloads: State<'_, Downloads>,
    load: u64,
    path: String,
) -> Result<(), String> {
    if !playable(&path) {
        return Err("not a song".into());
    }
    let file = song_id(&path).and_then(|id| downloads.file(id));
    let kept = file.is_some();
    let media = if let Some(file) = file {
        Media {
            url: file.display().to_string(),
            ..Media::default()
        }
    } else {
        let (url, session) = server.media(&path).ok_or("signed out")?;
        Media {
            url,
            headers: vec![
                ("X-Session-Id".into(), session),
                ("X-Requiem-Ritmo".into(), RATE.into()),
            ],
            start_ms: 0,
        }
    };
    // Held while loading: the first event finds the entry it is of.
    let mut current = audio.0.current();
    audio.0.playing.store(false, Ordering::Relaxed);
    let entry = audio
        .0
        .engine
        .load(&media, false)
        .map_err(|e| e.to_string())?;
    *current = Some(Current {
        load,
        entry,
        path,
        kept,
        duration_ms: None,
        position_ms: 0,
        whole: false,
        waiting: false,
        moved: Instant::now(),
    });
    Ok(())
}

#[tauri::command(async)]
pub fn audio_play(audio: State<'_, Audio>, load: u64) {
    audio.on(load, |shared, current| {
        current.moved = Instant::now();
        shared
            .playing
            .store(shared.engine.play().is_ok(), Ordering::Relaxed);
    });
}

#[tauri::command(async)]
pub fn audio_pause(audio: State<'_, Audio>, load: u64) {
    audio.on(load, |shared, _| {
        let _ = shared.engine.pause();
        shared.playing.store(false, Ordering::Relaxed);
    });
}

#[tauri::command(async)]
pub fn audio_seek(audio: State<'_, Audio>, load: u64, position: f64) -> Result<(), String> {
    let mut result = Ok(());
    audio.on(load, |shared, current| {
        let to = (position.max(0.0) * 1_000.0) as u64;
        result = shared.engine.seek(to).map_err(|e| e.to_string());
        if result.is_ok() {
            // A cut while it seeks is judged from where it was going.
            current.position_ms = to;
            current.moved = Instant::now();
        }
    });
    result
}

#[tauri::command(async)]
pub fn audio_stop(audio: State<'_, Audio>) {
    *audio.0.current() = None;
    audio.0.playing.store(false, Ordering::Relaxed);
    let _ = audio.0.engine.stop();
}

#[tauri::command(async)]
pub fn audio_volume(audio: State<'_, Audio>, level: f64) -> Result<(), String> {
    audio.0.engine.set_volume(level).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_songs_of_the_server_are_played() {
        for path in [
            "/api/stream/a1?variante=ligera",
            "/api/preview/abc",
            "/api/external/x",
        ] {
            assert!(super::playable(path), "{path}");
        }
        for path in [
            "/api/stream/",
            "/api/me",
            "https://example/a",
            "/etc/passwd",
            "/api/stream/../me",
        ] {
            assert!(!super::playable(path), "{path}");
        }
    }
}
