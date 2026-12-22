//! The server's copies of external songs (#84): a few in memory, more on disk where the
//! administrator allows it.
//!
//! - **One record.** A song is in memory or on disk, never in both, and counts once. Each account
//!   has its own copies, read only with a session of that account and the source's permission.
//! - **Shares.** Each side has a total and a share per account. An account may use more than its
//!   share while there is room; those songs are the first to go when somebody else needs theirs.
//! - **Room is taken before the first byte**, for the whole song, so two fetches at once never
//!   pass the limit. A song someone is listening to is never evicted.
//! - **Complete or nothing.** On disk a song has its final name only once all of it is written and
//!   synced. What a stopped server left half-way is removed at start.
//! - **A copy that cannot be made is not an error.** Without disk the song goes to memory; without
//!   room there it is relayed. When a write fails half-way, the open responses go on from the
//!   provider at the byte they had reached.
//! - **What Navidrome serves is not copied here.** Its songs are already on this server; only their
//!   data-saving versions are kept, with a budget of their own (`low.rs`).

use super::external::{RelayError, relay_ranged};
use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime};
use tokio::sync::watch;

const MIB: u64 = 1024 * 1024;
const READ: u64 = 64 * 1024;
/// A song in memory nobody has asked for in this long goes.
pub(super) const IDLE: Duration = Duration::from_secs(20 * 60);
/// A failed provider range is asked for again from the first missing byte, a bounded number of
/// times, before the song is given up; a refused location (4xx) is not retried.
const FILL_ATTEMPTS: usize = 3;
const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(500), Duration::from_millis(1500)];
const PART: &str = ".part-";
/// The audio types kept on disk, by the extension that names them there.
const TYPES: [(&str, &str); 10] = [
    ("m4a", "audio/mp4"),
    ("mp3", "audio/mpeg"),
    ("aac", "audio/aac"),
    ("flac", "audio/flac"),
    ("flac", "audio/x-flac"),
    ("wav", "audio/wav"),
    ("wav", "audio/x-wav"),
    ("ogg", "audio/ogg"),
    ("oga", "application/ogg"),
    ("webm", "audio/webm"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Limits {
    /// Bytes for every account together; 0 turns this side off.
    pub total: u64,
    /// Bytes an account may count on.
    pub share: u64,
    /// The largest song.
    pub single: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct CacheConfig {
    pub memory: Limits,
    pub disk: Limits,
    /// `MUSIC_CACHE_DIR`; `cache` in the data directory when empty.
    pub dir: PathBuf,
    pub max_age: Duration,
    pub min_free: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self::with(32 * MIB, 8 * MIB, 2048 * MIB, 512 * MIB)
    }
}

impl CacheConfig {
    fn with(memory: u64, memory_share: u64, disk: u64, disk_share: u64) -> Self {
        let (memory_share, disk_share) = (memory_share.min(memory), disk_share.min(disk));
        Self {
            memory: Limits {
                total: memory,
                share: memory_share,
                // One long song never takes the memory everybody shares.
                single: memory_share.max(memory / 2),
            },
            disk: Limits {
                total: disk,
                share: disk_share,
                single: disk_share,
            },
            dir: PathBuf::new(),
            max_age: Duration::from_secs(7 * 86400),
            min_free: 2048 * MIB,
        }
    }

    /// `MUSIC_STREAM_BUFFER_*` for memory and `MUSIC_CACHE_*` for disk, in bytes and seconds. The
    /// names of 0.X keep their meaning.
    pub(crate) fn from_env() -> std::io::Result<Self> {
        let number = |key: &str, default: u64| match std::env::var(key) {
            Ok(text) => text
                .parse::<u64>()
                .map_err(|_| std::io::Error::other(format!("invalid {key}"))),
            Err(_) => Ok(default),
        };
        let mut cfg = Self::with(
            number("MUSIC_STREAM_BUFFER_MAX_BYTES", 32 * MIB)?,
            number("MUSIC_STREAM_BUFFER_ACCOUNT_BYTES", 8 * MIB)?,
            number("MUSIC_CACHE_MAX_BYTES", 2048 * MIB)?,
            number("MUSIC_CACHE_ACCOUNT_BYTES", 512 * MIB)?,
        );
        cfg.max_age = Duration::from_secs(number("MUSIC_CACHE_TTL_SECONDS", 7 * 86400)?);
        cfg.min_free = number("MUSIC_CACHE_MIN_FREE_BYTES", 2048 * MIB)?;
        if let Some(dir) = std::env::var_os("MUSIC_CACHE_DIR").filter(|d| !d.is_empty()) {
            cfg.dir = dir.into();
        }
        Ok(cfg)
    }

    /// The folder of the external songs. A folder set by hand must be apart from the library and
    /// from what the web serves.
    pub(crate) fn placed(
        &self,
        data: &Path,
        music: &Path,
        web: &Path,
    ) -> std::io::Result<CacheConfig> {
        let mut cfg = self.clone();
        if cfg.dir.as_os_str().is_empty() {
            cfg.dir = data.join("cache").join("audio");
            return Ok(cfg);
        }
        std::fs::create_dir_all(&cfg.dir)?;
        let dir = cfg.dir.canonicalize()?;
        for other in [music, web] {
            if let Ok(other) = other.canonicalize()
                && (dir.starts_with(&other) || other.starts_with(&dir))
            {
                return Err(std::io::Error::other(
                    "MUSIC_CACHE_DIR must be apart from the library and the web files",
                ));
            }
        }
        cfg.dir = dir.join("audio");
        Ok(cfg)
    }
}

/// Whose copy of what. Names nothing: digests only, on disk too.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    owner: String,
    item: String,
}

fn digest(parts: &[&str], len: usize) -> String {
    let text = parts.join("\0");
    Sha256::digest(text.as_bytes())[..len]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn owner(uid: &str) -> String {
    digest(&["account", uid], 8)
}

impl Key {
    /// `address`: of an authorised source, so a new address is another song.
    pub(crate) fn new(uid: &str, source: &str, id: &str, address: &str) -> Self {
        Self {
            owner: owner(uid),
            item: digest(&[source, id, address], 12),
        }
    }
}

/// Where a whole song is fetched from.
#[derive(Clone)]
pub(super) struct Fill {
    pub clients: crate::http::Clients,
    pub url: reqwest::Url,
    pub headers: Vec<(String, String)>,
    pub total: u64,
    pub content_type: String,
}

impl Fill {
    fn from(
        &self,
        start: u64,
        end: u64,
    ) -> impl Stream<Item = Result<Bytes, RelayError>> + Send + Unpin + 'static {
        relay_ranged(
            self.clients.clone(),
            self.url.clone(),
            self.headers.clone(),
            start,
            end,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Failure {
    /// The provider stopped answering.
    Source,
    /// This copy cannot go on (the disk, or it was removed); the provider still can.
    Copy,
}

#[derive(Clone, Copy, Debug, Default)]
struct Progress {
    len: u64,
    failed: Option<Failure>,
}

enum Place {
    /// A mapping of its own, given back to the system as soon as the song goes. As a `Vec`, the
    /// allocator kept most of it: 60 MB after emptying 32 (tools/lab/audio_cache_lab.py).
    Memory(Mutex<memmap2::MmapMut>),
    Disk {
        file: Arc<File>,
        part: PathBuf,
    },
}

/// A song in memory or in a file, whole or still arriving.
pub(crate) struct Song {
    total: u64,
    content_type: String,
    place: Place,
    progress: watch::Sender<Progress>,
    touched: Mutex<SystemTime>,
    readers: AtomicUsize,
    /// None for a song an earlier run kept.
    source: Option<Fill>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(std::io::Error::other)?
}

impl Song {
    pub(super) fn total(&self) -> u64 {
        self.total
    }
    pub(super) fn content_type(&self) -> &str {
        &self.content_type
    }
    pub(super) fn on_disk(&self) -> bool {
        matches!(self.place, Place::Disk { .. })
    }
    pub(super) fn complete(&self) -> bool {
        self.progress.borrow().len >= self.total
    }
    pub(super) fn listened(&self) -> bool {
        self.readers.load(Ordering::SeqCst) > 0
    }
    fn touch(&self) {
        *self.touched.lock().unwrap() = SystemTime::now();
    }
    /// Until all of it arrived, or it will not.
    pub(super) async fn settled(&self) {
        let _ = self
            .progress
            .subscribe()
            .wait_for(|p| p.len >= self.total || p.failed.is_some())
            .await;
    }

    async fn store(&self, block: Bytes) -> std::io::Result<()> {
        let at = self.progress.borrow().len;
        let len = at + block.len() as u64;
        match &self.place {
            Place::Memory(data) => {
                data.lock().unwrap()[at as usize..len as usize].copy_from_slice(&block);
            }
            Place::Disk { file, .. } => {
                let file = file.clone();
                blocking(move || file.write_all_at(&block, at)).await?;
            }
        }
        self.progress.send_modify(|p| p.len = len);
        Ok(())
    }

    async fn load(&self, start: u64, stop: u64) -> std::io::Result<Bytes> {
        match &self.place {
            Place::Memory(data) => Ok(Bytes::copy_from_slice(
                &data.lock().unwrap()[start as usize..stop as usize],
            )),
            Place::Disk { file, .. } => {
                let file = file.clone();
                blocking(move || {
                    let mut block = vec![0; (stop - start) as usize];
                    file.read_exact_at(&mut block, start)?;
                    Ok(block.into())
                })
                .await
            }
        }
    }

    /// Bytes `start..=end`, each block as soon as it has arrived. When the copy cannot go on, the
    /// rest comes from the provider.
    pub(super) fn read(
        self: &Arc<Self>,
        start: u64,
        end: u64,
    ) -> impl Stream<Item = std::io::Result<Bytes>> + Send + Unpin + 'static {
        struct Reading(Arc<Song>);
        impl Drop for Reading {
            fn drop(&mut self) {
                self.0.readers.fetch_sub(1, Ordering::SeqCst);
                self.0.touch();
            }
        }
        type Rest = std::pin::Pin<Box<dyn Stream<Item = Result<Bytes, RelayError>> + Send>>;
        self.readers.fetch_add(1, Ordering::SeqCst);
        let state = (
            Reading(self.clone()),
            self.progress.subscribe(),
            start,
            None::<Rest>,
        );
        Box::pin(futures_util::stream::unfold(
            state,
            move |(reading, mut progress, at, mut rest)| async move {
                let failed = |why: &'static str| Err(std::io::Error::other(why));
                if let Some(relay) = &mut rest {
                    let block = relay.next().await?;
                    let block = block.or_else(|_| failed("audio source failed"));
                    return Some((block, (reading, progress, at, rest)));
                }
                if at > end {
                    return None;
                }
                let song = reading.0.clone();
                song.touch();
                let now = progress
                    .wait_for(|p| p.len > at || p.failed.is_some())
                    .await
                    .map(|p| *p)
                    .unwrap_or_default();
                let lost = if now.len > at {
                    let stop = (end + 1).min(now.len).min(at + READ);
                    match song.load(at, stop).await {
                        Ok(block) => return Some((Ok(block), (reading, progress, stop, None))),
                        Err(_) => Failure::Copy,
                    }
                } else {
                    now.failed.unwrap_or(Failure::Copy)
                };
                let (Failure::Copy, Some(source)) = (lost, &song.source) else {
                    let block = failed("buffered audio source failed");
                    return Some((block, (reading, progress, end + 1, None)));
                };
                let mut relay: Rest = Box::pin(source.from(at, end));
                let block = relay.next().await?;
                let block = block.or_else(|_| failed("audio source failed"));
                Some((block, (reading, progress, at, Some(relay))))
            },
        ))
    }
}

enum Held {
    /// In memory, or still arriving.
    Here(Arc<Song>),
    /// Whole on disk; the open song while somebody has it.
    File { path: PathBuf, open: Weak<Song> },
}

struct Entry {
    size: u64,
    used: SystemTime,
    held: Held,
}

impl Entry {
    fn on_disk(&self) -> bool {
        match &self.held {
            Held::Here(song) => song.on_disk(),
            Held::File { .. } => true,
        }
    }
    fn busy(&self) -> bool {
        match &self.held {
            Held::Here(song) => song.listened(),
            Held::File { open, .. } => open.strong_count() > 0,
        }
    }
    fn used(&self) -> SystemTime {
        match &self.held {
            Held::Here(song) => *song.touched.lock().unwrap(),
            Held::File { .. } => self.used,
        }
    }
    /// Bytes this song will still write to the disk.
    fn pending(&self) -> u64 {
        match &self.held {
            Held::Here(song) if song.on_disk() => song.total - song.progress.borrow().len,
            _ => 0,
        }
    }
    /// Stops what is arriving and tells who was reading it. Returns the file to remove.
    fn discard(self) -> Option<PathBuf> {
        match self.held {
            Held::Here(song) => {
                // One that has arrived is let finish: it finds it is not wanted and cleans up.
                if !song.complete() {
                    if let Some(task) = song.task.lock().unwrap().take() {
                        task.abort();
                    }
                    song.progress
                        .send_modify(|p| p.failed = Some(Failure::Copy));
                }
                match &song.place {
                    Place::Memory(_) => None,
                    Place::Disk { part, .. } => Some(part.clone()),
                }
            }
            Held::File { path, .. } => Some(path),
        }
    }
}

type Songs = HashMap<Key, Entry>;

/// Which songs of one side leave so `size` more bytes of `owner` fit; None when they cannot.
/// Within its share, an account takes back what others borrowed, the oldest first, and only then
/// the oldest of all. Beyond it, it only replaces its own.
fn room(songs: &Songs, disk: bool, limits: Limits, owner: &str, size: u64) -> Option<Vec<Key>> {
    if size == 0 || size > limits.single {
        return None;
    }
    let mut each: HashMap<&str, u64> = HashMap::new();
    let mut idle = Vec::new();
    for (key, entry) in songs.iter().filter(|(_, e)| e.on_disk() == disk) {
        *each.entry(&key.owner).or_default() += entry.size;
        if !entry.busy() {
            idle.push((entry.used(), key, entry.size));
        }
    }
    idle.sort_by(|a, b| (a.0, &a.1.item).cmp(&(b.0, &b.1.item)));
    let mut leaving = Vec::new();
    while each.values().sum::<u64>() + size > limits.total {
        let mine = each.get(owner).copied().unwrap_or(0);
        let at = if mine + size > limits.share {
            idle.iter().position(|(_, k, _)| k.owner == owner)
        } else {
            idle.iter()
                .position(|(_, k, _)| each[k.owner.as_str()] > limits.share)
                .or((!idle.is_empty()).then_some(0))
        }?;
        let (_, key, bytes) = idle.remove(at);
        *each.get_mut(key.owner.as_str()).unwrap() -= bytes;
        leaving.push(key.clone());
    }
    Some(leaving)
}

#[derive(Default)]
struct Counters {
    memory_hits: AtomicU64,
    disk_hits: AtomicU64,
    misses: AtomicU64,
    relayed: AtomicU64,
    evicted: AtomicU64,
    disk_errors: AtomicU64,
}

fn count(counter: &AtomicU64, n: usize) {
    counter.fetch_add(n as u64, Ordering::Relaxed);
}

pub(crate) struct AudioCache {
    config: CacheConfig,
    songs: Mutex<Songs>,
    counters: Counters,
    /// Tests only: writing to disk fails from this byte on.
    #[cfg(test)]
    breaks_at: AtomicU64,
}

fn extension(content_type: &str) -> Option<&'static str> {
    let plain = content_type.split(';').next()?.trim().to_ascii_lowercase();
    TYPES.iter().find(|(_, t)| *t == plain).map(|(ext, _)| *ext)
}

/// `item-size.ext` of a kept song.
fn parse_name(name: &str) -> Option<(&str, u64, &'static str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let (item, size) = stem.split_once('-')?;
    let hex = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let content_type = TYPES.iter().find(|(e, _)| *e == ext)?.1;
    (item.len() == 24 && hex(item)).then_some((item, size.parse().ok()?, content_type))
}

fn remove_files(paths: Vec<PathBuf>) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

impl AudioCache {
    /// With what earlier runs left on disk. A folder that cannot be used turns the disk off.
    pub(crate) fn open(mut config: CacheConfig) -> Arc<Self> {
        if config.max_age.is_zero() {
            config.disk.total = 0;
        }
        let mut songs = Songs::new();
        if let Err(e) = scan(&config, &mut songs) {
            eprintln!(
                "WARNING: requiem.cache: the folder cannot be used, songs are kept in memory only ({})",
                e.kind()
            );
            config.disk.total = 0;
            songs.clear();
        }
        let cache = Arc::new(Self {
            config,
            songs: Mutex::new(songs),
            counters: Counters::default(),
            #[cfg(test)]
            breaks_at: AtomicU64::new(u64::MAX),
        });
        cache.sweep(SystemTime::now());
        cache
    }

    /// The account's copy, unless its time passed. `disk`: whether copies on disk are allowed now;
    /// one kept under a permission withdrawn since is removed.
    pub(crate) fn get(&self, key: &Key, disk: bool) -> Option<Arc<Song>> {
        let song = self.find(key, disk);
        match &song {
            Some(s) if s.on_disk() => count(&self.counters.disk_hits, 1),
            Some(_) => count(&self.counters.memory_hits, 1),
            None => count(&self.counters.misses, 1),
        }
        song
    }

    /// As `get`, without counting it as a use.
    pub(super) fn find(&self, key: &Key, disk: bool) -> Option<Arc<Song>> {
        let now = SystemTime::now();
        let mut songs = self.songs.lock().unwrap();
        let entry = songs.get_mut(key)?;
        let song = if (entry.on_disk() && !disk) || self.expired(entry, now) {
            None
        } else {
            match &mut entry.held {
                Held::Here(song) => {
                    song.touch();
                    Some(song.clone())
                }
                Held::File { path, open } => {
                    let song = open.upgrade().or_else(|| reopen(path, entry.size));
                    if let Some(song) = &song {
                        *open = Arc::downgrade(song);
                        entry.used = now;
                        if let Place::Disk { file, .. } = &song.place {
                            let _ = file.set_modified(now);
                        }
                    }
                    song
                }
            }
        };
        if song.is_none() {
            let gone = songs.remove(key).and_then(Entry::discard);
            drop(songs);
            remove_files(gone.into_iter().collect());
        }
        song
    }

    fn expired(&self, entry: &Entry, now: SystemTime) -> bool {
        let limit = match entry.held {
            Held::Here(_) => IDLE,
            Held::File { .. } => self.config.max_age,
        };
        !entry.busy()
            && now
                .duration_since(entry.used())
                .is_ok_and(|unused| unused > limit)
    }

    /// Starts keeping the whole song for this account; None when it does not fit anywhere.
    pub(super) async fn start(
        self: &Arc<Self>,
        key: Key,
        disk: bool,
        source: Fill,
    ) -> Option<Arc<Song>> {
        let cache = self.clone();
        let kept = tokio::task::spawn_blocking(move || {
            // Somebody else may have asked for it since.
            if let Some(song) = cache.find(&key, disk) {
                return Some(song);
            }
            let on_disk = disk.then(|| cache.reserve_disk(&key, &source)).flatten();
            on_disk.or_else(|| cache.reserve_memory(&key, &source))
        })
        .await
        .ok()
        .flatten();
        if kept.is_none() {
            count(&self.counters.relayed, 1);
        }
        kept
    }

    fn reserve_disk(self: &Arc<Self>, key: &Key, source: &Fill) -> Option<Arc<Song>> {
        let ext = extension(&source.content_type)?;
        if source.total > self.config.disk.single {
            return None;
        }
        let folder = self.config.dir.join(&key.owner);
        let part = folder.join(format!("{PART}{}", super::guard::playback_id()));
        let file = private_dir(&folder).and_then(|()| {
            File::options()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&part)
        });
        let file = match file {
            Ok(file) => file,
            Err(e) => {
                self.disk_failed(&e);
                return None;
            }
        };
        let place = Place::Disk {
            file: Arc::new(file),
            part: part.clone(),
        };
        let name = folder.join(format!("{}-{}.{ext}", key.item, source.total));
        let song = self.reserve(key, source, place, Some(name));
        if song.is_none() {
            let _ = std::fs::remove_file(&part);
        }
        song
    }

    fn reserve_memory(self: &Arc<Self>, key: &Key, source: &Fill) -> Option<Arc<Song>> {
        if source.total > self.config.memory.single {
            return None;
        }
        let data = memmap2::MmapMut::map_anon(source.total.try_into().ok()?).ok()?;
        self.reserve(key, source, Place::Memory(Mutex::new(data)), None)
    }

    /// Takes the room for the whole song and starts fetching it.
    fn reserve(
        self: &Arc<Self>,
        key: &Key,
        source: &Fill,
        place: Place,
        name: Option<PathBuf>,
    ) -> Option<Arc<Song>> {
        let disk = matches!(place, Place::Disk { .. });
        let limits = if disk {
            self.config.disk
        } else {
            self.config.memory
        };
        let mut gone = Vec::new();
        let song = {
            let mut songs = self.songs.lock().unwrap();
            if let Some(entry) = songs.get(key) {
                // Two at the same moment: the second one reads the first one's copy.
                if let Place::Disk { part, .. } = &place {
                    let _ = std::fs::remove_file(part);
                }
                return match &entry.held {
                    Held::Here(song) => Some(song.clone()),
                    Held::File { .. } => None,
                };
            }
            let mut leaving = room(&songs, disk, limits, &key.owner, source.total)?;
            if disk {
                leaving.extend(self.free_disk(&songs, &leaving, source.total)?);
            }
            count(&self.counters.evicted, leaving.len());
            for key in leaving {
                gone.extend(songs.remove(&key).and_then(Entry::discard));
            }
            let song = Arc::new(Song {
                total: source.total,
                content_type: source.content_type.clone(),
                place,
                progress: watch::channel(Progress::default()).0,
                touched: Mutex::new(SystemTime::now()),
                readers: AtomicUsize::new(0),
                source: Some(source.clone()),
                task: Mutex::new(None),
            });
            let entry = Entry {
                size: source.total,
                used: SystemTime::now(),
                held: Held::Here(song.clone()),
            };
            songs.insert(key.clone(), entry);
            let task = tokio::spawn(self.clone().fill(key.clone(), song.clone(), name));
            *song.task.lock().unwrap() = Some(task.abort_handle());
            song
        };
        remove_files(gone);
        Some(song)
    }

    /// Songs that leave, besides `leaving`, so the disk keeps its reserve; None when it cannot.
    fn free_disk(&self, songs: &Songs, leaving: &[Key], size: u64) -> Option<Vec<Key>> {
        let Some(mut free) = super::low::free_bytes(&self.config.dir) else {
            return Some(Vec::new());
        };
        free += leaving.iter().map(|k| songs[k].size).sum::<u64>();
        let needed = size
            .saturating_add(songs.values().map(Entry::pending).sum())
            .saturating_add(self.config.min_free);
        let mut files: Vec<_> = songs
            .iter()
            .filter(|(k, e)| {
                matches!(e.held, Held::File { .. }) && !e.busy() && !leaving.contains(k)
            })
            .collect();
        files.sort_by_key(|(_, e)| e.used);
        let mut more = Vec::new();
        for (key, entry) in files {
            if free >= needed {
                break;
            }
            free += entry.size;
            more.push(key.clone());
        }
        (free >= needed).then_some(more)
    }

    fn disk_failed(&self, e: &std::io::Error) {
        count(&self.counters.disk_errors, 1);
        eprintln!("WARNING: requiem.cache: writing failed ({})", e.kind());
    }

    async fn fill(self: Arc<Self>, key: Key, song: Arc<Song>, name: Option<PathBuf>) {
        let failure = self.fetch(&song).await;
        let whole = match (failure, &song.place, name) {
            (None, Place::Disk { file, part }, Some(name)) => {
                let (file, part, to) = (file.clone(), part.clone(), name.clone());
                let kept = blocking(move || {
                    file.sync_all()?;
                    std::fs::rename(part, to)
                });
                match kept.await {
                    Ok(()) => Some(name),
                    Err(e) => {
                        // Whoever is listening has it all; it is only not kept.
                        self.disk_failed(&e);
                        None
                    }
                }
            }
            (None, ..) => return,
            _ => None,
        };
        let mut gone = None;
        {
            let mut songs = self.songs.lock().unwrap();
            let mine = songs
                .get_mut(&key)
                .filter(|e| matches!(&e.held, Held::Here(kept) if Arc::ptr_eq(kept, &song)));
            match (mine, whole) {
                (Some(entry), Some(path)) => {
                    entry.used = SystemTime::now();
                    entry.held = Held::File {
                        path,
                        open: Arc::downgrade(&song),
                    };
                }
                (Some(_), None) => {
                    gone = songs.remove(&key).and_then(Entry::discard);
                }
                // Removed meanwhile.
                (None, path) => gone = path,
            }
        }
        if let Some(failure) = failure {
            song.progress.send_modify(|p| p.failed = Some(failure));
        }
        if let Some(path) = gone {
            let _ = blocking(move || std::fs::remove_file(path)).await;
        }
    }

    async fn fetch(&self, song: &Song) -> Option<Failure> {
        let source = song.source.as_ref().expect("a song being fetched");
        for attempt in 0..FILL_ATTEMPTS {
            let from = song.progress.borrow().len;
            let mut relay = source.from(from, song.total - 1);
            let mut failure = None;
            while let Some(block) = relay.next().await {
                match block {
                    Ok(block) => {
                        #[cfg(test)]
                        if song.on_disk()
                            && song.progress.borrow().len >= self.breaks_at.load(Ordering::SeqCst)
                        {
                            self.disk_failed(&std::io::ErrorKind::StorageFull.into());
                            return Some(Failure::Copy);
                        }
                        if let Err(e) = song.store(block).await {
                            self.disk_failed(&e);
                            return Some(Failure::Copy);
                        }
                    }
                    Err(e) => {
                        failure = Some(e);
                        break;
                    }
                }
            }
            match failure {
                Some(e) if e.retryable() && attempt + 1 < FILL_ATTEMPTS => {
                    tokio::time::sleep(RETRY_DELAYS[attempt.min(RETRY_DELAYS.len() - 1)]).await;
                }
                _ => break,
            }
        }
        (!song.complete()).then_some(Failure::Source)
    }

    fn take(&self, mut leaves: impl FnMut(&Key, &Entry) -> bool) -> (usize, u64) {
        let mut songs = self.songs.lock().unwrap();
        let keys: Vec<Key> = songs
            .iter()
            .filter(|(k, e)| leaves(k, e))
            .map(|(k, _)| k.clone())
            .collect();
        let (mut gone, mut bytes) = (Vec::new(), 0);
        for key in &keys {
            let entry = songs.remove(key).unwrap();
            bytes += entry.size;
            gone.extend(entry.discard());
        }
        drop(songs);
        remove_files(gone);
        (keys.len(), bytes)
    }

    /// The account has no session left: its songs in memory and what was arriving go. Whole songs
    /// on disk stay for its next session.
    pub(crate) fn forget(&self, uid: &str) {
        let owner = owner(uid);
        self.take(|k, e| k.owner == owner && matches!(e.held, Held::Here(_)));
    }

    /// The account was disabled: nothing of it stays.
    pub(crate) fn purge(&self, uid: &str) {
        let owner = owner(uid);
        self.take(|k, _| k.owner == owner);
    }

    /// The source lost its permission to be kept.
    pub(super) fn withdraw(&self, key: &Key) {
        self.take(|k, _| k == key);
    }

    /// One song nobody is listening to and that has not arrived.
    pub(super) fn give_up(&self, key: &Key) {
        self.take(|k, e| {
            k == key && matches!(&e.held, Held::Here(s) if !s.complete() && !s.listened())
        });
    }

    /// Songs past their time, and what no longer fits.
    pub(crate) fn sweep(&self, now: SystemTime) -> usize {
        let (mut gone, _) = self.take(|_, e| self.expired(e, now));
        // A smaller limit than last time, or a disk others filled.
        let over: Vec<Key> = {
            let songs = self.songs.lock().unwrap();
            let mut used: u64 = songs.values().filter(|e| e.on_disk()).map(|e| e.size).sum();
            let mut files: Vec<_> = songs
                .iter()
                .filter(|(_, e)| matches!(e.held, Held::File { .. }) && !e.busy())
                .collect();
            files.sort_by_key(|(_, e)| e.used);
            let mut over: Vec<Key> = Vec::new();
            for (key, entry) in files {
                if used <= self.config.disk.total {
                    break;
                }
                used -= entry.size;
                over.push(key.clone());
            }
            match self.free_disk(&songs, &over, 0) {
                Some(more) => over.extend(more),
                // Not even without any copy: they are not worth the space.
                None => over = songs.keys().cloned().collect(),
            }
            over
        };
        gone += self
            .take(|k, e| over.contains(k) && matches!(e.held, Held::File { .. }) && !e.busy())
            .0;
        gone
    }

    /// Everything nobody is using, at the administrator's request.
    pub(crate) fn clear(&self) -> (usize, u64) {
        self.take(|_, e| !e.busy())
    }

    /// Occupation and use, without naming songs, addresses or people.
    pub(crate) fn status(&self) -> Value {
        let songs = self.songs.lock().unwrap();
        let side = |disk: bool| {
            let mine: Vec<_> = songs.iter().filter(|(_, e)| e.on_disk() == disk).collect();
            let accounts: std::collections::HashSet<_> =
                mine.iter().map(|(k, _)| &k.owner).collect();
            let limits = if disk {
                self.config.disk
            } else {
                self.config.memory
            };
            json!({
                "limitBytes": limits.total,
                "accountBytes": limits.share,
                "usedBytes": mine.iter().map(|(_, e)| e.size).sum::<u64>(),
                "songs": mine.len(),
                "inUse": mine.iter().filter(|(_, e)| e.busy()).count(),
                "accounts": accounts.len(),
            })
        };
        let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let (memory, mut disk) = (side(false), side(true));
        disk["unusedSeconds"] = json!(self.config.max_age.as_secs());
        disk["reserveBytes"] = json!(self.config.min_free);
        disk["freeBytes"] = json!(super::low::free_bytes(&self.config.dir));
        json!({
            "memory": memory,
            "disk": disk,
            "hits": {"memory": n(&self.counters.memory_hits), "disk": n(&self.counters.disk_hits)},
            "misses": n(&self.counters.misses),
            "relayed": n(&self.counters.relayed),
            "evicted": n(&self.counters.evicted),
            "diskErrors": n(&self.counters.disk_errors),
        })
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)
}

fn reopen(path: &Path, size: u64) -> Option<Arc<Song>> {
    let (_, _, content_type) = parse_name(path.file_name()?.to_str()?)?;
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.len() == size).then(|| {
        Arc::new(Song {
            total: size,
            content_type: content_type.into(),
            place: Place::Disk {
                file: Arc::new(file),
                part: PathBuf::new(),
            },
            progress: watch::channel(Progress {
                len: size,
                failed: None,
            })
            .0,
            touched: Mutex::new(SystemTime::now()),
            readers: AtomicUsize::new(0),
            source: None,
            task: Mutex::new(None),
        })
    })
}

/// The songs on disk. Half-written ones and files of another size are removed; files this cache
/// did not name are left alone.
fn scan(config: &CacheConfig, songs: &mut Songs) -> std::io::Result<()> {
    if config.disk.total > 0 {
        private_dir(&config.dir)?;
    }
    let folders = match std::fs::read_dir(&config.dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    for folder in folders {
        let folder = folder?;
        let owner = folder.file_name().to_string_lossy().into_owned();
        if owner.len() != 16 || !folder.file_type()?.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(folder.path())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            let meta = file.metadata()?;
            if name.starts_with(PART) {
                std::fs::remove_file(file.path())?;
                continue;
            }
            let Some((item, size, _)) = parse_name(&name) else {
                continue;
            };
            let key = Key {
                owner: owner.clone(),
                item: item.into(),
            };
            if !meta.is_file() || meta.len() != size || songs.contains_key(&key) {
                std::fs::remove_file(file.path())?;
                continue;
            }
            let entry = Entry {
                size,
                used: meta.modified()?,
                held: Held::File {
                    path: file.path(),
                    open: Weak::new(),
                },
            };
            songs.insert(key, entry);
        }
        // Only when empty.
        let _ = std::fs::remove_dir(folder.path());
    }
    Ok(())
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
