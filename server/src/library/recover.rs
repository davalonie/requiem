//! Songs that came from YouTube and whose file is gone, downloaded again into the same place (#101):
//! what a copy without the music leaves to do.
//!
//! - **The same song.** `publication_intents` says which video each file came from, and its path.
//!   Navidrome keeps a song whose file is missing, and takes it back with its id when a file is in
//!   that path again: playlists, favourites and plays still name it. The tags are those Navidrome
//!   remembers, so nothing looks different either.
//! - **For everybody who had it, at once.** Navidrome takes a song that is missing in one library
//!   and newer in another for one that moved, and gives the second person's away
//!   (navidrome#6587). So a song goes back to every library that lost it before anybody scans, the
//!   oldest copy first: what is there is never newer than what is missing.
//! - **Only when a person asks**, for their own library and after seeing the list. An empty music
//!   folder may be a disk that is not mounted: it has to be confirmed, and a disk that goes away
//!   stops the work.
//! - **Slowly.** One song at a time in the whole server, with a pause after each one. When YouTube
//!   asks for fewer requests, nothing is asked for a quarter of an hour, then half an hour…
//! - **Nothing is lost by stopping.** Each song is a row. A restart leaves them waiting, and the
//!   person goes on with their session, as with an import.
//! - **Never another video.** One that is gone is listed, and the person may choose another for it.
use super::downloads::{Back, Order, Place, Published, Stop};
use super::*;
use crate::access::{admin, navidrome};
use axum::extract::Path as UrlPath;
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    path::Path,
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Between two songs asked of YouTube, and as much again at random: some 150 an hour, half of what
/// it lets somebody without an account do. Listening goes on meanwhile.
#[cfg(not(test))]
const PAUSE: Duration = Duration::from_secs(12);
#[cfg(test)]
const PAUSE: Duration = Duration::from_millis(5);
/// After YouTube asks for fewer requests; twice as long each time, up to [`LONGEST`].
#[cfg(not(test))]
const LIMITED: Duration = Duration::from_secs(15 * 60);
#[cfg(test)]
const LIMITED: Duration = Duration::from_millis(1500);
/// After two songs in a row that did not answer.
#[cfg(not(test))]
const SILENT: Duration = Duration::from_secs(5 * 60);
#[cfg(test)]
const SILENT: Duration = Duration::from_millis(50);
/// While Navidrome does not answer.
#[cfg(not(test))]
const LIBRARY: Duration = Duration::from_secs(60);
#[cfg(test)]
const LIBRARY: Duration = Duration::from_millis(50);
const LONGEST: Duration = Duration::from_secs(2 * 3600);
/// Times a song that does not answer is asked for before leaving it for the person.
const TRIES: u8 = 5;
/// Navidrome looks for the songs that are back each time there are this many.
const SCAN_EACH: usize = 5;
const SCAN: Duration = Duration::from_secs(120);
/// What a song is thought to take when nobody knows: four minutes at 128 kbit/s.
const USUAL_BYTES: i64 = 4 << 20;
/// Songs Navidrome missed this much before the latest ones were not lost with them.
const EARLIER_MS: i64 = 3600 * 1000;
const PAGE: usize = 100;

#[derive(Default)]
pub(crate) struct Recoveries {
    runs: std::sync::Mutex<HashMap<i64, Arc<Run>>>,
    /// Why the last one of a library stopped by itself, until it goes on.
    stopped: std::sync::Mutex<HashMap<i64, &'static str>>,
    /// One song at a time; when the next one may be asked for.
    turn: tokio::sync::Mutex<Option<Instant>>,
    /// Everybody waits for the same provider: why, until when, and how many times in a row.
    wait: std::sync::Mutex<Option<(&'static str, i64)>>,
    streak: std::sync::Mutex<(u32, u32)>,
}

pub(crate) struct Run {
    stop: CancellationToken,
    /// Held while a song is linked; `true` once stopped (see `downloads::publish`).
    gate: tokio::sync::Mutex<bool>,
    song: std::sync::Mutex<Option<(String, String)>>,
}

fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A song as its file was tagged.
#[derive(Debug, Clone, Default, serde::Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Song {
    title: String,
    artist: String,
    album: String,
    album_artist: Option<String>,
    artists: Vec<String>,
    track: Option<u32>,
    disc: Option<u32>,
    date: Option<String>,
    origin: Option<String>,
    /// These are the tags it had, and not what is known of it otherwise.
    whole: bool,
    /// Since when Navidrome knew it there.
    since: Option<i64>,
}

/// A song whose file is not where it was.
#[derive(Debug, Clone)]
struct Lost {
    video: String,
    path: String,
    song: Song,
    bytes: Option<i64>,
    /// Navidrome missed it long before the rest, or never had it: perhaps the person removed it
    /// with a version that did not write that down.
    earlier: bool,
}

#[derive(Default)]
struct Survey {
    lost: Vec<Lost>,
    /// Lost too, and not from YouTube: only a copy with them brings them back.
    without: Vec<(String, String)>,
    /// Videos the person left out before.
    left: HashSet<String>,
    /// Those that were asked for and did not come back.
    failed: Vec<Lost>,
}

// ── What is missing ─────────────────────────────────────────────────────────────────────────────

/// What Navidrome says of a song, also of one whose file is missing.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Known {
    library_id: i64,
    path: String,
    title: String,
    artist: String,
    album: String,
    album_artist: String,
    track_number: u32,
    disc_number: u32,
    original_date: String,
    size: i64,
    created_at: String,
    updated_at: String,
    missing: bool,
    participants: HashMap<String, Vec<Named>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    name: String,
}

impl Known {
    fn song(&self) -> Song {
        let text = |t: &String| (!t.trim().is_empty()).then(|| t.clone());
        let artists: Vec<String> = self
            .participants
            .get("artist")
            .map(|a| a.iter().map(|n| n.name.clone()).collect())
            .unwrap_or_default();
        Song {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            album_artist: text(&self.album_artist),
            artists: if artists.len() > 1 {
                artists
            } else {
                Vec::new()
            },
            track: (self.track_number > 0).then_some(self.track_number),
            disc: (self.disc_number > 0).then_some(self.disc_number),
            date: text(&self.original_date),
            origin: None,
            whole: true,
            since: when(&self.created_at),
        }
    }
    fn missed_at(&self) -> Option<i64> {
        when(&self.updated_at)
    }
}

fn when(text: &str) -> Option<i64> {
    let at: jiff::Timestamp = text.parse().ok()?;
    Some(at.as_millisecond())
}

/// The songs of a library Navidrome misses, or those it has.
async fn known(s: &Server, library: i64, missing: bool) -> Result<Vec<Known>> {
    let token = admin::technical(s).await?;
    let what = if missing { "missing" } else { "song" };
    let mut all = Vec::new();
    for page in 0.. {
        let (from, to) = (page * PAGE, (page + 1) * PAGE);
        let path = format!("api/{what}?library_id={library}&_start={from}&_end={to}&_sort=id");
        let auth = navidrome::Auth::Bearer(&token);
        let rows: Option<Vec<Known>> =
            navidrome::call(s, reqwest::Method::GET, &path, auth, None).await?;
        let rows = rows.unwrap_or_default();
        let last = rows.len() < PAGE;
        all.extend(
            rows.into_iter()
                .filter(|k| k.library_id == library && k.missing == missing),
        );
        if last {
            break;
        }
    }
    Ok(all)
}

/// The videos this library was given, each with the paths it was put in.
type Videos = BTreeMap<String, Vec<String>>;

fn videos(c: &rusqlite::Connection, library: i64) -> rusqlite::Result<Videos> {
    let mut all = Videos::new();
    let mut q = c.prepare(
        "SELECT substr(source,9),path FROM publication_intents
         WHERE library_id=? AND source LIKE 'youtube:%' ORDER BY created_at_ms",
    )?;
    let rows = q.query_map([library], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (video, path) = row?;
        if downloads::valid_video(&video) {
            all.entry(video).or_default().push(path);
        }
    }
    Ok(all)
}

/// Those with none of their files. One that cannot be looked at is not taken for lost.
fn absent(root: &Path, videos: Videos) -> Videos {
    let there = |path: &String| files::private_file_exists(root, path).unwrap_or(true);
    videos
        .into_iter()
        .filter(|(_, paths)| !paths.iter().any(there))
        .collect()
}

/// What Requiem itself remembers of a song, for one Navidrome does not.
fn remembered(
    c: &rusqlite::Connection,
    library: i64,
    video: &str,
) -> rusqlite::Result<(Song, Option<i64>)> {
    let named = c
        .query_row(
            "SELECT title,artist FROM song_videos WHERE library_id=? AND video_id=?",
            params![library, video],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let saved = c
        .query_row(
            "SELECT d.origin,d.file_size_bytes,coalesce(r.title,''),coalesce(r.artist_credit,''),coalesce(r.album,'')
             FROM downloads d LEFT JOIN track_reports r ON r.id=d.report_id
             WHERE d.library_id=? AND d.video_id=? ORDER BY d.id DESC LIMIT 1",
            params![library, video],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let mut song = Song::default();
    let mut bytes = None;
    if let Some((origin, size, title, artist, album)) = saved {
        (song.origin, bytes) = (Some(origin), size);
        (song.title, song.artist, song.album) = (title, artist, album);
    }
    if let Some((title, artist)) = named {
        (song.title, song.artist) = (title, artist);
    }
    Ok((song, bytes))
}

/// `Artist/Artist - Title [0123…].m4a`, when nobody remembers more.
fn from_path(path: &str) -> (String, String) {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let name = name.rsplit_once(" [").map_or(name, |(name, _)| name);
    let artist = folder.rsplit('/').next().unwrap_or("");
    let title = name
        .strip_prefix(artist)
        .and_then(|t| t.strip_prefix(" - "))
        .unwrap_or(name);
    (title.to_owned(), artist.to_owned())
}

/// The fixed part of the name `files::link_shared` gives: a song somebody else's playlist brought.
fn shared_mark(video: &str, suffix: &str) -> String {
    use sha2::{Digest, Sha256};
    let stored = format!("{}.{suffix}", files::store_key("youtube", video));
    let hex: String = Sha256::digest(stored.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("[{hex}].{suffix}")
}

async fn survey(s: &App, owned: &Owned) -> Result<Survey> {
    let (library, root) = (owned.local_id, owned.root.clone());
    let (mine, everybody, left, tried) = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare(
                "SELECT DISTINCT substr(source,9) FROM publication_intents WHERE source LIKE 'youtube:%'",
            )?;
            let everybody = q
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((
                videos(c, library)?,
                everybody,
                asked(c, library, &["left"])?,
                asked(c, library, &["failed", "gone"])?,
            ))
        })?
        .await?;
    let given: HashSet<String> = mine.values().flatten().cloned().collect();
    let missed = known(s, owned.navidrome_id, true).await?;
    // Until it looks at the folder again, and while the whole library is empty, Navidrome still
    // believes that a lost song is there.
    let believed = known(s, owned.navidrome_id, false).await?;
    let (gone, believed) = blocking(move || {
        let there = |k: &Known| files::private_file_exists(&root, &k.path).unwrap_or(true);
        let believed: Vec<Known> = believed.into_iter().filter(|k| !there(k)).collect();
        Ok((absent(&root, mine), believed))
    })
    .await?;
    let latest = missed.iter().filter_map(Known::missed_at).max();
    let earlier = |k: &Known| {
        let at = k.missed_at().zip(latest);
        at.is_some_and(|(at, latest)| at < latest - EARLIER_MS)
    };
    let missed: HashMap<&str, &Known> = missed.iter().map(|k| (k.path.as_str(), k)).collect();
    let believed: HashMap<&str, &Known> = believed.iter().map(|k| (k.path.as_str(), k)).collect();

    let mut marks = HashMap::new();
    for video in &everybody {
        for suffix in ["m4a", "webm", "opus", "mp3"] {
            marks.insert(shared_mark(video, suffix), video);
        }
    }
    let mut lost = Vec::new();
    let mut without = Vec::new();
    let mut found = 0;
    for (video, paths) in &gone {
        // The latest place Navidrome knows; a song saved twice had two.
        let place = |from: &HashMap<&str, &Known>| {
            let known = paths.iter().filter(|p| from.contains_key(p.as_str()));
            known.max_by_key(|p| from[p.as_str()].missed_at()).cloned()
        };
        let (path, known, earlier) = if let Some(path) = place(&believed) {
            let known = believed[path.as_str()];
            (path, Some(known), false)
        } else if let Some(path) = place(&missed) {
            let known = missed[path.as_str()];
            (path, Some(known), earlier(known))
        } else {
            (paths.last().cloned().unwrap_or_default(), None, true)
        };
        found += usize::from(known.is_some());
        lost.push(Lost {
            video: video.clone(),
            path,
            song: known.map(Known::song).unwrap_or_default(),
            bytes: known.map(|k| k.size).filter(|b| *b > 0),
            earlier,
        });
    }
    // Navidrome without its own memory says nothing about who removed what.
    if found * 2 < lost.len() {
        lost.iter_mut().for_each(|l| l.earlier = false);
    }
    let named: HashSet<String> = lost.iter().map(|l| l.video.clone()).collect();
    let just = missed.iter().filter(|(_, known)| !earlier(known));
    for (path, known) in just.chain(&believed) {
        if given.contains(*path) {
            continue;
        }
        let mark = path.rfind('[').map(|at| &path[at..]);
        match mark.and_then(|m| marks.get(m)) {
            Some(video) if !named.contains(*video) => lost.push(Lost {
                video: (*video).clone(),
                path: (*path).to_owned(),
                song: known.song(),
                bytes: (known.size > 0).then_some(known.size),
                earlier: false,
            }),
            Some(_) => {}
            None => without.push((known.title.clone(), known.artist.clone())),
        }
    }
    // Those that did not come back are in the other list.
    let (failed, mut lost): (Vec<Lost>, Vec<Lost>) =
        lost.into_iter().partition(|l| tried.contains(&l.video));
    let asked: Vec<(usize, String)> = lost.iter().map(|l| l.video.clone()).enumerate().collect();
    let more = s
        .store
        .facts
        .read(move |c| {
            asked
                .into_iter()
                .map(|(i, video)| Ok((i, remembered(c, library, &video)?)))
                .collect::<requiem_store::Result<Vec<_>>>()
        })?
        .await?;
    for (i, (song, bytes)) in more {
        let l = &mut lost[i];
        l.bytes = l.bytes.or(bytes);
        if l.song.whole {
            l.song.origin = song.origin;
        } else {
            l.song = song;
        }
        if l.song.title.trim().is_empty() || l.song.artist.trim().is_empty() {
            let (title, artist) = from_path(&l.path);
            l.song = Song {
                title,
                artist,
                ..Song::default()
            };
        }
    }
    // An album's songs together, and Navidrome scans few folders at a time.
    lost.sort_by(|a, b| a.path.cmp(&b.path));
    without.sort();
    Ok(Survey {
        lost,
        without,
        left,
        failed,
    })
}

/// The lost videos a person was told about, by what became of them.
fn asked(
    c: &rusqlite::Connection,
    library: i64,
    states: &[&str],
) -> rusqlite::Result<HashSet<String>> {
    c.prepare(
        "SELECT lost_video FROM recoveries
         WHERE library_id=? AND state IN (SELECT value FROM json_each(?))",
    )?
    .query_map(params![library, json!(states).to_string()], |r| r.get(0))?
    .collect()
}

/// What everybody else lost in the same accident, by video.
async fn elsewhere(s: &App, library: i64) -> Result<HashMap<String, Vec<Place>>> {
    let music = s.config.music.clone();
    let others = s
        .store
        .facts
        .read(move |c| {
            Ok(c.prepare(
                "SELECT l.id,l.navidrome_library_id,a.navidrome_user_id FROM accounts a
                 JOIN account_libraries o ON o.account_id=a.id AND o.access='owner'
                 JOIN libraries l ON l.id=o.library_id AND l.managed=1
                 WHERE l.id<>? AND a.navidrome_user_id IS NOT NULL",
            )?
            .query_map([library], |r| {
                Ok(Owned {
                    local_id: r.get(0)?,
                    navidrome_id: r.get(1)?,
                    root: music.join(r.get::<_, String>(2)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
        })?
        .await?;
    let mut all: HashMap<String, Vec<Place>> = HashMap::new();
    for owned in others {
        let found = survey(s, &owned).await?;
        for l in found.lost.into_iter().chain(found.failed) {
            if !l.earlier {
                all.entry(l.video).or_default().push(Place {
                    library: owned.local_id,
                    navidrome: owned.navidrome_id,
                    root: owned.root.clone(),
                    path: l.path,
                    since: l.song.since,
                });
            }
        }
    }
    Ok(all)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|_| unavailable("the music folder cannot be read"))
}

/// Nothing of anybody's in the music folder and nothing in this library: lost, or on a disk that is
/// not mounted.
fn nothing_there(music: &Path, root: &Path) -> bool {
    let empty = |p: &Path| std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_none());
    (!root.exists() || empty(root))
        && (!music.join(files::STORE).exists() || empty(&music.join(files::STORE)))
}

/// What the music folder is on: another number, and it is another disk.
fn disk(music: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(music).map(|m| (m.dev(), m.ino()))
}

// ── Routes ──────────────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Rows {
    waiting: i64,
    done: i64,
    failed: Vec<Value>,
}

fn rows(c: &rusqlite::Connection, library: i64) -> rusqlite::Result<Rows> {
    let mut all = Rows::default();
    let mut q = c.prepare(
        "SELECT video_id,state,song,reason FROM recoveries WHERE library_id=? ORDER BY position",
    )?;
    let mut found = q.query([library])?;
    while let Some(r) = found.next()? {
        let state: String = r.get(1)?;
        match state.as_str() {
            "waiting" => all.waiting += 1,
            "done" => all.done += 1,
            "failed" | "gone" => {
                let song: Song = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
                all.failed.push(json!({
                    "id": r.get::<_, String>(0)?, "title": song.title, "artist": song.artist,
                    "gone": state == "gone", "reason": r.get::<_, Option<String>>(3)?,
                }));
            }
            _ => {}
        }
    }
    Ok(all)
}

async fn answer(s: &App, owned: &Owned) -> Result<Value> {
    let library = owned.local_id;
    let run = lock(&s.library.recoveries.runs).get(&library).cloned();
    let running = run.is_some();
    let (rows, missing, total) = {
        let root = owned.root.clone();
        let (rows, mine, told) = s
            .store
            .facts
            .read(move |c| {
                let told = asked(c, library, &["left", "failed", "gone"])?;
                Ok((rows(c, library)?, videos(c, library)?, told))
            })?
            .await?;
        let total = mine.len();
        // Every file is looked at, and nobody reads this number while it works.
        let missing = if running {
            None
        } else {
            let gone = blocking(move || Ok(absent(&root, mine))).await?;
            Some(gone.keys().filter(|v| !told.contains(*v)).count())
        };
        (rows, missing, total)
    };
    let song = run.and_then(|r| lock(&r.song).clone());
    let wait = lock(&s.library.recoveries.wait)
        .filter(|(_, until)| running && *until > now_ms())
        .map(|(reason, until)| json!({"reason": reason, "until": until / 1000}));
    let stopped = lock(&s.library.recoveries.stopped).get(&library).copied();
    Ok(json!({
        "allowed": s.library.catalogue.allowed("youtube", "aaaaaaaaaaa", "persist").is_ok(),
        "state": if running { "running" } else if rows.waiting > 0 { "paused" } else { "idle" },
        "missing": missing,
        "total": total,
        "waiting": rows.waiting,
        "done": rows.done,
        "failed": rows.failed,
        "song": song.map(|(title, artist)| json!({"title": title, "artist": artist})),
        "wait": wait,
        "stopped": stopped.filter(|_| !running),
        // What one takes with its pause, in seconds.
        "each": PAUSE.as_secs() * 3 / 2 + 6,
    }))
}

/// GET /api/recover: how it goes, and how many are missing.
pub(super) async fn state(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    Ok(Json(answer(&s, &owned).await?))
}

/// GET /api/recover/songs: the whole list, before starting.
pub(super) async fn songs(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    let found = survey(&s, &owned).await?;
    let (music, root) = (s.config.music.clone(), owned.root.clone());
    let empty = blocking(move || Ok(nothing_there(&music, &root))).await?;
    still_valid(&s, &p).await?;
    let list: Vec<Value> = found
        .lost
        .iter()
        .map(|l| {
            json!({
                "id": l.video, "title": l.song.title, "artist": l.song.artist, "album": l.song.album,
                "bytes": l.bytes.unwrap_or(USUAL_BYTES), "earlier": l.earlier,
                "left": found.left.contains(&l.video),
            })
        })
        .collect();
    let without: Vec<Value> = found
        .without
        .iter()
        .map(|(title, artist)| json!({"title": title, "artist": artist}))
        .collect();
    Ok(Json(
        json!({"songs": list, "without": without, "empty": empty}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    /// Videos the person does not want back.
    #[serde(default)]
    leave: Vec<String>,
    /// They know that the music folder is empty, and that its disk is the right one.
    #[serde(default)]
    empty: bool,
}

/// POST /api/recover: brings back what is missing, but for what the person leaves out.
pub(super) async fn start(
    State(s): State<App>,
    headers: HeaderMap,
    Json(choice): Json<Choice>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    s.library
        .catalogue
        .allowed("youtube", "aaaaaaaaaaa", "persist")?;
    if lock(&s.library.recoveries.runs).contains_key(&owned.local_id) {
        return Err(conflict("songs are already being recovered"));
    }
    let found = survey(&s, &owned).await?;
    let (music, root, empty) = (s.config.music.clone(), owned.root.clone(), choice.empty);
    let refused = blocking(move || {
        if !empty && nothing_there(&music, &root) {
            return Ok(true);
        }
        files::directory(&root, true)?;
        Ok(false)
    })
    .await?;
    if refused {
        return Err(conflict("the music folder is empty"));
    }
    still_valid(&s, &p).await?;
    let leave: HashSet<String> = choice.leave.into_iter().collect();
    let library = owned.local_id;
    s.store
        .facts
        .write(move |c| {
            let still: Vec<&String> = found.failed.iter().map(|l| &l.video).collect();
            let still = json!(still).to_string();
            c.execute(
                "DELETE FROM recoveries WHERE library_id=? AND NOT (state IN ('failed','gone')
                 AND lost_video IN (SELECT value FROM json_each(?)))",
                params![library, still],
            )?;
            let mut add = c.prepare(
                "INSERT INTO recoveries(library_id,video_id,lost_video,path,state,song,position,updated_at_ms)
                 VALUES(?,?,?,?,?,?,?,?)",
            )?;
            for (position, l) in (0i64..).zip(&found.lost) {
                let state = if leave.contains(&l.video) {
                    "left"
                } else {
                    "waiting"
                };
                let song = json!(l.song).to_string();
                add.execute(params![
                    library,
                    l.video,
                    l.video,
                    l.path,
                    state,
                    song,
                    position,
                    now_ms()
                ])?;
            }
            Ok(())
        })?
        .await?;
    spawn(&s, p, grant, &owned);
    Ok(Json(answer(&s, &owned).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Go {
    on: bool,
}

/// PUT /api/recover: stops after the song in hand, or goes on, also with those that failed.
pub(super) async fn go_on(
    State(s): State<App>,
    headers: HeaderMap,
    Json(Go { on }): Json<Go>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    let library = owned.local_id;
    if on {
        s.library
            .catalogue
            .allowed("youtube", "aaaaaaaaaaa", "persist")?;
        s.store
            .facts
            .write(move |c| {
                c.execute(
                    "UPDATE recoveries SET state='waiting',reason=NULL,updated_at_ms=?
                     WHERE library_id=? AND state='failed'",
                    params![now_ms(), library],
                )?;
                Ok(())
            })?
            .await?;
        spawn(&s, p, grant, &owned);
    } else {
        let run = lock(&s.library.recoveries.runs).get(&library).cloned();
        if let Some(run) = run {
            *run.gate.lock().await = true;
            run.stop.cancel();
            lock(&s.library.recoveries.runs).remove(&library);
        }
    }
    Ok(Json(answer(&s, &owned).await?))
}

fn no_song() -> ApiError {
    not_found("song not found")
}

/// A song that failed, by the video it came from.
async fn failed(s: &App, library: i64, video: &str) -> Result<()> {
    let video = video.to_owned();
    let there = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM recoveries WHERE library_id=? AND video_id=? AND state IN ('failed','gone'))",
                params![library, video],
                |r| r.get::<_, bool>(0),
            )?)
        })?
        .await?;
    if there { Ok(()) } else { Err(no_song()) }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Other {
    with: String,
}

/// POST /api/recover/{video}: the person chose another video for a song that cannot be had. It
/// goes to the same place, so the song is still the same one in their playlists.
pub(super) async fn replace(
    State(s): State<App>,
    UrlPath(video): UrlPath<String>,
    headers: HeaderMap,
    Json(Other { with }): Json<Other>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    if !downloads::valid_video(&with) {
        return Err(invalid());
    }
    s.library.catalogue.allowed("youtube", &with, "persist")?;
    failed(&s, owned.local_id, &video).await?;
    sources::require_unpublished(&s, &owned, format!("youtube:{with}")).await?;
    let library = owned.local_id;
    let taken = s
        .store
        .facts
        .write(move |c| {
            Ok(c.execute(
                "UPDATE OR IGNORE recoveries SET video_id=?,state='waiting',reason=NULL,updated_at_ms=?
                 WHERE library_id=? AND video_id=? AND state IN ('failed','gone')",
                params![with, now_ms(), library, video],
            )?)
        })?
        .await?
        == 0;
    if taken {
        return Err(conflict("that recording is already in the list"));
    }
    spawn(&s, p, grant, &owned);
    Ok(Json(answer(&s, &owned).await?))
}

/// DELETE /api/recover/{video}: the person gives up on a song that cannot be had.
pub(super) async fn leave(
    State(s): State<App>,
    UrlPath(video): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let owned = require_library(&s, &p, &grant).await?;
    failed(&s, owned.local_id, &video).await?;
    let library = owned.local_id;
    s.store
        .facts
        .write(move |c| {
            c.execute(
                "UPDATE recoveries SET state='left',reason=NULL,updated_at_ms=? WHERE library_id=? AND video_id=?",
                params![now_ms(), library, video],
            )?;
            Ok(())
        })?
        .await?;
    Ok(Json(answer(&s, &owned).await?))
}

// ── The work ────────────────────────────────────────────────────────────────────────────────────

/// Goes on with what waits. Already going on, it will find it.
fn spawn(s: &App, p: session::Principal, grant: Credential, owned: &Owned) {
    let library = owned.local_id;
    let run = Arc::new(Run {
        stop: CancellationToken::new(),
        gate: tokio::sync::Mutex::new(false),
        song: std::sync::Mutex::default(),
    });
    {
        let mut runs = lock(&s.library.recoveries.runs);
        if runs.contains_key(&library) {
            return;
        }
        runs.insert(library, run.clone());
        lock(&s.library.recoveries.stopped).remove(&library);
    }
    let s = s.clone();
    tokio::spawn(async move {
        // In its own task, so that not even a panic leaves it marked as running.
        let (server, mine) = (s.clone(), run.clone());
        let why =
            tokio::spawn(async move { work(&server, &p, &grant, library, &mine).await }).await;
        let why = why.unwrap_or_else(|_| {
            eprintln!("the recovery of a library's songs stopped by mistake");
            Some("error")
        });
        let mut runs = lock(&s.library.recoveries.runs);
        // Stopped by the person and started again meanwhile, the place is another's.
        if runs.get(&library).is_some_and(|r| Arc::ptr_eq(r, &run)) {
            runs.remove(&library);
            if let Some(why) = why {
                lock(&s.library.recoveries.stopped).insert(library, why);
            }
        }
    });
}

struct Row {
    video: String,
    /// The one it came from, which others may have too.
    lost: String,
    path: String,
    song: Song,
    tries: u8,
}

async fn waiting(s: &App, library: i64) -> Result<VecDeque<Row>> {
    Ok(s.store
        .facts
        .read(move |c| {
            let mut q = c.prepare(
                "SELECT video_id,path,song,lost_video FROM recoveries WHERE library_id=? AND state='waiting' ORDER BY position",
            )?;
            let rows = q
                .query_map([library], |r| {
                    Ok(Row {
                        video: r.get(0)?,
                        path: r.get(1)?,
                        song: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                        lost: r.get(3)?,
                        tries: 0,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })?
        .await?)
}

/// Until there is nothing left, somebody stops it, or something only a person can settle: why.
async fn work(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    library: i64,
    run: &Run,
) -> Option<&'static str> {
    let music = s.config.music.clone();
    let here = disk(&music).ok();
    let Ok(others) = elsewhere(s, library).await else {
        return Some("error");
    };
    let mut back = Vec::new();
    let why = loop {
        let mut list = match waiting(s, library).await {
            Ok(list) => list,
            Err(_) => break Some("error"),
        };
        if list.is_empty() {
            break None;
        }
        let why = loop {
            let Some(row) = list.pop_front() else {
                break None;
            };
            if here.is_none() || disk(&music).ok() != here {
                break Some("disk");
            }
            let places = others.get(&row.lost).map(Vec::as_slice).unwrap_or_default();
            match one(s, p, grant, library, run, row, places).await {
                Done::Back { targets, fetched } => {
                    back.extend(targets);
                    // After asking YouTube there is time to spare, and the person sees it at once.
                    if fetched {
                        show(s, std::mem::take(&mut back)).await;
                    }
                }
                Done::Later(row) => list.push_back(row),
                Done::Settled => {}
                Done::Stop(why) => break Some(why),
            }
            if back.len() >= SCAN_EACH {
                show(s, std::mem::take(&mut back)).await;
            }
        };
        if why.is_some() {
            break why;
        }
    };
    show(s, back).await;
    // The person stopped it: nothing to explain.
    why.filter(|w| !w.is_empty())
}

/// Navidrome looks at the folders where there are songs again.
async fn show(s: &App, mut targets: Vec<String>) {
    targets.sort();
    targets.dedup();
    if !targets.is_empty()
        && let Ok(who) = admin::technical_grant(s).await
    {
        scan::settle_as(s, &who, &targets, SCAN).await;
    }
}

#[expect(clippy::large_enum_variant, reason = "one at a time")]
enum Done {
    /// The folders to scan, and whether YouTube was asked for it.
    Back {
        targets: Vec<String>,
        fetched: bool,
    },
    Later(Row),
    Settled,
    Stop(&'static str),
}

async fn one(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    library: i64,
    run: &Run,
    row: Row,
    others: &[Place],
) -> Done {
    let all = &s.library.recoveries;
    let mut turn = tokio::select! {
        turn = all.turn.lock() => turn,
        () = run.stop.cancelled() => return Done::Stop(""),
    };
    if let Some(next) = *turn {
        tokio::select! {
            () = tokio::time::sleep_until(next) => {}
            () = run.stop.cancelled() => return Done::Stop(""),
        }
    }
    *lock(&all.wait) = None;
    *lock(&run.song) = Some((row.song.title.clone(), row.song.artist.clone()));
    let order = order(&row, others);
    let asked = tokio::select! {
        asked = downloads::publish(s, p, grant, &order, &run.gate, None) => asked,
        () = run.stop.cancelled() => Err(Stop::Cancelled),
    };
    *lock(&run.song) = None;
    let after = |wait: Duration| Some(Instant::now() + wait);
    if !matches!(
        &asked,
        Ok(Published { fetched: false, .. }) | Err(Stop::Refused(_))
    ) {
        *turn = after(PAUSE + PAUSE.mul_f64(f64::from(chance()) / 255.0));
    }
    // What everybody waits for, twice as long each time in a row.
    let pause = |reason: &'static str, first: Duration, times: u32| {
        let wait = (first * 2u32.pow(times.min(8))).min(LONGEST);
        let until = now_ms() + i64::try_from(wait.as_millis()).unwrap_or(i64::MAX);
        *lock(&all.wait) = Some((reason, until));
        after(wait)
    };
    match asked {
        Ok(published) => {
            *lock(&all.streak) = (0, 0);
            if settle(s, library, &row, "done", None, Some((&published, others)))
                .await
                .is_err()
            {
                return Done::Stop("error");
            }
            let owned = &published.owned;
            let mine = owned.root.join(&published.folder);
            let mine = scan::scan_target(owned.navidrome_id, &owned.root, &mine);
            let theirs = others.iter().filter_map(|at| {
                let folder = at.root.join(Path::new(&at.path).parent()?);
                scan::scan_target(at.navidrome, &at.root, &folder)
            });
            Done::Back {
                targets: mine.into_iter().chain(theirs).collect(),
                fetched: published.fetched,
            }
        }
        Err(Stop::Cancelled) => Done::Stop(""),
        Err(Stop::Gone(reason)) => {
            *lock(&all.streak) = (0, 0);
            keep(s, library, &row, "gone", reason).await
        }
        Err(Stop::Failed(reason)) if reason == "library storage limit reached" => {
            Done::Stop("space")
        }
        Err(Stop::Transient(_)) if s.streams.pause_left().is_some() => {
            let times = {
                let mut streak = lock(&all.streak);
                streak.0 += 1;
                streak.0 - 1
            };
            *turn = pause("limited", LIMITED, times);
            Done::Later(row)
        }
        // The provider, the network or the helper: it is nothing of this song, or that is not known.
        Err(Stop::Transient(reason)) => again(s, library, row, reason, &mut turn, pause).await,
        Err(Stop::Failed(reason)) if reason == "download unavailable" => {
            again(s, library, row, reason, &mut turn, pause).await
        }
        Err(Stop::Failed(reason)) => keep(s, library, &row, "failed", reason).await,
        Err(Stop::Refused(e)) => match e.status() {
            StatusCode::UNAUTHORIZED => Done::Stop("session"),
            StatusCode::FORBIDDEN => Done::Stop("permission"),
            // Back already, or being saved this very moment.
            StatusCode::CONFLICT => match back_already(s, p, grant, &row.video).await {
                Ok(true) => match settle(s, library, &row, "done", None, None).await {
                    Ok(()) => Done::Settled,
                    Err(_) => Done::Stop("error"),
                },
                _ => {
                    *turn = after(PAUSE);
                    Done::Later(row)
                }
            },
            // Navidrome does not answer: nothing of this song.
            _ => {
                let times = {
                    let mut streak = lock(&all.streak);
                    streak.1 += 1;
                    streak.1 - 1
                };
                *turn = pause("library", LIBRARY, times);
                Done::Later(row)
            }
        },
    }
}

async fn back_already(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    video: &str,
) -> Result<bool> {
    let owned = require_library(s, p, grant).await?;
    let source = format!("youtube:{video}");
    match sources::require_unpublished(s, &owned, source).await {
        Ok(()) => Ok(false),
        Err(e) if e.status() == StatusCode::CONFLICT => Ok(true),
        Err(e) => Err(e),
    }
}

async fn again(
    s: &App,
    library: i64,
    mut row: Row,
    reason: String,
    turn: &mut Option<Instant>,
    pause: impl Fn(&'static str, Duration, u32) -> Option<Instant>,
) -> Done {
    let times = {
        let mut streak = lock(&s.library.recoveries.streak);
        streak.1 += 1;
        streak.1
    };
    if times >= 2 {
        *turn = pause("silent", SILENT, times - 2);
    }
    row.tries += 1;
    if row.tries < TRIES {
        return Done::Later(row);
    }
    keep(s, library, &row, "failed", reason).await
}

async fn keep(s: &App, library: i64, row: &Row, state: &'static str, reason: String) -> Done {
    match settle(s, library, row, state, Some(reason), None).await {
        Ok(()) => Done::Settled,
        Err(_) => Done::Stop("error"),
    }
}

/// How a song ended.
async fn settle(
    s: &App,
    library: i64,
    row: &Row,
    state: &'static str,
    reason: Option<String>,
    published: Option<(&Published, &[Place])>,
) -> Result<()> {
    let (video, lost) = (row.video.clone(), row.lost.clone());
    // Each place it came back to: the old path, and the one of now.
    let mut places = Vec::new();
    if let Some((mine, others)) = published {
        places.push((library, row.path.clone(), mine.path.clone()));
        let suffix = mine.path.rsplit_once('.').map_or("", |(_, s)| s);
        places.extend(others.iter().map(|at| {
            let stem = at.path.rsplit_once('.').map_or(&*at.path, |(stem, _)| stem);
            (at.library, at.path.clone(), format!("{stem}.{suffix}"))
        }));
    }
    s.store
        .facts
        .write(move |c| {
            c.execute(
                "UPDATE recoveries SET state=?,reason=?,updated_at_ms=? WHERE library_id=? AND video_id=?",
                params![state, reason, now_ms(), library, video],
            )?;
            for (at, old, path) in places {
                // The place has one origin: the video the person chose instead, or the other format.
                c.execute(
                    "DELETE FROM publication_intents WHERE library_id=? AND path IN (?,?)
                     AND NOT (path=? AND source='youtube:'||?)",
                    params![at, old, path, path, video],
                )?;
                c.execute(
                    "UPDATE recoveries SET state='done',reason=NULL,updated_at_ms=? WHERE library_id=? AND lost_video=?",
                    params![now_ms(), at, lost],
                )?;
            }
            Ok(())
        })?
        .await?;
    Ok(())
}

fn order(row: &Row, others: &[Place]) -> Order {
    let song = &row.song;
    let mut others = others.to_vec();
    others.sort_by_key(|at| at.since);
    let tags = song.whole.then(|| tag::Tags {
        artist: song.artist.clone(),
        title: song.title.clone(),
        album: song.album.clone(),
        album_artist: song.album_artist.clone(),
        artists: song.artists.clone(),
        track: song.track,
        disc: song.disc,
        date: song.date.clone(),
        cover: None,
    });
    Order {
        video: row.video.clone(),
        artist: song.artist.clone(),
        title: song.title.clone(),
        album: song.album.clone(),
        origin: song
            .origin
            .clone()
            .unwrap_or_else(|| "youtube_music".into()),
        back: Some(Back {
            path: row.path.clone(),
            tags,
            since: song.since,
            others,
        }),
        ..Order::default()
    }
}

/// So that the requests do not come like a clock.
fn chance() -> u8 {
    let mut byte = [0u8; 1];
    let _ = getrandom::fill(&mut byte);
    byte[0]
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn a_path_says_who_sings_what() {
        let of = |p: &str| from_path(p);
        assert_eq!(
            of("Ola Lenta/Ola Lenta - Brisa (en vivo) [0123].m4a"),
            ("Brisa (en vivo)".into(), "Ola Lenta".into())
        );
        assert_eq!(
            of("Ola Lenta/Brisa.m4a"),
            ("Brisa".into(), "Ola Lenta".into())
        );
        assert_eq!(of("Brisa.m4a"), ("Brisa".into(), String::new()));
    }

    #[test]
    fn the_name_of_a_shared_song_says_its_video() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().canonicalize().unwrap();
        let bruno = music.join("u-bruno");
        std::fs::create_dir_all(&bruno).unwrap();
        let staged = music.join("x.m4a");
        std::fs::write(&staged, b"audio").unwrap();
        let key = files::store_key("youtube", "abcdefghijk");
        let (stored, _) = files::store_copy(&music, &staged, &key).unwrap();
        let name = files::link_shared(&music, &bruno, &stored, "Ola", "Ola - Brisa").unwrap();
        assert!(name.ends_with(&shared_mark("abcdefghijk", "m4a")), "{name}");
    }
}
