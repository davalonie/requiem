//! A simulated player for contract tests and platform examples (#61).
//!
//! It executes Core's actions the way an engine would and answers with player events: immediate
//! confirmations for loads and transport, progress when time advances, automatic gapless transitions to a
//! preloaded entry, scripted load failures and a lost engine. Events a real engine would send late can be
//! held back with [`SimPlayer::hold`] and released with [`SimPlayer::release`].

use std::collections::BTreeMap;

use requiem_contract::{
    Action, CONTRACT_VERSION, ErrorCode, InterruptReason, LoadId, Millis, PlayerEvent,
    PlayerEventEnvelope, SessionId,
};

/// Scripted behaviour for a track id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behaviour {
    Plays,
    FailsToLoad { code: ErrorCode, retryable: bool },
}

#[derive(Debug, Clone)]
struct Loaded {
    load_id: LoadId,
    track_id: String,
    duration_ms: Millis,
    position_ms: Millis,
}

#[derive(Debug, Clone)]
pub struct SimPlayer {
    session_id: SessionId,
    pub now_ms: Millis,
    behaviours: BTreeMap<String, Behaviour>,
    current: Option<Loaded>,
    preloaded: Option<Loaded>,
    playing: bool,
    held: Vec<PlayerEvent>,
    holding: bool,
    /// Every action received, for assertions.
    pub log: Vec<Action>,
}

impl SimPlayer {
    pub fn new(session_id: SessionId, now_ms: Millis) -> Self {
        Self {
            session_id,
            now_ms,
            behaviours: BTreeMap::new(),
            current: None,
            preloaded: None,
            playing: false,
            held: Vec::new(),
            holding: false,
            log: Vec::new(),
        }
    }

    pub fn script(&mut self, track_id: &str, behaviour: Behaviour) {
        self.behaviours.insert(track_id.to_owned(), behaviour);
    }

    pub fn current_load(&self) -> Option<&LoadId> {
        self.current.as_ref().map(|l| &l.load_id)
    }

    /// Keep the next events instead of delivering them, as a slow engine thread would.
    pub fn hold(&mut self) {
        self.holding = true;
    }

    pub fn release(&mut self) -> Vec<PlayerEventEnvelope> {
        self.holding = false;
        let events = std::mem::take(&mut self.held);
        events.into_iter().map(|e| self.envelope(e)).collect()
    }

    pub fn apply(&mut self, actions: &[Action]) -> Vec<PlayerEventEnvelope> {
        let mut events = Vec::new();
        for action in actions {
            self.log.push(action.clone());
            match action {
                Action::Load {
                    load_id,
                    track,
                    position_ms,
                    play,
                    ..
                } => {
                    if let Some(Behaviour::FailsToLoad { code, retryable }) =
                        self.behaviours.get(&track.id).copied()
                    {
                        self.current = None;
                        self.playing = false;
                        events.push(PlayerEvent::Error {
                            load_id: load_id.clone(),
                            code,
                            retryable,
                        });
                        continue;
                    }
                    if let Some(preloaded) = self.preloaded.take_if(|p| p.load_id == *load_id) {
                        // Switch to the buffer prepared by Preload.
                        self.current = Some(Loaded {
                            position_ms: *position_ms,
                            ..preloaded
                        });
                        self.playing = *play;
                        events.push(PlayerEvent::Ready {
                            load_id: load_id.clone(),
                            duration_ms: track.duration_ms,
                        });
                        if *play {
                            events.push(PlayerEvent::Playing {
                                load_id: load_id.clone(),
                                position_ms: *position_ms,
                            });
                        }
                        continue;
                    }
                    let duration_ms = track.duration_ms.unwrap_or(180_000);
                    self.current = Some(Loaded {
                        load_id: load_id.clone(),
                        track_id: track.id.clone(),
                        duration_ms,
                        position_ms: *position_ms,
                    });
                    self.playing = *play;
                    events.push(PlayerEvent::Ready {
                        load_id: load_id.clone(),
                        duration_ms: Some(duration_ms),
                    });
                    if *play {
                        events.push(PlayerEvent::Playing {
                            load_id: load_id.clone(),
                            position_ms: *position_ms,
                        });
                    }
                }
                Action::Preview {
                    load_id,
                    track,
                    limit_ms,
                } => {
                    self.current = Some(Loaded {
                        load_id: load_id.clone(),
                        track_id: track.id.clone(),
                        duration_ms: track.duration_ms.unwrap_or(*limit_ms).min(*limit_ms),
                        position_ms: 0,
                    });
                    self.playing = true;
                    events.push(PlayerEvent::Playing {
                        load_id: load_id.clone(),
                        position_ms: 0,
                    });
                }
                Action::Preload { load_id, track, .. } => {
                    self.preloaded = Some(Loaded {
                        load_id: load_id.clone(),
                        track_id: track.id.clone(),
                        duration_ms: track.duration_ms.unwrap_or(180_000),
                        position_ms: 0,
                    });
                }
                Action::CancelPreload { load_id } => {
                    if self
                        .preloaded
                        .as_ref()
                        .is_some_and(|p| p.load_id == *load_id)
                    {
                        self.preloaded = None;
                    }
                }
                Action::Play { load_id } => {
                    if let Some(l) = self.current.as_ref().filter(|l| l.load_id == *load_id) {
                        self.playing = true;
                        events.push(PlayerEvent::Playing {
                            load_id: load_id.clone(),
                            position_ms: l.position_ms,
                        });
                    }
                }
                Action::Pause { load_id } => {
                    if let Some(l) = self.current.as_ref().filter(|l| l.load_id == *load_id) {
                        self.playing = false;
                        events.push(PlayerEvent::Paused {
                            load_id: load_id.clone(),
                            position_ms: l.position_ms,
                        });
                    }
                }
                Action::Seek {
                    load_id,
                    position_ms,
                } => {
                    if let Some(l) = self.current.as_mut().filter(|l| l.load_id == *load_id) {
                        l.position_ms = *position_ms;
                        events.push(PlayerEvent::Progress {
                            load_id: load_id.clone(),
                            position_ms: *position_ms,
                        });
                    }
                }
                Action::Stop => {
                    self.current = None;
                    self.preloaded = None;
                    self.playing = false;
                }
                Action::RequestSuggestions { .. }
                | Action::ReportSkips { .. }
                | Action::NowPlaying { .. }
                | Action::SkippedOffline { .. }
                | Action::ReportListen { .. } => {}
            }
        }
        self.deliver(events)
    }

    /// Let time pass while playing: progress, then an end or a gapless transition.
    pub fn advance(&mut self, ms: Millis) -> Vec<PlayerEventEnvelope> {
        self.now_ms += ms;
        let mut events = Vec::new();
        if let (true, Some(current)) = (self.playing, self.current.as_mut()) {
            current.position_ms = (current.position_ms + ms).min(current.duration_ms);
            if current.position_ms < current.duration_ms {
                events.push(PlayerEvent::Progress {
                    load_id: current.load_id.clone(),
                    position_ms: current.position_ms,
                });
            } else if let Some(next) = self.preloaded.take() {
                let from = current.load_id.clone();
                events.push(PlayerEvent::Transitioned {
                    from_load_id: Some(from),
                    to_load_id: next.load_id.clone(),
                });
                events.push(PlayerEvent::Playing {
                    load_id: next.load_id.clone(),
                    position_ms: 0,
                });
                self.current = Some(next);
            } else {
                events.push(PlayerEvent::Ended {
                    load_id: current.load_id.clone(),
                });
                self.playing = false;
            }
        }
        self.deliver(events)
    }

    /// The engine dies (process killed, Bluetooth stack reset): the session must load again.
    pub fn lose_engine(&mut self) -> Vec<PlayerEventEnvelope> {
        let Some(current) = self.current.take() else {
            return Vec::new();
        };
        self.preloaded = None;
        self.playing = false;
        self.deliver(vec![PlayerEvent::Interrupted {
            load_id: current.load_id,
            reason: InterruptReason::EngineLost,
        }])
    }

    pub fn playing_track(&self) -> Option<&str> {
        self.current
            .as_ref()
            .filter(|_| self.playing)
            .map(|l| l.track_id.as_str())
    }

    fn deliver(&mut self, events: Vec<PlayerEvent>) -> Vec<PlayerEventEnvelope> {
        if self.holding {
            self.held.extend(events);
            return Vec::new();
        }
        events.into_iter().map(|e| self.envelope(e)).collect()
    }

    fn envelope(&self, event: PlayerEvent) -> PlayerEventEnvelope {
        PlayerEventEnvelope {
            version: CONTRACT_VERSION,
            session_id: self.session_id.clone(),
            at_ms: self.now_ms,
            entry_id: None,
            event,
        }
    }
}
