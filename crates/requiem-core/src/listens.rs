//! What counts as a listen and how it reaches the server once (#69).
//!
//! [`Meter`] measures the occurrence that is playing. [`Outbox`] holds the decided listens until the server
//! confirms them. Neither reads a clock nor performs I/O: the host saves the outbox after each change.

use std::collections::VecDeque;

use requiem_contract::{AccountKey, EntryId, Millis};
use serde::{Deserialize, Serialize};

use crate::rng::SplitMix64;

/// Shorter tracks never count.
pub const MIN_TRACK_MS: Millis = 30_000;
/// Half the track or this, whichever comes first; also the rule for an unknown duration.
pub const MAX_THRESHOLD_MS: Millis = 240_000;
/// Position may run this far ahead of twice the elapsed time before it is taken for a jump.
const JITTER_MS: Millis = 500;

/// Listening time of one occurrence. A pause, a wait for data, a jump or a preview adds nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    pub entry_id: EntryId,
    /// Empty until its audio sounds for the first time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<Millis>,
    #[serde(default)]
    pub heard_ms: Millis,
    /// It already counted: the same occurrence never counts twice, not even after a restart.
    #[serde(default)]
    pub reported: bool,
    /// Position and time of the last sample while sounding.
    #[serde(skip)]
    last: Option<(Millis, Millis)>,
}

impl Meter {
    pub fn new(entry_id: EntryId) -> Self {
        Self {
            entry_id,
            started_at_ms: None,
            heard_ms: 0,
            reported: false,
            last: None,
        }
    }

    /// The player reports a position. `sounding` says whether audio goes on from here.
    pub fn sample(&mut self, position_ms: Millis, at_ms: Millis, sounding: bool) {
        if let Some((position, at)) = self.last {
            let elapsed = at_ms.saturating_sub(at);
            let moved = position_ms.saturating_sub(position);
            // Faster playback cannot invent time, and a jump is not listening.
            if moved <= elapsed.saturating_mul(2).saturating_add(JITTER_MS) {
                self.heard_ms = self.heard_ms.saturating_add(moved.min(elapsed));
            }
        }
        if sounding {
            self.started_at_ms.get_or_insert(at_ms);
        }
        self.last = sounding.then_some((position_ms, at_ms));
    }

    /// A jump or a lost load: what comes next does not follow the last position.
    pub fn cut(&mut self) {
        self.last = None;
    }

    /// True once, when it has been heard long enough.
    pub fn counts(&mut self, duration_ms: Option<Millis>) -> bool {
        let duration = duration_ms.filter(|d| *d > 0);
        let enough = match duration {
            Some(d) if d < MIN_TRACK_MS => false,
            Some(d) => self.heard_ms >= d.div_ceil(2).min(MAX_THRESHOLD_MS),
            None => self.heard_ms >= MAX_THRESHOLD_MS,
        };
        let now = enough && !self.reported;
        self.reported |= enough;
        now
    }

    /// The listen's UUID. It follows from the session and the first sound, so a restart that forgot the
    /// report produces the same one, and another occurrence never does.
    pub fn id(&self, seed: u64) -> String {
        let entry = self.entry_id.as_str().bytes().fold(0u64, |n, b| {
            n.wrapping_mul(0x0100_0000_01B3).wrapping_add(b.into())
        });
        let mut state = seed;
        for part in [entry, self.started_at_ms.unwrap_or(0)] {
            state = SplitMix64::new(state ^ part).next_u64();
        }
        let mut words = SplitMix64::new(state);
        let (high, low) = (words.next_u64(), words.next_u64());
        // Version 8 (custom) and the RFC 9562 variant.
        let high = high & !0xF000 | 0x8000;
        let low = low & !(0b11 << 62) | 0b10 << 62;
        format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            high >> 32,
            high >> 16 & 0xFFFF,
            high & 0xFFFF,
            low >> 48,
            low & 0xFFFF_FFFF_FFFF
        )
    }
}

/// What the server answered to one listen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    /// Kept by the server, now or by an earlier attempt whose answer was lost.
    Confirmed,
    /// It will never be accepted: set it aside and go on with the next.
    Refused,
    /// No connection, no session or a server problem: keep it, stop and try later.
    Later,
}

impl Delivery {
    /// `status`: the HTTP status, or none without an answer. `id_conflict`: the 409 said that the id belongs
    /// to another play; any other 409 speaks of the session, not of the listen.
    pub fn of(status: Option<u16>, id_conflict: bool) -> Self {
        match status {
            Some(200..=299) => Self::Confirmed,
            Some(422) => Self::Refused,
            Some(409) if id_conflict => Self::Refused,
            _ => Self::Later,
        }
    }
}

/// A listen waiting to be confirmed. `event` is what the host sends, never rebuilt between attempts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting<T> {
    pub account: AccountKey,
    pub id: String,
    pub event: T,
}

/// Why a listen could not be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutboxFull;

/// Listens not yet confirmed, oldest first, each under the account that heard it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outbox<T> {
    waiting: VecDeque<Waiting<T>>,
    refused: VecDeque<Waiting<T>>,
}

impl<T> Default for Outbox<T> {
    fn default() -> Self {
        Self {
            waiting: VecDeque::new(),
            refused: VecDeque::new(),
        }
    }
}

impl<T> Outbox<T> {
    /// Per account, as Android has kept them.
    pub const LIMIT: usize = 5_000;

    /// Keep a listen. The first version of an id wins: a repeated decision changes nothing.
    pub fn keep(&mut self, account: AccountKey, id: String, event: T) -> Result<(), OutboxFull> {
        let mut own = 0;
        for w in self.waiting.iter().filter(|w| w.account == account) {
            if w.id == id {
                return Ok(());
            }
            own += 1;
        }
        if own >= Self::LIMIT {
            return Err(OutboxFull);
        }
        self.waiting.push_back(Waiting { account, id, event });
        Ok(())
    }

    /// The next listen to send while `account` is signed in. Another account's wait for it to return.
    pub fn next(&self, account: &AccountKey) -> Option<&Waiting<T>> {
        self.waiting.iter().find(|w| w.account == *account)
    }

    /// Apply the answer to a listen of `account`. True: go on with the next one.
    pub fn settle(&mut self, account: &AccountKey, id: &str, answer: Delivery) -> bool {
        if answer == Delivery::Later {
            return false;
        }
        let at = self
            .waiting
            .iter()
            .position(|w| w.account == *account && w.id == id);
        if let Some(listen) = at.and_then(|at| self.waiting.remove(at))
            && answer == Delivery::Refused
        {
            self.refused.push_back(listen);
            if self.refused.len() > Self::LIMIT {
                self.refused.pop_front();
            }
        }
        true
    }

    pub fn waiting(&self, account: &AccountKey) -> usize {
        self.waiting
            .iter()
            .filter(|w| w.account == *account)
            .count()
    }

    pub fn refused(&self, account: &AccountKey) -> usize {
        self.refused
            .iter()
            .filter(|w| w.account == *account)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_duration_four_minutes_decide() {
        let mut m = Meter::new(EntryId::new("e1"));
        for second in 0..=239 {
            m.sample(second * 1000, second * 1000, true);
            assert!(!m.counts(None) && !m.counts(Some(0)), "{second}");
        }
        m.sample(240_000, 240_000, true);
        assert!(m.counts(None));
        assert!(!m.counts(None), "once");
    }

    #[test]
    fn a_clock_that_goes_back_adds_nothing() {
        let mut m = Meter::new(EntryId::new("e1"));
        m.sample(0, 10_000, true);
        m.sample(400, 5_000, true);
        assert_eq!(m.heard_ms, 0);
        m.sample(1_400, 6_000, true);
        assert_eq!(m.heard_ms, 1_000);
    }

    #[test]
    fn the_identity_is_the_same_on_every_platform() {
        let mut m = Meter::new(EntryId::new("e12"));
        m.sample(0, 1_790_000_000_000, true);
        // Written into plays already kept on devices: never change how it is made.
        assert_eq!(m.id(59), "2fa0e494-42d4-8e64-ab0d-23c187312776");
        assert_ne!(m.id(59), m.id(60));
    }
}
