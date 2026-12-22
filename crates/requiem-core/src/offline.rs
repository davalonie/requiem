//! Which copy of a song plays, what a device may bring and what it can play without a connection (#70).
//!
//! Every function decides from what the host tells it. The host owns the files: it downloads, writes and
//! deletes, and its cache removes what was used longest ago. Nothing here evicts.

use std::collections::{HashMap, HashSet, VecDeque};

use requiem_contract::{
    AccountKey, Connection, Copies, CopyChoice, DataSaver, Millis, Place, Source, TrackRef, Variant,
};
use serde::{Deserialize, Serialize};

/// A variant the server could not give is not asked for again until this passes.
const RETRY_VARIANT_MS: Millis = 10 * 60_000;
const REMEMBERED: usize = 512;

/// The identity of a stored copy: two accounts, two servers or two variants never share bytes.
/// `None` is a download, which keeps the original apart from the temporary cache.
pub fn copy_key(account: &AccountKey, track: &TrackRef, variant: Option<Variant>) -> String {
    let source = match track.source {
        Source::Navidrome => "navidrome",
        Source::Youtube => "youtube",
        Source::AuthorizedHttp => "authorized_http",
    };
    let copy = match variant {
        None => "download",
        Some(Variant::Light) => "ligera",
        Some(Variant::Saving) => "ahorro",
        Some(Variant::Original) => "original",
    };
    // The lengths keep an identifier with separators in it from reading as another key.
    format!(
        "{}:{}|{source}|{}:{}|{copy}",
        account.as_str().len(),
        account.as_str(),
        track.id.len(),
        track.id
    )
}

/// Whether a song plays without a connection. Part of a file never counts, however much there is.
pub fn plays_offline(copies: &Copies) -> bool {
    copies.downloaded || copies.cached.iter().any(|c| c.whole)
}

/// Whether to ask for the data-saving copy: the person's choice for this network, and always on a connection
/// too slow for an ordinary one.
pub fn saving(choice: DataSaver, connection: Connection) -> bool {
    connection.poor
        || match choice {
            DataSaver::Never => false,
            DataSaver::MobileData => connection.metered,
            DataSaver::Always => true,
        }
}

/// The copy to ask for when the server cannot give this one now.
pub fn fallback(variant: Variant) -> Option<Variant> {
    match variant {
        Variant::Saving => Some(Variant::Light),
        Variant::Light => Some(Variant::Original),
        Variant::Original => None,
    }
}

/// Everything the choice of a copy depends on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRequest {
    pub account: AccountKey,
    pub track: TrackRef,
    pub connection: Connection,
    #[serde(default)]
    pub saver: DataSaver,
    #[serde(default)]
    pub copies: Copies,
    /// The same play goes on (a seek, a lost connection, a return from a preview).
    #[serde(default)]
    pub resumed: bool,
}

/// Chooses the copy of each load and keeps it for the whole play, so a change of network applies from the next
/// song and one file never continues another.
#[derive(Debug, Clone, Default)]
pub struct Chooser {
    chosen: VecDeque<(String, Variant)>,
    unavailable: HashMap<String, Millis>,
}

impl Chooser {
    /// `None`: it cannot play now, because there is no connection and no whole copy.
    pub fn choose(&mut self, r: &CopyRequest, now: Millis) -> Option<CopyChoice> {
        let song = copy_key(&r.account, &r.track, None);
        let whole = |v: Variant| r.copies.cached.iter().any(|c| c.variant == v && c.whole);
        let from = |v: Variant| CopyChoice {
            variant: v,
            place: if whole(v) {
                Place::Cache
            } else {
                Place::Network
            },
        };
        if r.copies.downloaded {
            return Some(CopyChoice {
                variant: Variant::Original,
                place: Place::Download,
            });
        }
        let kept = self.chosen.iter().find(|(k, _)| *k == song).map(|c| c.1);
        if let Some(v) = kept.filter(|v| r.resumed && (r.connection.online || whole(*v))) {
            return Some(from(v));
        }
        let pick = if !r.connection.online {
            [Variant::Light, Variant::Saving, Variant::Original]
                .into_iter()
                .find(|v| whole(*v))?
        } else if r.track.source != Source::Navidrome {
            Variant::Original
        } else {
            let saving = saving(r.saver, r.connection);
            let usable = |v: &Variant| self.available(r, *v, now);
            // What is already here costs nothing, except that a saving copy never replaces a better one
            // when nobody asked to save.
            let here = r
                .copies
                .cached
                .iter()
                .filter(|c| c.from_start_bytes > 0 && usable(&c.variant))
                .filter(|c| saving || c.variant != Variant::Saving)
                .max_by_key(|c| c.from_start_bytes)
                .map(|c| c.variant);
            here.unwrap_or_else(|| {
                let first = if saving {
                    Variant::Saving
                } else {
                    Variant::Light
                };
                std::iter::successors(Some(first), |v| fallback(*v))
                    .find(usable)
                    .unwrap_or(Variant::Original)
            })
        };
        self.remember(song, pick);
        Some(from(pick))
    }

    /// The server cannot give `variant` now and nothing of it was read: the next one to ask for, if any.
    /// Never call it in the middle of a song.
    pub fn refused(
        &mut self,
        r: &CopyRequest,
        variant: Variant,
        now: Millis,
    ) -> Option<CopyChoice> {
        self.unavailable.retain(|_, until| *until > now);
        if self.unavailable.len() < REMEMBERED {
            self.unavailable.insert(
                copy_key(&r.account, &r.track, Some(variant)),
                now.saturating_add(RETRY_VARIANT_MS),
            );
        }
        if r.track.source != Source::Navidrome {
            return None;
        }
        let next = std::iter::successors(fallback(variant), |v| fallback(*v))
            .find(|v| self.available(r, *v, now))?;
        self.remember(copy_key(&r.account, &r.track, None), next);
        Some(CopyChoice {
            variant: next,
            place: Place::Network,
        })
    }

    fn available(&self, r: &CopyRequest, variant: Variant, now: Millis) -> bool {
        self.unavailable
            .get(&copy_key(&r.account, &r.track, Some(variant)))
            .is_none_or(|until| *until <= now)
    }

    fn remember(&mut self, song: String, variant: Variant) {
        self.chosen.retain(|(k, _)| *k != song);
        self.chosen.push_back((song, variant));
        if self.chosen.len() > REMEMBERED {
            self.chosen.pop_front();
        }
    }
}

// ── The start of the next song ─────────────────────────────────────────────

/// Audio the current song must have in hand before another one uses the connection.
const AHEAD_MS: Millis = 20_000;
const AGAIN_MS: Millis = 10 * 60_000;
/// The header and the first seconds of a song.
pub const START_BYTES: u64 = 128 * 1024;

/// How the current song is doing, for [`NextStart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hand {
    pub playing: bool,
    pub buffered_ahead_ms: Millis,
    /// Loaded to its end: the player goes on with the next one by itself.
    pub loaded_to_end: bool,
    /// A slow path, and whether songs are being heard in order rather than picked from a list.
    pub slow: bool,
    pub in_order: bool,
}

/// What to do about the song that follows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartPlan {
    pub cancel: Option<TrackRef>,
    /// Bring its first [`START_BYTES`], in the copy it would play.
    pub start: Option<TrackRef>,
}

/// Keeps the start of the next library song while the current one has enough in hand. When the queue changes,
/// what was being prepared and no longer follows is cancelled.
#[derive(Debug, Clone, Default)]
pub struct NextStart {
    tried: VecDeque<(TrackRef, Millis)>,
    running: Option<TrackRef>,
}

impl NextStart {
    /// `next`: the song [`Session::upcoming`](crate::Session::upcoming) names, unless the device has it whole.
    pub fn plan(&mut self, next: Option<&TrackRef>, hand: Hand, now: Millis) -> StartPlan {
        let mut plan = StartPlan::default();
        if self.running.as_ref() != next {
            plan.cancel = self.running.take();
            if let Some(cancelled) = &plan.cancel {
                self.tried.retain(|(t, _)| t != cancelled); // It may follow again.
            }
        }
        let Some(next) = next.filter(|t| t.source == Source::Navidrome) else {
            return plan;
        };
        self.tried.retain(|(_, until)| *until > now);
        if self.running.is_some()
            || !hand.playing
            || (hand.slow && !hand.in_order)
            || hand.buffered_ahead_ms < AHEAD_MS
            || hand.loaded_to_end
            || self.tried.iter().any(|(t, _)| t == next)
        {
            return plan;
        }
        self.tried.push_back((next.clone(), now + AGAIN_MS));
        if self.tried.len() > 64 {
            self.tried.pop_front();
        }
        self.running = Some(next.clone());
        plan.start = self.running.clone();
        plan
    }

    /// The bytes arrived or the attempt failed.
    pub fn done(&mut self, track: &TrackRef) {
        if self.running.as_ref() == Some(track) {
            self.running = None;
        }
    }
}

// ── Downloads and what is kept on Wi-Fi ────────────────────────────────────

/// Choices about what the device brings by itself. They say nothing about the server's own caches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Storage {
    /// Size of the temporary cache; its own engine keeps to it.
    pub cache_bytes: u64,
    /// Keep on Wi-Fi what the person listens to most.
    pub keep_on_wifi: bool,
    pub download_on_mobile_data: bool,
}

impl Default for Storage {
    fn default() -> Self {
        Self {
            cache_bytes: 4 << 30,
            keep_on_wifi: true,
            download_on_mobile_data: false,
        }
    }
}

/// Room left for everything else on the device.
pub const RESERVE_BYTES: u64 = 256 << 20;
/// Part of the temporary cache that what is kept on Wi-Fi may take.
const PREFILL_PERCENT: u64 = 40;
const DOWNLOADS_AT_ONCE: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferKind {
    /// Chosen by the person, kept until they remove it.
    Download,
    /// Kept on Wi-Fi in the temporary cache.
    Prefill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub account: AccountKey,
    pub track: TrackRef,
    pub kind: TransferKind,
    /// Bytes still to bring; zero when unknown.
    #[serde(default)]
    pub bytes: u64,
}

/// The device at this moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Moment {
    /// The account signed in, or none.
    pub account: Option<AccountKey>,
    pub connection: Connection,
    pub free_bytes: u64,
    #[serde(default)]
    pub battery_low: bool,
    /// Someone waits for a song that has not started: it goes first.
    #[serde(default)]
    pub song_starting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Turn {
    Run,
    /// Signed out or another account: nothing is deleted, it goes on when its owner returns.
    OtherAccount,
    Offline,
    MobileData,
    BatteryLow,
    SwitchedOff,
    NoSpace,
    SongStarting,
    /// Its turn has not come.
    Queued,
}

/// Which transfers run now, in the order given within each kind; downloads go before what is kept on Wi-Fi.
/// Whatever is running and does not get [`Turn::Run`] must be stopped; its bytes stay for later.
pub fn turns(wanted: &[Transfer], storage: &Storage, now: &Moment) -> Vec<Turn> {
    let mut turns = vec![Turn::Queued; wanted.len()];
    let mut free = now.free_bytes.saturating_sub(RESERVE_BYTES);
    let mut downloads = 0;
    let mut prefilling = false;
    for kind in [TransferKind::Download, TransferKind::Prefill] {
        for (t, turn) in wanted
            .iter()
            .zip(&mut turns)
            .filter(|(t, _)| t.kind == kind)
        {
            let download = kind == TransferKind::Download;
            *turn = if now.account.as_ref() != Some(&t.account) {
                Turn::OtherAccount
            } else if !download && !storage.keep_on_wifi {
                Turn::SwitchedOff
            } else if !now.connection.online {
                Turn::Offline
            } else if now.connection.metered && !(download && storage.download_on_mobile_data) {
                Turn::MobileData
            } else if !download && now.battery_low {
                Turn::BatteryLow
            } else if t.bytes > free || free == 0 {
                Turn::NoSpace
            } else if now.song_starting {
                Turn::SongStarting
            } else if download && downloads < DOWNLOADS_AT_ONCE {
                downloads += 1;
                free -= t.bytes;
                Turn::Run
            } else if !download && downloads == 0 && !prefilling {
                prefilling = true;
                free -= t.bytes;
                Turn::Run
            } else {
                Turn::Queued
            };
        }
    }
    turns
}

/// A library song that could be kept on Wi-Fi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub bytes: u64,
    /// Already whole on the device.
    #[serde(default)]
    pub here: bool,
}

/// What to bring on Wi-Fi: the weekly list, then the favourites, then the most played, each song once and
/// within their part of the cache. Songs already here take their part and are not brought again.
pub fn prefill(lists: [&[Candidate]; 3], storage: &Storage) -> Vec<String> {
    let budget = storage.cache_bytes / 100 * PREFILL_PERCENT;
    let mut seen = HashSet::new();
    let mut used = 0u64;
    let mut bring = Vec::new();
    for song in lists.into_iter().flatten() {
        if song.id.is_empty() || !seen.insert(song.id.as_str()) {
            continue;
        }
        if song.here {
            used += song.bytes;
            continue;
        }
        if used + song.bytes > budget {
            break;
        }
        used += song.bytes;
        bring.push(song.id.clone());
    }
    bring
}

/// How a song of a downloaded album or playlist is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Whole,
    Pending,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub whole: usize,
    pub failed: usize,
    pub total: usize,
}

impl Progress {
    pub fn of(songs: impl IntoIterator<Item = Stage>) -> Self {
        songs.into_iter().fold(Self::default(), |mut p, stage| {
            p.total += 1;
            p.whole += usize::from(stage == Stage::Whole);
            p.failed += usize::from(stage == Stage::Failed);
            p
        })
    }

    /// Only with every song whole is a collection shown as available offline.
    pub fn complete(&self) -> bool {
        self.whole == self.total
    }

    pub fn running(&self) -> bool {
        self.whole + self.failed < self.total
    }
}
