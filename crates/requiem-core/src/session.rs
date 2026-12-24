//! One playback session: inputs in, logical state plus actions out (#62).

use std::collections::{HashSet, VecDeque};

use requiem_contract::{
    AccountKey, Ack, Action, CONTRACT_VERSION, Capabilities, Command, CommandEnvelope, CommandId,
    ContinuationState, ContractError, Entry, EntryId, EntryOrigin, ErrorCode, Input,
    InterruptReason, Listen, LoadId, Millis, Outcome, PlaybackState, PlayerEvent,
    PlayerEventEnvelope, RepeatMode, SessionId, ShuffleMode, Snapshot, SuggestionBatch,
    SuggestionRequest, Track, TrackRef,
};
use serde::{Deserialize, Serialize};

use crate::{listens::Meter, queue, rng::SplitMix64};
use requiem_contract::Source;

const MAX_EXCLUSIONS: usize = 200;
const MAX_GROUPED_SKIPS: usize = 64;
const PREVIEW_MS: Millis = 10_000;

/// Tunable rules. Defaults follow #59 and the current Android behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rules {
    /// Ask for suggestions while fewer upcoming entries remain (continuation from the first song).
    pub low_water: usize,
    pub batch_size: u32,
    /// Skips closer together than this form one group and one signal.
    pub skip_window_ms: Millis,
    /// Previous restarts the entry when it has played longer than this.
    pub previous_restart_ms: Millis,
    /// Retries of a failed load before the entry is skipped.
    pub load_retries: u8,
    /// Songs in a row that may fail before the queue stops: the server is the problem, not each song.
    pub failures_in_a_row: usize,
    /// Suggestions already played that stay in the queue; older ones are dropped.
    pub played_suggestions_kept: usize,
    /// Command ids remembered to detect retried deliveries.
    pub remembered_commands: usize,
    pub seeds_per_request: usize,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            low_water: 2,
            batch_size: 10,
            skip_window_ms: 1_500,
            previous_restart_ms: 3_000,
            load_retries: 1,
            failures_in_a_row: 5,
            played_suggestions_kept: 50,
            remembered_commands: 64,
            seeds_per_request: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub session_id: SessionId,
    pub account: AccountKey,
    pub seed: u64,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub rules: Rules,
}

/// What one input produced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    pub actions: Vec<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack: Option<Ack>,
    pub revision: u64,
}

/// The persisted form: the snapshot plus the counters that keep new ids unique after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub schema: u32,
    pub snapshot: Snapshot,
    pub next_entry: u64,
    pub next_load: u64,
    pub next_request: u64,
    pub shuffle_round: u64,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub excluded: VecDeque<(Source, String)>,
    /// What was heard of the current entry: a restart goes on with the same listen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listening: Option<Meter>,
    pub seed: u64,
    pub rules: Rules,
}

pub const SAVED_SCHEMA: u32 = 1;

#[derive(Debug, Clone)]
struct Burst {
    skipped: Vec<EntryId>,
    last_at: Millis,
}

#[derive(Debug, Clone)]
pub struct Session {
    s: Snapshot,
    seed: u64,
    rules: Rules,
    next_entry: u64,
    next_load: u64,
    next_request: u64,
    shuffle_round: u64,
    excluded: VecDeque<(Source, String)>,
    preview_load: Option<LoadId>,
    active: Option<(LoadId, EntryId)>,
    preload: Option<(LoadId, EntryId)>,
    retries: u8,
    consecutive_failures: usize,
    recent: VecDeque<(CommandId, Outcome)>,
    burst: Option<Burst>,
    /// Listening time of the current occurrence (#69).
    meter: Option<Meter>,
    /// The library already knows that this occurrence is sounding.
    announced: bool,
    /// Without a connection: the songs that can still play.
    on_device: Option<HashSet<TrackRef>>,
    /// The continuation returned nothing for this generation: do not ask again until the queue changes.
    exhausted: Option<u64>,
}

impl Session {
    pub fn new(config: Config) -> Self {
        let s = Snapshot {
            version: CONTRACT_VERSION,
            session_id: config.session_id,
            account: config.account,
            revision: 0,
            entries: Vec::new(),
            order: Vec::new(),
            current: None,
            position_ms: 0,
            duration_ms: None,
            playback: PlaybackState::Idle,
            play_when_ready: false,
            preview: None,
            shuffle: ShuffleMode::Off,
            repeat: RepeatMode::Off,
            context: None,
            manual: Vec::new(),
            continuation: ContinuationState {
                enabled: true,
                ..ContinuationState::default()
            },
            last_error: None,
            capabilities: config.capabilities,
        };
        Self {
            s,
            seed: config.seed,
            rules: config.rules,
            next_entry: 1,
            next_load: 1,
            next_request: 1,
            shuffle_round: 0,
            excluded: VecDeque::new(),
            preview_load: None,
            active: None,
            preload: None,
            retries: 0,
            consecutive_failures: 0,
            recent: VecDeque::new(),
            burst: None,
            meter: None,
            announced: false,
            on_device: None,
            exhausted: None,
        }
    }

    /// The next `count` songs in the order they will play: what is worth preparing.
    pub fn upcoming(&self, count: usize) -> Vec<&Track> {
        let Some(i) = self.current_index() else {
            return Vec::new();
        };
        if self.s.repeat == RepeatMode::One {
            return Vec::new();
        }
        let (played, rest) = self.s.order.split_at(i + 1);
        let wrapped = if self.s.repeat == RepeatMode::All {
            &played[..i]
        } else {
            &[]
        };
        rest.iter()
            .chain(wrapped)
            .filter_map(|id| self.track_of(id))
            .take(count)
            .collect()
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.s
    }

    /// State to persist. Restoring it never starts audio by itself.
    pub fn save(&self) -> Saved {
        Saved {
            schema: SAVED_SCHEMA,
            snapshot: Snapshot {
                preview: None,
                ..self.s.clone()
            },
            excluded: self.excluded.clone(),
            listening: self.meter.clone(),
            next_entry: self.next_entry,
            next_load: self.next_load,
            next_request: self.next_request,
            shuffle_round: self.shuffle_round,
            seed: self.seed,
            rules: self.rules.clone(),
        }
    }

    /// Rebuild a session after a restart. The engine lost every load, so playback is paused at the
    /// saved position; any request in flight is forgotten and asked again when needed.
    pub fn restore(saved: Saved) -> Result<Self, ContractError> {
        if saved.schema != SAVED_SCHEMA || saved.snapshot.version != CONTRACT_VERSION {
            return Err(ContractError::new(ErrorCode::RestoreInvalid));
        }
        let s = &saved.snapshot;
        let ids: std::collections::HashSet<&EntryId> =
            s.entries.iter().map(|e| &e.entry_id).collect();
        let order_ids: std::collections::HashSet<&EntryId> = s.order.iter().collect();
        let current = s.order.iter().position(|id| Some(id) == s.current.as_ref());
        let counter = |n: u64| n > 0 && n < u64::MAX / 2;
        let manual: HashSet<_> = s.manual.iter().collect();
        let valid = ids.len() == s.entries.len()
            && order_ids.len() == s.order.len()
            && ids == order_ids
            && s.preview.is_none()
            && [saved.next_entry, saved.next_load, saved.next_request]
                .into_iter()
                .all(counter)
            && [
                s.revision,
                s.continuation.queue_generation,
                saved.shuffle_round,
            ]
            .into_iter()
            .all(|n| n < u64::MAX / 2)
            && saved.excluded.len() <= MAX_EXCLUSIONS
            && manual.len() == s.manual.len()
            && s.entries.iter().all(|e| {
                (!manual.contains(&e.entry_id) || e.origin == EntryOrigin::Manual)
                    && e.entry_id
                        .as_str()
                        .strip_prefix('e')
                        .and_then(|v| v.parse::<u64>().ok())
                        .is_some_and(|n| n > 0 && n < saved.next_entry)
            })
            && match current {
                Some(i) => s.order[i + 1..].starts_with(&s.manual),
                None => s.current.is_none() && s.order.is_empty() && s.manual.is_empty(),
            };
        if !valid {
            return Err(ContractError::new(ErrorCode::RestoreInvalid));
        }
        let mut session = Session::new(Config {
            session_id: s.session_id.clone(),
            account: s.account.clone(),
            seed: saved.seed,
            capabilities: s.capabilities.clone(),
            rules: saved.rules.clone(),
        });
        let ended = saved.snapshot.playback == PlaybackState::Ended;
        session.s = saved.snapshot;
        if ended {
            session.s.position_ms = 0; // The song was over: Play starts it again.
        }
        session.excluded = saved.excluded;
        session.s.playback = if session.s.current.is_some() {
            PlaybackState::Paused
        } else {
            PlaybackState::Idle
        };
        session.s.play_when_ready = false;
        session.s.continuation.pending_request = None;
        session.s.continuation.waiting_to_advance = false;
        session.next_entry = saved.next_entry;
        session.next_load = saved.next_load;
        session.next_request = saved.next_request;
        session.shuffle_round = saved.shuffle_round;
        session.meter = saved
            .listening
            .filter(|m| !ended && Some(&m.entry_id) == session.s.current.as_ref());
        Ok(session)
    }

    pub fn handle(&mut self, input: Input) -> Output {
        // Ticks and progress are frequent and cannot change queue revisions.
        // Never clone a whole library for a playback clock update.
        let before = match &input {
            Input::Tick { .. }
            | Input::Player {
                envelope:
                    PlayerEventEnvelope {
                        event: PlayerEvent::Progress { .. },
                        ..
                    },
            } => None,
            _ => Some(self.s.clone()),
        };
        let mut out = Output::default();
        let at = match &input {
            Input::Command { envelope } => envelope.at_ms,
            Input::Player { envelope } => envelope.at_ms,
            Input::Suggestions { at_ms, .. }
            | Input::Tick { at_ms }
            | Input::Device { at_ms, .. }
            | Input::AccountChanged { at_ms, .. } => *at_ms,
        };
        if !matches!(&input, Input::AccountChanged { account, .. } if *account != self.s.account) {
            self.settle_skips(at, &mut out.actions);
        }
        match input {
            Input::Command { envelope } => out.ack = Some(self.command(envelope, &mut out.actions)),
            Input::Player { envelope } => {
                self.measure(&envelope, &mut out.actions);
                self.player(envelope, &mut out.actions)
            }
            Input::Suggestions { batch, .. } => self.suggestions(batch, &mut out.actions),
            Input::Tick { .. } => {}
            Input::Device {
                online, available, ..
            } => self.device(online, available, &mut out.actions),
            Input::AccountChanged { account, .. } => {
                self.account_changed(account, &mut out.actions)
            }
        }
        if before.is_some_and(|mut old| {
            old.position_ms = self.s.position_ms;
            old.duration_ms = self.s.duration_ms;
            old.continuation.discarded_batches = self.s.continuation.discarded_batches;
            old != self.s
        }) {
            self.s.revision += 1;
        }
        if let Some(ack) = out.ack.as_mut() {
            ack.revision = self.s.revision;
        }
        out.revision = self.s.revision;
        out
    }

    // ── Commands ────────────────────────────────────────────────────────────

    fn command(&mut self, env: CommandEnvelope, actions: &mut Vec<Action>) -> Ack {
        let ack = |outcome| Ack {
            command_id: env.command_id.clone(),
            revision: 0,
            outcome,
        };
        if let Some((_, _)) = self.recent.iter().find(|(id, _)| *id == env.command_id) {
            return ack(Outcome::Duplicate);
        }
        let outcome = self.apply(&env, actions);
        self.recent
            .push_back((env.command_id.clone(), outcome.clone()));
        while self.recent.len() > self.rules.remembered_commands {
            self.recent.pop_front();
        }
        ack(outcome)
    }

    fn apply(&mut self, env: &CommandEnvelope, actions: &mut Vec<Action>) -> Outcome {
        let reject = |code| Outcome::Rejected {
            error: ContractError::new(code),
        };
        if env.version > CONTRACT_VERSION {
            return reject(ErrorCode::VersionUnsupported);
        }
        if env.session_id != self.s.session_id {
            return reject(ErrorCode::WrongSession);
        }
        if env.command.edits_queue() && env.base_revision.is_some_and(|r| r != self.s.revision) {
            return reject(ErrorCode::StaleRevision);
        }
        match env.command.clone() {
            Command::Preview {
                track,
                resume_after,
            } => {
                self.cancel_preload(actions);
                self.s.continuation.waiting_to_advance = false;
                self.s.play_when_ready &= resume_after;
                self.active = None;
                self.s.playback = PlaybackState::Paused;
                self.s.preview = Some(track.clone());
                let load_id = self.allocate_load();
                self.preview_load = Some(load_id.clone());
                actions.push(Action::Preview {
                    load_id,
                    track,
                    limit_ms: PREVIEW_MS,
                });
                Outcome::Applied
            }
            Command::EndPreview => {
                if self.preview_load.is_none() {
                    return Outcome::AlreadySatisfied;
                }
                self.end_preview(actions);
                Outcome::Applied
            }
            Command::Play => {
                let Some(current) = self.s.current.clone() else {
                    return reject(ErrorCode::EmptyQueue);
                };
                self.s.play_when_ready = true;
                match &self.active {
                    Some((load, _)) => actions.push(Action::Play {
                        load_id: load.clone(),
                    }),
                    // Play after the last song ended starts it again, as another play.
                    None if self.s.playback == PlaybackState::Ended => {
                        self.load(current, 0, actions)
                    }
                    None => self.resume(current, self.s.position_ms, actions),
                }
                Outcome::Applied
            }
            Command::Pause => {
                self.s.continuation.waiting_to_advance = false;
                if self.preview_load.is_some() {
                    self.s.play_when_ready = false;
                    self.end_preview(actions);
                    return Outcome::Applied;
                }
                self.s.play_when_ready = false;
                if let Some((load, _)) = &self.active {
                    actions.push(Action::Pause {
                        load_id: load.clone(),
                    });
                }
                Outcome::Applied
            }
            Command::Stop => {
                self.stop(actions);
                Outcome::Applied
            }
            Command::Seek { position_ms } => {
                if self.s.current.is_none() {
                    return reject(ErrorCode::EmptyQueue);
                }
                self.s.position_ms = position_ms;
                self.cut_listening();
                if let Some((load, _)) = &self.active {
                    actions.push(Action::Seek {
                        load_id: load.clone(),
                        position_ms,
                    });
                }
                Outcome::Applied
            }
            Command::Next { expected_current } => {
                if expected_current.is_some() && expected_current != self.s.current {
                    return Outcome::AlreadySatisfied;
                }
                let Some(current) = self.s.current.clone() else {
                    return reject(ErrorCode::EmptyQueue);
                };
                if self.s.continuation.waiting_to_advance {
                    return Outcome::AlreadySatisfied;
                }
                // Leaving an entry before it ended is a skip, whoever pressed Next.
                if self.s.playback != PlaybackState::Ended {
                    self.record_skip(current, env.at_ms);
                }
                self.s.play_when_ready = true;
                self.advance(actions);
                Outcome::Applied
            }
            Command::Previous { expected_current } => {
                if expected_current.is_some() && expected_current != self.s.current {
                    return Outcome::AlreadySatisfied;
                }
                let Some(i) = self.current_index() else {
                    return reject(ErrorCode::EmptyQueue);
                };
                self.s.continuation.waiting_to_advance = false;
                let target = if self.s.position_ms > self.rules.previous_restart_ms {
                    None
                } else if let Some(before) = self.s.order[..i].iter().rfind(|e| self.playable(e)) {
                    Some(before.clone())
                } else if self.s.repeat == RepeatMode::All {
                    self.s.order.last().cloned()
                } else {
                    None
                };
                self.s.play_when_ready = true;
                match target {
                    Some(entry) => self.load(entry, 0, actions),
                    None => {
                        self.s.position_ms = 0;
                        self.cut_listening();
                        match &self.active {
                            Some((load, _)) => actions.push(Action::Seek {
                                load_id: load.clone(),
                                position_ms: 0,
                            }),
                            None => self.resume(
                                self.s.current.clone().expect("index exists"),
                                0,
                                actions,
                            ),
                        }
                    }
                }
                Outcome::Applied
            }
            Command::SkipTo { entry_id } => {
                if !self.s.order.contains(&entry_id) {
                    return reject(ErrorCode::UnknownEntry);
                }
                self.s.play_when_ready = true;
                self.load(entry_id, 0, actions);
                Outcome::Applied
            }
            Command::ReplaceQueue {
                tracks,
                start_index,
                position_ms,
                context,
                play,
            } => {
                if tracks.is_empty() || start_index >= tracks.len() {
                    return reject(ErrorCode::InvalidCommand);
                }
                self.cancel_preload(actions);
                let carried = self
                    .current_index()
                    .map(|i| queue::carry(&mut self.s, i))
                    .unwrap_or_default();
                self.excluded.clear();
                self.consecutive_failures = 0;
                self.burst = None;
                self.s.continuation.queue_generation += 1;
                self.s.continuation.pending_request = None;
                self.s.continuation.waiting_to_advance = false;
                self.exhausted = None;
                self.s.entries = tracks
                    .into_iter()
                    .map(|t| self.entry(t, EntryOrigin::Context))
                    .collect();
                self.s.order = self.s.entries.iter().map(|e| e.entry_id.clone()).collect();
                self.s.manual.clear();
                self.s.context = context;
                self.s.last_error = None;
                let start = self.s.order[start_index].clone();
                self.s.current = Some(start.clone());
                self.insert_manual(carried, 0);
                if self.s.shuffle != ShuffleMode::Off {
                    self.reshuffle();
                }
                self.s.play_when_ready = play;
                self.load(start, position_ms, actions);
                Outcome::Applied
            }
            Command::PlayNext { tracks }
            | Command::Enqueue { tracks }
            | Command::Append { tracks } => {
                if tracks.is_empty() {
                    return reject(ErrorCode::InvalidCommand);
                }
                let origin = if matches!(env.command, Command::Append { .. }) {
                    EntryOrigin::Appended
                } else {
                    EntryOrigin::Manual
                };
                let new: Vec<Entry> = tracks.into_iter().map(|t| self.entry(t, origin)).collect();
                self.exhausted = None;
                let was_empty = self.s.current.is_none();
                match env.command {
                    Command::PlayNext { .. } => self.insert_manual(new, 0),
                    Command::Enqueue { .. } => {
                        let at = self.s.manual.len();
                        self.insert_manual(new, at)
                    }
                    _ => queue::append(&mut self.s, new),
                }
                if was_empty {
                    // A queue built by hand from nothing: the first entry becomes current, not playing.
                    self.s.current = self.s.order.first().cloned();
                    self.s.manual.retain(|m| Some(m) != self.s.current.as_ref());
                    self.s.playback = PlaybackState::Idle;
                }
                self.after_queue_change(actions);
                Outcome::Applied
            }
            Command::Move { entry_id, after } => {
                let Some(i) = self.current_index() else {
                    return reject(ErrorCode::EmptyQueue);
                };
                let Some(from) = self.s.order.iter().position(|e| *e == entry_id) else {
                    return reject(ErrorCode::UnknownEntry);
                };
                if from <= i
                    || after
                        .as_ref()
                        .is_some_and(|a| !self.s.order[i..].contains(a) || *a == entry_id)
                {
                    return reject(ErrorCode::InvalidCommand);
                }
                let moved = self.s.order.remove(from);
                let anchor = after
                    .clone()
                    .unwrap_or_else(|| self.s.current.clone().expect("index exists"));
                let to = self
                    .s
                    .order
                    .iter()
                    .position(|e| *e == anchor)
                    .expect("anchor exists")
                    + 1;
                self.s.order.insert(to, moved.clone());
                if self.s.shuffle == ShuffleMode::Off {
                    let li = self
                        .s
                        .entries
                        .iter()
                        .position(|e| e.entry_id == moved)
                        .expect("listed");
                    let entry = self.s.entries.remove(li);
                    let la = self
                        .s
                        .entries
                        .iter()
                        .position(|e| e.entry_id == anchor)
                        .expect("anchor listed")
                        + 1;
                    self.s.entries.insert(la, entry);
                }
                self.sync_manual();
                self.after_queue_change(actions);
                Outcome::Applied
            }
            Command::UndoQueued { entry_id } => {
                let Some(i) = self.current_index() else {
                    return Outcome::AlreadySatisfied;
                };
                if !self.s.order[i + 1..].contains(&entry_id) {
                    return Outcome::AlreadySatisfied;
                }
                if !matches!(
                    self.origin_of(&entry_id),
                    Some(EntryOrigin::Manual | EntryOrigin::Appended)
                ) {
                    return reject(ErrorCode::InvalidCommand);
                }
                self.remove(&[entry_id], actions);
                Outcome::Applied
            }
            Command::Remove { entry_ids } => {
                if entry_ids.is_empty() {
                    return reject(ErrorCode::InvalidCommand);
                }
                if entry_ids.iter().any(|e| !self.s.order.contains(e)) {
                    return reject(ErrorCode::UnknownEntry);
                }
                self.remove(&entry_ids, actions);
                Outcome::Applied
            }
            Command::SetShuffle { mode } => match mode {
                _ if mode == self.s.shuffle => Outcome::AlreadySatisfied,
                ShuffleMode::Classic | ShuffleMode::Smart => {
                    self.s.shuffle = mode;
                    self.reshuffle();
                    self.after_queue_change(actions);
                    Outcome::Applied
                }
                ShuffleMode::Off => {
                    self.s.shuffle = mode;
                    self.unshuffle();
                    self.after_queue_change(actions);
                    Outcome::Applied
                }
            },
            Command::SetRepeat { mode } => {
                self.s.repeat = mode;
                if mode == RepeatMode::All {
                    self.s.continuation.pending_request = None;
                    self.s.continuation.waiting_to_advance = false;
                }
                self.after_queue_change(actions);
                Outcome::Applied
            }
            Command::SetContinuation { enabled } => {
                if enabled == self.s.continuation.enabled {
                    return Outcome::AlreadySatisfied;
                }
                self.s.continuation.enabled = enabled;
                self.exhausted = None;
                if !enabled {
                    self.drop_upcoming_suggestions();
                    self.s.continuation.pending_request = None;
                    self.s.continuation.waiting_to_advance = false;
                }
                self.after_queue_change(actions);
                Outcome::Applied
            }
        }
    }

    // ── Player confirmations ───────────────────────────────────────────────

    fn player(&mut self, env: PlayerEventEnvelope, actions: &mut Vec<Action>) {
        if env.session_id != self.s.session_id || env.version > CONTRACT_VERSION {
            return;
        }
        if let Some(load) = &self.preview_load {
            if env.event.load_id() == load {
                match env.event {
                    PlayerEvent::Ended { .. } | PlayerEvent::Error { .. } => {
                        self.end_preview(actions)
                    }
                    PlayerEvent::Interrupted { .. } | PlayerEvent::Paused { .. } => {
                        self.s.play_when_ready = false;
                        self.end_preview(actions);
                    }
                    _ => {}
                }
            }
            return;
        }
        let active = self.active.as_ref().map(|(l, _)| l.clone());
        match env.event {
            PlayerEvent::Transitioned {
                to_load_id,
                from_load_id,
            } => {
                if from_load_id.is_some() && from_load_id != active
                    || self.preload.as_ref().map(|(l, _)| l) != Some(&to_load_id)
                {
                    return; // Already reconciled.
                }
                let Some((load, entry)) = self.preload.take() else {
                    return;
                };
                self.active = Some((load, entry.clone()));
                self.s.duration_ms = self.track_of(&entry).and_then(|t| t.duration_ms);
                self.begin_listening(&entry);
                self.enter(entry);
                self.s.playback = PlaybackState::Playing;
                self.after_queue_change(actions);
            }
            event if Some(event.load_id()) != active.as_ref() => {} // Callback of an obsolete load.
            PlayerEvent::Ready { duration_ms, .. } => {
                if duration_ms.is_some() {
                    self.s.duration_ms = duration_ms;
                }
                if self.s.playback == PlaybackState::Loading {
                    self.s.playback = if self.s.play_when_ready {
                        PlaybackState::Buffering
                    } else {
                        PlaybackState::Paused
                    };
                }
            }
            PlayerEvent::Playing { position_ms, .. } => {
                self.retries = 0;
                self.consecutive_failures = 0;
                self.s.position_ms = position_ms;
                self.s.playback = PlaybackState::Playing;
            }
            PlayerEvent::Paused { position_ms, .. } => {
                self.s.position_ms = position_ms;
                self.s.playback = PlaybackState::Paused;
            }
            PlayerEvent::Buffering { position_ms, .. } => {
                self.s.position_ms = position_ms;
                self.s.playback = PlaybackState::Buffering;
            }
            PlayerEvent::Progress { position_ms, .. } => self.s.position_ms = position_ms,
            PlayerEvent::Ended { .. } => {
                if self.s.repeat == RepeatMode::One {
                    let entry = self.s.current.clone().expect("active load has an entry");
                    self.load(entry, 0, actions);
                } else {
                    self.s.playback = PlaybackState::Ended;
                    self.advance(actions);
                }
            }
            PlayerEvent::Interrupted { reason, .. } => {
                self.s.playback = PlaybackState::Interrupted;
                self.s.play_when_ready = false;
                if reason == InterruptReason::EngineLost {
                    self.active = None;
                    self.preload = None;
                }
            }
            PlayerEvent::Error {
                code, retryable, ..
            } => {
                let entry = self.s.current.clone().expect("active load has an entry");
                // Offline there is nothing to wait for, but a copy on the device can take over.
                let retryable = match self.on_device {
                    Some(_) => code == ErrorCode::NetworkUnavailable && self.playable(&entry),
                    None => retryable,
                };
                if retryable && self.retries < self.rules.load_retries {
                    self.retries += 1;
                    self.load_keeping_retries(entry, self.s.position_ms, actions);
                } else {
                    self.s.last_error =
                        Some(ContractError::for_entry(code, entry.clone(), retryable));
                    // Repeat-all must stop if every entry fails to load, and a long queue well before.
                    self.consecutive_failures += 1;
                    let limit = self.rules.failures_in_a_row.min(self.s.order.len());
                    match self.next_target(&[]) {
                        Some(next) if self.consecutive_failures < limit => {
                            self.tell_skipped(&next, true, actions);
                            self.load(next, 0, actions)
                        }
                        // Nothing else is on the device: wait here, at the same second.
                        None if self.on_device.is_some() => {
                            self.strand(entry, self.s.position_ms, actions)
                        }
                        _ => {
                            self.stop(actions);
                            self.s.playback = PlaybackState::Failed;
                        }
                    }
                }
            }
        }
    }

    // ── Listening (#69) ────────────────────────────────────────────────────

    fn begin_listening(&mut self, entry: &EntryId) {
        self.meter = Some(Meter::new(entry.clone()));
        self.announced = false;
    }

    fn cut_listening(&mut self) {
        if let Some(meter) = &mut self.meter {
            meter.cut();
        }
    }

    /// Time heard of the active load. Previews, preloads and events of an older load never get here.
    fn measure(&mut self, env: &PlayerEventEnvelope, actions: &mut Vec<Action>) {
        if env.session_id != self.s.session_id || env.version > CONTRACT_VERSION {
            return;
        }
        let Some((load, entry)) = &self.active else {
            return;
        };
        if self.preview_load.is_some() || env.event.load_id() != load {
            return;
        }
        let entry = entry.clone();
        let Some(meter) = self.meter.as_mut() else {
            return;
        };
        let (position_ms, sounding) = match env.event {
            PlayerEvent::Playing { position_ms, .. } => (position_ms, true),
            PlayerEvent::Progress { position_ms, .. } => {
                (position_ms, self.s.playback == PlaybackState::Playing)
            }
            PlayerEvent::Paused { position_ms, .. }
            | PlayerEvent::Buffering { position_ms, .. } => (position_ms, false),
            PlayerEvent::Ready { .. } => return,
            _ => return meter.cut(),
        };
        meter.sample(position_ms, env.at_ms, sounding);
        let counts = meter.counts(self.s.duration_ms);
        let announce = sounding && !self.announced;
        self.announced |= sounding;
        if !announce && !counts {
            return; // Nearly every sample ends here: nothing is copied.
        }
        let (id, started_at_ms, listened_ms) = (
            meter.id(self.seed),
            meter.started_at_ms.unwrap_or(env.at_ms),
            meter.heard_ms,
        );
        let Some(track) = self.track_of(&entry).cloned() else {
            return;
        };
        if announce {
            actions.push(Action::NowPlaying {
                entry_id: entry.clone(),
                track: track.clone(),
            });
        }
        if counts {
            actions.push(Action::ReportListen {
                listen: Listen {
                    id,
                    account: self.s.account.clone(),
                    entry_id: entry,
                    track,
                    started_at_ms,
                    listened_ms,
                    duration_ms: self.s.duration_ms,
                },
            });
        }
    }

    // ── Continuation ───────────────────────────────────────────────────────

    fn suggestions(&mut self, batch: SuggestionBatch, actions: &mut Vec<Action>) {
        let c = &self.s.continuation;
        let fits = batch.version <= CONTRACT_VERSION
            && c.enabled
            && c.pending_request.as_deref() == Some(batch.request_id.as_str())
            && batch.account == self.s.account
            && batch.queue_generation == c.queue_generation
            && batch.context == self.s.context;
        if !fits {
            self.s.continuation.discarded_batches =
                self.s.continuation.discarded_batches.saturating_add(1);
            return;
        }
        self.s.continuation.pending_request = None;
        let mut known: HashSet<_> = self
            .s
            .entries
            .iter()
            .map(|e| (e.track.source, e.track.id.clone()))
            .collect();
        known.extend(self.excluded.iter().cloned());
        let fresh: Vec<Track> = batch
            .candidates
            .into_iter()
            .map(|c| c.track)
            .filter(|t| known.insert((t.source, t.id.clone())))
            .take(self.rules.batch_size as usize)
            .collect();
        if fresh.is_empty() {
            self.exhausted = Some(self.s.continuation.queue_generation);
            if self.s.continuation.waiting_to_advance {
                self.s.continuation.waiting_to_advance = false;
                self.finish(actions);
            }
            return;
        }
        let first = self.next_entry_id();
        for track in fresh {
            let entry = self.entry(track, EntryOrigin::Suggestion);
            self.s.order.push(entry.entry_id.clone());
            self.s.entries.push(entry);
        }
        if std::mem::take(&mut self.s.continuation.waiting_to_advance) {
            self.load(first, 0, actions);
        } else {
            self.after_queue_change(actions);
        }
    }

    fn maybe_request(&mut self, actions: &mut Vec<Action>) {
        let c = &self.s.continuation;
        let Some(i) = self.current_index() else {
            return;
        };
        let upcoming = self.s.order.len() - i - 1;
        if !c.enabled
            || self.on_device.is_some()
            || c.pending_request.is_some()
            || self.s.repeat == RepeatMode::All
            || self.exhausted == Some(c.queue_generation)
            || (upcoming >= self.rules.low_water && !c.waiting_to_advance)
        {
            return;
        }
        let request_id = format!("g{}-r{}", c.queue_generation, self.next_request);
        self.next_request += 1;
        let seeds_from = (i + 1 + upcoming).saturating_sub(self.rules.seeds_per_request);
        let seeds = self.s.order[seeds_from..]
            .iter()
            .filter_map(|id| self.track_of(id).cloned())
            .collect();
        self.s.continuation.pending_request = Some(request_id.clone());
        actions.push(Action::RequestSuggestions {
            request: SuggestionRequest {
                request_id,
                account: self.s.account.clone(),
                queue_generation: self.s.continuation.queue_generation,
                queue_revision: self.s.revision,
                context: self.s.context.clone(),
                seeds,
                count: self.rules.batch_size,
            },
        });
    }

    // ── Accounts and skips ─────────────────────────────────────────────────

    fn account_changed(&mut self, account: AccountKey, actions: &mut Vec<Action>) {
        if account == self.s.account {
            return;
        }
        self.stop(actions);
        self.burst = None;
        self.recent.clear();
        self.excluded.clear();
        self.s.account = account;
        self.meter = None;
        self.consecutive_failures = 0;
        self.s.entries = Vec::new();
        self.s.order = Vec::new();
        self.s.manual = Vec::new();
        self.s.current = None;
        self.s.context = None;
        self.s.position_ms = 0;
        self.s.duration_ms = None;
        self.s.last_error = None;
        self.s.continuation.queue_generation += 1;
        self.s.continuation.pending_request = None;
        self.s.continuation.waiting_to_advance = false;
        self.exhausted = None;
    }

    fn record_skip(&mut self, entry: EntryId, at: Millis) {
        let burst = self.burst.get_or_insert(Burst {
            skipped: Vec::new(),
            last_at: at,
        });
        if burst.skipped.len() == MAX_GROUPED_SKIPS {
            burst.skipped.remove(0);
        }
        burst.skipped.push(entry);
        burst.last_at = at;
    }

    fn settle_skips(&mut self, at: Millis, actions: &mut Vec<Action>) {
        if self
            .burst
            .as_ref()
            .is_some_and(|b| at.saturating_sub(b.last_at) >= self.rules.skip_window_ms)
        {
            let burst = self.burst.take().expect("checked");
            actions.push(Action::ReportSkips {
                skipped: burst.skipped,
                landed_on: self.s.current.clone(),
            });
        }
    }

    // ── Queue mechanics ────────────────────────────────────────────────────

    fn allocate_load(&mut self) -> LoadId {
        let id = LoadId(format!("l{}", self.next_load));
        self.next_load += 1;
        id
    }

    fn end_preview(&mut self, actions: &mut Vec<Action>) {
        if let Some(id) = self.s.current.clone() {
            self.resume(id, self.s.position_ms, actions);
        } else {
            self.stop(actions);
        }
    }

    /// Only the contiguous hand-picked run immediately after current has priority.
    fn sync_manual(&mut self) {
        self.s.manual.clear();
        let Some(i) = self.current_index() else {
            return;
        };
        let manual: HashSet<_> = self
            .s
            .entries
            .iter()
            .filter(|e| e.origin == EntryOrigin::Manual)
            .map(|e| &e.entry_id)
            .collect();
        self.s.manual.extend(
            self.s.order[i + 1..]
                .iter()
                .take_while(|id| manual.contains(id))
                .cloned(),
        );
    }

    fn drop_ids(&mut self, ids: &HashSet<EntryId>) {
        if ids.is_empty() {
            return;
        }
        self.s.entries.retain(|e| !ids.contains(&e.entry_id));
        self.s.order.retain(|id| !ids.contains(id));
        self.s.manual.retain(|id| !ids.contains(id));
    }

    fn drop_upcoming_suggestions(&mut self) {
        let Some(i) = self.current_index() else {
            return;
        };
        let upcoming: HashSet<_> = self.s.order[i + 1..].iter().collect();
        let drop = self
            .s
            .entries
            .iter()
            .filter(|e| e.origin == EntryOrigin::Suggestion && upcoming.contains(&e.entry_id))
            .map(|e| e.entry_id.clone())
            .collect();
        self.drop_ids(&drop);
        self.sync_manual();
    }

    fn remove(&mut self, ids: &[EntryId], actions: &mut Vec<Action>) {
        let removing_current = self.s.current.as_ref().is_some_and(|id| ids.contains(id));
        let next = removing_current.then(|| self.next_target(ids)).flatten();
        let drop = ids.iter().cloned().collect::<HashSet<_>>();
        for entry in &self.s.entries {
            if entry.origin == EntryOrigin::Suggestion && drop.contains(&entry.entry_id) {
                if self.excluded.len() == MAX_EXCLUSIONS {
                    self.excluded.pop_front();
                }
                self.excluded
                    .push_back((entry.track.source, entry.track.id.clone()));
            }
        }
        self.drop_ids(&drop);
        if removing_current {
            if let Some(next) = next {
                self.load(next, 0, actions);
                return;
            }
            self.stop(actions);
            self.s.current = self.s.order.first().cloned();
            self.s.position_ms = 0;
            self.s.duration_ms = self
                .s
                .current
                .as_ref()
                .and_then(|id| self.track_of(id))
                .and_then(|t| t.duration_ms);
            if self.s.current.is_none() {
                self.s.continuation.pending_request = None;
                self.s.continuation.queue_generation += 1;
                self.excluded.clear();
                self.s.context = None;
                self.burst = None;
            }
        }
        self.sync_manual();
        self.after_queue_change(actions);
    }

    fn advance(&mut self, actions: &mut Vec<Action>) {
        match self.next_target(&[]) {
            Some(next) => {
                self.tell_skipped(&next, false, actions);
                self.load(next, 0, actions)
            }
            None if self.on_device.is_some() && self.next_in_order(&[], false).is_some() => {
                let next = self.next_in_order(&[], false).expect("checked");
                self.strand(next, 0, actions)
            }
            None if self.on_device.is_none()
                && self.s.continuation.enabled
                && self.exhausted != Some(self.s.continuation.queue_generation) =>
            {
                // Next on the last entry: play the first suggestion as soon as it arrives.
                self.s.continuation.waiting_to_advance = true;
                self.maybe_request(actions);
            }
            None => self.finish(actions),
        }
    }

    fn finish(&mut self, actions: &mut Vec<Action>) {
        self.stop(actions);
        self.s.playback = PlaybackState::Ended;
    }

    /// The entry after the current one that can play, skipping `leaving` (entries about to be removed).
    fn next_target(&self, leaving: &[EntryId]) -> Option<EntryId> {
        self.next_in_order(leaving, true)
    }

    fn next_in_order(&self, leaving: &[EntryId], playable: bool) -> Option<EntryId> {
        let i = self.current_index()?;
        let fits = |e: &&EntryId| !leaving.contains(e) && (!playable || self.playable(e));
        let after = self.s.order[i + 1..].iter().find(fits).cloned();
        after.or_else(|| {
            (self.s.repeat == RepeatMode::All)
                .then(|| self.s.order.iter().find(fits).cloned())
                .flatten()
        })
    }

    // ── Without a connection (#70) ─────────────────────────────────────────

    fn device(&mut self, online: bool, available: Vec<TrackRef>, actions: &mut Vec<Action>) {
        let before = self.on_device.is_some();
        self.on_device = (!online).then(|| available.into_iter().collect());
        if online && !before {
            return;
        }
        // Back online: ask for what could not be asked. Offline: the prepared song may not be the next one.
        self.after_queue_change(actions);
    }

    /// Whether an entry can start now: any, or offline only those the device keeps whole.
    fn playable(&self, id: &EntryId) -> bool {
        self.on_device.as_ref().is_none_or(|here| {
            self.track_of(id)
                .is_some_and(|t| here.contains(&t.reference()))
        })
    }

    /// Say how many songs were passed over to reach `target`, `failed` one included.
    fn tell_skipped(&self, target: &EntryId, failed: bool, actions: &mut Vec<Action>) {
        let (Some(_), Some(from)) = (&self.on_device, self.current_index()) else {
            return;
        };
        let to = self
            .s
            .order
            .iter()
            .position(|e| e == target)
            .unwrap_or(from);
        let steps = if to > from {
            to - from
        } else {
            self.s.order.len() - from + to
        };
        let skipped = steps - usize::from(!failed);
        if skipped > 0 {
            actions.push(Action::SkippedOffline {
                skipped: skipped as u32,
            });
        }
    }

    /// Nothing left can play: stop at `entry`, ready for Play when the connection returns.
    fn strand(&mut self, entry: EntryId, position_ms: Millis, actions: &mut Vec<Action>) {
        self.stop(actions);
        if self.s.current.as_ref() != Some(&entry) {
            self.enter(entry.clone());
            self.s.duration_ms = self.track_of(&entry).and_then(|t| t.duration_ms);
        }
        self.s.position_ms = position_ms;
        self.s.playback = PlaybackState::Failed;
        self.s.last_error = Some(ContractError::for_entry(
            ErrorCode::NetworkUnavailable,
            entry,
            true,
        ));
    }

    /// Play an entry anew: another listen, even of the same song.
    fn load(&mut self, entry: EntryId, position_ms: Millis, actions: &mut Vec<Action>) {
        self.begin_listening(&entry);
        self.retries = 0;
        self.load_keeping_retries(entry, position_ms, actions);
    }

    /// Load the current entry again where it was (after a preview, a restart or a lost engine): the same listen.
    fn resume(&mut self, entry: EntryId, position_ms: Millis, actions: &mut Vec<Action>) {
        if self.meter.as_ref().is_none_or(|m| m.entry_id != entry) {
            self.begin_listening(&entry);
        }
        self.cut_listening();
        self.retries = 0;
        self.load_keeping_retries(entry, position_ms, actions);
    }

    fn load_keeping_retries(
        &mut self,
        entry: EntryId,
        position_ms: Millis,
        actions: &mut Vec<Action>,
    ) {
        // A load of the preloaded entry keeps its load id: the engine switches to the buffer it already has.
        let load_id = match self.preload.take() {
            Some((load_id, preloaded)) if preloaded == entry && self.retries == 0 => load_id,
            other => {
                self.preload = other;
                self.cancel_preload(actions);
                self.allocate_load()
            }
        };
        let track = self
            .track_of(&entry)
            .cloned()
            .expect("loaded entries exist");
        self.enter(entry.clone());
        self.s.position_ms = position_ms;
        self.s.duration_ms = track.duration_ms;
        self.s.playback = PlaybackState::Loading;
        self.active = Some((load_id.clone(), entry.clone()));
        actions.push(Action::Load {
            entry_id: entry,
            load_id,
            track,
            position_ms,
            play: self.s.play_when_ready,
        });
        self.after_queue_change(actions);
    }

    /// Make `entry` current: consume it from the manual run and drop old played suggestions.
    fn enter(&mut self, entry: EntryId) {
        self.preview_load = None;
        self.s.preview = None;
        self.s.continuation.waiting_to_advance = false;
        self.s.current = Some(entry);
        self.sync_manual();
        self.s.position_ms = 0;
        self.trim_played_suggestions();
    }

    fn trim_played_suggestions(&mut self) {
        let Some(i) = self.current_index() else {
            return;
        };
        if i <= self.rules.played_suggestions_kept {
            return;
        }
        let suggestions: HashSet<_> = self
            .s
            .entries
            .iter()
            .filter(|e| e.origin == EntryOrigin::Suggestion)
            .map(|e| &e.entry_id)
            .collect();
        let drop: HashSet<_> = self.s.order[..i]
            .iter()
            .rev()
            .filter(|id| suggestions.contains(id))
            .skip(self.rules.played_suggestions_kept)
            .cloned()
            .collect();
        self.drop_ids(&drop);
    }

    fn after_queue_change(&mut self, actions: &mut Vec<Action>) {
        // A queue edit can satisfy an outstanding Next before the server replies.
        if self.s.continuation.waiting_to_advance && self.next_target(&[]).is_some() {
            self.advance(actions);
            return;
        }
        self.maybe_request(actions);
        self.refresh_preload(actions);
    }

    fn refresh_preload(&mut self, actions: &mut Vec<Action>) {
        if !self.s.capabilities.gapless_preload
            || self.active.is_none()
            || self.s.repeat == RepeatMode::One
        {
            self.cancel_preload(actions);
            return;
        }
        let target = self.next_target(&[]);
        if self.preload.as_ref().map(|(_, e)| e) == target.as_ref() {
            return;
        }
        self.cancel_preload(actions);
        if let Some(entry) = target {
            let load_id = self.allocate_load();
            let track = self
                .track_of(&entry)
                .cloned()
                .expect("queued entries exist");
            self.preload = Some((load_id.clone(), entry.clone()));
            actions.push(Action::Preload {
                entry_id: entry,
                load_id,
                track,
            });
        }
    }

    fn cancel_preload(&mut self, actions: &mut Vec<Action>) {
        if let Some((load_id, _)) = self.preload.take() {
            actions.push(Action::CancelPreload { load_id });
        }
    }

    fn stop(&mut self, actions: &mut Vec<Action>) {
        self.cancel_preload(actions);
        self.s.continuation.waiting_to_advance = false;
        self.s.preview = None;
        if self.active.take().is_some() || self.preview_load.take().is_some() {
            actions.push(Action::Stop);
        }
        self.s.play_when_ready = false;
        self.s.playback = PlaybackState::Idle;
    }

    fn insert_manual(&mut self, new: Vec<Entry>, run_offset: usize) {
        if new.is_empty() {
            return;
        }
        let ids: Vec<EntryId> = new.iter().map(|e| e.entry_id.clone()).collect();
        match self.current_index() {
            Some(i) => {
                let at = i + 1 + run_offset;
                self.s.order.splice(at..at, ids.iter().cloned());
                // In the list, a manual entry goes after the current entry and the manual entries before it.
                let anchor = if run_offset == 0 {
                    self.s.current.clone()
                } else {
                    self.s.manual.get(run_offset - 1).cloned()
                };
                let li = anchor
                    .and_then(|a| self.s.entries.iter().position(|e| e.entry_id == a))
                    .map_or(self.s.entries.len(), |p| p + 1);
                self.s.entries.splice(li..li, new);
                self.s.manual.splice(run_offset..run_offset, ids);
            }
            None => {
                self.s.order.extend(ids.iter().cloned());
                self.s.entries.extend(new);
                self.s.manual.extend(ids);
            }
        }
    }

    fn reshuffle(&mut self) {
        let Some(i) = self.current_index() else {
            return;
        };
        self.shuffle_round += 1;
        let mut rng =
            SplitMix64::new(self.seed ^ self.shuffle_round.wrapping_mul(0xA24B_AED4_963E_E407));
        queue::shuffle(&mut self.s, i, &mut rng);
    }

    /// Back to list order from the current entry, keeping the pending manual run right after it.
    fn unshuffle(&mut self) {
        let Some(current) = self.s.current.clone() else {
            self.s.order = self.s.entries.iter().map(|e| e.entry_id.clone()).collect();
            return;
        };
        let manual: HashSet<_> = self.s.manual.iter().collect();
        let mut order: Vec<EntryId> = self
            .s
            .entries
            .iter()
            .map(|e| e.entry_id.clone())
            .filter(|e| !manual.contains(e))
            .collect();
        let at = order
            .iter()
            .position(|e| *e == current)
            .expect("current listed")
            + 1;
        order.splice(at..at, self.s.manual.iter().cloned());
        self.s.order = order;
        self.trim_played_suggestions();
    }

    fn entry(&mut self, track: Track, origin: EntryOrigin) -> Entry {
        let entry_id = self.next_entry_id();
        self.next_entry += 1;
        Entry {
            entry_id,
            track,
            origin,
        }
    }

    fn next_entry_id(&self) -> EntryId {
        EntryId(format!("e{}", self.next_entry))
    }

    fn current_index(&self) -> Option<usize> {
        let current = self.s.current.as_ref()?;
        self.s.order.iter().position(|e| e == current)
    }

    fn track_of(&self, id: &EntryId) -> Option<&Track> {
        self.s
            .entries
            .iter()
            .find(|e| e.entry_id == *id)
            .map(|e| &e.track)
    }

    fn origin_of(&self, id: &EntryId) -> Option<EntryOrigin> {
        self.s
            .entries
            .iter()
            .find(|e| e.entry_id == *id)
            .map(|e| e.origin)
    }
}
