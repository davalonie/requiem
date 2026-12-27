//! What the server last answered of the library, so that the app opens and shows it without a connection.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Mutex;

use super::server::private;

const MAX: u64 = 64 * 1024 * 1024;

pub struct Answers {
    root: PathBuf,
    /// The last one written of each, not to write the same again.
    written: Mutex<HashMap<PathBuf, u64>>,
}

/// Only what is read. The library also changes things with a GET (`star`, `createPlaylist`): an old answer of those
/// would say that it was done.
pub fn worth(path: &str) -> bool {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    if let Some(order) = route.strip_prefix("/api/library/") {
        return match order {
            "getCoverArt" => false,
            "search3" => query.contains("query=%20&"),
            "requiemArtist" => true,
            _ => order.starts_with("get"),
        };
    }
    route == "/api/me"
        || route == "/api/track-preferences"
        || route == "/api/recent-playlists"
        || route == "/api/sources"
        || route.starts_with("/api/home/")
        || route.starts_with("/api/mixed-playlists")
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Answers {
    pub fn open(root: PathBuf) -> Self {
        let mut files: Vec<_> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|home| std::fs::read_dir(home.path()).ok())
            .flat_map(|files| files.flatten())
            .filter_map(|f| {
                let about = f.metadata().ok()?;
                Some((about.modified().ok()?, about.len(), f.path()))
            })
            .collect();
        files.sort();
        let mut size: u64 = files.iter().map(|f| f.1).sum();
        for (_, len, path) in files {
            if size <= MAX {
                break;
            }
            let _ = std::fs::remove_file(path);
            size -= len;
        }
        Self {
            root,
            written: Mutex::default(),
        }
    }

    fn file(&self, home: &str, path: &str) -> PathBuf {
        self.root.join(home).join(format!("{:016x}", hash(path)))
    }

    pub fn keep(&self, home: &str, path: &str, answer: &[u8]) {
        let Ok(answer) = std::str::from_utf8(answer) else {
            return;
        };
        let (file, print) = (self.file(home, path), hash(answer));
        let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if written.get(&file) == Some(&print) {
            return;
        }
        let _ = std::fs::create_dir_all(self.root.join(home));
        if private(&file, &format!("{path}\n{answer}")).is_ok() {
            written.insert(file, print);
        }
    }

    pub fn find(&self, home: &str, path: &str) -> Option<Vec<u8>> {
        let mut raw = std::fs::read(self.file(home, path)).ok()?;
        let rest = raw.strip_prefix(path.as_bytes())?.strip_prefix(b"\n")?;
        let start = raw.len() - rest.len();
        Some(raw.split_off(start))
    }

    pub fn forget(&self, home: &str) {
        self.written
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let _ = std::fs::remove_dir_all(self.root.join(home));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_never_has_an_old_answer() {
        for path in [
            "/api/me",
            "/api/library/getPlaylist?id=1",
            "/api/library/search3?query=%20&songCount=500",
            "/api/home/lists",
        ] {
            assert!(worth(path), "{path}");
        }
        for path in [
            "/api/library/star?id=1",
            "/api/library/createPlaylist?name=getPlaylists",
            "/api/library/getCoverArt?id=1",
            "/api/library/search3?query=lisboa&songCount=5",
            "/api/downloads",
            "/api/import/1",
        ] {
            assert!(!worth(path), "{path}");
        }
    }

    #[test]
    fn each_account_has_its_own() {
        let root = std::env::temp_dir().join(format!("requiem-answers-{}", std::process::id()));
        let answers = Answers::open(root.clone());
        answers.keep("ana", "/api/me", b"{\"a\":1}");
        assert_eq!(answers.find("ana", "/api/me").unwrap(), b"{\"a\":1}");
        assert!(answers.find("bea", "/api/me").is_none());
        answers.forget("ana");
        assert!(answers.find("ana", "/api/me").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
