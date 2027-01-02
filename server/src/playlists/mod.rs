//! Personal playlists (#79): mixed playlists kept by Requiem, edits of one's own Navidrome
//! playlists, recent playlists, custom covers and which playlists hold a song.
//!
//! Rules kept from 0.X (`routes/{mixed_playlists,playlist_edit,membership}.py`,
//! `homelab/{store,playlist_covers}.py`):
//! - A mixed playlist is private to the people who have it ([`shared`]). Every write carries the revision it read; a
//!   stale one answers 409 and changes nothing. Entries keep their id, order, repetitions and the
//!   track as this account reported it.
//! - A Navidrome playlist is edited only by its owner, comparing the songs the client last saw,
//!   and edits of one playlist run one at a time (the lock the library proxy also takes).
//! - A cover is a 640 px JPEG made from the upload; it is served only while its playlist is
//!   visible to the person asking (`library::proxy`).
use crate::{ApiError, Server, access::Credential, library, session};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    routing::{get, post, put},
};
use requiem_contract::ErrorCode;
use serde_json::Value;
use std::sync::Arc;

pub(crate) mod covers;
mod membership;
mod mixed;
pub(crate) use mixed::{Filled, fill, save_copy};
mod navidrome;
pub(crate) use navidrome::Writing;
mod recent;
mod shared;
#[cfg(test)]
mod tests;

/// Per-process playlist state: the membership index and the cover converter's single slot.
pub(crate) struct Playlists {
    membership: membership::Membership,
    /// Decoding a large photo needs tens of MB for a moment; one at a time bounds the peak.
    covers: tokio::sync::Semaphore,
}
impl Playlists {
    pub(crate) fn new() -> Self {
        Self {
            membership: membership::Membership::default(),
            covers: tokio::sync::Semaphore::new(1),
        }
    }
    /// After a song leaves a library: Navidrome hides it from playlists without changing their
    /// stamps, so the account's index is rebuilt on the next question.
    pub(crate) fn forget(&self, account: i64) {
        self.membership.forget(account);
    }
    /// After any write to one Navidrome playlist.
    pub(crate) fn changed(&self, account: i64, playlist: &str) {
        self.membership.changed(account, playlist);
    }
}

type Result<T> = std::result::Result<T, ApiError>;
type App = Arc<Server>;

/// Mixed playlists hold at most this many entries and each account at most this many playlists.
const MAX_ITEMS: usize = 500;
const MAX_PLAYLISTS: i64 = 200;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/mixed-playlists", get(mixed::list).post(mixed::create))
        .route(
            "/api/mixed-playlists/{key}",
            get(mixed::detail).put(mixed::edit).delete(mixed::remove),
        )
        .route(
            "/api/mixed-playlists/{key}/export-navidrome",
            post(mixed::export),
        )
        .route("/api/mixed-playlists/{key}/members", post(shared::add))
        .route("/api/people", get(shared::people))
        .route("/api/playlists/{playlist_id}/share", post(shared::convert))
        .route(
            "/api/recent-playlists",
            get(recent::list).post(recent::remember),
        )
        .route("/api/playlists/{playlist_id}/edit", post(navidrome::edit))
        .route("/api/playlists/membership", get(membership::lookup))
        .route(
            "/api/playlists/{playlist_id}/membership",
            put(membership::change),
        )
        // 500 entries with full track reports stay well below 1 MiB; Navidrome edits name ids.
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

/// Cover uploads, outside the server's 1 MiB request limit: the handler reads the body in pieces
/// up to its own limit.
pub(crate) fn upload_routes() -> Router<App> {
    Router::new()
        .route(
            "/api/playlist-covers/{kind}/{playlist_id}",
            put(covers::upload),
        )
        .layer(DefaultBodyLimit::disable())
}

fn invalid() -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand)
}
fn refused(detail: &'static str) -> ApiError {
    invalid().detail(detail)
}
fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry).detail("playlist not found")
}
fn conflict(detail: &'static str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, ErrorCode::StaleRevision).detail(detail)
}
fn unavailable() -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, ErrorCode::NetworkUnavailable)
        .detail("playlist service unavailable")
}

/// 0.X `subsonic_request`: a strict playlist call. A refusal is never an empty answer.
pub(crate) async fn strict(
    s: &Server,
    grant: &Credential,
    verb: &str,
    pairs: &[(&str, &str)],
) -> Result<Value> {
    match library::subsonic_answer(s, grant, verb, pairs).await? {
        Ok(body) => Ok(body),
        Err(Some(70)) if verb == "getPlaylist" => Err(not_found()),
        Err(Some(40 | 41 | 44)) => Err(ApiError::expired()),
        Err(_) => Err(unavailable()),
    }
}

/// A Navidrome playlist this person owns (0.X `owned_playlist`): 404 when it is not visible,
/// 403 when someone else owns it.
pub(crate) async fn owned(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    id: &str,
) -> Result<Value> {
    let body = strict(s, grant, "getPlaylist", &[("id", id)]).await?;
    let playlist = body.get("playlist").cloned().unwrap_or(Value::Null);
    if playlist["owner"].as_str() != Some(p.name.as_str()) {
        return Err(
            ApiError::new(StatusCode::FORBIDDEN, ErrorCode::WrongSession)
                .detail("only the owner can complete this playlist"),
        );
    }
    Ok(playlist)
}

/// The song ids of a Navidrome playlist, in order.
pub(crate) fn song_ids(playlist: &Value) -> Vec<String> {
    playlist["entry"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|s| s["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// A library song id: 0.X refused the app's `preview|` and `external|` ids, which Navidrome
/// silently dropped.
fn library_song(id: &str) -> bool {
    !id.is_empty() && !id.contains('|')
}

fn uuid_bytes(id: &str) -> [u8; 16] {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * i..2 * i + 2).unwrap_or("00"), 16).unwrap_or(0);
    }
    out
}

pub(crate) fn uuid_text(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// A random version-4 UUID for a new playlist.
fn new_uuid() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::StorageFailed))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(uuid_text(&bytes))
}
