//! YouTube Music search and pages (#82): `/api/search`, `/api/search/artists`,
//! `/api/artist/{channel_id}`, `/api/artist/{channel_id}/songs` and `/api/album/{browse_id}`.
//!
//! The answers come from the Python helper (#81) with 0.X's shapes; the helper's tests check
//! them against 0.X for the same provider data. A search waits behind playback, never the
//! reverse. Repeated searches of one session within two minutes are answered from memory, and
//! identical searches in flight share one request to the provider. With YouTube off nothing
//! reaches the provider.

use crate::helper::{Failure, Priority};
use crate::library::KeyedLocks;
use crate::{ApiError, Server, session};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use indexmap::IndexMap;
use requiem_contract::ErrorCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type App = Arc<Server>;
type Result<T> = std::result::Result<T, ApiError>;

/// 0.X `routes/search.py`: two minutes, 128 entries, empty answers not kept.
const KEEP: Duration = Duration::from_secs(120);
const ENTRIES: usize = 128;
/// Inside the server's 15 s answer budget.
const DEADLINE: Duration = Duration::from_secs(14);

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/search", post(search))
        .route("/api/search/artists", post(search_artists))
        .route("/api/artist/{channel_id}", get(artist))
        .route("/api/artist/{channel_id}/songs", get(artist_songs))
        .route("/api/album/{browse_id}", get(album))
}

#[derive(Default)]
pub(crate) struct Searches {
    kept: Mutex<IndexMap<String, (Instant, Value)>>,
    locks: KeyedLocks<String>,
}

impl Searches {
    fn kept(&self, key: &str) -> Option<Value> {
        let mut kept = self.kept.lock().unwrap();
        let (until, value) = kept.get(key)?.clone();
        if Instant::now() >= until {
            kept.shift_remove(key);
            return None;
        }
        let index = kept.get_index_of(key).unwrap();
        let last = kept.len() - 1;
        kept.move_index(index, last);
        Some(value)
    }

    async fn cached(
        &self,
        s: &App,
        account: i64,
        key: String,
        op: &str,
        args: Value,
    ) -> Result<Value> {
        if let Some(found) = self.kept(&key) {
            return Ok(found);
        }
        let lock = self.locks.get(key.clone());
        let _one = lock.lock().await;
        if let Some(found) = self.kept(&key) {
            return Ok(found);
        }
        let value = ask(s, account, op, args).await?;
        if value.as_array().is_some_and(|a| !a.is_empty()) {
            let mut kept = self.kept.lock().unwrap();
            kept.insert(key, (Instant::now() + KEEP, value.clone()));
            while kept.len() > ENTRIES {
                kept.shift_remove_index(0);
            }
        }
        Ok(value)
    }
}

/// With YouTube off (`MUSIC_YOUTUBE_CAPABILITIES` empty: the local mode) Requiem does not
/// contact YouTube Music at all; 0.X searched it anyway.
fn youtube_off(s: &App) -> bool {
    s.config.sources.youtube.is_empty()
}

fn off() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, ErrorCode::SourceUnavailable)
        .detail("YouTube Music is not enabled")
}

async fn ask(s: &App, account: i64, op: &str, args: Value) -> Result<Value> {
    if youtube_off(s) {
        return Err(off());
    }
    s.helper
        .call(account, Priority::Browse, op, args, DEADLINE, None)
        .await
        .map_err(failed)
}

/// 0.X answered any provider failure with a bare 500; 1.0 says which kind it was.
fn failed(failure: Failure) -> ApiError {
    let unavailable = |status| ApiError::new(status, ErrorCode::NetworkUnavailable);
    match failure {
        Failure::TimedOut => unavailable(StatusCode::GATEWAY_TIMEOUT).detail("search timed out"),
        Failure::Busy | Failure::Crashed | Failure::Cancelled => {
            unavailable(StatusCode::SERVICE_UNAVAILABLE).detail("search is busy; try again")
        }
        Failure::Unavailable(_) => {
            unavailable(StatusCode::SERVICE_UNAVAILABLE).detail("search is not available")
        }
        Failure::Remote { retryable, .. } => {
            let status = if retryable {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_GATEWAY
            };
            unavailable(status).detail("search provider unavailable")
        }
    }
}

fn invalid() -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand)
}

/// A body that does not validate answers 422 after the session check, as 0.X did.
fn body<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| invalid())
}

fn limit() -> u32 {
    10
}

/// 0.X `SearchRequest`.
#[derive(Deserialize)]
struct SearchRequest {
    #[serde(default = "scope")]
    scope: String,
    query: String,
    #[serde(default = "limit")]
    limit: u32,
    #[serde(default = "source")]
    source: String,
}
fn scope() -> String {
    "all".into()
}
fn source() -> String {
    "youtube_music".into()
}

async fn search(
    State(s): State<App>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: SearchRequest = body(&bytes)?;
    let length = body.query.chars().count();
    if !matches!(body.scope.as_str(), "all" | "songs" | "artists")
        || !(1..=500).contains(&length)
        || !(1..=50).contains(&body.limit)
        || !matches!(body.source.as_str(), "youtube" | "youtube_music")
    {
        return Err(invalid());
    }
    if youtube_off(&s) {
        return Ok(Json(json!({"songs": [], "artists": []})));
    }
    let query = body.query.trim().to_owned();
    let base = format!("{}\u{0}{}\u{0}{query}", hex(&p.key), body.source);
    let songs = async {
        if body.scope == "artists" {
            return Ok(json!([]));
        }
        s.searches
            .cached(
                &s,
                p.id,
                format!("{base}\u{0}songs\u{0}{}", body.limit),
                "search",
                json!({"query": query, "limit": body.limit, "source": body.source}),
            )
            .await
    };
    let artists = async {
        if body.scope == "songs" || body.source != "youtube_music" {
            return Ok(json!([]));
        }
        s.searches
            .cached(
                &s,
                p.id,
                format!("{base}\u{0}artists"),
                "search_artists",
                json!({"query": query, "limit": 3}),
            )
            .await
    };
    let (songs, artists) = tokio::join!(songs, artists);
    Ok(Json(json!({"songs": songs?, "artists": artists?})))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 0.X `ArtistSearchRequest`: no upper bound on the query, and it is not trimmed.
#[derive(Deserialize)]
struct ArtistSearchRequest {
    query: String,
    #[serde(default = "limit")]
    limit: u32,
}

async fn search_artists(
    State(s): State<App>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: ArtistSearchRequest = body(&bytes)?;
    if body.query.is_empty() || !(1..=50).contains(&body.limit) {
        return Err(invalid());
    }
    if youtube_off(&s) {
        return Ok(Json(json!([])));
    }
    let answer = ask(
        &s,
        p.id,
        "search_artists",
        json!({"query": body.query, "limit": body.limit}),
    )
    .await?;
    Ok(Json(answer))
}

/// YouTube Music ids are short and plain; anything else names nothing there.
fn id(value: &str) -> Result<&str> {
    let plain = (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    plain
        .then_some(value)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry))
}

async fn artist(
    State(s): State<App>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let channel = id(&channel_id)?;
    Ok(Json(
        ask(&s, p.id, "artist", json!({"channelId": channel})).await?,
    ))
}

async fn artist_songs(
    State(s): State<App>,
    headers: HeaderMap,
    Path(channel_id): Path<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let channel = id(&channel_id)?;
    Ok(Json(
        ask(&s, p.id, "artist_songs", json!({"channelId": channel})).await?,
    ))
}

async fn album(
    State(s): State<App>,
    headers: HeaderMap,
    Path(browse_id): Path<String>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let browse = id(&browse_id)?;
    Ok(Json(
        ask(&s, p.id, "album", json!({"browseId": browse})).await?,
    ))
}

#[cfg(test)]
mod tests;
