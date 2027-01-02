//! Audio (#83). `GET /api/stream/{track_id}`: a library song, with one byte range, the app's
//! variants and pacing, ended at once when the session or the permission goes.
//!
//! The answers, headers and Navidrome calls are compared with 0.X in tests/reference (`stream`).

pub(crate) mod cache;
mod external;
mod guard;
pub(crate) mod light;
pub(crate) mod low;
pub(crate) mod pacing;

use crate::access::Credential;
use crate::session;
use crate::{ApiError, Server, library};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};
use futures_util::{Stream, StreamExt};
use guard::{Observation, Remote, guarded, media_tag};
use pacing::{Plan, mp4_header_end};
use requiem_contract::ErrorCode;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

type App = Arc<Server>;
type Result<T> = std::result::Result<T, ApiError>;

/// How long a song may take to start being sent. Past it the request ends, with its line.
pub(crate) const ANSWER: Duration = Duration::from_secs(15);

/// Whether `path` is audio, which bounds its own time to start.
pub(crate) fn is_audio(path: &str) -> bool {
    ["/api/stream/", "/api/preview/", "/api/external/"]
        .iter()
        .any(|start| path.starts_with(start))
}

/// How long the access check before the first byte may take.
const ACCESS_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the look at a file's first bytes may take; past it the response is paced without it.
const HEADER_LOOK: Duration = Duration::from_secs(2);
const PASSTHROUGH: [HeaderName; 4] = [
    header::CONTENT_TYPE,
    header::CONTENT_LENGTH,
    header::ACCEPT_RANGES,
    header::CONTENT_RANGE,
];

/// How long a request waits for its data-saving copy (about 1.5 s for a 4-minute song); past it
/// the app plays another variant this time, and the copy, still being made, is ready next time.
const LOW_WAIT: Duration = Duration::from_secs(15);
/// How long the rebuilt header of a light copy may take.
const LIGHT_WAIT: Duration = Duration::from_secs(3);
const LIGHT_SUFFIXES: [&str; 3] = ["m4a", "mp4", "m4b"];

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/stream/{track_id}", get(library_stream))
        .route("/api/stream/preparar", axum::routing::post(prepare))
        .route(
            "/api/admin/audio-cache",
            get(cache_status).delete(cache_clear),
        )
        .merge(external::routes())
}

/// Audio state shared by every response: rebuilt light headers and data-saving copies.
pub(crate) struct Audio {
    pub(crate) light: light::LightCache,
    pub(crate) low: Arc<low::LowStore>,
    /// Each account's copies of external songs, in memory and on disk (#84).
    pub(crate) copies: Arc<cache::AudioCache>,
    pub(crate) preparing: external::Preparing,
}

impl Audio {
    pub(crate) fn new(low: low::LowConfig, copies: cache::CacheConfig) -> Self {
        Self {
            light: light::LightCache::new(48 * 1024 * 1024),
            low: low::LowStore::new(low),
            copies: cache::AudioCache::open(copies),
            preparing: external::Preparing::default(),
        }
    }
}

/// What the audio copies take and how much they serve. No song, address or person is named.
async fn cache_status(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    crate::access::admin::admin(&s, &headers).await?;
    let (copies, low) = (s.audio.copies.clone(), s.audio.low.clone());
    let answer = tokio::task::spawn_blocking(move || {
        let mut answer = copies.status();
        answer["saving"] = low.status();
        answer
    });
    Ok(Json(answer.await.map_err(|_| ApiError::busy())?))
}

/// Removes every copy nobody is listening to. The library and the phones' own copies stay.
async fn cache_clear(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    crate::access::admin::admin(&s, &headers).await?;
    let (copies, low) = (s.audio.copies.clone(), s.audio.low.clone());
    let answer = tokio::task::spawn_blocking(move || {
        let ((songs, bytes), (saving, more)) = (copies.clear(), low.clear());
        json!({"removed": songs + saving, "freedBytes": bytes + more})
    });
    Ok(Json(answer.await.map_err(|_| ApiError::busy())?))
}

fn status(code: StatusCode, error: ErrorCode, detail: &'static str) -> ApiError {
    ApiError::new(code, error).detail(detail)
}
fn unverifiable() -> ApiError {
    status(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::NetworkUnavailable,
        "cannot verify current track access",
    )
}
fn not_now() -> ApiError {
    status(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::SourceUnavailable,
        "this variant is not available now",
    )
}

/// One bounded single byte range, kept as sent for the library (0.X `single_range`).
pub(crate) fn single_range(headers: &HeaderMap) -> Result<Option<String>> {
    let Some(raw) = headers.get(header::RANGE) else {
        return Ok(None);
    };
    let unsatisfiable = |detail| {
        status(
            StatusCode::RANGE_NOT_SATISFIABLE,
            ErrorCode::InvalidCommand,
            detail,
        )
    };
    let text = raw
        .to_str()
        .map_err(|_| unsatisfiable("one valid byte range is required"))?;
    let (a, b) = text
        .strip_prefix("bytes=")
        .and_then(|r| r.split_once('-'))
        .filter(|(a, b)| {
            a.len() <= 19
                && b.len() <= 19
                && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
                && !(a.is_empty() && b.is_empty())
        })
        .ok_or_else(|| unsatisfiable("one valid byte range is required"))?;
    let number = |s: &str| -> Result<Option<u64>> {
        if s.is_empty() {
            return Ok(None);
        }
        let n: u128 = s.parse().unwrap();
        u64::try_from(n)
            .ok()
            .filter(|n| *n <= i64::MAX as u64)
            .map(Some)
            .ok_or_else(|| unsatisfiable("byte range exceeds limit"))
    };
    let (start, end) = (number(a)?, number(b)?);
    if matches!((start, end), (Some(s), Some(e)) if s > e) || (start.is_none() && end == Some(0)) {
        return Err(unsatisfiable("invalid byte range"));
    }
    Ok(Some(text.to_owned()))
}

/// The song as the library describes it to this account, or why not.
async fn current_track(s: &Server, grant: &Credential, track: &str) -> Result<Value> {
    let pairs = [("id", track)];
    let ask = library::subsonic_answer(s, grant, "getSong", &pairs);
    match tokio::time::timeout(ACCESS_TIMEOUT, ask).await {
        Ok(Ok(Ok(mut answer))) if answer["song"].is_object() => Ok(answer["song"].take()),
        Ok(Ok(_)) => Err(status(
            StatusCode::FORBIDDEN,
            ErrorCode::TrackUnavailable,
            "track access no longer permitted",
        )),
        _ => Err(unverifiable()),
    }
}

fn stream_query<'a>(grant: &'a Credential, track: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut query = vec![("id", track)];
    query.extend(grant.params());
    query
}

/// First and last byte of one validated range in a file of `total` bytes, and the status.
fn span(total: u64, requested: Option<&str>) -> Result<(u64, u64, u16)> {
    let not_satisfiable = || {
        status(
            StatusCode::RANGE_NOT_SATISFIABLE,
            ErrorCode::InvalidCommand,
            "range not satisfiable",
        )
    };
    let Some(range) = requested else {
        if total == 0 {
            return Err(not_satisfiable());
        }
        return Ok((0, total - 1, 200));
    };
    let (a, b) = range
        .trim_start_matches("bytes=")
        .split_once('-')
        .unwrap_or(("", ""));
    let (first, last) = if a.is_empty() {
        let n: u64 = b.parse().unwrap_or(0);
        (total.saturating_sub(n), total.saturating_sub(1))
    } else {
        let first: u64 = a.parse().unwrap_or(u64::MAX);
        let last = if b.is_empty() {
            total.saturating_sub(1)
        } else {
            b.parse::<u64>()
                .unwrap_or(u64::MAX)
                .min(total.saturating_sub(1))
        };
        (first, last)
    };
    if first >= total {
        return Err(not_satisfiable());
    }
    Ok((first, last, 206))
}

/// Exactly bytes `first..=last` of the original, or why not: `Ok(Err)` when the library does not
/// serve exact ranges of the file (then the song has no light copy), `Err` for a bad moment.
async fn read_exact(
    s: &Server,
    grant: &Credential,
    track: &str,
    first: u64,
    last: u64,
    size: u64,
) -> std::result::Result<std::result::Result<Vec<u8>, light::NotLightened>, ()> {
    let range = format!("bytes={first}-{last}");
    let (mut response, _slot) = s
        .clients
        .audio_open(&stream_query(grant, track), Some(&range))
        .await
        .map_err(|_| ())?;
    let code = response.status().as_u16();
    if !matches!(code, 200 | 206) {
        return Err(());
    }
    let expected = format!("bytes {first}-{last}/{size}");
    if code != 206
        || response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            != Some(expected.as_str())
    {
        return Ok(Err(light::NotLightened(
            "source does not serve exact ranges of the original file",
        )));
    }
    let want = (last - first + 1) as usize;
    let mut data = Vec::with_capacity(want);
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        data.extend_from_slice(&chunk);
        if data.len() > want {
            return Ok(Err(light::NotLightened("source sent more than asked")));
        }
    }
    if data.len() != want {
        return Err(());
    }
    Ok(Ok(data))
}

/// The rebuilt header for this song, or `None` when its light copy is the original. Fails when
/// it cannot tell this time: the original in its place would mix two files under the app's key
/// for the light copy.
async fn light_for(
    s: &Server,
    grant: &Credential,
    track: &str,
    song: &Value,
) -> Result<Option<light::Light>> {
    let suffix = song["suffix"].as_str().unwrap_or("").to_ascii_lowercase();
    let Some(size) = song["size"].as_u64().filter(|s| *s > 0) else {
        return Ok(None);
    };
    if !LIGHT_SUFFIXES.contains(&suffix.as_str()) {
        return Ok(None);
    }
    let key = (track.to_owned(), size);
    if let Some(found) = s.audio.light.get(&key) {
        return Ok(found);
    }
    let build = async {
        let head = match read_exact(s, grant, track, 0, 63.min(size - 1), size).await? {
            Ok(head) => head,
            Err(why) => return Ok(Err(why)),
        };
        let Some(end) = mp4_header_end(&head) else {
            return Ok(Err(light::NotLightened("no MP4 header before the audio")));
        };
        let header = match read_exact(s, grant, track, 0, end - 1, size).await? {
            Ok(header) => header,
            Err(why) => return Ok(Err(why)),
        };
        Ok(light::lighten(&header))
    };
    let built: std::result::Result<std::result::Result<light::Light, light::NotLightened>, ()> =
        tokio::time::timeout(LIGHT_WAIT, build)
            .await
            .unwrap_or(Err(()));
    let light = match built {
        Ok(Ok(light)) => Some(light),
        Ok(Err(why)) => {
            eprintln!(
                "INFO: requiem.light light {}: original ({})",
                media_tag(track),
                why.0
            );
            None
        }
        Err(()) => {
            eprintln!(
                "INFO: requiem.light light {}: not this time",
                media_tag(track)
            );
            return Err(unverifiable());
        }
    };
    s.audio.light.put(key, light.clone());
    Ok(light)
}

/// Writes the original song to a path, on its own connection: the copy is still made if the
/// request that asked for it goes away.
fn fetcher(s: &App, grant: &Credential, track: &str, size: u64) -> low::Fetch {
    let clients = s.clients.clone();
    let query: Vec<(String, String)> = stream_query(grant, track)
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    Box::new(move |dest| {
        Box::pin(async move {
            use tokio::io::AsyncWriteExt;
            let pairs: Vec<(&str, &str)> = query
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let (mut response, _slot) = clients
                .audio_open(&pairs, None)
                .await
                .map_err(|_| low::LowUnavailable("source unreachable"))?;
            if response.status().as_u16() != 200 {
                return Err(low::LowUnavailable("source refused the original"));
            }
            let mut out = tokio::fs::File::create(&dest)
                .await
                .map_err(|_| low::LowUnavailable("cache folder"))?;
            let mut written = 0u64;
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| low::LowUnavailable("source unreachable"))?
            {
                written += chunk.len() as u64;
                if written > size {
                    return Err(low::LowUnavailable("source sent more than the original"));
                }
                out.write_all(&chunk)
                    .await
                    .map_err(|_| low::LowUnavailable("cache folder"))?;
            }
            out.flush()
                .await
                .map_err(|_| low::LowUnavailable("cache folder"))?;
            if written != size {
                return Err(low::LowUnavailable("source sent part of the original"));
            }
            Ok(())
        })
    })
}

/// The song's data-saving copy on disk, made now if needed.
async fn low_copy(
    s: &App,
    grant: &Credential,
    track: &str,
    song: &Value,
) -> Result<std::path::PathBuf> {
    let size = song["size"].as_u64().unwrap_or(0);
    if let Some(path) = s.audio.low.ready(track, size) {
        return Ok(path);
    }
    let started = std::time::Instant::now();
    let made = tokio::time::timeout(
        LOW_WAIT,
        s.audio.low.get(track, size, fetcher(s, grant, track, size)),
    )
    .await;
    match made {
        Ok(Ok(path)) => {
            eprintln!(
                "INFO: requiem.light ahorro {}: made in {} ms",
                media_tag(track),
                started.elapsed().as_millis()
            );
            Ok(path)
        }
        Ok(Err(why)) => {
            eprintln!(
                "INFO: requiem.light low {}: not this time ({})",
                media_tag(track),
                why.0
            );
            Err(not_now())
        }
        Err(_) => {
            eprintln!(
                "INFO: requiem.light low {}: not this time (still being made)",
                media_tag(track)
            );
            Err(not_now())
        }
    }
}

/// Bytes `first..=last` of a file, in 64 KiB blocks. A file shorter than announced ends the body
/// with an error.
fn file_part(
    path: std::path::PathBuf,
    first: u64,
    last: u64,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + Unpin + 'static {
    Box::pin(futures_util::stream::unfold(
        (None::<tokio::fs::File>, path, first, last - first + 1),
        |(file, path, first, left)| async move {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            if left == 0 {
                return None;
            }
            let mut file = match file {
                Some(file) => file,
                None => {
                    let opened = async {
                        let mut f = tokio::fs::File::open(&path).await?;
                        f.seek(std::io::SeekFrom::Start(first)).await?;
                        Ok::<_, std::io::Error>(f)
                    };
                    match opened.await {
                        Ok(f) => f,
                        Err(e) => return Some((Err(e), (None, path, first, 0))),
                    }
                }
            };
            let mut buf = vec![0u8; left.min(65536) as usize];
            match file.read(&mut buf).await {
                Ok(0) => Some((
                    Err(std::io::Error::other("low copy shorter than announced")),
                    (None, path, first, 0),
                )),
                Ok(n) => {
                    buf.truncate(n);
                    Some((
                        Ok(Bytes::from(buf)),
                        (Some(file), path, first, left - n as u64),
                    ))
                }
                Err(e) => Some((Err(e), (None, path, first, 0))),
            }
        },
    ))
}

/// The library's body as it arrives, holding its connection slot to the end.
fn relay(
    response: reqwest::Response,
    slot: tokio::sync::OwnedSemaphorePermit,
    stop: tokio_util::sync::CancellationToken,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + Unpin + 'static {
    Box::pin(futures_util::stream::unfold(
        Some((response, slot, stop)),
        |state| async move {
            let (mut response, slot, stop) = state?;
            let next = tokio::select! {
                biased;
                ()=stop.cancelled()=>Err(std::io::Error::other("server stopping")),
                chunk=response.chunk()=>chunk.map_err(std::io::Error::other),
            };
            match next {
                Ok(Some(bytes)) => Some((Ok(bytes), Some((response, slot, stop)))),
                Ok(None) => None,
                Err(e) => Some((Err(e), None)),
            }
        },
    ))
}

/// Any answer's body as it arrives, for sources outside the library.
fn relay_any(response: reqwest::Response) -> BoxedBody {
    Box::pin(futures_util::stream::unfold(
        Some(response),
        |state| async move {
            let mut response = state?;
            match response.chunk().await {
                Ok(Some(bytes)) => Some((Ok(bytes), Some(response))),
                Ok(None) => None,
                Err(e) => Some((Err(std::io::Error::other(e)), None)),
            }
        },
    ))
}

/// The end of the MP4 header from a file's first 64 bytes, or None. Never fails the request,
/// and reads no more than those bytes even if the library ignores the range.
async fn header_end_of(s: &Server, grant: &Credential, track: &str) -> Option<u64> {
    let look = async {
        let (mut response, _slot) = s
            .clients
            .audio_open(&stream_query(grant, track), Some("bytes=0-63"))
            .await
            .ok()?;
        if !matches!(response.status().as_u16(), 200 | 206) {
            return None;
        }
        let mut head = Vec::new();
        while head.len() < 64 {
            match response.chunk().await.ok()? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => break,
            }
        }
        head.truncate(64);
        Some(head)
    };
    let head = tokio::time::timeout(HEADER_LOOK, look).await.ok()??;
    if head.is_empty() {
        None
    } else {
        mp4_header_end(&head)
    }
}

fn content_span(headers: &reqwest::header::HeaderMap) -> (u64, Option<u64>) {
    let text = |name| {
        headers
            .get(name)
            .and_then(|v: &reqwest::header::HeaderValue| v.to_str().ok())
    };
    if let Some(range) = text(reqwest::header::CONTENT_RANGE)
        .and_then(|r| r.strip_prefix("bytes "))
        .and_then(|r| r.split_once('/'))
        .and_then(|(span, _)| span.split_once('-'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
    {
        return (range.0, Some(range.1));
    }
    let end = text(reqwest::header::CONTENT_LENGTH)
        .and_then(|l| l.parse::<u64>().ok())
        .and_then(|l| l.checked_sub(1));
    (0, end)
}

/// What one response sends, decided before any header goes out.
enum Source {
    /// The library's answer, relayed as it is.
    Upstream(reqwest::Response, tokio::sync::OwnedSemaphorePermit),
    /// The light copy: part of its rebuilt header, then the original from the mapped range.
    Light {
        light: light::Light,
        head: Bytes,
        rest: Option<(reqwest::Response, tokio::sync::OwnedSemaphorePermit)>,
    },
    /// The data-saving copy on disk.
    Low(std::path::PathBuf),
}

type BoxedBody = std::pin::Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>;

#[derive(serde::Deserialize)]
struct Asked {
    #[serde(default)]
    variante: Option<String>,
}

async fn library_stream(
    State(s): State<App>,
    headers: HeaderMap,
    Path(track_id): Path<String>,
    axum::extract::Query(asked): axum::extract::Query<Asked>,
) -> Response {
    let whole = pacing::wants_whole_file(&headers);
    let kind = if whole { "download" } else { "library" };
    let mut observe = Observation::new(&s, kind, media_tag(&track_id), &headers);
    let open = open_library(&s, &headers, track_id, asked, whole, &mut observe);
    match tokio::time::timeout(ANSWER, open).await {
        Ok(Ok((mut head, body, principal, remote))) => {
            observe.answered(&mut head);
            let body = guarded(body, s.clone(), principal, Some(remote), observe);
            Response::from_parts(head.into_parts().0, Body::from_stream(body))
        }
        Ok(Err(error)) => observe.refuse(error),
        Err(_) => observe.refuse(ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            ErrorCode::NetworkUnavailable,
        )),
    }
}

/// The answer without its body, the body, whose it is and what the library goes on checking.
async fn open_library(
    s: &App,
    headers: &HeaderMap,
    track_id: String,
    asked: Asked,
    whole: bool,
    observe: &mut Observation,
) -> Result<(Response, BoxedBody, session::Principal, Remote)> {
    let (principal, grant) = session::media_grant(s, headers).await?;
    let requested = single_range(headers)?;
    let asked = if whole {
        "original"
    } else {
        pacing::variant(headers, asked.variante.as_deref())
    };
    let song = current_track(s, &grant, &track_id).await?;
    // Which bytes a variant is depends only on the song, never on this moment: a variant that
    // cannot be made this time is an error, never other bytes under its name. The 96 kbit/s AAC
    // copy of before ("baja") is retired.
    let size = song["size"].as_u64().unwrap_or(0);
    let mut light = None;
    let mut low = None;
    match asked {
        "baja" => return Err(not_now()),
        "ahorro" => {
            if !low::applicable(&song) {
                return Err(not_now());
            }
            low = Some(low_copy(s, &grant, &track_id, &song).await?);
        }
        "ligera" => light = light_for(s, &grant, &track_id, &song).await?,
        _ => {}
    }
    // (first, last, total, status) when Requiem builds the answer itself.
    let mut plan = None;
    let source = if let Some(path) = low {
        let total = std::fs::metadata(&path)
            .map(|m| m.len())
            .map_err(|_| not_now())?;
        let (first, last, code) = span(total, requested.as_deref())?;
        plan = Some((first, last, total, code));
        Source::Low(path)
    } else if let Some(light) = light {
        let total = light.size(size);
        let (first, last, code) = span(total, requested.as_deref())?;
        plan = Some((first, last, total, code));
        let head_len = light.header.len() as u64;
        let head = if first < head_len {
            light
                .header
                .slice(first as usize..(last.min(head_len - 1) + 1) as usize)
        } else {
            Bytes::new()
        };
        let mut rest = None;
        if last >= head_len {
            let (a, b) = (first.max(head_len) + light.cut(), last + light.cut());
            let range = format!("bytes={a}-{b}");
            let (upstream, slot) = s
                .clients
                .audio_open(&stream_query(&grant, &track_id), Some(&range))
                .await
                .map_err(|_| unverifiable())?;
            let expected = format!("bytes {a}-{b}/{size}");
            if upstream.status().as_u16() != 206
                || upstream
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    != Some(expected.as_str())
            {
                return Err(unverifiable());
            }
            rest = Some((upstream, slot));
        }
        Source::Light { light, head, rest }
    } else {
        let (upstream, slot) = s
            .clients
            .audio_open(&stream_query(&grant, &track_id), requested.as_deref())
            .await
            .map_err(|_| unverifiable())?;
        Source::Upstream(upstream, slot)
    };

    observe.source = "navidrome";
    let served = match &source {
        Source::Low(_) => "ahorro",
        Source::Light { .. } => "ligera",
        Source::Upstream(..) => "original",
    };
    let mut out;
    if let Some((first, last, total, code)) = plan {
        let content_type = match &source {
            Source::Low(_) => low::CONTENT_TYPE.to_owned(),
            _ => song["contentType"]
                .as_str()
                .filter(|t| !t.is_empty())
                .unwrap_or("audio/mp4")
                .to_owned(),
        };
        out = Response::builder()
            .status(code)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, (last - first + 1).to_string());
        if code == 206 {
            out = out.header(
                header::CONTENT_RANGE,
                format!("bytes {first}-{last}/{total}"),
            );
        }
        (observe.start, observe.end) = (first, Some(last));
    } else {
        let Source::Upstream(upstream, _) = &source else {
            unreachable!()
        };
        out = Response::builder().status(upstream.status().as_u16());
        for name in PASSTHROUGH {
            if let Some(value) = upstream.headers().get(name.as_str()) {
                out = out.header(name, value.as_bytes());
            }
        }
        (observe.start, observe.end) = content_span(upstream.headers());
    }
    let mut header_end = None;
    let body: BoxedBody = match source {
        Source::Upstream(upstream, slot) => Box::pin(relay(upstream, slot, s.clients.stopping())),
        Source::Low(path) => {
            header_end = low::file_header_end(&path);
            let (first, last, ..) = plan.unwrap();
            Box::pin(file_part(path, first, last))
        }
        Source::Light { light, head, rest } => {
            header_end = Some(light.header.len() as u64);
            let head = futures_util::stream::iter((!head.is_empty()).then_some(Ok(head)));
            match rest {
                Some((upstream, slot)) => {
                    Box::pin(head.chain(relay(upstream, slot, s.clients.stopping())))
                }
                None => Box::pin(head),
            }
        }
    };
    let body: BoxedBody = if whole {
        observe.detail = "variant=original".into();
        body
    } else {
        let hint = pacing::path_hint(headers);
        let preload = pacing::is_preload(headers);
        let bitrate = if served == "ahorro" {
            Some(low::LOW_KBPS)
        } else {
            song["bitRate"].as_u64()
        };
        let (fast, steady) = s.config.pacing.rates(hint, bitrate, preload);
        if served == "original" && observe.start > 0 && observe.start < s.config.pacing.start_max {
            // A song partly saved on the phone resumes from the middle of its header (a large
            // embedded cover): how much of it is still missing comes from the first bytes.
            header_end = header_end_of(s, &grant, &track_id).await;
        }
        let mut audio_rate = None;
        if pacing::on_mobile_data(headers) {
            let total = plan.map(|p| p.2).unwrap_or(size);
            let seconds = song["duration"].as_f64().unwrap_or(0.0);
            if total > 0 && seconds > 0.0 {
                audio_rate =
                    Some(total.saturating_sub(header_end.unwrap_or(0)).max(1) as f64 / seconds);
            }
        }
        out = out.header(
            "x-requiem-ritmo",
            format!("rapido={fast}; sostenido={steady}"),
        );
        observe.detail = format!(
            "variant={served} fast={fast} steady={steady} hint={}{}{}",
            hint.map(|h| h.to_string()).unwrap_or_else(|| "-".into()),
            if preload { " preload=1" } else { "" },
            if audio_rate.is_some() { " datos=1" } else { "" },
        );
        let plan = Plan {
            fast_kbps: fast,
            steady_kbps: steady,
            from_start: observe.start == 0,
            header_end,
            offset: observe.start,
            audio_bytes_per_s: audio_rate,
        };
        Box::pin(pacing::paced(body, &s.config.pacing, plan))
    };
    out = out
        .header("server-timing", format!("id;desc=\"{}\"", observe.pid))
        .header("x-requiem-variante", HeaderValue::from_static(served));
    let remote = Remote {
        grant,
        track: track_id,
    };
    let head = out.body(Body::empty()).map_err(|_| unverifiable())?;
    Ok((head, body, principal, remote))
}

/// 0.X `Prepare`: at most three songs.
#[derive(serde::Deserialize)]
struct Prepare {
    #[serde(default)]
    ids: Vec<String>,
}

/// The app saving data asks for the next songs of its queue: their copies are made now, behind
/// any song someone waits for, so skipping to them starts at once. Only songs this account can
/// play.
async fn prepare(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response> {
    let (_, grant) = session::grant(&s, &headers).await?;
    let body: Prepare = serde_json::from_slice(&body)
        .ok()
        .filter(|b: &Prepare| b.ids.len() <= 3)
        .ok_or_else(|| {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand)
        })?;
    let mut started = 0;
    let mut seen = std::collections::HashSet::new();
    for track in body.ids {
        if track.is_empty() || track.len() > 200 || !seen.insert(track.clone()) {
            continue;
        }
        let pairs = [("id", track.as_str())];
        let ask = library::subsonic_answer(&s, &grant, "getSong", &pairs);
        let Ok(Ok(Ok(answer))) = tokio::time::timeout(Duration::from_secs(10), ask).await else {
            continue;
        };
        let song = &answer["song"];
        if song.is_object() && low::applicable(song) {
            let size = song["size"].as_u64().unwrap_or(0);
            s.audio
                .low
                .prepare(&track, size, fetcher(&s, &grant, &track, size));
            started += 1;
        }
    }
    Response::builder()
        .status(StatusCode::ACCEPTED)
        .header("x-requiem-preparadas", started.to_string())
        .body(Body::empty())
        .map_err(|_| unverifiable())
}

#[cfg(test)]
mod external_tests;
#[cfg(test)]
mod tests;
