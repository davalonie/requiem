//! The music library (#78): Navidrome through Subsonic, the administrator's catalogue of authorised
//! sources, external favourites and the shared song store.
//!
//! Everything a person reads comes from Navidrome with that person's own Subsonic grant, so
//! Navidrome's library permissions apply as they are. Requiem adds no global copy of a library:
//! the only library-sized structure is the short-lived artist index, bounded below.
mod artists;
mod downloads;
#[cfg(test)]
mod downloads_tests;
mod edition;
mod files;
pub(crate) mod imports;
mod photos;
mod preferences;
mod proxy;
mod recover;
#[cfg(test)]
mod recover_tests;
mod scan;
pub(crate) mod shared;
mod sources;
mod tag;
pub(crate) use artists::performers_of;
pub(crate) use downloads::public_text;
pub(crate) use photos::listened;
#[cfg(test)]
pub(crate) mod tests;

use crate::{ApiError, Server, access::Credential, session};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post, put},
};
use requiem_contract::ErrorCode;
use requiem_store::now_ms;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    hash::Hash,
    path::PathBuf,
    sync::{Arc, Weak},
};

type Result<T> = std::result::Result<T, ApiError>;
type App = Arc<Server>;

pub(crate) use files::sweep_store;
pub(crate) use proxy::{KeepCacheControl, cover_name};
pub(crate) use sources::Catalogue;
pub use sources::SourcesConfig;

fn invalid() -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand)
}
fn bad_request(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidCommand).detail(detail)
}
fn not_found(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry).detail(detail)
}
fn conflict(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand).detail(detail)
}
fn forbidden(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, ErrorCode::WrongSession).detail(detail)
}
fn unavailable(detail: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::SourceUnavailable,
    )
    .detail(detail)
}
fn upstream(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, ErrorCode::NetworkUnavailable).detail(detail)
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/library/{*subpath}", get(proxy::proxy))
        .route(
            "/api/track-preferences",
            get(preferences::list).put(preferences::set),
        )
        .route("/api/sources", get(sources::catalogue))
        .route(
            "/api/sources/{source}/{source_id}/capabilities",
            get(sources::capabilities),
        )
        .route("/api/sources/{source_id}/save", post(sources::save))
        .route("/api/rescan", post(scan::rescan))
        .route("/api/track/{track_id}", delete(files::delete_track))
        .route("/api/download", post(downloads::start))
        .route("/api/status/{job_id}", get(downloads::status))
        .route("/api/jobs/{job_id}/cancel", post(downloads::cancel))
        .route("/api/downloads", get(downloads::list))
        .route("/api/downloads/{job_id}", delete(downloads::remove))
        .route("/api/downloads/{job_id}/retry", post(downloads::retry))
        .route(
            "/api/recover",
            get(recover::state).post(recover::start).put(recover::go_on),
        )
        .route("/api/recover/songs", get(recover::songs))
        .route(
            "/api/recover/{video}",
            post(recover::replace).delete(recover::leave),
        )
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
}

/// Images a person chooses, outside the server's 1 MiB request limit: the handler reads the body in
/// pieces up to its own.
pub(crate) fn upload_routes() -> Router<App> {
    let photo = put(photos::chosen::choose).delete(photos::chosen::forget);
    Router::new()
        .route("/api/artist-photos/{artist_id}", photo)
        .layer(axum::extract::DefaultBodyLimit::disable())
}

/// Imports carry exports of up to 4 Mi characters and archives of up to 8 MiB: outside the
/// server's 1 MiB request limit, each route with its own.
pub(crate) fn import_routes() -> Router<App> {
    imports::routes()
}

/// Per-key async locks that disappear with their last holder: the map never outgrows the work
/// in flight.
pub(crate) struct KeyedLocks<K> {
    map: std::sync::Mutex<HashMap<K, Weak<tokio::sync::Mutex<()>>>>,
}
impl<K> Default for KeyedLocks<K> {
    fn default() -> Self {
        Self {
            map: std::sync::Mutex::default(),
        }
    }
}
impl<K: Hash + Eq> KeyedLocks<K> {
    pub(crate) fn get(&self, key: K) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = map.get(&key).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        map.insert(key, Arc::downgrade(&lock));
        lock
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, lock| lock.strong_count() > 0);
        map.len()
    }
}

/// Library state of one server. Every structure is bounded by work in flight or a fixed size.
pub(crate) struct Library {
    pub(crate) artists: artists::Cache,
    pub(crate) photos: photos::Photos,
    /// Playlist writes of one account and playlist run one at a time (shared with #79).
    pub(crate) playlists: KeyedLocks<(i64, String)>,
    pub(crate) made: proxy::Made,
    pub(crate) saves: sources::Saves,
    pub(crate) catalogue: Catalogue,
    pub(crate) downloads: downloads::Downloads,
    pub(crate) imports: imports::Imports,
    pub(crate) sharing: shared::Sharing,
    pub(crate) recoveries: recover::Recoveries,
}
impl Library {
    pub(crate) fn new(config: &crate::Config) -> Self {
        Self {
            artists: artists::Cache::default(),
            photos: photos::Photos::default(),
            playlists: KeyedLocks::default(),
            made: proxy::Made::default(),
            saves: sources::Saves::default(),
            catalogue: Catalogue::new(config.sources.clone()),
            // 0.X MUSIC_DOWNLOAD_MAX_BYTES, never above 64 MiB.
            downloads: downloads::Downloads::new(
                crate::env::text("MUSIC_DOWNLOAD_MAX_BYTES").and_then(|v| v.parse().ok()),
            ),
            imports: imports::Imports::default(),
            sharing: shared::Sharing::default(),
            recoveries: recover::Recoveries::default(),
        }
    }
}

/// A Subsonic call on the person's behalf, with authentication in a form body so it never appears
/// in a URL. Strict: an upstream failure is an error, never an empty result.
pub(crate) async fn subsonic(
    s: &Server,
    grant: &Credential,
    verb: &str,
    pairs: &[(&str, &str)],
) -> Result<Value> {
    subsonic_answer(s, grant, verb, pairs)
        .await?
        .map_err(refusal)
}

/// What the client hears about a failure code Navidrome answered with.
fn refusal(code: Option<i64>) -> ApiError {
    match code {
        Some(70) => not_found("not found"),
        Some(40 | 41 | 44) => ApiError::expired(),
        Some(50) => forbidden("not permitted by the library"),
        _ => upstream("music service unavailable"),
    }
}

/// A Subsonic answer, or the failure code Navidrome answered with. `Err` only when no valid answer
/// arrived, so callers can tell a refusal from an unreachable service.
pub(crate) async fn subsonic_answer(
    s: &Server,
    grant: &Credential,
    verb: &str,
    pairs: &[(&str, &str)],
) -> Result<std::result::Result<Value, Option<i64>>> {
    let mut form: Vec<(&str, &str)> = grant.params().to_vec();
    form.extend_from_slice(pairs);
    let body = serde_urlencoded::to_string(&form).map_err(|_| invalid())?;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    let r = s
        .clients
        .library_request(
            reqwest::Method::POST,
            &format!("rest/{verb}"),
            headers,
            Some(body.into_bytes()),
        )
        .await
        .map_err(|_| upstream("music service unavailable"))?;
    if r.status != 200 {
        return Err(upstream("music service unavailable"));
    }
    let mut body: Value =
        serde_json::from_slice(&r.body).map_err(|_| upstream("music service unavailable"))?;
    let response = body["subsonic-response"].take();
    match response["status"].as_str() {
        Some("ok") => Ok(Ok(response)),
        Some("failed") => Ok(Err(response["error"]["code"].as_i64())),
        _ => Err(upstream("music service unavailable")),
    }
}

/// The private library a managed account owns, and where it lives on disk.
pub(crate) struct Owned {
    pub(crate) local_id: i64,
    pub(crate) navidrome_id: i64,
    pub(crate) root: PathBuf,
}

/// Revalidate the write grant before touching files. Stored rows are not authority on their own:
/// Navidrome must still list the library for this person, and the session must still be live.
pub(crate) async fn require_library(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
) -> Result<Owned> {
    if !s.access.managed {
        return Err(forbidden("assigned library required; sign in again"));
    }
    let account = p.id;
    let owned = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT l.id,l.navidrome_library_id FROM account_libraries p
                 JOIN libraries l ON l.id=p.library_id
                 WHERE p.account_id=? AND p.access='owner' AND l.managed=1",
                [account],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?)
        })?
        .await?
        .ok_or_else(|| forbidden("assigned library required; sign in again"))?;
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
        .is_some_and(|list| list.iter().any(|f| f["id"].as_i64() == Some(owned.1)));
    if !listed {
        return Err(forbidden("library access is no longer permitted"));
    }
    still_valid(s, p).await?;
    Ok(Owned {
        local_id: owned.0,
        navidrome_id: owned.1,
        root: s.config.music.join(&p.uid),
    })
}

/// After waiting on another service: a session revoked meanwhile gets nothing new.
pub(crate) async fn still_valid(s: &Server, p: &session::Principal) -> Result<()> {
    let check = p.clone();
    if !s.store.facts.read(move |c| check.valid(c, false))?.await? {
        return Err(ApiError::expired());
    }
    Ok(())
}

/// 0.X `normalize`: case, accents and punctuation do not count when comparing names.
pub(crate) fn loose(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfkd()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
