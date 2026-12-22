//! «Continuar con música similar» (#63, 0.X `homelab/continuation.py`): a few related songs when
//! a queue ends. Read-only: no list, queue or statistic is written.
//!
//! 1. The account's generated lists (#88): songs of the lists about the artists just heard
//!    first, then the rest, shuffled, at most two by one artist.
//! 2. Without them, the radio of the YouTube recording that ended, keeping what may stream.
//! 3. Without a recording, other songs by the first artist in the person's own library, when
//!    the queue played from it.
use super::*;
use requiem_engine::text::credits;

const BATCH: usize = 5;

fn names(artist: &str) -> BTreeSet<String> {
    credits("x", artist).1
}

/// 0.X's `Continue` body: `artists` (≤ 10), `exclude` (≤ 600) and an optional `videoId`, nothing
/// else. Strings are strict, as pydantic reads `str`.
struct Body {
    artists: Vec<String>,
    exclude: HashSet<String>,
    video: Option<String>,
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
        .any(|k| !matches!(k.as_str(), "artists" | "exclude" | "videoId"))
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
    Ok(Body {
        artists,
        exclude: exclude.into_iter().collect(),
        video,
    })
}

/// A uniform shuffle from the system's random source.
fn shuffle<T>(list: &mut [T]) {
    for i in (1..list.len()).rev() {
        let mut bytes = [0u8; 8];
        if getrandom::fill(&mut bytes).is_err() {
            return;
        }
        list.swap(i, (u64::from_le_bytes(bytes) % (i as u64 + 1)) as usize);
    }
}

fn ident(track: &catalog::Track) -> String {
    format!("{}:{}", track.source.as_str(), track.source_id)
}

/// 0.X `batch`: up to five songs from the ready generated lists.
fn from_lists(
    c: &Connection,
    account: i64,
    artists: &[String],
    exclude: &HashSet<String>,
) -> requiem_store::Result<Vec<Value>> {
    let heard: BTreeSet<String> = artists.iter().flat_map(|a| names(a)).collect();
    let (mut related, mut other) = (Vec::new(), Vec::new());
    let mut seen = exclude.clone();
    for row in rows(c, account, None)?
        .into_iter()
        .filter(|r| r.state == "ready")
    {
        let list = entries(c, account, &row.key)?;
        // A «Mix <artist>» list is about that artist even when none of its songs are theirs.
        let title = row.name.strip_prefix("Mix ").unwrap_or(&row.name);
        let about = !heard.is_disjoint(&names(title))
            || list
                .iter()
                .any(|e| !heard.is_disjoint(&names(&e.entry.track.artist)));
        for e in list {
            if !seen.insert(ident(&e.entry.track)) {
                continue;
            }
            let item = (e.entry.track, e.entry.cover);
            if about {
                related.push(item);
            } else {
                other.push(item);
            }
        }
    }
    shuffle(&mut related);
    shuffle(&mut other);
    let mut chosen = Vec::new();
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    for (track, cover) in related.into_iter().chain(other) {
        // Variety: at most two songs by one artist in a batch.
        let name = names(&track.artist).into_iter().next().unwrap_or_default();
        let count = per_artist.entry(name).or_default();
        if *count >= 2 {
            continue;
        }
        *count += 1;
        chosen.push(json!({"track": track, "cover": cover}));
        if chosen.len() == BATCH {
            break;
        }
    }
    Ok(chosen)
}

fn item(track: catalog::Track) -> Option<Value> {
    let mut id = [0u8; 16];
    getrandom::fill(&mut id).ok()?;
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    Some(json!({"id": crate::playlists::uuid_text(&id), "track": track, "cover": null}))
}

/// 0.X `radio`: a new listener may have no generated lists yet.
async fn radio(cx: &Context<'_>, video: &str, exclude: &HashSet<String>) -> Vec<Value> {
    if !cx.streamable(video) {
        return Vec::new();
    }
    let Some(rows) = cx.external("radio", json!({"videoId": video})).await else {
        return Vec::new();
    };
    let mut seen = exclude.clone();
    seen.insert(format!("youtube:{video}"));
    let mut items = Vec::new();
    for row in rows {
        let Some(id) = row["videoId"].as_str() else {
            continue;
        };
        if id.len() != 11 || seen.contains(&format!("youtube:{id}")) || !cx.streamable(id) {
            continue;
        }
        let track = serde_json::from_value::<catalog::Track>(json!({
            "source": "youtube", "source_id": id, "title": row["title"],
            "artist": row["artist"], "album": row["album"].as_str().unwrap_or(""),
        }));
        if let Ok(track) = track {
            seen.insert(format!("youtube:{id}"));
            items.extend(item(track));
        }
        if items.len() == BATCH {
            break;
        }
    }
    items
}

/// 0.X `library_followup`: other songs by the artist in the person's own library.
async fn library(cx: &Context<'_>, artist: &str, exclude: &HashSet<String>) -> Vec<Value> {
    let wanted = names(artist);
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut seen = exclude.clone();
    let mut items = Vec::new();
    for song in cx.library(artist, 20).await.unwrap_or_default() {
        if wanted.is_disjoint(&names(song["artist"].as_str().unwrap_or(""))) {
            continue;
        }
        let Some(track) = build::library_track(&song) else {
            continue;
        };
        if seen.insert(ident(&track)) {
            items.extend(item(track));
            if items.len() == BATCH {
                break;
            }
        }
    }
    items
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
    let account = p.id;
    let (artists, exclude) = (body.artists.clone(), body.exclude.clone());
    let mut items = s
        .store
        .facts
        .read(move |c| from_lists(c, account, &artists, &exclude))?
        .await?;
    if items.is_empty() {
        let cx = Context {
            s: &s,
            p: &p,
            grant: &grant,
            found: build::Found::default(),
        };
        if let Some(video) = &body.video {
            items = radio(&cx, video, &body.exclude).await;
        } else if let Some(first) = body.artists.first()
            && body.exclude.iter().any(|k| k.starts_with("navidrome:"))
        {
            items = library(&cx, first, &body.exclude).await;
        }
        crate::library::still_valid(&s, &p).await?;
        if !enabled(&s, p.id).await? {
            return Ok(off());
        }
    }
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
