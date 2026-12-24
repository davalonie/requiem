//! Private listening history (#80): the plays each account confirms and the summaries built from
//! them. Nothing here reaches a recommendation or metadata provider: the only outside call is the
//! person's own Navidrome, to describe a library song the way the library knows it.
//!
//! Rules kept from 0.X (`homelab/listening.py`, `listening_stats.py`):
//! - A play counts from half the song or four minutes, whichever comes first, and never for songs
//!   shorter than 30 s. It started at most 90 days ago and lasted no longer than the time since.
//! - The client's event id is the play's identity within the account. The same id with the same
//!   content is a duplicate; with other content it is refused (409), so a retry never counts twice.
//! - Summaries follow the listener's IANA zone: days, weeks and months start at their midnight.
//!
//! Every performer of a song counts, each with the whole play ([`cast`]); 0.X counted the first name
//! of the credit. YouTube Music is asked who performs a video, once, and only for the videos the
//! person heard from it ([`listened`]).
use crate::{
    ApiError, Server,
    access::Credential,
    catalog,
    catalog::Track,
    library::{self, listened, subsonic_answer},
    session,
};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use indexmap::IndexMap;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use requiem_contract::ErrorCode;
use requiem_engine::text::normalized;
use requiem_store::now_ms;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

type Result<T> = std::result::Result<T, ApiError>;
type App = Arc<Server>;

const DAY: i64 = 86_400;
const RECENT: usize = 40;
const DEFAULT_ALBUM: &str = "Singles";
/// Artists of a ranking that get a photo.
const FACES: usize = 40;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/listening/events", post(event))
        .route("/api/listening/summary", get(summary))
}

fn refused(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand).detail(detail)
}

/// A play as the clients send it. Field order is 0.X's, so `content_hash` hashes the same JSON
/// 0.X compared; #90 converts old plays with the same function and retries stay recognised.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Listen {
    #[serde(deserialize_with = "event_id")]
    pub(crate) id: String,
    pub(crate) track: Track,
    pub(crate) started_at: i64,
    pub(crate) listened_seconds: f64,
}

fn event_id<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let text = String::deserialize(d)?;
    catalog::normalize_uuid(&text).ok_or_else(|| serde::de::Error::custom("id"))
}

impl Listen {
    fn validate(&self, now: i64) -> Result<()> {
        if self.started_at <= 0 || !(0.0..=86_400.0).contains(&self.listened_seconds) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                ErrorCode::InvalidCommand,
            ));
        }
        let duration = self.track.duration;
        let threshold = duration.map_or(240.0, |d| (d / 2.0).min(240.0));
        if duration.is_some_and(|d| d < 30.0) {
            return Err(refused("track is too short to count"));
        }
        if self.listened_seconds < threshold {
            return Err(refused("listening threshold not reached"));
        }
        if self.started_at > now
            || self.started_at < now - 90 * DAY
            || self.listened_seconds > (now - self.started_at + 5) as f64
        {
            return Err(refused("invalid listening times"));
        }
        Ok(())
    }

    pub(crate) fn content_hash(&self) -> [u8; 16] {
        let json = serde_json::to_vec(self).unwrap_or_default();
        Sha256::digest(&json)[..16].try_into().unwrap_or_default()
    }
}

pub(crate) fn uuid_bytes(id: &str) -> [u8; 16] {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0);
    }
    out
}

async fn event(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response> {
    // The session first, as 0.X: an anonymous client learns nothing about its payload.
    let (p, grant) = session::grant(&s, &headers).await?;
    let listen: Listen = serde_json::from_slice(&body)
        .map_err(|_| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand))?;
    listen.validate(now_ms() / 1000)?;
    let key = uuid_bytes(&listen.id);
    let account = p.id;
    let known = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT 1 FROM listens WHERE account_id=? AND event_id=?",
                (account, &key[..]),
                |_| Ok(()),
            )
            .optional()?)
        })?
        .await?
        .is_some();
    // Like 0.X, a library song is described by the library itself before the play is kept.
    let canonical = if !known && listen.track.source == catalog::Source::Navidrome {
        local_track(&s, &grant, &listen.track.source_id).await?
    } else {
        None
    };
    let hash = listen.content_hash();
    let outcome = s
        .store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let previous: Option<Vec<u8>> = c
                .query_row(
                    "SELECT content_hash FROM listens WHERE account_id=? AND event_id=?",
                    (p.id, &key[..]),
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(previous) = previous {
                return Ok(if previous == hash {
                    Ok(true)
                } else {
                    Err(ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand)
                        .detail("event id already used with different content"))
                });
            }
            let now = now_ms();
            let (track, report) = catalog::intern(c, &listen.track, now)?;
            let resolved = match &canonical {
                Some(t) => Some(catalog::intern(c, t, now)?.1),
                None => None,
            };
            c.execute(
                "INSERT INTO listens(account_id,event_id,track_id,report_id,played_at_ms,received_at_ms,
                 listened_ms,content_hash,resolved_report_id) VALUES(?,?,?,?,?,?,?,?,?)",
                rusqlite::params![
                    p.id,
                    &key[..],
                    track,
                    report,
                    listen.started_at * 1000,
                    now,
                    (listen.listened_seconds * 1000.0).round() as i64,
                    &hash[..],
                    resolved,
                ],
            )?;
            Ok(Ok(false))
        })?
        .await??;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"accepted": true, "duplicate": outcome})),
    )
        .into_response())
}

/// A library song as Navidrome describes it to this person, with the artists' MusicBrainz ids.
/// `None` when the song is gone (code 70): an offline play of a removed song still counts.
async fn local_track(s: &Server, grant: &Credential, id: &str) -> Result<Option<Track>> {
    let unavailable = || {
        ApiError::new(StatusCode::BAD_GATEWAY, ErrorCode::NetworkUnavailable)
            .detail("local recording metadata unavailable")
    };
    let query = |verb: &'static str, ident: String| async move {
        match subsonic_answer(s, grant, verb, &[("id", &ident)]).await {
            Ok(Ok(body)) => Ok(Some(body)),
            Ok(Err(Some(70))) => Ok(None),
            _ => Err(unavailable()),
        }
    };
    let Some(body) = query("getSong", id.to_owned()).await? else {
        return Ok(None);
    };
    let song = &body["song"];
    let mut ids: Vec<String> = song["artists"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        ids.extend(song["artistId"].as_str().map(str::to_owned));
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|i| !i.is_empty() && seen.insert(i.clone()));
    let mut artist_mbids = Vec::new();
    for ident in ids.into_iter().take(20) {
        if let Some(artist) = query("getArtist", ident).await?
            && let Some(mbid) = artist["artist"]["musicBrainzId"]
                .as_str()
                .and_then(catalog::normalize_uuid)
        {
            artist_mbids.push(mbid);
        }
    }
    let isrc = song["isrc"]
        .as_array()
        .and_then(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .find(|i| catalog::valid_isrc(i))
        })
        .map(str::to_owned);
    let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_owned);
    // Through the same validation as a client's report; a description it refuses is not used.
    let described = json!({
        "source": "navidrome", "source_id": id,
        "title": text(&song["title"]), "artist": text(&song["artist"]).unwrap_or_else(|| "Unknown".into()),
        "album": text(&song["album"]).unwrap_or_default(),
        "duration": song["duration"].as_f64().filter(|d| *d > 0.0),
        "recording_mbid": song["musicBrainzId"].as_str().and_then(catalog::normalize_uuid),
        "artist_mbids": artist_mbids, "isrc": isrc,
    });
    Ok(serde_json::from_value(described).ok())
}

#[derive(Deserialize)]
struct SummaryQuery {
    #[serde(default = "month")]
    period: Period,
    #[serde(default)]
    tz: String,
}
fn month() -> Period {
    Period::Month
}
#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Period {
    Week,
    Month,
    Year,
    Always,
}
impl Period {
    fn days(self) -> Option<i64> {
        match self {
            Period::Week => Some(7),
            Period::Month => Some(30),
            Period::Year => Some(365),
            Period::Always => None,
        }
    }
    /// The chart's bar for a day: the day itself, its week (from Monday) or its month.
    fn bucket(self, date: Date) -> Date {
        match self {
            Period::Always => date.first_of_month(),
            Period::Year => date
                .checked_sub(jiff::Span::new().days(date.weekday().to_monday_zero_offset()))
                .unwrap_or(date),
            _ => date,
        }
    }
}

/// The listener's zone; UTC when missing or unknown, as 0.X.
fn zone(name: &str) -> TimeZone {
    if name.is_empty() {
        return TimeZone::UTC;
    }
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

async fn summary(
    State(s): State<App>,
    headers: HeaderMap,
    query: std::result::Result<Query<SummaryQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response> {
    let p = session::current(&s, &headers).await?;
    // An unknown period is a validation error (422), as in 0.X, after the session check.
    let Query(q) = query
        .map_err(|_| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand))?;
    let now = now_ms();
    let tz = zone(&q.tz);
    let account = p.id;
    let count = async |by_library: Performers| {
        let tz = tz.clone();
        let read = s
            .store
            .facts
            .read(move |c| build(c, account, q.period, now, &tz, &by_library));
        Ok::<_, ApiError>(read?.await?)
    };
    let mut built = count(Performers::new()).await?;
    let mut late = false;
    if !built.joint.is_empty()
        && let Ok((p, grant)) = session::grant(&s, &headers).await
    {
        let songs = std::mem::take(&mut built.joint);
        let (by_library, not_ready) = library::performers_of(&s, &p, grant, songs).await;
        library::still_valid(&s, &p).await?;
        late = not_ready;
        if !by_library.is_empty() {
            built = count(by_library).await?;
        }
    }
    let unknown = std::mem::take(&mut built.unknown);
    let (pages, pending) = listened::complete(&s, account, unknown, built.faces()).await;
    let bytes = built.json(&pages, pending || late);
    let gzip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("gzip"));
    // Complete rankings of a heavy year are about 1.5 MB of JSON; nothing in front compresses it.
    if gzip && bytes.len() > 1024 {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
        if encoder.write_all(&bytes).is_ok()
            && let Ok(compressed) = encoder.finish()
        {
            let mut response = (
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )],
                compressed,
            )
                .into_response();
            let h = response.headers_mut();
            h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            return Ok(response);
        }
    }
    Ok((
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        bytes,
    )
        .into_response())
}

/// The first performer of a credit (0.X: split once on «,» or a whitespace-delimited «feat.»,
/// «ft.» or «featuring»), keeping names such as bands with an ampersand whole.
fn primary(artist: &str) -> &str {
    // ASCII lowering keeps every byte offset valid in `artist`.
    let lower = artist.to_ascii_lowercase();
    let mut cut = artist.find(',').unwrap_or(artist.len());
    for word in ["featuring", "feat.", "feat", "ft.", "ft"] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(word).map(|i| i + from) {
            let end = i + word.len();
            if lower[..i].ends_with(char::is_whitespace)
                && lower[end..].starts_with(char::is_whitespace)
            {
                cut = cut.min(lower[..i].trim_end().len());
                break;
            }
            from = end;
        }
    }
    artist[..cut].trim()
}

/// Python's `str.casefold`, close enough for ranking keys and tie order.
fn fold(text: &str) -> String {
    text.to_lowercase().replace('ß', "ss")
}

/// One report, kept once however many rankings and recent plays show it.
#[derive(Serialize)]
struct Described {
    source: String,
    source_id: String,
    title: String,
    artist: String,
    album: String,
    duration: Option<f64>,
    recording_mbid: Option<String>,
    artist_mbids: Vec<String>,
    isrc: Option<String>,
}

struct Row {
    name: String,
    seconds: f64,
    /// Of an artist: the time of the songs where they come first.
    first: f64,
    count: i64,
    track: usize,
    /// Of an artist: their channels on YouTube Music, with the plays that say so.
    channels: BTreeMap<String, i64>,
}

/// Library songs with the artists the library gives them.
type Performers = HashMap<String, Vec<String>>;

/// Who performs a song, with their channel when YouTube Music credits one.
#[derive(Clone, Debug, PartialEq)]
struct Performer {
    name: String,
    channel: Option<String>,
}
impl Performer {
    fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            channel: None,
        }
    }
}

/// Whether a credit may name several artists.
fn joint(credit: &str) -> bool {
    credit.contains([',', ';', '/', '&', '•']) || primary(credit) != credit.trim()
}

/// Whether a credit shows this name, as whole words.
fn shows(credit: &str, name: &str) -> Option<usize> {
    let (credit, name) = (normalized(credit), normalized(name));
    if name.is_empty() {
        return None;
    }
    format!(" {credit} ").find(&format!(" {name} "))
}

/// Who performs a song, the main artist first, each once.
/// - `credited`: who YouTube Music credits on this very video. Its names, and not the text, say
///   where one artist ends: «Tyler, The Creator» is one. A video somebody else uploaded credits
///   that person: a list without anybody of the text is not used.
/// - `library`: the artists whose page in the library lists the song.
/// - Without either, or when they do not explain the text, the first performer of the credit, as
///   0.X. `whole` are artists known to have a comma in their name.
fn cast(
    credit: &str,
    credited: Vec<Performer>,
    library: Option<&Vec<String>>,
    whole: &[String],
) -> Vec<Performer> {
    let mut seen = HashSet::new();
    let mut each_once = |list: Vec<Performer>| -> Vec<Performer> {
        let new = |p: &Performer| seen.insert(fold(&p.name));
        list.into_iter().filter(new).collect()
    };
    if credited.iter().any(|p| shows(credit, &p.name).is_some()) {
        return each_once(credited);
    }
    let mut listed: Vec<(usize, &String)> = library
        .into_iter()
        .flatten()
        .filter(|name| fold(name) != fold(credit))
        .filter_map(|name| Some((shows(credit, name)?, name)))
        .collect();
    listed.sort_by_key(|(at, _)| *at);
    // A credit starts with its main artist: if the library does not know them, it does not explain it.
    if listed.len() > 1 && listed[0].0 == 0 {
        return each_once(listed.iter().map(|(_, n)| Performer::named(n)).collect());
    }
    let main = whole.iter().find_map(|name| {
        let (start, rest) = (credit.get(..name.len())?, &credit[name.len()..]);
        // What follows the name is nothing or somebody else.
        let ends = primary(&format!("x{rest}")) == "x";
        (fold(start) == fold(name) && ends).then_some(start)
    });
    vec![Performer::named(main.unwrap_or_else(|| primary(credit)))]
}

#[derive(Serialize)]
struct Ranked<'a> {
    name: &'a str,
    seconds: f64,
    count: i64,
    track: &'a Described,
    /// Of an artist: their own page on YouTube Music and its photo.
    #[serde(flatten)]
    page: Option<&'a listened::Page>,
}

#[derive(Serialize)]
struct Recent<'a> {
    at: i64,
    track: &'a Described,
}

/// A bar of the chart: 0.X wrote the integer 0 for a day without plays.
#[derive(Serialize)]
struct Bar {
    date: String,
    seconds: Seconds,
}
#[derive(Clone, Copy)]
enum Seconds {
    None,
    Some(f64),
}
impl Serialize for Seconds {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Seconds::None => s.serialize_i64(0),
            Seconds::Some(v) => s.serialize_f64(*v),
        }
    }
}

#[derive(Serialize)]
struct Summary<'a> {
    seconds: f64,
    count: i64,
    distinct: usize,
    series: Vec<Bar>,
    recent: Vec<Recent<'a>>,
    artists: Vec<Ranked<'a>>,
    songs: Vec<Ranked<'a>>,
    albums: Vec<Ranked<'a>>,
    /// Performers or photos are being looked for: asked again soon, the answer may say more.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pending: bool,
}

/// A summary before the photos of its artists.
struct Built {
    seconds: f64,
    count: i64,
    series: BTreeMap<Date, Seconds>,
    recent: Vec<(i64, usize)>,
    described: Vec<Described>,
    /// Artists, songs and albums, by (artist key, name key) in order of first play.
    groups: [IndexMap<(String, String), Row>; 3],
    /// The videos heard whose performers are not known, the most played first.
    unknown: Vec<String>,
    /// The library songs whose credit may name several artists.
    joint: HashSet<String>,
}
impl Built {
    /// The channel of each of the first artists. When two have the same plays, it is not clear.
    fn faces(&self) -> Vec<listened::Face> {
        let artists = in_order(&self.groups[0]).into_iter().take(FACES);
        let face = |row: &Row| {
            let mut channels: Vec<(&String, &i64)> = row.channels.iter().collect();
            channels.sort_by_key(|(_, plays)| -**plays);
            let channel = match channels.as_slice() {
                [(channel, _)] => channel,
                [(channel, a), (_, b), ..] if a > b => channel,
                _ => return None,
            };
            Some(listened::Face {
                name: row.name.clone(),
                channel: channel.to_string(),
            })
        };
        artists.filter_map(face).collect()
    }

    /// `pages`: the page of each artist that has a photo, by name.
    fn json(&self, pages: &HashMap<String, listened::Page>, pending: bool) -> Vec<u8> {
        let ranked = |kind: usize| -> Vec<Ranked> {
            let rows = in_order(&self.groups[kind]).into_iter();
            rows.map(|row| Ranked {
                name: &row.name,
                seconds: row.seconds,
                count: row.count,
                track: &self.described[row.track],
                page: pages.get(&row.name).filter(|_| kind == 0),
            })
            .collect()
        };
        let series = self.series.iter().map(|(date, seconds)| Bar {
            date: date.to_string(),
            seconds: *seconds,
        });
        let recent = self.recent.iter().map(|&(at, t)| Recent {
            at,
            track: &self.described[t],
        });
        let summary = Summary {
            seconds: self.seconds,
            count: self.count,
            distinct: self.groups[0].len(),
            series: series.collect(),
            recent: recent.collect(),
            artists: ranked(0),
            songs: ranked(1),
            albums: ranked(2),
            pending,
        };
        serde_json::to_vec(&summary).unwrap_or_default()
    }
}

/// The performers YouTube Music credits on a video, when they are known.
fn credited(c: &rusqlite::Connection, video: &str) -> rusqlite::Result<Vec<Performer>> {
    let mut q = c.prepare_cached(
        "SELECT name,channel_id FROM video_artists WHERE video_id=? ORDER BY position",
    )?;
    let credits = q.query_map([video], |r| {
        Ok(Performer {
            name: r.get(0)?,
            channel: r.get(1)?,
        })
    })?;
    credits.collect()
}

/// It reads only the period's plays (`listens_account_played`) and holds each distinct report once,
/// the groups of the rankings and at most 80 recent plays.
fn build(
    c: &rusqlite::Connection,
    account: i64,
    period: Period,
    now_ms: i64,
    tz: &TimeZone,
    by_library: &Performers,
) -> requiem_store::Result<Built> {
    let date_of = |seconds: i64| {
        Timestamp::from_second(seconds)
            .map(|t| t.to_zoned_datetime(tz.clone()).date())
            .unwrap_or_default()
    };
    let now = now_ms / 1000;
    let today = date_of(now);
    let start_day = period.days().map(|d| {
        today
            .checked_sub(jiff::Span::new().days(d - 1))
            .unwrap_or(today)
    });
    let cutoff = start_day
        .and_then(|d| d.to_zoned_datetime(tz.clone()).ok())
        .map_or(0, |z| z.timestamp().as_second());
    let whole: Vec<String> = c
        .prepare_cached("SELECT DISTINCT name FROM video_artists WHERE name LIKE '%,%'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut statement = c.prepare_cached(
        "SELECT l.played_at_ms, l.listened_ms, r.id, r.source, r.source_id, r.title, r.artist_credit,
                r.album, r.duration_ms, r.recording_mbid, r.artist_mbids, r.isrc
         FROM listens l JOIN track_reports r ON r.id = coalesce(l.resolved_report_id, l.report_id)
         WHERE l.account_id = ? AND l.played_at_ms >= ? AND l.played_at_ms <= ?
         ORDER BY l.event_id",
    )?;
    // 0.X read its plays in primary-key order (owner, event id as text). That order settles ties:
    // which song stands for an artist, which report names a key, the order of equal instants.
    // A lowercase UUID sorts the same as its 16 bytes, so ordering by `event_id` keeps 0.X's.
    let mut rows = statement.query((account, cutoff * 1000, now * 1000))?;
    let mut described: Vec<Described> = Vec::new();
    let mut casts: Vec<Vec<Performer>> = Vec::new();
    let mut known: HashMap<i64, usize> = Default::default();
    let mut unknown: IndexMap<String, i64> = Default::default();
    let mut joint_songs: HashSet<String> = Default::default();
    let mut groups: [IndexMap<(String, String), Row>; 3] = Default::default();
    let mut best: HashMap<usize, usize> = Default::default();
    let mut series: BTreeMap<Date, Seconds> = Default::default();
    let mut recent: Vec<(i64, usize)> = Vec::new();
    let (mut plays, mut total, mut first) = (0i64, 0.0f64, today);
    while let Some(r) = rows.next()? {
        let at = r.get::<_, i64>(0)? / 1000;
        let seconds = r.get::<_, i64>(1)? as f64 / 1000.0;
        let report: i64 = r.get(2)?;
        let track = match known.get(&report) {
            Some(&i) => i,
            None => {
                let mbids: String = r.get(10)?;
                let (source, source_id): (String, String) = (r.get(3)?, r.get(4)?);
                let artist: String = r.get(6)?;
                let credited = match source.as_str() {
                    "youtube" => credited(c, &source_id)?,
                    _ => Vec::new(),
                };
                if credited.is_empty() && source == "youtube" {
                    unknown.insert(source_id.clone(), 0);
                }
                let listed = by_library.get(&source_id).filter(|_| source == "navidrome");
                if source == "navidrome" && joint(&artist) {
                    joint_songs.insert(source_id.clone());
                }
                casts.push(cast(&artist, credited, listed, &whole));
                described.push(Described {
                    source,
                    source_id,
                    title: r.get(5)?,
                    artist,
                    album: r.get(7)?,
                    duration: r.get::<_, Option<i64>>(8)?.map(|ms| ms as f64 / 1000.0),
                    recording_mbid: r.get(9)?,
                    artist_mbids: serde_json::from_str(&mbids).unwrap_or_default(),
                    isrc: r.get(11)?,
                });
                known.insert(report, described.len() - 1);
                described.len() - 1
            }
        };
        let t = &described[track];
        if let Some(plays) = unknown.get_mut(&t.source_id) {
            *plays += 1;
        }
        // A song or an album is its main artist's; the time, of everybody who performs.
        let cast = &casts[track];
        let artist_key = fold(&cast[0].name);
        plays += 1;
        total += seconds;
        let date = date_of(at);
        first = first.min(date);
        match series.entry(period.bucket(date)).or_insert(Seconds::None) {
            bar @ Seconds::None => *bar = Seconds::Some(seconds),
            Seconds::Some(sum) => *sum += seconds,
        }
        let mut add = |kind: usize, key: (String, String), name: &str| {
            let entry = groups[kind].entry(key);
            let index = entry.index();
            let row = entry.or_insert_with(|| Row {
                name: name.to_owned(),
                seconds: 0.0,
                first: 0.0,
                count: 0,
                track,
                channels: BTreeMap::new(),
            });
            row.seconds += seconds;
            row.count += 1;
            index
        };
        let song = add(1, (artist_key.clone(), fold(&t.title)), &t.title);
        if !t.album.is_empty() && t.album != DEFAULT_ALBUM {
            add(2, (artist_key, fold(&t.album)), &t.album);
        }
        let performers: Vec<usize> = cast
            .iter()
            .map(|p| add(0, (fold(&p.name), String::new()), &p.name))
            .collect();
        let count = groups[1][song].count;
        for (position, (&artist, performer)) in performers.iter().zip(cast).enumerate() {
            let row = &mut groups[0][artist];
            if position == 0 {
                row.first += seconds;
            }
            if let Some(channel) = &performer.channel {
                *row.channels.entry(channel.clone()).or_default() += 1;
            }
            match best.get(&artist) {
                Some(&current) if groups[1][current].count >= count => {}
                _ => {
                    best.insert(artist, song);
                }
            }
        }
        recent.push((at, track));
        if recent.len() >= 2 * RECENT {
            recent.sort_by_key(|(at, _)| -at);
            recent.truncate(RECENT);
        }
    }
    for (artist, song) in best {
        groups[0][artist].track = groups[1][song].track;
    }
    let mut day = start_day.unwrap_or(first);
    while day <= today {
        series.entry(period.bucket(day)).or_insert(Seconds::None);
        match day.tomorrow() {
            Ok(next) => day = next,
            Err(_) => break,
        }
    }
    recent.sort_by_key(|(at, _)| -at);
    recent.truncate(RECENT);
    unknown.sort_by(|_, a, _, b| b.cmp(a));
    Ok(Built {
        seconds: total,
        count: plays,
        series,
        recent,
        described,
        groups,
        unknown: unknown.into_keys().collect(),
        joint: joint_songs,
    })
}

/// A ranking by listened time, then who was the main artist for longer, then name as 0.X compared
/// it; the sort is stable. One song by three must not make three number ones in any order.
fn in_order(rows: &IndexMap<(String, String), Row>) -> Vec<&Row> {
    let mut list: Vec<(&Row, String)> = rows.values().map(|r| (r, fold(&r.name))).collect();
    list.sort_by(|(a, a_key), (b, b_key)| {
        b.seconds
            .total_cmp(&a.seconds)
            .then_with(|| b.first.total_cmp(&a.first))
            .then_with(|| a_key.cmp(b_key))
    });
    list.into_iter().map(|(row, _)| row).collect()
}

#[cfg(test)]
mod tests;
