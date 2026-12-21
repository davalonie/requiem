//! One playback session: inputs in, logical state plus actions out (#62).

use std::collections::VecDeque;

use requiem_contract::{
    AccountKey, Ack, Action, CONTRACT_VERSION, Capabilities, Command, CommandEnvelope, CommandId,
    ContinuationState, ContractError, Entry, EntryId, EntryOrigin, ErrorCode, Input,
    InterruptReason, LoadId, Millis, Outcome, PlaybackState, PlayerEvent, PlayerEventEnvelope,
    RepeatMode, SessionId, ShuffleMode, Snapshot, SuggestionBatch, SuggestionRequest, Track,
};
use serde::{Deserialize, Serialize};

use crate::rng::SplitMix64;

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
    active: Option<(LoadId, EntryId)>,
    preload: Option<(LoadId, EntryId)>,
    retries: u8,
    recent: VecDeque<(CommandId, Outcome)>,
    burst: Option<Burst>,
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
            active: None,
            preload: None,
            retries: 0,
            recent: VecDeque::new(),
            burst: None,
            exhausted: None,
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.s
    }

    /// State to persist. Restoring it never starts audio by itself.
    pub fn save(&self) -> Saved {
        Saved {
            schema: SAVED_SCHEMA,
            snapshot: self.s.clone(),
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
        if saved.schema != SAVED_SCHEMA || saved.snapshot.version > CONTRACT_VERSION {
            return Err(ContractError::new(ErrorCode::RestoreInvalid));
        }
        let s = &saved.snapshot;
        let ids: std::collections::HashSet<&EntryId> =
            s.entries.iter().map(|e| &e.entry_id).collect();
        let order_ids: std::collections::HashSet<&EntryId> = s.order.iter().collect();
        let valid = ids.len() == s.entries.len()
            && order_ids.len() == s.order.len()
            && ids == order_ids
            && s.current.as_ref().is_none_or(|c| ids.contains(c))
            && s.manual
                .iter()
                .all(|m| ids.contains(m) && Some(m) != s.current.as_ref());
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
        session.s = saved.snapshot;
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
        Ok(session)
    }

    pub fn handle(&mut self, input: Input) -> Output {
        let before = self.s.clone();
        let mut out = Output::default();
        let at = match &input {
            Input::Command { envelope } => envelope.at_ms,
            Input::Player { envelope } => envelope.at_ms,
            Input::Suggestions { at_ms, .. }
            | Input::Tick { at_ms }
            | Input::AccountChanged { at_ms, .. } => *at_ms,
        };
        self.settle_skips(at, &mut out.actions);
        match input {
            Input::Command { envelope } => out.ack = Some(self.command(envelope, &mut out.actions)),
            Input::Player { envelope } => self.player(envelope, &mut out.actions),
            Input::Suggestions { batch, .. } => self.suggestions(batch, &mut out.actions),
            Input::Tick { .. } => {}
            Input::AccountChanged { account, .. } => {
                self.account_changed(account, &mut out.actions)
            }
        }
        if logical(&before) != logical(&self.s) {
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
            Command::Play => {
                let Some(current) = self.s.current.clone() else {
                    return reject(ErrorCode::EmptyQueue);
                };
                self.s.play_when_ready = true;
                match &self.active {
                    Some((load, _)) => actions.push(Action::Play {
                        load_id: load.clone(),
                    }),
                    None => self.load(current, self.s.position_ms, actions),
                }
                Outcome::Applied
            }
            Command::Pause => {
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
                let target = if self.s.position_ms > self.rules.previous_restart_ms {
                    None
                } else if i > 0 {
                    Some(self.s.order[i - 1].clone())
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
                        match &self.active {
                            Some((load, _)) => actions.push(Action::Seek {
                                load_id: load.clone(),
                                position_ms: 0,
                            }),
                            None => {
                                self.load(self.s.current.clone().expect("index exists"), 0, actions)
                            }
                        }
                    }
                }
                Outcome::Applied
            }
            Command::SkipTo { entry_id } => {
                if !self.s.order.contains(&entry_id) {
                    return reject(ErrorCode::UnknownEntry);
                }
                self.s.manual.retain(|m| *m != entry_id);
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
                if self.s.shuffle == ShuffleMode::Classic {
                    self.s.current = Some(start.clone());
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
                let new: Vec<Entry> = tracks
                    .into_iter()
                    .map(|t| self.entry(t, EntryOrigin::Manual))
                    .collect();
                let ids: Vec<EntryId> = new.iter().map(|e| e.entry_id.clone()).collect();
                let was_empty = self.s.current.is_none();
                match env.command {
                    Command::PlayNext { .. } => self.insert_manual(new, 0),
                    Command::Enqueue { .. } => {
                        let at = self.s.manual.len();
                        self.insert_manual(new, at)
                    }
                    _ => {
                        self.s.entries.extend(new);
                        self.s.order.extend(ids.iter().cloned());
                    }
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
                        .is_some_and(|a| !self.s.order.contains(a) || *a == entry_id)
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
                if let Some(li) = self.s.entries.iter().position(|e| e.entry_id == moved) {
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
                // A manual entry keeps its priority only while it stays inside the manual run.
                let run_end = i + 1 + self.s.manual.len();
                if self.s.manual.contains(&moved) && to >= run_end {
                    self.s.manual.retain(|m| *m != moved);
                }
                let upcoming = self.s.order[i + 1..].to_vec();
                self.s
                    .manual
                    .sort_by_key(|m| upcoming.iter().position(|e| e == m));
                self.after_queue_change(actions);
                Outcome::Applied
            }
            Command::Remove { entry_ids } => {
                if entry_ids.iter().any(|e| !self.s.order.contains(e)) {
                    return reject(ErrorCode::UnknownEntry);
                }
                let removing_current = self
                    .s
                    .current
                    .as_ref()
                    .is_some_and(|c| entry_ids.contains(c));
                let follower = if removing_current {
                    self.next_target(&entry_ids)
                } else {
                    None
                };
                self.s.entries.retain(|e| !entry_ids.contains(&e.entry_id));
                self.s.order.retain(|e| !entry_ids.contains(e));
                self.s.manual.retain(|e| !entry_ids.contains(e));
                if removing_current {
                    match follower {
                        Some(next) => self.load(next, 0, actions),
                        None => {
                            self.stop(actions);
                            self.s.current = self.s.order.first().cloned();
                        }
                    }
                } else {
                    self.after_queue_change(actions);
                }
                Outcome::Applied
            }
            Command::SetShuffle { mode } => match mode {
                ShuffleMode::Smart => reject(ErrorCode::Unsupported),
                _ if mode == self.s.shuffle => Outcome::AlreadySatisfied,
                ShuffleMode::Classic => {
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
                self.after_queue_change(actions);
                Outcome::Applied
            }
            Command::SetContinuation { enabled } => {
                self.s.continuation.enabled = enabled;
                if !enabled {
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
        let active = self.active.as_ref().map(|(l, _)| l.clone());
        match env.event {
            PlayerEvent::Transitioned { to_load_id, .. } => {
                if Some(&to_load_id) == active.as_ref() {
                    return; // Already reconciled.
                }
                let Some((load, entry)) = self.preload.take().filter(|(l, _)| *l == to_load_id)
                else {
                    return;
                };
                self.active = Some((load, entry.clone()));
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
                if retryable && self.retries < self.rules.load_retries {
                    self.retries += 1;
                    self.load_keeping_retries(entry, self.s.position_ms, actions);
                } else {
                    self.s.last_error =
                        Some(ContractError::for_entry(code, entry.clone(), retryable));
                    match self.next_target(&[]) {
                        Some(next) => self.load(next, 0, actions),
                        None => {
                            self.active = None;
                            self.s.playback = PlaybackState::Failed;
                        }
                    }
                }
            }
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
            self.s.continuation.discarded_batches += 1;
            return;
        }
        self.s.continuation.pending_request = None;
        let known: Vec<(requiem_contract::Source, String)> = self
            .s
            .entries
            .iter()
            .map(|e| (e.track.source, e.track.id.clone()))
            .collect();
        let fresh: Vec<Track> = batch
            .candidates
            .into_iter()
            .map(|c| c.track)
            .filter(|t| !known.contains(&(t.source, t.id.clone())))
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
        self.s.account = account;
        self.s.entries.clear();
        self.s.order.clear();
        self.s.manual.clear();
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
        burst.skipped.push(entry);
        burst.last_at = at;
    }

    fn settle_skips(&mut self, at: Millis, actions: &mut Vec<Action>) {
        if self
            .burst
            .as_ref()
            .is_some_and(|b| at >= b.last_at + self.rules.skip_window_ms)
        {
            let burst = self.burst.take().expect("checked");
            actions.push(Action::ReportSkips {
                skipped: burst.skipped,
                landed_on: self.s.current.clone(),
            });
        }
    }

    // ── Queue mechanics ────────────────────────────────────────────────────

    fn advance(&mut self, actions: &mut Vec<Action>) {
        match self.next_target(&[]) {
            Some(next) => self.load(next, 0, actions),
            None if self.s.continuation.enabled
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

    /// The entry after the current one, skipping `leaving` (entries about to be removed).
    fn next_target(&self, leaving: &[EntryId]) -> Option<EntryId> {
        let i = self.current_index()?;
        let after = self.s.order[i + 1..]
            .iter()
            .find(|e| !leaving.contains(e))
            .cloned();
        after.or_else(|| {
            (self.s.repeat == RepeatMode::All)
                .then(|| self.s.order.iter().find(|e| !leaving.contains(e)).cloned())
                .flatten()
        })
    }

    fn load(&mut self, entry: EntryId, position_ms: Millis, actions: &mut Vec<Action>) {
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
                let load_id = LoadId(format!("l{}", self.next_load));
                self.next_load += 1;
                load_id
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
        self.s.manual.retain(|m| *m != entry);
        self.s.current = Some(entry);
        self.s.position_ms = 0;
        self.trim_played_suggestions();
    }

    fn trim_played_suggestions(&mut self) {
        let Some(i) = self.current_index() else {
            return;
        };
        let played: Vec<EntryId> = self.s.order[..i]
            .iter()
            .filter(|id| self.origin_of(id) == Some(EntryOrigin::Suggestion))
            .cloned()
            .collect();
        if played.len() > self.rules.played_suggestions_kept {
            let drop = &played[..played.len() - self.rules.played_suggestions_kept];
            self.s.order.retain(|e| !drop.contains(e));
            self.s.entries.retain(|e| !drop.contains(&e.entry_id));
        }
    }

    fn after_queue_change(&mut self, actions: &mut Vec<Action>) {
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
            let load_id = LoadId(format!("l{}", self.next_load));
            self.next_load += 1;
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
        if self.active.take().is_some() {
            actions.push(Action::Stop);
        }
        self.s.play_when_ready = false;
        self.s.playback = PlaybackState::Idle;
    }

    fn insert_manual(&mut self, new: Vec<Entry>, run_offset: usize) {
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

    /// Classic shuffle: played entries and the current one keep their place, the manual run follows in
    /// its order, and the rest is shuffled with the session seed and a round counter.
    fn reshuffle(&mut self) {
        let Some(i) = self.current_index() else {
            return;
        };
        let manual = self.s.manual.clone();
        let mut rest: Vec<EntryId> = self.s.order[i + 1..]
            .iter()
            .filter(|e| !manual.contains(e))
            .cloned()
            .collect();
        self.shuffle_round += 1;
        SplitMix64::new(self.seed ^ self.shuffle_round.wrapping_mul(0xA24B_AED4_963E_E407))
            .shuffle(&mut rest);
        self.s.order.truncate(i + 1);
        self.s.order.extend(manual);
        self.s.order.extend(rest);
    }

    /// Back to list order from the current entry, keeping the pending manual run right after it.
    fn unshuffle(&mut self) {
        let Some(current) = self.s.current.clone() else {
            self.s.order = self.s.entries.iter().map(|e| e.entry_id.clone()).collect();
            return;
        };
        let manual = self.s.manual.clone();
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
        order.splice(at..at, manual);
        self.s.order = order;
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

/// The snapshot without the fields that change every second: they do not raise the revision.
fn logical(s: &Snapshot) -> Snapshot {
    let mut copy = s.clone();
    copy.position_ms = 0;
    copy.duration_ms = None;
    copy.continuation.discarded_batches = 0;
    copy.revision = 0;
    copy
}
