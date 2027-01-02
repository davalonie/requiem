//! The downloads that iOS makes for the app (`plugins/tauri-plugin-playback/ios/Sources/Fetcher.swift`). They go on while
//! the app sleeps or is closed, and what arrived meanwhile is told when it opens.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_playback::iphone::Iphone;

/// How one ended. Its file is where it was asked to be.
#[derive(Clone, Deserialize)]
pub struct Arrival {
    pub id: String,
    /// What the server answered, or 0 when nobody did.
    pub status: u16,
    pub kind: String,
}

#[derive(Default)]
struct State {
    asked: HashSet<String>,
    arrived: HashMap<String, Arrival>,
}

#[derive(Default)]
pub struct Fetches(Mutex<State>);

impl Fetches {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Once of each: iOS itself insists while there is no network.
    pub fn ask(&self, app: &AppHandle, id: &str, part: &Path, (url, session): (String, String)) {
        let mut state = self.state();
        if state.arrived.contains_key(id) || !state.asked.insert(id.to_owned()) {
            return;
        }
        let order = json!({"id": id, "url": url, "part": part,
            "headers": {"X-Session-Id": session, "X-Requiem-Transfer": "download"}});
        run(app, "fetch", order);
    }

    pub fn arrived(&self, arrival: Arrival) {
        let mut state = self.state();
        state.asked.remove(&arrival.id);
        state.arrived.insert(arrival.id.clone(), arrival);
    }

    pub fn first(&self) -> Option<String> {
        self.state().arrived.keys().next().cloned()
    }

    pub fn take(&self, id: &str) -> Option<Arrival> {
        self.state().arrived.remove(id)
    }

    pub fn forget(&self, app: &AppHandle, id: &str) {
        self.state().asked.remove(id);
        run(app, "forget", json!({"id": id}));
    }
}

fn run(app: &AppHandle, order: &str, with: Value) {
    if let Err(e) = app.state::<Iphone>().run(order, with) {
        eprintln!("the phone refused a download order: {e}");
    }
}
