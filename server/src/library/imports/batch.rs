//! Import batches (#85), 0.X `routes/import_batch.py`: several playlists imported one after
//! another («Importar todo Spotify»).
//!
//! - **Origins.** The archive Exportify's «Exportar todo» downloads (one CSV per playlist, read
//!   in memory with hard limits, never extracted), or the playlists the owner's browser read from
//!   Spotify after signing in there. The server never holds a Spotify credential.
//! - **A queue only.** A batch is a proposal until the person starts it. Then each chosen playlist
//!   becomes an ordinary import (same matcher, review and manual inbox), started when the
//!   previous one stops on its own. A playlist that cannot start is noted and the queue goes on;
//!   a refused session or another import running pauses the queue instead.
//! - **One proposal per person.** A new upload replaces a proposal never started.
//! - **A restart** leaves a running batch running: it reads as paused (`interrupted`) until
//!   «Continuar», which resumes the import cut short and then the queue.
use super::*;
use futures_util::StreamExt;
use regex::Regex;
use source::py_strip;
use std::collections::HashSet;
use std::io::Read;
use std::sync::LazyLock;

const MAX_ZIP: usize = 8 << 20;
/// The same limit as importing one exported file.
const MAX_MEMBER: u64 = 4 << 20;
const MAX_UNPACKED: u64 = 64 << 20;
const MAX_PLAYLISTS: usize = 200;
const MAX_TRACKS: usize = 10_000;
/// What the browser may send after reading Spotify. 0.X had no bound; 200 playlists of 10,000
/// tracks of the longest fields would not fit, a few thousand tracks of real metadata do.
pub(super) const SPOTIFY_BODY: usize = 32 << 20;
const CLIENT_KEY: &str = "spotify_login_client_id";

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/import-batch", get(latest))
        .route("/api/import-batch/zip", post(from_zip))
        .route("/api/import-batch/spotify", post(from_spotify))
        .route("/api/import-batch/config", get(config).put(save_config))
        .route("/api/import-batch/{ident}", get(status).delete(forget))
        .route("/api/import-batch/{ident}/start", post(start))
        .route("/api/import-batch/{ident}/resume", post(resume))
        .route("/api/import-batch/{ident}/remove", post(remove))
        .route("/api/import-batch/{ident}/pause", post(pause))
        .layer(axum::extract::DefaultBodyLimit::max(SPOTIFY_BODY))
}

fn unprocessable(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand).detail(detail)
}
fn too_large(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::InvalidCommand).detail(detail)
}
fn batch_not_found() -> ApiError {
    not_found("import batch not found")
}
fn invalid_position() -> ApiError {
    bad_request("invalid playlist position")
}

// Request bodies, read as pydantic read them in 0.X (lax numbers, strict text). ----------------

/// An integer as pydantic's lax mode reads it. `Big` is beyond `i64`: valid, never in range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Int {
    Small(i64),
    Big,
}

fn int_text(text: &str) -> Option<Int> {
    static FORM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[+-]?[0-9]+(_[0-9]+)*(\.0+)?$").unwrap());
    let text = text.trim();
    if !FORM.is_match(text) {
        return None;
    }
    let digits: String = text
        .split('.')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| *c != '_')
        .collect();
    Some(digits.parse::<i64>().map_or(Int::Big, Int::Small))
}

pub(super) fn lax_int(v: &Value) -> Option<Int> {
    match v {
        Value::Bool(b) => Some(Int::Small(i64::from(*b))),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(Int::Small(i))
            } else if n.is_u64() {
                Some(Int::Big)
            } else {
                let f = n.as_f64()?;
                if !f.is_finite() || f.fract() != 0.0 {
                    None
                } else if f.abs() < 9.2e18 {
                    Some(Int::Small(f as i64))
                } else {
                    // A JSON integer past u64 arrives as a float: pydantic takes the integer.
                    Some(Int::Big)
                }
            }
        }
        Value::String(s) => int_text(s),
        _ => None,
    }
}

fn float_text(text: &str) -> Option<f64> {
    static FORM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?([0-9]+(_[0-9]+)*(\.([0-9]+(_[0-9]+)*)?)?|\.[0-9]+(_[0-9]+)*)([eE][+-]?[0-9]+(_[0-9]+)*)?$")
            .unwrap()
    });
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let (sign, word) = match lower.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, lower.strip_prefix('+').unwrap_or(&lower)),
    };
    match word {
        "nan" => return Some(f64::NAN),
        "inf" | "infinity" => return Some(sign * f64::INFINITY),
        _ => {}
    }
    if !FORM.is_match(text) {
        return None;
    }
    text.replace('_', "").parse::<f64>().ok()
}

pub(super) fn lax_float(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Number(n) => n.as_f64(),
        Value::String(s) => float_text(s),
        _ => None,
    }
}

/// A string of at most `max` characters; `None` when the value is not one.
fn text(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| s.chars().count() <= max)
}

/// A field that may be missing: `Ok(default)` then, `Err` when present and invalid.
fn field<'a, T>(
    object: &'a Map<String, Value>,
    key: &str,
    default: T,
    read: impl FnOnce(&'a Value) -> Option<T>,
) -> std::result::Result<T, ()> {
    match object.get(key) {
        None => Ok(default),
        Some(v) => read(v).ok_or(()),
    }
}

fn optional_text(max: usize) -> impl Fn(&Value) -> Option<Option<String>> {
    move |v| match v {
        Value::Null => Some(None),
        other => text(other, max).map(|s| Some(s.to_owned())),
    }
}

fn optional_int(v: &Value) -> Option<Option<Int>> {
    match v {
        Value::Null => Some(None),
        other => lax_int(other).map(Some),
    }
}

/// One track as the browser read it from Spotify, turned into 0.X's source item.
fn spotify_item(row: &Value, position: usize) -> std::result::Result<Map<String, Value>, ()> {
    let row = row.as_object().ok_or(())?;
    let title = field(row, "title", "", |v| text(v, 300))?;
    let artist = field(row, "artist", "", |v| text(v, 600))?;
    let album = field(row, "album", "", |v| text(v, 300))?;
    let album_artist = field(row, "albumArtist", "", |v| text(v, 600))?;
    let artists = field(row, "artists", Vec::new(), |v| {
        let list = v.as_array().filter(|l| l.len() <= 40)?;
        list.iter()
            .map(|a| text(a, 300))
            .collect::<Option<Vec<&str>>>()
    })?;
    let track_number = field(row, "trackNumber", None, optional_int)?;
    let disc_number = field(row, "discNumber", None, optional_int)?;
    let release_date = field(row, "releaseDate", None, optional_text(10))?;
    let duration = field(row, "duration", None, |v| match v {
        Value::Null => Some(None),
        other => lax_float(other).map(Some),
    })?;
    let isrc = field(row, "isrc", None, optional_text(32))?;
    let source_id = field(row, "sourceId", None, optional_text(128))?;

    let or = |s: &str, default: &str| {
        let s = py_strip(s);
        if s.is_empty() {
            default.to_owned()
        } else {
            s.to_owned()
        }
    };
    let mut names: Vec<String> = Vec::new();
    for name in artists {
        let name = py_strip(name);
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    let seconds = duration.filter(|d| d.is_finite() && *d > 0.0 && *d <= 86_400.0);
    let number = |n: Option<Int>| match n {
        Some(Int::Small(i)) => json!(i),
        Some(Int::Big) => json!(i64::MAX),
        None => Value::Null,
    };
    let details = source::clean_details(
        &number(track_number),
        &number(disc_number),
        &json!(release_date),
    );
    let blank = |s: Option<String>| s.filter(|s| !s.is_empty());
    let mut out = Map::new();
    out.insert("title".into(), json!(or(title, "Elemento no disponible")));
    out.insert("artist".into(), json!(or(artist, "Unknown")));
    out.insert("artists".into(), json!(names));
    let album_artist = py_strip(album_artist);
    out.insert(
        "album_artist".into(),
        if album_artist.is_empty() {
            Value::Null
        } else {
            json!(album_artist)
        },
    );
    out.insert("album".into(), json!(py_strip(album)));
    out.insert("duration".into(), json!(seconds));
    out.insert("source_position".into(), json!(position));
    out.insert("source_id".into(), json!(blank(source_id)));
    out.insert("isrc".into(), json!(blank(isrc)));
    out.insert(
        "source_unavailable".into(),
        json!(py_strip(title).is_empty()),
    );
    out.insert("details".into(), Value::Object(details));
    Ok(out)
}

/// A playlist of a batch as read, before it is stored.
pub(super) struct Parsed {
    pub(super) name: String,
    pub(super) playlist: Option<Playlist>,
    pub(super) note: Option<String>,
}

fn first_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// 0.X `from_spotify` after validation: the playlists of the request, or `None` when the body
/// does not validate.
pub(super) fn spotify_playlists(body: &Value) -> Option<Vec<Parsed>> {
    let playlists = body
        .as_object()?
        .get("playlists")?
        .as_array()
        .filter(|l| (1..=MAX_PLAYLISTS).contains(&l.len()))?;
    let mut parsed = Vec::new();
    for source in playlists {
        let source = source.as_object()?;
        let name = source
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|n| (1..=150).contains(&n.chars().count()))?;
        let rows = source
            .get("tracks")?
            .as_array()
            .filter(|l| l.len() <= MAX_TRACKS)?;
        let mut tracks = Vec::with_capacity(rows.len());
        for row in rows {
            tracks.push(spotify_item(row, tracks.len()).ok()?);
        }
        let name = first_chars(py_strip(name), 150);
        let total = tracks.len();
        tracks.truncate(source::FILE_LIMIT);
        let warning = (total != tracks.len()).then_some("resource_limit");
        let (playlist, note) = if tracks.is_empty() {
            (None, Some("empty".to_owned()))
        } else {
            let playlist = source::result(
                name.clone(),
                tracks,
                Some(total),
                "spotify_login",
                warning,
                Value::Null,
            );
            let note = playlist.info["source_warning"].as_str().map(str::to_owned);
            (Some(playlist), note)
        };
        parsed.push(Parsed {
            name,
            playlist,
            note,
        });
    }
    Some(parsed)
}

/// Exportify names each file after its playlist, lower-cased and with "_" for spaces.
pub(super) fn display_name(filename: &str) -> String {
    let stem = filename.rsplit('/').next().unwrap_or_default();
    // Python's `re.sub(r"\.csv$", "", stem, flags=re.I)`: `$` also matches before a final "\n".
    let cut = |s: &str| -> Option<String> {
        let (body, tail) = match s.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (s, ""),
        };
        let at = body.len().checked_sub(4)?;
        (body.is_char_boundary(at) && body[at..].eq_ignore_ascii_case(".csv"))
            .then(|| format!("{}{tail}", &body[..at]))
    };
    let stem = cut(stem)
        .unwrap_or_else(|| stem.to_owned())
        .replace('_', " ");
    let stem = py_strip(&stem);
    let mut chars = stem.chars();
    let named = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
        None => String::new(),
    };
    let named = first_chars(&named, 150);
    if named.is_empty() {
        "Playlist importada".into()
    } else {
        named
    }
}

const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

fn cp437(raw: &[u8]) -> String {
    let high: Vec<char> = CP437_HIGH.chars().collect();
    raw.iter()
        .map(|b| {
            if *b < 0x80 {
                *b as char
            } else {
                high[(*b - 0x80) as usize]
            }
        })
        .collect()
}

/// A member's name as Python's zipfile reads it: UTF-8 when flagged, CP437 otherwise, cut at
/// the first NUL.
fn member_name(raw: &[u8], utf8: bool) -> Option<String> {
    let name = if utf8 {
        String::from_utf8(raw.to_vec()).ok()?
    } else {
        cp437(raw)
    };
    Some(match name.find('\0') {
        Some(at) => name[..at].to_owned(),
        None => name,
    })
}

/// 0.X `_parse_zip`: one playlist per CSV member, in the archive's order.
pub(super) fn parse_zip(content: &[u8]) -> Result<Vec<Parsed>> {
    let not_zip = || unprocessable("the file is not a ZIP archive");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(content)).map_err(|_| not_zip())?;
    let mut members = Vec::new();
    for index in 0..archive.len() {
        let member = archive.by_index_raw(index).map_err(|_| not_zip())?;
        let utf8 = member.flags().as_u16() & 0x800 != 0;
        let name = member_name(member.name_raw(), utf8).ok_or_else(not_zip)?;
        if name.ends_with('/') || !name.to_lowercase().ends_with(".csv") {
            continue;
        }
        members.push((index, name, member.size()));
    }
    if members.is_empty() {
        return Err(unprocessable("the archive contains no CSV playlists"));
    }
    if members.len() > MAX_PLAYLISTS {
        return Err(too_large("the archive contains too many playlists"));
    }
    if members.iter().map(|m| m.2).fold(0u64, u64::saturating_add) > MAX_UNPACKED {
        return Err(too_large("the archive is too large once unpacked"));
    }
    let mut parsed = Vec::new();
    for (index, filename, size) in members {
        let name = display_name(&filename);
        let noted = |note: &str| Parsed {
            name: name.clone(),
            playlist: None,
            note: Some(note.into()),
        };
        if size > MAX_MEMBER {
            parsed.push(noted("too_large"));
            continue;
        }
        // Read in memory with a hard cap: the declared size of a member is not trusted.
        let mut raw = Vec::new();
        let read = archive
            .by_index(index)
            .map_err(|_| ())
            .and_then(|m| m.take(MAX_MEMBER + 1).read_to_end(&mut raw).map_err(|_| ()));
        if read.is_err() {
            parsed.push(noted("unreadable"));
            continue;
        }
        if raw.len() as u64 > MAX_MEMBER {
            parsed.push(noted("too_large"));
            continue;
        }
        let Ok(text) = std::str::from_utf8(&raw) else {
            parsed.push(noted("unreadable"));
            continue;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        match source::parse_export(text, &name) {
            Ok(playlist) => {
                let note = playlist.info["source_warning"].as_str().map(str::to_owned);
                parsed.push(Parsed {
                    name,
                    playlist: Some(playlist),
                    note,
                });
            }
            Err(_) => parsed.push(noted("unreadable")),
        }
    }
    Ok(parsed)
}

// The stored batch. -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Entry {
    position: i64,
    name: String,
    total: i64,
    note: Option<String>,
    existing: bool,
    state: String,
    error: Option<String>,
    import: Option<[u8; 16]>,
    has_playlist: bool,
}

#[derive(Debug, Clone)]
struct Batch {
    id: i64,
    public: [u8; 16],
    source: String,
    /// preview, running, paused or done.
    status: String,
    reason: Option<String>,
    playlists: Vec<Entry>,
}

fn status_of(state: &str) -> &'static str {
    match state {
        "queued" => "preview",
        "running" => "running",
        "paused" => "paused",
        _ => "done",
    }
}
fn state_of(status: &str) -> &'static str {
    match status {
        "preview" => "queued",
        "running" => "running",
        "paused" => "paused",
        _ => "done",
    }
}

const BATCH: &str = "SELECT j.id,j.public_id,j.state,b.source,b.reason FROM jobs j
    JOIN import_batches b ON b.job_id=j.id";

fn load_in(
    c: &rusqlite::Connection,
    filter: &str,
    args: impl rusqlite::Params,
) -> requiem_store::Result<Option<Batch>> {
    let head = c
        .query_row(&format!("{BATCH} WHERE {filter}"), args, |r| {
            let public: Vec<u8> = r.get(1)?;
            Ok(Batch {
                id: r.get(0)?,
                public: public.try_into().unwrap_or_default(),
                status: status_of(&r.get::<_, String>(2)?).to_owned(),
                source: r.get(3)?,
                reason: r.get(4)?,
                playlists: Vec::new(),
            })
        })
        .optional()?;
    let Some(mut batch) = head else {
        return Ok(None);
    };
    let mut q = c.prepare(
        "SELECT position,name,total,note,existing,state,error,import_public,playlist IS NOT NULL
         FROM import_batch_playlists WHERE job_id=? ORDER BY position",
    )?;
    batch.playlists = q
        .query_map([batch.id], |r| {
            let import: Option<Vec<u8>> = r.get(7)?;
            Ok(Entry {
                position: r.get(0)?,
                name: r.get(1)?,
                total: r.get(2)?,
                note: r.get(3)?,
                existing: r.get(4)?,
                state: r.get(5)?,
                error: r.get(6)?,
                import: import.and_then(|v| v.try_into().ok()),
                has_playlist: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(batch))
}

async fn load(s: &Server, account: i64, ident: &str) -> Result<Batch> {
    let public = downloads::parse_public(ident).ok_or_else(batch_not_found)?;
    s.store
        .facts
        .read(move |c| {
            load_in(
                c,
                "j.public_id=? AND j.account_id=? AND j.kind='import_batch'",
                params![public.as_slice(), account],
            )
        })?
        .await?
        .ok_or_else(batch_not_found)
}

async fn load_id(s: &Server, batch: i64) -> Result<Option<Batch>> {
    Ok(s.store
        .facts
        .read(move |c| load_in(c, "j.id=? AND j.kind='import_batch'", [batch]))?
        .await?)
}

/// Writes the queue's state. A playlist's source is dropped once it started or was left out.
async fn save(s: &Server, batch: &Batch) -> Result<()> {
    let batch = batch.clone();
    s.store
        .facts
        .write(move |c| {
            let now = now_ms();
            let done = batch.status == "done";
            c.execute(
                "UPDATE jobs SET state=?,updated_at_ms=?,finished_at_ms=? WHERE id=?",
                params![state_of(&batch.status), now, done.then_some(now), batch.id],
            )?;
            c.execute(
                "UPDATE import_batches SET reason=? WHERE job_id=?",
                params![batch.reason, batch.id],
            )?;
            let mut q = c.prepare_cached(
                "UPDATE import_batch_playlists SET name=?,state=?,error=?,import_public=?,
                 playlist=CASE WHEN ? THEN playlist END WHERE job_id=? AND position=?",
            )?;
            for e in &batch.playlists {
                let keep = matches!(e.state.as_str(), "idle" | "waiting");
                q.execute(params![
                    e.name,
                    e.state,
                    e.error,
                    e.import.as_ref().map(|p| p.as_slice()),
                    keep,
                    batch.id,
                    e.position
                ])?;
            }
            Ok(())
        })?
        .await?;
    Ok(())
}

/// What a batch shows of the import a playlist became, or nothing once its history was deleted.
struct Progress {
    id: i64,
    status: String,
    current: i64,
    total: i64,
    review: i64,
    error: Option<String>,
}

async fn progress(s: &Server, account: i64, batch: &Batch) -> Result<Vec<Option<Progress>>> {
    let wanted: Vec<Option<[u8; 16]>> = batch.playlists.iter().map(|e| e.import).collect();
    let found = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare_cached(
                "SELECT j.id,j.state,j.error,count(p.position),
                 coalesce(sum(p.state='review'),0),
                 coalesce(sum(p.state IN ('ready','indexing','review','not_found','download_failed',
                   'search_failed','skipped','source_unavailable')),0)
                 FROM jobs j LEFT JOIN import_positions p ON p.job_id=j.id
                 WHERE j.public_id=? AND j.account_id=? AND j.kind='playlist_import' GROUP BY j.id",
            )?;
            let mut out = Vec::new();
            for public in wanted {
                let row = match public {
                    Some(public) => q
                        .query_row(params![public.as_slice(), account], |r| {
                            Ok(Progress {
                                id: r.get(0)?,
                                status: r.get(1)?,
                                error: r.get(2)?,
                                total: r.get(3)?,
                                review: r.get(4)?,
                                current: r.get(5)?,
                            })
                        })
                        .optional()?,
                    None => None,
                };
                out.push(row);
            }
            Ok(out)
        })?
        .await?;
    // Running only while its worker runs here: after a restart nothing will call back.
    Ok(found
        .into_iter()
        .map(|p| {
            p.map(|mut p| {
                if p.status == "running" && s.library.imports.get(p.id).is_none() {
                    p.status = "paused".into();
                }
                p
            })
        })
        .collect())
}

/// 0.X `_public`.
async fn public(s: &Server, account: i64, batch: &Batch) -> Result<Value> {
    let jobs = progress(s, account, batch).await?;
    let mut running = false;
    let mut playlists = Vec::new();
    for (index, (entry, job)) in batch.playlists.iter().zip(&jobs).enumerate() {
        running = running || job.as_ref().is_some_and(|j| j.status == "running");
        playlists.push(json!({
            "index": index,
            "name": entry.name,
            "total": entry.total,
            "note": entry.note,
            "existing": entry.existing,
            "state": entry.state,
            "error": entry.error,
            "importId": entry.import.map(|p| downloads::public_text(&p)),
            "import": job.as_ref().map(|j| json!({
                "status": j.status, "current": j.current, "total": j.total,
                "review": j.review, "error": j.error,
            })),
        }));
    }
    let (mut status, mut reason) = (batch.status.clone(), batch.reason.clone());
    if status == "running" && !running && batch.playlists.iter().any(|e| e.state == "running") {
        // The server restarted, or the import was stopped elsewhere: nothing will call back.
        status = "paused".into();
        reason = Some("interrupted".into());
    }
    Ok(json!({
        "id": downloads::public_text(&batch.public),
        "source": batch.source,
        "status": status,
        "reason": reason,
        "playlists": playlists,
    }))
}

/// 0.X `_create`: the proposal, replacing one never started.
async fn create(
    s: &App,
    p: &session::Principal,
    source: &'static str,
    parsed: Vec<Parsed>,
) -> Result<Value> {
    still_valid(s, p).await?;
    if parsed.is_empty() {
        return Err(unprocessable("no playlists were found"));
    }
    let account = p.id;
    let ident = downloads::new_public_id()?;
    let _queue = s.library.imports.batches.lock().await;
    let batch = s
        .store
        .facts
        .write(move |c| {
            let mut known = HashSet::new();
            {
                let mut q = c.prepare(
                    "SELECT i.source_name FROM imports i JOIN jobs j ON j.id=i.job_id
                     WHERE j.account_id=? AND j.kind='playlist_import'",
                )?;
                for name in q.query_map([account], |r| r.get::<_, String>(0))? {
                    known.insert(source::casefold(&name?));
                }
            }
            // One open proposal per person: a new upload replaces a proposal never started.
            c.execute(
                "DELETE FROM jobs WHERE account_id=? AND kind='import_batch' AND state='queued'",
                [account],
            )?;
            let now = now_ms();
            c.execute(
                "INSERT INTO jobs(public_id,account_id,kind,state,created_at_ms,updated_at_ms)
                 VALUES(?,?,'import_batch','queued',?,?)",
                params![ident.as_slice(), account, now, now],
            )?;
            let job = c.last_insert_rowid();
            c.execute(
                "INSERT INTO import_batches(job_id,source) VALUES(?,?)",
                params![job, source],
            )?;
            let mut q = c.prepare(
                "INSERT INTO import_batch_playlists(job_id,position,name,total,note,existing,state,
                 playlist) VALUES(?,?,?,?,?,?,'idle',?)",
            )?;
            for (position, p) in parsed.iter().enumerate() {
                let stored = p.playlist.as_ref().map(|pl| {
                    json!({"name": pl.name, "tracks": pl.tracks, "info": pl.info}).to_string()
                });
                q.execute(params![
                    job,
                    position as i64,
                    p.name,
                    p.playlist.as_ref().map_or(0, |pl| pl.tracks.len() as i64),
                    p.note,
                    known.contains(&source::casefold(&p.name)),
                    stored
                ])?;
            }
            load_in(c, "j.id=?", [job])
        })?
        .await?
        .ok_or_else(batch_not_found)?;
    public(s, account, &batch).await
}

// Routes. ---------------------------------------------------------------------------------------

/// POST /api/import-batch/zip: Exportify's «Exportar todo» archive.
async fn from_zip(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let exceeds = || too_large("the archive exceeds the 8 MiB limit");
    let declared = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
    if declared.is_some_and(|v| v.len() > 9 || v.parse::<usize>().unwrap_or(0) > MAX_ZIP) {
        return Err(exceeds());
    }
    let mut content = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| bad_request("upload interrupted"))?;
        content.extend_from_slice(&chunk);
        if content.len() > MAX_ZIP {
            return Err(exceeds());
        }
    }
    let parsed = tokio::task::spawn_blocking(move || parse_zip(&content))
        .await
        .map_err(|_| ApiError::busy())??;
    create(&s, &p, "zip", parsed).await.map(Json)
}

/// POST /api/import-batch/spotify: what the owner's browser read with their own Spotify sign-in.
async fn from_spotify(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let parsed = spotify_playlists(&body).ok_or_else(invalid)?;
    create(&s, &p, "spotify", parsed).await.map(Json)
}

/// The public identifier of the owner's own Spotify application; never a secret. The operator
/// may set one for everybody (`MUSIC_SPOTIFY_LOGIN_CLIENT_ID`); otherwise each person keeps
/// their own.
async fn client_id(s: &Server, account: i64) -> Result<(String, bool)> {
    let fixed = std::env::var("MUSIC_SPOTIFY_LOGIN_CLIENT_ID").unwrap_or_default();
    let fixed = py_strip(&fixed);
    if fixed.len() == 32
        && fixed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Ok((fixed.to_owned(), true));
    }
    let stored: Option<String> = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT value FROM account_settings WHERE account_id=? AND key=?",
                params![account, CLIENT_KEY],
                |r| r.get(0),
            )
            .optional()?)
        })?
        .await?;
    let value = stored
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .and_then(|v| v.get("clientId").cloned())
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    Ok((value, false))
}

/// 0.X `LoginConfig`: an application id of 32 lowercase hex digits, or nothing.
pub(super) fn config_body(body: &Value) -> Option<String> {
    let id = body.as_object()?.get("clientId")?.as_str()?;
    let hex = id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (id.is_empty() || hex).then(|| id.to_owned())
}

/// GET /api/import-batch/config
async fn config(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let (value, fixed) = client_id(&s, p.id).await?;
    Ok(Json(json!({"spotifyClientId": value, "fixed": fixed})))
}

/// PUT /api/import-batch/config
async fn save_config(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let id = config_body(&body).ok_or_else(invalid)?;
    still_valid(&s, &p).await?;
    let account = p.id;
    s.store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO account_settings(account_id,key,value,updated_at_ms) VALUES(?,?,?,?)
                 ON CONFLICT(account_id,key) DO UPDATE SET value=excluded.value,
                 updated_at_ms=excluded.updated_at_ms",
                params![
                    account,
                    CLIENT_KEY,
                    json!({"clientId": id}).to_string(),
                    now_ms()
                ],
            )?;
            Ok(())
        })?
        .await?;
    let (value, fixed) = client_id(&s, p.id).await?;
    Ok(Json(json!({"spotifyClientId": value, "fixed": fixed})))
}

/// GET /api/import-batch: the person's most recent batch, so a reload or another device finds it.
async fn latest(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let account = p.id;
    let batch = s
        .store
        .facts
        .read(move |c| {
            load_in(
                c,
                "j.account_id=? AND j.kind='import_batch' ORDER BY j.updated_at_ms DESC, j.id DESC
                 LIMIT 1",
                [account],
            )
        })?
        .await?;
    Ok(Json(json!({"batch": match batch {
        Some(batch) => public(&s, account, &batch).await?,
        None => Value::Null,
    }})))
}

/// GET /api/import-batch/{ident}
async fn status(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let batch = load(&s, p.id, &ident).await?;
    public(&s, p.id, &batch).await.map(Json)
}

/// POST /api/import-batch/{ident}/start: the chosen playlists, optionally renamed, start in order.
async fn start(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let (selected, names) = start_body(&body).ok_or_else(invalid)?;
    still_valid(&s, &p).await?;
    let id = {
        let _queue = s.library.imports.batches.lock().await;
        let mut batch = load(&s, p.id, &ident).await?;
        if batch.status != "preview" {
            return Err(conflict("this batch was already started"));
        }
        let count = batch.playlists.len() as i64;
        let chosen: HashSet<i64> = selected
            .iter()
            .map(|i| match i {
                Int::Small(i) if (0..count).contains(i) => Ok(*i),
                _ => Err(invalid_position()),
            })
            .collect::<Result<_>>()?;
        for (index, entry) in batch.playlists.iter_mut().enumerate() {
            let index = index as i64;
            if chosen.contains(&index) && entry.has_playlist && entry.total > 0 {
                let name = names
                    .get(&index)
                    .map(|n| first_chars(py_strip(n), 150))
                    .unwrap_or_default();
                if !name.is_empty() {
                    entry.name = name;
                }
                entry.state = "waiting".into();
            } else {
                entry.state = "skipped".into();
            }
        }
        if !batch.playlists.iter().any(|e| e.state == "waiting") {
            return Err(unprocessable(
                "none of the selected playlists can be imported",
            ));
        }
        batch.status = "running".into();
        batch.reason = None;
        save(&s, &batch).await?;
        batch.id
    };
    advance(&s, &p, &grant, id, false).await;
    let batch = load(&s, p.id, &ident).await?;
    public(&s, p.id, &batch).await.map(Json)
}

/// 0.X `Start`: `selected` (1 to 200 positions) and `names` by position.
pub(super) fn start_body(body: &Value) -> Option<(Vec<Int>, HashMap<i64, String>)> {
    let body = body.as_object()?;
    let selected = body
        .get("selected")?
        .as_array()
        .filter(|l| (1..=MAX_PLAYLISTS).contains(&l.len()))?
        .iter()
        .map(lax_int)
        .collect::<Option<Vec<Int>>>()?;
    let mut names = HashMap::new();
    if let Some(given) = body.get("names") {
        for (key, value) in given.as_object()? {
            let value = value.as_str()?;
            match int_text(key)? {
                Int::Small(i) => {
                    names.insert(i, value.to_owned());
                }
                Int::Big => {}
            }
        }
    }
    Some((selected, names))
}

/// 0.X `Remove`: a position, from 0.
pub(super) fn remove_body(body: &Value) -> Option<Int> {
    lax_int(body.as_object()?.get("index")?).filter(|i| !matches!(i, Int::Small(n) if *n < 0))
}

/// POST /api/import-batch/{ident}/resume: continue after a pause, an expired session or a restart.
async fn resume(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let id = {
        let _queue = s.library.imports.batches.lock().await;
        let mut batch = load(&s, p.id, &ident).await?;
        if !matches!(batch.status.as_str(), "running" | "paused") {
            return Err(conflict("this batch cannot be continued"));
        }
        let jobs = progress(&s, p.id, &batch).await?;
        for (entry, job) in batch.playlists.iter_mut().zip(jobs) {
            if entry.state == "running" && job.as_ref().is_none_or(|j| j.status != "running") {
                // Cut short by a restart or an expired session: continue that same import (the
                // positions already done are kept). One the person paused stays paused.
                let restarted = match (entry.import, job) {
                    (Some(_), Some(job)) => continue_import(&s, &p, &grant, job.id).await,
                    _ => false,
                };
                entry.state = if restarted { "running" } else { "started" }.into();
            }
        }
        batch.status = "running".into();
        batch.reason = None;
        save(&s, &batch).await?;
        if batch.playlists.iter().any(|e| e.state == "running") {
            return public(&s, p.id, &batch).await.map(Json);
        }
        batch.id
    };
    advance(&s, &p, &grant, id, false).await;
    let batch = load(&s, p.id, &ident).await?;
    public(&s, p.id, &batch).await.map(Json)
}

/// 0.X `_restart`: a paused import resumes, unless the person paused it or it stopped on an
/// error a resume cannot fix.
async fn continue_import(s: &App, p: &session::Principal, grant: &Credential, job: i64) -> bool {
    let loaded = match s.store.facts.read(move |c| load_job(c, job)) {
        Ok(read) => read.await.ok().flatten(),
        Err(_) => None,
    };
    let Some(job) = loaded else {
        return false;
    };
    // Phase `paused`: the person paused it (0.X kept that as `cancelled`).
    let resumable = job.state == "paused"
        && job.phase != "paused"
        && matches!(job.error.as_deref(), None | Some("session_expired"));
    if !resumable {
        return false;
    }
    let Ok(run) = s.library.imports.reserve(p.id, job.id) else {
        return false;
    };
    run::restart(
        s,
        p.clone(),
        grant.clone(),
        job,
        Vec::new(),
        run,
        Save::default(),
    )
    .await
    .is_ok()
}

/// One playlist of the queue as an ordinary import; its public id.
async fn start_one(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    batch: &Batch,
    entry: &Entry,
) -> Result<[u8; 16]> {
    library_access(s, p, grant).await?;
    let (job, position) = (batch.id, entry.position);
    let stored: Option<String> = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT playlist FROM import_batch_playlists WHERE job_id=? AND position=?",
                params![job, position],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
        })?
        .await?;
    let missing = || not_found("playlist source missing");
    let stored: Value = stored
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(missing)?;
    let tracks = stored["tracks"]
        .as_array()
        .ok_or_else(missing)?
        .iter()
        .filter_map(|t| t.as_object().cloned())
        .collect();
    let mut info = stored["info"].as_object().cloned().unwrap_or_default();
    info.insert(
        "batch_id".into(),
        json!(downloads::public_text(&batch.public)),
    );
    let playlist = Playlist {
        name: entry.name.clone(),
        tracks,
        info,
    };
    let kind = if batch.source == "zip" {
        "file"
    } else {
        "spotify"
    };
    let started = begin(
        s.clone(),
        p.clone(),
        grant.clone(),
        playlist,
        (kind, String::new()),
        None,
        std::time::Instant::now(),
        Some(batch.id),
    )
    .await?;
    started["importId"]
        .as_str()
        .and_then(downloads::parse_public)
        .ok_or_else(ApiError::busy)
}

/// 0.X `_advance`: start the next waiting playlist. One that cannot start is noted and the queue
/// goes on; a refused session or another import running pauses the queue.
///
/// `wait`: with no room, the batch takes its turn by itself. Otherwise it pauses as `busy`, as when
/// the person presses «Continuar».
pub(super) async fn advance(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    id: i64,
    wait: bool,
) {
    loop {
        let (batch, entry) = {
            let _queue = s.library.imports.batches.lock().await;
            let Ok(Some(mut batch)) = load_id(s, id).await else {
                return;
            };
            if batch.status != "running" {
                return;
            }
            match batch.playlists.iter().position(|e| e.state == "waiting") {
                Some(i) => {
                    let entry = batch.playlists[i].clone();
                    (batch, entry)
                }
                None => {
                    batch.status = "done".into();
                    batch.reason = None;
                    let _ = save(s, &batch).await;
                    return;
                }
            }
        };
        let started = start_one(s, p, grant, &batch, &entry).await;
        let _queue = s.library.imports.batches.lock().await;
        let Ok(Some(mut batch)) = load_id(s, id).await else {
            return;
        };
        let Some(current) = batch
            .playlists
            .iter_mut()
            .find(|e| e.position == entry.position)
        else {
            return;
        };
        let running = match started {
            Ok(import) => {
                current.state = "running".into();
                current.import = Some(import);
                current.error = None;
                true
            }
            Err(e) if wait && e.status() == StatusCode::TOO_MANY_REQUESTS => {
                super::wait::batch(s, p, grant, id);
                return;
            }
            Err(e) if matches!(e.status().as_u16(), 401 | 403 | 409 | 429) => {
                // Nothing was started. 429: another import of this person is running.
                batch.status = "paused".into();
                batch.reason = Some(
                    if e.status().as_u16() == 429 {
                        "busy"
                    } else {
                        "session"
                    }
                    .into(),
                );
                let _ = save(s, &batch).await;
                return;
            }
            Err(_) => {
                current.state = "failed".into();
                current.error = Some("could_not_start".into());
                false
            }
        };
        if save(s, &batch).await.is_err() || running {
            return;
        }
    }
}

/// 0.X `finished`, first half: an import of a batch stopped, whatever the outcome. Called before
/// the import leaves the running set, so the batch never reads as interrupted meanwhile; `true`
/// when the queue should move on (see [`advance`]) once it left.
pub(super) async fn finished(
    s: &App,
    id: i64,
    import: [u8; 16],
    stopped: bool,
    error: Option<String>,
) -> bool {
    {
        let _queue = s.library.imports.batches.lock().await;
        let Ok(Some(mut batch)) = load_id(s, id).await else {
            return false;
        };
        let Some(entry) = batch
            .playlists
            .iter_mut()
            .find(|e| e.import == Some(import))
        else {
            return false;
        };
        if entry.state != "running" {
            return false; // a later resume of the same import: the queue already moved on
        }
        entry.state = "started".into();
        let denied = matches!(
            error.as_deref(),
            Some("session_expired" | "permission_denied")
        );
        if (stopped || denied) && batch.status == "running" {
            // The person stopped it, or nothing else could run with this session either.
            batch.status = "paused".into();
            batch.reason = Some(if stopped { "user" } else { "session" }.into());
        }
        save(s, &batch).await.is_ok()
    }
}

/// POST /api/import-batch/{ident}/remove: take a playlist that has not started out of the queue.
async fn remove(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let index = remove_body(&body).ok_or_else(invalid)?;
    still_valid(&s, &p).await?;
    let _queue = s.library.imports.batches.lock().await;
    let mut batch = load(&s, p.id, &ident).await?;
    let index = match index {
        Int::Small(i) if batch.status != "preview" && (i as usize) < batch.playlists.len() => {
            i as usize
        }
        _ => return Err(invalid_position()),
    };
    let entry = &mut batch.playlists[index];
    if entry.state != "waiting" {
        return Err(conflict("only a playlist still waiting can be removed"));
    }
    entry.state = "skipped".into();
    if batch.status == "running"
        && !batch
            .playlists
            .iter()
            .any(|e| matches!(e.state.as_str(), "waiting" | "running"))
    {
        batch.status = "done".into();
        batch.reason = None;
    }
    save(&s, &batch).await?;
    public(&s, p.id, &batch).await.map(Json)
}

/// POST /api/import-batch/{ident}/pause: start no further playlist; the import running goes on.
async fn pause(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let _queue = s.library.imports.batches.lock().await;
    let mut batch = load(&s, p.id, &ident).await?;
    if batch.status == "running" {
        batch.status = "paused".into();
        batch.reason = Some("user".into());
        save(&s, &batch).await?;
    }
    public(&s, p.id, &batch).await.map(Json)
}

/// DELETE /api/import-batch/{ident}: forget the queue only; imports, playlists and music stay.
async fn forget(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let _queue = s.library.imports.batches.lock().await;
    let batch = load(&s, p.id, &ident).await?;
    let id = batch.id;
    s.store
        .facts
        .write(move |c| Ok(c.execute("DELETE FROM jobs WHERE id=?", [id])?))?
        .await?;
    Ok(Json(json!({"deleted": true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn parsed_value(p: &Parsed) -> Value {
        let tracks: Vec<Value> = p
            .playlist
            .as_ref()
            .map(|pl| pl.tracks.iter().cloned().map(Value::Object).collect())
            .unwrap_or_default();
        let mut out = json!({"name": p.name, "tracks": tracks, "note": p.note});
        if let Some(pl) = &p.playlist {
            let mut dict = pl.info.clone();
            dict.insert("name".into(), json!(pl.name));
            dict.insert("tracks".into(), json!(tracks));
            out["playlist"] = Value::Object(dict);
        }
        out
    }

    /// 0.X writes `"playlist": null` for a Spotify playlist without tracks and leaves the key out
    /// for an unreadable archive member: both are "no playlist" here.
    fn without_null_playlists(mut answer: Value) -> Value {
        for p in answer.as_array_mut().into_iter().flatten() {
            if p.get("playlist") == Some(&Value::Null) {
                p.as_object_mut().unwrap().remove("playlist");
            }
        }
        answer
    }

    fn int_value(i: &Int) -> Value {
        match i {
            Int::Small(i) => json!(i),
            Int::Big => json!("big"),
        }
    }
    /// 0.X's answer, with integers beyond i64 written as "big".
    fn big(v: &Value) -> Value {
        match v {
            Value::Number(n) if n.as_i64().is_none() => json!("big"),
            Value::Array(a) => Value::Array(a.iter().map(big).collect()),
            Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), big(v))).collect()),
            other => other.clone(),
        }
    }

    /// Pydantic refuses a float past i64 for an integer; a JSON integer that large is valid. Both
    /// reach Rust as the same float, and the integer, what browsers send, wins.
    const KNOWN: [&str; 1] = ["1e+20"];

    #[test]
    fn batches_read_as_0x() {
        let cases: Value =
            serde_json::from_str(include_str!("../../../tests/import_batches.json")).unwrap();
        let mut checked = 0;
        for case in cases["spotify"].as_array().unwrap() {
            let label = case["label"].as_str().unwrap();
            let got = spotify_playlists(&case["body"]);
            let known = KNOWN
                .iter()
                .any(|k| case["body"].to_string().contains(&format!(":{k}")));
            match (&case["answer"].get("ok"), got) {
                (None, None) => {}
                (Some(answer), Some(got)) => {
                    let got: Vec<Value> = got.iter().map(parsed_value).collect();
                    assert_eq!(
                        json!(got),
                        without_null_playlists((*answer).clone()),
                        "spotify {label}"
                    );
                }
                (expected, got) if known => {
                    assert!(expected.is_none() && got.is_some(), "spotify {label}");
                }
                (expected, got) => panic!(
                    "spotify {label}: 0.X {} and Rust {}",
                    if expected.is_some() {
                        "accepts"
                    } else {
                        "refuses"
                    },
                    if got.is_some() { "accepts" } else { "refuses" }
                ),
            }
            checked += 1;
        }
        for case in cases["spotify_long"].as_array().unwrap() {
            let titles = case["titles"].as_u64().unwrap();
            let tracks: Vec<Value> = (0..titles)
                .map(|i| json!({"title": format!("T{i}"), "artist": "Faro Sur"}))
                .collect();
            let got =
                spotify_playlists(&json!({"playlists": [{"name": "Larga", "tracks": tracks}]}))
                    .unwrap();
            let summary: Vec<Value> = got
                .iter()
                .map(|p| {
                    let pl = p.playlist.as_ref().unwrap();
                    let mut info = pl.info.clone();
                    info.insert("name".into(), json!(pl.name));
                    json!({"name": p.name, "note": p.note, "count": pl.tracks.len(),
                           "first": pl.tracks[0], "last": pl.tracks[pl.tracks.len() - 1],
                           "info": info})
                })
                .collect();
            assert_eq!(json!(summary), case["summary"], "{}", case["label"]);
            checked += 1;
        }
        for case in cases["start"].as_array().unwrap() {
            let got = start_body(&case["body"]).map(|(selected, names)| {
                let names: Map<String, Value> =
                    names.into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
                json!({"selected": selected.iter().map(int_value).collect::<Vec<_>>(), "names": names})
            });
            let known = KNOWN.iter().any(|k| case["body"].to_string().contains(k));
            // Two keys naming the same position ("1" and "01"): Python keeps the later one in the
            // document; JSON objects here are sorted by key, so the order is not known.
            let colliding = case["body"]["names"]
                .as_object()
                .is_some_and(|n| n.contains_key("1") && n.contains_key("01"));
            match case["answer"].get("ok") {
                Some(_) if colliding => assert!(got.is_some(), "start {}", case["body"]),
                Some(answer) => assert_eq!(got, Some(big(answer)), "start {}", case["body"]),
                None if known => assert!(got.is_some(), "start {}", case["body"]),
                None => assert_eq!(got, None, "start {}", case["body"]),
            }
            checked += 1;
        }
        for case in cases["remove"].as_array().unwrap() {
            let got = remove_body(&case["body"]).map(|i| json!({"index": int_value(&i)}));
            let known = KNOWN.iter().any(|k| case["body"].to_string().contains(k));
            match case["answer"].get("ok") {
                Some(answer) => assert_eq!(got, Some(big(answer)), "remove {}", case["body"]),
                None if known => assert!(got.is_some(), "remove {}", case["body"]),
                None => assert_eq!(got, None, "remove {}", case["body"]),
            }
            checked += 1;
        }
        for case in cases["config"].as_array().unwrap() {
            let got = config_body(&case["body"]).map(|id| json!({"clientId": id}));
            assert_eq!(
                got.as_ref(),
                case["answer"].get("ok"),
                "config {}",
                case["body"]
            );
            checked += 1;
        }
        for case in cases["names"].as_array().unwrap() {
            assert_eq!(
                display_name(case["file"].as_str().unwrap()),
                case["name"],
                "{}",
                case["file"]
            );
            checked += 1;
        }
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(cp437(&bytes), cases["cp437"]);
        for case in cases["zips"].as_array().unwrap() {
            let raw = base64::engine::general_purpose::STANDARD
                .decode(case["zip"].as_str().unwrap())
                .unwrap();
            let got = match parse_zip(&raw) {
                Ok(parsed) => json!({"ok": parsed.iter().map(parsed_value).collect::<Vec<_>>()}),
                Err(e) => json!({"status": e.status().as_u16(), "detail": e.2}),
            };
            let mut expected = case["answer"].clone();
            if let Some(ok) = expected.get_mut("ok") {
                *ok = without_null_playlists(ok.take());
            }
            assert_eq!(got, expected, "zip {}", case["label"]);
            checked += 1;
        }
        assert_eq!(checked, 236);
    }
}
