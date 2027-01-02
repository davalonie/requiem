//! libmpv as the phone's player, to try the app on Linux. The iPhone's own is `plugins/tauri-plugin-playback/ios`.

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tauri::AppHandle;
use tauri_plugin_playback::contract::LoadId;
use tauri_plugin_playback::desktop::{Engine, EntryId, Event, Failure, Finish, Media, Output};

use super::player::{Heard, Media as Source, Sound, Told};

#[derive(Default)]
struct State {
    /// What libmpv has: the song that plays, and the one prepared behind it.
    loads: Vec<(EntryId, LoadId)>,
    wanted: bool,
    sounding: bool,
    position_ms: u64,
    duration_ms: Option<u64>,
    whole: bool,
    /// A preview ends here.
    until_ms: Option<u64>,
}

struct Shared {
    engine: Engine,
    state: Mutex<State>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct Lab(Arc<Shared>);

pub fn start(
    _: &AppHandle,
    back: Box<dyn Fn(Heard) + Send + Sync>,
) -> Result<Box<dyn Sound>, Box<dyn std::error::Error>> {
    let silent = std::env::var_os("REQUIEM_SILENT").is_some();
    let output = if silent {
        Output::Silent
    } else {
        Output::System
    };
    let shared = Arc::new(Shared {
        engine: Engine::new(output)?,
        state: Mutex::default(),
    });
    let back: Arc<dyn Fn(Heard) + Send + Sync> = back.into();
    if let Ok(port) = std::env::var("REQUIEM_LAB_PORT") {
        listen(&port, shared.clone(), back.clone())?;
    }
    let mine = shared.clone();
    std::thread::spawn(move || {
        loop {
            let event = mine.engine.wait(Duration::from_millis(250));
            let told = hear(&mine, event);
            for heard in told {
                if !matches!(heard, Heard::Progress { .. }) {
                    eprintln!("heard {heard:?}");
                }
                back(heard);
            }
        }
    });
    Ok(Box::new(Lab(shared)))
}

/// The rest of a phone: each line is something that it says, such as a button of the lock screen or a call that comes in.
fn listen(
    port: &str,
    shared: Arc<Shared>,
    back: Arc<dyn Fn(Heard) + Send + Sync>,
) -> std::io::Result<()> {
    let door = TcpListener::bind(format!("127.0.0.1:{port}"))?;
    std::thread::spawn(move || {
        for line in door
            .incoming()
            .flatten()
            .flat_map(|c| BufReader::new(c).lines())
            .map_while(Result::ok)
        {
            let mut said: Value = serde_json::from_str(&line).unwrap_or_default();
            if said["type"] == "interrupted" {
                let mut state = shared.state();
                let _ = shared.engine.pause();
                (state.wanted, state.sounding) = (false, false);
                said["load"] = json!(state.loads.first().map(|l| &l.1));
            }
            match serde_json::from_value(said) {
                Ok(heard) => back(heard),
                Err(e) => eprintln!("the lab said something unknown: {e}"),
            }
        }
    });
    Ok(())
}

fn media(source: Source, start_ms: u64) -> Media {
    Media {
        url: source.url,
        headers: source.headers.into_iter().collect(),
        start_ms,
    }
}

impl Sound for Lab {
    fn tell(&mut self, told: Told) {
        eprintln!(
            "told {}",
            serde_json::to_value(&told).unwrap_or_default()["type"]
        );
        let engine = &self.0.engine;
        let mut state = self.0.state();
        let is_current =
            |state: &State, load: &LoadId| state.loads.first().is_some_and(|l| l.1 == *load);
        let done = match told {
            Told::Load {
                load,
                media: source,
                position_ms,
                play,
            } => engine.load(&media(source, position_ms), play).map(|entry| {
                *state = State {
                    loads: vec![(entry, load)],
                    wanted: play,
                    position_ms,
                    ..State::default()
                };
            }),
            Told::Preview {
                load,
                media: source,
                from_ms,
                limit_ms,
            } => engine.load(&media(source, from_ms), true).map(|entry| {
                *state = State {
                    loads: vec![(entry, load)],
                    wanted: true,
                    position_ms: from_ms,
                    until_ms: Some(from_ms + limit_ms),
                    ..State::default()
                };
            }),
            Told::Preload {
                load,
                media: source,
            } => {
                state.loads.truncate(1);
                engine
                    .preload(&media(source, 0))
                    .map(|entry| state.loads.push((entry, load)))
            }
            Told::CancelPreload { load } => {
                if let Some(at) = state.loads.iter().skip(1).position(|l| l.1 == load) {
                    let (entry, _) = state.loads.remove(at + 1);
                    engine.cancel_preload(entry);
                }
                Ok(())
            }
            Told::Play { load } if is_current(&state, &load) => {
                state.wanted = true;
                engine.play()
            }
            Told::Pause { load } if is_current(&state, &load) => {
                state.wanted = false;
                engine.pause()
            }
            Told::Seek { load, position_ms } if is_current(&state, &load) => {
                state.position_ms = position_ms;
                engine.seek(position_ms)
            }
            Told::Stop => {
                *state = State::default();
                engine.stop()
            }
            _ => Ok(()),
        };
        if let Err(e) = done {
            eprintln!("the player refused an order: {e}");
        }
    }
}

fn hear(shared: &Shared, event: Option<Event>) -> Vec<Heard> {
    let mut state = shared.state();
    let mut told = Vec::new();
    let Some((current, mut load)) = state.loads.first().cloned() else {
        return told;
    };
    match event {
        Some(Event::Started { entry, .. }) if state.loads.get(1).is_some_and(|l| l.0 == entry) => {
            state.loads.remove(0);
            load = state.loads[0].1.clone();
            state.position_ms = 0;
            state.duration_ms = None;
            state.whole = false;
            told.push(Heard::Transitioned { load: load.clone() });
        }
        Some(Event::Ready { entry, duration_ms }) if state.loads[0].0 == entry => {
            state.duration_ms = duration_ms;
            told.push(Heard::Ready {
                load: load.clone(),
                duration_ms,
            });
        }
        Some(Event::Starved {
            entry,
            waiting: true,
        }) if entry == current && state.wanted => {
            state.sounding = false;
            told.push(Heard::Waiting {
                load: load.clone(),
                position_ms: state.position_ms,
            });
        }
        Some(Event::Finished { entry, how }) if entry == current => {
            let cut = !state.whole
                && state
                    .duration_ms
                    .is_some_and(|d| state.position_ms + 3_000 < d);
            match how {
                Finish::Stopped => {}
                Finish::End if !cut => {
                    if state.loads.len() < 2 {
                        state.sounding = false;
                        told.push(Heard::Ended { load: load.clone() });
                    }
                }
                how => {
                    // Without this, libmpv goes on to the prepared song.
                    let _ = shared.engine.stop();
                    state.loads.truncate(1);
                    told.push(Heard::Failed {
                        load: load.clone(),
                        decode: how == Finish::Failed(Failure::Decode),
                    });
                }
            }
        }
        _ => {}
    }
    if state.duration_ms.is_none() {
        return told;
    }
    if !state.wanted {
        if std::mem::take(&mut state.sounding) || matches!(told.last(), Some(Heard::Ready { .. })) {
            told.push(Heard::Paused {
                load,
                position_ms: state.position_ms,
            });
        }
        return told;
    }
    let Some(position_ms) = shared.engine.position_ms() else {
        return told;
    };
    state.whole |= shared.engine.read_to_the_end();
    if state.until_ms.is_some_and(|until| position_ms >= until) {
        let _ = shared.engine.stop();
        *state = State::default();
        told.push(Heard::Ended { load });
    } else if position_ms != state.position_ms {
        state.position_ms = position_ms;
        told.push(if std::mem::replace(&mut state.sounding, true) {
            Heard::Progress {
                load,
                position_ms,
                buffered_ms: shared.engine.buffered_ms().unwrap_or(0),
            }
        } else {
            Heard::Playing { load, position_ms }
        });
    }
    told
}

/// There is no browser to open here.
pub fn open(_: &AppHandle, url: &tauri::Url) {
    eprintln!("outside: {url}");
}
