//! The AppImage in the menu of applications. A package that is only a file installs nothing, so the desktop has no icon
//! for its window (GNOME on Wayland takes it from the installed entry with the window's name) and no way to search for
//! it. The person may add it from Settings. The DEB brings its own entry, and nothing is offered there.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{fs, io};

use tauri::{AppHandle, Manager};

/// As the window is called (`set_prgname`).
const ENTRY: &str = "applications/Requiem.desktop";
const ICON_NAME: &str = "io.github.davalonie.requiem";
const ICON: &[u8] = include_bytes!("../../icons/128x128@2x.png");
/// What says that an entry is ours to change and remove.
const OURS: &str = "X-Requiem-AppImage=true";

struct Menu {
    /// `~/.local/share`.
    data: PathBuf,
    package: PathBuf,
}

impl Menu {
    fn here(app: &AppHandle) -> Option<Self> {
        let package = PathBuf::from(std::env::var_os("APPIMAGE").filter(|p| !p.is_empty())?);
        let data = app.path().data_dir().ok()?;
        Some(Self { data, package })
    }

    fn entry(&self) -> PathBuf {
        self.data.join(ENTRY)
    }

    fn icon(&self) -> PathBuf {
        let name = format!("icons/hicolor/256x256/apps/{ICON_NAME}.png");
        self.data.join(name)
    }

    /// Whether the entry is there, or nothing when somebody else wrote it.
    fn added(&self) -> Option<bool> {
        match fs::read_to_string(self.entry()) {
            Ok(text) => text.lines().any(|line| line == OURS).then_some(true),
            Err(e) => (e.kind() == io::ErrorKind::NotFound).then_some(false),
        }
    }

    fn text(&self) -> io::Result<String> {
        let path = written(self.package.as_os_str())?;
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=Requiem\nComment=Tu biblioteca de música personal\n\
             Exec={}\nTryExec={}\nIcon={ICON_NAME}\nStartupWMClass=Requiem\nCategories=AudioVideo;Audio;Player;\n\
             Terminal=false\n{OURS}\n",
            quoted(path),
            escaped(path),
        ))
    }

    fn add(&self) -> io::Result<()> {
        let text = self.text()?;
        put(&self.icon(), ICON)?;
        put(&self.entry(), text.as_bytes())
    }

    fn remove(&self) -> io::Result<()> {
        for file in [self.entry(), self.icon()] {
            match fs::remove_file(file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

fn put(file: &Path, content: &[u8]) -> io::Result<()> {
    let folder = file.parent().expect("a folder");
    fs::create_dir_all(folder)?;
    let new = file.with_extension("requiem-new");
    fs::write(&new, content)?;
    fs::rename(new, file)
}

/// The path as an entry may hold it: one line of UTF-8.
fn written(path: &OsStr) -> io::Result<&str> {
    path.to_str()
        .filter(|p| p.starts_with('/') && !p.chars().any(char::is_control))
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

/// A value of an entry, where the backslash is special.
fn escaped(path: &str) -> String {
    path.replace('\\', "\\\\")
}

/// One argument of `Exec`, which has its own rules under those of the value.
fn quoted(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    escaped(&out)
}

/// The AppImage may have moved, or be a newer one with another name: the entry goes on opening this.
pub fn start(app: &AppHandle) {
    let Some(menu) = Menu::here(app) else { return };
    if menu.added() != Some(true) {
        return;
    }
    let same = fs::read_to_string(menu.entry()).ok() == menu.text().ok();
    if !same && let Err(e) = menu.add() {
        eprintln!("the entry of the menu was not updated: {e}");
    }
}

/// Whether the app is in the menu because the person added it. Nothing when there is nothing to offer.
#[tauri::command]
pub fn menu_entry(app: AppHandle) -> Option<bool> {
    Menu::here(&app)?.added()
}

#[tauri::command]
pub fn menu_entry_keep(app: AppHandle, on: bool) -> Result<(), String> {
    let menu = Menu::here(&app).filter(|m| m.added().is_some());
    let menu = menu.ok_or("unavailable")?;
    let done = if on { menu.add() } else { menu.remove() };
    done.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(data: &Path, package: &str) -> Menu {
        Menu {
            data: data.to_owned(),
            package: package.into(),
        }
    }

    #[test]
    fn it_is_added_and_removed_whole() {
        let home = tempfile::tempdir().unwrap();
        let menu = menu(home.path(), "/opt/Requiem.AppImage");
        assert_eq!(menu.added(), Some(false));
        menu.remove().unwrap();
        menu.add().unwrap();
        assert_eq!(menu.added(), Some(true));
        let text = fs::read_to_string(menu.entry()).unwrap();
        assert!(text.contains("\nExec=\"/opt/Requiem.AppImage\"\nTryExec=/opt/Requiem.AppImage\n"));
        assert_eq!(fs::read(menu.icon()).unwrap(), ICON);
        menu.remove().unwrap();
        assert_eq!(menu.added(), Some(false));
        assert!(!menu.icon().exists());
    }

    #[test]
    fn an_entry_of_somebody_else_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let menu = menu(home.path(), "/opt/Requiem.AppImage");
        put(&menu.entry(), b"[Desktop Entry]\nName=Mine\n").unwrap();
        assert_eq!(menu.added(), None);
    }

    #[test]
    fn a_path_cannot_add_an_order() {
        assert_eq!(quoted("/a b/100%.AppImage"), "\"/a b/100%%.AppImage\"");
        assert_eq!(quoted("/$(x)`y`\"z"), r#""/\\$(x)\\`y\\`\\"z""#);
        for path in ["/a\nExec=b", "relative", ""] {
            assert!(written(OsStr::new(path)).is_err(), "{path:?}");
        }
    }
}
