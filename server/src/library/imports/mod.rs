//! Playlist imports (#85), with 0.X's routes, answers and recovery (routes/import_playlist.py).
//!
//! - **Positions are rows.** A choice or a finished song writes its own position and bumps the
//!   job's revision; nothing rewrites the whole import. Each position keeps the source item
//!   exactly as read and the review details 0.X showed (`source_track`, `detail`), next to the
//!   shared track rows of its library song, its chosen recording and its candidates.
//! - **Revisions** count saves as 0.X did: the web compares them, so a choice made on stale data
//!   is refused, and a choice on one position only compares that position (`itemRevision`).
//! - **Limits.** One import running per person and three in all (429 beyond). They bound the
//!   work, not the decisions: a choice is always saved, and its import waits its turn (`wait`).
//!   Searches and
//!   lookups go one at a time per import, and songs download in the three slots shared with
//!   single downloads.
//! - **The destination** is a Navidrome playlist. The import never overwrites a playlist someone
//!   changed meanwhile, and never asks twice to create one: an unanswered creation is attached by
//!   hand (`/attach`).
//! - **A restart** pauses a running import in phase `interrupted`; «Continuar» resumes it.
mod batch;
mod inbox;
mod manual;
mod run;
pub(crate) mod source;
#[cfg(test)]
mod tests;
mod wait;

use super::*;
use crate::catalog;
use axum::extract::Path as UrlPath;
use source::{Playlist, SourceError};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) use inbox::{inbox_list, inbox_remove};

/// 0.X's limits on what a request may carry.
const CONTENT_CHARS: usize = 4 << 20;
const RUNNING_TOTAL: usize = 3;
/// `GET /api/imports` lists the latest ones.
const LISTED: i64 = 50;

/// States a running import does not touch: they wait for the person.
const SETTLED: [&str; 7] = [
    "ready",
    "review",
    "not_found",
    "search_failed",
    "download_failed",
    "skipped",
    "source_unavailable",
];
const FAILED: [&str; 4] = ["review", "not_found", "download_failed", "search_failed"];

/// An import being worked on, or reserved across a network check (0.X `status == "running"`).
pub(crate) struct Run {
    account: i64,
    /// Asked to pause.
    cancelled: AtomicBool,
    /// Decisions on settled positions are accepted while running (0.X `review_accepting`).
    accepting: AtomicBool,
    /// Held while the worker decides it has nothing left, and while a decision is taken during the
    /// run, so a choice is never accepted after the worker's last look.
    turn: tokio::sync::Mutex<()>,
    /// Held while a song is linked; `true` once paused (see `downloads::publish`).
    gate: tokio::sync::Mutex<bool>,
    /// A choice was accepted while running: the worker takes it into the current round.
    answered: tokio::sync::Notify,
    /// The person paused it (0.X `cancelled`): a batch then stops starting playlists.
    stopped: AtomicBool,
}

/// Imports of this server in flight. Bounded by [`RUNNING_TOTAL`].
#[derive(Default)]
pub(crate) struct Imports {
    running: std::sync::Mutex<HashMap<i64, Arc<Run>>>,
    pub(crate) spotify: std::sync::OnceLock<source::Spotify>,
    /// Held while a batch's queue is read and written (0.X's batch lock).
    batches: tokio::sync::Mutex<()>,
    /// Held while a choice is read, checked and written, and while a waiting import becomes a
    /// running one: what a choice was checked against is what it is saved on.
    choosing: tokio::sync::Mutex<()>,
    pub(super) waiting: wait::Waiting,
    /// Owners' MP3s being converted.
    uploads: manual::Uploads,
}
impl Imports {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Arc<Run>>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn get(&self, job: i64) -> Option<Arc<Run>> {
        self.lock().get(&job).cloned()
    }
    fn spotify(&self) -> &source::Spotify {
        self.spotify.get_or_init(source::Spotify::new)
    }
    /// 0.X `ensure_capacity`, then the reservation itself.
    fn reserve(&self, account: i64, job: i64) -> Result<Arc<Run>> {
        let mut running = self.lock();
        if running.contains_key(&job) {
            return Err(conflict("import changed; reload before choosing"));
        }
        match full(&running, account, job) {
            Some(Full::Account) => {
                return Err(busy("an import is already running for this user"));
            }
            Some(Full::Server) => return Err(busy("import queue is full")),
            None => {}
        }
        let run = Arc::new(Run {
            account,
            cancelled: AtomicBool::new(false),
            accepting: AtomicBool::new(true),
            turn: tokio::sync::Mutex::new(()),
            gate: tokio::sync::Mutex::new(false),
            answered: tokio::sync::Notify::new(),
            stopped: AtomicBool::new(false),
        });
        running.insert(job, run.clone());
        Ok(run)
    }
    /// Reserve a stopped import across a remote check (0.X set it running without counting it).
    fn hold(&self, account: i64, job: i64) -> Option<Hold<'_>> {
        let mut running = self.lock();
        if running.contains_key(&job) {
            return None;
        }
        running.insert(
            job,
            Arc::new(Run {
                account,
                cancelled: AtomicBool::new(false),
                accepting: AtomicBool::new(false),
                turn: tokio::sync::Mutex::new(()),
                gate: tokio::sync::Mutex::new(false),
                answered: tokio::sync::Notify::new(),
                stopped: AtomicBool::new(false),
            }),
        );
        Some(Hold { imports: self, job })
    }
    fn release(&self, job: i64) {
        self.lock().remove(&job);
        self.waiting.freed();
    }
    /// What this import, or a new one of this person (`job` 0), would wait for now.
    fn full(&self, account: i64, job: i64) -> Option<Full> {
        full(&self.lock(), account, job)
    }
    fn account_running(&self, account: i64) -> bool {
        self.lock().values().any(|r| r.account == account)
    }
}

/// Why an import cannot start now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Full {
    /// The person has another one running.
    Account,
    /// The server runs as many as it may.
    Server,
}
fn full(running: &HashMap<i64, Arc<Run>>, account: i64, job: i64) -> Option<Full> {
    let others = || running.iter().filter(|(j, _)| **j != job);
    if others().any(|(_, r)| r.account == account) {
        Some(Full::Account)
    } else if others().count() >= RUNNING_TOTAL {
        Some(Full::Server)
    } else {
        None
    }
}

pub(crate) struct Hold<'a> {
    imports: &'a Imports,
    job: i64,
}
impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.imports.release(self.job);
    }
}

fn busy(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, ErrorCode::InvalidCommand).detail(detail)
}
fn import_not_found() -> ApiError {
    not_found("import not found")
}
fn source_error(e: SourceError) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidCommand).detail(e.0)
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/import/spotify", post(start_spotify))
        .route("/api/import/file", post(start_file))
        .route("/api/imports", get(list))
        .route("/api/import/{import_id}", get(status).delete(remove))
        .route("/api/import/{import_id}/decision", post(run::decide))
        .route("/api/import/{import_id}/cancel", post(cancel))
        .route("/api/import/{import_id}/attach", post(run::attach))
        .route("/api/manual-inbox", get(inbox_list))
        .route("/api/manual-inbox/{ident}", delete(inbox_remove))
        .route("/api/manual-inbox/{ident}/refresh", post(manual::refresh))
        .route(
            "/api/manual-inbox/{ident}/upload",
            post(manual::upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        // A 4 Mi-character export, escaped as JSON text.
        .layer(axum::extract::DefaultBodyLimit::max(24 << 20))
        .merge(batch::routes())
}

/// A position as 0.X kept it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Item {
    pub(crate) position: i64,
    /// The source item's report row: the same item in another import has the same one.
    pub(crate) report: i64,
    /// The source item, with 0.X's keys.
    pub(crate) track: Map<String, Value>,
    pub(crate) state: String,
    /// The Navidrome id of the library song the playlist holds.
    pub(crate) song: Option<String>,
    /// The song as Navidrome listed it, when just found: saved as its shared track row.
    pub(crate) song_track: Option<catalog::Track>,
    pub(crate) outcome: Option<String>,
    pub(crate) reason: Option<String>,
    pub(crate) review_order: i64,
    /// 0.X `choice_revision`.
    pub(crate) revision: i64,
    /// `selected`, `decision`, `stage`, `timings` and the other optional keys, as 0.X had them.
    pub(crate) detail: Map<String, Value>,
    pub(crate) candidates: Vec<Value>,
}
use serde_json::Map;

impl Item {
    fn text(&self, key: &str) -> String {
        source_text(self.track.get(key).unwrap_or(&Value::Null))
    }
    pub(crate) fn selected(&self) -> Option<&Map<String, Value>> {
        self.detail.get("selected").and_then(Value::as_object)
    }
    pub(crate) fn decision(&self) -> Option<&str> {
        self.detail.get("decision").and_then(Value::as_str)
    }
    /// What the library and the provider are asked for: a confirmed recording, else the source.
    pub(crate) fn wanted(&self) -> &Map<String, Value> {
        match self.selected() {
            Some(chosen) if self.decision() == Some("confirmed") => chosen,
            _ => &self.track,
        }
    }
    fn view(&self) -> Value {
        let mut out = self.detail.clone();
        out.entry("selected").or_insert(Value::Null);
        out.insert("track".into(), Value::Object(self.track.clone()));
        out.insert("state".into(), json!(self.state));
        out.insert("candidates".into(), Value::Array(self.candidates.clone()));
        out.insert("song_id".into(), json!(self.song));
        out.insert("outcome".into(), json!(self.outcome));
        out.entry("timings").or_insert_with(|| json!({}));
        out.insert("reason".into(), json!(self.reason));
        out.insert("choice_revision".into(), json!(self.revision));
        out.insert("review_order".into(), json!(self.review_order));
        out.insert("choiceRevision".into(), json!(self.revision));
        let pending = self.detail.get("manual_pending").cloned();
        out.insert("manualPending".into(), pending.unwrap_or(json!(false)));
        out.insert("reviewOrder".into(), json!(self.review_order));
        Value::Object(out)
    }
}

/// Source text as 0.X used it (a non-text value from Spotify is shown as written).
pub(crate) fn source_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// An import's header.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub(crate) id: i64,
    pub(crate) public: [u8; 16],
    pub(crate) account: i64,
    pub(crate) state: String,
    pub(crate) error: Option<String>,
    pub(crate) revision: i64,
    pub(crate) name: String,
    pub(crate) source_ref: String,
    pub(crate) source_info: Map<String, Value>,
    pub(crate) phase: String,
    pub(crate) timings: Map<String, Value>,
    pub(crate) playlist: Option<String>,
    pub(crate) playlist_base: Vec<String>,
    pub(crate) create_intent: bool,
    /// The batch it belongs to.
    pub(crate) batch: Option<i64>,
}

const JOB: &str = "SELECT j.id,j.public_id,j.account_id,j.state,j.error,j.revision,i.source_name,
    i.source_ref,i.source_info,i.phase,i.timings,i.playlist_ref,i.playlist_base,i.create_intent,
    i.batch_job_id FROM jobs j JOIN imports i ON i.job_id=j.id";

fn job_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let object = |text: String| -> Map<String, Value> {
        serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    };
    let public: Vec<u8> = r.get(1)?;
    Ok(Job {
        id: r.get(0)?,
        public: public.try_into().unwrap_or_default(),
        account: r.get(2)?,
        state: r.get(3)?,
        error: r.get(4)?,
        revision: r.get(5)?,
        name: r.get(6)?,
        source_ref: r.get(7)?,
        source_info: object(r.get(8)?),
        phase: r.get(9)?,
        timings: object(r.get(10)?),
        playlist: r.get(11)?,
        playlist_base: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
        create_intent: r.get(13)?,
        batch: r.get(14)?,
    })
}

pub(crate) fn load_job(c: &rusqlite::Connection, job: i64) -> requiem_store::Result<Option<Job>> {
    Ok(c.query_row(&format!("{JOB} WHERE j.id=?"), [job], job_row)
        .optional()?)
}

pub(crate) fn load_items(c: &rusqlite::Connection, job: i64) -> requiem_store::Result<Vec<Item>> {
    let mut candidates: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut q = c.prepare(
        "SELECT position,evidence FROM import_candidates WHERE job_id=? ORDER BY position,rank",
    )?;
    let rows = q.query_map([job], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (position, evidence) = row?;
        candidates
            .entry(position)
            .or_default()
            .push(serde_json::from_str(&evidence).unwrap_or(Value::Null));
    }
    let mut q = c.prepare(
        "SELECT p.position,p.source_track,p.state,p.track_id,t.source_id,p.outcome,p.reason,
         p.review_order,p.revision,p.detail,p.report_id FROM import_positions p
         LEFT JOIN tracks t ON t.id=p.track_id WHERE p.job_id=? ORDER BY p.position",
    )?;
    let rows = q.query_map([job], |r| {
        let object = |text: String| -> Map<String, Value> {
            serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default()
        };
        let track: Option<i64> = r.get(3)?;
        let song: Option<String> = r.get(4)?;
        Ok(Item {
            position: r.get(0)?,
            track: object(r.get(1)?),
            state: r.get(2)?,
            song: track.and(song),
            song_track: None,
            outcome: r.get(5)?,
            reason: r.get(6)?,
            review_order: r.get(7)?,
            revision: r.get(8)?,
            detail: object(r.get(9)?),
            report: r.get(10)?,
            candidates: Vec::new(),
        })
    })?;
    let mut items = Vec::new();
    for row in rows {
        let mut item = row?;
        item.candidates = candidates.remove(&item.position).unwrap_or_default();
        items.push(item);
    }
    Ok(items)
}

/// A candidate's or a chosen recording's shared track row.
fn intern_recording(
    c: &rusqlite::Connection,
    track: &Map<String, Value>,
    now: i64,
) -> requiem_store::Result<Option<i64>> {
    match serde_json::from_value::<catalog::Track>(Value::Object(track.clone())) {
        Ok(t) => Ok(Some(catalog::intern(c, &t, now)?.0)),
        Err(_) => Ok(None),
    }
}

/// What to write with one save.
#[derive(Default)]
pub(crate) struct Save {
    /// Positions to write; candidates too when `candidates` is set.
    pub(crate) items: Vec<(Item, bool)>,
    /// A failed position the person decided on goes after the untouched questions: its review
    /// order becomes this save's revision (0.X `job.revision + 1`).
    pub(crate) order_next: Vec<i64>,
    /// The header, when it changed.
    pub(crate) header: Option<Header>,
    /// Accepted choices left queued when the import paused on an error: after the untouched
    /// questions, in position order (0.X `job.revision + offset + 1`).
    pub(crate) order_final: Vec<i64>,
    /// A skipped position whose manual inbox reference is saved with it.
    pub(crate) omitted: Option<(i64, [u8; 16])>,
    /// Bump the revision (every 0.X save did).
    pub(crate) bump: bool,
}

/// The parts of the header a save may change.
#[derive(Debug, Clone)]
pub(crate) struct Header {
    pub(crate) state: String,
    pub(crate) error: Option<String>,
    pub(crate) phase: String,
    pub(crate) timings: Map<String, Value>,
    pub(crate) playlist: Option<String>,
    pub(crate) playlist_base: Vec<String>,
    pub(crate) create_intent: bool,
    pub(crate) source_info: Map<String, Value>,
}
impl From<&Job> for Header {
    fn from(j: &Job) -> Self {
        Header {
            state: j.state.clone(),
            error: j.error.clone(),
            phase: j.phase.clone(),
            timings: j.timings.clone(),
            playlist: j.playlist.clone(),
            playlist_base: j.playlist_base.clone(),
            create_intent: j.create_intent,
            source_info: j.source_info.clone(),
        }
    }
}

/// One save of an import, in one transaction. Returns the revision after it.
pub(crate) fn save_in(
    c: &rusqlite::Connection,
    job: i64,
    save: &mut Save,
) -> requiem_store::Result<i64> {
    let now = now_ms();
    let revision: i64 = c.query_row("SELECT revision FROM jobs WHERE id=?", [job], |r| r.get(0))?;
    let next = revision + i64::from(save.bump);
    for (item, candidates) in &mut save.items {
        if save.order_next.contains(&item.position) {
            item.review_order = next;
        }
        if save.order_final.contains(&item.position) {
            item.review_order = revision + item.position + 1;
        }
        let song = match (&item.song, &item.song_track) {
            (Some(_), Some(track)) => Some(catalog::intern(c, track, now)?.0),
            (Some(id), None) => c
                .query_row(
                    "SELECT id FROM tracks WHERE source='navidrome' AND source_id=?",
                    [id],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?,
            (None, _) => None,
        };
        let selected = match item.selected() {
            Some(chosen) => intern_recording(c, chosen, now)?,
            None => None,
        };
        c.execute(
            "UPDATE import_positions SET state=?,track_id=?,selected_track_id=?,decision=?,outcome=?,
             reason=?,review_order=?,detail=?,revision=?,updated_at_ms=? WHERE job_id=? AND position=?",
            params![
                item.state,
                song,
                selected,
                item.decision(),
                item.outcome,
                item.reason,
                item.review_order,
                Value::Object(item.detail.clone()).to_string(),
                item.revision,
                now,
                job,
                item.position
            ],
        )?;
        if *candidates {
            c.execute(
                "DELETE FROM import_candidates WHERE job_id=? AND position=?",
                params![job, item.position],
            )?;
            for (rank, candidate) in item.candidates.iter().enumerate() {
                let Some(track) = candidate["track"].as_object() else {
                    continue;
                };
                let Some(track_id) = intern_recording(c, track, now)? else {
                    continue;
                };
                c.execute(
                    "INSERT INTO import_candidates(job_id,position,rank,track_id,score,evidence)
                     VALUES(?,?,?,?,?,?)",
                    params![
                        job,
                        item.position,
                        rank as i64,
                        track_id,
                        candidate["score"].as_f64().unwrap_or(0.0),
                        candidate.to_string()
                    ],
                )?;
            }
        }
    }
    if let Some((position, public)) = save.omitted
        && let Some(job) = load_job(c, job)?
        && let Some((item, _)) = save.items.iter().find(|(i, _)| i.position == position)
    {
        inbox::enqueue(c, &job, item, public)?;
    }
    if let Some(h) = &save.header {
        let finished = matches!(h.state.as_str(), "done" | "error" | "cancelled").then_some(now);
        c.execute(
            "UPDATE jobs SET state=?,error=?,finished_at_ms=? WHERE id=?",
            params![h.state, h.error, finished, job],
        )?;
        c.execute(
            "UPDATE imports SET phase=?,timings=?,playlist_ref=?,playlist_base=?,create_intent=?,
             source_info=?,origin_complete=?,origin_total=? WHERE job_id=?",
            params![
                h.phase,
                Value::Object(h.timings.clone()).to_string(),
                h.playlist,
                json!(h.playlist_base).to_string(),
                h.create_intent,
                Value::Object(h.source_info.clone()).to_string(),
                h.source_info
                    .get("source_complete")
                    .and_then(Value::as_bool),
                h.source_info.get("source_total").and_then(Value::as_i64),
                job
            ],
        )?;
    }
    if save.bump {
        c.execute(
            "UPDATE jobs SET revision=?,updated_at_ms=? WHERE id=?",
            params![next, now, job],
        )?;
    }
    Ok(next)
}

pub(crate) async fn save(s: &Server, job: i64, mut save: Save) -> Result<i64> {
    Ok(s.store
        .facts
        .write(move |c| save_in(c, job, &mut save))?
        .await?)
}

/// Counts of 0.X `_progress`: disjoint processing states. Stored audio waiting for Navidrome is
/// not a failure.
fn progress(items: &[Item]) -> Map<String, Value> {
    let count = |states: &[&str]| {
        items
            .iter()
            .filter(|i| states.contains(&i.state.as_str()))
            .count()
    };
    let errors = count(&["not_found", "download_failed", "search_failed"]);
    let review = count(&["review"]);
    let mut out = Map::new();
    out.insert(
        "current".into(),
        json!(count(&[
            "ready",
            "indexing",
            "review",
            "not_found",
            "download_failed",
            "search_failed",
            "skipped",
            "source_unavailable"
        ])),
    );
    let outcome = |o: &str| {
        items
            .iter()
            .filter(|i| i.outcome.as_deref() == Some(o))
            .count()
    };
    out.insert("downloaded".into(), json!(outcome("downloaded")));
    out.insert("existing".into(), json!(outcome("existing")));
    out.insert("failed".into(), json!(review + errors));
    out.insert("needsReview".into(), json!(review));
    out.insert("errors".into(), json!(errors));
    out.insert("ready".into(), json!(count(&["ready"])));
    out.insert("indexing".into(), json!(count(&["indexing"])));
    out.insert("queued".into(), json!(count(&["pending"])));
    out.insert(
        "inProgress".into(),
        json!(count(&["searching", "downloading"])),
    );
    out.insert("skipped".into(), json!(count(&["skipped"])));
    out.insert(
        "legacySkipped".into(),
        json!(
            items
                .iter()
                .filter(|i| i.state == "skipped"
                    && i.detail.get("manual_pending") != Some(&json!(true)))
                .count()
        ),
    );
    out.insert("unavailable".into(), json!(count(&["source_unavailable"])));
    out
}

/// The phase a finished import shows (an older saved phase may say review only because it was
/// indexing).
pub(crate) fn finished_phase(items: &[Item], info: &Map<String, Value>) -> &'static str {
    let p = progress(items);
    if p["failed"] != json!(0) {
        "review"
    } else if p["indexing"] != json!(0) {
        "indexing_pending"
    } else if info.get("source_complete") != Some(&json!(true)) {
        "source_partial"
    } else {
        "complete"
    }
}

/// 0.X `_result`: what the web shows for one import.
fn view(imports: &Imports, job: &Job, items: &[Item], with_items: bool) -> Value {
    let run = imports.get(job.id);
    let progress = progress(items);
    let total = items.len();
    let complete = job.source_info.get("source_complete") == Some(&json!(true));
    let n = |k: &str| progress[k].as_u64().unwrap_or(0) as usize;
    let pending = job.state != "done"
        || job.error.as_deref().is_some_and(|e| !e.is_empty())
        || !complete
        || n("ready") + n("skipped") != total
        || n("legacySkipped") > 0;
    let phase = if job.state == "done" {
        finished_phase(items, &job.source_info).to_owned()
    } else {
        job.phase.clone()
    };
    let not_retrieved = match job.source_info.get("source_total") {
        Some(Value::Number(t)) => json!((t.as_u64().unwrap_or(0) as usize).saturating_sub(total)),
        _ => Value::Null,
    };
    let running = job.state == "running";
    let accepting = !running
        || run.as_ref().is_some_and(|r| {
            r.accepting.load(Ordering::SeqCst) && !r.cancelled.load(Ordering::SeqCst)
        });
    let failures: Vec<Value> = items
        .iter()
        .filter(|i| FAILED.contains(&i.state.as_str()))
        .map(|i| {
            json!(format!(
                "{} - {} — {}",
                i.text("artist"),
                i.text("title"),
                i.state
            ))
        })
        .collect();
    let mut out = Map::new();
    out.insert(
        "importId".into(),
        json!(downloads::public_text(&job.public)),
    );
    out.insert("name".into(), json!(job.name));
    out.insert(
        "status".into(),
        json!(if job.state == "paused" {
            "error"
        } else {
            job.state.as_str()
        }),
    );
    out.insert("resumeAvailable".into(), json!(job.state == "paused"));
    // Only for a saved choice that waits its turn: for this person's other import or the server.
    if job.state == "queued" {
        let what = match imports.full(job.account, job.id) {
            Some(Full::Account) => "account",
            _ => "server",
        };
        out.insert("waitingFor".into(), json!(what));
    }
    out.insert("hasPendingWork".into(), json!(pending));
    out.insert("total".into(), json!(total));
    out.insert("sourceInfo".into(), Value::Object(job.source_info.clone()));
    out.insert("notRetrieved".into(), not_retrieved);
    out.extend(progress);
    out.insert("playlistId".into(), json!(job.playlist));
    out.insert("error".into(), json!(job.error));
    out.insert("acceptingDecisions".into(), json!(accepting));
    out.insert("manualInboxAvailable".into(), json!(true));
    out.insert("revision".into(), json!(job.revision));
    out.insert("phase".into(), json!(phase));
    out.insert("timings".into(), Value::Object(job.timings.clone()));
    if with_items {
        out.insert("failures".into(), Value::Array(failures));
        out.insert(
            "items".into(),
            Value::Array(items.iter().map(Item::view).collect()),
        );
    }
    Value::Object(out)
}

/// The person's own import, or 404.
pub(crate) async fn owned(s: &Server, account: i64, id: &str) -> Result<(Job, Vec<Item>)> {
    let public = downloads::parse_public(id).ok_or_else(import_not_found)?;
    s.store
        .facts
        .read(move |c| {
            let job = c
                .query_row(
                    &format!(
                        "{JOB} WHERE j.public_id=? AND j.account_id=? AND j.kind='playlist_import'"
                    ),
                    params![public.as_slice(), account],
                    job_row,
                )
                .optional()?;
            Ok(match job {
                Some(job) => {
                    let items = load_items(c, job.id)?;
                    Some((job, items))
                }
                None => None,
            })
        })?
        .await?
        .ok_or_else(import_not_found)
}

async fn answer(s: &Server, job: i64) -> Result<Json<Value>> {
    let (job, items) = s
        .store
        .facts
        .read(move |c| {
            let job = load_job(c, job)?;
            Ok(match job {
                Some(job) => {
                    let items = load_items(c, job.id)?;
                    Some((job, items))
                }
                None => None,
            })
        })?
        .await?
        .ok_or_else(import_not_found)?;
    Ok(Json(view(&s.library.imports, &job, &items, true)))
}

/// The person may still write to a library of theirs (0.X `require_library_access`). Without a
/// managed installation that is one of the Navidrome libraries Navidrome lists for them.
pub(crate) async fn library_access(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
) -> Result<()> {
    if s.access.managed {
        require_library(s, p, grant).await?;
        return Ok(());
    }
    let account = p.id;
    let libraries: Vec<i64> = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare(
                "SELECT l.navidrome_library_id FROM account_libraries a
                 JOIN libraries l ON l.id=a.library_id WHERE a.account_id=?",
            )?;
            let ids = q
                .query_map([account], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<i64>>>()?;
            Ok(ids)
        })?
        .await?;
    if libraries.is_empty() {
        return Err(forbidden("assigned library required; sign in again"));
    }
    let folders = match subsonic(s, grant, "getMusicFolders", &[]).await {
        Ok(v) => v,
        Err(e) if e.status() == StatusCode::UNAUTHORIZED => return Err(e),
        Err(e) if e.status() == StatusCode::FORBIDDEN => {
            return Err(forbidden("library access is no longer permitted"));
        }
        Err(_) => return Err(unavailable("cannot verify current library access")),
    };
    let listed = folders["musicFolders"]["musicFolder"]
        .as_array()
        .is_some_and(|list| {
            list.iter()
                .any(|f| f["id"].as_i64().is_some_and(|id| libraries.contains(&id)))
        });
    if !listed {
        return Err(forbidden("library access is no longer permitted"));
    }
    still_valid(s, p).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpotifyRequest {
    url: String,
    #[serde(default)]
    playlist_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRequest {
    name: String,
    content: String,
    #[serde(default)]
    playlist_id: Option<String>,
}

fn chars_within(text: &str, min: usize, max: usize) -> bool {
    let n = text.chars().count();
    (min..=max).contains(&n)
}
fn valid_target(id: &Option<String>) -> bool {
    id.as_ref().is_none_or(|id| chars_within(id, 1, 128))
}

/// POST /api/import/spotify
async fn start_spotify(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: SpotifyRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if !chars_within(&body.url, 1, 2048) || !valid_target(&body.playlist_id) {
        return Err(invalid());
    }
    library_access(&s, &p, &grant).await?;
    if s.library.imports.account_running(p.id) {
        return Err(busy("an import is already running for this user"));
    }
    let started = std::time::Instant::now();
    let playlist = s
        .library
        .imports
        .spotify()
        .playlist(&body.url)
        .await
        .map_err(source_error)?;
    begin(
        s,
        p,
        grant,
        playlist,
        ("spotify", body.url),
        body.playlist_id,
        started,
        None,
    )
    .await
    .map(Json)
}

/// POST /api/import/file: the owner's own export, the complete alternative to a partial view.
async fn start_file(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: FileRequest = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if !chars_within(&body.name, 1, 150)
        || !chars_within(&body.content, 1, CONTENT_CHARS)
        || !valid_target(&body.playlist_id)
    {
        return Err(invalid());
    }
    library_access(&s, &p, &grant).await?;
    let started = std::time::Instant::now();
    let playlist = source::parse_export(&body.content, &body.name).map_err(source_error)?;
    begin(
        s,
        p,
        grant,
        playlist,
        ("file", String::new()),
        body.playlist_id,
        started,
        None,
    )
    .await
    .map(Json)
}

/// The library song of a position, as Navidrome lists it.
pub(crate) fn song_track(song: &Value) -> catalog::Track {
    let text = |k: &str, default: &str| {
        song[k]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or(default)
            .to_owned()
    };
    catalog::Track {
        source: catalog::Source::Navidrome,
        source_id: text("id", ""),
        title: text("title", "Unknown"),
        artist: text("artist", "Unknown"),
        album: text("album", ""),
        duration: song["duration"].as_f64().filter(|d| *d > 0.0),
        recording_mbid: None,
        artist_mbids: Vec::new(),
        isrc: None,
    }
}

/// 0.X `_same_song`: a library song already imported against a source row. Collaborators are
/// written differently by each source, so the main artist and the exact title identify it.
fn same_song(wanted: &Map<String, Value>, song: &Value) -> bool {
    use requiem_engine::text::{normalized, primary};
    let title = source_text(wanted.get("title").unwrap_or(&Value::Null));
    let artist = source_text(wanted.get("artist").unwrap_or(&Value::Null));
    let song_artist = song["artist"].as_str().unwrap_or("");
    normalized(&title) == normalized(song["title"].as_str().unwrap_or(""))
        && (normalized(&artist) == normalized(song_artist)
            || (!primary(&artist).is_empty() && primary(&artist) == primary(song_artist)))
}

/// 0.X `new_item`.
fn new_item(position: i64, track: Map<String, Value>) -> Item {
    let unavailable = track.get("source_unavailable") == Some(&json!(true));
    Item {
        position,
        track,
        state: if unavailable {
            "source_unavailable"
        } else {
            "pending"
        }
        .into(),
        ..Item::default()
    }
}

/// The report row of a source item: what the source said, kept as evidence (#76).
pub(crate) fn intern_source(
    c: &rusqlite::Connection,
    track: &Map<String, Value>,
) -> requiem_store::Result<i64> {
    use sha2::{Digest, Sha256};
    let text = |k: &str| source_text(track.get(k).unwrap_or(&Value::Null));
    let duration_ms = track
        .get("duration")
        .and_then(Value::as_f64)
        .map(|d| (d * 1000.0).round() as i64);
    let isrc = track.get("isrc").and_then(Value::as_str).map(str::to_owned);
    let canonical = serde_json::to_vec(&(
        "import",
        text("source_id"),
        text("title"),
        text("artist"),
        text("album"),
        duration_ms,
        &isrc,
    ))
    .unwrap_or_default();
    let digest = &Sha256::digest(&canonical)[..16];
    c.execute(
        "INSERT INTO track_reports(digest,source,source_id,title,artist_credit,album,duration_ms,isrc)
         VALUES(?,'import',?,?,?,?,?,?) ON CONFLICT(digest) DO NOTHING",
        params![
            digest,
            text("source_id"),
            text("title"),
            text("artist"),
            text("album"),
            duration_ms,
            isrc
        ],
    )?;
    Ok(c.query_row(
        "SELECT id FROM track_reports WHERE digest=?",
        [digest],
        |r| r.get(0),
    )?)
}

/// 0.X `_begin`: the job and its positions, recovered into an existing playlist when one is named,
/// then the worker.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn begin(
    s: App,
    p: session::Principal,
    grant: Credential,
    playlist: Playlist,
    (kind, source_ref): (&'static str, String),
    target: Option<String>,
    started: std::time::Instant,
    batch: Option<i64>,
) -> Result<Value> {
    let mut items: Vec<Item> = playlist
        .tracks
        .into_iter()
        .enumerate()
        .map(|(i, t)| new_item(i as i64, t))
        .collect();
    let mut base = Vec::new();
    if let Some(target) = &target {
        let current = crate::playlists::owned(&s, &p, &grant, target).await?;
        let entries = current["entry"].as_array().cloned().unwrap_or_default();
        base = crate::playlists::song_ids(&current);
        // Earlier imports kept no progress: rebuild an ordered subsequence from the source's
        // tags, and refuse a changed or foreign list.
        let mut cursor = 0;
        for song in &entries {
            let found = (cursor..items.len()).find(|i| same_song(&items[*i].track, song));
            let Some(found) = found else {
                return Err(conflict(
                    "playlist no longer matches source order; recovery needs review",
                ));
            };
            let track = song_track(song);
            items[found].state = "ready".into();
            items[found].outcome = Some("existing".into());
            items[found].song = Some(track.source_id.clone());
            items[found].song_track = Some(track);
            cursor = found + 1;
        }
    }
    still_valid(&s, &p).await?;
    let public = downloads::new_public_id()?;
    let account = p.id;
    let name = playlist.name.clone();
    let total = items.len();
    let mut timings = Map::new();
    timings.insert(
        "playlist".into(),
        json!((started.elapsed().as_secs_f64() * 1e6).round() / 1e6),
    );
    // The reservation comes first: a placeholder key until the rows exist.
    let placeholder = i64::from_le_bytes(public[..8].try_into().unwrap_or_default()) | i64::MIN;
    let run = s.library.imports.reserve(account, placeholder)?;
    let header_info = playlist.info.clone();
    let rows = items.clone();
    let written = s
        .store
        .facts
        .write(move |c| {
            let now = now_ms();
            c.execute(
                "INSERT INTO jobs(public_id,account_id,kind,state,created_at_ms,updated_at_ms,revision)
                 VALUES(?,?,'playlist_import','running',?,?,1)",
                params![public.as_slice(), account, now, now],
            )?;
            let job = c.last_insert_rowid();
            c.execute(
                "INSERT INTO imports(job_id,batch_job_id,source_kind,source_ref,source_name,
                 origin_complete,origin_total,playlist_ref,playlist_base,phase,source_info,timings)
                 VALUES(?,?,?,?,?,?,?,?,?,'playlist',?,?)",
                params![
                    job,
                    batch,
                    kind,
                    source_ref,
                    name,
                    header_info.get("source_complete").and_then(Value::as_bool),
                    header_info.get("source_total").and_then(Value::as_i64),
                    target,
                    json!(base).to_string(),
                    Value::Object(header_info.clone()).to_string(),
                    Value::Object(timings.clone()).to_string()
                ],
            )?;
            for item in &rows {
                let song = match &item.song_track {
                    Some(track) => Some(catalog::intern(c, track, now)?.0),
                    None => None,
                };
                let report = intern_source(c, &item.track)?;
                let source_id = item
                    .track
                    .get("source_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                c.execute(
                    "INSERT INTO import_positions(job_id,position,report_id,source_item_id,source_track,
                     state,track_id,outcome,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?)",
                    params![
                        job,
                        item.position,
                        report,
                        source_id,
                        Value::Object(item.track.clone()).to_string(),
                        item.state,
                        song,
                        item.outcome,
                        now
                    ],
                )?;
            }
            load_job(c, job)
        })
        .map_err(ApiError::from);
    let job = match written {
        Ok(w) => w.await.map_err(ApiError::from),
        Err(e) => Err(e),
    };
    let job = match job.and_then(|j| j.ok_or_else(import_not_found)) {
        Ok(job) => {
            let mut running = s.library.imports.lock();
            running.remove(&placeholder);
            running.insert(job.id, run.clone());
            job
        }
        Err(e) => {
            s.library.imports.release(placeholder);
            return Err(e);
        }
    };
    run::spawn(s.clone(), p, grant, job, run, false);
    Ok(json!({
        "importId": downloads::public_text(&public),
        "name": playlist.name,
        "total": total,
    }))
}

/// GET /api/imports: the person's latest imports, without their positions.
async fn list(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let account = p.id;
    let jobs = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare(&format!(
                "{JOB} WHERE j.account_id=? AND j.kind='playlist_import'
                 ORDER BY j.updated_at_ms DESC, j.id DESC LIMIT {LISTED}"
            ))?;
            let jobs = q
                .query_map([account], job_row)?
                .collect::<rusqlite::Result<Vec<Job>>>()?;
            let mut out = Vec::new();
            for job in jobs {
                let items = load_items(c, job.id)?;
                out.push((job, items));
            }
            Ok(out)
        })?
        .await?;
    let imports: Vec<Value> = jobs
        .iter()
        .map(|(job, items)| view(&s.library.imports, job, items, false))
        .collect();
    Ok(Json(json!({ "imports": imports })))
}

/// GET /api/import/{id}
async fn status(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let (job, items) = owned(&s, p.id, &id).await?;
    Ok(Json(view(&s.library.imports, &job, &items, true)))
}

#[derive(Deserialize)]
struct Revision {
    revision: i64,
}

/// DELETE /api/import/{id}: forget a stopped import's history only; never a playlist or audio.
async fn remove(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: Revision = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if body.revision < 0 {
        return Err(invalid());
    }
    let (job, _) = owned(&s, p.id, &id).await?;
    if job.state == "running"
        || s.library.imports.get(job.id).is_some()
        || body.revision != job.revision
    {
        return Err(conflict(
            "import changed or is running; reload before deleting",
        ));
    }
    let (row, expected) = (job.id, job.revision);
    let deleted = s
        .store
        .facts
        .write(move |c| {
            Ok(c.execute(
                "DELETE FROM jobs WHERE id=? AND revision=? AND state<>'running'",
                params![row, expected],
            )?)
        })?
        .await?;
    if deleted == 0 {
        return Err(conflict(
            "import changed or is running; reload before deleting",
        ));
    }
    s.library.imports.waiting.withdraw(row);
    Ok(Json(json!({ "deleted": true })))
}

/// POST /api/import/{id}/cancel: pause. A stopped import is marked paused too, which offers to
/// resume it.
async fn cancel(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let (job, _) = owned(&s, p.id, &id).await?;
    let mut header = Header::from(&job);
    // One that waits stops waiting and keeps its choices. If its turn came just now, it is running.
    s.library.imports.waiting.withdraw(job.id);
    if let Some(run) = s.library.imports.get(job.id) {
        run.cancelled.store(true, Ordering::SeqCst);
        run.stopped.store(true, Ordering::SeqCst);
        run.accepting.store(false, Ordering::SeqCst);
        *run.gate.lock().await = true;
        // The worker writes its own state when it stops.
        save(
            &s,
            job.id,
            Save {
                bump: true,
                ..Save::default()
            },
        )
        .await?;
    } else {
        header.state = "paused".into();
        if job.state == "queued" {
            header.phase = "paused".into();
        }
        save(
            &s,
            job.id,
            Save {
                header: Some(header),
                bump: true,
                ..Save::default()
            },
        )
        .await?;
    }
    answer(&s, job.id).await
}

/// The positions of a source read again (`refresh_source`): each position's source item, and the
/// positions the first read did not give.
fn replace_sources(
    c: &rusqlite::Connection,
    job: i64,
    merged: &[Item],
    original: usize,
) -> requiem_store::Result<()> {
    let now = now_ms();
    for item in merged {
        let report = intern_source(c, &item.track)?;
        let source_id = item
            .track
            .get("source_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let track = Value::Object(item.track.clone()).to_string();
        if (item.position as usize) < original {
            c.execute(
                "UPDATE import_positions SET report_id=?,source_item_id=?,source_track=? \
                 WHERE job_id=? AND position=?",
                params![report, source_id, track, job, item.position],
            )?;
        } else {
            c.execute(
                "INSERT INTO import_positions(job_id,position,report_id,source_item_id,source_track,
                 state,updated_at_ms) VALUES(?,?,?,?,?,?,?)",
                params![job, item.position, report, source_id, track, item.state, now],
            )?;
        }
    }
    let mut save = Save {
        items: merged
            .iter()
            .filter(|i| (i.position as usize) < original)
            .map(|i| (i.clone(), true))
            .collect(),
        ..Save::default()
    };
    save_in(c, job, &mut save)?;
    Ok(())
}
