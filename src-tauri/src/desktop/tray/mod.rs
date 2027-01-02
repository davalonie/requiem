//! The icon of the system's tray, or of the menu bar of a Mac: where the app is when its window is closed.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(not(target_os = "linux"))]
#[path = "others.rs"]
mod system;

use tauri::AppHandle;

use super::media::press;

pub use system::{shown, start};

struct Choice {
    spanish: &'static str,
    english: &'static str,
    run: fn(&AppHandle),
}

impl Choice {
    fn label(&self, spanish: bool) -> &'static str {
        if spanish { self.spanish } else { self.english }
    }
}

/// Its menu. `None` is a line between two groups.
const CHOICES: [Option<Choice>; 7] = [
    Some(Choice {
        spanish: "Mostrar Requiem",
        english: "Show Requiem",
        run: super::show,
    }),
    None,
    Some(Choice {
        spanish: "Reproducir o pausar",
        english: "Play or pause",
        run: |app| press(app, "toggle"),
    }),
    Some(Choice {
        spanish: "Siguiente",
        english: "Next",
        run: |app| press(app, "nexttrack"),
    }),
    Some(Choice {
        spanish: "Anterior",
        english: "Previous",
        run: |app| press(app, "previoustrack"),
    }),
    None,
    Some(Choice {
        spanish: "Salir",
        english: "Quit",
        run: |app| app.exit(0),
    }),
];

fn spanish() -> bool {
    sys_locale::get_locale().is_some_and(|locale| locale.starts_with("es"))
}
