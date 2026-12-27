//! In its own process: the locale is of the whole program.
#![cfg(target_os = "linux")]
#![allow(unsafe_code)]

use tauri_plugin_playback::desktop::{Engine, Output};

/// GTK adopts the locale of the system. With a decimal comma libmpv would not start.
#[test]
fn it_starts_in_a_system_in_spanish() {
    // SAFETY: a static string, and the only thread that touches the locale.
    let spanish = unsafe { libc::setlocale(libc::LC_ALL, c"es_ES.UTF-8".as_ptr()) };
    if spanish.is_null() {
        eprintln!("skipped: this system has no es_ES.UTF-8");
        return;
    }
    Engine::new(Output::Silent).unwrap();
}
