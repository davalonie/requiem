//! Requiem's playback session for the installed app (#64).
//!
//! The session belongs to the app, never to a window: a window that opens again asks for the snapshot of the one
//! already there. The interface sends the commands of the contract and hears `playback://changed` with the new
//! revision.
//!
//! The player behind that session is Core's simulated one. It plays no sound and says so in `simulated`. What sounds is
//! here too, each with its own way in: [`desktop`] is libmpv for computers (#66), and `ios/` with [`live`] the iPhone's
//! AVPlayer and its session (#55). Android has its own in its playback service (#67).

#[cfg(desktop)]
pub mod desktop;
mod host;
#[cfg(target_os = "ios")]
pub mod iphone;
pub mod live;

pub use requiem_contract as contract;
pub use requiem_core as core;

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use requiem_contract::{Ack, CommandEnvelope, Snapshot};
use serde::Serialize;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use host::Host;

/// Heard by every window after a change: `{revision}`.
pub const CHANGED: &str = "playback://changed";

struct Playback(Mutex<Host>);

impl Playback {
    fn with<T>(&self, run: impl FnOnce(&mut Host, u64) -> T) -> T {
        // A panic elsewhere must not leave the app without its session.
        let mut host = self.0.lock().unwrap_or_else(|e| e.into_inner());
        run(&mut host, now_ms())
    }
}

#[derive(Serialize)]
struct Status {
    snapshot: Snapshot,
    /// No engine yet: nothing sounds.
    simulated: bool,
}

#[derive(Clone, Serialize)]
struct Changed {
    revision: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[tauri::command]
fn snapshot(playback: State<'_, Playback>) -> Status {
    Status {
        snapshot: playback.with(|host, now| host.snapshot(now)),
        simulated: true,
    }
}

#[tauri::command]
fn command<R: Runtime>(
    app: AppHandle<R>,
    playback: State<'_, Playback>,
    envelope: CommandEnvelope,
) -> Result<Ack, String> {
    let (ack, before, revision) = playback.with(|host, now| host.command(envelope, now));
    if revision != before {
        app.emit(CHANGED, Changed { revision })
            .map_err(|e| e.to_string())?;
    }
    Ok(ack)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("playback")
        .invoke_handler(tauri::generate_handler![snapshot, command])
        .setup(|app, _api| {
            #[cfg(target_os = "ios")]
            iphone::register(app, &_api)?;
            app.manage(Playback(Mutex::new(Host::new(now_ms()))));
            Ok(())
        })
        .build()
}
