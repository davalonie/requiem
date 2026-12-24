//! What the server hands the engine and what it gets back. Everything is per account and per
//! request: the engine keeps nothing between calls.

use serde::{Deserialize, Serialize};

/// Something playable, as the queue names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TrackRef {
    pub source: String,
    pub id: String,
}

impl TrackRef {
    pub fn new(source: &str, id: &str) -> Self {
        Self {
            source: source.to_owned(),
            id: id.to_owned(),
        }
    }

    /// A song of the account's own Navidrome library.
    pub fn local(&self) -> bool {
        self.source == "navidrome"
    }
}

/// An artist as a provider or a report names it. The MBID, when known, tells homonyms apart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mbid: Option<String>,
    /// ISO 3166 code of where the artist comes from, resolved by the provider layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
}

impl Artist {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }
}

/// A recording that could be proposed: from the library, the account's history or a provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub track: TrackRef,
    pub title: String,
    /// The credit as shown, e.g. «Ola Lenta feat. Mar».
    pub credit: String,
    /// Credited artists with MBIDs when the source gives them; empty means "split the credit".
    #[serde(default)]
    pub artists: Vec<Artist>,
    #[serde(default)]
    pub recording: Option<String>,
    #[serde(default)]
    pub isrc: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

/// How a provider or the account's own history relates an artist to a seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Via {
    /// A similar-artists list: the score is relative to the seed's best match.
    Similar,
    /// A radio proposal from the same provider data, without its own score.
    Radio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Related {
    pub artist: Artist,
    /// Index into [`Request::seeds`].
    pub seed: usize,
    pub via: Via,
    /// 0–1, the provider's score divided by the best score it gave for that seed.
    #[serde(default)]
    pub score: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Profile {
    Familiar,
    #[default]
    Balanced,
    Discovery,
}

/// Whether a proposal was already heard by this account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Known,
    New,
}

/// What happened to an entry of the current session, newest last. `kind` is the one the
/// engine gave it, absent for entries the person chose.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub track: TrackRef,
    pub credit: String,
    pub at_ms: i64,
    pub skipped: bool,
    #[serde(default)]
    pub kind: Option<Kind>,
}

/// Blocks only shape suggestions: a blocked song still plays when chosen by hand.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Blocks {
    #[serde(default)]
    pub tracks: Vec<TrackRef>,
    #[serde(default)]
    pub artists: Vec<Artist>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// The artists the radio or list is about. A song radio has the song's artists.
    pub seeds: Vec<Artist>,
    /// The song a song radio starts from: neither it nor another copy of it is proposed.
    #[serde(default)]
    pub seed_track: Option<Candidate>,
    #[serde(default)]
    pub related: Vec<Related>,
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub profile: Profile,
    pub size: usize,
    /// Already in the queue or proposed before: never proposed again.
    #[serde(default)]
    pub exclude: Vec<TrackRef>,
    /// Sources the installation and the person allow, e.g. `navidrome`, `youtube`.
    pub sources: Vec<String>,
    #[serde(default)]
    pub blocks: Blocks,
    #[serde(default)]
    pub session: Vec<Outcome>,
    pub now_ms: i64,
    pub seed: u64,
}

/// Why a proposal was chosen. Every pick carries the rules that placed it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "reason")]
pub enum Reason {
    SeedArtist {
        artist: String,
    },
    SimilarTo {
        seed: String,
        score: f64,
    },
    ProposedByRadio {
        seed: String,
    },
    SameCountry {
        country: String,
    },
    ListenedWith {
        seed: String,
        sessions: u32,
    },
    KnownArtist,
    Known {
        plays: u32,
    },
    New,
    Favorite,
    Rated {
        stars: u8,
    },
    Rediscovery {
        days: u32,
    },
    LocalCopy,
    /// A rule given up because nothing else fit; context, blocks and exclusions never are.
    Relaxed {
        rule: Relaxation,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Relaxation {
    /// The other kind (known or new) ran out.
    Mix,
    /// Heard recently, but the alternatives ran out.
    RecentlyPlayed,
    /// One artist more often than the per-list limit.
    ArtistLimit,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pick {
    pub track: TrackRef,
    pub kind: Kind,
    pub score: f64,
    pub reasons: Vec<Reason>,
}

/// What became of every candidate that was not chosen, by rule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dropped {
    pub source_not_allowed: u32,
    pub blocked_track: u32,
    pub blocked_artist: u32,
    pub excluded: u32,
    pub seed_track: u32,
    pub same_recording: u32,
    pub skipped_in_session: u32,
    pub out_of_context: u32,
    pub not_needed: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Selection {
    pub picks: Vec<Pick>,
    pub dropped: Dropped,
    /// The share of known songs aimed at, after the session's adjustment.
    pub known_share: f64,
}
