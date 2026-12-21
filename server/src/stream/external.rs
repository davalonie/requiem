//! External audio (#83): `GET /api/preview/{video_id}`, `POST /api/preview/{video_id}/prepare`
//! and `GET /api/external/{source_id}` (0.X `routes/tracks.py`, `services/preview_stream.py`
//! and `services/stream_buffer.py`).
//!
//! - The location of a YouTube song comes from the helper (#81) and is kept by Rust, so a song
//!   keeps playing after Python stops. Only an `https` location on the provider's media servers
//!   is used, with no cookies or credentials, and at most three of the provider's own redirects.
//! - The provider throttles one unranged request to about real time, so audio is always fetched
//!   in ranges of 2 MiB.
//! - A whole song is fetched once into memory private to the account (160 MiB in all, 32 MiB a
//!   song, six songs a person, twenty minutes unused): later ranges, seeks and replays need no
//!   provider at all. Nothing is written to disk.

use super::guard::{Observation, guarded, media_tag, playback_id};
use super::{Result, status};
use crate::helper::Priority;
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
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

type App = Arc<Server>;

const CHUNK: u64 = 2 * 1024 * 1024;
const READ: usize = 64 * 1024;
const IDLE: Duration = Duration::from_secs(20 * 60);
const PER_USER: usize = 6;
/// A failed provider range is asked for again from the first missing byte, a bounded number of
/// times, before the song is given up; a refused location (4xx) is not retried.
const FILL_ATTEMPTS: usize = 3;
const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(500), Duration::from_millis(1500)];
const PREPARE_TIMEOUT: Duration = Duration::from_secs(90);
const PREPARES_PER_MINUTE: usize = 12;
const PREPARING_AT_ONCE: usize = 16;
const REDIRECTS: usize = 3;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/preview/{video_id}", get(preview))
        .route("/api/preview/{video_id}/prepare", post(prepare))
        .route("/api/external/{source_id}", get(external))
}

fn fetch_failed() -> ApiError {
    status(
        StatusCode::BAD_GATEWAY,
        ErrorCode::SourceUnavailable,
        "couldn't fetch preview",
    )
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
enum RelayError {
    /// The provider answered this status.
    Status(u16),
    /// No answer, or it broke off.
    Transport,
    /// It answered other bytes than asked.
    Protocol,
}

impl RelayError {
    /// Worth asking again: the connection dropped, or the provider was busy.
    fn retryable(&self) -> bool {
        match self {
            Self::Status(code) => *code >= 500 || *code == 429,
            Self::Transport => true,
            Self::Protocol => false,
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

struct Ranged {
    clients: crate::http::Clients,
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    pos: u64,
    end: u64,
    /// The open answer, the bytes still expected from it, and bytes to skip first (a provider
    /// that ignored the range sends the whole file).
    open: Option<(reqwest::Response, u64, u64)>,
    done: bool,
}

/// Bytes `start..=end` of `url`, fetched in ranges of 2 MiB.
fn relay_ranged(
    clients: crate::http::Clients,
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    start: u64,
    end: u64,
) -> impl Stream<Item = std::result::Result<Bytes, RelayError>> + Send + Unpin + 'static {
    let state = Ranged {
        clients,
        url,
        headers,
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
                let response = match st
                    .clients
                    .media_get(st.url.clone(), &st.headers, Some(&range))
                    .await
                {
                    Ok(r) => r,
                    Err(_) => {
                        st.done = true;
                        return Some((Err(RelayError::Transport), st));
                    }
                };
                let code = response.status().as_u16();
                if !response.status().is_success() {
                    st.done = true;
                    return Some((Err(RelayError::Status(code)), st));
                }
                if code == 206 {
                    match content_range(&response) {
                        Some((a, b, total)) if a == st.pos && b == stop && total > stop => {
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
            .await
            .map_err(|_| RelayError::Transport)?;
        let code = response.status().as_u16();
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let (Some(video), Some(location), true) =
                (video, location, matches!(code, 301 | 302 | 303 | 307 | 308))
            else {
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

/// A whole song in memory, filled once from the provider.
pub(crate) struct Song {
    total: u64,
    content_type: String,
    data: Mutex<Vec<u8>>,
    /// Bytes arrived, and whether the fill failed.
    progress: watch::Sender<(u64, bool)>,
    touched: Mutex<Instant>,
    readers: AtomicUsize,
    fill: Mutex<Option<tokio::task::AbortHandle>>,
}

impl Song {
    fn complete(&self) -> bool {
        self.progress.borrow().0 >= self.total
    }
    fn failed(&self) -> bool {
        self.progress.borrow().1
    }
    fn touch(&self) {
        *self.touched.lock().unwrap() = Instant::now();
    }
    fn idle(&self) -> Duration {
        self.touched.lock().unwrap().elapsed()
    }

    /// Bytes `start..=end`, each block as soon as it has arrived.
    fn read(
        self: &Arc<Self>,
        start: u64,
        end: u64,
    ) -> impl Stream<Item = std::io::Result<Bytes>> + Send + Unpin + 'static {
        struct Reading(Arc<Song>);
        impl Drop for Reading {
            fn drop(&mut self) {
                self.0.readers.fetch_sub(1, Ordering::SeqCst);
                self.0.touch();
            }
        }
        self.readers.fetch_add(1, Ordering::SeqCst);
        let reading = Reading(self.clone());
        let progress = self.progress.subscribe();
        Box::pin(futures_util::stream::unfold(
            (reading, progress, start),
            move |(reading, mut progress, position)| async move {
                if position > end {
                    return None;
                }
                let song = reading.0.clone();
                song.touch();
                let arrived = progress
                    .wait_for(|(len, failed)| *len > position || *failed)
                    .await
                    .map(|p| p.0)
                    .unwrap_or(0);
                if arrived <= position {
                    return Some((
                        Err(std::io::Error::other("buffered audio source failed")),
                        (reading, progress, end + 1),
                    ));
                }
                let stop = (end + 1).min(arrived).min(position + READ as u64);
                let block = Bytes::copy_from_slice(
                    &song.data.lock().unwrap()[position as usize..stop as usize],
                );
                Some((Ok(block), (reading, progress, stop)))
            },
        ))
    }
}

/// Where a whole song is fetched from.
struct Fill {
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    total: u64,
    content_type: String,
}

/// Every account's songs in memory.
pub(crate) struct Buffers {
    songs: Mutex<HashMap<(i64, String), Arc<Song>>>,
    total: u64,
    single: u64,
}

impl Buffers {
    /// MUSIC_STREAM_BUFFER_MAX_BYTES (0.X), 160 MiB by default; 0 turns the buffer off.
    pub(crate) fn from_env() -> Self {
        let total = std::env::var("MUSIC_STREAM_BUFFER_MAX_BYTES")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .map_or(160 * 1024 * 1024, |v| v.max(0) as u64);
        Self {
            songs: Mutex::default(),
            total,
            single: total.min(32 * 1024 * 1024),
        }
    }

    fn drop_key(songs: &mut HashMap<(i64, String), Arc<Song>>, key: &(i64, String)) {
        if let Some(song) = songs.remove(key)
            && let Some(fill) = song.fill.lock().unwrap().take()
        {
            fill.abort();
        }
    }

    /// A song this account has in memory, unless it failed or sat unused too long: a failed
    /// fetch is fetched again, never served half-way.
    fn get(&self, owner: i64, id: &str) -> Option<Arc<Song>> {
        let mut songs = self.songs.lock().unwrap();
        let key = (owner, id.to_owned());
        let song = songs.get(&key)?.clone();
        if song.failed() || song.idle() > IDLE {
            Self::drop_key(&mut songs, &key);
            return None;
        }
        song.touch();
        Some(song)
    }

    /// Room for `size` more bytes; a song someone is listening to is never evicted.
    fn make_room(
        songs: &mut HashMap<(i64, String), Arc<Song>>,
        owner: i64,
        size: u64,
        total: u64,
    ) -> bool {
        let stale: Vec<_> = songs
            .iter()
            .filter(|(_, s)| {
                s.readers.load(Ordering::SeqCst) == 0
                    && (s.idle() > IDLE || (s.failed() && s.progress.borrow().0 == 0))
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale {
            Self::drop_key(songs, &key);
        }
        let mut oldest: Vec<_> = songs
            .iter()
            .filter(|(_, s)| s.readers.load(Ordering::SeqCst) == 0)
            .map(|(k, s)| (s.idle(), k.clone()))
            .collect();
        oldest.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let mine: Vec<_> = oldest
            .iter()
            .filter(|(_, k)| k.0 == owner)
            .map(|(_, k)| k.clone())
            .collect();
        for key in mine.iter().take((mine.len() + 1).saturating_sub(PER_USER)) {
            Self::drop_key(songs, key);
        }
        let used = |songs: &HashMap<_, Arc<Song>>| songs.values().map(|s| s.total).sum::<u64>();
        for (_, key) in oldest {
            if used(songs) + size <= total {
                break;
            }
            Self::drop_key(songs, &key);
        }
        used(songs) + size <= total
    }

    /// Starts fetching the whole song for this account; None when it does not fit.
    fn start(
        &self,
        clients: &crate::http::Clients,
        owner: i64,
        id: &str,
        source: Fill,
    ) -> Option<Arc<Song>> {
        if let Some(song) = self.get(owner, id) {
            return Some(song);
        }
        let Fill {
            url,
            headers,
            total,
            content_type,
        } = source;
        let mut songs = self.songs.lock().unwrap();
        if total == 0
            || total > self.single
            || !Self::make_room(&mut songs, owner, total, self.total)
        {
            return None;
        }
        let song = Arc::new(Song {
            total,
            content_type,
            data: Mutex::new(Vec::with_capacity(total as usize)),
            progress: watch::channel((0, false)).0,
            touched: Mutex::new(Instant::now()),
            readers: AtomicUsize::new(0),
            fill: Mutex::new(None),
        });
        let (filling, clients) = (song.clone(), clients.clone());
        let task = tokio::spawn(async move {
            for attempt in 0..FILL_ATTEMPTS {
                let from = filling.progress.borrow().0;
                let mut relay = relay_ranged(
                    clients.clone(),
                    url.clone(),
                    headers.clone(),
                    from,
                    total - 1,
                );
                let mut failure = None;
                while let Some(block) = relay.next().await {
                    match block {
                        Ok(block) => {
                            let len = {
                                let mut data = filling.data.lock().unwrap();
                                data.extend_from_slice(&block);
                                data.len() as u64
                            };
                            filling.progress.send_modify(|p| p.0 = len);
                        }
                        Err(e) => {
                            failure = Some(e);
                            break;
                        }
                    }
                }
                match failure {
                    None => break,
                    Some(e) if e.retryable() && attempt + 1 < FILL_ATTEMPTS => {
                        tokio::time::sleep(RETRY_DELAYS[attempt.min(RETRY_DELAYS.len() - 1)]).await;
                    }
                    Some(_) => break,
                }
            }
            if !filling.complete() {
                filling.progress.send_modify(|p| p.1 = true);
            }
        });
        *song.fill.lock().unwrap() = Some(task.abort_handle());
        songs.insert((owner, id.to_owned()), song.clone());
        Some(song)
    }

    /// Buffered audio does not outlive the session.
    pub(crate) fn forget(&self, owner: i64) {
        let mut songs = self.songs.lock().unwrap();
        let keys: Vec<_> = songs.keys().filter(|k| k.0 == owner).cloned().collect();
        for key in keys {
            Self::drop_key(&mut songs, &key);
        }
    }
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

fn finish(
    s: &App,
    principal: Principal,
    parts: std::result::Result<(Response, super::BoxedBody), Response>,
    observe: Observation,
    timing: String,
) -> Response {
    let mut response = match parts {
        Ok((head, body)) => {
            let (parts, _) = head.into_parts();
            let body = guarded(body, s.clone(), principal, None, observe);
            Response::from_parts(parts, Body::from_stream(body))
        }
        Err(response) => response,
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
    let song = song.clone();
    ranged_response(
        parse_range(headers),
        song.total,
        &song.content_type.clone(),
        move |start, end| Box::pin(song.read(start, end)),
        observe,
    )
}

/// The shared, range-aware transport (0.X `proxy_audio`). `buffer`: the account and key under
/// which the whole song may be kept in memory.
async fn proxy_audio(
    s: &App,
    url: reqwest::Url,
    headers: Vec<(String, String)>,
    request: &HeaderMap,
    video: Option<&str>,
    buffer: Option<(i64, String)>,
    observe: &mut Observation,
) -> Result<std::result::Result<(Response, super::BoxedBody), Response>> {
    let (url, headers, info) = match probe(s, url, headers, video).await {
        Ok(found) => found,
        Err(why) => {
            if let (Some(video), RelayError::Status(_)) = (video, &why) {
                // A kept location can go stale (403): the next attempt resolves again.
                s.streams.forget(video);
            }
            eprintln!(
                "WARNING: requiem.preview {}: upstream {why:?}",
                observe.media
            );
            return Err(fetch_failed());
        }
    };
    let Some(total) = info.total else {
        // A source without ranges: one plain request, relayed as it comes.
        observe.source = "relay-plain";
        let response = s
            .clients
            .media_get(url, &headers, None)
            .await
            .map_err(|_| fetch_failed())?;
        if !response.status().is_success() {
            return Err(fetch_failed());
        }
        let body = super::relay_any(response);
        let head = Response::builder()
            .status(200)
            .header(header::CONTENT_TYPE, info.content_type)
            .body(Body::empty())
            .unwrap();
        return Ok(Ok((head, body)));
    };
    if let Some((owner, key)) = buffer
        && let Some(song) = s.audio.buffers.start(
            &s.clients,
            owner,
            &key,
            Fill {
                url: url.clone(),
                headers: headers.clone(),
                total,
                content_type: info.content_type.clone(),
            },
        )
    {
        observe.source = "buffer-fill";
        return Ok(buffered(&song, request, observe));
    }
    observe.source = "relay";
    let clients = s.clients.clone();
    Ok(ranged_response(
        parse_range(request),
        total,
        &info.content_type,
        move |start, end| {
            Box::pin(
                relay_ranged(clients, url, headers, start, end)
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

/// The location of a YouTube song, checked; 429 when too many wait to be resolved.
async fn location(
    s: &App,
    account: i64,
    video: &str,
    priority: Priority,
) -> Result<(reqwest::Url, Vec<(String, String)>)> {
    let resolved = s
        .streams
        .resolve(&s.helper, account, priority, video)
        .await
        .map_err(|failure| match failure {
            crate::helper::Failure::Busy => status(
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::SourceUnavailable,
                "audio resolution queue full",
            ),
            other => {
                eprintln!(
                    "WARNING: requiem.preview {}: extraction failed ({other:?})",
                    media_tag(video)
                );
                fetch_failed()
            }
        })?;
    safe_stream(s, &resolved.url, &resolved.headers)
}

async fn preview(
    State(s): State<App>,
    headers: HeaderMap,
    Path(video): Path<String>,
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
) -> Result<Response> {
    let principal = session::current(&s, &headers).await?;
    let capability = purpose(query)?;
    video_id(&video)?;
    s.library.catalogue.allowed("youtube", &video, capability)?;
    let started = Instant::now();
    let pid = playback_id();
    let mut observe = Observation::new(&pid, "external", media_tag(&video), "buffer-hit");
    if let Some(song) = s.audio.buffers.get(principal.id, &video) {
        // Already in this account's memory: a seek or replay needs no provider at all.
        let parts = buffered(&song, &headers, &mut observe);
        let timing = format!("resolve;dur=0, probe;dur=0, buffer;desc=\"hit\", id;desc=\"{pid}\"");
        return Ok(finish(&s, principal, parts, observe, timing));
    }
    let cached = s.streams.cached_now(&video);
    let (url, kept) = location(&s, principal.id, &video, Priority::Playback).await?;
    let resolved = Instant::now();
    s.library.catalogue.allowed("youtube", &video, capability)?;
    let parts = proxy_audio(
        &s,
        url,
        kept,
        &headers,
        Some(&video),
        Some((principal.id, video.clone())),
        &mut observe,
    )
    .await?;
    let timing = format!(
        "resolve;dur={:.1}, probe;dur={:.1}, url_cache;desc=\"{}\", id;desc=\"{pid}\"",
        (resolved - started).as_secs_f64() * 1000.0,
        resolved.elapsed().as_secs_f64() * 1000.0,
        if cached { "hit" } else { "miss" },
    );
    Ok(finish(&s, principal, parts, observe, timing))
}

/// Who is preparing what, and when each person last asked.
#[derive(Default)]
pub(crate) struct Preparing {
    running: Mutex<HashMap<i64, tokio::task::AbortHandle>>,
    asked: Mutex<HashMap<i64, Vec<Instant>>>,
}

/// Gets the next song ready so pressing play does not wait: its location is resolved and the
/// song fetched into this account's memory. Not a listen, nothing on disk. Bounded per person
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
    if let Some(song) = s.audio.buffers.get(principal.id, &video) {
        return Ok(state(if song.complete() {
            "ready"
        } else {
            "preparing"
        }));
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
        let work = tokio::spawn(prepare_work(s.clone(), principal, video));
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

async fn prepare_work(s: App, principal: Principal, video: String) {
    let work = async {
        let (url, kept) = location(&s, principal.id, &video, Priority::Prefetch)
            .await
            .ok()?;
        if !still_allowed(&s, &principal, &video).await {
            return None;
        }
        let (url, kept, info) = probe(&s, url, kept, Some(&video)).await.ok()?;
        // A sign-out or a permission change while resolving must not leave a new buffer.
        if !still_allowed(&s, &principal, &video).await {
            return None;
        }
        let fill = Fill {
            url,
            headers: kept,
            total: info.total?,
            content_type: info.content_type,
        };
        let song = s
            .audio
            .buffers
            .start(&s.clients, principal.id, &video, fill)?;
        let mut progress = song.progress.subscribe();
        let _ = progress
            .wait_for(|(len, failed)| *len >= song.total || *failed)
            .await;
        Some(song)
    };
    if tokio::time::timeout(PREPARE_TIMEOUT, work).await.is_err() {
        // Given up: the download stops only when nobody listens. The song may already be
        // playing from this same fill, and abandoning its preparation must not cut it.
        if let Some(song) = s.audio.buffers.get(principal.id, &video)
            && song.readers.load(Ordering::SeqCst) == 0
            && !song.complete()
        {
            s.audio.buffers.forget_one(principal.id, &video);
        }
    }
}

impl Buffers {
    #[cfg(test)]
    pub(crate) fn get_for_tests(&self, owner: i64, id: &str) -> bool {
        self.get(owner, id).is_some()
    }

    fn forget_one(&self, owner: i64, id: &str) {
        let mut songs = self.songs.lock().unwrap();
        Self::drop_key(&mut songs, &(owner, id.to_owned()));
    }
}

async fn external(
    State(s): State<App>,
    headers: HeaderMap,
    Path(source): Path<String>,
    query: std::result::Result<Query<Purpose>, axum::extract::rejection::QueryRejection>,
) -> Result<Response> {
    let principal = session::current(&s, &headers).await?;
    let capability = purpose(query)?;
    let url = s.library.catalogue.audio_url(&source, capability)?;
    let record = s
        .library
        .catalogue
        .allowed("authorized_http", &source, capability)?;
    let pid = playback_id();
    let mut observe = Observation::new(&pid, "external", media_tag(&source), "relay");
    // A source the administrator marked cacheable is kept in this account's memory, like a
    // YouTube song (0.X kept it on disk; see server.md).
    let buffer = (record["cache"] == json!(true))
        .then(|| (principal.id, format!("authorized_http:{source}")));
    if let Some((owner, key)) = &buffer
        && let Some(song) = s.audio.buffers.get(*owner, key)
    {
        observe.source = "buffer-hit";
        let parts = buffered(&song, &headers, &mut observe);
        return Ok(finish(
            &s,
            principal,
            parts,
            observe,
            format!("id;desc=\"{pid}\""),
        ));
    }
    let parts = proxy_audio(&s, url, Vec::new(), &headers, None, buffer, &mut observe).await?;
    Ok(finish(
        &s,
        principal,
        parts,
        observe,
        format!("id;desc=\"{pid}\""),
    ))
}
