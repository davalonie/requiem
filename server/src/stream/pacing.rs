//! Hands a song to the network at a pace its path can carry, instead of all at once (0.X
//! `services/stream_pacing.py`, measured on 18 and 19-11-2026; the reasons are written there).
//!
//! Three steps: the first piece at once; what the player needs before it can make a sound (the
//! MP4 header, often with a large embedded cover, and some audio) quickly but in spaced pieces;
//! the rest at a steady rate still many times faster than playback. Offline downloads opt out.
//! On mobile data no more than `ahead` seconds of song go ahead of playback.

use axum::body::Bytes;
use axum::http::HeaderMap;
use futures_util::{Stream, StreamExt};
use std::time::Duration;
use tokio::time::Instant;

/// Pieces small enough not to overflow a queue on the way (about 12 packets each).
pub(crate) const PIECE_BYTES: usize = 16 * 1024;
/// Audio sent in the fast step after the header.
const AUDIO_AFTER_HEADER: u64 = 96 * 1024;
/// Below this the app's measure is a slow path (the app's `PathRate.SLOW_KBPS`).
const SLOW_HINT_KBPS: u64 = 2000;

pub(crate) const DOWNLOAD_HEADER: &str = "x-requiem-transfer";
pub(crate) const RATE_HEADER: &str = "x-requiem-ritmo";
pub(crate) const VARIANT_HEADER: &str = "x-requiem-variante";
pub(crate) const PRELOAD_HEADER: &str = "x-requiem-precarga";
pub(crate) const DATA_HEADER: &str = "x-requiem-datos";

/// The `REQUIEM_STREAM_*` settings of 0.X, with its defaults.
#[derive(Clone, Debug)]
pub(crate) struct Pacing {
    /// Least of the fast step.
    pub burst: u64,
    /// Most of the fast step.
    pub start_max: u64,
    /// Fast step, kbit/s.
    pub fast_kbps: u64,
    /// Steady step without the app's measure; 0 turns pacing off.
    pub rate_kbps: u64,
    /// Ceiling of the steady step on a fast path.
    pub rate_max_kbps: u64,
    /// On mobile data, seconds of song sent ahead of playback at most.
    pub ahead_s: u64,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            burst: 128 * 1024,
            start_max: 1536 * 1024,
            fast_kbps: 16000,
            rate_kbps: 768,
            rate_max_kbps: 2048,
            ahead_s: 30,
        }
    }
}

impl Pacing {
    pub(crate) fn from_env() -> std::io::Result<Self> {
        let mut p = Self::default();
        for (key, target, scale) in [
            ("REQUIEM_STREAM_BURST_KB", &mut p.burst, 1024),
            ("REQUIEM_STREAM_START_MAX_KB", &mut p.start_max, 1024),
            ("REQUIEM_STREAM_FAST_KBPS", &mut p.fast_kbps, 1),
            ("REQUIEM_STREAM_RATE_KBPS", &mut p.rate_kbps, 1),
            ("REQUIEM_STREAM_RATE_MAX_KBPS", &mut p.rate_max_kbps, 1),
            ("REQUIEM_STREAM_DATA_AHEAD_S", &mut p.ahead_s, 1),
        ] {
            if let Some(value) = crate::env::number::<u64>(key)? {
                *target = value * scale;
            }
        }
        Ok(p)
    }

    /// (fast, steady) kbit/s for one response. See 0.X `rates()` for the measures behind it:
    /// steady is half the app's measure, never below 1.5× the song; on a slow path just that; a
    /// preload goes all at the steady rate.
    pub(crate) fn rates(
        &self,
        hint: Option<u64>,
        bitrate: Option<u64>,
        preload: bool,
    ) -> (u64, u64) {
        if self.rate_kbps == 0 {
            return (self.fast_kbps, 0);
        }
        let Some(hint) = hint else {
            return (self.fast_kbps, self.rate_kbps);
        };
        let bitrate = bitrate.filter(|b| *b > 0).unwrap_or(256);
        let keep_up = (bitrate * 3 / 2).max(192);
        let steady = if hint < SLOW_HINT_KBPS {
            keep_up
        } else {
            (hint / 2).max(keep_up).min(self.rate_max_kbps.max(keep_up))
        };
        let fast = if preload {
            steady
        } else {
            (hint * 2).max(1000).min(self.fast_kbps)
        };
        (fast, steady)
    }

    /// How much of a response goes in the fast step: what is left of header plus some audio.
    fn start_size(&self, header_end: Option<u64>, offset: u64) -> u64 {
        match header_end {
            None => self.burst,
            Some(end) => (end + AUDIO_AFTER_HEADER)
                .saturating_sub(offset)
                .max(self.burst)
                .min(self.start_max),
        }
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
}

/// Offline downloads say so; everything else is someone waiting to listen.
pub(crate) fn wants_whole_file(headers: &HeaderMap) -> bool {
    header(headers, DOWNLOAD_HEADER).eq_ignore_ascii_case("download")
}

/// original, ligera, ahorro or the retired baja; anything else is the original. `address`: the `variante` of
/// the URL, for a browser, whose audio element cannot send headers (and keeps each address apart in its cache).
pub(crate) fn variant(headers: &HeaderMap, address: Option<&str>) -> &'static str {
    let asked = match header(headers, VARIANT_HEADER) {
        "" => address.unwrap_or(""),
        asked => asked,
    };
    match asked.to_ascii_lowercase().as_str() {
        "ligera" => "ligera",
        "ahorro" => "ahorro",
        "baja" => "baja",
        _ => "original",
    }
}

/// What the app measured reaching it, kbit/s.
pub(crate) fn path_hint(headers: &HeaderMap) -> Option<u64> {
    let value = header(headers, RATE_HEADER);
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|k| (64..=10_000_000).contains(k))
}

pub(crate) fn is_preload(headers: &HeaderMap) -> bool {
    header(headers, PRELOAD_HEADER) == "1"
}

pub(crate) fn on_mobile_data(headers: &HeaderMap) -> bool {
    header(headers, DATA_HEADER) == "1"
}

/// Where the audio starts, from the top-level boxes at the start of an MP4: the end of `moov`
/// when it comes before `mdat`; `None` when these bytes cannot tell or it is not an MP4.
pub(crate) fn mp4_header_end(head: &[u8]) -> Option<u64> {
    let mut pos: u64 = 0;
    let len = head.len() as u64;
    while pos + 8 <= len {
        let at = pos as usize;
        let mut size = u32::from_be_bytes(head[at..at + 4].try_into().unwrap()) as u64;
        let kind = &head[at + 4..at + 8];
        if size == 1 {
            if pos + 16 > len {
                return None;
            }
            size = u64::from_be_bytes(head[at + 8..at + 16].try_into().unwrap());
        }
        if size < 8 || kind == b"mdat" {
            return None;
        }
        if kind == b"moov" {
            return pos.checked_add(size);
        }
        if pos == 0 && kind != b"ftyp" {
            return None;
        }
        pos = pos.checked_add(size)?;
    }
    None
}

/// One response's pacing.
pub(crate) struct Plan {
    pub fast_kbps: u64,
    pub steady_kbps: u64,
    /// The response begins at byte 0, so the header is read from it.
    pub from_start: bool,
    /// Otherwise, where the header ends (from a separate look) and where this response begins.
    pub header_end: Option<u64>,
    pub offset: u64,
    /// On mobile data: bytes of audio per second of song.
    pub audio_bytes_per_s: Option<f64>,
}

/// The due time of each piece; separate from the stream so it can be tested on its own.
pub(crate) struct Pacer {
    pacing: Pacing,
    rate: f64,
    fast: f64,
    start_bytes: u64,
    header_left: u64,
    decided: bool,
    head: Vec<u8>,
    ahead: Option<(f64, f64)>,
    started: Option<Instant>,
    sent: u64,
}

impl Pacer {
    pub(crate) fn new(pacing: &Pacing, plan: &Plan) -> Self {
        let start_bytes = pacing.start_size(plan.header_end, plan.offset);
        Self {
            rate: plan.steady_kbps as f64 * 1000.0 / 8.0,
            fast: plan.fast_kbps.max(plan.steady_kbps) as f64 * 1000.0 / 8.0,
            start_bytes,
            header_left: match (plan.from_start, plan.header_end) {
                (false, Some(end)) => end.saturating_sub(plan.offset),
                _ => 0,
            },
            decided: !plan.from_start,
            head: Vec::new(),
            ahead: plan
                .audio_bytes_per_s
                .filter(|b| *b > 0.0)
                .map(|b| (b, pacing.ahead_s as f64)),
            pacing: pacing.clone(),
            started: None,
            sent: 0,
        }
    }

    /// A block arrived: the header is looked for in the first bytes of each block until known.
    pub(crate) fn saw(&mut self, block: &[u8]) {
        if self.decided {
            return;
        }
        self.head.extend_from_slice(&block[..block.len().min(64)]);
        if let Some(end) = mp4_header_end(&self.head) {
            self.start_bytes = self.pacing.start_size(Some(end), 0);
            self.header_left = end;
            self.decided = true;
        } else if self.head.len() >= 64 {
            self.decided = true;
        }
    }

    /// When the next piece of `len` bytes may go.
    pub(crate) fn due(&mut self, len: usize, now: Instant) -> Option<Instant> {
        let started = *self.started.get_or_insert(now);
        let sent = self.sent;
        self.sent += len as u64;
        if sent == 0 {
            return None;
        }
        let mut due = if sent < self.start_bytes {
            sent as f64 / self.fast
        } else {
            self.start_bytes as f64 / self.fast + (sent - self.start_bytes) as f64 / self.rate
        };
        if let Some((audio_bytes_per_s, ahead)) = self.ahead {
            let audio = sent.saturating_sub(self.header_left) as f64 / audio_bytes_per_s;
            due = due.max(self.start_bytes as f64 / self.fast + audio - ahead);
        }
        let due = started + Duration::from_secs_f64(due.max(0.0));
        (due > now).then_some(due)
    }
}

/// `body` split in pieces, each sent no sooner than its due time. Steady rate 0: unpaced.
pub(crate) fn paced<S>(
    body: S,
    pacing: &Pacing,
    plan: Plan,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + use<S>
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + Unpin,
{
    let pacer = (plan.steady_kbps > 0).then(|| Pacer::new(pacing, &plan));
    futures_util::stream::unfold(
        (body, pacer, Bytes::new()),
        |(mut body, mut pacer, mut rest)| async move {
            let Some(pacer_ref) = pacer.as_mut() else {
                let next = body.next().await?;
                return Some((next, (body, pacer, rest)));
            };
            if rest.is_empty() {
                match body.next().await? {
                    Ok(block) if block.is_empty() => {
                        return Some((Ok(block), (body, pacer, rest)));
                    }
                    Ok(block) => {
                        pacer_ref.saw(&block);
                        rest = block;
                    }
                    Err(e) => return Some((Err(e), (body, pacer, rest))),
                }
            }
            let piece = rest.split_to(rest.len().min(PIECE_BYTES));
            if let Some(due) = pacer_ref.due(piece.len(), Instant::now()) {
                tokio::time::sleep_until(due).await;
            }
            Some((Ok(piece), (body, pacer, rest)))
        },
    )
    .filter(|item| std::future::ready(!matches!(item, Ok(b) if b.is_empty())))
}
