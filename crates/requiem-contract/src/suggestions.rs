//! Continuation batches: versioned by account, queue generation and context (#61, #87).

use serde::{Deserialize, Serialize};

use crate::playback::{AccountKey, QueueContext, Track};

/// Core asks for more entries. The server answers with a [`SuggestionBatch`] echoing every key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionRequest {
    pub request_id: String,
    pub account: AccountKey,
    pub queue_generation: u64,
    pub queue_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<QueueContext>,
    /// The last tracks of the queue, newest last: the seeds of the continuation.
    pub seeds: Vec<Track>,
    pub count: u32,
}

/// How far a candidate got. Only `audioPrepared` can start without waiting for the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Availability {
    /// Chosen by the engine; no playable source checked yet.
    Candidate,
    /// A source answered for this recording (library file or resolved external URL).
    SourceAvailable,
    /// The first bytes are ready to play.
    AudioPrepared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub candidate_id: String,
    pub track: Track,
    pub availability: Availability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionBatch {
    pub version: u32,
    pub request_id: String,
    pub account: AccountKey,
    pub queue_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<QueueContext>,
    pub candidates: Vec<Suggestion>,
}
