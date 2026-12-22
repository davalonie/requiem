//! What Requiem's interface asks the phone (#67).
//!
//! On Android every order goes straight to `com.requiem.app.web.DevicePlugin`, beside the playback service that owns
//! the session. Rust only says which orders exist (`build.rs`) and which class answers them. Other systems have nothing
//! behind this plugin, so the app does not add it there.

use tauri::Runtime;
use tauri::plugin::{Builder, TauriPlugin};

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::<R>::new("device")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            _api.register_android_plugin("com.requiem.app.web", "DevicePlugin")?;
            Ok(())
        })
        .build()
}
