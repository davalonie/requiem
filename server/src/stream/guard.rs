//! Bounded-latency revocation of an open audio body (0.X `services/session_stream.py`).
//!
//! A revoked session ends the transfer within about half a second; a withdrawn track permission
//! in Navidrome within about five. A check that could not be answered (the database busy, Navidrome
//! slow or briefly unreachable) is not a revocation: the song keeps playing, and only if the
//! answer stays unknown past the grace period does the transfer fail closed. Every response
//! writes one line when it ends, without accounts, addresses or media identifiers.

use crate::access::Credential;
use crate::session::Principal;
use crate::{Server, library};
use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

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

/// What one audio response did, logged once when it ends (or is dropped).
pub(crate) struct Observation {
    pub pid: String,
    pub kind: &'static str,
    pub media: String,
    pub source: &'static str,
    pub start: u64,
    pub end: Option<u64>,
    pub detail: String,
    opened: Instant,
    first: Option<Instant>,
    sent: u64,
    soft: u32,
    outcome: Option<String>,
}

impl Observation {
    pub(crate) fn new(pid: &str, kind: &'static str, media: String, source: &'static str) -> Self {
        Self {
            pid: pid.to_owned(),
            kind,
            media,
            source,
            start: 0,
            end: None,
            detail: String::new(),
            opened: Instant::now(),
            first: None,
            sent: 0,
            soft: 0,
            outcome: None,
        }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        // Dropped before its end: the player closed the connection (a seek, a skip, a full
        // buffer or a lost network).
        let outcome = self.outcome.as_deref().unwrap_or("client-closed");
        let first = self
            .first
            .map(|f| (f - self.opened).as_millis().to_string())
            .unwrap_or_else(|| "-".into());
        let expected = self
            .end
            .map(|e| (e + 1).saturating_sub(self.start).to_string())
            .unwrap_or_else(|| "?".into());
        let level = if outcome.starts_with("aborted") {
            "WARNING"
        } else {
            "INFO"
        };
        eprintln!(
            "{level}: requiem.playback id={} kind={} media={} source={} range={}-{} sent={}/{expected} first_ms={first} secs={:.1} soft={} outcome={outcome}{}{}",
            self.pid,
            self.kind,
            self.media,
            self.source,
            self.start,
            self.end.map(|e| e.to_string()).unwrap_or_default(),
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
                state.observe.outcome = Some("complete".into());
                None
            }
            Some(Err(_)) => {
                state.observe.outcome = Some("aborted:source".into());
                Some((Err(interrupted()), None))
            }
            Some(Ok(block)) => {
                if let Err(reason) = state.check().await {
                    state.observe.outcome = Some(reason.into());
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
