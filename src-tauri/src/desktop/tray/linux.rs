//! The tray of Linux, without libraries of the system. A desktop without a tray goes without it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, TrayMethods};
use tauri::AppHandle;

use super::CHOICES;
use crate::desktop::{leave_if_forgotten, show};

struct Tray {
    app: AppHandle,
    icon: Vec<Icon>,
    spanish: bool,
}

/// Whether somebody shows the icon now: without it, a window that is closed in silence could not be seen again.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// How long a tray may be away while the desktop starts it again.
const BLINK: Duration = Duration::from_secs(10);

pub fn shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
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
        spanish: super::spanish(),
    };
    tauri::async_runtime::spawn(async move {
        // The tray may start after the app, at the beginning of the session. Without one, `tray_unavailable` says so
        // before this ends.
        SHOWN.store(true, Ordering::Relaxed);
        match tray.assume_sni_available(true).spawn().await {
            Ok(handle) => {
                // It lives as long as the app.
                std::mem::forget(handle);
            }
            Err(e) => {
                SHOWN.store(false, Ordering::Relaxed);
                eprintln!("without a tray icon: {e}");
            }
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

    fn tray_available(&self) {
        SHOWN.store(true, Ordering::Relaxed);
    }

    fn tray_unavailable(&self, _reason: ksni::Error) -> bool {
        SHOWN.store(false, Ordering::Relaxed);
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(BLINK).await;
            if !shown() {
                leave_if_forgotten(&app);
            }
        });
        true // It goes on waiting for one.
    }

    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        show(&self.app);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        CHOICES
            .iter()
            .map(|choice| match choice {
                None => MenuItem::Separator,
                Some(choice) => StandardItem {
                    label: choice.label(self.spanish).into(),
                    activate: Box::new(|tray: &mut Self, _| (choice.run)(&tray.app)),
                    ..Default::default()
                }
                .into(),
            })
            .collect()
    }
}
