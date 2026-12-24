//! The track a client names, validated as 0.X's `Track` model, and its shared rows (#76, #78).
//!
//! `tracks` holds one row per playable thing, shared by every account. `track_reports` keeps each
//! distinct report exactly as received. Personal rows point at both: the shared track for identity
//! and statistics, the report for what that account saved and sees.
use requiem_store::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Navidrome,
    Youtube,
    AuthorizedHttp,
}
impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Navidrome => "navidrome",
            Self::Youtube => "youtube",
            Self::AuthorizedHttp => "authorized_http",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "navidrome" => Self::Navidrome,
            "youtube" => Self::Youtube,
            "authorized_http" => Self::AuthorizedHttp,
            _ => return None,
        })
    }
}

/// Same fields, limits and output as 0.X `homelab.models.Track`, in the same order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub source: Source,
    #[serde(deserialize_with = "source_id")]
    pub source_id: String,
    #[serde(deserialize_with = "text_1_300")]
    pub title: String,
    #[serde(deserialize_with = "text_1_300")]
    pub artist: String,
    #[serde(default, deserialize_with = "text_0_300")]
    pub album: String,
    #[serde(default, deserialize_with = "duration")]
    pub duration: Option<f64>,
    #[serde(default, deserialize_with = "optional_uuid")]
    pub recording_mbid: Option<String>,
    #[serde(default, deserialize_with = "uuids")]
    pub artist_mbids: Vec<String>,
    #[serde(default, deserialize_with = "isrc")]
    pub isrc: Option<String>,
}

pub fn valid_source_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn source_id<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let id = String::deserialize(d)?;
    valid_source_id(&id)
        .then_some(id)
        .ok_or_else(|| D::Error::custom("invalid source_id"))
}
fn bounded<'de, D: Deserializer<'de>>(d: D, min: usize) -> std::result::Result<String, D::Error> {
    let text = String::deserialize(d)?;
    (min..=300)
        .contains(&text.chars().count())
        .then_some(text)
        .ok_or_else(|| D::Error::custom("text length"))
}
fn text_1_300<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    bounded(d, 1)
}
fn text_0_300<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    bounded(d, 0)
}
fn duration<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    let value = Option::<f64>::deserialize(d)?;
    match value {
        Some(v) if !(v > 0.0 && v <= 86_400.0) => Err(D::Error::custom("duration")),
        other => Ok(other),
    }
}

/// Canonical lower-case hyphenated form of the spellings pydantic accepts for a UUID.
pub fn normalize_uuid(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text
        .strip_prefix("urn:uuid:")
        .or_else(|| text.strip_prefix("URN:UUID:"))
        .unwrap_or(text);
    let text = text
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .unwrap_or(text);
    let hex: String = if text.len() == 36 {
        let b = text.as_bytes();
        if [8, 13, 18, 23].iter().any(|&i| b[i] != b'-') {
            return None;
        }
        text.chars().filter(|&c| c != '-').collect()
    } else {
        text.to_owned()
    };
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let h = hex.to_ascii_lowercase();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}
fn optional_uuid<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|t| normalize_uuid(&t).ok_or_else(|| D::Error::custom("uuid")))
        .transpose()
}
fn uuids<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let list = Vec::<String>::deserialize(d)?;
    if list.len() > 20 {
        return Err(D::Error::custom("too many artist ids"));
    }
    list.iter()
        .map(|t| normalize_uuid(t).ok_or_else(|| D::Error::custom("uuid")))
        .collect()
}
pub fn valid_isrc(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 12
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..5]
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && b[5..].iter().all(u8::is_ascii_digit)
}
fn isrc<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    match value {
        Some(t) if !valid_isrc(&t) => Err(D::Error::custom("isrc")),
        other => Ok(other),
    }
}

/// Shared track and report rows for `track`, created when missing. Inside a write transaction.
pub fn intern(c: &Connection, track: &Track, now: i64) -> Result<(i64, i64)> {
    let source = track.source.as_str();
    let duration_ms = track.duration.map(|d| (d * 1000.0).round() as i64);
    let artist_mbids = serde_json::to_string(&track.artist_mbids).unwrap_or_else(|_| "[]".into());
    // The digest is over the canonical JSON of the report, so the same report is stored once.
    let canonical = serde_json::to_vec(&(
        source,
        &track.source_id,
        &track.title,
        &track.artist,
        &track.album,
        duration_ms,
        &track.isrc,
        &track.recording_mbid,
        &track.artist_mbids,
    ))
    .unwrap_or_default();
    let digest = &Sha256::digest(&canonical)[..16];
    c.execute(
        "INSERT INTO track_reports(digest,source,source_id,title,artist_credit,album,duration_ms,isrc,
         recording_mbid,artist_mbids) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(digest) DO NOTHING",
        params![
            digest,
            source,
            track.source_id,
            track.title,
            track.artist,
            track.album,
            duration_ms,
            track.isrc,
            track.recording_mbid,
            artist_mbids
        ],
    )?;
    let report: i64 = c.query_row(
        "SELECT id FROM track_reports WHERE digest=?",
        [digest],
        |r| r.get(0),
    )?;
    c.execute(
        "INSERT INTO tracks(source,source_id,title,artist_credit,album,duration_ms,isrc,first_seen_at_ms)
         VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(source,source_id) DO NOTHING",
        params![
            source,
            track.source_id,
            track.title,
            track.artist,
            track.album,
            duration_ms,
            track.isrc,
            now
        ],
    )?;
    let id: i64 = c.query_row(
        "SELECT id FROM tracks WHERE source=? AND source_id=?",
        params![source, track.source_id],
        |r| r.get(0),
    )?;
    // A reported recording is a hint for the engine (#87), never a verified identity (#93), and
    // the first report keeps it: another account cannot move a shared track to another recording.
    if let Some(mbid) = &track.recording_mbid {
        c.execute(
            "INSERT INTO recordings(mbid) VALUES(?) ON CONFLICT(mbid) DO NOTHING",
            [mbid],
        )?;
        c.execute(
            "UPDATE tracks SET recording_id=(SELECT id FROM recordings WHERE mbid=?),
             recording_link='reported' WHERE id=? AND recording_id IS NULL",
            params![mbid, id],
        )?;
    }
    Ok((id, report))
}

/// The track as `report` holds it, in the 0.X output shape.
pub fn report(c: &Connection, report: i64) -> Result<Option<Track>> {
    Ok(c.query_row(
        "SELECT source,source_id,title,artist_credit,album,duration_ms,recording_mbid,artist_mbids,isrc
         FROM track_reports WHERE id=?",
        [report],
        |r| {
            let source: String = r.get(0)?;
            let mbids: String = r.get(7)?;
            Ok(Track {
                source: Source::parse(&source).unwrap_or(Source::Youtube),
                source_id: r.get(1)?,
                title: r.get(2)?,
                artist: r.get(3)?,
                album: r.get(4)?,
                duration: r.get::<_, Option<i64>>(5)?.map(|ms| ms as f64 / 1000.0),
                recording_mbid: r.get(6)?,
                artist_mbids: serde_json::from_str(&mbids).unwrap_or_default(),
                isrc: r.get(8)?,
            })
        },
    )
    .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validation_matches_the_0x_model() {
        let ok: Track = serde_json::from_value(json!({"source":"youtube","source_id":"yt-ref_9",
            "title":"T","artist":"A","duration":180,"recording_mbid":"{6B1F0D5E00004000800000000000A001}",
            "artist_mbids":["urn:uuid:6b1f0d5e-0000-4000-8000-00000000a001"],"isrc":"ESA012600001"}))
        .unwrap();
        assert_eq!(
            ok.recording_mbid.as_deref(),
            Some("6b1f0d5e-0000-4000-8000-00000000a001")
        );
        assert_eq!(serde_json::to_value(&ok).unwrap()["duration"], json!(180.0));
        for bad in [
            json!({"source":"spotify","source_id":"a","title":"T","artist":"A"}),
            json!({"source":"youtube","source_id":"a/b","title":"T","artist":"A"}),
            json!({"source":"youtube","source_id":"a","title":"","artist":"A"}),
            json!({"source":"youtube","source_id":"a","title":"T","artist":"A","extra":1}),
            json!({"source":"youtube","source_id":"a","title":"T","artist":"A","duration":0}),
            json!({"source":"youtube","source_id":"a","title":"T","artist":"A","duration":86401}),
            json!({"source":"youtube","source_id":"a","title":"T","artist":"A","isrc":"esa012600001"}),
            json!({"source":"youtube","source_id":"a","title":"T","artist":"A","album":null}),
            json!({"source":"youtube","source_id":"a","title":"T","artist":"A","recording_mbid":"nope"}),
            json!({"source":"youtube","source_id":"x".repeat(129),"title":"T","artist":"A"}),
            json!({"source":"youtube","source_id":"a","title":"é".repeat(301),"artist":"A"}),
        ] {
            assert!(
                serde_json::from_value::<Track>(bad.clone()).is_err(),
                "{bad}"
            );
        }
        let long: Track = serde_json::from_value(
            json!({"source":"youtube","source_id":"a","title":"é".repeat(300),"artist":"A"}),
        )
        .unwrap();
        assert_eq!(long.album, "");
    }
}
