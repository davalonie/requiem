//! The import worker and the person's choices (0.X `_run_import`, `decide`, `attach_existing`).
//!
//! The worker goes through the positions in order: the library first (one lookup at a time, so
//! Navidrome sees them in playlist order), then the provider (two searches at a time per import),
//! then the audio (two downloads per import, inside the three slots shared with single downloads).
//! Downloaded songs wait for Navidrome's index; then the playlist is written once. A choice taken
//! while it runs is picked up before it stops.
use super::*;
use crate::helper::Priority;
use crate::library::downloads::{Order, Stop};
use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use requiem_engine::matching::{self, Recording};
use std::collections::HashSet;
use std::time::{Duration, Instant};

const SLOTS: usize = 2;
const RETRY_BACKOFF: Duration = Duration::from_secs(3);
/// Navidrome may index a new file a little later than its scan says.
const RECHECKS: [u64; 4] = [3, 6, 12, 24];
const SEARCH_DEADLINE: Duration = Duration::from_secs(60);
/// Songs downloaded close together go into the playlist together: the first at once, then at
/// most one scan and playlist write per interval while the import goes on.
const PUBLISH_EVERY: Duration = Duration::from_secs(10);
/// How long an import that only finds songs of the library gathers them before the first batch.
const FOUND_FIRST: Duration = Duration::from_secs(3);
/// Positions open ahead of the library lookup, which goes one at a time. Each asks the database
/// before its turn: a whole playlist at once filled its queue, and songs failed for it.
const AHEAD: usize = 16;
/// A download that failed after its retry is tried once more after the others, without searching
/// again (YouTube often refuses a video for a moment).
const RETRY_LATER: Duration = Duration::from_secs(5);
const SCAN_WAIT: Duration = Duration::from_secs(30);
/// 0.X's acoustic comparison needs an operator-provided reference manifest; 1.0 has none, so every
/// position reports what 0.X reported without one.
fn no_reference() -> Value {
    json!({"status": "no_reference", "method": "complete-pcm-v1", "compared": 0,
           "selected": null, "network_bytes": 0})
}

/// Why a step of the worker stopped.
pub(crate) enum Halt {
    Cancelled,
    /// An answer with a status: a permission, the session, a conflict.
    Refused(ApiError),
    /// Anything else: a provider or the library could not answer.
    Failed,
    /// The recording can no longer be had: it is not tried again on its own.
    Gone,
}
impl From<ApiError> for Halt {
    fn from(e: ApiError) -> Self {
        Halt::Refused(e)
    }
}
impl From<requiem_store::StoreError> for Halt {
    fn from(_: requiem_store::StoreError) -> Self {
        Halt::Failed
    }
}
type Step<T> = std::result::Result<T, Halt>;

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}
fn add_timing(timings: &mut Map<String, Value>, name: &str, seconds: f64) {
    let before = timings.get(name).and_then(Value::as_f64).unwrap_or(0.0);
    timings.insert(name.into(), json!(round6(before + seconds)));
}

/// Turns in position order: Navidrome sees the library lookups of a round in playlist order, as
/// 0.X's did, while searches and downloads of other positions go on.
#[derive(Default)]
struct Turns {
    next: std::sync::Mutex<usize>,
    changed: tokio::sync::Notify,
}
impl Turns {
    fn current(&self) -> std::sync::MutexGuard<'_, usize> {
        self.next.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn reset(&self) {
        *self.current() = 0;
    }
    async fn enter(&self, ticket: usize) -> Turn<'_> {
        loop {
            // Registered before the check, so a turn passed meanwhile still wakes it.
            let changed = self.changed.notified();
            if *self.current() == ticket {
                return Turn { turns: self };
            }
            changed.await;
        }
    }
}
/// Held during one lookup; the next position's turn starts when it is dropped.
struct Turn<'a> {
    turns: &'a Turns,
}
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.turns.current() += 1;
        self.turns.changed.notify_waiters();
    }
}

struct Worker {
    /// The import's public id and its batch, for the batch's queue when it stops.
    public: [u8; 16],
    batch: Option<i64>,
    s: App,
    p: session::Principal,
    grant: Credential,
    job: i64,
    name: String,
    run: Arc<Run>,
    /// It waited for its turn: the access its request checked is checked again.
    waited: bool,
    header: std::sync::Mutex<Header>,
    /// Library lookups one at a time, in position order.
    turns: Turns,
    /// The same for the lookups of downloaded songs while the round goes on.
    index_turns: Turns,
    /// Library folders that received a song: scans look there only.
    targets: std::sync::Mutex<std::collections::BTreeSet<String>>,
    /// A song was found or downloaded, or the round ended.
    published: tokio::sync::Notify,
    /// A song was downloaded.
    fetched: std::sync::atomic::AtomicBool,
    round_over: std::sync::atomic::AtomicBool,
    searches: tokio::sync::Semaphore,
    downloads: tokio::sync::Semaphore,
    /// One download at a time of each recording: a playlist may hold a song more than once.
    recordings: std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// A recording as the matcher reads it, from 0.X's track keys.
pub(crate) fn recording(track: &Map<String, Value>) -> Recording {
    let text = |k: &str| source_text(track.get(k).unwrap_or(&Value::Null));
    let optional = |k: &str| {
        track
            .get(k)
            .filter(|v| super::source::truthy(v))
            .map(source_text)
    };
    Recording {
        source: text("source"),
        source_id: text("source_id"),
        title: text("title"),
        artist: text("artist"),
        album: text("album"),
        duration: track
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|d| *d != 0.0),
        isrc: optional("isrc"),
        recording_mbid: optional("recording_mbid"),
    }
}

/// 0.X's candidate: the track as the model gives it, then the score's fields.
fn candidate_json(track: &Value, scored: &matching::Scored) -> Value {
    let mut out = Map::new();
    out.insert("track".into(), track.clone());
    out.insert("score".into(), json!(scored.score));
    out.insert("reasons".into(), json!(scored.reasons));
    out.insert("title_exact".into(), json!(scored.title_exact));
    out.insert("credits".into(), json!(scored.credits.as_str()));
    out.insert("close_duration".into(), json!(scored.close_duration));
    out.insert("artist_spacing".into(), json!(scored.artist_spacing));
    out.insert(
        "artist_conjunction".into(),
        json!(scored.artist_conjunction),
    );
    out.insert("title_garbled".into(), json!(scored.title_garbled));
    if let Some(evidence) = scored.evidence {
        out.insert("evidence".into(), json!(evidence));
    }
    Value::Object(out)
}

/// What 0.X `matcher.rank` answered: candidates, the chosen track and why none was chosen.
pub(crate) struct Choice {
    pub(crate) candidates: Vec<Value>,
    pub(crate) selected: Option<Map<String, Value>>,
    pub(crate) reason: Option<&'static str>,
}
pub(crate) fn rank(wanted: &Map<String, Value>, tracks: &[catalog::Track]) -> Choice {
    let recordings: Vec<Recording> = tracks
        .iter()
        .map(|t| {
            let value = serde_json::to_value(t).unwrap_or(Value::Null);
            recording(value.as_object().unwrap_or(&Map::new()))
        })
        .collect();
    let ranked = matching::rank(&recording(wanted), &recordings);
    // The last report of a recording wins, as 0.X's dictionary did.
    let model = |r: &Recording| {
        tracks
            .iter()
            .rev()
            .find(|t| t.source.as_str() == r.source && t.source_id == r.source_id)
            .map(|t| serde_json::to_value(t).unwrap_or(Value::Null))
            .unwrap_or(Value::Null)
    };
    let candidates: Vec<Value> = ranked
        .candidates
        .iter()
        .map(|c| candidate_json(&model(&c.recording), c))
        .collect();
    let selected = ranked
        .selected
        .and_then(|i| candidates.get(i))
        .and_then(|c| c["track"].as_object().cloned());
    Choice {
        candidates,
        selected,
        reason: ranked.choice_reason,
    }
}

/// 0.X `import_search.queries`.
fn queries(track: &Map<String, Value>) -> Vec<String> {
    let text = |k: &str| source_text(track.get(k).unwrap_or(&Value::Null));
    let (artist, title) = (text("artist"), text("title"));
    let mut options = vec![format!("{artist} {title}")];
    if track.get("isrc").is_some_and(super::source::truthy) {
        options.push(text("isrc"));
    }
    if track.get("album").is_some_and(super::source::truthy) {
        options.push(format!("{title} {artist} {}", text("album")));
    }
    if artist.contains(',') {
        options.push(format!(
            "{} {title}",
            artist.split(',').next().unwrap_or("")
        ));
    }
    options.push(format!("\"{title}\" {artist}"));
    let mut unique = Vec::new();
    for o in options {
        if !unique.contains(&o) {
            unique.push(o);
        }
    }
    unique.truncate(3);
    unique
}

/// The title without what is added to it: what goes before a bracket or a dash between spaces.
fn plain_title(title: &str) -> &str {
    let end = [" (", " [", " - "]
        .iter()
        .filter_map(|mark| title.find(mark))
        .min();
    title[..end.unwrap_or(title.len())].trim()
}

/// 0.X `_real_duration`: the library reports whole seconds, cut off, so 116 means anywhere in
/// [116, 117); the instant nearest to the wanted length is used. A fractional report is exact.
fn real_duration(reported: Option<f64>, wanted: Option<f64>) -> Option<f64> {
    let reported = reported.filter(|r| *r != 0.0)?;
    match wanted.filter(|w| *w != 0.0) {
        Some(w) if reported == reported.trunc() => Some(w.max(reported).min(reported + 0.999)),
        _ => Some(reported),
    }
}

impl Worker {
    fn header(&self) -> std::sync::MutexGuard<'_, Header> {
        self.header.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 0.X `active()`: the session first, then a pause.
    async fn active(&self) -> Step<()> {
        still_valid(&self.s, &self.p).await?;
        if self.run.cancelled.load(Ordering::SeqCst) {
            return Err(Halt::Cancelled);
        }
        Ok(())
    }

    async fn save(&self, items: Vec<(Item, bool)>, order_next: Vec<i64>) -> Step<i64> {
        let header = self.header().clone();
        Ok(save(
            &self.s,
            self.job,
            Save {
                items,
                order_next,
                header: Some(header),
                bump: true,
                ..Save::default()
            },
        )
        .await?)
    }

    /// 0.X `stage`: what the import is doing now, and how long it took.
    async fn stage<T>(
        &self,
        item: Option<&mut Item>,
        name: &str,
        work: impl std::future::Future<Output = T>,
    ) -> T {
        self.header().phase = name.into();
        let begin = Instant::now();
        let out = work.await;
        let elapsed = begin.elapsed().as_secs_f64();
        add_timing(&mut self.header().timings, name, elapsed);
        if let Some(item) = item {
            item.detail.insert("stage".into(), json!(name));
            let timings = item.detail.entry("timings").or_insert_with(|| json!({}));
            if let Some(t) = timings.as_object_mut() {
                add_timing(t, name, elapsed);
            }
        }
        out
    }

    /// 0.X `find_song_id`: the library song this recording already is, judged like any candidate.
    /// A file with the ISRC asked for may write its title without «(From the film …)» or the like,
    /// so the title is then looked for without it too (#93).
    async fn lookup(&self, wanted: &Map<String, Value>) -> Step<Option<catalog::Track>> {
        let title = source_text(wanted.get("title").unwrap_or(&Value::Null));
        let found = self.lookup_title(wanted, &title).await?;
        let plain = plain_title(&title);
        if found.is_some()
            || plain.is_empty()
            || plain == title
            || !wanted.get("isrc").is_some_and(super::source::truthy)
        {
            return Ok(found);
        }
        self.lookup_title(wanted, plain).await
    }

    async fn lookup_title(
        &self,
        wanted: &Map<String, Value>,
        title: &str,
    ) -> Step<Option<catalog::Track>> {
        let answer = subsonic_answer(
            &self.s,
            &self.grant,
            "search3",
            &[
                ("query", title),
                ("songCount", "50"),
                ("artistCount", "0"),
                ("albumCount", "0"),
            ],
        )
        .await;
        let Ok(Ok(body)) = answer else {
            return Err(Halt::Failed);
        };
        let songs = body["searchResult3"]["song"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let wanted_duration = wanted.get("duration").and_then(Value::as_f64);
        let wanted_isrc = wanted.get("isrc").map(source_text).unwrap_or_default();
        let mut tracks = Vec::new();
        for song in &songs {
            let text = |k: &str, default: &str| match &song[k] {
                Value::String(t) if !t.is_empty() => json!(t),
                Value::Null => json!(default),
                Value::String(_) => json!(default),
                other => other.clone(),
            };
            // Only the same ISRC says something: a recording often has several, so a different
            // one does not mean another recording (`tests/matching`).
            let isrc = song["isrc"].as_array().and_then(|tags| {
                tags.iter().filter_map(Value::as_str).find(|tag| {
                    catalog::valid_isrc(tag)
                        && matching::isrc_key(tag) == matching::isrc_key(&wanted_isrc)
                })
            });
            let candidate = json!({
                "source": "navidrome",
                "source_id": song["id"],
                "title": text("title", "Unknown"),
                "artist": text("artist", "Unknown"),
                "album": text("album", ""),
                "duration": real_duration(song["duration"].as_f64(), wanted_duration),
                "isrc": isrc,
            });
            // A song the model refuses failed the whole lookup in 0.X.
            let track: catalog::Track =
                serde_json::from_value(candidate).map_err(|_| Halt::Failed)?;
            tracks.push(track);
        }
        let choice = rank(wanted, &tracks);
        Ok(choice.selected.and_then(|chosen| {
            tracks
                .iter()
                .find(|t| Some(t.source_id.as_str()) == chosen["source_id"].as_str())
                .cloned()
        }))
    }

    /// 0.X `import_search.resolve`: a few queries until one gives a recording to choose.
    async fn resolve(
        &self,
        track: &Map<String, Value>,
        query: Option<String>,
    ) -> Step<(Choice, Vec<Value>, u64)> {
        let mut candidates: Vec<catalog::Track> = Vec::new();
        let (mut attempts, mut errors) = (Vec::new(), 0u64);
        let mut choice = rank(track, &[]);
        let texts = match query {
            Some(q) => vec![q],
            None => queries(track),
        };
        for text in texts {
            self.active().await?;
            let raw = if self.s.config.sources.youtube.is_empty() {
                None
            } else {
                self.s
                    .helper
                    .call(
                        self.p.id,
                        Priority::Import,
                        "search",
                        json!({"query": text, "limit": 5, "source": "youtube_music"}),
                        SEARCH_DEADLINE,
                        None,
                    )
                    .await
                    .ok()
                    .and_then(|v| v.as_array().cloned())
            };
            let Some(raw) = raw else {
                errors += 1;
                attempts.push(json!({"result": "provider_error"}));
                continue;
            };
            self.active().await?;
            attempts.push(json!({"result": "ok", "count": raw.len()}));
            for r in &raw {
                let or_none = |v: &Value| {
                    if super::source::truthy(v) {
                        v.clone()
                    } else {
                        Value::Null
                    }
                };
                let artist = if super::source::truthy(&r["channel"]) {
                    r["channel"].clone()
                } else {
                    json!("Unknown")
                };
                let album = if super::source::truthy(&r["album"]) {
                    r["album"].clone()
                } else {
                    json!("")
                };
                let (Some(id), Some(title)) = (r.get("videoId"), r.get("title")) else {
                    errors += 1;
                    continue;
                };
                let model = json!({
                    "source": "youtube", "source_id": id, "title": title, "artist": artist,
                    "album": album, "duration": or_none(&r["duration"]),
                    "isrc": r.get("isrc").cloned().unwrap_or(Value::Null),
                    "recording_mbid": r.get("recording_mbid").cloned().unwrap_or(Value::Null),
                });
                match serde_json::from_value::<catalog::Track>(model) {
                    Ok(t) => candidates.push(t),
                    Err(_) => errors += 1,
                }
            }
            choice = rank(track, &candidates);
            // Chosen; or several recordings already qualify, which more queries can only add
            // to: the person chooses among these (0.X searched on).
            if choice.selected.is_some() || choice.reason == Some("multiple_compatible_sources") {
                break;
            }
        }
        Ok((choice, attempts, errors))
    }

    /// 0.X `_download_with_retry`: one more try after a transient provider failure.
    async fn download(
        &self,
        selected: &Map<String, Value>,
        track: &Map<String, Value>,
    ) -> Step<()> {
        let text = |m: &Map<String, Value>, k: &str| source_text(m.get(k).unwrap_or(&Value::Null));
        let details = track
            .get("details")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let album = [track.get("album"), selected.get("album")]
            .into_iter()
            .flatten()
            .find(|v| super::source::truthy(v))
            .map(source_text)
            .unwrap_or_else(|| "Singles".into());
        let order = Order {
            video: text(selected, "source_id"),
            artist: text(track, "artist"),
            title: text(track, "title"),
            album,
            origin: "youtube_music".into(),
            force: false,
            artists: track
                .get("artists")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            album_artist: track
                .get("album_artist")
                .and_then(Value::as_str)
                .map(str::to_owned),
            track: details
                .get("track")
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            disc: details
                .get("disc")
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            date: details
                .get("date")
                .and_then(Value::as_str)
                .map(str::to_owned),
            back: None,
        };
        for attempt in 0..2 {
            if self.run.cancelled.load(Ordering::SeqCst) {
                return Err(Halt::Cancelled);
            }
            match downloads::publish(&self.s, &self.p, &self.grant, &order, &self.run.gate, None)
                .await
            {
                Ok(published) => {
                    let root = &published.owned.root;
                    if let Some(target) = scan::scan_target(
                        published.owned.navidrome_id,
                        root,
                        &root.join(&published.folder),
                    ) {
                        self.targets
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(target);
                    }
                    return Ok(());
                }
                Err(Stop::Cancelled) => return Err(Halt::Cancelled),
                Err(Stop::Refused(e)) => return Err(Halt::Refused(e)),
                Err(Stop::Transient(_)) if attempt == 0 => {
                    let begin = Instant::now();
                    tokio::time::sleep(RETRY_BACKOFF).await;
                    add_timing(
                        &mut self.header().timings,
                        "retry_backoff",
                        begin.elapsed().as_secs_f64(),
                    );
                }
                Err(Stop::Gone(_)) => return Err(Halt::Gone),
                Err(_) => return Err(Halt::Failed),
            }
        }
        Err(Halt::Failed)
    }

    /// One position, as far as it can go now (0.X `handle`).
    async fn handle(&self, mut item: Item, ticket: usize) -> Step<()> {
        // A choice the person already made for this same source item is not asked again: the
        // recording is used as if confirmed now, without searching.
        if item.state == "pending"
            && item.selected().is_none()
            && item.decision().is_none()
            && item.detail.get("query").is_none()
            // Never an error here: the position has not taken its lookup turn yet, and the
            // positions after it wait for that turn. Without the memory it is searched as usual.
            && let Ok(Some(chosen)) = self.remembered(item.report).await
        {
            item.detail.insert("selected".into(), Value::Object(chosen));
            item.detail.insert("decision".into(), json!("confirmed"));
            item.detail.insert("remembered".into(), json!(true));
        }
        item.detail.remove("gone");
        let track = item.wanted().clone();
        let mut searched = false;
        let outcome = self.process(&mut item, &track, &mut searched, ticket).await;
        match outcome {
            Ok(()) => {}
            Err(Halt::Cancelled) => self.run.cancelled.store(true, Ordering::SeqCst),
            Err(Halt::Refused(e)) => {
                let status = e.status();
                let denied = matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
                if denied {
                    self.run.cancelled.store(true, Ordering::SeqCst);
                }
                if status == StatusCode::CONFLICT
                    && e.2
                        .as_deref()
                        .is_some_and(|d| d.contains("recording already saved"))
                {
                    item.state = "indexing".into();
                    item.outcome = Some("downloaded".into());
                } else {
                    item.state = "download_failed".into();
                    item.reason = Some(
                        if denied {
                            "permission"
                        } else {
                            "service_unavailable"
                        }
                        .into(),
                    );
                }
            }
            Err(stopped @ (Halt::Failed | Halt::Gone)) => {
                if matches!(stopped, Halt::Gone) {
                    item.detail.insert("gone".into(), json!(true));
                }
                item.state = if item.state == "searching" {
                    "search_failed"
                } else {
                    "download_failed"
                }
                .into();
                item.reason = Some("provider_unavailable".into());
            }
        }
        let order_next =
            if FAILED.contains(&item.state.as_str()) && item.decision() == Some("confirmed") {
                vec![item.position]
            } else {
                Vec::new()
            };
        let (downloaded, found) = (item.state == "indexing", item.state == "ready");
        self.save(vec![(item, searched)], order_next).await?;
        if downloaded {
            self.fetched.store(true, Ordering::SeqCst);
        }
        if downloaded || found {
            self.published.notify_one();
        }
        Ok(())
    }

    async fn process(
        &self,
        item: &mut Item,
        track: &Map<String, Value>,
        searched: &mut bool,
        ticket: usize,
    ) -> Step<()> {
        {
            let turn = self.turns.enter(ticket).await;
            let _slot = self.searches.acquire().await.map_err(|_| Halt::Failed)?;
            self.active().await?;
            let existing = self
                .stage(Some(item), "library_lookup", self.lookup(track))
                .await;
            drop(turn);
            let existing = existing?;
            self.active().await?;
            if let Some(song) = existing {
                item.state = "ready".into();
                item.song = Some(song.source_id.clone());
                item.song_track = Some(song);
                item.outcome.get_or_insert_with(|| "existing".into());
                return Ok(());
            }
            if item.outcome.as_deref() == Some("downloaded") {
                item.state = "indexing".into();
                return Ok(()); // published already: index again, never download again
            }
            if item.selected().is_none() {
                item.state = "searching".into();
                let query = item
                    .detail
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let (choice, attempts, errors) = self
                    .stage(Some(item), "search", self.resolve(track, query))
                    .await?;
                self.active().await?;
                *searched = true;
                item.detail
                    .insert("search_attempts".into(), json!(attempts));
                item.detail.insert("provider_errors".into(), json!(errors));
                item.candidates = choice.candidates.clone();
                item.detail
                    .insert("comparison_reason".into(), json!(choice.reason));
                item.revision += 1;
                let manual = item.detail.remove("manual_search") == Some(json!(true));
                let mut selected = if manual {
                    None
                } else {
                    choice.selected.clone()
                };
                if selected.is_none() && !manual {
                    let acoustic = self
                        .stage(Some(item), "acoustic", async { no_reference() })
                        .await;
                    selected = acoustic["selected"].as_object().cloned();
                    item.detail.insert("acoustic".into(), acoustic);
                }
                item.detail.insert(
                    "selected".into(),
                    selected.clone().map_or(Value::Null, Value::Object),
                );
                if selected.is_none() {
                    let (state, reason) = if !choice.candidates.is_empty() {
                        ("review", "ambiguous")
                    } else if errors > 0 {
                        ("search_failed", "provider_unavailable")
                    } else {
                        ("not_found", "not_found")
                    };
                    item.state = state.into();
                    item.reason = Some(reason.into());
                    return Ok(());
                }
            }
        }
        self.active().await?;
        let selected = item.selected().cloned().unwrap_or_default();
        let video = source_text(selected.get("source_id").unwrap_or(&Value::Null));
        self.s
            .library
            .catalogue
            .allowed("youtube", &video, "persist")?;
        item.state = "downloading".into();
        // The chosen recording is durable before any audio is published.
        self.save(vec![(item.clone(), *searched)], Vec::new())
            .await?;
        *searched = false;
        // Kept in the database: hundreds of positions may wait here for their download.
        item.candidates = Vec::new();
        // The second position with this recording waits for the first, and then finds it saved.
        let recording = Arc::clone(
            self.recordings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(video)
                .or_default(),
        );
        let _alone = recording.lock().await;
        let _slot = self.downloads.acquire().await.map_err(|_| Halt::Failed)?;
        self.active().await?;
        Box::pin(self.stage(Some(item), "audio_total", self.download(&selected, track))).await?;
        item.state = "indexing".into();
        item.outcome = Some("downloaded".into());
        Ok(())
    }

    async fn items(&self, which: Which) -> Step<Vec<Item>> {
        let job = self.job;
        Ok(self
            .s
            .store
            .facts
            .read(move |c| load_items(c, job, which))?
            .await?)
    }

    async fn tally(&self) -> Step<Tally> {
        let job = self.job;
        Ok(self
            .s
            .store
            .facts
            .read(move |c| Ok(Tally::read(c, job)?))?
            .await?)
    }

    /// The songs found so far, in source order.
    async fn songs(&self) -> Step<Vec<String>> {
        let job = self.job;
        Ok(self
            .s
            .store
            .facts
            .read(move |c| {
                let mut q = c.prepare_cached(
                    "SELECT t.source_id FROM import_positions p JOIN tracks t ON t.id=p.track_id
                     WHERE p.job_id=? ORDER BY p.position",
                )?;
                let songs = q.query_map([job], |r| r.get(0))?;
                Ok(songs.collect::<rusqlite::Result<_>>()?)
            })?
            .await?)
    }

    /// The folders this import wrote to, or the whole library when it wrote nowhere yet (an
    /// interrupted import).
    async fn scan(&self) {
        let targets: Vec<String> = self
            .targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        scan::scan_and_settle(&self.s, &self.grant, &targets, SCAN_WAIT).await;
    }

    /// A downloaded position, once Navidrome lists it (0.X `finish_index`).
    async fn finish_index(
        &self,
        mut item: Item,
        turns: &Turns,
        ticket: usize,
        mark: bool,
    ) -> Step<Item> {
        let turn = turns.enter(ticket).await;
        let _slot = self.searches.acquire().await.map_err(|_| Halt::Failed)?;
        self.active().await?;
        let recording = item.wanted().clone();
        let song = self.lookup(&recording).await;
        drop(turn);
        let song = song?;
        self.active().await?;
        let mut order_next = Vec::new();
        match song {
            Some(song) => {
                if item.reason.as_deref() == Some("index_pending") {
                    item.reason = None;
                    item.review_order = 0;
                }
                item.state = "ready".into();
                item.song = Some(song.source_id.clone());
                item.song_track = Some(song);
            }
            // While the round goes on, a song not listed yet is simply checked again later.
            None if !mark => return Ok(item),
            None => {
                item.reason = Some("index_pending".into());
                if item.decision() == Some("confirmed") {
                    order_next.push(item.position);
                }
            }
        }
        self.save(vec![(item.clone(), false)], order_next).await?;
        Ok(item)
    }

    async fn index(&self) -> Step<()> {
        let mut waiting = self.items(Which::In("indexing")).await?;
        if waiting.is_empty() {
            return Ok(());
        }
        self.header().phase = "indexing".into();
        let begin = Instant::now();
        let outcome = async {
            self.scan().await;
            for delay in std::iter::once(0).chain(RECHECKS) {
                waiting.retain(|i| i.state == "indexing");
                if waiting.is_empty() {
                    break;
                }
                if delay > 0 {
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    self.active().await?;
                    self.scan().await;
                }
                self.turns.reset();
                let checked = join_all(
                    waiting
                        .drain(..)
                        .enumerate()
                        .map(|(ticket, i)| self.finish_index(i, &self.turns, ticket, true)),
                )
                .await;
                for item in checked {
                    waiting.push(item?);
                }
            }
            Ok::<(), Halt>(())
        }
        .await;
        add_timing(
            &mut self.header().timings,
            "indexing",
            begin.elapsed().as_secs_f64(),
        );
        outcome
    }

    /// The Navidrome playlist with every song found so far, in source order.
    async fn write_playlist(&self, ids: Vec<String>) -> Step<()> {
        let target = self.header().playlist.clone();
        if let Some(target) = target {
            // The playlist was shared after the import made it.
            let base = self.header().playlist_base.clone();
            match crate::playlists::fill(&self.s, self.p.id, &target, self.job, base).await? {
                crate::playlists::Filled::Done => {
                    self.header().playlist_base = ids;
                    self.save(Vec::new(), Vec::new()).await?;
                    return Ok(());
                }
                crate::playlists::Filled::Full => {
                    return Err(conflict("a shared playlist holds at most 500 songs").into());
                }
                crate::playlists::Filled::Missing => {}
            }
            let _writing = crate::playlists::Writing::start(&self.s, self.p.id, &target).await;
            let current = crate::playlists::owned(&self.s, &self.p, &self.grant, &target).await?;
            let current_ids = crate::playlists::song_ids(&current);
            if current_ids != ids {
                if current_ids != self.header().playlist_base {
                    return Err(
                        conflict("playlist changed outside import; recovery needs review").into(),
                    );
                }
                let mut pairs: Vec<(&str, &str)> = vec![("playlistId", &target)];
                pairs.extend(ids.iter().map(|id| ("songId", id.as_str())));
                crate::playlists::strict(&self.s, &self.grant, "createPlaylist", &pairs).await?;
            }
            self.header().playlist_base = ids;
            self.save(Vec::new(), Vec::new()).await?;
        } else if self.header().create_intent {
            return Err(conflict(
                "playlist creation uncertain; attach the existing playlist to recover",
            )
            .into());
        } else {
            self.header().create_intent = true;
            self.save(Vec::new(), Vec::new()).await?;
            let mut pairs: Vec<(&str, &str)> = vec![("name", &self.name)];
            pairs.extend(ids.iter().map(|id| ("songId", id.as_str())));
            let created =
                match subsonic_answer(&self.s, &self.grant, "createPlaylist", &pairs).await {
                    Ok(Ok(body)) => body["playlist"]["id"].as_str().map(str::to_owned),
                    _ => None,
                };
            let Some(created) = created.filter(|id| !id.is_empty()) else {
                return Err(upstream(
                    "playlist creation uncertain; check playlists before retrying",
                )
                .into());
            };
            self.s.playlists.changed(self.p.id, &created);
            {
                let mut header = self.header();
                header.playlist = Some(created);
                header.playlist_base = ids;
            }
            self.save(Vec::new(), Vec::new()).await?;
        }
        Ok(())
    }

    /// The positions that can go on, with the playlist written by batches meanwhile.
    async fn round(&self, items: Vec<Item>) -> Step<()> {
        self.turns.reset();
        self.round_over.store(false, Ordering::SeqCst);
        let handled = async {
            let mut running = FuturesUnordered::new();
            let mut busy: HashSet<i64> = HashSet::new();
            // Answered while still finishing: looked at again when it ends.
            let mut answered_busy: HashSet<i64> = HashSet::new();
            let mut ticket = 0;
            let start = |item: Item, ticket: usize| {
                let position = item.position;
                async move { (position, self.handle(item, ticket).await) }
            };
            let mut queue: std::collections::VecDeque<Item> = items
                .into_iter()
                .filter(|i| !SETTLED.contains(&i.state.as_str()))
                .collect();
            busy.extend(queue.iter().map(|i| i.position));
            let mut outcome = Ok(());
            loop {
                // A pause or a failure leaves the rest as they are, for «Continuar».
                if outcome.is_err() || self.run.cancelled.load(Ordering::SeqCst) {
                    queue.clear();
                }
                let open = *self.turns.current() + AHEAD;
                while ticket < open
                    && let Some(item) = queue.pop_front()
                {
                    running.push(start(item, ticket));
                    ticket += 1;
                }
                let fresh = tokio::select! {
                    // Another one can start.
                    () = self.turns.changed.notified(), if !queue.is_empty() => continue,
                    done = running.next() => {
                        let Some((position, result)) = done else { break };
                        busy.remove(&position);
                        if let Err(halt) = result
                            && outcome.is_ok()
                        {
                            outcome = Err(halt);
                        }
                        answered_busy.remove(&position)
                    }
                    // A choice accepted while the round runs joins it at once: the song is
                    // searched or downloaded now, not after the other downloads.
                    () = self.run.answered.notified() => true,
                };
                if !fresh || outcome.is_err() {
                    continue;
                }
                match self.items(Which::In("pending")).await {
                    Ok(all) => {
                        for item in all {
                            if busy.contains(&item.position) {
                                answered_busy.insert(item.position);
                            } else {
                                busy.insert(item.position);
                                running.push(start(item, ticket));
                                ticket += 1;
                            }
                        }
                    }
                    Err(halt) => outcome = Err(halt),
                }
            }
            self.round_over.store(true, Ordering::SeqCst);
            self.published.notify_one();
            outcome
        };
        let (handled, published) = tokio::join!(handled, self.publisher());
        handled?;
        published
    }

    /// Puts downloaded songs into the playlist while the import goes on: the person sees the first
    /// ones within seconds instead of at the end.
    async fn publisher(&self) -> Step<()> {
        let over = || self.round_over.load(Ordering::SeqCst);
        // Songs already in the library come many at once, so they are gathered for a moment. The
        // first downloaded one is not kept waiting.
        let mut next = tokio::time::Instant::now() + FOUND_FIRST;
        let mut shown = false;
        loop {
            self.published.notified().await;
            while !over() && (shown || !self.fetched.load(Ordering::SeqCst)) {
                tokio::select! {
                    () = tokio::time::sleep_until(next) => break,
                    // Songs found meanwhile go into the next batch; the end of the round is never
                    // kept waiting.
                    () = self.published.notified() => {}
                }
            }
            if over() {
                return Ok(());
            }
            self.active().await?;
            shown = self.fetched.load(Ordering::SeqCst);
            self.publish_ready().await?;
            next = tokio::time::Instant::now() + PUBLISH_EVERY;
        }
    }

    /// One batch: scan where songs were written, look those up, rewrite the playlist when it
    /// gained songs.
    async fn publish_ready(&self) -> Step<()> {
        let waiting = self.items(Which::In("indexing")).await?;
        if !waiting.is_empty() {
            let begin = Instant::now();
            self.scan().await;
            self.index_turns.reset();
            let checked = join_all(
                waiting
                    .into_iter()
                    .enumerate()
                    .map(|(ticket, i)| self.finish_index(i, &self.index_turns, ticket, false)),
            )
            .await;
            add_timing(
                &mut self.header().timings,
                "indexing",
                begin.elapsed().as_secs_f64(),
            );
            for item in checked {
                if let Err(halt) = item {
                    self.header().phase = "indexing".into();
                    return Err(halt);
                }
            }
        }
        let ids = self.songs().await?;
        if ids.is_empty() || ids == self.header().playlist_base {
            return Ok(());
        }
        let begin = Instant::now();
        let written = self.write_playlist(ids).await;
        add_timing(
            &mut self.header().timings,
            "playlist_update",
            begin.elapsed().as_secs_f64(),
        );
        if written.is_err() {
            self.header().phase = "playlist_update".into();
        }
        written
    }

    /// Downloads that failed after their retry, once more after the others, with the recording
    /// already chosen: no new search.
    async fn retry_later(&self) -> Step<()> {
        let late: Vec<Item> = self
            .items(Which::In("download_failed"))
            .await?
            .into_iter()
            .filter(|i| {
                i.reason.as_deref() == Some("provider_unavailable")
                    && i.selected().is_some()
                    && i.detail.get("retried_later") != Some(&json!(true))
                    && i.detail.get("gone") != Some(&json!(true))
            })
            .collect();
        if late.is_empty() {
            return Ok(());
        }
        tokio::time::sleep(RETRY_LATER).await;
        self.active().await?;
        let again: Vec<Item> = late
            .into_iter()
            .map(|mut i| {
                i.state = "pending".into();
                i.reason = None;
                i.review_order = 0;
                i.detail.insert("retried_later".into(), json!(true));
                i
            })
            .collect();
        self.save(
            again.iter().map(|i| (i.clone(), false)).collect(),
            Vec::new(),
        )
        .await?;
        self.round(again).await
    }

    /// The recording this person confirmed for the same source item in an earlier import.
    async fn remembered(&self, report: i64) -> Step<Option<Map<String, Value>>> {
        let (account, job) = (self.p.id, self.job);
        let row = self
            .s
            .store
            .facts
            .read(move |c| {
                Ok(c.query_row(
                    "SELECT t.source,t.source_id,t.title,t.artist_credit,t.album,t.duration_ms,t.isrc
                     FROM import_positions p JOIN jobs j ON j.id=p.job_id
                     JOIN tracks t ON t.id=p.selected_track_id
                     WHERE j.account_id=? AND p.report_id=? AND p.job_id<>?
                       AND p.decision='confirmed' AND t.source='youtube'
                     ORDER BY p.updated_at_ms DESC LIMIT 1",
                    params![account, report, job],
                    |r| {
                        Ok(json!({
                            "source": r.get::<_, String>(0)?,
                            "source_id": r.get::<_, String>(1)?,
                            "title": r.get::<_, String>(2)?,
                            "artist": r.get::<_, String>(3)?,
                            "album": r.get::<_, String>(4)?,
                            "duration": r.get::<_, Option<i64>>(5)?.map(|ms| ms as f64 / 1000.0),
                            "isrc": r.get::<_, Option<String>>(6)?,
                        }))
                    },
                )
                .optional()?)
            })?
            .await?;
        // Through the model, so the recording has the keys and limits of any candidate.
        Ok(row
            .and_then(|v| serde_json::from_value::<catalog::Track>(v).ok())
            .and_then(|t| serde_json::to_value(t).ok())
            .and_then(|v| v.as_object().cloned()))
    }

    /// 0.X's `try` body: rounds until nothing is pending.
    async fn rounds(&self) -> Step<tokio::sync::MutexGuard<'_, ()>> {
        // An interruption may have come after publishing and before the checkpoint: scan before
        // looking the song up again (the publication record still prevents a second write).
        if self.tally().await?.count(&["downloading", "indexing"]) > 0 {
            self.active().await?;
            self.header().phase = "indexing".into();
            let begin = Instant::now();
            self.scan().await;
            add_timing(
                &mut self.header().timings,
                "indexing",
                begin.elapsed().as_secs_f64(),
            );
        }
        loop {
            let items = self.items(Which::Open).await?;
            self.round(items).await?;
            self.active().await?;
            self.retry_later().await?;
            self.active().await?;
            self.index().await?;
            let ids = self.songs().await?;
            self.active().await?;
            if !ids.is_empty() {
                self.header().phase = "playlist_update".into();
                let begin = Instant::now();
                let written = self.write_playlist(ids).await;
                add_timing(
                    &mut self.header().timings,
                    "playlist_update",
                    begin.elapsed().as_secs_f64(),
                );
                written?;
            }
            // The last look and the end happen under the turn, so a choice accepted meanwhile is
            // never left behind.
            let turn = self.run.turn.lock().await;
            let tally = self.tally().await?;
            if tally.count(&["pending"]) > 0 {
                drop(turn);
                continue;
            }
            self.run.accepting.store(false, Ordering::SeqCst);
            let mut header = self.header();
            header.state = "done".into();
            header.phase = {
                if tally.count(&FAILED) > 0 {
                    "review"
                } else if header.source_info.get("source_complete") != Some(&json!(true)) {
                    "source_partial"
                } else {
                    "complete"
                }
            }
            .into();
            return Ok(turn); // released by `finish`, after the final save
        }
    }

    /// An import that waited checks again what its request checked when it was allowed to write.
    async fn work(&self) -> Step<tokio::sync::MutexGuard<'_, ()>> {
        if self.waited {
            library_access(&self.s, &self.p, &self.grant).await?;
        }
        self.rounds().await
    }

    /// 0.X's `except` and `finally`: the job's final state, saved once.
    async fn finish(&self, outcome: Step<tokio::sync::MutexGuard<'_, ()>>, started: Instant) {
        let (outcome, _turn) = match outcome {
            Ok(turn) => (Ok(()), turn),
            Err(halt) => (Err(halt), self.run.turn.lock().await),
        };
        self.run.accepting.store(false, Ordering::SeqCst);
        {
            let mut header = self.header();
            match &outcome {
                Ok(()) => {}
                Err(Halt::Cancelled) => {
                    header.state = "paused".into();
                    header.phase = "paused".into();
                }
                Err(halt) => {
                    let failed_phase = header.phase.clone();
                    header.state = "paused".into();
                    header.phase = "recovery".into();
                    let status = match halt {
                        Halt::Refused(e) => Some(e.status()),
                        _ => None,
                    };
                    header.error = Some(match (halt, status) {
                        (Halt::Refused(e), Some(StatusCode::CONFLICT)) => {
                            e.2.as_deref().unwrap_or("conflict").to_owned()
                        }
                        (_, Some(StatusCode::UNAUTHORIZED)) => "session_expired".into(),
                        (_, Some(StatusCode::FORBIDDEN)) => "permission_denied".into(),
                        (_, Some(StatusCode::NOT_FOUND)) if failed_phase == "playlist_update" => {
                            "playlist_missing".into()
                        }
                        _ if failed_phase == "playlist_update" => {
                            "playlist_service_unavailable".into()
                        }
                        _ if failed_phase == "indexing" => "index_service_unavailable".into(),
                        _ => "service_unavailable".into(),
                    });
                }
            }
            add_timing(&mut header.timings, "wall", started.elapsed().as_secs_f64());
        }
        // Accepted choices left queued by a failed scan or playlist write come back after the
        // untouched questions.
        let paused_with_error = {
            let h = self.header();
            h.state == "paused" && h.error.is_some()
        };
        let mut items = Vec::new();
        let mut order_final = Vec::new();
        if paused_with_error && let Ok(all) = self.items(Which::Open).await {
            for mut item in all {
                let queued = matches!(
                    item.state.as_str(),
                    "pending" | "searching" | "downloading" | "indexing"
                );
                if item.decision() == Some("confirmed") && queued {
                    item.reason = Some(
                        if item.state == "indexing" {
                            "index_pending"
                        } else {
                            "service_unavailable"
                        }
                        .into(),
                    );
                    if item.review_order == 0 {
                        order_final.push(item.position);
                    }
                    items.push((item, false));
                }
            }
        }
        let header = self.header().clone();
        let saved = save(
            &self.s,
            self.job,
            Save {
                items,
                order_final,
                header: Some(header),
                bump: true,
                ..Save::default()
            },
        )
        .await;
        if saved.is_err() {
            eprintln!("import {}: final state not saved", self.job);
        }
        let next = match self.batch {
            Some(batch) => {
                let stopped = self.run.stopped.load(Ordering::SeqCst);
                let error = self.header().error.clone();
                super::batch::finished(&self.s, batch, self.public, stopped, error)
                    .await
                    .then_some(batch)
            }
            None => None,
        };
        self.s.library.imports.release(self.job);
        // The next playlist of the batch, now that this import no longer counts as running. After
        // the imports that already waited: a long batch does not hold a choice back for hours.
        if let Some(batch) = next {
            if self.s.library.imports.waiting.any() {
                super::wait::batch(&self.s, &self.p, &self.grant, batch);
            } else {
                super::batch::advance(&self.s, &self.p, &self.grant, batch, true).await;
            }
        }
    }
}

/// Start the worker of a reserved import whose header says `running`. `waited`: its request was
/// allowed some time ago.
pub(super) fn spawn(
    s: App,
    p: session::Principal,
    grant: Credential,
    job: Job,
    run: Arc<Run>,
    waited: bool,
) {
    tokio::spawn(async move {
        let worker = Worker {
            public: job.public,
            batch: job.batch,
            header: std::sync::Mutex::new(Header::from(&job)),
            s,
            p,
            grant,
            job: job.id,
            name: job.name,
            run,
            waited,
            turns: Turns::default(),
            index_turns: Turns::default(),
            targets: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            published: tokio::sync::Notify::new(),
            fetched: std::sync::atomic::AtomicBool::new(false),
            round_over: std::sync::atomic::AtomicBool::new(false),
            searches: tokio::sync::Semaphore::new(SLOTS),
            downloads: tokio::sync::Semaphore::new(SLOTS),
            recordings: std::sync::Mutex::default(),
        };
        let started = Instant::now();
        let outcome = worker.work().await;
        worker.finish(outcome, started).await;
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Decision {
    revision: i64,
    action: String,
    #[serde(default)]
    index: Option<i64>,
    #[serde(default, rename = "source_id")]
    source_id: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    item_revision: Option<i64>,
}
impl Decision {
    fn valid(&self) -> bool {
        const ACTIONS: [&str; 7] = [
            "confirm",
            "skip",
            "retry",
            "search",
            "resume",
            "refresh_source",
            "create_new",
        ];
        self.revision >= 0
            && ACTIONS.contains(&self.action.as_str())
            && self.index.is_none_or(|i| i >= 0)
            && self.item_revision.is_none_or(|i| i >= 0)
            && self
                .source_id
                .as_ref()
                .is_none_or(|t| t.chars().count() <= 128)
            && self.query.as_ref().is_none_or(|t| chars_within(t, 1, 300))
            && self
                .content
                .as_ref()
                .is_none_or(|t| chars_within(t, 1, CONTENT_CHARS))
    }
}

fn invalid_position() -> ApiError {
    bad_request("invalid track position")
}

/// 0.X `start_worker` after a choice: running again, saved together with the choice.
pub(super) async fn restart(
    s: &App,
    p: session::Principal,
    grant: Credential,
    mut job: Job,
    items: Vec<(Item, bool)>,
    run: Arc<Run>,
    save_extra: Save,
) -> Result<Page> {
    job.state = "running".into();
    job.error = None;
    let mut header = Header::from(&job);
    header.state = "running".into();
    header.error = None;
    let saved = save(
        s,
        job.id,
        Save {
            items,
            header: Some(header),
            bump: true,
            ..save_extra
        },
    )
    .await;
    if let Err(e) = saved {
        s.library.imports.release(job.id);
        return Err(e);
    }
    // The answer shows the state the worker starts from.
    let reply = answer(s, job.id).await;
    let fresh = s.store.facts.read({
        let id = job.id;
        move |c| load_job(c, id)
    });
    match fresh {
        Ok(read) => match read.await {
            Ok(Some(fresh)) => spawn(s.clone(), p, grant, fresh, run, false),
            _ => s.library.imports.release(job.id),
        },
        Err(_) => s.library.imports.release(job.id),
    }
    reply
}

/// POST /api/import/{id}/decision
pub(super) async fn decide(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Page> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: Decision = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if !body.valid() {
        return Err(invalid());
    }
    let choosing = s.library.imports.choosing.lock().await;
    let which = match body.action.as_str() {
        "refresh_source" => Which::All,
        "resume" | "create_new" => Which::In("review"),
        _ => Which::At(body.index.unwrap_or(-1)),
    };
    let (job, items) = owned(&s, p.id, &id, which).await?;
    let was_running = job.state == "running";
    let running = s.library.imports.get(job.id);
    // Taken while running, so the worker's last look and this choice never cross.
    let _turn = match (&running, was_running) {
        (Some(run), true) => Some(run.turn.lock().await),
        _ => None,
    };
    let (job, mut items) = if _turn.is_some() {
        owned(&s, p.id, &id, which).await?
    } else {
        (job, items)
    };
    let item_action = matches!(
        body.action.as_str(),
        "confirm" | "skip" | "retry" | "search"
    );
    if item_action && let Some(expected) = body.item_revision {
        let item = items.first().ok_or_else(invalid_position)?;
        if expected != item.revision {
            // The same choice again, because its answer never arrived: it is already saved.
            if body.action == "confirm"
                && item.revision == expected + 1
                && item.decision() == Some("confirmed")
                && item.selected().and_then(|t| t.get("source_id")?.as_str())
                    == body.source_id.as_deref()
            {
                return answer(&s, job.id).await;
            }
            return Err(conflict("track choice changed; reload before choosing"));
        }
        let accepting = running.as_ref().is_some_and(|r| {
            r.accepting.load(Ordering::SeqCst) && !r.cancelled.load(Ordering::SeqCst)
        });
        let settled = [
            "review",
            "not_found",
            "search_failed",
            "download_failed",
            "source_unavailable",
            "skipped",
        ];
        if was_running && (!accepting || !settled.contains(&item.state.as_str())) {
            return Err(conflict("track is being processed; reload before choosing"));
        }
    } else if body.revision != job.revision || was_running {
        return Err(conflict("import changed; reload before choosing"));
    }
    // A stopped import is reserved now; it is released if the choice is refused. With no room, or
    // already waiting, the choice is saved and the import takes its turn. The two actions that ask
    // the network at once need the room now.
    let asks_now = matches!(body.action.as_str(), "create_new" | "refresh_source");
    let mut waits = job.state == "queued";
    if waits && asks_now {
        return Err(conflict("import changed; reload before choosing"));
    }
    let run = if was_running || waits || body.action == "skip" {
        None
    } else {
        match s.library.imports.reserve(p.id, job.id) {
            Ok(run) => Some(run),
            Err(e) if e.status() == StatusCode::TOO_MANY_REQUESTS && !asks_now => {
                waits = true;
                None
            }
            Err(e) => return Err(e),
        }
    };
    // Reserved: nobody else takes it while the network answers.
    let choosing = (!asks_now).then_some(choosing);
    let release = |s: &App| {
        if run.is_some() {
            s.library.imports.release(job.id);
        }
    };
    let outcome = choose(&s, &p, &grant, &job, &mut items, &body).await;
    let extra = match outcome {
        Ok(Chosen::Answered(reply)) => {
            release(&s);
            return Ok(reply);
        }
        Ok(Chosen::Changed(extra)) => extra,
        Ok(Chosen::Recovered(job)) => {
            let Some(run) = run else {
                return Err(conflict("import changed; reload before choosing"));
            };
            return restart(&s, p, grant, *job, Vec::new(), run, Save::default()).await;
        }
        Err(e) => {
            release(&s);
            return Err(e);
        }
    };
    let changed: Vec<(Item, bool)> = items
        .into_iter()
        .filter(|i| extra.changed.contains(&i.position))
        .map(|i| (i, extra.candidates))
        .collect();
    if was_running {
        // The running worker takes the accepted positions before it stops.
        save(
            &s,
            job.id,
            Save {
                items: changed,
                bump: true,
                ..Save::default()
            },
        )
        .await?;
        if let Some(running) = &running {
            running.answered.notify_one();
        }
        return answer(&s, job.id).await;
    }
    if waits {
        let mut header = Header::from(&job);
        header.state = "queued".into();
        header.phase = "waiting".into();
        header.error = None;
        save(
            &s,
            job.id,
            Save {
                items: changed,
                header: Some(header),
                bump: true,
                ..Save::default()
            },
        )
        .await?;
        super::wait::import(&s, &p, &grant, job.id);
        return answer(&s, job.id).await;
    }
    let Some(run) = run else {
        return Err(conflict("import changed; reload before choosing"));
    };
    let reply = restart(&s, p, grant, job, changed, run, Save::default()).await;
    drop(choosing);
    reply
}

/// What a choice changed.
struct Changed {
    changed: Vec<i64>,
    /// Candidates were ranked again.
    candidates: bool,
}
enum Chosen {
    /// Done: the answer (a skip).
    Answered(Page),
    /// Positions to save; the worker starts unless it runs.
    Changed(Changed),
    /// The header changed and was saved (paused); the worker starts.
    Recovered(Box<Job>),
}

async fn choose(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    job: &Job,
    items: &mut [Item],
    body: &Decision,
) -> Result<Chosen> {
    match body.action.as_str() {
        "create_new" => {
            return create_new(s, p, grant, job)
                .await
                .map(|j| Chosen::Recovered(Box::new(j)));
        }
        "refresh_source" => {
            return refresh_source(s, job, items, body.content.as_deref())
                .await
                .map(|j| Chosen::Recovered(Box::new(j)));
        }
        "resume" => {
            let mut changed = Vec::new();
            for item in items.iter_mut() {
                if item.state != "review"
                    || item
                        .detail
                        .get("decision")
                        .is_some_and(super::source::truthy)
                    || item.selected().is_some()
                    || item.candidates.is_empty()
                {
                    continue;
                }
                let stored: Option<Vec<catalog::Track>> = item
                    .candidates
                    .iter()
                    .map(|c| serde_json::from_value(c["track"].clone()).ok())
                    .collect();
                let Some(stored) = stored else { continue };
                let choice = rank(&item.track, &stored);
                if let Some(chosen) = &choice.selected {
                    let source = source_text(chosen.get("source").unwrap_or(&Value::Null));
                    let key = source_text(chosen.get("source_id").unwrap_or(&Value::Null));
                    if s.library
                        .catalogue
                        .allowed(&source, &key, "persist")
                        .is_err()
                    {
                        continue;
                    }
                }
                item.candidates = choice.candidates;
                item.detail
                    .insert("comparison_reason".into(), json!(choice.reason));
                item.revision += 1;
                if let Some(chosen) = choice.selected {
                    item.detail.insert("selected".into(), Value::Object(chosen));
                    item.state = "pending".into();
                    item.reason = None;
                }
                changed.push(item.position);
            }
            return Ok(Chosen::Changed(Changed {
                changed,
                candidates: true,
            }));
        }
        _ => {}
    }
    // The only position read.
    let item = items.first_mut().ok_or_else(invalid_position)?;
    if item.state == "ready" {
        return Err(conflict("track is already in the playlist"));
    }
    match body.action.as_str() {
        "confirm" => {
            let chosen = item
                .candidates
                .iter()
                .filter_map(|c| c["track"].as_object())
                .find(|t| t.get("source_id").and_then(Value::as_str) == body.source_id.as_deref())
                .cloned()
                .ok_or_else(|| bad_request("choose a current candidate"))?;
            let key = |t: &Map<String, Value>| {
                (
                    source_text(t.get("source").unwrap_or(&Value::Null)),
                    source_text(t.get("source_id").unwrap_or(&Value::Null)),
                )
            };
            let (source, source_id) = key(&chosen);
            s.library
                .catalogue
                .allowed(&source, &source_id, "persist")?;
            let previous = item.selected().map(key);
            if previous != Some((source, source_id)) {
                // A publication belongs to its recording: a different choice is not downloaded yet.
                item.outcome = None;
                item.song = None;
                item.song_track = None;
            }
            item.detail.insert("selected".into(), Value::Object(chosen));
            item.state = "pending".into();
            item.detail.insert("decision".into(), json!("confirmed"));
            item.reason = None;
        }
        "skip" => {
            item.state = "skipped".into();
            item.detail.insert("decision".into(), json!("skipped"));
            item.review_order = 0;
            item.detail.insert("manual_pending".into(), json!(true));
            item.revision += 1;
            // The omission and its inbox reference are saved together.
            save(
                s,
                job.id,
                Save {
                    items: vec![(item.clone(), false)],
                    omitted: Some((item.position, downloads::new_public_id()?)),
                    bump: true,
                    ..Save::default()
                },
            )
            .await?;
            return answer(s, job.id).await.map(Chosen::Answered);
        }
        "search" => {
            let query = body
                .query
                .clone()
                .unwrap_or_else(|| format!("{} {}", item.text("artist"), item.text("title")));
            item.detail.insert("query".into(), json!(query));
            item.detail.insert("selected".into(), Value::Null);
            item.outcome = None;
            item.song = None;
            item.song_track = None;
            item.detail.insert("decision".into(), Value::Null);
            item.reason = None;
            item.state = "pending".into();
            item.detail.insert("manual_search".into(), json!(true));
        }
        _ => item.state = "pending".into(), // retry
    }
    item.revision += 1;
    item.review_order = 0;
    Ok(Chosen::Changed(Changed {
        changed: vec![item.position],
        candidates: false,
    }))
}

/// Save the header as `running` while a remote check is made, then as `paused` whatever happens.
async fn reserved<T>(
    s: &App,
    job: &Job,
    work: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    let mut header = Header::from(job);
    header.state = "running".into();
    save(
        s,
        job.id,
        Save {
            header: Some(header),
            bump: true,
            ..Save::default()
        },
    )
    .await?;
    work.await
}

/// `create_new`: only a destination that disappeared is created again; ready positions and
/// choices stay.
async fn create_new(s: &App, p: &session::Principal, grant: &Credential, job: &Job) -> Result<Job> {
    let Some(target) = job
        .playlist
        .clone()
        .filter(|_| job.error.as_deref() == Some("playlist_missing"))
    else {
        return Err(conflict("only a missing destination can be recreated"));
    };
    let mut after = job.clone();
    let checked = reserved(s, job, async {
        match crate::playlists::owned(s, p, grant, &target).await {
            Err(e) if e.status() == StatusCode::NOT_FOUND => {}
            Err(e) => return Err(e),
            Ok(_) => return Err(conflict("destination exists; reload before recovering")),
        }
        still_valid(s, p).await?;
        Ok(())
    })
    .await;
    if checked.is_ok() {
        after.playlist = None;
        after.playlist_base = Vec::new();
        after.create_intent = false;
    }
    after.state = "paused".into();
    save(
        s,
        job.id,
        Save {
            header: Some(Header::from(&after)),
            bump: true,
            ..Save::default()
        },
    )
    .await?;
    checked?;
    after.revision += 2;
    Ok(after)
}

/// `refresh_source`: read the source again and add what it did not give the first time, without
/// changing a position already imported.
async fn refresh_source(s: &App, job: &Job, items: &[Item], content: Option<&str>) -> Result<Job> {
    let mut after = job.clone();
    let mut fresh_items: Option<Vec<Item>> = None;
    let read = reserved(s, job, async {
        let playlist = if let Some(content) = content {
            source::parse_export(content, &job.name).map_err(source_error)?
        } else if job.source_info.get("metadata_source") == Some(&json!("file")) {
            return Err(conflict(
                "este trabajo se importo desde un archivo; vuelve a aportarlo para completarlo",
            ));
        } else {
            s.library
                .imports
                .spotify()
                .playlist(&job.source_ref)
                .await
                .map_err(source_error)?
        };
        let fresh = playlist.tracks;
        if fresh.len() < items.len() {
            return Err(conflict(
                "source returned fewer positions; original playlist preserved",
            ));
        }
        let id = |t: &Map<String, Value>| {
            t.get("source_id")
                .filter(|v| super::source::truthy(v))
                .cloned()
        };
        for (old, new) in items.iter().zip(&fresh) {
            let previous = &old.track;
            if previous.get("source_unavailable") == Some(&json!(true)) {
                if let (Some(a), Some(b)) = (id(previous), id(new))
                    && a != b
                {
                    return Err(conflict(
                        "source position changed; original playlist preserved",
                    ));
                }
                continue;
            }
            if content.is_some() {
                let same = match (id(previous), id(new)) {
                    (Some(a), Some(b)) => a == b,
                    _ => {
                        let song = json!({"title": new.get("title"), "artist": new.get("artist")});
                        same_song(previous, &song)
                    }
                };
                if !same {
                    return Err(conflict(
                        "el archivo no corresponde a esta importacion; playlist conservada",
                    ));
                }
                continue;
            }
            let differs = ["title", "artist", "duration"]
                .iter()
                .any(|k| previous.get(*k) != new.get(*k))
                || id(previous).is_some_and(|a| Some(a) != new.get("source_id").cloned());
            if differs {
                return Err(conflict(
                    "source order changed; original playlist preserved",
                ));
            }
        }
        let mut merged = items.to_vec();
        for (i, old) in merged.iter_mut().enumerate() {
            let now_available = fresh[i].get("source_unavailable") != Some(&json!(true));
            if old.track.get("source_unavailable") == Some(&json!(true)) && now_available {
                if old.state == "source_unavailable" {
                    *old = new_item(old.position, fresh[i].clone());
                } else {
                    old.track = fresh[i].clone(); // a manual decision still owns this position
                }
            }
        }
        for (i, track) in fresh.iter().enumerate().skip(items.len()) {
            merged.push(new_item(i as i64, track.clone()));
        }
        Ok((merged, playlist.info))
    })
    .await;
    if let Ok((merged, info)) = &read {
        after.source_info = info.clone();
        fresh_items = Some(merged.clone());
    }
    after.state = "paused".into();
    let job_id = job.id;
    let header = Header::from(&after);
    let original = items.len();
    s.store
        .facts
        .write(move |c| {
            if let Some(merged) = &fresh_items {
                replace_sources(c, job_id, merged, original)?;
            }
            save_in(
                c,
                job_id,
                &mut Save {
                    header: Some(header),
                    bump: true,
                    ..Save::default()
                },
            )
        })?
        .await?;
    read?;
    after.revision += 2;
    Ok(after)
}

/// POST /api/import/{id}/attach: recover a lost creation answer without losing saved choices.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Attach {
    revision: i64,
    playlist_id: String,
}

pub(super) async fn attach(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Page> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: Attach = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if body.revision < 0 || !chars_within(&body.playlist_id, 1, 128) {
        return Err(invalid());
    }
    let (job, items) = owned(&s, p.id, &id, Which::All).await?;
    if job.state == "running" || body.revision != job.revision {
        return Err(conflict("import changed; reload before attaching"));
    }
    let tally = Tally::of(&items);
    let _hold = s
        .library
        .imports
        .hold(p.id, job.id)
        .ok_or_else(|| conflict("import changed; reload before attaching"))?;
    let mut after = job.clone();
    let checked = reserved(&s, &job, async {
        let playlist = crate::playlists::owned(&s, &p, &grant, &body.playlist_id).await?;
        let ids: Vec<String> = items.iter().filter_map(|i| i.song.clone()).collect();
        if crate::playlists::song_ids(&playlist) != ids {
            return Err(conflict("existing playlist differs from imported songs"));
        }
        Ok(ids)
    })
    .await;
    if let Ok(ids) = &checked {
        after.playlist = Some(body.playlist_id.clone());
        after.playlist_base = ids.clone();
        after.error = None;
        after.phase = tally.finished_phase(&after.source_info).into();
    }
    after.state = if after.error.is_none() && after.playlist.is_some() {
        "done"
    } else {
        "paused"
    }
    .into();
    save(
        &s,
        job.id,
        Save {
            header: Some(Header::from(&after)),
            bump: true,
            ..Save::default()
        },
    )
    .await?;
    checked?;
    answer(&s, job.id).await
}
