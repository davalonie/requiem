//! A play that counts, as every client reports and keeps it (#69).

use serde::{Deserialize, Serialize};

use crate::playback::{AccountKey, EntryId, Millis, Track};

/// One listen. Core decides it once; the host keeps it on the device before sending it, and sends it again
/// with the same `id` until the server confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listen {
    /// A UUID: the play's identity within the account. A retry never changes it.
    pub id: String,
    /// The account that was listening. A listen is never delivered under another one.
    pub account: AccountKey,
    pub entry_id: EntryId,
    pub track: Track,
    /// When its audio first sounded, on the session's clock (epoch milliseconds).
    pub started_at_ms: Millis,
    /// Audio really heard when it was decided: without pauses, waits or jumps.
    pub listened_ms: Millis,
    /// Duration the player reported, or the track's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<Millis>,
}
