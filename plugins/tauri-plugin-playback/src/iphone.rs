//! The Swift side of the plugin (`ios/`, #55), registered with the app.

use serde::Serialize;
use tauri::plugin::{PluginApi, PluginHandle};
use tauri::{AppHandle, Manager, Runtime, Wry};

/// Its orders are in `ios/Sources/PlaybackPlugin.swift`.
pub struct Iphone<R: Runtime = Wry>(PluginHandle<R>);

#[allow(unsafe_code)]
mod swift {
    tauri::ios_plugin_binding!(init_plugin_playback);

    /// The macro makes it private.
    pub fn plugin() -> unsafe fn() -> *const std::ffi::c_void {
        init_plugin_playback
    }
}

pub(crate) fn register<R: Runtime>(
    app: &AppHandle<R>,
    api: &PluginApi<R, ()>,
) -> Result<(), Box<dyn std::error::Error>> {
    let handle = api.register_ios_plugin(swift::plugin())?;
    app.manage(Iphone(handle));
    Ok(())
}

impl<R: Runtime> Iphone<R> {
    /// It answers at once: what comes of it is told later. Not for the thread of the page.
    pub fn run(&self, order: &str, with: impl Serialize) -> Result<(), String> {
        let done: Result<serde_json::Value, _> = self.0.run_mobile_plugin(order, with);
        done.map(|_| ()).map_err(|e| e.to_string())
    }
}
