//! Single downloads (#85): a YouTube video saved into the person's own library, with 0.X's
//! routes, answers and limits (routes/download.py, jobs.py, services/ytdlp_service.py).
//!
//! - **Jobs.** Each download is a `download` job and a `downloads` row. A job waits for its turn
//!   in memory, so a restart interrupts it (`interrupted by restart`), as in 0.X.
//! - **Limits.** One per account and video, five per account and twelve in all in flight (429
//!   beyond); three songs download at once, shared with playlist imports.
//! - **Files.** The helper only fetches into a private staging folder. Rust tags the file, keeps it
//!   once in the common store and links it into the library (#18): a video another library already
//!   saved is linked, never fetched again.
//! - **Cancellation** waits for a link in progress, never interrupts it: a cancelled job leaves
//!   either nothing or a whole song, and the recorded intent tells a restart which.
//! - **Privacy.** A job is visible to its owner only, administrators included.
use super::*;
use super::{edition, files, photos, scan, sources, tag};
use crate::catalog::{self, Source, Track};
use crate::helper::{Cause, Failure, Priority};
use axum::extract::Path as UrlPath;
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const ACTIVE_TOTAL: usize = 12;
const ACTIVE_PER_ACCOUNT: usize = 5;
/// 0.X's MUSIC_DOWNLOAD_MAX_BYTES ceiling, and the largest file it would store.
const MAX_BYTES: u64 = 64 << 20;
const STORED_MAX: u64 = 96 << 20;
/// The helper stops itself after 180 s; this covers starting it and its answer.
const HELPER_DEADLINE: Duration = Duration::from_secs(200);
const AUDIO: [&str; 8] = ["m4a", "mp3", "opus", "ogg", "webm", "flac", "aac", "wav"];

/// Downloads in flight on this server. Bounded by [`ACTIVE_TOTAL`].
pub(crate) struct Downloads {
    active: std::sync::Mutex<HashMap<i64, Active>>,
    /// At most three songs download at once (0.X MAX_CONCURRENT_DOWNLOADS), imports included.
    pub(crate) slots: Arc<Semaphore>,
    max_bytes: u64,
}

#[derive(Clone)]
struct Active {
    account: i64,
    video: String,
    cancel: CancellationToken,
    /// Held while the song is linked; `true` once the job is cancelled.
    gate: Arc<tokio::sync::Mutex<bool>>,
}

impl Downloads {
    pub(crate) fn new(max_bytes: Option<u64>) -> Self {
        Self {
            active: std::sync::Mutex::default(),
            slots: Arc::new(Semaphore::new(3)),
            max_bytes: max_bytes.unwrap_or(MAX_BYTES).min(MAX_BYTES),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Active>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn video_active(&self, account: i64, video: &str) -> bool {
        self.lock()
            .values()
            .any(|a| a.account == account && a.video == video)
    }

    fn get(&self, job: i64) -> Option<Active> {
        self.lock().get(&job).cloned()
    }

    fn forget(&self, job: i64) {
        self.lock().remove(&job);
    }
}

/// What the person asked for, validated as 0.X's DownloadRequest.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    video_id: String,
    artist: String,
    title: String,
    #[serde(default = "music_origin")]
    source: String,
    #[serde(default)]
    album: String,
    #[serde(default)]
    force: bool,
}
fn music_origin() -> String {
    "youtube_music".into()
}

pub(crate) fn valid_video(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Request {
    fn check(&self) -> Result<()> {
        let length = |t: &str, min: usize, max: usize| (min..=max).contains(&t.chars().count());
        if !valid_video(&self.video_id)
            || !length(&self.artist, 1, 256)
            || !length(&self.title, 1, 256)
            || !length(&self.album, 0, 300)
            || !matches!(self.source.as_str(), "youtube" | "youtube_music")
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// The song as one job downloads it. A playlist import also passes what its source said about the
/// recording, and that wins over the provider's own metadata (0.X `download(artists=…, details=…)`).
#[derive(Clone, Default)]
pub(crate) struct Order {
    pub(crate) video: String,
    pub(crate) artist: String,
    pub(crate) title: String,
    pub(crate) album: String,
    pub(crate) origin: String,
    pub(crate) force: bool,
    pub(crate) artists: Vec<String>,
    pub(crate) album_artist: Option<String>,
    pub(crate) track: Option<u32>,
    pub(crate) disc: Option<u32>,
    pub(crate) date: Option<String>,
    /// A song that comes back (#101): where its file was, and the tags it had when they are known.
    pub(crate) back: Option<Back>,
}

#[derive(Clone)]
pub(crate) struct Back {
    pub(crate) path: String,
    pub(crate) tags: Option<tag::Tags>,
    pub(crate) since: Option<i64>,
    /// The same song in other people's libraries, lost too, from the oldest to the newest.
    pub(crate) others: Vec<Place>,
}

/// One of the places where a lost song was (see `recover`).
#[derive(Clone, Debug)]
pub(crate) struct Place {
    pub(crate) library: i64,
    pub(crate) navidrome: i64,
    pub(crate) root: std::path::PathBuf,
    pub(crate) path: String,
    /// Since when Navidrome knew it there.
    pub(crate) since: Option<i64>,
}

fn job_not_found() -> ApiError {
    not_found("job not found")
}
fn download_not_found() -> ApiError {
    not_found("download not found")
}
fn in_progress() -> ApiError {
    conflict("download already in progress for this video")
}

/// A random version-4 UUID, the form of 0.X's job ids.
pub(crate) fn new_public_id() -> Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::busy())?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(bytes)
}

pub(crate) fn public_text(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if hex.len() != 32 {
        return hex;
    }
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// A job id as clients send it; anything else names no job.
pub(crate) fn parse_public(text: &str) -> Option<[u8; 16]> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || text.len() > 36 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// 0.X's status names: the job's state, and the step a running download is on.
fn status_name(state: &str, stage: Option<&str>) -> &'static str {
    match (state, stage) {
        ("queued", _) => "pending",
        ("running", Some("tagging")) => "tagging",
        ("running", Some("scanning")) => "scanning",
        ("running", _) => "downloading",
        ("done", _) => "done",
        ("cancelled", _) => "cancelled",
        _ => "error",
    }
}

struct Record {
    job: i64,
    public: Vec<u8>,
    state: String,
    stage: Option<String>,
    error: Option<String>,
    video: String,
    origin: String,
    file: Option<String>,
    size: Option<i64>,
    created: i64,
    finished: Option<i64>,
    title: String,
    artist: String,
    album: String,
}

const RECORD: &str = "SELECT j.id,j.public_id,j.state,d.stage,j.error,d.video_id,d.origin,d.file_path,
    d.file_size_bytes,j.created_at_ms,j.finished_at_ms,coalesce(r.title,''),coalesce(r.artist_credit,''),
    coalesce(r.album,'')
    FROM downloads d JOIN jobs j ON j.id=d.job_id LEFT JOIN track_reports r ON r.id=d.report_id";

fn record(r: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    Ok(Record {
        job: r.get(0)?,
        public: r.get(1)?,
        state: r.get(2)?,
        stage: r.get(3)?,
        error: r.get(4)?,
        video: r.get(5)?,
        origin: r.get(6)?,
        file: r.get(7)?,
        size: r.get(8)?,
        created: r.get(9)?,
        finished: r.get(10)?,
        title: r.get(11)?,
        artist: r.get(12)?,
        album: r.get(13)?,
    })
}

async fn find(s: &Server, account: i64, public: [u8; 16]) -> Result<Option<Record>> {
    Ok(s.store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                &format!("{RECORD} WHERE j.public_id=? AND d.account_id=? AND j.kind='download'"),
                params![public.as_slice(), account],
                record,
            )
            .optional()?)
        })?
        .await?)
}

/// Where a published file is, relative to the person's library: 0.X reported the server's own
/// absolute path, which no client reads.
fn shown(relative: Option<&str>) -> Value {
    relative.map_or(Value::Null, |rel| json!(rel))
}

// ── Routes ──────────────────────────────────────────────────────────────────────────────────────

/// POST /api/download: `{"jobId", "status": "pending"}`; the song downloads in the background.
pub(super) async fn start(
    State(s): State<App>,
    headers: HeaderMap,
    Json(body): Json<Request>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    body.check()?;
    let owned = require_library(&s, &p, &grant).await?;
    s.library
        .catalogue
        .allowed("youtube", &body.video_id, "persist")?;
    if s.library.downloads.video_active(p.id, &body.video_id) {
        return Err(in_progress());
    }
    if !body.force
        && !scan::matching_songs(&s, &grant, &body.artist, &body.title)
            .await?
            .is_empty()
    {
        return Err(conflict("already in library"));
    }
    let order = Order {
        video: body.video_id,
        artist: body.artist,
        title: body.title,
        album: body.album,
        origin: body.source,
        force: body.force,
        ..Order::default()
    };
    let job = create(&s, &p, &owned, &order, None).await?;
    let public = public_text(&job.1);
    spawn(s, p, grant, job.0, order);
    Ok(Json(json!({"jobId": public, "status": "pending"})))
}

/// Reserve the job and write it, atomically with the limits; `replace` is the record a retry
/// supersedes, removed in the same transaction.
async fn create(
    s: &Server,
    p: &session::Principal,
    owned: &Owned,
    order: &Order,
    replace: Option<i64>,
) -> Result<(i64, [u8; 16])> {
    let public = new_public_id()?;
    let cancel = CancellationToken::new();
    let gate = Arc::new(tokio::sync::Mutex::new(false));
    // The reservation is published only after the rows exist; a failed write leaves no phantom.
    let reserved = {
        let active = s.library.downloads.lock();
        if active
            .values()
            .any(|a| a.account == p.id && a.video == order.video)
        {
            return Err(in_progress());
        }
        if active.len() >= ACTIVE_TOTAL
            || active.values().filter(|a| a.account == p.id).count() >= ACTIVE_PER_ACCOUNT
        {
            return Err(
                ApiError::new(StatusCode::TOO_MANY_REQUESTS, ErrorCode::InvalidCommand)
                    .detail("download queue is full"),
            );
        }
        // A key no job uses (job ids are positive), so a concurrent request sees this video as
        // active while the rows are written.
        let mut active = active;
        let placeholder = i64::from_le_bytes(public[..8].try_into().unwrap_or_default()) | i64::MIN;
        active.insert(
            placeholder,
            Active {
                account: p.id,
                video: order.video.clone(),
                cancel: cancel.clone(),
                gate: gate.clone(),
            },
        );
        placeholder
    };
    let track = Track {
        source: Source::Youtube,
        source_id: order.video.clone(),
        title: order.title.clone(),
        artist: order.artist.clone(),
        album: order.album.clone(),
        duration: None,
        recording_mbid: None,
        artist_mbids: Vec::new(),
        isrc: None,
    };
    let (account, library, video, origin) = (
        p.id,
        owned.local_id,
        order.video.clone(),
        order.origin.clone(),
    );
    let written = async {
        s.store
            .facts
            .write(move |c| {
                let now = now_ms();
                if let Some(old) = replace {
                    c.execute("DELETE FROM downloads WHERE job_id=?", [old])?;
                    c.execute("DELETE FROM jobs WHERE id=?", [old])?;
                }
                let (_, report) = catalog::intern(c, &track, now)?;
                let job: i64 = c.query_row(
                    "INSERT INTO jobs(public_id,account_id,kind,state,created_at_ms,updated_at_ms)
                     VALUES(?,?,'download','queued',?,?) RETURNING id",
                    params![public.as_slice(), account, now, now],
                    |r| r.get(0),
                )?;
                c.execute(
                    "INSERT INTO downloads(account_id,job_id,library_id,video_id,report_id,origin)
                     VALUES(?,?,?,?,?,?)",
                    params![account, job, library, video, report, origin],
                )?;
                Ok(job)
            })?
            .await
    }
    .await;
    let mut active = s.library.downloads.lock();
    let entry = active.remove(&reserved);
    let job = written?;
    if let Some(entry) = entry {
        active.insert(job, entry);
    }
    Ok((job, public))
}

fn spawn(s: App, p: session::Principal, grant: Credential, job: i64, order: Order) {
    tokio::spawn(async move {
        let Some(active) = s.library.downloads.get(job) else {
            return;
        };
        let outcome = tokio::select! {
            outcome = run(&s, &p, &grant, job, &order, &active) => outcome,
            () = active.cancel.cancelled() => Err(Stop::Cancelled),
        };
        match outcome {
            Ok(()) | Err(Stop::Cancelled) => {}
            Err(stop) => {
                let _ = finish(&s, job, "error", stop.reason(), None).await;
            }
        }
        s.library.downloads.forget(job);
    });
}

/// Why a download stopped.
pub(crate) enum Stop {
    Cancelled,
    Failed(String),
    /// The provider may answer next time (0.X `is_retryable`): an import tries once more.
    Transient(String),
    /// The recording itself cannot be had (withdrawn, private, age-restricted): asking again is
    /// of no use.
    Gone(String),
    /// Refused by a permission, the session or a song saved meanwhile.
    Refused(ApiError),
}
impl From<ApiError> for Stop {
    fn from(e: ApiError) -> Self {
        Stop::Refused(e)
    }
}
impl Stop {
    /// The job's error text. A refusal says why (a revoked permission, a song saved meanwhile);
    /// anything else is 0.X's generic reason, never an upstream body.
    pub(crate) fn reason(self) -> Option<String> {
        match self {
            Stop::Cancelled => None,
            Stop::Failed(text) | Stop::Transient(text) | Stop::Gone(text) => Some(text),
            Stop::Refused(e) => Some(match (e.0, e.2) {
                (StatusCode::FORBIDDEN | StatusCode::CONFLICT, Some(text)) => text.into_owned(),
                (StatusCode::INSUFFICIENT_STORAGE, _) => "library storage limit reached".into(),
                _ => "download unavailable".into(),
            }),
        }
    }
}

impl From<requiem_store::StoreError> for Stop {
    fn from(e: requiem_store::StoreError) -> Self {
        ApiError::from(e).into()
    }
}

pub(crate) type Step<T> = std::result::Result<T, Stop>;

async fn stage(s: &Server, job: i64, state: &'static str, stage: Option<&'static str>) -> Step<()> {
    let changed = s
        .store
        .facts
        .write(move |c| {
            let changed = c.execute(
                "UPDATE jobs SET state=?,updated_at_ms=?,revision=revision+1
                 WHERE id=? AND state IN ('queued','running')",
                params![state, now_ms(), job],
            )?;
            if changed > 0 {
                c.execute(
                    "UPDATE downloads SET stage=? WHERE job_id=?",
                    params![stage, job],
                )?;
            }
            Ok(changed)
        })?
        .await?;
    if changed == 0 {
        return Err(Stop::Cancelled); // cancelled or removed meanwhile
    }
    Ok(())
}

/// End a job unless it already ended (a cancellation wins over a late outcome).
async fn finish(
    s: &Server,
    job: i64,
    state: &'static str,
    error: Option<String>,
    size: Option<i64>,
) -> Result<()> {
    s.store
        .facts
        .write(move |c| {
            let now = now_ms();
            let changed = c.execute(
                "UPDATE jobs SET state=?,error=?,finished_at_ms=?,updated_at_ms=?,revision=revision+1
                 WHERE id=? AND state IN ('queued','running')",
                params![state, error, now, now, job],
            )?;
            if changed > 0 {
                c.execute(
                    "UPDATE downloads SET stage=NULL,completed_at_ms=?,file_size_bytes=coalesce(?,file_size_bytes)
                     WHERE job_id=?",
                    params![now, size, job],
                )?;
            }
            Ok(())
        })?
        .await?;
    Ok(())
}

/// Permissions again before spending effort and before publishing: a library or source revoked
/// meanwhile, or a session that ended, stops the job.
async fn authorize(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    video: &str,
) -> Result<Owned> {
    let owned = require_library(s, p, grant).await?;
    s.library.catalogue.allowed("youtube", video, "persist")?;
    Ok(owned)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Step<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Stop::Failed("download unavailable".into()))?
        .map_err(|_| Stop::Failed("download unavailable".into()))
}

async fn run(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    job: i64,
    order: &Order,
    active: &Active,
) -> Step<()> {
    stage(s, job, "running", Some("downloading")).await?;
    let published = publish(s, p, grant, order, &active.gate, Some(job)).await?;
    stage(s, job, "running", Some("tagging")).await?;
    // Songs already matching these tags (a forced repeat), so the wait below only succeeds once
    // the new file is indexed.
    let known = scan::matching_songs(s, grant, &order.artist, &order.title)
        .await
        .unwrap_or_default();
    stage(s, job, "running", Some("scanning")).await?;
    if let Ok(who) = scan::scanner(s, grant).await {
        let folder = published.owned.root.join(&published.folder);
        let targets =
            scan::scan_target(published.owned.navidrome_id, &published.owned.root, &folder)
                .into_iter()
                .collect();
        scan::scan_until(
            s,
            &who,
            scan::Wait {
                targets,
                fallback: true,
                limit: Duration::from_secs(20),
            },
            || async {
                let now = scan::matching_songs(s, grant, &order.artist, &order.title).await?;
                Ok(now.difference(&known).next().is_some())
            },
        )
        .await;
    }
    finish(s, job, "done", None, published.size).await?;
    Ok(())
}

/// A song now in the person's library.
pub(crate) struct Published {
    pub(crate) owned: Owned,
    /// The artist folder inside the library, where a scan should look.
    pub(crate) folder: String,
    pub(crate) size: Option<i64>,
    /// Where it is, relative to the library, and whether the provider was asked for it.
    pub(crate) path: String,
    pub(crate) fetched: bool,
}

/// Fetch (or reuse the stored copy of) one video, tag it and link it into the person's library,
/// with one of the three shared download slots. `gate` is held while linking and holds `true` once
/// the work is cancelled. A single download's `job` row records the destination.
pub(crate) async fn publish(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    order: &Order,
    gate: &tokio::sync::Mutex<bool>,
    job: Option<i64>,
) -> Step<Published> {
    let _slot = s
        .library
        .downloads
        .slots
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Stop::Failed("download unavailable".into()))?;
    if *gate.lock().await {
        return Err(Stop::Cancelled);
    }
    let owned = authorize(s, p, grant, &order.video).await?;
    let source = format!("youtube:{}", order.video);
    let _reservation = s.library.saves.reserve(owned.local_id, source.clone())?;
    if !order.force {
        sources::require_unpublished(s, &owned, source.clone()).await?;
    }
    let music = s.config.music.clone();
    let key = files::store_key("youtube", &order.video);
    let lookup = (music.clone(), key.clone());
    let existing = blocking(move || files::stored(&lookup.0, &lookup.1)).await?;
    let stage_dir = staging(s).await?;
    let (stored, created) = match existing {
        Some(name) => (name, false),
        None => {
            // The provider asked for fewer requests: this song waits, as the ones to play do.
            while let Some(left) = s.streams.pause_left() {
                tokio::time::sleep(left.min(Duration::from_secs(1))).await;
                if *gate.lock().await {
                    return Err(Stop::Cancelled);
                }
            }
            fetch(s, p, order, &owned, &stage_dir, &key).await?
        }
    };
    let release = |name: String| {
        let music = music.clone();
        async move {
            if created {
                let _ = tokio::task::spawn_blocking(move || files::release_unlinked(&music, &name))
                    .await;
            }
        }
    };
    if let Err(e) = authorize(s, p, grant, &order.video).await {
        release(stored).await;
        return Err(e.into());
    }
    let named = match &order.back {
        Some(back) => files::same_name(&back.path, &stored),
        None => {
            let stem = files::sanitize(&format!("{} - {}", order.artist, order.title));
            files::library_name(&stem, &stored).map(|name| (files::sanitize(&order.artist), name))
        }
    };
    let Ok((artist, name)) = named else {
        release(stored).await;
        return Err(Stop::Failed("download unavailable".into()));
    };
    let relative = format!("{artist}/{name}");
    // The destination is recorded before the link, so a restart tells an unfinished intention
    // from a published song that is not indexed yet.
    let (library, intent_source, intent_path) = (owned.local_id, source.clone(), relative.clone());
    let song = order.clone();
    // Each place keeps its folder and name, with the format of now.
    let others: Vec<(Place, String, String)> = (order.back.iter().flat_map(|b| &b.others))
        .filter_map(|at| {
            let (folder, name) = files::same_name(&at.path, &stored).ok()?;
            Some((at.clone(), folder, name))
        })
        .collect();
    let places = others.clone();
    let mine = order.back.as_ref().and_then(|b| b.since);
    let recorded = s
        .store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO publication_intents(library_id,source,path,created_at_ms) VALUES(?,?,?,?)
                 ON CONFLICT DO NOTHING",
                params![library, intent_source, intent_path, now_ms()],
            )?;
            for (at, folder, name) in &places {
                c.execute(
                    "INSERT INTO publication_intents(library_id,source,path,created_at_ms) VALUES(?,?,?,?)
                     ON CONFLICT DO NOTHING",
                    params![at.library, intent_source, format!("{folder}/{name}"), now_ms()],
                )?;
            }
            photos::youtube::keep_video(c, library, &song.video, &song.title, &song.artist)?;
            if let Some(job) = job {
                c.execute(
                    "UPDATE downloads SET file_path=? WHERE job_id=?",
                    params![intent_path, job],
                )?;
            }
            Ok(())
        })
        .map_err(ApiError::from);
    let recorded = match recorded {
        Ok(write) => write.await.map_err(ApiError::from),
        Err(e) => Err(e),
    };
    if let Err(e) = recorded {
        release(stored).await;
        return Err(e.into());
    }
    {
        let gate = gate.lock().await;
        if *gate {
            drop(gate);
            release(stored).await;
            return Err(Stop::Cancelled);
        }
        let (link_music, root, link_stored, link_artist, link_name) = (
            music.clone(),
            owned.root.clone(),
            stored.clone(),
            artist.clone(),
            name.clone(),
        );
        // Not cancellable: the link either happens whole or not at all.
        let linked = tokio::task::spawn_blocking(move || {
            // Somebody who has the song there already, or a folder that cannot be made, stays as is.
            let elsewhere = |older: bool| {
                for (at, folder, name) in
                    others.iter().filter(|(at, ..)| (at.since < mine) == older)
                {
                    let _ = files::directory(&at.root, true).and_then(|_| {
                        files::link(&link_music, &at.root, &link_stored, folder, name)
                    });
                }
            };
            elsewhere(true);
            files::link(&link_music, &root, &link_stored, &link_artist, &link_name)?;
            elsewhere(false);
            Ok::<(), std::io::Error>(())
        })
        .await;
        if !matches!(linked, Ok(Ok(()))) {
            drop(gate);
            release(stored).await;
            return Err(Stop::Failed("download unavailable".into()));
        }
    }
    drop(stage_dir);
    let size = tokio::fs::metadata(owned.root.join(&relative))
        .await
        .ok()
        .and_then(|m| i64::try_from(m.len()).ok());
    Ok(Published {
        owned,
        folder: artist,
        size,
        path: relative,
        fetched: created,
    })
}

/// A private staging folder on disk under the data directory, never in memory.
async fn staging(s: &Server) -> Step<tempfile::TempDir> {
    let root = s.config.data.join("staging");
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|_| Stop::Failed("download unavailable".into()))?;
    tempfile::Builder::new()
        .prefix("music-import-")
        .tempdir_in(&root)
        .map_err(|_| Stop::Failed("download unavailable".into()))
}

/// Fetch the song through the helper, tag it and keep it in the store.
async fn fetch(
    s: &App,
    p: &session::Principal,
    order: &Order,
    owned: &Owned,
    stage_dir: &tempfile::TempDir,
    key: &str,
) -> Step<(String, bool)> {
    let into = stage_dir.path().join("fetched");
    tokio::fs::create_dir(&into)
        .await
        .map_err(|_| Stop::Failed("download unavailable".into()))?;
    let answer = s
        .helper
        .call(
            p.id,
            Priority::Import,
            "download",
            json!({
                "videoId": order.video,
                "source": order.origin,
                "dir": into.to_string_lossy(),
                "maxBytes": s.library.downloads.max_bytes,
            }),
            HELPER_DEADLINE,
            None,
        )
        .await
        .inspect_err(|e| {
            if e.cause() == Cause::Limited {
                s.streams.limited();
            }
        })
        .map_err(|e| match e {
            Failure::Cancelled => Stop::Cancelled,
            Failure::Remote {
                message,
                retryable: true,
                ..
            } => Stop::Transient(message),
            Failure::Remote { kind, message, .. } if kind == "unavailable" => Stop::Gone(message),
            Failure::Remote { message, .. } => Stop::Failed(message),
            Failure::TimedOut => Stop::Failed("download size or time limit reached".into()),
            _ => Stop::Failed("download unavailable".into()),
        })?;
    if let Ok(credits) = serde_json::from_value::<Vec<_>>(answer["credits"].clone()) {
        photos::youtube::keep_credits(s, &order.video, &credits).await;
    }
    let name = answer["file"].as_str().unwrap_or("");
    let suffix = name.rsplit_once('.').map(|(_, s)| s.to_ascii_lowercase());
    if name.contains('/') || !suffix.as_deref().is_some_and(|s| AUDIO.contains(&s)) {
        return Err(Stop::Failed("invalid downloaded file".into()));
    }
    let file = into.join(name);
    let thumbnail = answer["thumbnail"]
        .as_str()
        .filter(|n| !n.contains('/'))
        .map(|n| into.join(n));
    let meta = &answer["metadata"];
    let requested = order.album.trim();
    let album = if requested.is_empty() || requested == tag::DEFAULT_ALBUM {
        meta["album"]
            .as_str()
            .filter(|a| !a.trim().is_empty())
            .unwrap_or(tag::DEFAULT_ALBUM)
            .to_owned()
    } else {
        requested.to_owned()
    };
    // The source's credits win over the provider's (0.X `artists or clean_artists(metadata)`).
    let artists = if order.artists.is_empty() {
        tag::clean_artists(
            meta["artists"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
    } else {
        order.artists.clone()
    };
    // An album the source chose itself stays; the provider's own, only when it is a real album.
    let own = requested.is_empty()
        || requested == tag::DEFAULT_ALBUM
        || meta["album"].as_str() == Some(requested);
    let own = own && order.back.as_ref().is_none_or(|b| b.tags.is_none());
    let known =
        if order.origin == "youtube_music" && own && edition::is_single(&album, &order.title) {
            let seconds = meta["duration"].as_f64();
            edition::find(s, p.id, &order.title, &order.artist, &artists, seconds).await
        } else {
            None
        };
    let mut tags = tag::Tags {
        artist: order.artist.clone(),
        title: order.title.clone(),
        album,
        album_artist: order
            .album_artist
            .clone()
            .or_else(|| meta["albumArtist"].as_str().map(str::to_owned)),
        artists,
        track: order.track,
        disc: order.disc,
        date: order.date.clone(),
        ..tag::Tags::default()
    };
    if let Some(had) = order.back.as_ref().and_then(|b| b.tags.clone()) {
        tags = had;
    }
    if let Some(edition) = known {
        tags.album = edition.album;
        tags.album_artist = Some(edition.album_artist);
        tags.track = Some(edition.track);
        tags.disc = Some(edition.disc);
        tags.date = edition.date.or(tags.date);
    }
    let (root, reserve, music, key) = (
        owned.root.clone(),
        s.library.catalogue.config.free_reserve,
        s.config.music.clone(),
        key.to_owned(),
    );
    tokio::task::spawn_blocking(move || -> Step<(String, bool)> {
        let unusable = || Stop::Failed("invalid downloaded file".into());
        let st = std::fs::symlink_metadata(&file).map_err(|_| unusable())?;
        if !st.file_type().is_file() {
            return Err(unusable());
        }
        let free = sources::free_bytes(&root).map_err(|_| unusable())?;
        if st.len() > STORED_MAX || free < reserve.saturating_add(st.len()) {
            return Err(Stop::Failed("library storage limit reached".into()));
        }
        let mut tags = tags;
        tags.cover = thumbnail
            .and_then(|t| std::fs::read(t).ok())
            .and_then(|bytes| tag::cover_jpeg(&bytes));
        tag::write(&file, &tags).map_err(|_| unusable())?;
        files::store_copy(&music, &file, &key)
            .map_err(|_| Stop::Failed("download unavailable".into()))
    })
    .await
    .map_err(|_| Stop::Failed("download unavailable".into()))?
}

/// GET /api/status/{job}
pub(super) async fn status(
    State(s): State<App>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let public = parse_public(&id).ok_or_else(job_not_found)?;
    let r = find(&s, p.id, public).await?.ok_or_else(job_not_found)?;
    Ok(Json(json!({
        "jobId": public_text(&r.public),
        "status": status_name(&r.state, r.stage.as_deref()),
        "error": r.error,
        "file": shown(r.file.as_deref()),
    })))
}

/// POST /api/jobs/{job}/cancel: only a download still in flight.
pub(super) async fn cancel(
    State(s): State<App>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let gone = || not_found("job not found or already finished");
    let public = parse_public(&id).ok_or_else(gone)?;
    let r = find(&s, p.id, public).await?.ok_or_else(gone)?;
    let active = s.library.downloads.get(r.job).ok_or_else(gone)?;
    if !stop(&s, r.job, &active).await? {
        return Err(gone());
    }
    Ok(Json(json!({"ok": true})))
}

/// Mark a job cancelled and stop its work, after any link in progress. False when it had
/// already ended.
async fn stop(s: &Server, job: i64, active: &Active) -> Result<bool> {
    let mut gate = active.gate.lock().await;
    let ended = s
        .store
        .facts
        .write(move |c| {
            let now = now_ms();
            let changed = c.execute(
                "UPDATE jobs SET state='cancelled',error='Cancelled by user',finished_at_ms=?,
                 updated_at_ms=?,revision=revision+1 WHERE id=? AND state IN ('queued','running')",
                params![now, now, job],
            )?;
            if changed > 0 {
                c.execute(
                    "UPDATE downloads SET stage=NULL,completed_at_ms=? WHERE job_id=?",
                    params![now, job],
                )?;
            }
            Ok(changed > 0)
        })?
        .await?;
    *gate = true;
    active.cancel.cancel();
    Ok(ended)
}

/// GET /api/downloads: the person's latest 200, newest first.
pub(super) async fn list(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let account = p.id;
    let rows = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare(&format!(
                "{RECORD} WHERE d.account_id=? AND j.kind='download'
                 ORDER BY j.created_at_ms DESC, j.id DESC LIMIT 200"
            ))?;
            let rows = q
                .query_map([account], record)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?
        .await?;
    let owner = format!("nd:{}", p.uid);
    let downloads: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": public_text(&r.public),
                "video_id": r.video,
                "artist": r.artist,
                "title": r.title,
                "album": r.album,
                "source": r.origin,
                "status": status_name(&r.state, r.stage.as_deref()),
                "error": r.error,
                "file_path": shown(r.file.as_deref()),
                "file_size_bytes": r.size,
                "started_at": r.created / 1000,
                "completed_at": r.finished.map(|t| t / 1000),
                "username": owner,
            })
        })
        .collect();
    Ok(Json(json!({ "downloads": downloads })))
}

/// DELETE /api/downloads/{job}: the record goes; a download still in flight is cancelled first.
pub(super) async fn remove(
    State(s): State<App>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let public = parse_public(&id).ok_or_else(download_not_found)?;
    let r = find(&s, p.id, public)
        .await?
        .ok_or_else(download_not_found)?;
    if let Some(active) = s.library.downloads.get(r.job) {
        stop(&s, r.job, &active).await?;
    }
    let job = r.job;
    s.store
        .facts
        .write(move |c| {
            c.execute("DELETE FROM downloads WHERE job_id=?", [job])?;
            c.execute("DELETE FROM jobs WHERE id=?", [job])?;
            Ok(())
        })?
        .await?;
    Ok(Json(json!({"ok": true})))
}

/// POST /api/downloads/{job}/retry: a fresh job replaces the record, unless the song it saved is
/// still in the library or Navidrome already has it.
pub(super) async fn retry(
    State(s): State<App>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    let public = parse_public(&id).ok_or_else(download_not_found)?;
    let r = find(&s, p.id, public)
        .await?
        .ok_or_else(download_not_found)?;
    s.library
        .catalogue
        .allowed("youtube", &r.video, "persist")?;
    if s.library.downloads.video_active(p.id, &r.video) {
        return Err(in_progress());
    }
    // A restart can interrupt indexing after the file was published: retrying must not create a
    // second copy of the recording.
    if let Some(path) = r.file.clone() {
        let root = owned.root.clone();
        let exists = tokio::task::spawn_blocking(move || files::private_file_exists(&root, &path))
            .await
            .map_err(|_| ApiError::busy())?
            .map_err(|_| conflict("saved file cannot be verified in your library"))?;
        if exists {
            return Err(conflict("recording already saved; rescan your library"));
        }
    }
    if !scan::matching_songs(&s, &grant, &r.artist, &r.title)
        .await?
        .is_empty()
    {
        return Err(conflict("already in library"));
    }
    let order = Order {
        video: r.video.clone(),
        artist: r.artist.clone(),
        title: r.title.clone(),
        album: r.album.clone(),
        origin: r.origin.clone(),
        force: false,
        ..Order::default()
    };
    let job = create(&s, &p, &owned, &order, Some(r.job)).await?;
    let text = public_text(&job.1);
    spawn(s, p, grant, job.0, order);
    Ok(Json(json!({"jobId": text, "status": "pending"})))
}
