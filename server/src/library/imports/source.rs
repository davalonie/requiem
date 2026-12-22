//! What a playlist import reads (0.X `services/spotify_client.py`): the owner's own export (a CSV
//! with a header row, or one «Artist - Title» per line) and Spotify playlists, through the public
//! embed page or, when the operator configures it, Spotify's documented Web API.
//!
//! Each position is kept as 0.X built it, key for key, because the review screen reads it as is.
//! Text helpers reproduce the Python built-ins 0.X relied on (`str.strip`, `str.splitlines`, the
//! `csv` module), so the same file gives the same positions.
use regex::Regex;
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// One imported playlist from the owner's export: large enough for a whole «Liked» library.
pub(crate) const FILE_LIMIT: usize = 5000;
/// What a public view or the Web API is asked for at most.
const REMOTE_LIMIT: usize = 500;
const RESPONSE_LIMIT: usize = 4 << 20;
/// 0.X's `csv.field_size_limit()`.
const FIELD_LIMIT: usize = 131_072;
/// A browser-like agent keeps Spotify from serving a stripped page.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                          (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

/// A playlist as a source gave it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Playlist {
    pub(crate) name: String,
    /// One object per position, with 0.X's keys.
    pub(crate) tracks: Vec<Map<String, Value>>,
    /// `source_total`, `retrieved`, `source_complete`, `source_warning`, `metadata_source`,
    /// `snapshot`: what the source said about itself.
    pub(crate) info: Map<String, Value>,
}

/// Why a source cannot be read: the text 0.X answered with 400.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SourceError(pub(crate) Cow<'static, str>);
fn error(text: impl Into<Cow<'static, str>>) -> SourceError {
    SourceError(text.into())
}

/// Python's `str.isspace`: Unicode white space and the four information separators.
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
pub(crate) fn py_strip(text: &str) -> &str {
    text.trim_matches(py_space)
}
/// Python's `str.splitlines()`.
fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let breaks = matches!(
            c,
            '\n' | '\r'
                | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !breaks {
            continue;
        }
        lines.push(&text[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|(_, n)| *n == '\n') {
            chars.next();
            end += 1;
        }
        start = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}
fn chars_prefix(text: &str, n: usize) -> &str {
    text.char_indices().nth(n).map_or(text, |(i, _)| &text[..i])
}

/// Python's `csv.reader` with the default dialect and `strict=False`, over lines that keep their
/// `\n` (how 0.X fed it): `None` where Python raised `csv.Error`.
fn csv_rows(lines: &[String]) -> Option<Vec<Vec<String>>> {
    #[derive(PartialEq, Clone, Copy)]
    enum State {
        StartRecord,
        StartField,
        InField,
        InQuoted,
        QuoteInQuoted,
        EatNewline,
    }
    let mut rows = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut size = 0usize;
    let mut state = State::StartRecord;
    let mut iter = lines.iter();
    loop {
        if state == State::StartRecord {
            fields.clear();
        }
        let Some(line) = iter.next() else {
            if size != 0 || state == State::InQuoted {
                fields.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut fields));
            }
            return Some(rows);
        };
        // None marks the end of a line (Python's EOL).
        for c in line.chars().map(Some).chain([None]) {
            let newline = matches!(c, Some('\n' | '\r'));
            let add = |field: &mut String, size: &mut usize, ch: char| -> bool {
                if *size >= FIELD_LIMIT {
                    return false;
                }
                field.push(ch);
                *size += 1;
                true
            };
            let save = |fields: &mut Vec<String>, field: &mut String, size: &mut usize| {
                fields.push(std::mem::take(field));
                *size = 0;
            };
            if state == State::StartRecord {
                if c.is_none() {
                    break;
                }
                if newline {
                    state = State::EatNewline;
                    continue;
                }
                state = State::StartField;
            }
            match state {
                State::StartField => {
                    if newline || c.is_none() {
                        save(&mut fields, &mut field, &mut size);
                        state = if c.is_none() {
                            State::StartRecord
                        } else {
                            State::EatNewline
                        };
                    } else if c == Some('"') {
                        state = State::InQuoted;
                    } else if c == Some(',') {
                        save(&mut fields, &mut field, &mut size);
                    } else {
                        if !add(&mut field, &mut size, c?) {
                            return None;
                        }
                        state = State::InField;
                    }
                }
                State::InField => {
                    if newline || c.is_none() {
                        save(&mut fields, &mut field, &mut size);
                        state = if c.is_none() {
                            State::StartRecord
                        } else {
                            State::EatNewline
                        };
                    } else if c == Some(',') {
                        save(&mut fields, &mut field, &mut size);
                        state = State::StartField;
                    } else if !add(&mut field, &mut size, c?) {
                        return None;
                    }
                }
                State::InQuoted => match c {
                    None => {}
                    Some('"') => state = State::QuoteInQuoted,
                    Some(ch) if !add(&mut field, &mut size, ch) => return None,
                    Some(_) => {}
                },
                State::QuoteInQuoted => {
                    if c == Some('"') {
                        if !add(&mut field, &mut size, '"') {
                            return None;
                        }
                        state = State::InQuoted;
                    } else if c == Some(',') {
                        save(&mut fields, &mut field, &mut size);
                        state = State::StartField;
                    } else if newline || c.is_none() {
                        save(&mut fields, &mut field, &mut size);
                        state = if c.is_none() {
                            State::StartRecord
                        } else {
                            State::EatNewline
                        };
                    } else {
                        if !add(&mut field, &mut size, c?) {
                            return None;
                        }
                        state = State::InField;
                    }
                }
                State::EatNewline => {
                    if newline {
                    } else if c.is_none() {
                        state = State::StartRecord;
                    } else {
                        return None; // "new-line character seen in unquoted field"
                    }
                }
                State::StartRecord => unreachable!(),
            }
        }
        if state == State::StartRecord {
            rows.push(std::mem::take(&mut fields));
        }
    }
}

/// 0.X `tagger_service.clean_details`: track 1–999, disc 1–99 and a YYYY, YYYY-MM or YYYY-MM-DD
/// date from year 1000, as the source states them. Never a guess.
pub(crate) fn clean_details(track: &Value, disc: &Value, date: &Value) -> Map<String, Value> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[1-9]\d{3}(-(0[1-9]|1[0-2])(-(0[1-9]|[12]\d|3[01]))?)?$").unwrap()
    });
    let mut out = Map::new();
    for (key, value, top) in [("track", track, 999u64), ("disc", disc, 99)] {
        let number = match value {
            Value::String(text) => {
                let text = py_strip(text);
                if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
                    // Out of range when it does not even fit.
                    Some(text.parse::<u64>().unwrap_or(u64::MAX))
                } else {
                    None
                }
            }
            Value::Number(n) if n.is_u64() || n.is_i64() => n.as_u64().or(Some(0)),
            _ => None,
        };
        if let Some(n) = number.filter(|n| (1..=top).contains(n)) {
            out.insert(key.into(), json!(n));
        }
    }
    if let Some(text) = date.as_str() {
        let text = py_strip(text);
        if DATE.is_match(text) {
            out.insert("date".into(), json!(text));
        }
    }
    out
}

/// Exportify joins names with ", " (older exports with ";") and writes a comma inside a name as
/// `\,`.
fn names(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut previous = None;
    for c in value.chars() {
        if (c == ',' || c == ';') && previous != Some('\\') {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
        previous = Some(c);
    }
    parts.push(current);
    parts
        .into_iter()
        .filter(|a| !py_strip(a).is_empty())
        .map(|a| py_strip(&a.replace("\\,", ",")).to_owned())
        .collect()
}

/// Python `float()` for a cell: `None` where it raised.
fn py_float(text: &str) -> Option<f64> {
    let text = py_strip(text);
    if text.is_empty() {
        return None;
    }
    // PEP 515: an underscore may only separate two digits.
    let chars: Vec<char> = text.chars().collect();
    let grouped = chars.iter().enumerate().all(|(i, c)| {
        *c != '_'
            || (i > 0
                && chars[i - 1].is_ascii_digit()
                && chars.get(i + 1).is_some_and(char::is_ascii_digit))
    });
    if !grouped {
        return None;
    }
    let text = text.replace('_', "");
    let text = text.as_str();
    let lower = text.to_ascii_lowercase();
    let bare = lower.trim_start_matches(['+', '-']);
    if bare.starts_with("inf") && bare != "inf" && bare != "infinity" {
        return None;
    }
    text.parse().ok()
}

/// Seconds from milliseconds within a day; anything else is unknown.
fn seconds(ms: Option<f64>) -> Value {
    match ms {
        Some(ms) if ms.is_finite() && ms > 0.0 && ms <= 86_400_000.0 => json!(ms / 1000.0),
        _ => Value::Null,
    }
}

const COLUMNS: [(&str, &[&str]); 10] = [
    (
        "title",
        &[
            "track name",
            "title",
            "name",
            "track",
            "nombre de la canción",
        ],
    ),
    (
        "artist",
        &[
            "artist name(s)",
            "artist names",
            "artist name",
            "artists",
            "artist",
            "nombre(s) del artista",
        ],
    ),
    ("album", &["album name", "album", "nombre del álbum"]),
    (
        "album_artist",
        &[
            "album artist name(s)",
            "album artist names",
            "album artist name",
            "album artist",
            "nombre(s) del artista del álbum",
        ],
    ),
    (
        "duration",
        &[
            "duration (ms)",
            "track duration (ms)",
            "duration_ms",
            "duration ms",
            "duración de la canción (ms)",
        ],
    ),
    ("isrc", &["isrc"]),
    ("track_number", &["track number", "número de pista"]),
    ("disc_number", &["disc number", "número de disco"]),
    (
        "release_date",
        &["release date", "album release date", "fecha de lanzamiento"],
    ),
    (
        "source_id",
        &[
            "track uri",
            "spotify uri",
            "uri",
            "spotify id",
            "track id",
            "uri de la canción",
        ],
    ),
];

pub(crate) fn casefold(text: &str) -> String {
    text.to_lowercase().replace('ß', "ss")
}

pub(crate) fn result(
    name: String,
    tracks: Vec<Map<String, Value>>,
    total: Option<usize>,
    source: &str,
    warning: Option<&str>,
    snapshot: Value,
) -> Playlist {
    let complete = warning.is_none() && total == Some(tracks.len());
    let mut info = Map::new();
    info.insert("source_total".into(), json!(total));
    info.insert("retrieved".into(), json!(tracks.len()));
    info.insert("source_complete".into(), json!(complete));
    info.insert("source_warning".into(), json!(warning));
    info.insert("metadata_source".into(), json!(source));
    info.insert("snapshot".into(), snapshot);
    Playlist { name, tracks, info }
}

/// A playlist exported by its owner (0.X `parse_export`): CSV with a header row, or one «Artist -
/// Title» per line. Order and repeats are kept; a row without a title stays as an unavailable
/// position, so counts remain comparable with the source.
pub(crate) fn parse_export(text: &str, name: &str) -> Result<Playlist, SourceError> {
    let unreadable = || error("No se pudo leer el archivo");
    let text = text.trim_start_matches('\u{feff}');
    let all = py_splitlines(text);
    let lines: Vec<&str> = all
        .iter()
        .copied()
        .filter(|l| !py_strip(l).is_empty())
        .collect();
    if lines.is_empty() {
        return Err(error("El archivo no contiene canciones"));
    }
    let header: Vec<String> = csv_rows(&[lines[0].to_owned()])
        .ok_or_else(unreadable)?
        .into_iter()
        .next()
        .unwrap_or_default()
        .iter()
        .map(|h| casefold(py_strip(h)))
        .collect();
    let column = |key: &str| -> Option<usize> {
        let names = COLUMNS.iter().find(|(k, _)| *k == key)?.1;
        names
            .iter()
            .find_map(|n| header.iter().position(|h| h == n))
    };
    let mut tracks: Vec<Map<String, Value>> = Vec::new();
    if column("title").is_some() && column("artist").is_some() {
        let body: Vec<String> = all
            .iter()
            .skip(1)
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
            .split_inclusive('\n')
            .map(str::to_owned)
            .collect();
        let rows = csv_rows(&body).ok_or_else(unreadable)?;
        let columns: Vec<(&str, Option<usize>)> =
            COLUMNS.iter().map(|(k, _)| (*k, column(k))).collect();
        for row in rows {
            if row.iter().all(|cell| py_strip(cell).is_empty()) {
                continue;
            }
            let cell = |key: &str| -> &str {
                columns
                    .iter()
                    .find(|(k, _)| *k == key)
                    .and_then(|(_, i)| *i)
                    .and_then(|i| row.get(i))
                    .map_or("", |c| py_strip(c))
            };
            let artists = names(cell("artist"));
            let owners = names(cell("album_artist"));
            let title = cell("title");
            let mut track = Map::new();
            track.insert(
                "title".into(),
                json!(if title.is_empty() {
                    "Elemento no disponible"
                } else {
                    title
                }),
            );
            let joined = artists.join(", ");
            track.insert(
                "artist".into(),
                json!(if joined.is_empty() {
                    "Unknown".into()
                } else {
                    joined
                }),
            );
            track.insert("artists".into(), json!(artists));
            let owners = owners.join(", ");
            track.insert(
                "album_artist".into(),
                if owners.is_empty() {
                    Value::Null
                } else {
                    json!(owners)
                },
            );
            track.insert("album".into(), json!(cell("album")));
            track.insert("duration".into(), seconds(py_float(cell("duration"))));
            track.insert("source_position".into(), json!(tracks.len()));
            let id = cell("source_id");
            track.insert(
                "source_id".into(),
                if id.is_empty() {
                    Value::Null
                } else {
                    json!(id)
                },
            );
            let isrc = cell("isrc");
            track.insert(
                "isrc".into(),
                if isrc.is_empty() {
                    Value::Null
                } else {
                    json!(isrc)
                },
            );
            track.insert(
                "details".into(),
                Value::Object(clean_details(
                    &json!(cell("track_number")),
                    &json!(cell("disc_number")),
                    &json!(cell("release_date")),
                )),
            );
            track.insert("source_unavailable".into(), json!(title.is_empty()));
            tracks.push(track);
        }
    } else {
        for line in &lines {
            let line = py_strip(line);
            let parsed = line
                .split_once(" - ")
                .filter(|(a, t)| !py_strip(a).is_empty() && !py_strip(t).is_empty());
            let Some((artist, title)) = parsed else {
                return Err(error(format!(
                    "Linea {}: se esperaba \"Artista - Titulo\" o un CSV con cabecera",
                    tracks.len() + 1
                )));
            };
            let mut track = Map::new();
            track.insert("title".into(), json!(chars_prefix(py_strip(title), 300)));
            track.insert("artist".into(), json!(chars_prefix(py_strip(artist), 300)));
            track.insert("album".into(), json!(""));
            track.insert("duration".into(), Value::Null);
            track.insert("source_position".into(), json!(tracks.len()));
            track.insert("source_id".into(), Value::Null);
            track.insert("isrc".into(), Value::Null);
            track.insert("source_unavailable".into(), json!(false));
            tracks.push(track);
        }
    }
    if tracks.is_empty() {
        return Err(error("El archivo no contiene canciones"));
    }
    let total = tracks.len();
    tracks.truncate(FILE_LIMIT);
    let name = chars_prefix(py_strip(name), 150);
    let name = if name.is_empty() {
        "Playlist importada"
    } else {
        name
    };
    let warning = (total != tracks.len()).then_some("resource_limit");
    Ok(result(
        name.into(),
        tracks,
        Some(total),
        "file",
        warning,
        Value::Null,
    ))
}

/// Python truthiness of a JSON value.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
fn or(a: &Value, b: Value) -> Value {
    if truthy(a) { a.clone() } else { b }
}
fn credit_names(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_object())
        .filter_map(|a| a.get("name").filter(|n| truthy(n)))
        .filter_map(|n| n.as_str().map(str::to_owned))
        .collect()
}

/// One position of a Spotify answer (0.X `_track`): the embed's `trackList` entry or the Web API's
/// track object.
fn spotify_track(t: &Value, position: usize, embed: bool) -> Map<String, Value> {
    let empty = Map::new();
    let t = t.as_object().unwrap_or(&empty);
    let get = |k: &str| t.get(k).cloned().unwrap_or(Value::Null);
    let ms = get(if embed { "duration" } else { "duration_ms" }).as_f64();
    let title = get(if embed { "title" } else { "name" });
    let artists = credit_names(&get("artists"));
    let album = match t.get("album") {
        Some(Value::Object(a)) if !embed => a.clone(),
        _ => Map::new(),
    };
    let owners = credit_names(album.get("artists").unwrap_or(&Value::Null));
    let joined = artists.join(", ");
    let artist = if joined.is_empty() {
        or(&get("subtitle"), json!("Unknown"))
    } else {
        json!(joined)
    };
    let owners = owners.join(", ");
    let isrc = match t.get("external_ids") {
        Some(Value::Object(ids)) => ids.get("isrc").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let unavailable = !truthy(&title)
        || (!embed && t.get("type").map_or("track", |v| v.as_str().unwrap_or("")) != "track");
    let mut track = Map::new();
    track.insert("title".into(), or(&title, json!("Elemento no disponible")));
    track.insert("artist".into(), artist);
    track.insert("artists".into(), json!(artists));
    track.insert(
        "album_artist".into(),
        if owners.is_empty() {
            Value::Null
        } else {
            json!(owners)
        },
    );
    track.insert(
        "album".into(),
        or(album.get("name").unwrap_or(&Value::Null), json!("")),
    );
    // A JSON boolean is not a duration (Python's `type(ms) in (int, float)`).
    let ms = ms.filter(|_| get(if embed { "duration" } else { "duration_ms" }).is_number());
    track.insert("duration".into(), seconds(ms));
    track.insert("source_position".into(), json!(position));
    track.insert("source_id".into(), or(&get("uri"), get("id")));
    track.insert("isrc".into(), isrc);
    track.insert(
        "details".into(),
        Value::Object(clean_details(
            &get("track_number"),
            &get("disc_number"),
            album.get("release_date").unwrap_or(&Value::Null),
        )),
    );
    track.insert("source_unavailable".into(), json!(unavailable));
    track
}

/// The playlist id of a share URL or URI: `open.spotify.com/playlist/<id>`, `/intl-xx/playlist/`,
/// `spotify:playlist:<id>`.
pub(crate) fn playlist_id(url: &str) -> Option<String> {
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"playlist[/:]([A-Za-z0-9]+)").unwrap());
    ID.captures(py_strip(url)).map(|c| c[1].to_owned())
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The public embed page's playlist (0.X `_fetch_embed` after the download).
pub(crate) fn embed_playlist(html: &str) -> Result<Playlist, SourceError> {
    static DATA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<script id="__NEXT_DATA__"[^>]*>(.*?)</script>"#).unwrap()
    });
    let data: Value = DATA
        .captures(html)
        .and_then(|c| serde_json::from_str(&c[1]).ok())
        .ok_or_else(|| {
            error("Couldn't read playlist data from Spotify (page format may have changed)")
        })?;
    let entity = data
        .pointer("/props/pageProps/state/data/entity")
        .and_then(Value::as_object)
        .ok_or_else(|| error("Couldn't find the tracks — make sure the playlist is public"))?;
    let none = Value::Null;
    let name = or(
        entity.get("name").unwrap_or(&none),
        or(
            entity.get("title").unwrap_or(&none),
            json!("Imported playlist"),
        ),
    );
    let list = entity
        .get("trackList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if list.len() > REMOTE_LIMIT {
        return Err(error("Import is limited to 500 tracks"));
    }
    let tracks: Vec<_> = list
        .iter()
        .enumerate()
        .map(|(i, t)| spotify_track(t, i, true))
        .collect();
    if tracks.is_empty() {
        return Err(error("Playlist has no tracks, or it isn't public"));
    }
    // An embed is a view, not a paginated catalogue: unknown completeness stays unknown.
    let total = ["totalCount", "trackCount", "totalTracks"]
        .iter()
        .filter_map(|k| entity.get(*k))
        .filter_map(|v| v.as_u64().filter(|_| v.is_u64() || v.is_i64()))
        .map(|n| n as usize)
        .find(|n| *n >= tracks.len());
    let warning = (total != Some(tracks.len())).then_some("embed_partial_or_unknown");
    Ok(result(
        text_of(&name),
        tracks,
        total,
        "embed",
        warning,
        Value::Null,
    ))
}

/// Where Spotify is reached; tests point it at a local server.
#[derive(Clone)]
pub(crate) struct Endpoints {
    pub(crate) embed: String,
    pub(crate) api: String,
    pub(crate) accounts: String,
}
impl Default for Endpoints {
    fn default() -> Self {
        Self {
            embed: "https://open.spotify.com/embed/playlist/".into(),
            api: "https://api.spotify.com/v1/playlists/".into(),
            accounts: "https://accounts.spotify.com/api/token".into(),
        }
    }
}

/// Spotify reads with the operator's optional Web API access. The short-lived application token
/// is kept in memory only.
pub(crate) struct Spotify {
    http: reqwest::Client,
    pub(crate) endpoints: Endpoints,
    token_file: Option<std::path::PathBuf>,
    client_file: Option<std::path::PathBuf>,
    token: tokio::sync::Mutex<Option<(String, Instant, std::path::PathBuf)>>,
}

impl Spotify {
    pub(crate) fn new() -> Self {
        let file = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
        };
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()
                .unwrap_or_default(),
            endpoints: Endpoints::default(),
            token_file: file("MUSIC_SPOTIFY_METADATA_TOKEN_FILE"),
            client_file: file("MUSIC_SPOTIFY_CLIENT_FILE"),
            token: tokio::sync::Mutex::new(None),
        }
    }

    /// The body of a 2xx answer, at most 4 MiB.
    async fn body(&self, request: reqwest::RequestBuilder) -> Result<Vec<u8>, Fetch> {
        let mut r = request.send().await.map_err(|_| Fetch::Failed)?;
        if !r.status().is_success() {
            return Err(Fetch::Failed);
        }
        let mut out = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(|_| Fetch::Failed)? {
            out.extend_from_slice(&chunk);
            if out.len() > RESPONSE_LIMIT {
                return Err(Fetch::TooLarge);
            }
        }
        Ok(out)
    }

    /// 0.X `fetch_playlist`: the public embed, or the Web API when the operator configured it.
    pub(crate) async fn playlist(&self, url: &str) -> Result<Playlist, SourceError> {
        if self.token_file.is_none() && self.client_file.is_none() {
            return self.embed(url).await;
        }
        let id = playlist_id(url).ok_or_else(|| error("Invalid Spotify playlist link"))?;
        self.api(&id).await
    }

    async fn embed(&self, url: &str) -> Result<Playlist, SourceError> {
        let id = playlist_id(url)
            .ok_or_else(|| error("That doesn't look like a Spotify playlist link"))?;
        let request = self
            .http
            .get(format!("{}{id}", self.endpoints.embed))
            .header(reqwest::header::USER_AGENT, USER_AGENT);
        let html = self
            .body(request)
            .await
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| error("Couldn't read this public Spotify playlist"))?;
        embed_playlist(&html)
    }

    async fn api_token(&self) -> Result<String, ()> {
        if let Some(file) = &self.token_file {
            let text = tokio::fs::read_to_string(file).await.map_err(|_| ())?;
            let token = py_strip(&text);
            if token.is_empty() || token.len() > 8192 {
                return Err(());
            }
            return Ok(token.to_owned());
        }
        let file = self.client_file.clone().ok_or(())?;
        let mut cached = self.token.lock().await;
        if let Some((token, expires, from)) = cached.as_ref()
            && *from == file
            && Instant::now() + Duration::from_secs(60) < *expires
        {
            return Ok(token.clone());
        }
        let config: Value =
            serde_json::from_str(&tokio::fs::read_to_string(&file).await.map_err(|_| ())?)
                .map_err(|_| ())?;
        let (id, secret) = (
            text_of(&config["client_id"]),
            text_of(&config["client_secret"]),
        );
        if config.get("client_id").is_none() || config.get("client_secret").is_none() {
            return Err(());
        }
        let answer = self
            .body(
                self.http
                    .post(&self.endpoints.accounts)
                    .basic_auth(id, Some(secret))
                    .header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded",
                    )
                    .body("grant_type=client_credentials"),
            )
            .await
            .map_err(|_| ())?;
        let data: Value = serde_json::from_slice(&answer).map_err(|_| ())?;
        let token = data["access_token"].as_str().filter(|t| !t.is_empty());
        let ttl = data["expires_in"]
            .as_u64()
            .filter(|t| *t > 0 && data["expires_in"].is_u64());
        let (Some(token), Some(ttl)) = (token, ttl) else {
            return Err(());
        };
        *cached = Some((
            token.to_owned(),
            Instant::now() + Duration::from_secs(ttl),
            file,
        ));
        Ok(token.to_owned())
    }

    async fn json(&self, token: &str, url: String) -> Result<Value, Fetch> {
        let body = self.body(self.http.get(url).bearer_auth(token)).await?;
        serde_json::from_slice(&body).map_err(|_| Fetch::Failed)
    }

    /// The documented Web API, page by page at the exact expected offsets, never following a
    /// remote `next` link; an edit during the read is detected through the snapshot.
    async fn api(&self, id: &str) -> Result<Playlist, SourceError> {
        let unavailable = || error("Couldn't read the configured Spotify metadata API");
        let too_large = || error("Playlist response exceeds the size limit");
        let token = self.api_token().await.map_err(|()| unavailable())?;
        let base = format!("{}{id}", self.endpoints.api);
        let begin = Instant::now();
        let budget = Duration::from_secs(90);
        let meta = match tokio::time::timeout(
            budget,
            self.json(
                &token,
                format!("{base}?fields=name,snapshot_id,tracks.total,items.total"),
            ),
        )
        .await
        {
            Err(_) => return Err(error("Spotify metadata retrieval timed out")),
            Ok(Err(Fetch::TooLarge)) => return Err(too_large()),
            Ok(Err(Fetch::Failed)) => return Err(unavailable()),
            Ok(Ok(meta)) => meta,
        };
        let holder = if truthy(&meta["items"]) {
            &meta["items"]
        } else {
            &meta["tracks"]
        };
        let total = holder
            .get("total")
            .filter(|v| v.is_u64())
            .and_then(Value::as_u64)
            .ok_or_else(|| error("Provider did not supply the playlist total"))?
            as usize;
        let name = text_of(&or(&meta["name"], json!("Imported playlist")));
        let snapshot = meta.get("snapshot_id").cloned().unwrap_or(Value::Null);
        let mut tracks: Vec<Map<String, Value>> = Vec::new();
        let mut warning: Option<&str> = None;
        while tracks.len() < total.min(REMOTE_LIMIT) {
            let offset = tracks.len();
            let left = budget.saturating_sub(begin.elapsed());
            let page = match tokio::time::timeout(
                left,
                self.json(&token, format!("{base}/items?limit=50&offset={offset}")),
            )
            .await
            {
                Err(_) => {
                    return if tracks.is_empty() {
                        Err(error("Spotify metadata retrieval timed out"))
                    } else {
                        Ok(result(
                            name,
                            tracks,
                            Some(total),
                            "api",
                            Some("time_budget"),
                            snapshot,
                        ))
                    };
                }
                Ok(Err(_)) => {
                    warning = Some("page_failed");
                    break;
                }
                Ok(Ok(page)) => page,
            };
            let entries = page["items"].as_array().cloned().unwrap_or_default();
            if page["offset"].as_u64() != Some(offset as u64)
                || page["total"].as_u64() != Some(total as u64)
                || entries.is_empty()
                || entries.len() > 50
                || offset + entries.len() > total
            {
                warning = Some("page_inconsistent");
                break;
            }
            for (i, e) in entries.iter().enumerate() {
                let item = match e.as_object() {
                    Some(o) => o
                        .get("item")
                        .or(o.get("track"))
                        .cloned()
                        .unwrap_or(Value::Null),
                    None => Value::Null,
                };
                tracks.push(spotify_track(&item, offset + i, false));
            }
        }
        if tracks.len() < total && warning.is_none() {
            warning = Some("resource_limit");
        }
        // Edits made during pagination are detected before claiming completeness.
        let left = budget.saturating_sub(begin.elapsed());
        match tokio::time::timeout(
            left,
            self.json(&token, format!("{base}?fields=snapshot_id")),
        )
        .await
        {
            Err(_) => {
                return Ok(result(
                    name,
                    tracks,
                    Some(total),
                    "api",
                    Some("time_budget"),
                    snapshot,
                ));
            }
            Ok(Err(_)) => warning = warning.or(Some("snapshot_unverified")),
            Ok(Ok(check)) => {
                if check.get("snapshot_id").unwrap_or(&Value::Null) != &snapshot {
                    return Err(error("Playlist changed during retrieval; retry"));
                }
            }
        }
        Ok(result(name, tracks, Some(total), "api", warning, snapshot))
    }
}

enum Fetch {
    Failed,
    TooLarge,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/import_sources.json` holds what 0.X's `spotify_client` answered for each input
    /// (written by `tests/import_sources.py`).
    #[test]
    fn sources_read_as_0x() {
        let cases: Value =
            serde_json::from_str(include_str!("../../../tests/import_sources.json")).unwrap();
        let answer = |r: Result<Playlist, SourceError>| match r {
            Ok(p) => {
                let mut out = p.info.clone();
                out.insert("name".into(), json!(p.name));
                out.insert(
                    "tracks".into(),
                    Value::Array(p.tracks.into_iter().map(Value::Object).collect()),
                );
                json!({"ok": out})
            }
            Err(e) => json!({"error": e.0}),
        };
        let mut checked = 0;
        for case in cases["exports"].as_array().unwrap() {
            let got = answer(parse_export(
                case["text"].as_str().unwrap(),
                case["name"].as_str().unwrap(),
            ));
            assert_eq!(got, case["answer"], "export {}", case["label"]);
            checked += 1;
        }
        for case in cases["embeds"].as_array().unwrap() {
            let got = answer(embed_playlist(case["html"].as_str().unwrap()));
            assert_eq!(got, case["answer"], "embed {}", case["label"]);
            checked += 1;
        }
        for case in cases["api_tracks"].as_array().unwrap() {
            let got = Value::Object(spotify_track(&case["track"], 7, false));
            assert_eq!(got, case["answer"], "api track {}", case["label"]);
            checked += 1;
        }
        for case in cases["ids"].as_array().unwrap() {
            assert_eq!(
                json!(playlist_id(case["url"].as_str().unwrap())),
                case["id"],
                "id {}",
                case["url"]
            );
            checked += 1;
        }
        assert!(checked > 40, "{checked} cases");
    }
}
