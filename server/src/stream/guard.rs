//! Bounded-latency revocation of an open audio body (0.X `services/session_stream.py`).
//!
//! A revoked session ends the transfer within about half a second; a withdrawn track permission
//! in Navidrome within about five. A check that could not be answered (the database busy, Navidrome
//! slow or briefly unreachable) is not a revocation: the song keeps playing, and only if the
//! answer stays unknown past the grace period does the transfer fail closed. Every request
//! writes one line when it ends, without accounts, addresses or media identifiers.

use crate::access::Credential;
use crate::session::Principal;
use crate::{ApiError, Server, library};
use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const LOCAL_EVERY: Duration = Duration::from_millis(500);
const REMOTE_EVERY: Duration = Duration::from_secs(5);
const REMOTE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the local session check may stay unanswerable.
const LOCAL_GRACE: Duration = Duration::from_secs(5);
/// How long the library's permission check may stay unanswerable.
const REMOTE_GRACE: Duration = Duration::from_secs(20);

/// A short random correlation id, shared by the response header and the log line.
pub(crate) fn playback_id() -> String {
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A stable, non-reversible label so lines about one song can be grouped.
pub(crate) fn media_tag(id: &str) -> String {
    Sha256::digest(id.as_bytes())[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The id of a request, in its answer (errors too) and in its log line.
pub(crate) const ID: HeaderName = HeaderName::from_static("x-requiem-id");
/// Which try of the same song this is, when the app says it: 1, 2, 3…
const ATTEMPT: HeaderName = HeaderName::from_static("x-requiem-intento");

/// What one request for audio did, logged once when it ends (or is dropped).
pub(crate) struct Observation {
    pub pid: String,
    pub kind: &'static str,
    pub media: String,
    /// Where the bytes come from, once there are any.
    pub source: &'static str,
    /// What was already known of an external song: its `copy` or its `location`, that it is `gone`, an answer `shared`
    /// with somebody who asked first, that the provider is left alone (`paused`), or nothing (`miss`).
    pub cache: &'static str,
    /// Why an external song cannot be had.
    pub cause: &'static str,
    pub start: u64,
    pub end: Option<u64>,
    pub detail: String,
    attempt: Option<u8>,
    status: u16,
    stop: CancellationToken,
    opened: Instant,
    first: Option<Instant>,
    sent: u64,
    soft: u32,
    outcome: Option<&'static str>,
}

impl Observation {
    pub(crate) fn new(s: &Server, kind: &'static str, media: String, request: &HeaderMap) -> Self {
        Self {
            pid: playback_id(),
            kind,
            media,
            source: "-",
            cache: "-",
            cause: "-",
            start: 0,
            end: None,
            detail: String::new(),
            attempt: request
                .get(ATTEMPT)
                .and_then(|v| v.to_str().ok()?.parse().ok())
                .filter(|n| (1..100).contains(n)),
            status: 0,
            stop: s.clients.stopping(),
            opened: Instant::now(),
            first: None,
            sent: 0,
            soft: 0,
            outcome: None,
        }
    }

    /// The request ends here, with an answer that has no song.
    pub(crate) fn refuse(mut self, error: ApiError) -> Response {
        let mut response = error.into_response();
        self.answered(&mut response);
        response
    }

    /// Puts the id in the answer and notes its status.
    pub(crate) fn answered(&mut self, response: &mut Response) {
        self.status = response.status().as_u16();
        if let Ok(id) = HeaderValue::from_str(&self.pid) {
            response.headers_mut().insert(ID, id);
        }
    }

    /// The body came to its own end.
    fn ended(&mut self) {
        if self.status < 400 {
            self.outcome = Some("complete");
        }
    }

    pub(crate) fn end_as(&mut self, outcome: &'static str) {
        self.outcome = Some(outcome);
    }

    /// How a request without an outcome of its own ended.
    fn outcome(&self) -> &'static str {
        if let Some(outcome) = self.outcome {
            return outcome;
        }
        match StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK) {
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => "invalid",
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => "denied",
            StatusCode::GONE => "unavailable",
            StatusCode::RANGE_NOT_SATISFIABLE => "bad-range",
            StatusCode::TOO_MANY_REQUESTS => "busy",
            StatusCode::GATEWAY_TIMEOUT => "timeout",
            StatusCode::INTERNAL_SERVER_ERROR => "internal",
            code if code.is_server_error() && self.cause == "limited" => "provider-limited",
            code if code.is_server_error() && self.kind == "external" => "provider-error",
            code if code.is_server_error() => "not-now",
            // The connection lets go of the body as soon as it has all the bytes that were announced, without
            // asking whether there are more.
            _ if self
                .end
                .is_some_and(|end| self.sent == (end + 1).saturating_sub(self.start)) =>
            {
                "complete"
            }
            _ if self.stop.is_cancelled() => "stopping",
            // Dropped before its end: the player closed the connection (a seek, a skip, a full
            // buffer or a lost network).
            _ => "client-closed",
        }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        let outcome = self.outcome();
        let first = self
            .first
            .map(|f| (f - self.opened).as_millis().to_string())
            .unwrap_or_else(|| "-".into());
        let range = self
            .end
            .map(|end| format!("{}-{end}", self.start))
            .unwrap_or_else(|| "-".into());
        let expected = self
            .end
            .map(|e| (e + 1).saturating_sub(self.start).to_string())
            .unwrap_or_else(|| "?".into());
        let level = match outcome {
            "provider-error" | "timeout" | "internal" => "WARNING",
            _ if outcome.starts_with("aborted") => "WARNING",
            _ => "INFO",
        };
        eprintln!(
            "{level}: requiem.playback id={} kind={} media={} status={} cause={} cache={} attempt={} source={} range={range} sent={}/{expected} first_ms={first} secs={:.1} soft={} outcome={outcome}{}{}",
            self.pid,
            self.kind,
            self.media,
            if self.status == 0 {
                "-".into()
            } else {
                self.status.to_string()
            },
            self.cause,
            self.cache,
            self.attempt.map_or_else(|| "-".into(), |n| n.to_string()),
            self.source,
            self.sent,
            self.opened.elapsed().as_secs_f64(),
            self.soft,
            if self.detail.is_empty() { "" } else { " " },
            self.detail,
        );
    }
}

/// The library's own check that this account may still play the track.
pub(crate) struct Remote {
    pub grant: Credential,
    pub track: String,
}

enum Verdict {
    Allowed,
    Denied,
    Unknown,
}

async fn remote_verdict(s: &Server, remote: &Remote) -> Verdict {
    let pairs = [("id", remote.track.as_str())];
    let ask = library::subsonic_answer(s, &remote.grant, "getSong", &pairs);
    match tokio::time::timeout(REMOTE_TIMEOUT, ask).await {
        Ok(Ok(Ok(answer))) if answer["song"].is_object() => Verdict::Allowed,
        // Navidrome answered, and not with the song: no longer permitted.
        Ok(Ok(_)) => Verdict::Denied,
        _ => Verdict::Unknown,
    }
}

fn interrupted() -> std::io::Error {
    std::io::Error::other("audio transfer interrupted")
}

struct State<S> {
    body: S,
    server: Arc<Server>,
    principal: Principal,
    remote: Option<Remote>,
    next_local: Instant,
    next_remote: Instant,
    local_unknown: Option<Instant>,
    remote_unknown: Option<Instant>,
    observe: Observation,
}

impl<S> State<S> {
    /// Err: the transfer must end now, with the reason for the log line.
    async fn check(&mut self) -> Result<(), &'static str> {
        let now = Instant::now();
        if now >= self.next_local {
            let p = self.principal.clone();
            let answer = match self.server.store.facts.read(move |c| p.valid(c, false)) {
                Ok(pending) => pending.await.ok(),
                Err(_) => None,
            };
            match answer {
                Some(true) => self.local_unknown = None,
                Some(false) => return Err("aborted:session-401"),
                None => {
                    let since = *self.local_unknown.get_or_insert(now);
                    self.observe.soft += 1;
                    if now - since >= LOCAL_GRACE {
                        return Err("aborted:session-503");
                    }
                }
            }
            self.next_local = now + LOCAL_EVERY;
        }
        if let Some(remote) = &self.remote
            && now >= self.next_remote
        {
            match remote_verdict(&self.server, remote).await {
                Verdict::Allowed => self.remote_unknown = None,
                Verdict::Denied => return Err("aborted:permission"),
                Verdict::Unknown => {
                    let since = *self.remote_unknown.get_or_insert(now);
                    self.observe.soft += 1;
                    if now - since >= REMOTE_GRACE {
                        return Err("aborted:permission-unverifiable");
                    }
                }
            }
            self.next_remote = now + REMOTE_EVERY;
        }
        Ok(())
    }
}

/// `body`, ended with an error as soon as the session or the permission is gone. `checked`: the
/// permission was just verified, so the first remote check waits five seconds. An unfinished
/// body ends with an error, never a clean end: a revoked or truncated transfer must not look
/// like a complete offline download.
pub(crate) fn guarded<S>(
    body: S,
    server: Arc<Server>,
    principal: Principal,
    remote: Option<Remote>,
    observe: Observation,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + Unpin + 'static,
{
    let now = Instant::now();
    let state = State {
        body,
        server,
        principal,
        next_remote: now + REMOTE_EVERY,
        remote,
        next_local: now,
        local_unknown: None,
        remote_unknown: None,
        observe,
    };
    futures_util::stream::unfold(Some(state), |state| async move {
        let mut state = state?;
        match state.body.next().await {
            None => {
                state.observe.ended();
                None
            }
            Some(Err(_)) => {
                state.observe.end_as("aborted:source");
                Some((Err(interrupted()), None))
            }
            Some(Ok(block)) => {
                if let Err(reason) = state.check().await {
                    state.observe.end_as(reason);
                    return Some((Err(interrupted()), None));
                }
                if state.observe.first.is_none() {
                    state.observe.first = Some(Instant::now());
                }
                state.observe.sent += block.len() as u64;
                Some((Ok(block), Some(state)))
            }
        }
    })
}
