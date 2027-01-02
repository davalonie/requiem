//! Music kept on this device, chosen by the person: it plays without the server and only they remove it.
//!
//! Each account has its folder: `index.json` says what was chosen, with a copy for when it is damaged, and the songs are
//! beside it, named by their id. A file with its final name is whole, so what is left to download is what has no file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
#[cfg(not(target_os = "ios"))]
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

use super::server::{Server, extension, private};

const TOLD: &str = "downloads";
/// After these, a song counts as failed until the person asks again or the app opens again.
const TRIES: u8 = 4;
const INDEX: [&str; 2] = ["index.json", "index.copy.json"];
/// An index nobody could read, set aside. While it is there, songs that the index does not name are not deleted.
const DAMAGED: &str = "index.damaged.json";
const AGAIN: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    kind: String,
    id: String,
    title: String,
    #[serde(default)]
    subtitle: String,
    cover_art: Option<String>,
    songs: Vec<String>,
}

impl Collection {
    fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    collections: Vec<Collection>,
    /// Each song as the page knows it, to show and play it without the server.
    songs: HashMap<String, Value>,
}

#[derive(Default)]
struct Shelf {
    folder: Option<PathBuf>,
    index: Index,
    files: HashMap<String, (String, u64)>,
    tries: HashMap<String, u8>,
    problem: Option<&'static str>,
}

/// What the page asks to keep.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chosen {
    kind: String,
    id: String,
    title: String,
    #[serde(default)]
    subtitle: String,
    cover_art: Option<String>,
    songs: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    key: String,
    kind: String,
    id: String,
    title: String,
    subtitle: String,
    cover_art: Option<String>,
    total: usize,
    done: usize,
    failed: usize,
    bytes: u64,
}

#[derive(Serialize)]
pub struct Kept {
    rows: Vec<Row>,
    /// `done`, `pending` or `failed`, by song.
    songs: HashMap<String, &'static str>,
    bytes: u64,
    /// Why nothing advances: `offline`, `wifi` or `disk`.
    problem: Option<&'static str>,
}

enum Job {
    Song(String),
    Cover(String),
}

enum Stop {
    /// No longer wanted.
    Gone,
    /// The server does not answer: it says nothing of the song.
    Later,
    Cut,
    Refused,
    Disk,
}

/// An id that is also the name of a file.
fn plain(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn cover_name(id: &str) -> String {
    id.chars()
        .take(200)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn cover_of(song: &Value) -> Option<&str> {
    song.get("coverArt")?.as_str().filter(|c| !c.is_empty())
}

impl Shelf {
    fn open(folder: Option<PathBuf>) -> Self {
        let mut shelf = Self {
            folder,
            ..Self::default()
        };
        let Some(folder) = &shelf.folder else {
            return shelf;
        };
        let found = INDEX.iter().find_map(|name| {
            let raw = std::fs::read(folder.join(name)).ok()?;
            serde_json::from_slice::<Index>(&raw)
                .inspect_err(|e| eprintln!("{name} of the downloads cannot be read: {e}"))
                .ok()
        });
        let Some(index) = found else {
            // Nothing is deleted for an index that cannot be read, now or once there is another.
            for name in INDEX {
                let _ = std::fs::rename(folder.join(name), folder.join(DAMAGED));
            }
            return shelf;
        };
        shelf.index = index;
        let damaged = folder.join(DAMAGED).exists();
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((id, ending)) = name.rsplit_once('.') else {
                continue;
            };
            if ending == "json" {
                continue;
            }
            if ending != "part" && shelf.index.songs.contains_key(id) {
                let size = entry.metadata().map_or(0, |m| m.len());
                shelf.files.insert(id.to_owned(), (name, size));
            } else if ending == "part" || !damaged {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        shelf
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(folder.join("covers"))?;
        let (new, index) = (
            folder.join("index.new.json"),
            serde_json::to_string(&self.index)?,
        );
        for name in INDEX {
            private(&new, &index)?;
            // On the disk before it takes the place of the one that is good.
            let written = std::fs::OpenOptions::new().write(true).open(&new)?;
            written.sync_all()?;
            drop(written);
            std::fs::rename(&new, folder.join(name))?;
        }
        Ok(())
    }

    fn put(&mut self, chosen: Chosen) {
        let mut ids = Vec::new();
        for song in chosen.songs {
            let Some(id) = song.get("id").and_then(Value::as_str).filter(|i| plain(i)) else {
                continue;
            };
            let id = id.to_owned();
            self.tries.remove(&id);
            self.index.songs.insert(id.clone(), song);
            ids.push(id);
        }
        let collection = Collection {
            kind: chosen.kind,
            id: chosen.id,
            title: chosen.title,
            subtitle: chosen.subtitle,
            cover_art: chosen.cover_art,
            songs: ids,
        };
        let key = collection.key();
        match self.index.collections.iter_mut().find(|c| c.key() == key) {
            Some(before) => *before = collection,
            None => self.index.collections.push(collection),
        }
        self.sweep();
    }

    /// Lets go of what no collection names any more.
    fn sweep(&mut self) {
        let wanted: HashSet<&String> = self
            .index
            .collections
            .iter()
            .flat_map(|c| &c.songs)
            .collect();
        self.index.songs.retain(|id, _| wanted.contains(id));
        let Some(folder) = &self.folder else { return };
        let songs = &self.index.songs;
        self.files.retain(|id, (name, _)| {
            songs.contains_key(id) || {
                let _ = std::fs::remove_file(folder.join(name));
                false
            }
        });
        let covers: HashSet<String> = self
            .index
            .songs
            .values()
            .filter_map(cover_of)
            .chain(
                self.index
                    .collections
                    .iter()
                    .filter_map(|c| c.cover_art.as_deref()),
            )
            .map(cover_name)
            .collect();
        for entry in std::fs::read_dir(folder.join("covers"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if !covers.contains(entry.file_name().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn failed(&self, id: &str) -> bool {
        self.tries.get(id).is_some_and(|n| *n >= TRIES)
    }

    fn pending(&self) -> Option<&String> {
        self.index
            .collections
            .iter()
            .flat_map(|c| &c.songs)
            .find(|id| !self.files.contains_key(*id) && !self.failed(id))
    }

    /// The first ones of what is left.
    #[cfg(target_os = "ios")]
    fn coming(&self, most: usize) -> Vec<String> {
        let all = self.index.collections.iter().flat_map(|c| &c.songs);
        let mut seen = HashSet::new();
        all.filter(|id| !self.files.contains_key(*id) && !self.failed(id) && seen.insert(*id))
            .take(most)
            .cloned()
            .collect()
    }

    fn next(&self) -> Option<Job> {
        if let Some(id) = self.pending() {
            return Some(Job::Song(id.clone()));
        }
        let folder = self.folder.as_ref()?;
        self.index
            .collections
            .iter()
            .filter_map(|c| c.cover_art.as_ref())
            .find(|id| {
                !self.failed(&format!("cover {id}"))
                    && !folder.join("covers").join(cover_name(id)).exists()
            })
            .map(|id| Job::Cover(id.clone()))
    }

    fn told(&self) -> Kept {
        let rows = self.index.collections.iter().map(|c| Row {
            key: c.key(),
            kind: c.kind.clone(),
            id: c.id.clone(),
            title: c.title.clone(),
            subtitle: c.subtitle.clone(),
            cover_art: c.cover_art.clone(),
            total: c.songs.len(),
            done: c
                .songs
                .iter()
                .filter(|id| self.files.contains_key(*id))
                .count(),
            failed: c.songs.iter().filter(|id| self.failed(id)).count(),
            bytes: c
                .songs
                .iter()
                .collect::<HashSet<_>>()
                .into_iter()
                .filter_map(|id| self.files.get(id))
                .map(|f| f.1)
                .sum(),
        });
        let state = |id: &String| {
            if self.files.contains_key(id) {
                "done"
            } else if self.failed(id) {
                "failed"
            } else {
                "pending"
            }
        };
        Kept {
            rows: rows.collect(),
            songs: self
                .index
                .songs
                .keys()
                .map(|id| (id.clone(), state(id)))
                .collect(),
            bytes: self.files.values().map(|f| f.1).sum(),
            problem: self.problem.filter(|_| self.pending().is_some()),
        }
    }
}

pub struct Downloads {
    app: AppHandle,
    root: PathBuf,
    shelf: Mutex<Shelf>,
    wake: Notify,
    /// Mobile data: nothing is downloaded until there is Wi-Fi.
    metered: AtomicBool,
    #[cfg(target_os = "ios")]
    fetches: crate::phone::fetch::Fetches,
}

impl Downloads {
    pub fn start(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
        app.manage(Self {
            app: app.clone(),
            root: app.path().app_data_dir()?.join("downloads"),
            shelf: Mutex::default(),
            wake: Notify::new(),
            metered: AtomicBool::new(false),
            #[cfg(target_os = "ios")]
            fetches: Default::default(),
        });
        let app = app.clone();
        tauri::async_runtime::spawn(async move { app.state::<Self>().work().await });
        Ok(())
    }

    /// The shelf of whoever is signed in now.
    fn shelf(&self) -> MutexGuard<'_, Shelf> {
        let folder = self
            .app
            .state::<Server>()
            .home()
            .map(|name| self.root.join(name));
        let mut shelf = self.shelf.lock().unwrap_or_else(|e| e.into_inner());
        if shelf.folder != folder {
            *shelf = Shelf::open(folder);
        }
        shelf
    }

    /// The file of a song, when it is here whole.
    pub fn file(&self, id: &str) -> Option<PathBuf> {
        let shelf = self.shelf();
        let path = shelf.folder.as_ref()?.join(&shelf.files.get(id)?.0);
        path.exists().then_some(path)
    }

    /// A file that does not play is downloaded again.
    pub fn broken(&self, id: &str) {
        let mut shelf = self.shelf();
        if let (Some((name, _)), Some(folder)) = (shelf.files.remove(id), &shelf.folder) {
            let _ = std::fs::remove_file(folder.join(name));
        }
        drop(shelf);
        self.go_on();
    }

    pub fn cover(&self, id: &str) -> Option<Vec<u8>> {
        let folder = self.shelf().folder.clone()?;
        std::fs::read(folder.join("covers").join(cover_name(id))).ok()
    }

    /// Whether the network is one that is paid by what goes through it.
    #[cfg_attr(desktop, allow(dead_code))]
    pub fn metered(&self, metered: bool) {
        if self.metered.swap(metered, Ordering::Relaxed) != metered {
            self.go_on();
        }
    }

    #[cfg(all(desktop, not(feature = "phone-lab")))]
    pub fn busy(&self) -> bool {
        let shelf = self.shelf();
        shelf.problem.is_none() && shelf.pending().is_some()
    }

    /// Something changed: the page is told, and the work goes on.
    pub fn go_on(&self) {
        self.wake.notify_one();
        self.tell();
    }

    fn tell(&self) {
        let _ = self.app.emit(TOLD, ());
    }

    async fn work(&self) {
        loop {
            let (job, folder) = {
                let shelf = self.shelf();
                (shelf.next(), shelf.folder.clone())
            };
            #[cfg(target_os = "ios")]
            let job = self.fetches.first().map(Job::Song).or(job);
            let (Some(job), Some(folder)) = (job, folder) else {
                self.wake.notified().await;
                continue;
            };
            if self.metered.load(Ordering::Relaxed) {
                self.shelf().problem = Some("wifi");
                self.tell();
                self.wake.notified().await;
                continue;
            }
            let (name, done) = match &job {
                Job::Song(id) => (id.clone(), self.song(&folder, id).await),
                Job::Cover(id) => (format!("cover {id}"), self.get_cover(&folder, id).await),
            };
            let mut wait = None;
            {
                let mut shelf = self.shelf();
                shelf.problem = None;
                match done {
                    Ok(()) | Err(Stop::Gone) => {}
                    Err(Stop::Refused) => {
                        shelf.tries.insert(name, TRIES);
                    }
                    Err(Stop::Cut) => {
                        *shelf.tries.entry(name).or_default() += 1;
                        wait = Some(Duration::from_secs(2));
                    }
                    Err(Stop::Later) => {
                        shelf.problem = Some("offline");
                        wait = Some(AGAIN);
                    }
                    Err(Stop::Disk) => {
                        shelf.problem = Some("disk");
                        wait = Some(AGAIN * 4);
                    }
                }
            }
            self.tell();
            if let Some(wait) = wait {
                let _ = tokio::time::timeout(wait, self.wake.notified()).await;
            }
        }
    }

    fn wanted(&self, folder: &Path, id: &str) -> bool {
        let shelf = self.shelf();
        shelf.folder.as_deref() == Some(folder) && shelf.index.songs.contains_key(id)
    }

    /// The song whole, in its `.part`. Answers the name it will have and its size.
    #[cfg(not(target_os = "ios"))]
    async fn fetch(&self, folder: &Path, id: &str, part: &Path) -> Result<(String, u64), Stop> {
        let mut answer = self.ask(&format!("/api/stream/{id}")).await?;
        let kind = answer
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let (name, whole) = (format!("{id}.{}", extension(kind)), answer.content_length());
        let mut file = tokio::fs::File::create(part)
            .await
            .map_err(|_| Stop::Disk)?;
        let mut size = 0;
        while let Some(piece) = answer.chunk().await.map_err(|_| Stop::Cut)? {
            if !self.wanted(folder, id) {
                return Err(Stop::Gone);
            }
            file.write_all(&piece).await.map_err(|_| Stop::Disk)?;
            size += piece.len() as u64;
        }
        if size == 0 || whole.is_some_and(|w| w != size) {
            return Err(Stop::Cut);
        }
        // On the disk before it has the name of a whole one.
        file.sync_all().await.map_err(|_| Stop::Disk)?;
        Ok((name, size))
    }

    /// The same, by the phone itself, which goes on while the app sleeps. So it is given the next ones too.
    #[cfg(target_os = "ios")]
    async fn fetch(&self, folder: &Path, id: &str, part: &Path) -> Result<(String, u64), Stop> {
        let server = self.app.state::<Server>();
        for next in self.shelf().coming(40) {
            if let Some(media) = server.media(&format!("/api/stream/{next}")) {
                let part = folder.join(format!("{next}.part"));
                self.fetches.ask(&self.app, &next, &part, media);
            }
        }
        let arrival = loop {
            if let Some(arrival) = self.fetches.take(id) {
                break arrival;
            }
            if !self.wanted(folder, id) {
                self.fetches.forget(&self.app, id);
                return Err(Stop::Gone);
            }
            // Another one came first, or there is no Wi-Fi any more.
            if self.fetches.first().is_some() || self.metered.load(Ordering::Relaxed) {
                return Err(Stop::Gone);
            }
            self.wake.notified().await;
        };
        let size = tokio::fs::metadata(part).await.map_or(0, |m| m.len());
        match status(StatusCode::from_u16(arrival.status).ok()) {
            Ok(()) if size > 0 => Ok((format!("{id}.{}", extension(&arrival.kind)), size)),
            Ok(()) => Err(Stop::Cut),
            Err(why) => Err(why),
        }
    }

    /// A song that the phone brought by itself, or why it could not.
    #[cfg(target_os = "ios")]
    pub fn arrived(&self, arrival: crate::phone::fetch::Arrival) {
        self.fetches.arrived(arrival);
        self.wake.notify_one();
    }

    async fn song(&self, folder: &Path, id: &str) -> Result<(), Stop> {
        let part = folder.join(format!("{id}.part"));
        let (name, size) = match self.fetch(folder, id, &part).await {
            Ok(found) => found,
            Err(why) => {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(why);
            }
        };
        let cover = {
            // Held while it takes its name, so that removing it in between leaves nothing behind.
            let mut shelf = self.shelf();
            if shelf.folder.as_deref() != Some(folder) || !shelf.index.songs.contains_key(id) {
                let _ = std::fs::remove_file(&part);
                return Err(Stop::Gone);
            }
            std::fs::rename(&part, folder.join(&name)).map_err(|_| Stop::Disk)?;
            shelf.files.insert(id.to_owned(), (name, size));
            shelf.tries.remove(id);
            cover_of(&shelf.index.songs[id]).map(str::to_owned)
        };
        if let Some(cover) = cover
            && !folder.join("covers").join(cover_name(&cover)).exists()
        {
            let _ = self.get_cover(folder, &cover).await;
        }
        Ok(())
    }

    async fn get_cover(&self, folder: &Path, id: &str) -> Result<(), Stop> {
        let query = reqwest::Url::parse_with_params("http://x/", [("id", id), ("size", "300")])
            .map_err(|_| Stop::Refused)?;
        let path = format!(
            "/api/library/getCoverArt?{}",
            query.query().unwrap_or_default()
        );
        let bytes = self.ask(&path).await?.bytes().await;
        let bytes = bytes.map_err(|_| Stop::Cut)?;
        tokio::fs::write(folder.join("covers").join(cover_name(id)), bytes)
            .await
            .map_err(|_| Stop::Disk)
    }

    async fn ask(&self, path: &str) -> Result<reqwest::Response, Stop> {
        let server = self.app.state::<Server>();
        let answer = server.whole(path).await.ok_or(Stop::Later)?;
        status(Some(answer.status())).map(|()| answer)
    }
}

fn status(answered: Option<StatusCode>) -> Result<(), Stop> {
    match answered.ok_or(Stop::Later)? {
        s if s.is_success() => Ok(()),
        // Signed out elsewhere, or a server that asks to wait.
        StatusCode::UNAUTHORIZED
        | StatusCode::TOO_MANY_REQUESTS
        | StatusCode::SERVICE_UNAVAILABLE => Err(Stop::Later),
        s if s.is_server_error() => Err(Stop::Cut),
        _ => Err(Stop::Refused),
    }
}

#[tauri::command(async)]
pub fn downloads_state(downloads: State<'_, Downloads>) -> Kept {
    downloads.shelf().told()
}

fn change(downloads: &Downloads, run: impl FnOnce(&mut Shelf)) -> Result<(), String> {
    let mut shelf = downloads.shelf();
    if shelf.folder.is_none() {
        return Err("signedOut".into());
    }
    run(&mut shelf);
    let saved = shelf.save();
    drop(shelf);
    downloads.go_on();
    saved.map_err(|_| "disk".into())
}

/// Keeps a list as it is now. Asking again takes its new songs, lets go of the others and tries the failed ones.
#[tauri::command(async)]
pub fn downloads_keep(downloads: State<'_, Downloads>, chosen: Chosen) -> Result<(), String> {
    change(&downloads, |shelf| shelf.put(chosen))
}

/// A list seen again on the server: only if it is kept and it is not the same.
#[tauri::command(async)]
pub fn downloads_follow(
    downloads: State<'_, Downloads>,
    key: String,
    songs: Vec<Value>,
) -> Result<(), String> {
    let known = {
        let shelf = downloads.shelf();
        let Some(before) = shelf.index.collections.iter().find(|c| c.key() == key) else {
            return Ok(());
        };
        let now = songs.iter().filter_map(|s| s.get("id")?.as_str());
        if now.filter(|id| plain(id)).eq(&before.songs) {
            return Ok(());
        }
        before.clone()
    };
    change(&downloads, |shelf| {
        shelf.put(Chosen {
            kind: known.kind,
            id: known.id,
            title: known.title,
            subtitle: known.subtitle,
            cover_art: known.cover_art,
            songs,
        })
    })
}

#[tauri::command(async)]
pub fn downloads_remove(downloads: State<'_, Downloads>, key: String) -> Result<(), String> {
    change(&downloads, |shelf| {
        shelf.index.collections.retain(|c| c.key() != key);
        shelf.sweep();
    })
}

/// The songs of a list that are here, in its order. Without a key, all of them.
#[tauri::command(async)]
pub fn downloads_songs(downloads: State<'_, Downloads>, key: Option<String>) -> Vec<Value> {
    let shelf = downloads.shelf();
    let mut seen = HashSet::new();
    shelf
        .index
        .collections
        .iter()
        .filter(|c| key.as_ref().is_none_or(|k| *k == c.key()))
        .flat_map(|c| &c.songs)
        .filter(|id| shelf.files.contains_key(*id) && (key.is_some() || seen.insert(*id)))
        .filter_map(|id| shelf.index.songs.get(id).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(id: &str, songs: &[&str]) -> Chosen {
        let songs = songs
            .iter()
            .map(|s| serde_json::json!({"id": s, "title": s, "coverArt": format!("mf-{s}")}));
        Chosen {
            kind: "playlist".into(),
            id: id.into(),
            title: id.into(),
            subtitle: String::new(),
            cover_art: None,
            songs: songs.collect(),
        }
    }

    fn folder(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("requiem-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn a_song_stays_while_some_list_has_it() {
        let folder = folder("shared");
        let mut shelf = Shelf::open(Some(folder.clone()));
        shelf.put(chosen("a", &["one", "two"]));
        shelf.put(chosen("b", &["two", "../three"]));
        shelf.save().unwrap();
        for id in ["one", "two"] {
            std::fs::write(folder.join(format!("{id}.flac")), b"x").unwrap();
        }
        std::fs::write(folder.join("two.part"), b"x").unwrap();
        std::fs::write(folder.join("covers/mf-one"), b"x").unwrap();

        // Opened again: whole songs are found, and what was half done is thrown away.
        let mut shelf = Shelf::open(Some(folder.clone()));
        assert_eq!(shelf.files.len(), 2);
        assert!(shelf.pending().is_none() && !folder.join("two.part").exists());
        shelf.index.collections.retain(|c| c.id != "a");
        shelf.sweep();
        assert!(!folder.join("one.flac").exists() && !folder.join("covers/mf-one").exists());
        assert!(folder.join("two.flac").exists());
        let told = shelf.told();
        assert_eq!((told.rows[0].done, told.rows[0].total), (1, 1));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_failed_song_does_not_stop_the_others_until_it_is_asked_again() {
        let mut shelf = Shelf::default();
        shelf.put(chosen("a", &["one", "two"]));
        shelf.tries.insert("one".into(), TRIES);
        assert_eq!(shelf.pending().unwrap(), "two");
        assert_eq!(shelf.told().rows[0].failed, 1);
        shelf.put(chosen("a", &["one", "two"]));
        assert_eq!(shelf.pending().unwrap(), "one");
    }

    #[test]
    fn an_index_that_cannot_be_read_deletes_nothing() {
        let folder = folder("damaged");
        std::fs::create_dir_all(&folder).unwrap();
        let mut shelf = Shelf::open(Some(folder.clone()));
        shelf.put(chosen("a", &["one"]));
        shelf.save().unwrap();
        std::fs::write(folder.join("one.flac"), b"x").unwrap();

        // One damaged: the other says the same.
        std::fs::write(folder.join(INDEX[0]), b"{").unwrap();
        let shelf = Shelf::open(Some(folder.clone()));
        assert_eq!((shelf.told().rows.len(), shelf.files.len()), (1, 1));

        // Both: the song stays, also when something else is kept and the app opens again.
        for name in INDEX {
            std::fs::write(folder.join(name), b"{").unwrap();
        }
        let mut shelf = Shelf::open(Some(folder.clone()));
        shelf.put(chosen("b", &["two"]));
        shelf.save().unwrap();
        let mut shelf = Shelf::open(Some(folder.clone()));
        assert!(folder.join("one.flac").exists());

        // Kept again, it is used without downloading it.
        shelf.put(chosen("a", &["one"]));
        shelf.save().unwrap();
        assert_eq!(Shelf::open(Some(folder.clone())).files.len(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
