//! What a provider may be asked, what it answers and how a failure is told apart from "nothing found".

use serde::{Deserialize, Serialize};

/// The services evaluated for #54 and #86. Deezer and Last.fm are out of 1.0 (#59).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderId {
    MusicBrainz,
    ListenBrainz,
    ListenBrainzLabs,
    CoverArtArchive,
    Wikidata,
    WikimediaCommons,
}

impl ProviderId {
    pub const ALL: [ProviderId; 6] = [
        Self::MusicBrainz,
        Self::ListenBrainz,
        Self::ListenBrainzLabs,
        Self::CoverArtArchive,
        Self::Wikidata,
        Self::WikimediaCommons,
    ];

    /// The only host a request for this provider may reach.
    pub fn host(self) -> &'static str {
        match self {
            Self::MusicBrainz => "musicbrainz.org",
            Self::ListenBrainz => "api.listenbrainz.org",
            Self::ListenBrainzLabs => "labs.api.listenbrainz.org",
            Self::CoverArtArchive => "coverartarchive.org",
            Self::Wikidata => "www.wikidata.org",
            Self::WikimediaCommons => "commons.wikimedia.org",
        }
    }

    /// Hosts a redirect may lead to: Cover Art Archive answers from the Internet Archive.
    pub fn allows(self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        host == self.host()
            || (self == Self::CoverArtArchive
                && (host == "archive.org" || host.ends_with(".archive.org")))
    }
}

/// Separate capabilities, so that each one has its own priority list and can fail on its own (#86).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    /// Which catalogue artists carry a name (homonyms included).
    ArtistIdentity,
    /// Area, tags, links of one identified artist.
    ArtistDetails,
    /// Recordings of one artist, to tell homonyms apart with the local library.
    ArtistRecordings,
    SimilarArtists,
    /// Ready-made recordings around an artist (LB Radio).
    RadioRecordings,
    /// Title, credits, length and release of recordings.
    RecordingDetails,
    ReleaseCalendar,
    CoverArt,
    ArtistImage,
}

/// A MusicBrainz identifier. Only a well-formed UUID can be built, so nothing else travels in its place.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Mbid(String);

impl Mbid {
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim().to_ascii_lowercase();
        let ok = t.len() == 36
            && t.char_indices().all(|(i, c)| {
                if [8, 13, 18, 23].contains(&i) {
                    c == '-'
                } else {
                    c.is_ascii_hexdigit()
                }
            });
        ok.then_some(Self(t))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Mbid {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or(value)
    }
}

impl From<Mbid> for String {
    fn from(value: Mbid) -> Self {
        value.0
    }
}

/// A Wikidata item such as `Q24960702`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WikidataId(String);

impl WikidataId {
    /// Accepts `Q123` or a `https://www.wikidata.org/wiki/Q123` link.
    pub fn parse(text: &str) -> Option<Self> {
        let id = text.trim().rsplit('/').next()?;
        let ok = id.len() > 1 && id.starts_with('Q') && id[1..].bytes().all(|b| b.is_ascii_digit());
        ok.then(|| Self(id.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for WikidataId {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or(value)
    }
}

impl From<WikidataId> for String {
    fn from(value: WikidataId) -> Self {
        value.0
    }
}

/// How far LB Radio may wander from the seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RadioMode {
    Easy,
    Medium,
    Hard,
}

impl RadioMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
        }
    }
}

/// Everything that may leave the server. Public catalogue names and identifiers only: no account, listen,
/// playlist or installation data fits in here (#54, #86).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type", content = "value")]
pub enum Query {
    ArtistName(String),
    Artist(Mbid),
    Radio { artist: Mbid, mode: RadioMode },
    Recordings(Vec<Mbid>),
    ReleaseGroup(Mbid),
    WikidataImage(WikidataId),
    CommonsFile(String),
}

impl Query {
    pub fn cache_key(&self, capability: Capability) -> String {
        format!(
            "{capability:?}:{}",
            serde_json::to_string(self).expect("queries serialize")
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistCandidate {
    pub mbid: Mbid,
    pub name: String,
    pub score: u8,
    pub country: Option<String>,
    pub kind: Option<String>,
    pub disambiguation: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistDetails {
    pub mbid: Mbid,
    pub name: String,
    pub country: Option<String>,
    pub area: Option<String>,
    pub disambiguation: Option<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub wikidata: Option<WikidataId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarArtist {
    pub mbid: Mbid,
    pub name: String,
    pub score: f64,
    pub comment: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioRecording {
    pub recording: Mbid,
    pub artist: Mbid,
    pub artist_name: String,
    pub listens: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditedArtist {
    pub mbid: Mbid,
    pub name: String,
    pub area: Option<String>,
    pub wikidata: Option<WikidataId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingInfo {
    pub mbid: Mbid,
    pub title: String,
    pub credit: String,
    pub artists: Vec<CreditedArtist>,
    pub length_ms: Option<u64>,
    pub first_release_date: Option<String>,
    pub release: Option<String>,
    pub release_group: Option<Mbid>,
    pub has_cover: bool,
    pub artist_tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseGroupInfo {
    pub mbid: Mbid,
    pub title: String,
    pub primary_type: Option<String>,
    pub secondary_types: Vec<String>,
    pub first_release_date: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LicensedImage {
    pub file: String,
    pub thumbnail: String,
    pub page: String,
    pub license: Option<String>,
    pub license_url: Option<String>,
    pub author: Option<String>,
    pub attribution_required: bool,
    /// Public domain, CC0, CC BY or CC BY-SA: may be shown with attribution.
    pub reusable: bool,
}

/// What a provider found. Lists are never empty: an empty list is [`Outcome::Empty`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type", content = "value")]
pub enum Answer {
    Artists(Vec<ArtistCandidate>),
    ArtistDetails(ArtistDetails),
    RecordingTitles {
        titles: Vec<String>,
        total: u64,
    },
    Similar(Vec<SimilarArtist>),
    Radio(Vec<RadioRecording>),
    Recordings(Vec<RecordingInfo>),
    ReleaseGroups {
        items: Vec<ReleaseGroupInfo>,
        total: u64,
    },
    Cover {
        front: String,
    },
    ImageFile(String),
    Image(LicensedImage),
}

/// The result of one attempt at one provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Outcome {
    Found {
        answer: Answer,
    },
    /// The provider answered and knows nothing: not an error, and remembered for a shorter time.
    Empty,
    TimedOut,
    /// Authentication or policy refusal (401, 403, 451): retrying will not help.
    Denied {
        status: u16,
    },
    /// Busy, rate-limited or unreachable: retry later, after `retryAfterMs` when given.
    Transient {
        status: Option<u16>,
        retry_after_ms: Option<u64>,
    },
    /// Any other unexpected status.
    Failed {
        status: u16,
    },
    /// A success status whose body does not have the documented shape.
    Malformed,
    Cancelled,
}

impl Outcome {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Found { .. } => "found",
            Self::Empty => "empty",
            Self::TimedOut => "timedOut",
            Self::Denied { .. } => "denied",
            Self::Transient { .. } => "transient",
            Self::Failed { .. } => "failed",
            Self::Malformed => "malformed",
            Self::Cancelled => "cancelled",
        }
    }
}
