//! The tray of Windows and the menu bar of macOS. Both are always there.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

use super::CHOICES;
use crate::desktop::show;

static SHOWN: AtomicBool = AtomicBool::new(false);

pub fn shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

pub fn start(app: &AppHandle) {
    match put(app) {
        Ok(there) => SHOWN.store(there, Ordering::Relaxed),
        Err(e) => eprintln!("without a tray icon: {e}"),
    }
}

/// Whether there is an icon: without a picture nobody would see it.
fn put(app: &AppHandle) -> tauri::Result<bool> {
    let Some(icon) = app.default_window_icon() else {
        return Ok(false);
    };
    TrayIconBuilder::new()
        .icon(icon.clone())
        .tooltip("Requiem")
        .menu(&menu(app)?)
        // On a Mac any click opens the menu. On Windows the left button opens the app.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| {
            let choice = event.id().as_ref().parse().ok();
            if let Some(Some(choice)) = choice.and_then(|n: usize| CHOICES.get(n)) {
                (choice.run)(app);
            }
        })
        .on_tray_icon_event(|tray, event| {
            if cfg!(windows)
                && let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
            {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(true)
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let (menu, spanish) = (Menu::new(app)?, super::spanish());
    for (n, choice) in CHOICES.iter().enumerate() {
        match choice {
            None => menu.append(&PredefinedMenuItem::separator(app)?)?,
            Some(choice) => {
                let label = choice.label(spanish);
                menu.append(&MenuItem::with_id(
                    app,
                    n.to_string(),
                    label,
                    true,
                    None::<&str>,
                )?)?;
            }
        }
    }
    Ok(menu)
}
