//! The data-saving copy of a song: Opus at 64 kbit/s in MP4, without the embedded cover, made with
//! ffmpeg when the app first asks for it and kept on disk for a while (0.X
//! `services/low_quality.py`; its measures are written there).
//!
//! - A copy is only sent complete: sent while being made its length is unknown, and the player
//!   then shows no duration and cannot seek.
//! - The output is repeatable byte for byte (bitexact, no tags), so a copy made again is the same
//!   file the phone may already keep a piece of. A different encoding must be a new variant name.
//! - Copies go after four days without use, or when they pass 500 MB, and never take the disk
//!   below 2 GB free.
//! - One build per song at a time. A build goes on when the request that started it goes away.
//!   Songs someone waits for have two slots of their own; copies made ahead share one, at a lower
//!   priority.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::sync::{Semaphore, watch};

pub(crate) const LOW_KBPS: u64 = 64;
const VERSION: &str = "m1";
const SUFFIX: &str = ".m4a";
pub(crate) const CONTENT_TYPE: &str = "audio/mp4";
const MAX_SOURCE_BYTES: u64 = 300 * 1024 * 1024;
const TRANSCODE: Duration = Duration::from_secs(60);
/// Pieces of a build cut short (a restart) go after ten minutes.
const PIECES_AGE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug)]
pub(crate) struct LowConfig {
    pub dir: PathBuf,
    pub max_bytes: u64,
    pub max_age: Duration,
    pub min_free: u64,
}

impl Default for LowConfig {
    fn default() -> Self {
        Self {
            dir: PathBuf::new(),
            max_bytes: 500 * 1024 * 1024,
            max_age: Duration::from_secs(4 * 86400),
            min_free: 2048 * 1024 * 1024,
        }
    }
}

impl LowConfig {
    /// REQUIEM_LOW_DIR, REQUIEM_LOW_MAX_MB, REQUIEM_LOW_MAX_DAYS and REQUIEM_LOW_MIN_FREE_MB, as
    /// in 0.X.
    pub(crate) fn from_env() -> std::io::Result<Self> {
        let mut cfg = Self::default();
        let invalid = |key: &str| std::io::Error::other(format!("invalid {key}"));
        let number = |key: &str| -> std::io::Result<Option<f64>> {
            match std::env::var(key) {
                Ok(text) => text
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .map(Some)
                    .ok_or_else(|| invalid(key)),
                Err(_) => Ok(None),
            }
        };
        if let Some(dir) = std::env::var_os("REQUIEM_LOW_DIR") {
            cfg.dir = dir.into();
        }
        if let Some(mb) = number("REQUIEM_LOW_MAX_MB")? {
            cfg.max_bytes = (mb * 1048576.0) as u64;
        }
        if let Some(days) = number("REQUIEM_LOW_MAX_DAYS")? {
            cfg.max_age = Duration::from_secs_f64(days * 86400.0);
        }
        if let Some(mb) = number("REQUIEM_LOW_MIN_FREE_MB")? {
            cfg.min_free = (mb * 1048576.0) as u64;
        }
        Ok(cfg)
    }

    /// Copies go to `cache/ahorro` in the data directory unless set, or to 0.X's own folder in
    /// `MUSIC_CACHE_DIR`: they are the same files, byte for byte.
    pub(crate) fn placed(&self, data: &Path, cache: &Path) -> Self {
        let mut cfg = self.clone();
        if cfg.dir.as_os_str().is_empty() {
            cfg.dir = if cache.as_os_str().is_empty() {
                data.join("cache").join("ahorro")
            } else {
                cache.join("requiem-ahorro")
            };
        }
        cfg
    }

    /// The copies on disk, for the administrator.
    pub(crate) fn status(&self) -> serde_json::Value {
        let files = copies(self);
        serde_json::json!({
            "limitBytes": self.max_bytes,
            "usedBytes": files.iter().map(|(_, size, _)| size).sum::<u64>(),
            "songs": files.len(),
            "unusedSeconds": self.max_age.as_secs(),
        })
    }
}

/// No copy this time (disk, source or ffmpeg): the app plays another variant.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LowUnavailable(pub &'static str);

/// Writes the original song to the given path.
pub(crate) type Fetch = Box<
    dyn FnOnce(PathBuf) -> Pin<Box<dyn Future<Output = Result<(), LowUnavailable>> + Send>> + Send,
>;

/// A song with a known size and length, not too large to convert.
pub(crate) fn applicable(song: &serde_json::Value) -> bool {
    let size = song["size"].as_u64();
    let duration = song["duration"].as_f64();
    size.is_some_and(|s| s > 0 && s <= MAX_SOURCE_BYTES) && duration.is_some_and(|d| d > 0.0)
}

type Outcome = Option<Result<PathBuf, LowUnavailable>>;

pub(crate) struct LowStore {
    config: LowConfig,
    slots: Arc<Semaphore>,
    ahead: Arc<Semaphore>,
    building: Mutex<HashMap<String, watch::Receiver<Outcome>>>,
}

impl LowStore {
    pub(crate) fn new(config: LowConfig) -> Arc<Self> {
        Arc::new(Self {
            config,
            slots: Arc::new(Semaphore::new(2)),
            ahead: Arc::new(Semaphore::new(1)),
            building: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn path_for(&self, track: &str, size: u64) -> PathBuf {
        let digest = Sha256::digest(format!("{track}\0{size}").as_bytes());
        let hex: String = digest[..12].iter().map(|b| format!("{b:02x}")).collect();
        self.config
            .dir
            .join(format!("{hex}-{LOW_KBPS}k-{VERSION}{SUFFIX}"))
    }

    /// The copy when it is on disk; its use is recorded so it is kept longer.
    pub(crate) fn ready(&self, track: &str, size: u64) -> Option<PathBuf> {
        let path = self.path_for(track, size);
        let file = std::fs::File::options().append(true).open(&path).ok()?;
        file.set_modified(SystemTime::now()).ok()?;
        Some(path)
    }

    fn start(
        self: &Arc<Self>,
        track: &str,
        size: u64,
        fetch: Fetch,
        ahead: bool,
    ) -> watch::Receiver<Outcome> {
        let path = self.path_for(track, size);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut building = self.building.lock().unwrap();
        if let Some(rx) = building.get(&name) {
            return rx.clone();
        }
        let (tx, rx) = watch::channel(None);
        building.insert(name.clone(), rx.clone());
        drop(building);
        let store = self.clone();
        tokio::spawn(async move {
            let outcome = store.build(&path, size, fetch, ahead).await;
            store.building.lock().unwrap().remove(&name);
            let _ = tx.send(Some(outcome));
        });
        rx
    }

    /// The copy's path, made now when needed. The build goes on if this caller goes away.
    pub(crate) async fn get(
        self: &Arc<Self>,
        track: &str,
        size: u64,
        fetch: Fetch,
    ) -> Result<PathBuf, LowUnavailable> {
        if let Some(path) = self.ready(track, size) {
            return Ok(path);
        }
        let mut rx = self.start(track, size, fetch, false);
        let outcome = rx
            .wait_for(Option::is_some)
            .await
            .map_err(|_| LowUnavailable("build stopped"))?;
        outcome.clone().unwrap()
    }

    /// Makes the copy in the background, behind anything someone is waiting for.
    pub(crate) fn prepare(self: &Arc<Self>, track: &str, size: u64, fetch: Fetch) {
        if self.ready(track, size).is_none() {
            self.start(track, size, fetch, true);
        }
    }

    async fn build(
        &self,
        path: &Path,
        size: u64,
        fetch: Fetch,
        ahead: bool,
    ) -> Result<PathBuf, LowUnavailable> {
        let _ahead = if ahead {
            Some(
                self.ahead
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| LowUnavailable("stopping"))?,
            )
        } else {
            None
        };
        let _slot = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| LowUnavailable("stopping"))?;
        if path.exists() {
            return Ok(path.to_owned());
        }
        let config = self.config.clone();
        tokio::task::spawn_blocking(move || -> Result<(), LowUnavailable> {
            create_private_dir(&config.dir).map_err(|_| LowUnavailable("cache folder"))?;
            sweep(&config);
            // The original and the copy on disk while it is made; the copy is well under half.
            make_room(&config, 2 * size, size / 2, None)
        })
        .await
        .map_err(|_| LowUnavailable("cache folder"))??;
        let mut token = [0u8; 16];
        getrandom::fill(&mut token).map_err(|_| LowUnavailable("no randomness"))?;
        let token: String = token.iter().map(|b| format!("{b:02x}")).collect();
        let src = self.config.dir.join(format!(".in-{token}"));
        let out = self.config.dir.join(format!(".out-{token}{SUFFIX}"));
        let made = async {
            fetch(src.clone()).await?;
            transcode(&src, &out, ahead).await?;
            let written = tokio::fs::metadata(&out)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            if written == 0 {
                return Err(LowUnavailable("ffmpeg wrote nothing"));
            }
            tokio::fs::rename(&out, path)
                .await
                .map_err(|_| LowUnavailable("cache folder"))
        }
        .await;
        let _ = tokio::fs::remove_file(&src).await;
        let _ = tokio::fs::remove_file(&out).await;
        made?;
        let (config, keep) = (self.config.clone(), path.to_owned());
        let _ = tokio::task::spawn_blocking(move || make_room(&config, 0, 0, Some(&keep))).await;
        Ok(path.to_owned())
    }

    pub(crate) fn status(&self) -> serde_json::Value {
        self.config.status()
    }

    /// Every copy, at the administrator's request. An open response keeps its file until it ends.
    pub(crate) fn clear(&self) -> (usize, u64) {
        copies(&self.config)
            .into_iter()
            .filter(|(_, _, path)| std::fs::remove_file(path).is_ok())
            .fold((0, 0), |(n, bytes), (_, size, _)| (n + 1, bytes + size))
    }

    /// Removes what passed its time even when nobody asks for a copy (hourly, with the database).
    pub(crate) fn sweep(&self) -> usize {
        sweep(&self.config)
    }
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

fn copies(config: &LowConfig) -> Vec<(SystemTime, u64, PathBuf)> {
    let marker = format!("-{LOW_KBPS}k-");
    let mut files: Vec<_> = std::fs::read_dir(&config.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            !name.starts_with('.') && name.contains(&marker) && name.ends_with(SUFFIX)
        })
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), e.path()))
        })
        .collect();
    files.sort();
    files
}

pub(super) fn free_bytes(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(dir).ok()?;
        Some(stat.f_bavail.saturating_mul(stat.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// Within the budget, and never below the free space the rest of the server needs.
fn make_room(
    config: &LowConfig,
    disk: u64,
    budget: u64,
    keep: Option<&Path>,
) -> Result<(), LowUnavailable> {
    let short =
        || free_bytes(&config.dir).is_some_and(|free| free.saturating_sub(disk) < config.min_free);
    let files = copies(config);
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in files {
        if total + budget <= config.max_bytes && !short() {
            break;
        }
        if Some(path.as_path()) == keep {
            continue;
        }
        let _ = std::fs::remove_file(&path);
        total = total.saturating_sub(size);
    }
    if short() {
        return Err(LowUnavailable("not enough free disk"));
    }
    Ok(())
}

/// Copies unused past their time, and pieces of a build cut short.
fn sweep(config: &LowConfig) -> usize {
    let now = SystemTime::now();
    let old = |path: &Path, limit: Duration| {
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > limit))
    };
    let mut gone = 0;
    for (_, _, path) in copies(config) {
        if old(&path, config.max_age) && std::fs::remove_file(&path).is_ok() {
            gone += 1;
        }
    }
    for entry in std::fs::read_dir(&config.dir)
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name.starts_with(".in-") || name.starts_with(".out-"))
            && old(&entry.path(), PIECES_AGE)
            && std::fs::remove_file(entry.path()).is_ok()
        {
            gone += 1;
        }
    }
    gone
}

/// ffmpeg to Opus 64 kbit/s in MP4 with its index first and 60 ms frames, repeatable byte for
/// byte. Made ahead of time: behind everything else on the server (measured 19-11-2026: 5.1 s at
/// the lower priority with the machine busy, against 1.6 s idle, so not for a song someone waits for).
async fn transcode(src: &Path, dst: &Path, background: bool) -> Result<(), LowUnavailable> {
    let mut command = tokio::process::Command::new("ffmpeg");
    command
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(src)
        .args([
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-c:a",
            "libopus",
            "-b:a",
            "64k",
            "-vbr",
            "on",
            "-compression_level",
            "5",
            "-frame_duration",
            "60",
            "-application",
            "audio",
            "-fflags",
            "+bitexact",
            "-flags:a",
            "+bitexact",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "-y",
        ])
        .arg(dst)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|_| LowUnavailable("ffmpeg could not start"))?;
    #[cfg(unix)]
    if background
        && let Some(pid) = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32))
    {
        // Lowered as soon as it starts; a failure only leaves it at the normal priority.
        let _ = rustix::process::setpriority_process(Some(pid), 10);
    }
    match tokio::time::timeout(TRANSCODE, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(_) => Err(LowUnavailable("ffmpeg could not convert the song")),
        Err(_) => {
            let _ = child.kill().await;
            Err(LowUnavailable("ffmpeg took too long"))
        }
    }
}

/// A copy's MP4 header end, from its first bytes.
pub(crate) fn file_header_end(path: &Path) -> Option<u64> {
    use std::io::Read;
    let mut head = [0u8; 64];
    let mut file = std::fs::File::open(path).ok()?;
    let read = file.read(&mut head).ok()?;
    super::pacing::mp4_header_end(&head[..read])
}
