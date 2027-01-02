//! External audio (#83): `GET /api/preview/{video_id}`, `POST /api/preview/{video_id}/prepare`
//! and `GET /api/external/{source_id}` (0.X `routes/tracks.py`, `services/preview_stream.py`
//! and `services/stream_buffer.py`).
//!
//! - The location of a YouTube song comes from the helper (#81) and is kept by Rust, so a song
//!   keeps playing after Python stops. Only an `https` location on the provider's media servers
//!   is used, with no cookies or credentials, and at most three of the provider's own redirects.
//! - The provider throttles one unranged request to about real time, so audio is always fetched
//!   in ranges of 2 MiB.
//! - A whole song is fetched once into the account's own copy (`cache.rs`, #84): later ranges,
//!   seeks and replays need no provider at all. It is written to disk only when the
//!   administrator gave the source the `cache` permission.
//! - A song that cannot be had says why in its status, so that an app knows whether to ask again:
//!   410 it is gone, 503 the provider limits requests (with the time to wait in `Retry-After`) or
//!   has a bad moment, 504 it took too long, 502 anything else, 429 too many wait.

use super::cache::{Fill, Key, Song};
use super::guard::{Observation, guarded, media_tag};
use super::{ANSWER, Result, status};
use crate::helper::streams::{From as Answered, Refusal, Resolved};
use crate::helper::{Cause, Priority};
use crate::session::{self, Principal};
use crate::{ApiError, Server};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{Stream, StreamExt};
use requiem_contract::ErrorCode;
use requiem_providers::TransportError;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

type App = Arc<Server>;

const CHUNK: u64 = 2 * 1024 * 1024;
const PREPARE_TIMEOUT: Duration = Duration::from_secs(90);
const PREPARES_PER_MINUTE: usize = 12;
const PREPARING_AT_ONCE: usize = 16;
const REDIRECTS: usize = 3;
/// Fresh locations asked for while reading one song. YouTube refuses about one in four past their
/// first megabyte, for good, and with it every other of the same session: each one is asked for in
/// another session, which is as likely to work as any.
pub(super) const RENEWALS: usize = 3;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/preview/{video_id}", get(preview))
        .route("/api/preview/{video_id}/prepare", post(prepare))
        .route("/api/external/{source_id}", get(external))
}

/// The answer for a song that cannot be had, noting the cause for the log line.
fn refused(cause: Cause, wait: Option<Duration>, observe: &mut Observation) -> ApiError {
    observe.cause = cause.name();
    let (code, detail) = match cause {
        Cause::Unavailable => (StatusCode::GONE, "the source does not have this song"),
        Cause::Limited => (
            StatusCode::SERVICE_UNAVAILABLE,
            "the source is limiting requests",
        ),
        Cause::Temporary => (
            StatusCode::SERVICE_UNAVAILABLE,
            "the source cannot be reached now",
        ),
        Cause::TimedOut => (StatusCode::GATEWAY_TIMEOUT, "the source took too long"),
        Cause::Busy => (StatusCode::TOO_MANY_REQUESTS, "audio resolution queue full"),
        Cause::Unknown => (StatusCode::BAD_GATEWAY, "couldn't fetch preview"),
    };
    let error = status(code, ErrorCode::SourceUnavailable, detail);
    match wait {
        Some(left) => error.retry_after(left.as_millis().div_ceil(1000).max(1) as u64),
        None => error,
    }
}

fn video_id(id: &str) -> Result<()> {
    let plain = id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if plain {
        Ok(())
    } else {
        Err(status(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidCommand,
            "invalid video id",
        ))
    }
}

/// Only `https` on the provider's media servers, port 443, no user information; only headers
/// that describe the client go with it (0.X `_safe_stream`).
fn safe_stream(
    s: &Server,
    url: &str,
    headers: &[(String, String)],
) -> Result<(reqwest::Url, Vec<(String, String)>)> {
    let refused = || {
        status(
            StatusCode::BAD_GATEWAY,
            ErrorCode::SourceUnavailable,
            "unsupported audio origin",
        )
    };
    let parsed = reqwest::Url::parse(url).map_err(|_| refused())?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    #[cfg(test)]
    let fixture = s
        .config
        .media_origin
        .as_deref()
        .is_some_and(|origin| url.starts_with(origin));
    #[cfg(not(test))]
    let fixture = {
        let _ = s;
        false
    };
    if fixture {
    } else if parsed.scheme() != "https"
        || !host.ends_with(".googlevideo.com")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(parsed.port(), None | Some(443))
    {
        return Err(refused());
    }
    let kept = headers
        .iter()
        .filter(|(k, _)| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "user-agent" | "accept" | "accept-language"
            )
        })
        .cloned()
        .collect();
    Ok((parsed, kept))
}

/// What a range of the provider's file failed with.
#[derive(Debug)]
pub(super) enum RelayError {
    /// The provider answered this status.
    Status(u16),
    /// No answer, or it broke off.
    Transport,
    /// No answer in time.
    TimedOut,
    /// It answered other bytes than asked.
    Protocol,
}

impl RelayError {
    /// Worth asking again: the connection dropped, or the provider was busy.
    pub(super) fn retryable(&self) -> bool {
        match self {
            Self::Status(code) => *code >= 500 || *code == 429,
            Self::Transport | Self::TimedOut => true,
            Self::Protocol => false,
        }
    }

    /// `renewed`: a song of YouTube, which refuses some locations and not others. Elsewhere the
    /// address is always the same one.
    fn cause(&self, renewed: bool) -> Cause {
        match self {
            Self::Status(429) => Cause::Limited,
            Self::Status(403 | 404 | 410) if renewed => Cause::Temporary,
            Self::Status(404 | 410) => Cause::Unavailable,
            Self::Status(500..) | Self::Transport => Cause::Temporary,
            Self::TimedOut => Cause::TimedOut,
            Self::Status(_) | Self::Protocol => Cause::Unknown,
        }
    }
}

impl From<TransportError> for RelayError {
    fn from(why: TransportError) -> Self {
        match why {
            TransportError::TimedOut => Self::TimedOut,
            _ => Self::Transport,
        }
    }
}

fn content_range(response: &reqwest::Response) -> Option<(u64, u64, u64)> {
    let text = response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    let (span, total) = text.strip_prefix("bytes ")?.split_once('/')?;
    let (a, b) = span.split_once('-')?;
    Some((a.parse().ok()?, b.parse().ok()?, total.parse().ok()?))
}

/// An address and the headers that go with it.
type Place = (reqwest::Url, Vec<(String, String)>);

/// Where a song is being read from, shared by everything that reads it. A YouTube song can go on
/// from another location when the provider refuses this one or sends a range to another server.
#[derive(Clone)]
pub(super) struct Origin {
    place: Arc<Mutex<Place>>,
    /// Another location must hold the very same file.
    total: Option<u64>,
    renewal: Option<Renewal>,
}

#[derive(Clone)]
struct Renewal {
    server: Weak<Server>,
    account: i64,
    video: String,
    priority: Priority,
    left: Arc<AtomicUsize>,
    /// The request that began it, for the log.
    id: String,
}

impl Origin {
    fn new(
        url: reqwest::Url,
        headers: Vec<(String, String)>,
        total: Option<u64>,
        renewal: Option<Renewal>,
    ) -> Self {
        let place = Arc::new(Mutex::new((url, headers)));
        Self {
            place,
            total,
            renewal,
        }
    }

    fn place(&self) -> Place {
        self.place.lock().unwrap().clone()
    }

    /// After `refusal` from `at`: whether there is another location to ask.
    async fn moved(&self, refusal: &reqwest::Response, at: &reqwest::Url) -> bool {
        let Some(renewal) = &self.renewal else {
            return false;
        };
        let Some(s) = renewal.server.upgrade() else {
            return false;
        };
        if self.place().0 != *at {
            return true; // Another reader of the same song has already moved it.
        }
        let code = refusal.status().as_u16();
        let refused = matches!(code, 403 | 404 | 410);
        if refused {
            // Also when it is given up: whoever plays the song next starts from another one.
            s.streams.forget(&renewal.video);
        }
        let spend = |n: usize| n.checked_sub(1);
        if renewal
            .left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, spend)
            .is_err()
        {
            return false;
        }
        let next = if let Some(location) = redirection(refusal) {
            safe_stream(&s, &location, &self.place().1)
                .inspect(|(url, headers)| {
                    s.streams
                        .replace(&renewal.video, url.to_string(), headers.clone());
                })
                .ok()
        } else if refused {
            location(
                &s,
                renewal.account,
                &renewal.video,
                renewal.priority,
                &renewal.id,
            )
            .await
            .ok()
            .and_then(|found| safe_stream(&s, &found.url, &found.headers).ok())
        } else {
            None
        };
        let Some(next) = next else { return false };
        *self.place.lock().unwrap() = next;
        true
    }
}

/// Where the provider sends this request instead.
fn redirection(response: &reqwest::Response) -> Option<String> {
    matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308)
        .then(|| response.headers().get(reqwest::header::LOCATION))
        .flatten()
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

struct Ranged {
    clients: crate::http::Clients,
    origin: Origin,
    pos: u64,
    end: u64,
    /// The open answer, the bytes still expected from it, and bytes to skip first (a provider
    /// that ignored the range sends the whole file).
    open: Option<(reqwest::Response, u64, u64)>,
    done: bool,
}

/// Bytes `start..=end` of the song, fetched in ranges of 2 MiB.
pub(super) fn relay_ranged(
    clients: crate::http::Clients,
    origin: Origin,
    start: u64,
    end: u64,
) -> impl Stream<Item = std::result::Result<Bytes, RelayError>> + Send + Unpin + 'static {
    let state = Ranged {
        clients,
        origin,
        pos: start,
        end,
        open: None,
        done: false,
    };
    Box::pin(futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if st.done {
                return None;
            }
            if st.open.is_none() {
                if st.pos > st.end {
                    return None;
                }
                let stop = (st.pos + CHUNK - 1).min(st.end);
                let range = format!("bytes={}-{stop}", st.pos);
                let (url, headers) = st.origin.place();
                let response = match st
                    .clients
                    .media_get(url.clone(), &headers, Some(&range))
                    .await
                {
                    Ok(r) => r,
                    Err(why) => {
                        st.done = true;
                        return Some((Err(why.into()), st));
                    }
                };
                let code = response.status().as_u16();
                if !response.status().is_success() {
                    if st.origin.moved(&response, &url).await {
                        continue;
                    }
                    st.done = true;
                    return Some((Err(RelayError::Status(code)), st));
                }
                if code == 206 {
                    let same = |total: u64| st.origin.total.is_none_or(|t| t == total);
                    match content_range(&response) {
                        Some((a, b, total))
                            if a == st.pos && b == stop && total > stop && same(total) =>
                        {
                            st.open = Some((response, stop - st.pos + 1, 0));
                        }
                        _ => {
                            st.done = true;
                            return Some((Err(RelayError::Protocol), st));
                        }
                    }
                } else {
                    // The provider ignored the range: the whole file from byte 0. Skip to
                    // where this response is, relay to its end, and stop.
                    let (skip, left) = (st.pos, st.end - st.pos + 1);
                    st.pos = st.end + 1;
                    st.open = Some((response, left, skip));
                }
            }
            let (response, left, skip) = st.open.as_mut().unwrap();
            match response.chunk().await {
                Err(_) => {
                    st.done = true;
                    return Some((Err(RelayError::Transport), st));
                }
                Ok(None) => {
                    if *left > 0 || *skip > 0 {
                        st.done = true;
                        return Some((Err(RelayError::Protocol), st));
                    }
                    st.open = None;
                }
                Ok(Some(mut block)) => {
                    if *skip > 0 {
                        let skipped = (*skip).min(block.len() as u64);
                        *skip -= skipped;
                        block = block.slice(skipped as usize..);
                        if block.is_empty() {
                            continue;
                        }
                    }
                    let ranged = st.pos <= st.end;
                    if block.len() as u64 > *left {
                        if ranged {
                            st.done = true;
                            return Some((Err(RelayError::Protocol), st));
                        }
                        block = block.slice(..*left as usize);
                    }
                    *left -= block.len() as u64;
                    if ranged {
                        st.pos += block.len() as u64;
                    }
                    if *left == 0 {
                        if !ranged {
                            st.done = true;
                        }
                        st.open = None;
                    }
                    return Some((Ok(block), st));
                }
            }
        }
    }))
}

/// The file's size (None when the source ignores ranges) and type, from one byte.
struct Probe {
    total: Option<u64>,
    content_type: String,
}

/// One-byte probe of the source. For YouTube, the provider's own redirects between its media
/// servers are followed (at most three, same checks); the location that answered is kept.
async fn probe(
    s: &App,
    mut url: reqwest::Url,
    mut headers: Vec<(String, String)>,
    video: Option<&str>,
) -> std::result::Result<(reqwest::Url, Vec<(String, String)>, Probe), RelayError> {
    for _ in 0..=REDIRECTS {
        let response = s
            .clients
            .media_get(url.clone(), &headers, Some("bytes=0-0"))
            .await?;
        let code = response.status().as_u16();
        if response.status().is_redirection() {
            let (Some(video), Some(location)) = (video, redirection(&response)) else {
                return Err(RelayError::Status(code));
            };
            let (next, kept) =
                safe_stream(s, &location, &headers).map_err(|_| RelayError::Status(code))?;
            s.streams.replace(video, next.to_string(), kept.clone());
            (url, headers) = (next, kept);
            continue;
        }
        if !response.status().is_success() {
            return Err(RelayError::Status(code));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let total = (code == 206)
            .then(|| content_range(&response).map(|r| r.2))
            .flatten();
        return Ok((
            url,
            headers,
            Probe {
                total,
                content_type,
            },
        ));
    }
    Err(RelayError::Status(310))
}

/// `start`, and `end` or none, of a client's range; anything else is the whole file (0.X
/// `parse_range`).
fn parse_range(headers: &HeaderMap) -> Option<(u64, Option<u64>)> {
    let text = headers.get(header::RANGE)?.to_str().ok()?.trim();
    let (a, b) = text.strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty()
        || a.len() > 19
        || b.len() > 19
        || !a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() {
        None
    } else {
        Some(b.parse().ok()?)
    };
    if end.is_some_and(|e| e < start) {
        return None;
    }
    Some((start, end))
}

/// The range clamped to `total` bytes; None is 416.
fn resolve_range(wanted: Option<(u64, Option<u64>)>, total: u64) -> Option<(u64, u64)> {
    match wanted {
        None => (total > 0).then(|| (0, total - 1)),
        Some((start, end)) => {
            (start < total).then(|| (start, end.map_or(total - 1, |e| e.min(total - 1))))
        }
    }
}

fn unsatisfiable(total: u64) -> Response {
    (
        StatusCode::RANGE_NOT_SATISFIABLE,
        [(header::CONTENT_RANGE, format!("bytes */{total}"))],
    )
        .into_response()
}

fn ranged_response(
    wanted: Option<(u64, Option<u64>)>,
    total: u64,
    content_type: &str,
    body: impl FnOnce(u64, u64) -> super::BoxedBody,
    observe: &mut Observation,
) -> std::result::Result<(Response, super::BoxedBody), Response> {
    let Some((start, end)) = resolve_range(wanted, total) else {
        return Err(unsatisfiable(total));
    };
    let mut out = Response::builder()
        .status(if wanted.is_some() { 206 } else { 200 })
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, (end - start + 1).to_string());
    if wanted.is_some() {
        out = out.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    (observe.start, observe.end) = (start, Some(end));
    Ok((out.body(Body::empty()).unwrap(), body(start, end)))
}

/// What a request opened: whose it is, its answer and body (or an answer without one), and what
/// Server-Timing tells.
struct Opened {
    principal: Principal,
    parts: std::result::Result<(Response, super::BoxedBody), Response>,
    timing: String,
}

/// The answer of a request and the line about it: within [`ANSWER`], so that one that takes too
/// long says so itself.
async fn answer(
    s: &App,
    mut observe: Observation,
    open: impl AsyncFnOnce(&mut Observation) -> Result<Opened>,
) -> Response {
    let opened = match tokio::time::timeout(ANSWER, open(&mut observe)).await {
        Ok(Ok(opened)) => opened,
        Ok(Err(error)) => return observe.refuse(error),
        Err(_) => {
            let error = refused(Cause::TimedOut, None, &mut observe);
            return observe.refuse(error);
        }
    };
    let timing = format!("{}id;desc=\"{}\"", opened.timing, observe.pid);
    let mut response = match opened.parts {
        Ok((mut head, body)) => {
            observe.answered(&mut head);
            let body = guarded(body, s.clone(), opened.principal, None, observe);
            Response::from_parts(head.into_parts().0, Body::from_stream(body))
        }
        Err(mut response) => {
            observe.answered(&mut response);
            response
        }
    };
    if let Ok(value) = timing.parse() {
        response.headers_mut().insert("server-timing", value);
    }
    response
}

fn buffered(
    song: &Arc<Song>,
    headers: &HeaderMap,
    observe: &mut Observation,
) -> std::result::Result<(Response, super::BoxedBody), Response> {
    let reading = song.clone();
    ranged_response(
        parse_range(headers),
        song.total(),
        song.content_type(),
        move |start, end| Box::pin(reading.read(start, end)),
        observe,
    )
}

/// A location that answers and what it holds. A YouTube location kept from before can go stale:
/// another one is asked for once.
async fn opened(
    s: &App,
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    renewal: Option<Renewal>,
) -> std::result::Result<(Origin, Probe), RelayError> {
    let video = renewal.as_ref().map(|r| r.video.as_str());
    let mut found = probe(s, url, headers, video).await;
    if let (Some(renewal), Err(RelayError::Status(_))) = (&renewal, &found) {
        s.streams.forget(&renewal.video);
        if let Ok(next) = location(
            s,
            renewal.account,
            &renewal.video,
            renewal.priority,
            &renewal.id,
        )
        .await
            && let Ok((url, headers)) = safe_stream(s, &next.url, &next.headers)
        {
            found = probe(s, url, headers, video).await;
        }
        if let Err(RelayError::Status(_)) = &found {
            s.streams.forget(&renewal.video);
        }
    }
    let (url, headers, info) = found?;
    Ok((Origin::new(url, headers, info.total, renewal), info))
}

/// The shared, range-aware transport (0.X `proxy_audio`). `copy`: the account's key under which
/// the whole song may be kept, and whether on disk.
async fn proxy_audio(
    s: &App,
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    request: &HeaderMap,
    renewal: Option<Renewal>,
    copy: Option<(Key, bool)>,
    observe: &mut Observation,
) -> Result<std::result::Result<(Response, super::BoxedBody), Response>> {
    let youtube = renewal.is_some();
    let failed = |why: RelayError, observe: &mut Observation| {
        eprintln!(
            "WARNING: requiem.preview id={} media={}: upstream {why:?}",
            observe.pid, observe.media
        );
        let cause = why.cause(youtube);
        let limited = youtube && cause == Cause::Limited;
        if limited {
            s.streams.limited();
        }
        let wait = s.streams.pause_left().filter(|_| limited);
        refused(cause, wait, observe)
    };
    let (origin, info) = match opened(s, url, headers, renewal).await {
        Ok(found) => found,
        Err(why) => return Err(failed(why, observe)),
    };
    let Some(total) = info.total else {
        // A source without ranges: one plain request, relayed as it comes.
        observe.source = "relay-plain";
        let (url, headers) = origin.place();
        let response = s
            .clients
            .media_get(url, &headers, None)
            .await
            .map_err(|why| failed(why.into(), observe))?;
        if !response.status().is_success() {
            let why = RelayError::Status(response.status().as_u16());
            return Err(failed(why, observe));
        }
        let body = super::relay_any(response);
        let head = Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, info.content_type)
            .body(Body::empty())
            .unwrap();
        return Ok(Ok((head, body)));
    };
    if let Some((key, disk)) = copy {
        let source = Fill {
            clients: s.clients.clone(),
            origin: origin.clone(),
            total,
            content_type: info.content_type.clone(),
        };
        if let Some(song) = s.audio.copies.start(key, disk, source).await {
            observe.source = if song.on_disk() {
                "disk-fill"
            } else {
                "buffer-fill"
            };
            return Ok(buffered(&song, request, observe));
        }
    }
    observe.source = "relay";
    let clients = s.clients.clone();
    Ok(ranged_response(
        parse_range(request),
        total,
        &info.content_type,
        move |start, end| {
            Box::pin(
                relay_ranged(clients, origin, start, end)
                    .map(|item| item.map_err(|e| std::io::Error::other(format!("{e:?}")))),
            )
        },
        observe,
    ))
}

#[derive(Deserialize)]
struct Purpose {
    #[serde(default = "stream_purpose")]
    purpose: String,
}
fn stream_purpose() -> String {
    "stream".into()
}
impl Purpose {
    fn capability(&self) -> Result<&'static str> {
        match self.purpose.as_str() {
            "stream" => Ok("stream"),
            "offline" => Ok("offline"),
            _ => Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                ErrorCode::InvalidCommand,
            )),
        }
    }
}

fn purpose(
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
) -> Result<&'static str> {
    query
        .map_err(|_| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand))?
        .capability()
}

/// The location of a YouTube song, or why not. Only an extraction really made writes its warning,
/// with the id of the request that asked for it.
async fn location(
    s: &App,
    account: i64,
    video: &str,
    priority: Priority,
    id: &str,
) -> std::result::Result<Arc<Resolved>, Refusal> {
    s.streams
        .resolve(&s.helper, account, priority, video)
        .await
        .inspect_err(|refusal| {
            if refusal.from == Answered::Extraction {
                eprintln!(
                    "WARNING: requiem.preview id={id} media={}: extraction failed cause={} ({})",
                    media_tag(video),
                    refusal.failure.cause().name(),
                    refusal.failure.words(),
                );
            }
        })
}

/// What the log line says of a refusal.
fn note(refusal: &Refusal, observe: &mut Observation) -> ApiError {
    observe.cache = match refusal.from {
        Answered::Extraction => "miss",
        Answered::Shared => "shared",
        Answered::Remembered => "gone",
        Answered::Paused => "paused",
    };
    refused(refusal.failure.cause(), refusal.wait, observe)
}

fn renewal(
    s: &App,
    principal: &Principal,
    video: &str,
    priority: Priority,
    id: &str,
) -> Option<Renewal> {
    Some(Renewal {
        server: Arc::downgrade(s),
        account: principal.id,
        video: video.to_owned(),
        priority,
        left: Arc::new(AtomicUsize::new(RENEWALS)),
        id: id.to_owned(),
    })
}

/// The account's key for a YouTube song, and whether it may be kept on disk now.
fn youtube_copy(s: &App, principal: &Principal, video: &str) -> (Key, bool) {
    let disk = s.library.catalogue.allowed("youtube", video, "cache");
    (Key::new(&principal.uid, "youtube", video, ""), disk.is_ok())
}

/// Names a hit in the log line and in Server-Timing.
fn hit(song: &Song, observe: &mut Observation) -> &'static str {
    let (source, name) = if song.on_disk() {
        ("disk-hit", "disk")
    } else {
        ("buffer-hit", "buffer")
    };
    (observe.source, observe.cache) = (source, "copy");
    name
}

async fn preview(
    State(s): State<App>,
    headers: HeaderMap,
    Path(video): Path<String>,
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let observe = Observation::new(&s, "external", media_tag(&video), &headers);
    answer(&s, observe, async |observe| {
        open_preview(&s, &headers, &video, query, observe).await
    })
    .await
}

async fn open_preview(
    s: &App,
    headers: &HeaderMap,
    video: &str,
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
    observe: &mut Observation,
) -> Result<Opened> {
    let principal = session::media(s, headers).await?;
    let capability = purpose(query)?;
    video_id(video)?;
    s.library.catalogue.allowed("youtube", video, capability)?;
    let started = Instant::now();
    let (key, disk) = youtube_copy(s, &principal, video);
    if let Some(song) = s.audio.copies.get(&key, disk) {
        // This account already has it here: a seek or replay needs no provider at all.
        let side = hit(&song, observe);
        return Ok(Opened {
            principal,
            parts: buffered(&song, headers, observe),
            timing: format!("resolve;dur=0, probe;dur=0, {side};desc=\"hit\", "),
        });
    }
    let cached = s.streams.cached_now(video);
    let found = location(s, principal.id, video, Priority::Playback, &observe.pid)
        .await
        .map_err(|refusal| note(&refusal, observe))?;
    observe.cache = if cached { "location" } else { "miss" };
    let (url, kept) = safe_stream(s, &found.url, &found.headers)
        .inspect_err(|_| observe.cause = Cause::Unknown.name())?;
    let resolved = Instant::now();
    s.library.catalogue.allowed("youtube", video, capability)?;
    let renewal = renewal(s, &principal, video, Priority::Playback, &observe.pid);
    let copy = Some((key, disk));
    let parts = proxy_audio(s, url, kept, headers, renewal, copy, observe).await?;
    Ok(Opened {
        principal,
        parts,
        timing: format!(
            "resolve;dur={:.1}, probe;dur={:.1}, url_cache;desc=\"{}\", ",
            (resolved - started).as_secs_f64() * 1000.0,
            resolved.elapsed().as_secs_f64() * 1000.0,
            if cached { "hit" } else { "miss" },
        ),
    })
}

/// Who is preparing what, and when each person last asked.
#[derive(Default)]
pub(crate) struct Preparing {
    running: Mutex<HashMap<i64, tokio::task::AbortHandle>>,
    asked: Mutex<HashMap<i64, Vec<Instant>>>,
}

/// Gets the next song ready so pressing play does not wait: its location is resolved and the
/// song fetched into this account's copy. Not a listen. Bounded per person
/// (one at a time, twelve a minute) and in all (sixteen); a refusal is not an error for playback.
async fn prepare(
    State(s): State<App>,
    headers: HeaderMap,
    Path(video): Path<String>,
) -> Result<Response> {
    let principal = session::current(&s, &headers).await?;
    video_id(&video)?;
    s.library.catalogue.allowed("youtube", &video, "stream")?;
    let state = |state: &str| (StatusCode::ACCEPTED, Json(json!({"state": state}))).into_response();
    let (key, disk) = youtube_copy(&s, &principal, &video);
    if let Some(song) = s.audio.copies.find(&key, disk) {
        return Ok(state(if song.complete() {
            "ready"
        } else {
            "preparing"
        }));
    }
    // Nothing to get ready: it is known that it cannot be had, or the provider is left alone.
    if s.streams.gone(&video) {
        return Ok(state("unavailable"));
    }
    if !s.streams.cached_now(&video) && s.streams.pause_left().is_some() {
        return Ok(state("skipped"));
    }
    let owner = principal.id;
    {
        let now = Instant::now();
        let mut asked = s.audio.preparing.asked.lock().unwrap();
        let recent: Vec<Instant> = asked
            .get(&owner)
            .into_iter()
            .flatten()
            .copied()
            .filter(|t| now - *t < Duration::from_secs(60))
            .collect();
        let mut running = s.audio.preparing.running.lock().unwrap();
        running.retain(|_, task| !task.is_finished());
        if running.contains_key(&owner)
            || recent.len() >= PREPARES_PER_MINUTE
            || running.len() >= PREPARING_AT_ONCE
        {
            asked.insert(owner, recent);
            return Ok(state("skipped"));
        }
        let mut recent = recent;
        recent.push(now);
        asked.insert(owner, recent);
        let mut observe = Observation::new(&s, "prepare", media_tag(&video), &headers);
        observe.end_as("stopped"); // Unless it gets to say something else.
        let work = tokio::spawn(prepare_work(s.clone(), principal, video, observe));
        running.insert(owner, work.abort_handle());
    }
    Ok(state("preparing"))
}

async fn still_allowed(s: &App, principal: &Principal, video: &str) -> bool {
    let p = principal.clone();
    let valid = match s.store.facts.read(move |c| p.valid(c, false)) {
        Ok(pending) => pending.await.unwrap_or(false),
        Err(_) => false,
    };
    valid
        && s.library
            .catalogue
            .allowed("youtube", video, "stream")
            .is_ok()
}

/// The outcome of a preparation without a song, with the words of the requests that play.
fn not_had(cause: Cause) -> &'static str {
    match cause {
        Cause::Unavailable => "unavailable",
        Cause::Limited => "provider-limited",
        Cause::TimedOut => "timeout",
        Cause::Busy => "busy",
        Cause::Temporary | Cause::Unknown => "provider-error",
    }
}

async fn prepare_work(s: App, principal: Principal, video: String, mut observe: Observation) {
    let (key, disk) = youtube_copy(&s, &principal, &video);
    let work = async {
        let account = principal.id;
        let found = match location(&s, account, &video, Priority::Prefetch, &observe.pid).await {
            Ok(found) => found,
            Err(refusal) => {
                note(&refusal, &mut observe);
                return not_had(refusal.failure.cause());
            }
        };
        let Ok((url, kept)) = safe_stream(&s, &found.url, &found.headers) else {
            observe.cause = Cause::Unknown.name();
            return not_had(Cause::Unknown);
        };
        if !still_allowed(&s, &principal, &video).await {
            return "denied";
        }
        let renewal = renewal(&s, &principal, &video, Priority::Prefetch, &observe.pid);
        let (origin, info) = match opened(&s, url, kept, renewal).await {
            Ok(found) => found,
            Err(why) => {
                let cause = why.cause(true);
                if cause == Cause::Limited {
                    s.streams.limited();
                }
                observe.cause = cause.name();
                return not_had(cause);
            }
        };
        // A sign-out or a permission change while resolving must not leave a new buffer.
        if !still_allowed(&s, &principal, &video).await {
            return "denied";
        }
        let Some(total) = info.total else {
            return "not-kept";
        };
        let source = Fill {
            clients: s.clients.clone(),
            origin,
            total,
            content_type: info.content_type,
        };
        let Some(song) = s.audio.copies.start(key.clone(), disk, source).await else {
            return "not-kept";
        };
        song.settled().await;
        if song.complete() {
            "ready"
        } else {
            "aborted:source"
        }
    };
    let outcome = tokio::time::timeout(PREPARE_TIMEOUT, work).await;
    if outcome.is_err() {
        // Given up: the download stops only when nobody listens. The song may already be
        // playing from this same fill, and abandoning its preparation must not cut it.
        s.audio.copies.give_up(&key);
    }
    observe.end_as(outcome.unwrap_or("timeout"));
}

async fn external(
    State(s): State<App>,
    headers: HeaderMap,
    Path(source): Path<String>,
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let observe = Observation::new(&s, "external", media_tag(&source), &headers);
    answer(&s, observe, async |observe| {
        open_external(&s, &headers, &source, query, observe).await
    })
    .await
}

async fn open_external(
    s: &App,
    headers: &HeaderMap,
    source: &str,
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
    observe: &mut Observation,
) -> Result<Opened> {
    let principal = session::media(s, headers).await?;
    let capability = purpose(query)?;
    let url = s.library.catalogue.audio_url(source, capability)?;
    let record = s
        .library
        .catalogue
        .allowed("authorized_http", source, capability)?;
    // Only a source the administrator marked `cache` is kept, as in 0.X.
    let key = Key::new(&principal.uid, "authorized_http", source, url.as_str());
    let copy = if record["cache"] == json!(true) {
        Some((key, true))
    } else {
        s.audio.copies.withdraw(&key);
        None
    };
    let timing = String::new();
    if let Some((key, disk)) = &copy
        && let Some(song) = s.audio.copies.get(key, *disk)
    {
        hit(&song, observe);
        return Ok(Opened {
            principal,
            parts: buffered(&song, headers, observe),
            timing,
        });
    }
    let parts = proxy_audio(s, url, Vec::new(), headers, None, copy, observe).await?;
    Ok(Opened {
        principal,
        parts,
        timing,
    })
}
