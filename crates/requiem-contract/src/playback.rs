//! Commands, player events, actions and snapshots of one playback session.

use serde::{Deserialize, Serialize};

use crate::device::TrackRef;
use crate::listening::Listen;
use crate::suggestions::{SuggestionBatch, SuggestionRequest};

/// Milliseconds: positions, durations and the injected clock. The clock (`atMs`) is epoch time that never
/// goes back within a session: the host anchors a monotonic clock to the time of day.
pub type Millis = u64;

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id!(
    /// One playback session: one per player, never shared between devices.
    SessionId
);
id!(
    /// One occurrence of a track in a queue. Two copies of a song are two entries.
    EntryId
);
id!(
    /// Identifies a command so that a retried delivery is applied once.
    CommandId
);
id!(
    /// One load of an entry into the engine. Events of an older load are discarded.
    LoadId
);
id!(
    /// Opaque, server-scoped account key. Never a user name, token or password.
    AccountKey
);

/// Where a track comes from. Mirrors the sources of the 0.X API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Navidrome,
    Youtube,
    AuthorizedHttp,
}

/// A track as the queue needs it: identity plus what the interface shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub source: Source,
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<Millis>,
}

/// Why an entry is in the queue. Manual entries keep their priority when shuffle changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryOrigin {
    /// From the album, playlist or list the person started.
    Context,
    /// Added by hand with Play next or Add to queue.
    Manual,
    /// Explicitly added at the end, outside the priority run.
    Appended,
    /// Appended by the continuation from a suggestion batch.
    Suggestion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub entry_id: EntryId,
    pub track: Track,
    pub origin: EntryOrigin,
}

/// What the person started playing: suggestions and strict musical context depend on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueContext {
    pub kind: ContextKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContextKind {
    Album,
    Playlist,
    Artist,
    Search,
    Library,
    Radio,
    Generated,
    Single,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShuffleMode {
    #[default]
    Off,
    /// Uniform order with a seeded generator. Current entry and manual run stay first.
    Classic,
    /// Seeded shuffle with artist and album spacing.
    Smart,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Who sent a command. A system control (headset, car, lock screen) does not know the queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    #[default]
    Ui,
    MediaButton,
    Car,
    LockScreen,
    Notification,
}

/// User intent, from Svelte or a system control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    Play,
    Pause,
    Stop,
    Seek {
        position_ms: Millis,
    },
    /// `expectedCurrent`: the entry the sender saw. If playback already left it (an automatic
    /// transition raced the press), the command is already satisfied and does not advance again.
    Next {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_current: Option<EntryId>,
    },
    Previous {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_current: Option<EntryId>,
    },
    SkipTo {
        entry_id: EntryId,
    },
    /// Start a new queue. Raises the queue generation: late suggestions for the old one are discarded.
    ReplaceQueue {
        tracks: Vec<Track>,
        #[serde(default)]
        start_index: usize,
        #[serde(default)]
        position_ms: Millis,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<QueueContext>,
        #[serde(default = "yes")]
        play: bool,
    },
    /// Right after the current entry, before any earlier manual entries.
    PlayNext {
        tracks: Vec<Track>,
    },
    /// After the current entry and the pending manual run (Android's hand-picked queue).
    Enqueue {
        tracks: Vec<Track>,
    },
    /// After the list, before trailing suggestions.
    Append {
        tracks: Vec<Track>,
    },
    /// Move an upcoming entry after another one; `after: null` means right after the current entry.
    Move {
        entry_id: EntryId,
        #[serde(default)]
        after: Option<EntryId>,
    },
    Remove {
        entry_ids: Vec<EntryId>,
    },
    /// Undo one upcoming insertion by occurrence, even if it moved.
    UndoQueued {
        entry_id: EntryId,
    },
    /// Audition without replacing or advancing the normal queue.
    Preview {
        track: Track,
        #[serde(default)]
        resume_after: bool,
    },
    EndPreview,
    SetShuffle {
        mode: ShuffleMode,
    },
    SetRepeat {
        mode: RepeatMode,
    },
    /// Endless continuation, on by default, independent of shuffle and of the context.
    SetContinuation {
        enabled: bool,
    },
}

fn yes() -> bool {
    true
}

impl Command {
    /// Edits of the queue are refused when based on an older revision; transport commands are not.
    pub fn edits_queue(&self) -> bool {
        matches!(
            self,
            Command::PlayNext { .. }
                | Command::Enqueue { .. }
                | Command::Append { .. }
                | Command::Move { .. }
                | Command::Remove { .. }
                | Command::UndoQueued { .. }
                | Command::SkipTo { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandEnvelope {
    pub version: u32,
    pub session_id: SessionId,
    pub command_id: CommandId,
    #[serde(default)]
    pub origin: Origin,
    /// Revision the sender based a queue edit on. Required for edits, ignored for transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<u64>,
    pub at_ms: Millis,
    #[serde(flatten)]
    pub command: Command,
}

/// What the engine reports. It confirms actual activity; Core never assumes an effect happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlayerEvent {
    Ready {
        load_id: LoadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<Millis>,
    },
    Playing {
        load_id: LoadId,
        position_ms: Millis,
    },
    Paused {
        load_id: LoadId,
        position_ms: Millis,
    },
    Buffering {
        load_id: LoadId,
        position_ms: Millis,
    },
    Progress {
        load_id: LoadId,
        position_ms: Millis,
    },
    Ended {
        load_id: LoadId,
    },
    /// The engine moved to a preloaded load by itself (gapless). Core reconciles once.
    Transitioned {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_load_id: Option<LoadId>,
        to_load_id: LoadId,
    },
    Interrupted {
        load_id: LoadId,
        reason: InterruptReason,
    },
    Error {
        load_id: LoadId,
        code: ErrorCode,
        retryable: bool,
    },
}

impl PlayerEvent {
    pub fn load_id(&self) -> &LoadId {
        match self {
            PlayerEvent::Ready { load_id, .. }
            | PlayerEvent::Playing { load_id, .. }
            | PlayerEvent::Paused { load_id, .. }
            | PlayerEvent::Buffering { load_id, .. }
            | PlayerEvent::Progress { load_id, .. }
            | PlayerEvent::Ended { load_id }
            | PlayerEvent::Interrupted { load_id, .. }
            | PlayerEvent::Error { load_id, .. } => load_id,
            PlayerEvent::Transitioned { to_load_id, .. } => to_load_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InterruptReason {
    /// Another app took audio focus or a call started.
    Focus,
    /// Headphones unplugged or Bluetooth disconnected.
    Noisy,
    /// The engine lost the load (process recreated, decoder reset): it must be loaded again.
    EngineLost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerEventEnvelope {
    pub version: u32,
    pub session_id: SessionId,
    pub at_ms: Millis,
    /// For logs only: Core matches events by `loadId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<EntryId>,
    #[serde(flatten)]
    pub event: PlayerEvent,
}

/// Effects Core asks its host to carry out. The host executes them in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    /// Start an entry. A `loadId` equal to a pending Preload means: switch to that prepared buffer.
    Load {
        entry_id: EntryId,
        load_id: LoadId,
        track: Track,
        position_ms: Millis,
        play: bool,
    },
    /// A separate temporary load. The adapter clips it and reports Ended.
    Preview {
        load_id: LoadId,
        track: Track,
        limit_ms: Millis,
    },
    Preload {
        entry_id: EntryId,
        load_id: LoadId,
        track: Track,
    },
    CancelPreload {
        load_id: LoadId,
    },
    Play {
        load_id: LoadId,
    },
    Pause {
        load_id: LoadId,
    },
    Seek {
        load_id: LoadId,
        position_ms: Millis,
    },
    Stop,
    RequestSuggestions {
        request: SuggestionRequest,
    },
    /// Rapid skips grouped once they settle: one signal, not one penalty per press.
    ReportSkips {
        skipped: Vec<EntryId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        landed_on: Option<EntryId>,
    },
    /// The first audio of an entry sounded: tell the library what is playing now. Not a listen.
    NowPlaying {
        entry_id: EntryId,
        track: Track,
    },
    /// Without a connection, `skipped` songs that are not on the device were passed over.
    SkippedOffline {
        skipped: u32,
    },
    /// The entry was heard long enough to count. Emitted once per occurrence played.
    ReportListen {
        listen: Listen,
    },
}

/// Stable error codes. Svelte localises them; texts never travel in the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    VersionUnsupported,
    WrongSession,
    InvalidCommand,
    Unsupported,
    UnknownEntry,
    StaleRevision,
    EmptyQueue,
    TrackUnavailable,
    SourceUnavailable,
    DecodeFailed,
    NetworkUnavailable,
    SessionExpired,
    AccountChanged,
    StorageFailed,
    RestoreInvalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<EntryId>,
    pub retryable: bool,
}

impl ContractError {
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            entry_id: None,
            retryable: false,
        }
    }

    pub fn for_entry(code: ErrorCode, entry_id: EntryId, retryable: bool) -> Self {
        Self {
            code,
            entry_id: Some(entry_id),
            retryable,
        }
    }
}

/// Acknowledgement of a command, separate from the player's later confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ack {
    pub command_id: CommandId,
    pub revision: u64,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Outcome {
    Applied,
    /// Nothing to do: the requested state already holds (for example, Next after an auto-advance).
    AlreadySatisfied,
    /// The same command id was applied before; nothing changed this time.
    Duplicate,
    Rejected {
        error: ContractError,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackState {
    #[default]
    Idle,
    Loading,
    Buffering,
    Playing,
    Paused,
    Ended,
    Interrupted,
    Failed,
}

/// Features a platform offers. Screen size decides layout; these decide which actions can run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub gapless_preload: bool,
    pub background_playback: bool,
    pub media_controls: bool,
    pub offline_downloads: bool,
    pub cache_settings: bool,
    pub system_volume: bool,
    pub tray: bool,
    pub file_import: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuationState {
    pub enabled: bool,
    /// Generation the session is on: raised by ReplaceQueue and account changes.
    pub queue_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<String>,
    /// Next was pressed on the last entry; the first accepted suggestion plays at once.
    pub waiting_to_advance: bool,
    /// Batches discarded because they answered an older queue, account or context.
    pub discarded_batches: u64,
}

/// Everything a returning interface or a restarted process needs. Persist it as is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub version: u32,
    pub session_id: SessionId,
    pub account: AccountKey,
    pub revision: u64,
    /// List order, as the interface shows the queue.
    pub entries: Vec<Entry>,
    /// Play order: differs from the list only with shuffle.
    pub order: Vec<EntryId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<EntryId>,
    pub position_ms: Millis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<Millis>,
    pub playback: PlaybackState,
    pub play_when_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<Track>,
    pub shuffle: ShuffleMode,
    pub repeat: RepeatMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<QueueContext>,
    /// Hand-picked entries still to play, in priority order.
    pub manual: Vec<EntryId>,
    pub continuation: ContinuationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<ContractError>,
    pub capabilities: Capabilities,
}

/// Messages from the session to an interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SessionMessage {
    Snapshot { snapshot: Box<Snapshot> },
    Ack { ack: Ack },
}

/// Inputs a session feeds to Core, in the order it received them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "input",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Input {
    Command {
        envelope: CommandEnvelope,
    },
    Player {
        envelope: PlayerEventEnvelope,
    },
    Suggestions {
        batch: SuggestionBatch,
        at_ms: Millis,
    },
    /// Time passes without other input: settles grouped skips.
    Tick {
        at_ms: Millis,
    },
    /// The connection came or went. Without one, `available` names the queued songs the device keeps whole;
    /// send it again when the queue or those copies change.
    Device {
        online: bool,
        #[serde(default)]
        available: Vec<TrackRef>,
        at_ms: Millis,
    },
    /// Another account signed in on this player.
    AccountChanged {
        account: AccountKey,
        at_ms: Millis,
    },
}
