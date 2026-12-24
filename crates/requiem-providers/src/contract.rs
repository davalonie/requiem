//! What a provider may be asked, what it answers and how a failure is told apart from "nothing found".

use serde::{Deserialize, Serialize};

/// The services evaluated for #54, #86 and #89. Deezer and Last.fm are out of 1.0 (#59).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderId {
    MusicBrainz,
    ListenBrainz,
    ListenBrainzLabs,
    CoverArtArchive,
    Wikidata,
    WikimediaCommons,
    /// Apple's iTunes Search API, for release dates only (#89).
    ItunesSearch,
}

impl ProviderId {
    pub const ALL: [ProviderId; 7] = [
        Self::MusicBrainz,
        Self::ListenBrainz,
        Self::ListenBrainzLabs,
        Self::CoverArtArchive,
        Self::Wikidata,
        Self::WikimediaCommons,
        Self::ItunesSearch,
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
            Self::ItunesSearch => "itunes.apple.com",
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
    /// Popular recordings of one genre.
    GenreRecordings,
    /// Title, credits, length and release of recordings.
    RecordingDetails,
    /// Which artist profiles of a store carry a name, to read their releases (homonyms included).
    StoreArtists,
    /// Releases of one artist with their dates: MusicBrainz release groups or a store's collections.
    ReleaseCalendar,
    /// The songs of one release, in order.
    ReleaseTracks,
    /// Which releases of a store carry one song.
    SongReleases,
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

/// A MusicBrainz genre name such as `hip hop` or `r&b`. Only short lower-case names can be built.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Genre(String);

impl Genre {
    pub fn parse(text: &str) -> Option<Self> {
        let ok = (1..=40).contains(&text.len())
            && text.trim() == text
            && text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || " &-".contains(c));
        ok.then(|| Self(text.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Genre {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or(value)
    }
}

impl From<Genre> for String {
    fn from(value: Genre) -> Self {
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

/// A store country, ISO 3166-1 alpha-2 in lower case: catalogues and release dates differ per country.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Storefront(String);

impl Storefront {
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        (t.len() == 2 && t.bytes().all(|b| b.is_ascii_alphabetic()))
            .then(|| Self(t.to_ascii_lowercase()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Storefront {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or(value)
    }
}

impl From<Storefront> for String {
    fn from(value: Storefront) -> Self {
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
    Radio {
        artist: Mbid,
        mode: RadioMode,
    },
    Genre(Genre),
    Recordings(Vec<Mbid>),
    ReleaseGroup(Mbid),
    WikidataImage(WikidataId),
    CommonsFile(String),
    /// An artist name searched in a store's catalogue.
    StoreArtistName {
        name: String,
        storefront: Storefront,
    },
    /// One artist profile of a store, by its public catalogue number.
    StoreArtist {
        id: u64,
        storefront: Storefront,
    },
    /// The latest songs of a store's artist profile, each with its release.
    StoreSongs {
        id: u64,
        storefront: Storefront,
    },
    /// One song searched in a store's catalogue by its title and credit.
    StoreSong {
        title: String,
        artist: String,
        storefront: Storefront,
    },
    /// One release of a store, by its public catalogue number.
    StoreCollection {
        id: u64,
        storefront: Storefront,
    },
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

/// A recording tagged with a genre and how popular it is, from 0 to 100.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreRecording {
    pub recording: Mbid,
    pub popularity: f64,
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
    /// The credited artists as printed; `None` when the answer did not carry them.
    #[serde(default)]
    pub credit: Option<String>,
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

/// An artist profile of a store. A store has no MBIDs: the caller confirms the profile by comparing its
/// releases with MusicBrainz and the local library, never by the name alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreArtist {
    pub id: u64,
    pub name: String,
    pub genre: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoreReleaseKind {
    Album,
    Ep,
    Single,
}

/// One release of a store, metadata only. Artwork, previews and store links have no field here: their use
/// is governed by the store's own terms and needs its own authorisation (#51, #89).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreRelease {
    pub id: u64,
    /// As the store names it, with " - Single" or " - EP" removed.
    pub title: String,
    pub kind: StoreReleaseKind,
    /// `YYYY-MM-DD`: the day of release in the storefront, which may be a re-upload of an older record.
    pub date: String,
    pub track_count: Option<u32>,
    /// The credited artist as the store shows it: a collaboration may name several.
    pub credit: String,
    pub credit_id: Option<u64>,
    /// The ℗ or © year of the record, a hint at the original date when the store date is a reissue.
    pub copyright_year: Option<u16>,
    /// Who holds the ℗, without its year: one signal to tell homonyms apart, never a reason on its own.
    #[serde(default)]
    pub copyright_holder: Option<String>,
}

/// One song of a release, metadata only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTrack {
    pub title: String,
    pub credit: String,
    pub disc: u32,
    pub position: u32,
    pub length_ms: Option<u64>,
    /// `YYYY-MM-DD`: when this song came out, which may be before its release.
    pub date: Option<String>,
    /// The store release it belongs to; `None` from MusicBrainz, which is asked for one release.
    pub release: Option<TrackRelease>,
}

/// The store release a song belongs to, as the song names it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackRelease {
    pub id: u64,
    pub title: String,
    pub kind: StoreReleaseKind,
    pub credit: String,
    pub track_count: Option<u32>,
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
    GenreRecordings(Vec<GenreRecording>),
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
    StoreArtists(Vec<StoreArtist>),
    StoreReleases {
        items: Vec<StoreRelease>,
        /// The store returned as many releases as it allows in one answer: older ones may be missing.
        truncated: bool,
    },
    Tracks(Vec<ReleaseTrack>),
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
