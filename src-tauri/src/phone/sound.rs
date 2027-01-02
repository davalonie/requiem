//! The iPhone's player, in Swift: `plugins/tauri-plugin-playback/ios`.

use serde::de::DeserializeOwned;
use serde_json::json;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use tauri_plugin_playback::iphone::Iphone;

use super::fetch::Arrival;
use super::player::{Heard, Sound, Told};
use crate::home::downloads::Downloads;

struct Swift(AppHandle);

impl Sound for Swift {
    fn tell(&mut self, told: Told) {
        if let Err(e) = self.0.state::<Iphone>().run("tell", told) {
            eprintln!("the player refused an order: {e}");
        }
    }
}

fn channel<T: DeserializeOwned>(hear: impl Fn(T) + Send + Sync + 'static) -> Channel {
    Channel::new(move |body| {
        match body.deserialize() {
            Ok(said) => hear(said),
            Err(e) => eprintln!("the phone said something unknown: {e}"),
        }
        Ok(())
    })
}

pub fn start(
    app: &AppHandle,
    back: Box<dyn Fn(Heard) + Send + Sync>,
) -> Result<Box<dyn Sound>, Box<dyn std::error::Error>> {
    let downloads = app.clone();
    let fetched = channel(move |arrival: Arrival| downloads.state::<Downloads>().arrived(arrival));
    let start = json!({"heard": channel(back), "fetched": fetched});
    app.state::<Iphone>().run("start", start)?;
    Ok(Box::new(Swift(app.clone())))
}

/// A link out of the app, in the person's browser.
pub fn open(app: &AppHandle, url: &tauri::Url) {
    let _ = app.state::<Iphone>().run("open", json!({"url": url}));
}
