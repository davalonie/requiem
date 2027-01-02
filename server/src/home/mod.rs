//! Inicio's generated lists (#88): the weekly discovery list, one mix per seed artist, the
//! similar artists' row and two lists made from the account's own history.
//!
//! 0.X built them from Aurral; 1.0 builds them itself with the providers of #86 and the engine
//! of #87 (see `docs/multiplatform/recommendations.md`, «Generated lists»). An update runs in
//! the background, at most once a day per account (sooner after a failure that may pass, and less
//! each time), when Inicio asks for the lists, or when the person asks for it (once a minute). The
//! lists are stored, so they survive reloads and devices; saving one makes an independent mixed
//! playlist.
mod blocks;
mod build;
mod choices;
mod continuation;
mod genres;
mod mixes;
mod profile;
mod radio;
mod releases;
#[cfg(test)]
mod tests;

use crate::{
    ApiError, Server,
    access::Credential,
    catalog,
    providers::{self, Lookup, Why},
    session,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use blocks::Blocks;
use build::{Context, Entry, Report, Weekly};
use jiff::{civil::Date, tz::TimeZone};
use profile::Profile;
pub(crate) use profile::{Heard, identify};
pub(crate) use releases::picture;
use requiem_contract::ErrorCode;
use requiem_store::now_ms;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, ApiError>;
type App = Arc<Server>;

const WEEKLY_NAME: &str = "Requiem semanal";
const WEEKLY_DESCRIPTION: &str =
    "Canciones elegidas a partir de los artistas que mas escuchas. Se renueva cada semana.";
const REPEAT_NAME: &str = "En bucle";
const REPEAT_DESCRIPTION: &str = "Lo que más has escuchado en los últimos 30 días.";
const REDISCOVER_NAME: &str = "Vuelve a escuchar";
const REDISCOVER_DESCRIPTION: &str =
    "Canciones que escuchabas a menudo y que llevan dos meses sin sonar.";
const FAILED: &str = "No se pudieron actualizar tus listas. Se conservan las anteriores.";
/// Whether the weekly list was activated; 0.X kept its Aurral flow instead.
pub(crate) const WEEKLY_SETTING: &str = "setting:home_weekly";
const CONTINUE_SETTING: &str = "setting:continue_similar";
/// Where the lists of each kind go on the shelf: the daily mix, the weekly one and the radar come
/// first, the history last.
const DAILY_SHELF: i64 = -2;
const RADAR_SHELF: i64 = 1;
const SIMILAR_SHELF: i64 = 10;
const GENRE_SHELF: i64 = 50;
const REREAD_AFTER_MS: i64 = 24 * 3600 * 1000;
/// After a failure that may pass: five minutes, twice as long each time it repeats, up to six hours.
const RETRY_AFTER_MS: i64 = 300 * 1000;
const RETRY_AT_MOST_MS: i64 = 6 * 3600 * 1000;
const REBUILD_AFTER_MS: i64 = 7 * 24 * 3600 * 1000;
const WEEK_MS: i64 = 7 * 24 * 3600 * 1000;
const MANUAL_EVERY: Duration = Duration::from_secs(60);
/// Updates running at once on the whole server: each one asks providers and the helper.
const RUNS: usize = 2;

/// Which accounts are updating, and when each last asked for it.
pub(crate) struct Home {
    running: Mutex<HashSet<i64>>,
    manual: Mutex<HashMap<i64, Instant>>,
    runs: Arc<tokio::sync::Semaphore>,
    pub(crate) calendar: releases::Calendar,
    radios: radio::Radios,
}
impl Default for Home {
    fn default() -> Self {
        Self {
            running: Mutex::default(),
            manual: Mutex::default(),
            runs: Arc::new(tokio::sync::Semaphore::new(RUNS)),
            calendar: releases::Calendar::default(),
            radios: radio::Radios::default(),
        }
    }
}
impl Home {
    fn running(&self, account: i64) -> bool {
        self.running.lock().unwrap().contains(&account)
    }
}

/// Clears the running mark however the update ends.
struct Running(App, i64);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.home.running.lock().unwrap().remove(&self.1);
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/home/playlists", get(playlists))
        .route("/api/home/playlists/refresh", post(refresh))
        .route("/api/home/weekly", post(weekly))
        .route("/api/home/artists", get(artists))
        .route("/api/home/playlists/{key}", get(playlist))
        .route("/api/home/playlists/{key}/save", post(save))
        .route("/api/home/settings", get(settings).put(write_settings))
        .route(
            "/api/home/lists",
            get(choices::lists).put(choices::write_lists),
        )
        .route(
            "/api/home/welcome",
            get(choices::read_welcome).put(choices::write_welcome),
        )
        .route("/api/home/blocks", get(blocks::listing).put(blocks::change))
        .route("/api/home/radio", post(radio::start))
        .route("/api/home/continue", post(continuation::continue_similar))
        .route("/api/home/releases", get(releases::listing))
        .route("/api/home/releases/{key}/cover", get(releases::cover))
        .route("/api/home/releases/{key}", get(releases::tracks))
}

fn key_valid(key: &str) -> bool {
    match key {
        "daily" | "weekly" | "radar" | "repeat" | "rediscover" => true,
        _ => match key.split_once(':') {
            Some(("similar", id)) => {
                id.len() == 36 && catalog::normalize_uuid(id).as_deref() == Some(id)
            }
            Some(("genre", slug)) => genres::find(slug).is_some(),
            _ => false,
        },
    }
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry).detail("playlist not found")
}

fn invalid() -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand)
}

// Storage ------------------------------------------------------------------------------------

pub(crate) fn setting(c: &Connection, account: i64, key: &str) -> rusqlite::Result<Option<Value>> {
    Ok(c.query_row(
        "SELECT value FROM account_settings WHERE account_id=? AND key=?",
        params![account, key],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .and_then(|v| serde_json::from_str(&v).ok()))
}

pub(crate) fn set_setting(
    c: &Connection,
    account: i64,
    key: &str,
    value: &Value,
) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO account_settings(account_id,key,value,updated_at_ms) VALUES(?,?,?,?)
         ON CONFLICT(account_id,key) DO UPDATE SET value=excluded.value,updated_at_ms=excluded.updated_at_ms",
        params![account, key, value.to_string(), now_ms()],
    )?;
    Ok(())
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct StateValue {
    #[serde(default)]
    had_listen: bool,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    weekly: Option<Report>,
    #[serde(default)]
    artists: Option<Vec<Value>>,
    /// The person's time zone, as their web last said it: when their day begins.
    #[serde(default)]
    zone: Option<String>,
    /// Why the last update left something out: what the providers answered.
    #[serde(default)]
    trouble: BTreeSet<Why>,
    /// Updates in a row that failed in a way that may pass.
    #[serde(default)]
    tries: u32,
    /// The providers were switched off, by the installation or by the person.
    #[serde(default)]
    closed: bool,
}
impl StateValue {
    /// Whether what is missing may come if it is asked for again soon.
    fn soon(&self) -> bool {
        self.trouble.iter().any(|why| why.passes())
    }

    /// What the person is told, when something is missing.
    fn reason(&self) -> Option<Why> {
        // Who has not listened yet misses nothing.
        if self.profile.as_deref() == Some("insufficient_profile") {
            return None;
        }
        if self.closed {
            return Some(Why::Disabled);
        }
        self.trouble.last().copied()
    }
}

fn retry_after(tries: u32) -> i64 {
    (RETRY_AFTER_MS << tries.saturating_sub(1).min(16)).min(RETRY_AT_MOST_MS)
}

/// The zone a day is counted in: the person's, or the server's while it is unknown.
fn zone(name: Option<&str>) -> TimeZone {
    name.filter(|n| !n.is_empty())
        .and_then(|n| TimeZone::get(n).ok())
        .unwrap_or_else(TimeZone::system)
}

fn day(ms: i64, zone: &TimeZone) -> Date {
    jiff::Timestamp::from_millisecond(ms)
        .unwrap_or_default()
        .to_zoned_datetime(zone.clone())
        .date()
}

struct Stored {
    checked_ms: i64,
    error: Option<String>,
    value: StateValue,
}

fn stored_state(c: &Connection, account: i64) -> rusqlite::Result<Option<Stored>> {
    c.query_row(
        "SELECT checked_at_ms,error,value FROM home_state WHERE account_id=?",
        [account],
        |r| {
            Ok(Stored {
                checked_ms: r.get(0)?,
                error: r.get(1)?,
                value: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
            })
        },
    )
    .optional()
}

fn has_listen(c: &Connection, account: i64) -> rusqlite::Result<bool> {
    Ok(c.query_row(
        "SELECT 1 FROM listens WHERE account_id=? LIMIT 1",
        [account],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

fn listened_since(c: &Connection, account: i64, ms: i64) -> rusqlite::Result<bool> {
    Ok(c.query_row(
        "SELECT 1 FROM listens WHERE account_id=? AND received_at_ms>? LIMIT 1",
        [account, ms],
        |_| Ok(()),
    )
    .optional()?
    .is_some())
}

/// 0.X `due`: never updated, a first listen after an empty profile, or 24 hours have passed. 1.0
/// also updates on the person's next day, for the daily mix, and as soon as the providers are
/// switched on again (`open`). 0.X tried again every five minutes while anything was missing; 1.0
/// waits longer each time, and only for what may change: a failure that may pass, or new listens
/// of a person whose artists are still unknown. A refusal or an empty answer waits for the next day.
fn due(
    c: &Connection,
    account: i64,
    now: i64,
    tz: Option<&str>,
    open: bool,
) -> rusqlite::Result<bool> {
    let Some(state) = stored_state(c, account)? else {
        return Ok(true);
    };
    let zone = zone(tz.or(state.value.zone.as_deref()));
    if day(now, &zone) > day(state.checked_ms, &zone) {
        return Ok(true);
    }
    if state.value.closed && open {
        return Ok(true);
    }
    let insufficient = state.value.profile.as_deref() == Some("insufficient_profile");
    if insufficient && !state.value.had_listen && has_listen(c, account)? {
        return Ok(true);
    }
    let waited = now - state.checked_ms;
    let wait = if state.error.is_some() || state.value.soon() {
        retry_after(state.value.tries)
    } else if insufficient
        && waited > RETRY_AFTER_MS
        && listened_since(c, account, state.checked_ms)?
    {
        RETRY_AFTER_MS
    } else {
        REREAD_AFTER_MS
    };
    Ok(waited > wait)
}

struct Row {
    key: String,
    name: String,
    description: String,
    state: String,
    error: Option<String>,
    updated_ms: i64,
}

fn rows(c: &Connection, account: i64, key: Option<&str>) -> rusqlite::Result<Vec<Row>> {
    let mut q = c.prepare_cached(
        "SELECT key,name,description,state,error,updated_at_ms FROM generated_playlists
         WHERE account_id=?1 AND (?2 IS NULL OR key=?2) ORDER BY shelf,key",
    )?;
    q.query_map(params![account, key], |r| {
        Ok(Row {
            key: r.get(0)?,
            name: r.get(1)?,
            description: r.get(2)?,
            state: r.get(3)?,
            error: r.get(4)?,
            updated_ms: r.get(5)?,
        })
    })?
    .collect()
}

/// A stored entry: its id, the song, its cover and the proposal it answers.
struct Listed {
    id: String,
    entry: Entry,
}

/// entry_id, report_id, cover, wanted.
type EntryRow = (Vec<u8>, i64, Option<String>, Option<String>);

fn entries(c: &Connection, account: i64, key: &str) -> requiem_store::Result<Vec<Listed>> {
    let mut q = c.prepare_cached(
        "SELECT entry_id,report_id,cover,wanted FROM generated_entries
         WHERE account_id=? AND key=? ORDER BY position",
    )?;
    let rows: Vec<EntryRow> = q
        .query_map(params![account, key], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, report, cover, wanted) in rows {
        if let Some(track) = catalog::report(c, report)? {
            out.push(Listed {
                id: crate::playlists::uuid_text(&id),
                entry: Entry {
                    track,
                    cover,
                    wanted: wanted.and_then(|w| serde_json::from_str(&w).ok()),
                },
            });
        }
    }
    Ok(out)
}

/// One list to write: `entries` `None` keeps the stored songs. `touch` says whether its songs
/// changed, so `updated` still tells when they last did.
struct Write {
    key: String,
    name: String,
    description: String,
    state: &'static str,
    error: Option<String>,
    entries: Option<Vec<Entry>>,
    touch: bool,
    shelf: i64,
}

fn write(c: &Connection, account: i64, w: Write) -> requiem_store::Result<()> {
    let now = now_ms();
    let old: Option<i64> = c
        .query_row(
            "SELECT updated_at_ms FROM generated_playlists WHERE account_id=? AND key=?",
            params![account, w.key],
            |r| r.get(0),
        )
        .optional()?;
    let updated = match old {
        Some(old) if !w.touch => old,
        _ => now,
    };
    c.execute(
        "INSERT INTO generated_playlists(account_id,key,name,description,state,error,shelf,updated_at_ms)
         VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(account_id,key) DO UPDATE SET name=excluded.name,
         description=excluded.description,state=excluded.state,error=excluded.error,
         shelf=excluded.shelf,updated_at_ms=excluded.updated_at_ms",
        params![account, w.key, w.name, w.description, w.state, w.error, w.shelf, updated],
    )?;
    if let Some(list) = w.entries {
        c.execute(
            "DELETE FROM generated_entries WHERE account_id=? AND key=?",
            params![account, w.key],
        )?;
        // The person may have blocked something while the list was being made.
        let blocks = Blocks::read(c, account)?;
        let list = list.iter().filter(|e| blocks.allows(&e.track));
        let mut insert = c.prepare_cached(
            "INSERT INTO generated_entries(account_id,key,position,entry_id,track_id,report_id,cover,wanted)
             VALUES(?,?,?,?,?,?,?,?)",
        )?;
        for (position, e) in list.enumerate() {
            let (track, report) = catalog::intern(c, &e.track, now)?;
            let mut id = [0u8; 16];
            getrandom::fill(&mut id)
                .map_err(|e| requiem_store::StoreError::from(std::io::Error::other(e)))?;
            id[6] = (id[6] & 0x0f) | 0x40;
            id[8] = (id[8] & 0x3f) | 0x80;
            insert.execute(params![
                account,
                w.key,
                position as i64,
                &id[..],
                track,
                report,
                e.cover,
                e.wanted.as_ref().map(|w| json!([w.0, w.1]).to_string()),
            ])?;
        }
    }
    Ok(())
}

fn remove(c: &Connection, account: i64, key: &str) -> rusqlite::Result<()> {
    c.execute(
        "DELETE FROM generated_playlists WHERE account_id=? AND key=?",
        params![account, key],
    )?;
    Ok(())
}

// What the web reads ---------------------------------------------------------------------------

fn kind(key: &str) -> &'static str {
    match choices::group(key) {
        "daily" => "daily",
        "weekly" => "weekly",
        "radar" => "radar",
        "genre" => "genre",
        "repeat" | "rediscover" => "history",
        _ => "similar",
    }
}

/// 0.X `cover_refs`: the first four distinct songs, with the cover stored for them.
fn cover_refs(list: &[Listed]) -> Vec<Value> {
    let mut seen = HashSet::new();
    list.iter()
        .filter(|e| seen.insert((e.entry.track.source, e.entry.track.source_id.clone())))
        .take(4)
        .map(|e| {
            json!({"source": e.entry.track.source, "source_id": e.entry.track.source_id,
                   "cover": e.entry.cover})
        })
        .collect()
}

fn public(row: &Row, list: &[Listed], detail: bool) -> Value {
    let mut out = json!({
        "key": row.key,
        "kind": kind(&row.key),
        "name": if row.key == "weekly" { WEEKLY_NAME } else { &row.name },
        "description": row.description,
        "state": row.state,
        "error": row.error,
        "updated": row.updated_ms / 1000,
        "count": list.len(),
        "covers": cover_refs(list),
    });
    if detail {
        out["items"] = list
            .iter()
            .map(|e| {
                let mut item = json!({"id": e.id, "track": e.entry.track, "cover": e.entry.cover});
                if let Some((artist, title)) = &e.entry.wanted {
                    item["wanted"] = json!([artist, title]);
                }
                item
            })
            .collect();
    }
    out
}

/// `started` says an update is running for this request: it shows as updating even when it
/// already finished, as 0.X's queued task did.
async fn status(s: &App, account: i64, started: bool) -> Result<Value> {
    let running = started || s.home.running(account);
    let stored = s
        .store
        .facts
        .read(move |c| Ok(stored_state(c, account)?))?
        .await?;
    Ok(match stored {
        None => json!({"updating": running, "checked": null, "profile": null, "weekly": null,
                       "error": null}),
        Some(st) => {
            let mut out = json!({
                "updating": running,
                "checked": st.checked_ms / 1000,
                "profile": st.value.profile,
                "weekly": st.value.weekly,
                "error": if running { None } else { st.error },
            });
            if let Some(why) = st.value.reason() {
                out["reason"] = json!(why);
            }
            out
        }
    })
}

// Updating ---------------------------------------------------------------------------------------

/// 0.X `refresh`: start this account's update unless one is running; a manual one at most once
/// a minute, an automatic one only when due. Whether an update is running.
async fn start(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    again: Again,
    tz: Option<String>,
) -> Result<bool> {
    if s.home.running(p.id) {
        return Ok(true);
    }
    if again != Again::Due {
        let mut asked = s.home.manual.lock().unwrap();
        let now = Instant::now();
        if asked
            .get(&p.id)
            .is_some_and(|last| now.duration_since(*last) < MANUAL_EVERY)
        {
            return Err(
                ApiError::new(StatusCode::TOO_MANY_REQUESTS, ErrorCode::InvalidCommand)
                    .detail("Espera un minuto antes de volver a actualizar."),
            );
        }
        asked.insert(p.id, now);
        s.providers.retry_denied();
    } else {
        let account = p.id;
        let open = providers::allowed(s, account).await;
        let now = now_ms();
        let tz = tz.clone();
        if !s
            .store
            .facts
            .read(move |c| Ok(due(c, account, now, tz.as_deref(), open)?))?
            .await?
        {
            return Ok(false);
        }
    }
    if !s.home.running.lock().unwrap().insert(p.id) {
        return Ok(true);
    }
    let marker = Running(s.clone(), p.id);
    tokio::spawn(run(s.clone(), p.clone(), grant.clone(), again, tz, marker));
    Ok(true)
}

/// What an update rebuilds: what is due, every list, or one alone.
#[derive(Clone, PartialEq)]
enum Again {
    Due,
    All,
    List(String),
}
impl Again {
    /// Whether the person asked for this list now.
    fn asks(&self, key: &str) -> bool {
        match self {
            Again::Due => false,
            Again::All => true,
            Again::List(one) => one == key,
        }
    }

    /// Whether this update looks at a group of lists at all.
    fn covers(&self, group: &str) -> bool {
        match self {
            Again::List(one) => choices::group(one) == group,
            _ => true,
        }
    }
}

async fn run(
    s: App,
    p: session::Principal,
    grant: Credential,
    again: Again,
    tz: Option<String>,
    _marker: Running,
) {
    let Ok(_slot) = s.home.runs.clone().acquire_owned().await else {
        return;
    };
    let account = p.id;
    let read = s.store.facts.read(move |c| {
        let stored = stored_state(c, account)?.and_then(|st| st.value.zone);
        Ok((has_listen(c, account)?, stored))
    });
    let (had_listen, stored) = match read {
        Ok(read) => read.await.unwrap_or_default(),
        Err(_) => Default::default(),
    };
    // An unknown name is not kept: it would hide the server's zone for ever.
    let tz = tz.filter(|n| TimeZone::get(n).is_ok()).or(stored);
    let today = day(now_ms(), &zone(tz.as_deref()));
    let Ok(cx) = Context::open(&s, &p, &grant).await else {
        return;
    };
    let mut done = Done::default();
    let pass = mixes::Pass {
        cx: &cx,
        again: &again,
        today,
        zone: zone(tz.as_deref()),
    };
    let error = update(&pass, &mut done).await.err().map(|_| FAILED);
    let value = move |before: StateValue| {
        let mut value = StateValue {
            had_listen,
            profile: done.profile.or(before.profile),
            weekly: done.report.or(before.weekly),
            artists: done.artists.or(before.artists),
            zone: tz,
            trouble: done.trouble.unwrap_or(before.trouble),
            tries: 0,
            closed: done.closed.unwrap_or(before.closed),
        };
        if error.is_some() || value.soon() {
            value.tries = before.tries + 1;
        }
        value
    };
    let written = s.store.facts.write(move |c| {
        let before = stored_state(c, account)?
            .map(|st| st.value)
            .unwrap_or_default();
        c.execute(
            "INSERT INTO home_state(account_id,checked_at_ms,error,value) VALUES(?,?,?,?)
             ON CONFLICT(account_id) DO UPDATE SET checked_at_ms=excluded.checked_at_ms,
             error=excluded.error,value=excluded.value",
            params![
                account,
                now_ms(),
                error,
                serde_json::to_string(&value(before)).unwrap_or_else(|_| "{}".into())
            ],
        )?;
        Ok(())
    });
    if let Ok(written) = written {
        let _ = written.await;
    }
}

/// What one update learned, kept even when a later step fails.
#[derive(Default)]
struct Done {
    profile: Option<String>,
    report: Option<Report>,
    artists: Option<Vec<Value>>,
    trouble: Option<BTreeSet<Why>>,
    closed: Option<bool>,
}

async fn update(pass: &mixes::Pass<'_>, done: &mut Done) -> Result<()> {
    let (cx, again) = (pass.cx, pass.again);
    let account = cx.p.id;
    let hidden =
        cx.s.store
            .facts
            .read(move |c| Ok(choices::hidden(c, account)?))?
            .await?;
    let builds = |group: &str| again.covers(group) && !hidden.contains(group);
    prune(cx).await?;
    // First, because it asks nobody: a person with a history sees something at once.
    history_pass(cx, &builds).await?;
    if matches!(again, Again::List(key) if kind(key) == "history") {
        return Ok(());
    }
    choices::evidence(cx).await?;
    let profile = profile::build(cx.s, account).await?;
    done.profile = Some(profile.state.clone());
    cx.active().await?;
    if builds("weekly") {
        done.report = weekly_pass(cx, &profile, again.asks("weekly")).await?;
    }
    profile.trouble.iter().for_each(|why| cx.note(*why));
    let mut songs = HashMap::new();
    if builds("similar") {
        similar_pass(cx, &profile, again, &mut songs).await?;
    }
    if builds("genre") {
        pass.genres(&profile, &mut songs).await?;
    }
    if builds("radar") && again.asks("radar") {
        // Otherwise the calendar builds it, once it knows the week's releases.
        pass.radar().await?;
    }
    if builds("daily") {
        pass.daily(&profile).await?;
    }
    if matches!(again, Again::List(_)) {
        return Ok(());
    }
    let known = if *again == Again::All {
        Vec::new()
    } else {
        cx.s.store
            .facts
            .read(move |c| Ok(stored_state(c, account)?))?
            .await?
            .and_then(|st| st.value.artists)
            .unwrap_or_default()
    };
    let row = build::artist_row(cx, &profile, &known).await;
    cx.active().await?;
    if !row.is_empty() || profile.state != "unavailable" {
        done.artists = Some(row);
    }
    let open = providers::allowed(cx.s, account).await;
    done.closed = Some(!open);
    // Switched off, there is nothing to wait for.
    done.trouble = Some(if open { cx.trouble() } else { BTreeSet::new() });
    Ok(())
}

/// Takes out of the stored lists what this person can no longer play: a song deleted, or in a
/// library taken from them, or from a source no longer allowed. What is left stays, and a list with
/// nothing left goes, so the update that follows builds it again.
async fn prune(cx: &Context<'_>) -> Result<()> {
    let account = cx.p.id;
    let stored: Vec<(String, Vec<Listed>)> =
        cx.s.store
            .facts
            .read(move |c| {
                let rows = rows(c, account, None)?.into_iter();
                rows.map(|row| Ok((entries(c, account, &row.key)?, row)))
                    .map(|read| read.map(|(list, row)| (row.key, list)))
                    .collect()
            })?
            .await?;
    let listed = stored.iter().flat_map(|(_, list)| list);
    cx.check(listed.map(|e| &e.entry.track)).await;
    cx.active().await?;
    let gone: Vec<Gone> = stored
        .into_iter()
        .filter_map(|(key, list)| unfit(key, list, |t| cx.playable(t)))
        .collect();
    if gone.is_empty() {
        return Ok(());
    }
    cx.s.store
        .facts
        .write(move |c| Ok(discard(c, account, &gone)?))?
        .await
        .map_err(Into::into)
}

/// Songs to take out of one stored list.
struct Gone {
    key: String,
    out: Vec<String>,
    nothing_left: bool,
}

/// The songs of a list that no longer fit in it, when there are any.
fn unfit(key: String, list: Vec<Listed>, fits: impl Fn(&catalog::Track) -> bool) -> Option<Gone> {
    let all = list.len();
    let out: Vec<String> = list
        .into_iter()
        .filter(|e| !fits(&e.entry.track))
        .map(|e| e.id.replace('-', ""))
        .collect();
    (!out.is_empty()).then_some(Gone {
        nothing_left: out.len() == all,
        key,
        out,
    })
}

fn discard(c: &Connection, account: i64, gone: &[Gone]) -> rusqlite::Result<()> {
    for Gone {
        key,
        out,
        nothing_left,
    } in gone
    {
        for id in out {
            c.execute(
                "DELETE FROM generated_entries
                 WHERE account_id=? AND key=? AND lower(hex(entry_id))=?",
                params![account, key, id],
            )?;
        }
        if *nothing_left && key == "weekly" {
            // The person activated it: it stays, waiting for songs.
            c.execute(
                "UPDATE generated_playlists SET state='empty'
                 WHERE account_id=? AND key=? AND state='ready'",
                params![account, key],
            )?;
        } else if *nothing_left {
            remove(c, account, key)?;
        }
    }
    Ok(())
}

async fn stored_list(cx: &Context<'_>, key: &'static str) -> Result<(bool, Vec<Entry>)> {
    let account = cx.p.id;
    Ok(cx
        .s
        .store
        .facts
        .read(move |c| {
            let exists = !rows(c, account, Some(key))?.is_empty();
            let list = entries(c, account, key)?;
            Ok((exists, list.into_iter().map(|e| e.entry).collect()))
        })?
        .await?)
}

async fn save_list(cx: &Context<'_>, w: Write) -> Result<()> {
    let account = cx.p.id;
    let p = cx.p.clone();
    cx.s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            write(c, account, w)?;
            Ok(Ok(()))
        })?
        .await?
}

async fn drop_list(cx: &Context<'_>, key: String) -> Result<()> {
    let account = cx.p.id;
    cx.s.store
        .facts
        .write(move |c| Ok(remove(c, account, &key)?))?
        .await
        .map_err(Into::into)
}

fn same_songs(a: &[Entry], b: &[Entry]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.track.source == y.track.source && x.track.source_id == y.track.source_id
        })
}

/// 0.X `build_weekly`: offered once there are identified seeds, built once activated. A failed or
/// empty pass never replaces a playable list.
async fn weekly_pass(
    cx: &Context<'_>,
    profile: &Profile,
    other_songs: bool,
) -> Result<Option<Report>> {
    let account = cx.p.id;
    let active =
        cx.s.store
            .facts
            .read(move |c| Ok(setting(c, account, WEEKLY_SETTING)?))?
            .await?
            == Some(json!(true));
    let (exists, previous) = stored_list(cx, "weekly").await?;
    let list =
        |state: &'static str, error: Option<&str>, entries: Option<Vec<Entry>>, touch| Write {
            key: "weekly".into(),
            name: WEEKLY_NAME.into(),
            description: WEEKLY_DESCRIPTION.into(),
            state,
            error: error.map(str::to_owned),
            entries,
            touch,
            shelf: 0,
        };
    if !active {
        if !previous.is_empty() || profile.seeds.iter().any(|s| s.status == "identified") {
            save_list(cx, list("inactive", None, None, false)).await?;
        } else if exists {
            // Without identified artists the weekly list cannot be activated: it is not offered.
            drop_list(cx, "weekly".into()).await?;
        }
        return Ok(None);
    }
    let week = (now_ms() / WEEK_MS) as u64;
    Ok(Some(
        match build::weekly(cx, profile, &previous, week, other_songs).await? {
            Weekly::Nothing {
                message,
                report,
                failed,
            } => {
                let state = match (previous.is_empty(), failed) {
                    (false, _) => "ready",
                    (true, true) => "error",
                    (true, false) => "empty",
                };
                save_list(cx, list(state, Some(message), None, false)).await?;
                report
            }
            Weekly::Built {
                entries,
                report,
                failed,
            } => {
                let touch = !exists || !same_songs(&entries, &previous);
                let error =
                    failed.then_some("Algunas canciones no pudieron consultarse; se reintentara.");
                save_list(cx, list("ready", error, Some(entries), touch)).await?;
                report
            }
        },
    ))
}

/// 0.X `build_similar`: one mix per identified seed, rebuilt weekly, dropped when the seed leaves
/// the month's ranking.
async fn similar_pass(
    cx: &Context<'_>,
    profile: &Profile,
    again: &Again,
    cache: &mut HashMap<String, Vec<Entry>>,
) -> Result<()> {
    let account = cx.p.id;
    let seeds: Vec<_> = profile
        .seeds
        .iter()
        .filter(|s| s.status == "identified" && s.mbid.is_some())
        .collect();
    let stored =
        cx.s.store
            .facts
            .read(move |c| Ok(rows(c, account, None)?))?
            .await?;
    let now = now_ms();
    for (index, seed) in seeds.iter().enumerate() {
        let key = format!("similar:{}", seed.mbid.as_deref().unwrap_or(""));
        if !key_valid(&key) {
            continue;
        }
        let row = stored.iter().find(|r| r.key == key);
        if matches!(again, Again::List(_)) && !again.asks(&key) {
            continue;
        }
        if let Some(row) = row
            && !again.asks(&key)
            && row.state == "ready"
            && now - row.updated_ms < REBUILD_AFTER_MS
        {
            continue;
        }
        let related: Vec<(&str, &str)> = profile
            .artists
            .iter()
            .filter(|a| a.seeds.iter().any(|s| Some(&s.mbid) == seed.mbid.as_ref()))
            .map(|a| (a.name.as_str(), a.mbid.as_str()))
            .take(10)
            .collect();
        if related.is_empty() {
            continue;
        }
        let mut per_artist = Vec::new();
        for (name, mbid) in &related {
            per_artist.push(build::artist_songs(cx, name, mbid, cache).await?);
        }
        let items = build::round_robin(&per_artist);
        cx.active().await?;
        let used: Vec<&str> = related
            .iter()
            .zip(&per_artist)
            .filter(|(_, songs)| !songs.is_empty())
            .map(|((name, _), _)| *name)
            .collect();
        let shelf = SIMILAR_SHELF + index as i64;
        if items.is_empty() {
            if let Some(row) = row {
                save_list(
                    cx,
                    Write {
                        key: key.clone(),
                        name: row.name.clone(),
                        description: row.description.clone(),
                        state: if row.state == "ready" { "ready" } else { "error" },
                        error: Some(
                            "No hay canciones disponibles ahora mismo; se conserva la ultima version."
                                .into(),
                        ),
                        entries: None,
                        touch: false,
                        shelf,
                    },
                )
                .await?;
            }
            continue;
        }
        let names = if used.len() > 3 {
            format!("{} y mas", used[..3].join(", "))
        } else {
            build::listed(&used)
        };
        save_list(
            cx,
            Write {
                key,
                name: format!("Mix {}", seed.name).chars().take(150).collect(),
                description: format!("Artistas similares a {}: {names}.", seed.name),
                state: "ready",
                error: None,
                entries: Some(items),
                touch: true,
                shelf,
            },
        )
        .await?;
    }
    if matches!(
        profile.state.as_str(),
        "ready" | "no_similar_results" | "insufficient_profile"
    ) {
        let keep: BTreeSet<String> = seeds
            .iter()
            .filter_map(|s| Some(format!("similar:{}", s.mbid.as_deref()?)))
            .collect();
        for row in stored.iter().filter(|r| r.key.starts_with("similar:")) {
            if !keep.contains(&row.key) {
                drop_list(cx, row.key.clone()).await?;
            }
        }
    }
    Ok(())
}

/// The two lists from the account's own history (new in 1.0). A list without enough songs is
/// not offered.
async fn history_pass(cx: &Context<'_>, builds: &impl Fn(&str) -> bool) -> Result<()> {
    if !builds("repeat") && !builds("rediscover") {
        return Ok(());
    }
    let lists = build::local(cx).await?;
    let names = [
        ("repeat", REPEAT_NAME, REPEAT_DESCRIPTION),
        ("rediscover", REDISCOVER_NAME, REDISCOVER_DESCRIPTION),
    ];
    for ((key, name, description), list) in names.into_iter().zip(lists) {
        if !builds(key) {
            continue;
        }
        let (exists, previous) = stored_list(cx, key).await?;
        if list.is_empty() {
            if exists {
                drop_list(cx, key.into()).await?;
            }
            continue;
        }
        let touch = !exists || !same_songs(&list, &previous);
        save_list(
            cx,
            Write {
                key: key.into(),
                name: name.into(),
                description: description.into(),
                state: "ready",
                error: None,
                entries: Some(list),
                touch,
                shelf: if key == "repeat" { 100 } else { 101 },
            },
        )
        .await?;
    }
    Ok(())
}

// Routes ------------------------------------------------------------------------------------------

async fn summaries(s: &App, account: i64) -> Result<Vec<Value>> {
    Ok(s.store
        .facts
        .read(move |c| {
            let mut out = Vec::new();
            let hidden = choices::hidden(c, account)?;
            for row in rows(c, account, None)? {
                if hidden.contains(choices::group(&row.key)) {
                    continue;
                }
                let list = entries(c, account, &row.key)?;
                out.push(public(&row, &list, false));
            }
            Ok(out)
        })?
        .await?)
}

/// What the web may add to a request for its lists.
#[derive(Deserialize)]
struct Wish {
    /// Its time zone, such as `Europe/Madrid`.
    tz: Option<String>,
    /// The only list to rebuild.
    only: Option<String>,
}

async fn playlists(
    State(s): State<App>,
    headers: HeaderMap,
    Query(wish): Query<Wish>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let started = start(&s, &p, &grant, Again::Due, wish.tz).await?;
    Ok(Json(json!({
        "playlists": summaries(&s, p.id).await?,
        "status": status(&s, p.id, started).await?,
    })))
}

async fn refresh(
    State(s): State<App>,
    headers: HeaderMap,
    Query(wish): Query<Wish>,
) -> Result<Response> {
    let (p, grant) = session::grant(&s, &headers).await?;
    crate::library::still_valid(&s, &p).await?;
    let again = match wish.only {
        None => Again::All,
        Some(key) if key_valid(&key) => Again::List(key),
        Some(_) => return Err(not_found()),
    };
    let started = start(&s, &p, &grant, again, wish.tz).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"status": status(&s, p.id, started).await?})),
    )
        .into_response())
}

/// Activates the weekly list and builds it at once. 0.X first created a private Aurral flow and
/// could refuse when Aurral did; 1.0 has nothing to refuse.
async fn weekly(State(s): State<App>, headers: HeaderMap) -> Result<Response> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let account = p.id;
    let check = p.clone();
    s.store
        .facts
        .write(move |c| {
            if !check.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            set_setting(c, account, WEEKLY_SETTING, &json!(true))?;
            Ok(Ok(()))
        })?
        .await??;
    s.home.manual.lock().unwrap().remove(&account);
    let started = start(&s, &p, &grant, Again::All, None).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"status": status(&s, account, started).await?})),
    )
        .into_response())
}

async fn artists(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let account = p.id;
    let stored = s
        .store
        .facts
        .read(move |c| Ok(stored_state(c, account)?))?
        .await?;
    let row = stored.and_then(|st| st.value.artists).unwrap_or_default();
    Ok(Json(json!({"artists": row})))
}

async fn detail(s: &App, account: i64, key: String) -> Result<Value> {
    if !key_valid(&key) {
        return Err(not_found());
    }
    s.store
        .facts
        .read(move |c| {
            let Some(row) = rows(c, account, Some(&key))?.into_iter().next() else {
                return Ok(Err(not_found()));
            };
            let list = entries(c, account, &key)?;
            Ok(Ok(public(&row, &list, true)))
        })?
        .await?
}

async fn playlist(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    Ok(Json(detail(&s, p.id, key).await?))
}

/// 0.X `save_copy`: an independent mixed playlist named after the list and the day its songs last
/// changed; later updates never rewrite it.
async fn save(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response> {
    let p = session::current(&s, &headers).await?;
    crate::library::still_valid(&s, &p).await?;
    let source = detail(&s, p.id, key).await?;
    let items = source["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return Err(
            ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand)
                .detail("esta lista todavia no tiene canciones"),
        );
    }
    let account = p.id;
    let state = s
        .store
        .facts
        .read(move |c| Ok(stored_state(c, account)?))?
        .await?;
    let zone = zone(state.and_then(|st| st.value.zone).as_deref());
    let day = day(source["updated"].as_i64().unwrap_or(0) * 1000, &zone).strftime("%d/%m/%Y");
    let name: String = format!("{} · {day}", source["name"].as_str().unwrap_or(""))
        .chars()
        .take(150)
        .collect();
    let tracks = items
        .into_iter()
        .take(500)
        .filter_map(|i| serde_json::from_value::<catalog::Track>(i["track"].clone()).ok())
        .collect();
    let (id, name, count) = crate::playlists::save_copy(&s, p, name, tracks).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "name": name, "count": count})),
    )
        .into_response())
}

async fn settings(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let account = p.id;
    let stored = s
        .store
        .facts
        .read(move |c| Ok(setting(c, account, CONTINUE_SETTING)?))?
        .await?;
    let enabled = stored.is_none_or(|v| v.as_bool().unwrap_or(true));
    Ok(Json(json!({"continue_similar": enabled})))
}

/// Pydantic's lax boolean: a JSON boolean, 0 or 1, or one of its words.
fn lax_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_f64() {
            Some(0.0) => Some(false),
            Some(1.0) => Some(true),
            _ => None,
        },
        Value::String(text) => match text.to_lowercase().as_str() {
            "0" | "off" | "f" | "false" | "n" | "no" => Some(false),
            "1" | "on" | "t" | "true" | "y" | "yes" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

async fn write_settings(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: serde_json::Map<String, Value> =
        serde_json::from_slice(&body).map_err(|_| invalid())?;
    if body.len() != 1 {
        return Err(invalid());
    }
    let enabled = body
        .get("continue_similar")
        .and_then(lax_bool)
        .ok_or_else(invalid)?;
    let account = p.id;
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            set_setting(c, account, CONTINUE_SETTING, &json!(enabled))?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({"continue_similar": enabled})))
}

#[cfg(test)]
mod unit {
    use super::{key_valid, lax_bool};
    use serde_json::json;

    #[test]
    fn only_known_keys_name_a_list() {
        assert!(key_valid("weekly"));
        assert!(key_valid("similar:0383dadf-2a4e-4d10-a46a-e9e041da8eb3"));
        assert!(!key_valid("similar:0383DADF-2a4e-4d10-a46a-e9e041da8eb3"));
        assert!(key_valid("daily") && key_valid("radar") && key_valid("genre:hip-hop"));
        assert!(!key_valid("genre:polka") && !key_valid("genre:") && !key_valid("genre"));
        assert!(!key_valid("@status"));
    }

    #[test]
    fn settings_read_booleans_as_pydantic_did() {
        assert_eq!(lax_bool(&json!("Yes")), Some(true));
        assert_eq!(lax_bool(&json!(0)), Some(false));
        assert_eq!(lax_bool(&json!(2)), None);
        assert_eq!(lax_bool(&json!(null)), None);
    }
}
