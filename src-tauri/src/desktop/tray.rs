//! The icon of the system's tray: where the app is when its window is closed. A desktop without a tray goes without it.

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, TrayMethods};
use tauri::AppHandle;

use super::media::press;

struct Tray {
    app: AppHandle,
    icon: Vec<Icon>,
    spanish: bool,
}

pub fn start(app: &AppHandle) {
    let icon = app.default_window_icon().map(|image| Icon {
        width: image.width() as i32,
        height: image.height() as i32,
        data: image
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[3], p[0], p[1], p[2]])
            .collect(),
    });
    let tray = Tray {
        app: app.clone(),
        icon: icon.into_iter().collect(),
        spanish: ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("es")),
    };
    tauri::async_runtime::spawn(async move {
        // The tray may start after the app, at the beginning of the session.
        match tray.assume_sni_available(true).spawn().await {
            Ok(handle) => {
                // It lives as long as the app.
                std::mem::forget(handle);
            }
            Err(e) => eprintln!("without a tray icon: {e}"),
        }
    });
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "io.github.davalonie.requiem".into()
    }

    fn title(&self) -> String {
        "Requiem".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        super::show(&self.app);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |spanish: &str, english: &str, run: fn(&AppHandle)| {
            StandardItem {
                label: if self.spanish { spanish } else { english }.into(),
                activate: Box::new(move |tray: &mut Self, _| run(&tray.app)),
                ..Default::default()
            }
            .into()
        };
        vec![
            item("Mostrar Requiem", "Show Requiem", super::show),
            MenuItem::Separator,
            item("Reproducir o pausar", "Play or pause", |app| {
                press(app, "toggle")
            }),
            item("Siguiente", "Next", |app| press(app, "nexttrack")),
            item("Anterior", "Previous", |app| press(app, "previoustrack")),
            MenuItem::Separator,
            item("Salir", "Quit", |app| app.exit(0)),
        ]
    }
}
