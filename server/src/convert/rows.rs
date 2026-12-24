//! The rows of each account, one table after another. A row is converted whole or kept in
//! `migration_issues` with the reason; nothing is dropped in silence.
use super::{
    Options, Report, Result, Stop,
    people::{self, NOBODY, Owner, People},
    source::{Source, public_id},
};
use crate::{
    catalog::{self, Track},
    library::imports::{self, Item},
    listening::{Listen, uuid_bytes},
};
use fernet::Fernet;
use requiem_store::{StoreError, now_ms, recover_interrupted_jobs};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, params, types::ValueRef};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Rows written before each commit.
const BATCH: usize = 2000;

pub(super) enum Bad {
    /// This row cannot be converted; the others can.
    Row(&'static str),
    Stop(Stop),
}
impl From<rusqlite::Error> for Bad {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::ConstraintViolation) => Self::Row("a value 1.0 does not accept"),
            Some(_) => Self::Stop(e.into()),
            // A column of another type than 0.X writes.
            None => Self::Row("unreadable"),
        }
    }
}
impl From<StoreError> for Bad {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Sqlite(e) => e.into(),
            e => Self::Stop(e.into()),
        }
    }
}
impl From<serde_json::Error> for Bad {
    fn from(_: serde_json::Error) -> Self {
        Self::Row("unreadable")
    }
}
type Done = std::result::Result<(), Bad>;

pub(super) fn seconds(at: f64) -> i64 {
    (at * 1000.0).round() as i64
}

/// A row as JSON, for `migration_issues`. A sealed credential never goes into it.
fn as_json(row: &Row) -> Value {
    let names = row.as_ref().column_names();
    let mut out = Map::new();
    for (i, name) in names.enumerate() {
        if name == "credential" {
            continue;
        }
        let value = match row.get_ref(i) {
            Ok(ValueRef::Integer(n)) => json!(n),
            Ok(ValueRef::Real(n)) => json!(n),
            Ok(ValueRef::Text(t)) => json!(String::from_utf8_lossy(t)),
            Ok(ValueRef::Blob(b)) => {
                json!(b.iter().map(|b| format!("{b:02x}")).collect::<String>())
            }
            Ok(ValueRef::Null) | Err(_) => Value::Null,
        };
        out.insert(name.to_owned(), value);
    }
    Value::Object(out)
}

struct Table<'a> {
    file: &'static str,
    name: &'static str,
    owner: &'static str,
    columns: &'static str,
    order: &'static str,
    from: &'a Connection,
}

struct Convert<'a> {
    dst: &'a Connection,
    people: &'a People,
    options: &'a Options,
    report: &'a mut Report,
    pending: usize,
}

impl Convert<'_> {
    fn step(&mut self) -> Result<()> {
        self.pending += 1;
        if self.pending >= BATCH {
            self.pending = 0;
            self.dst.execute_batch("COMMIT; BEGIN IMMEDIATE;")?;
        }
        Ok(())
    }

    /// Keeps a row aside. Without a decision it blocks the activation.
    fn aside(&mut self, t: &Table, owner: &str, row: &Row, why: &str, decided: bool) -> Result<()> {
        self.dst.execute(
            "INSERT INTO migration_issues(source_file,source_table,owner_form,row,reason,resolved_at_ms,resolution)
             VALUES(?,?,?,?,?,?,?)",
            params![
                t.file,
                t.name,
                owner,
                as_json(row).to_string(),
                why,
                decided.then(now_ms),
                decided.then_some("discarded_by_admin")
            ],
        )?;
        self.report.set_aside += 1;
        self.step()
    }

    /// Converts a table owner by owner; `f` writes one row for an account.
    fn table(
        &mut self,
        what: &'static str,
        t: &Table,
        mut f: impl FnMut(&Connection, i64, &Row) -> Done,
    ) -> Result<()> {
        let mut converted = 0;
        for (owner, who) in self.people.ordered(t.from, t.name, t.owner)? {
            let label = owner.as_deref().unwrap_or(NOBODY).to_owned();
            let mut q = t.from.prepare(&format!(
                "SELECT rowid AS \"rowid\",{} FROM {} WHERE {} IS ? ORDER BY {}",
                t.columns, t.name, t.owner, t.order
            ))?;
            let mut rows = q.query([&owner])?;
            while let Some(row) = rows.next()? {
                let account = match who {
                    Owner::Account(id) => id,
                    Owner::Discarded => {
                        self.aside(t, &label, row, "unknown owner", true)?;
                        continue;
                    }
                    Owner::Unknown => {
                        self.aside(t, &label, row, "unknown owner", false)?;
                        continue;
                    }
                };
                self.dst.execute_batch("SAVEPOINT row;")?;
                match f(self.dst, account, row) {
                    Ok(()) => {
                        self.dst.execute_batch("RELEASE row;")?;
                        converted += 1;
                        self.step()?;
                    }
                    Err(Bad::Row(why)) => {
                        self.dst.execute_batch("ROLLBACK TO row; RELEASE row;")?;
                        self.aside(t, &label, row, why, self.options.discard_invalid)?;
                    }
                    Err(Bad::Stop(stop)) => return Err(stop),
                }
            }
        }
        if converted > 0 {
            self.report.converted.insert(what, converted);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    track: Track,
}
#[derive(Deserialize)]
struct Preference {
    track: Track,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    rating: i64,
}
#[derive(Deserialize)]
struct Recent {
    name: String,
    #[serde(rename = "coverArt")]
    cover: Option<String>,
}

/// The id 1.0 uses for a list: a mixed playlist's is always a UUID.
pub(super) fn list_ref(kind: &str, id: &str) -> String {
    match kind {
        "mixed" => crate::library::public_text(&public_id(id)),
        _ => id.to_owned(),
    }
}

/// `requiem-art-` and 64 hexadecimal digits.
pub(super) fn cover_token(text: &str) -> Option<[u8; 32]> {
    let hex = text.strip_prefix("requiem-art-")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn listen(c: &Connection, account: i64, r: &Row) -> Done {
    let event: Listen = serde_json::from_str(&r.get::<_, String>("payload")?)?;
    if catalog::normalize_uuid(&r.get::<_, String>("id")?).as_deref() != Some(&event.id) {
        return Err(Bad::Row("the id and the content differ"));
    }
    let received = r.get::<_, i64>("created")? * 1000;
    let (track, report) = catalog::intern(c, &event.track, received)?;
    let resolved = match r.get::<_, Option<String>>("canonical")? {
        Some(text) => {
            let resolved: Listen = serde_json::from_str(&text)?;
            Some(catalog::intern(c, &resolved.track, received)?.1)
        }
        None => None,
    };
    c.execute(
        "INSERT INTO listens(account_id,event_id,track_id,report_id,played_at_ms,received_at_ms,listened_ms,
         content_hash,resolved_report_id) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(account_id,event_id) DO NOTHING",
        params![
            account,
            &uuid_bytes(&event.id)[..],
            track,
            report,
            event.started_at * 1000,
            received,
            seconds(event.listened_seconds),
            &event.content_hash()[..],
            resolved
        ],
    )?;
    Ok(())
}

fn playlist(c: &Connection, account: i64, r: &Row) -> Done {
    let entries: Vec<Entry> = serde_json::from_str(&r.get::<_, String>("items")?)?;
    let updated = r.get::<_, i64>("updated")? * 1000;
    let id: i64 = c.query_row(
        "INSERT INTO playlists(public_id,account_id,name,revision,updated_at_ms) VALUES(?,?,?,?,?) RETURNING id",
        params![
            &public_id(&r.get::<_, String>("id")?)[..],
            account,
            r.get::<_, String>("name")?,
            r.get::<_, i64>("revision")?,
            updated
        ],
        |r| r.get(0),
    )?;
    let mut insert = c.prepare_cached(
        "INSERT INTO playlist_entries(playlist_id,position,entry_id,track_id,report_id) VALUES(?,?,?,?,?)",
    )?;
    for (position, entry) in entries.iter().enumerate() {
        let entry_id =
            catalog::normalize_uuid(&entry.id).ok_or(Bad::Row("an entry without its id"))?;
        let (track, report) = catalog::intern(c, &entry.track, updated)?;
        insert.execute(params![
            id,
            position as i64,
            &uuid_bytes(&entry_id)[..],
            track,
            report
        ])?;
    }
    Ok(())
}

fn cover(c: &Connection, account: i64, r: &Row) -> Done {
    let (kind, id): (String, String) = (r.get("kind")?, r.get("id")?);
    let token = cover_token(&r.get::<_, String>("token")?).ok_or(Bad::Row("unreadable"))?;
    c.execute(
        "INSERT INTO playlist_covers(kind,playlist_ref,account_id,token,image) VALUES(?,?,?,?,?)",
        params![
            kind,
            list_ref(&kind, &id),
            account,
            &token[..],
            r.get::<_, Vec<u8>>("image")?
        ],
    )?;
    Ok(())
}

/// 0.X kept three things in one table, told apart by the key.
fn preference(c: &Connection, account: i64, r: &Row) -> Done {
    let (key, payload): (String, String) = (r.get("key")?, r.get("payload")?);
    let updated = seconds(r.get("updated_at")?);
    if key.starts_with("track:") {
        let p: Preference = serde_json::from_str(&payload)?;
        if key != format!("track:{}:{}", p.track.source.as_str(), p.track.source_id) {
            return Err(Bad::Row("the key and the content differ"));
        }
        let (track, report) = catalog::intern(c, &p.track, updated)?;
        c.execute(
            "INSERT INTO track_preferences(account_id,track_id,report_id,favorite,rating,updated_at_ms)
             VALUES(?,?,?,?,?,?) ON CONFLICT(account_id,track_id) DO NOTHING",
            params![account, track, report, p.favorite, p.rating, updated],
        )?;
    } else if let Some((kind, id)) = key.strip_prefix("recent:").and_then(|k| k.split_once(':')) {
        let p: Recent = serde_json::from_str(&payload)?;
        c.execute(
            "INSERT INTO recent_playlists(account_id,kind,ref,name,played_at_ms,cover_art) VALUES(?,?,?,?,?,?)
             ON CONFLICT(account_id,kind,ref) DO NOTHING",
            params![account, kind, list_ref(kind, id), p.name, updated, p.cover],
        )?;
    } else {
        c.execute(
            "INSERT INTO account_settings(account_id,key,value,updated_at_ms) VALUES(?,?,?,?)
             ON CONFLICT(account_id,key) DO NOTHING",
            params![account, key, payload, updated],
        )?;
    }
    Ok(())
}

/// 0.X's in-flight states: a restart ends them, and a conversion is one.
pub(super) const IN_FLIGHT: [&str; 4] = ["pending", "downloading", "tagging", "scanning"];
pub(super) const INTERRUPTED: &str = "interrupted by restart";

fn download(c: &Connection, people: &People, account: i64, r: &Row) -> Done {
    let video: String = r.get("video_id")?;
    let status: String = r.get("status")?;
    let started = r.get::<_, i64>("started_at")? * 1000;
    let mut completed = r.get::<_, Option<i64>>("completed_at")?.map(|s| s * 1000);
    let mut error: Option<String> = r.get("error")?;
    let state = if IN_FLIGHT.contains(&status.as_str()) {
        error = Some(INTERRUPTED.into());
        completed = Some(now_ms());
        "error"
    } else {
        &status
    };
    let track = Track {
        source: catalog::Source::Youtube,
        source_id: video.clone(),
        title: r.get("title")?,
        artist: r.get("artist")?,
        album: r.get::<_, Option<String>>("album")?.unwrap_or_default(),
        duration: None,
        recording_mbid: None,
        artist_mbids: Vec::new(),
        isrc: None,
    };
    let (_, report) = catalog::intern(c, &track, started)?;
    let finished = completed.unwrap_or(started);
    let job: i64 = c.query_row(
        "INSERT INTO jobs(public_id,account_id,kind,state,error,created_at_ms,updated_at_ms,finished_at_ms)
         VALUES(?,?,'download',?,?,?,?,?) RETURNING id",
        params![
            &public_id(&r.get::<_, String>("id")?)[..],
            account,
            state,
            error,
            started,
            finished,
            finished
        ],
        |r| r.get(0),
    )?;
    let file = match r.get::<_, Option<String>>("file_path")? {
        Some(path) if !path.is_empty() => {
            Some(people.relative(&path).ok_or(Bad::Row("unreadable path"))?)
        }
        _ => None,
    };
    c.execute(
        "INSERT INTO downloads(account_id,job_id,library_id,video_id,report_id,origin,file_path,file_size_bytes,
         completed_at_ms) VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            account,
            job,
            people.libraries.get(&account),
            video,
            report,
            r.get::<_, Option<String>>("source")?
                .unwrap_or_else(|| "youtube_music".into()),
            file,
            r.get::<_, Option<i64>>("file_size_bytes")?,
            completed
        ],
    )?;
    Ok(())
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}
fn object(v: &Value, key: &str) -> Map<String, Value> {
    v.get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn batch(c: &Connection, account: i64, r: &Row) -> Done {
    let b: Value = serde_json::from_str(&r.get::<_, String>("payload")?)?;
    let updated = seconds(r.get("updated_at")?);
    let state = match text(&b, "status") {
        Some("preview") => "queued",
        Some(state @ ("running" | "paused" | "done")) => state,
        _ => return Err(Bad::Row("unknown state")),
    };
    let job: i64 = c.query_row(
        "INSERT INTO jobs(public_id,account_id,kind,state,created_at_ms,updated_at_ms,finished_at_ms)
         VALUES(?,?,'import_batch',?,?,?,?) RETURNING id",
        params![
            &public_id(&r.get::<_, String>("id")?)[..],
            account,
            state,
            updated,
            updated,
            (state == "done").then(now_ms)
        ],
        |r| r.get(0),
    )?;
    c.execute(
        "INSERT INTO import_batches(job_id,source,reason) VALUES(?,?,?)",
        params![job, text(&b, "source"), text(&b, "reason")],
    )?;
    let entries = b["playlists"].as_array().ok_or(Bad::Row("unreadable"))?;
    for (position, e) in entries.iter().enumerate() {
        let state = text(e, "state").ok_or(Bad::Row("unreadable"))?;
        // The playlist as read is only needed until it starts.
        let read = match e.get("playlist").and_then(Value::as_object) {
            Some(p) if ["idle", "waiting"].contains(&state) => {
                let mut info = p.clone();
                let (name, tracks) = (info.remove("name"), info.remove("tracks"));
                Some(json!({"name": name, "tracks": tracks, "info": info}).to_string())
            }
            _ => None,
        };
        c.execute(
            "INSERT INTO import_batch_playlists(job_id,position,name,total,note,existing,state,error,import_public,
             playlist) VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![
                job,
                position as i64,
                text(e, "name"),
                e["total"].as_i64(),
                text(e, "note"),
                e["existing"].as_bool().unwrap_or(false),
                state,
                text(e, "error"),
                text(e, "importId").map(|id| public_id(id).to_vec()),
                read
            ],
        )?;
    }
    Ok(())
}

/// A library song an import or the inbox points to. Its own listens and playlists, converted
/// before, already described it better than the source of the import does.
fn library_song(id: &str, like: &Map<String, Value>) -> Option<Track> {
    let field = |k: &str| {
        let text = imports::source_text(like.get(k).unwrap_or(&Value::Null));
        text.chars().take(300).collect::<String>()
    };
    catalog::valid_source_id(id).then(|| Track {
        source: catalog::Source::Navidrome,
        source_id: id.to_owned(),
        title: field("title"),
        artist: field("artist"),
        album: field("album"),
        duration: like
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|d| *d > 0.0 && *d <= 86_400.0),
        recording_mbid: None,
        artist_mbids: Vec::new(),
        isrc: None,
    })
}

/// What an item keeps in columns of its own; the rest is its detail.
pub(super) const ITEM: [&str; 8] = [
    "track",
    "state",
    "candidates",
    "song_id",
    "outcome",
    "reason",
    "choice_revision",
    "review_order",
];

fn item(position: usize, v: &Value) -> std::result::Result<Item, Bad> {
    let mut detail = v.as_object().cloned().ok_or(Bad::Row("unreadable"))?;
    for key in ITEM {
        detail.remove(key);
    }
    let mut item = Item {
        position: position as i64,
        track: object(v, "track"),
        state: text(v, "state").ok_or(Bad::Row("unreadable"))?.to_owned(),
        song: text(v, "song_id").map(str::to_owned),
        outcome: text(v, "outcome").map(str::to_owned),
        reason: text(v, "reason").map(str::to_owned),
        review_order: v["review_order"].as_i64().unwrap_or(0),
        revision: v["choice_revision"].as_i64().unwrap_or(0),
        detail,
        candidates: v["candidates"].as_array().cloned().unwrap_or_default(),
        ..Item::default()
    };
    if let Some(id) = &item.song {
        item.song_track =
            Some(library_song(id, item.wanted()).ok_or(Bad::Row("unreadable library song"))?);
    }
    Ok(item)
}

fn import(c: &Connection, account: i64, r: &Row) -> Done {
    let p: Value = serde_json::from_str(&r.get::<_, String>("payload")?)?;
    let updated = seconds(r.get("updated_at")?);
    let state = text(&p, "status").ok_or(Bad::Row("unreadable"))?;
    let info = object(&p, "source_info");
    let url = text(&p, "source_url").unwrap_or("");
    let kind = if text(&p["source_info"], "metadata_source") == Some("file") {
        "file"
    } else {
        "spotify"
    };
    let batch = match info.get("batch_id").and_then(Value::as_str) {
        Some(id) => c
            .query_row(
                "SELECT id FROM jobs WHERE public_id=? AND account_id=? AND kind='import_batch'",
                params![&public_id(id)[..], account],
                |r| r.get::<_, i64>(0),
            )
            .optional()?,
        None => None,
    };
    let job: i64 = c.query_row(
        "INSERT INTO jobs(public_id,account_id,kind,state,created_at_ms,updated_at_ms)
         VALUES(?,?,'playlist_import','running',?,?) RETURNING id",
        params![
            &public_id(&r.get::<_, String>("id")?)[..],
            account,
            updated,
            updated
        ],
        |r| r.get(0),
    )?;
    c.execute(
        "INSERT INTO imports(job_id,batch_job_id,source_kind,source_ref,source_name) VALUES(?,?,?,?,?)",
        params![job, batch, kind, url, text(&p, "name")],
    )?;
    let mut items = Vec::new();
    for (position, v) in p["items"].as_array().into_iter().flatten().enumerate() {
        let item = item(position, v)?;
        let report = imports::intern_source(c, &item.track)?;
        c.execute(
            "INSERT INTO import_positions(job_id,position,report_id,source_item_id,source_track,state,updated_at_ms)
             VALUES(?,?,?,?,?,'pending',?)",
            params![
                job,
                item.position,
                report,
                item.track.get("source_id").and_then(Value::as_str),
                Value::Object(item.track.clone()).to_string(),
                updated
            ],
        )?;
        items.push((item, true));
    }
    let base = match p.get("playlist_base") {
        Some(base) => serde_json::from_value(base.clone())?,
        None => Vec::new(),
    };
    let header = imports::Header {
        state: state.to_owned(),
        error: text(&p, "error").map(str::to_owned),
        phase: text(&p, "phase").unwrap_or("playlist").to_owned(),
        timings: object(&p, "timings"),
        playlist: text(&p, "playlist_id").map(str::to_owned),
        playlist_base: base,
        create_intent: p["create_intent"].as_bool().unwrap_or(false),
        source_info: info,
    };
    // The same save the server makes, without counting as one. Its finished time is now: what 0.X
    // kept for ever is not removed on the first day.
    imports::save_in(
        c,
        job,
        &mut imports::Save {
            items,
            header: Some(header),
            ..imports::Save::default()
        },
    )?;
    c.execute(
        "UPDATE import_positions SET updated_at_ms=? WHERE job_id=?",
        params![updated, job],
    )?;
    c.execute(
        "UPDATE jobs SET revision=? WHERE id=?",
        params![p["revision"].as_i64().unwrap_or(0), job],
    )?;
    Ok(())
}

fn inbox(c: &Connection, people: &People, account: i64, r: &Row) -> Done {
    let p: Value = serde_json::from_str(&r.get::<_, String>("payload")?)?;
    let track = object(&p, "track");
    let state = match text(&p, "status") {
        Some("saved") => "ready",
        Some("pending") => "pending",
        _ => return Err(Bad::Row("unknown state")),
    };
    let updated = seconds(r.get("updated_at")?);
    let origin = public_id(&r.get::<_, String>("origin_import_id")?);
    let job = c
        .query_row(
            "SELECT id FROM jobs WHERE public_id=? AND account_id=? AND kind='playlist_import'",
            params![&origin[..], account],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    let song = match text(&p, "songId") {
        Some(id) => {
            let song = library_song(id, &track).ok_or(Bad::Row("unreadable library song"))?;
            Some(catalog::intern(c, &song, updated)?.0)
        }
        None => None,
    };
    let library = match text(&p, "libraryRoot") {
        Some(root) => Some(
            people
                .library_at(root)
                .ok_or(Bad::Row("saved in a library 0.X no longer names"))?,
        ),
        None => None,
    };
    c.execute(
        "INSERT INTO inbox_items(public_id,account_id,origin_job_id,origin_position,report_id,state,revision,
         updated_at_ms,origin_name,origin_public,source_track,track_id,error,upload_marker,library_id)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            &public_id(&r.get::<_, String>("id")?)[..],
            account,
            job,
            r.get::<_, i64>("origin_index")?,
            imports::intern_source(c, &track)?,
            state,
            r.get::<_, i64>("revision")?,
            updated,
            text(&p, "originName").unwrap_or(""),
            &origin[..],
            Value::Object(track).to_string(),
            song,
            text(&p, "error"),
            text(&p, "uploadMarker"),
            library
        ],
    )?;
    Ok(())
}

/// Receipts of files saved in a library. They have a folder instead of an owner; one 0.X no longer
/// names has no library to protect either.
fn receipts(src: &Source, dst: &Connection, people: &People, report: &mut Report) -> Result<()> {
    let mut q = src
        .music
        .prepare("SELECT library,source,path FROM publication_intents ORDER BY rowid")?;
    let mut rows = q.query([])?;
    let (mut converted, now) = (0, now_ms());
    while let Some(r) = rows.next()? {
        let (root, source, path): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let relative = match path.strip_prefix(root.trim_end_matches('/')) {
            Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/'),
            _ => path.as_str(),
        };
        let Some(library) = people
            .library_at(&root)
            .filter(|_| !relative.starts_with('/'))
        else {
            *report.left.entry("publication_intents".into()).or_default() += 1;
            continue;
        };
        dst.execute(
            "INSERT INTO publication_intents(library_id,source,path,created_at_ms) VALUES(?,?,?,?)
             ON CONFLICT DO NOTHING",
            params![library, source, relative, now],
        )?;
        converted += 1;
    }
    if converted > 0 {
        report.converted.insert("saved file receipts", converted);
    }
    Ok(())
}

/// Whether each person had the weekly list on. Its songs are chosen again by 1.0's own engine.
fn weekly(src: &Source, dst: &Connection, people: &People, report: &mut Report) -> Result<()> {
    if !src.generated {
        return Ok(());
    }
    let mut q = src.music.prepare(
        "SELECT owner FROM generated_playlists WHERE key='weekly' AND state<>'inactive'",
    )?;
    let mut rows = q.query([])?;
    let mut on = 0;
    while let Some(r) = rows.next()? {
        if let Owner::Account(account) = people.owner(Some(&r.get::<_, String>(0)?)) {
            on += dst.execute(
                "INSERT INTO account_settings(account_id,key,value,updated_at_ms) VALUES(?,?,'true',?)
                 ON CONFLICT(account_id,key) DO NOTHING",
                params![account, crate::home::WEEKLY_SETTING, now_ms()],
            )?;
        }
    }
    if on > 0 {
        report
            .notes
            .push(format!("the weekly list stays on for {on} people"));
    }
    Ok(())
}

pub(super) fn convert(
    src: &Source,
    dst: &Connection,
    people: &People,
    options: &Options,
    cipher: Option<&Fernet>,
    report: &mut Report,
) -> Result<()> {
    dst.execute_batch("BEGIN IMMEDIATE;")?;
    report.left.clone_from(&src.left);
    let requiem = |name, owner, columns, order| Table {
        file: "requiem.db",
        name,
        owner,
        columns,
        order,
        from: &src.requiem,
    };
    let music = |name, owner, columns, order| Table {
        file: "music.db",
        name,
        owner,
        columns,
        order,
        from: &src.music,
    };
    let mut c = Convert {
        dst,
        people,
        options,
        report,
        pending: 0,
    };
    // What people heard and saved first: it describes the library's songs best. Of two rows with one
    // date 0.X lists the older one first and 1.0 the newer id: they go in backwards.
    c.table(
        "listens",
        &music(
            "play_events",
            "owner",
            "owner,id,payload,created,canonical",
            "created,rowid",
        ),
        listen,
    )?;
    c.table(
        "playlists",
        &music(
            "playlists",
            "owner",
            "id,owner,name,revision,items,updated",
            "updated,rowid DESC",
        ),
        playlist,
    )?;
    c.table(
        "playlist covers",
        &music(
            "playlist_covers",
            "owner",
            "kind,id,owner,token,image",
            "rowid",
        ),
        cover,
    )?;
    c.table(
        "preferences",
        &requiem(
            "music_preferences",
            "owner",
            "owner,key,payload,updated_at",
            "updated_at,rowid DESC",
        ),
        preference,
    )?;
    c.table(
        "downloads",
        &requiem(
            "downloads",
            "username",
            "id,video_id,artist,title,album,source,status,error,file_path,file_size_bytes,started_at,\
             completed_at,username",
            "started_at,rowid DESC",
        ),
        |c, account, r| download(c, people, account, r),
    )?;
    c.table(
        "import batches",
        &requiem(
            "import_batches",
            "owner",
            "id,owner,payload,updated_at",
            "updated_at,rowid DESC",
        ),
        batch,
    )?;
    c.table(
        "imports",
        &requiem(
            "playlist_imports",
            "owner",
            "id,owner,payload,updated_at",
            "updated_at,rowid DESC",
        ),
        import,
    )?;
    c.table(
        "manual inbox",
        &requiem(
            "manual_inbox",
            "owner",
            "id,owner,origin_import_id,origin_index,payload,revision,updated_at",
            "updated_at,rowid DESC",
        ),
        |c, account, r| inbox(c, people, account, r),
    )?;
    if let Some(cipher) = cipher {
        c.table(
            "single sign-on links",
            &requiem(
                "oidc_links",
                "user_id",
                "issuer,subject,user_id,credential",
                "rowid",
            ),
            |c, account, r| {
                let (issuer, subject): (String, String) = (r.get("issuer")?, r.get("subject")?);
                let sealed: String = r.get("credential")?;
                people::links(c, account, (&issuer, &subject, &sealed), cipher)
            },
        )?;
    } else {
        let n: i64 = src
            .requiem
            .query_row("SELECT count(*) FROM oidc_links", [], |r| r.get(0))?;
        if n > 0 {
            c.report.left.insert("oidc_links".into(), n);
        }
    }
    receipts(src, dst, people, c.report)?;
    weekly(src, dst, people, c.report)?;
    // What was running stops as if 0.X had restarted.
    recover_interrupted_jobs(dst, now_ms())?;
    dst.execute_batch(requiem_store::schema::SONG_VIDEOS_FROM_HISTORY)?;
    dst.execute_batch("COMMIT;")?;
    Ok(())
}

/// The rows still without a decision, grouped as the administrator can answer for them.
pub(super) fn waiting(dst: &Connection) -> Result<Vec<(String, String, i64)>> {
    let mut q = dst.prepare(
        "SELECT CASE reason WHEN 'unknown owner' THEN 'owner '||owner_form ELSE source_table||' of '||owner_form END,
         reason,count(*) FROM migration_issues WHERE resolved_at_ms IS NULL GROUP BY 1,2 ORDER BY 1,2",
    )?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}
