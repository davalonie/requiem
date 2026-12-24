//! What a device knows about its connection and the songs it keeps (#70).

use serde::{Deserialize, Serialize};

use crate::playback::{Source, Track};

/// A track by identity alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackRef {
    pub source: Source,
    pub id: String,
}

impl Track {
    pub fn reference(&self) -> TrackRef {
        TrackRef {
            source: self.source,
            id: self.id.clone(),
        }
    }
}

/// The files the server has of a library song, by the name it is asked for. Each one is always the same
/// bytes, and the server never answers one with another. An outside song only has its original.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Variant {
    /// The original without the cover inside its header: it starts sooner.
    #[serde(rename = "ligera")]
    Light,
    /// Opus at 64 kbit/s: half the data.
    #[serde(rename = "ahorro")]
    Saving,
    #[serde(rename = "original")]
    Original,
}

/// The person's choice in Settings, «Ahorro de datos», with the values the app has always saved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataSaver {
    #[serde(rename = "no")]
    Never,
    #[default]
    #[serde(rename = "datos")]
    MobileData,
    #[serde(rename = "siempre")]
    Always,
}

/// The network songs travel over, as the host sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub online: bool,
    /// Mobile data, or a network the system marks as metered.
    #[serde(default)]
    pub metered: bool,
    /// Measured too slow for an ordinary copy.
    #[serde(default)]
    pub poor: bool,
}

/// A copy in the device's temporary cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedCopy {
    pub variant: Variant,
    /// Bytes kept without a gap from the start of the file.
    pub from_start_bytes: u64,
    /// Every byte is there.
    pub whole: bool,
}

/// What the device keeps of one song for the account signed in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Copies {
    /// A finished download: the whole original, kept until the person removes it.
    #[serde(default)]
    pub downloaded: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cached: Vec<CachedCopy>,
}

/// Where a song is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    Download,
    Cache,
    Network,
}

/// The copy a load plays, the same for all its reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyChoice {
    pub variant: Variant,
    pub place: Place,
}
