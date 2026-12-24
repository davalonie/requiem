//! «Continuar con música similar» (#63): a few songs that fit when a queue ends, chosen by the
//! engine as a radio of the last song (`radio.rs`). What is stored and the library answer first;
//! YouTube Music is asked only when they do not give enough, so the helper may stay asleep.
//! Read-only: no list, queue or statistic is written.
//!
//! 0.X (`homelab/continuation.py`) shuffled songs of any generated list after the related ones.
//! 1.0 keeps to the context: when nothing fits, the queue ends.
use super::*;
use radio::{Start, choose, ground, item};
use requiem_engine::text::primary;

const BATCH: usize = 5;
/// A batch by fewer artists than this is completed from outside.
const VARIETY: usize = 3;

/// 0.X's `Continue` body: `artists` (≤ 10), `exclude` (≤ 600) and an optional `videoId`; 1.0 adds
/// the song that ended, `track`. Nothing else. Strings are strict, as pydantic reads `str`.
struct Body {
    artists: Vec<String>,
    exclude: HashSet<String>,
    video: Option<String>,
    track: Option<catalog::Track>,
}

fn strings(value: Option<&Value>, max: usize, keep: usize) -> Option<Vec<String>> {
    let Some(value) = value else {
        return Some(Vec::new());
    };
    let list = value.as_array()?;
    if list.len() > max {
        return None;
    }
    list.iter()
        .map(|v| Some(v.as_str()?.chars().take(keep).collect()))
        .collect()
}

fn body(bytes: &[u8]) -> Result<Body> {
    let map: serde_json::Map<String, Value> =
        serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if map
        .keys()
        .any(|k| !matches!(k.as_str(), "artists" | "exclude" | "videoId" | "track"))
    {
        return Err(invalid());
    }
    let artists = strings(map.get("artists"), 10, 300).ok_or_else(invalid)?;
    let exclude = strings(map.get("exclude"), 600, 140).ok_or_else(invalid)?;
    let video = match map.get("videoId") {
        None | Some(Value::Null) => None,
        Some(Value::String(v))
            if v.len() == 11
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            Some(v.clone())
        }
        Some(_) => return Err(invalid()),
    };
    let track = match map.get("track") {
        None | Some(Value::Null) => None,
        Some(track) => Some(serde_json::from_value(track.clone()).map_err(|_| invalid())?),
    };
    Ok(Body {
        track,
        artists,
        exclude: exclude.into_iter().collect(),
        video,
    })
}

async fn enabled(s: &App, account: i64) -> Result<bool> {
    let stored = s
        .store
        .facts
        .read(move |c| Ok(setting(c, account, CONTINUE_SETTING)?))?
        .await?;
    Ok(stored.is_none_or(|v| v.as_bool().unwrap_or(true)))
}

pub(super) async fn continue_similar(
    State(s): State<App>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body = body(&bytes)?;
    crate::library::still_valid(&s, &p).await?;
    let off = || Json(json!({"enabled": false, "items": []}));
    if !enabled(&s, p.id).await? {
        return Ok(off());
    }
    let cx = Context::open(&s, &p, &grant).await?;
    let start = Start {
        artists: body.artists,
        track: body.track,
        video: body.video,
    };
    let Some(ground) = ground(&cx, &start).await? else {
        return Ok(Json(json!({"enabled": true, "items": []})));
    };
    let mut chosen = choose(&cx, &start, &ground, &body.exclude, BATCH, false).await?;
    let artists: HashSet<String> = chosen.iter().map(|e| primary(&e.track.artist)).collect();
    if chosen.len() < BATCH || artists.len() < VARIETY {
        let more = choose(&cx, &start, &ground, &body.exclude, BATCH, true).await?;
        if more.len() >= chosen.len() {
            chosen = more;
        }
        if !enabled(&s, p.id).await? {
            return Ok(off());
        }
    }
    let items: Vec<Value> = chosen.into_iter().filter_map(item).collect();
    Ok(Json(json!({"enabled": true, "items": items})))
}

#[cfg(test)]
mod unit {
    use super::body;

    #[test]
    fn the_body_is_read_as_strictly_as_0x() {
        assert!(body(br#"{}"#).is_ok());
        assert!(body(br#"{"videoId": null, "artists": ["A"], "exclude": []}"#).is_ok());
        assert!(body(br#"{"videoId": "short"}"#).is_err());
        assert!(body(br#"{"artists": [1]}"#).is_err());
        assert!(body(br#"{"artists": null}"#).is_err());
        assert!(body(br#"{"other": 1}"#).is_err());
        let many = format!(r#"{{"artists": [{}]}}"#, [r#""a""#; 11].join(","));
        assert!(body(many.as_bytes()).is_err());
    }
}
