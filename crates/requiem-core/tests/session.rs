//! Playback rules of #59, #61 and #63 against the simulated player.

use requiem_contract::*;
use requiem_core::sim::{Behaviour, SimPlayer};
use requiem_core::{Config, Output, Rules, Session};

fn track(id: &str, artist: &str, seconds: u64) -> Track {
    Track {
        source: Source::Navidrome,
        id: id.into(),
        title: id.to_uppercase(),
        artist: artist.into(),
        album: None,
        duration_ms: Some(seconds * 1000),
    }
}

struct Harness {
    core: Session,
    player: SimPlayer,
    commands: u32,
    /// Every Load the core asked for, as (entry, track id).
    loads: Vec<(EntryId, String)>,
    requests: Vec<SuggestionRequest>,
    skips: Vec<Vec<EntryId>>,
}

impl Harness {
    fn new(gapless: bool) -> Self {
        let config = Config {
            session_id: SessionId::new("s1"),
            account: AccountKey::new("acct-a"),
            seed: 42,
            capabilities: Capabilities {
                gapless_preload: gapless,
                ..Capabilities::default()
            },
            rules: Rules::default(),
        };
        Self {
            core: Session::new(config),
            player: SimPlayer::new(SessionId::new("s1"), 0),
            commands: 0,
            loads: Vec::new(),
            requests: Vec::new(),
            skips: Vec::new(),
        }
    }

    fn feed(&mut self, input: Input) -> Output {
        let out = self.core.handle(input);
        for action in &out.actions {
            match action {
                Action::Load {
                    entry_id, track, ..
                } => self.loads.push((entry_id.clone(), track.id.clone())),
                Action::RequestSuggestions { request } => self.requests.push(request.clone()),
                Action::ReportSkips { skipped, .. } => self.skips.push(skipped.clone()),
                _ => {}
            }
        }
        let events = self.player.apply(&out.actions);
        for event in events {
            self.feed(Input::Player { envelope: event });
        }
        out
    }

    fn command_from(&mut self, origin: Origin, command: Command) -> Ack {
        self.commands += 1;
        let envelope = CommandEnvelope {
            version: CONTRACT_VERSION,
            session_id: SessionId::new("s1"),
            command_id: CommandId(format!("c{}", self.commands)),
            origin,
            base_revision: None,
            at_ms: self.player.now_ms,
            command,
        };
        self.feed(Input::Command { envelope }).ack.unwrap()
    }

    fn command(&mut self, command: Command) -> Ack {
        self.command_from(Origin::Ui, command)
    }

    fn wait(&mut self, ms: u64) {
        for event in self.player.advance(ms) {
            self.feed(Input::Player { envelope: event });
        }
        let at_ms = self.player.now_ms;
        self.feed(Input::Tick { at_ms });
    }

    fn current_track(&self) -> Option<String> {
        let s = self.core.snapshot();
        let current = s.current.as_ref()?;
        s.entries
            .iter()
            .find(|e| e.entry_id == *current)
            .map(|e| e.track.id.clone())
    }

    fn order_tracks(&self) -> Vec<String> {
        let s = self.core.snapshot();
        s.order
            .iter()
            .map(|id| {
                s.entries
                    .iter()
                    .find(|e| e.entry_id == *id)
                    .unwrap()
                    .track
                    .id
                    .clone()
            })
            .collect()
    }

    fn answer(&mut self, request: &SuggestionRequest, ids: &[&str]) -> Output {
        let batch = SuggestionBatch {
            version: CONTRACT_VERSION,
            request_id: request.request_id.clone(),
            account: request.account.clone(),
            queue_generation: request.queue_generation,
            context: request.context.clone(),
            candidates: ids
                .iter()
                .map(|id| Suggestion {
                    candidate_id: format!("cand-{id}"),
                    track: track(id, "Suggested", 200),
                    availability: Availability::SourceAvailable,
                })
                .collect(),
        };
        let at_ms = self.player.now_ms;
        self.feed(Input::Suggestions { batch, at_ms })
    }
}

fn replace(tracks: &[Track], start_index: usize) -> Command {
    Command::ReplaceQueue {
        tracks: tracks.to_vec(),
        start_index,
        position_ms: 0,
        context: Some(QueueContext {
            kind: ContextKind::Album,
            id: Some("al-1".into()),
        }),
        play: true,
    }
}

#[test]
fn a_test_client_loads_plays_advances_and_reconnects_to_the_same_state() {
    let mut h = Harness::new(false);
    h.command(replace(
        &[
            track("a", "A", 200),
            track("b", "B", 200),
            track("c", "C", 200),
        ],
        0,
    ));
    assert_eq!(h.player.playing_track(), Some("a"));
    assert_eq!(h.core.snapshot().playback, PlaybackState::Playing);
    h.wait(200_000); // a ends naturally
    assert_eq!(h.player.playing_track(), Some("b"));
    let before = h.core.snapshot().clone();
    // The interface closes and reopens: it only reads the snapshot; nothing is replayed or replaced.
    let reopened: Snapshot =
        serde_json::from_str(&serde_json::to_string(&before).unwrap()).unwrap();
    assert_eq!(reopened, *h.core.snapshot());
    assert_eq!(h.current_track().as_deref(), Some("b"));
    assert_eq!(
        h.loads.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
}

#[test]
fn a_late_ended_for_the_old_load_and_a_bluetooth_next_do_not_advance_twice() {
    let mut h = Harness::new(false);
    h.command(replace(
        &[
            track("a", "A", 200),
            track("b", "B", 200),
            track("c", "C", 200),
        ],
        0,
    ));
    let old_load = h.player.current_load().cloned().unwrap();
    // Headset Next: the core loads b at once.
    let ack = h.command_from(
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    assert_eq!(ack.outcome, Outcome::Applied);
    assert_eq!(h.current_track().as_deref(), Some("b"));
    // The engine's `ended` for a arrives late.
    let late = PlayerEventEnvelope {
        version: CONTRACT_VERSION,
        session_id: SessionId::new("s1"),
        at_ms: h.player.now_ms,
        entry_id: None,
        event: PlayerEvent::Ended { load_id: old_load },
    };
    let out = h.feed(Input::Player { envelope: late });
    assert!(
        out.actions.is_empty(),
        "a stale callback has no effect: {:?}",
        out.actions
    );
    assert_eq!(h.current_track().as_deref(), Some("b"));
    assert_eq!(h.loads.len(), 2);
}

#[test]
fn a_ui_next_racing_an_automatic_transition_is_already_satisfied() {
    let mut h = Harness::new(true);
    h.command(replace(
        &[
            track("a", "A", 200),
            track("b", "B", 200),
            track("c", "C", 200),
        ],
        0,
    ));
    let seen = h.core.snapshot().current.clone();
    h.wait(200_000); // gapless: the engine moves to the preloaded b by itself
    assert_eq!(h.current_track().as_deref(), Some("b"));
    let loads = h.loads.len();
    // The screen still showed a when the person pressed Next.
    let ack = h.command(Command::Next {
        expected_current: seen,
    });
    assert_eq!(ack.outcome, Outcome::AlreadySatisfied);
    assert_eq!(h.current_track().as_deref(), Some("b"));
    assert_eq!(h.loads.len(), loads, "no load for the satisfied Next");
}

#[test]
fn a_retried_command_is_applied_once() {
    let mut h = Harness::new(false);
    h.command(replace(
        &[
            track("a", "A", 200),
            track("b", "B", 200),
            track("c", "C", 200),
        ],
        0,
    ));
    let envelope = CommandEnvelope {
        version: CONTRACT_VERSION,
        session_id: SessionId::new("s1"),
        command_id: CommandId::new("bt-1"),
        origin: Origin::MediaButton,
        base_revision: None,
        at_ms: 10,
        command: Command::Next {
            expected_current: None,
        },
    };
    let first = h
        .feed(Input::Command {
            envelope: envelope.clone(),
        })
        .ack
        .unwrap();
    let second = h.feed(Input::Command { envelope }).ack.unwrap();
    assert_eq!(first.outcome, Outcome::Applied);
    assert_eq!(second.outcome, Outcome::Duplicate);
    assert_eq!(h.current_track().as_deref(), Some("b"));
}

#[test]
fn shared_scenario_manual_entries_then_shuffle_then_headset_next_then_reopen() {
    // #59: authenticated song, X and Y queued by hand, shuffle, Next from an external control, reopen.
    let mut h = Harness::new(false);
    let album = [
        track("a", "A", 200),
        track("b", "B", 200),
        track("c", "C", 200),
        track("b", "B", 200),
    ];
    h.command(replace(&album, 0));
    h.command(Command::Enqueue {
        tracks: vec![track("x", "X", 200)],
    });
    h.command(Command::Enqueue {
        tracks: vec![track("y", "Y", 200)],
    });
    h.command(Command::SetShuffle {
        mode: ShuffleMode::Classic,
    });
    let order = h.order_tracks();
    assert_eq!(
        &order[..3],
        ["a", "x", "y"],
        "current then the manual run in order: {order:?}"
    );
    assert_eq!(
        order.iter().filter(|t| *t == "b").count(),
        2,
        "both B entries stay: {order:?}"
    );
    h.command_from(
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    assert_eq!(h.current_track().as_deref(), Some("x"));
    // Reopen after a process restart: same next entry, same order, no audio until Play.
    let saved = serde_json::to_string(&h.core.save()).unwrap();
    let restored = Session::restore(serde_json::from_str(&saved).unwrap()).unwrap();
    assert_eq!(restored.snapshot().order, h.core.snapshot().order);
    assert_eq!(restored.snapshot().current, h.core.snapshot().current);
    assert_eq!(restored.snapshot().manual, h.core.snapshot().manual);
    assert_eq!(restored.snapshot().playback, PlaybackState::Paused);
    // Walk the rest: x once, y once, each B entry once.
    h.core = restored;
    h.player = SimPlayer::new(SessionId::new("s1"), h.player.now_ms);
    h.command(Command::Play);
    let mut played = vec![h.current_track().unwrap()];
    for _ in 0..4 {
        h.command(Command::Next {
            expected_current: None,
        });
        played.push(h.current_track().unwrap());
    }
    assert_eq!(played[..2], ["x", "y"]);
    let mut rest = played[2..].to_vec();
    rest.sort();
    assert_eq!(rest, ["b", "b", "c"]);
}

#[test]
fn play_next_goes_before_the_earlier_manual_run() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200), track("b", "B", 200)], 0));
    h.command(Command::Enqueue {
        tracks: vec![track("x", "X", 200), track("y", "Y", 200)],
    });
    h.command(Command::PlayNext {
        tracks: vec![track("z", "Z", 200)],
    });
    assert_eq!(h.order_tracks(), ["a", "z", "x", "y", "b"]);
    h.command(Command::Append {
        tracks: vec![track("w", "W", 200)],
    });
    assert_eq!(h.order_tracks(), ["a", "z", "x", "y", "b", "w"]);
}

#[test]
fn the_same_seed_gives_the_same_shuffle_and_a_restore_never_reshuffles() {
    let tracks: Vec<Track> = (0..20).map(|i| track(&format!("t{i}"), "A", 200)).collect();
    let run = || {
        let mut h = Harness::new(false);
        h.command(replace(&tracks, 0));
        h.command(Command::SetShuffle {
            mode: ShuffleMode::Classic,
        });
        h
    };
    let (one, two) = (run(), run());
    assert_eq!(one.order_tracks(), two.order_tracks());
    assert_ne!(
        one.order_tracks(),
        tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>()
    );
    let restored = Session::restore(one.core.save()).unwrap();
    assert_eq!(restored.snapshot().order, one.core.snapshot().order);
}

#[test]
fn next_at_second_zero_of_a_one_song_queue_plays_the_first_suggestion() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("solo", "S", 200)], 0));
    // Continuation is requested from the first song, not near its end.
    assert_eq!(h.requests.len(), 1, "requested at start");
    let request = h.requests[0].clone();
    let ack = h.command_from(
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    assert_eq!(ack.outcome, Outcome::Applied);
    assert!(h.core.snapshot().continuation.waiting_to_advance);
    assert_eq!(
        h.current_track().as_deref(),
        Some("solo"),
        "keeps playing until a suggestion arrives"
    );
    h.answer(&request, &["s1", "s2", "s3"]);
    assert_eq!(h.current_track().as_deref(), Some("s1"));
    assert_eq!(h.player.playing_track(), Some("s1"));
    assert_eq!(
        h.requests.len(),
        1,
        "three upcoming entries left: no new request yet"
    );
}

#[test]
fn next_with_suggestions_already_queued_does_not_wait() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("solo", "S", 200)], 0));
    let request = h.requests[0].clone();
    h.answer(&request, &["s1", "s2"]);
    h.command(Command::Next {
        expected_current: None,
    });
    assert_eq!(h.current_track().as_deref(), Some("s1"));
}

#[test]
fn a_late_batch_after_replacing_the_queue_is_discarded() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200)], 0));
    let old = h.requests[0].clone();
    h.command(replace(
        &[
            track("m", "M", 200),
            track("n", "N", 200),
            track("o", "O", 200),
        ],
        0,
    ));
    let revision = h.core.snapshot().revision;
    let out = h.answer(&old, &["late1", "late2"]);
    assert!(out.actions.is_empty());
    assert_eq!(h.order_tracks(), ["m", "n", "o"]);
    assert_eq!(h.core.snapshot().continuation.discarded_batches, 1);
    assert_eq!(
        h.core.snapshot().revision,
        revision,
        "a discarded batch changes nothing visible"
    );
}

#[test]
fn a_batch_for_another_account_is_discarded_after_an_account_change() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200)], 0));
    let request = h.requests[0].clone();
    h.feed(Input::AccountChanged {
        account: AccountKey::new("acct-b"),
        at_ms: 5,
    });
    assert!(h.core.snapshot().entries.is_empty());
    assert_eq!(
        h.player.playing_track(),
        None,
        "no audio of the previous account keeps playing"
    );
    h.answer(&request, &["s1"]);
    assert!(h.core.snapshot().entries.is_empty());
}

#[test]
fn five_quick_skips_land_on_the_last_target_and_report_once() {
    let mut h = Harness::new(false);
    let tracks: Vec<Track> = (0..8).map(|i| track(&format!("t{i}"), "A", 200)).collect();
    h.command(replace(&tracks, 0));
    for _ in 0..5 {
        h.player.now_ms += 200;
        h.command_from(
            Origin::MediaButton,
            Command::Next {
                expected_current: None,
            },
        );
    }
    assert_eq!(h.current_track().as_deref(), Some("t5"));
    assert!(h.skips.is_empty(), "still inside the window");
    h.wait(2_000);
    assert_eq!(h.skips.len(), 1, "one grouped signal");
    assert_eq!(h.skips[0].len(), 5);
}

#[test]
fn a_retryable_load_error_retries_once_then_skips_the_entry() {
    let mut h = Harness::new(false);
    h.player.script(
        "bad",
        Behaviour::FailsToLoad {
            code: ErrorCode::SourceUnavailable,
            retryable: true,
        },
    );
    h.command(replace(
        &[track("bad", "A", 200), track("good", "B", 200)],
        0,
    ));
    let loaded: Vec<&str> = h.loads.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(loaded, ["bad", "bad", "good"]);
    assert_eq!(h.player.playing_track(), Some("good"));
    let error = h.core.snapshot().last_error.clone().unwrap();
    assert_eq!(error.code, ErrorCode::SourceUnavailable);
}

#[test]
fn a_lost_engine_resumes_at_the_saved_position_on_play() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200), track("b", "B", 200)], 0));
    h.wait(30_000);
    for event in h.player.lose_engine() {
        h.feed(Input::Player { envelope: event });
    }
    assert_eq!(h.core.snapshot().playback, PlaybackState::Interrupted);
    h.command(Command::Play);
    let last = h.player.log.iter().rev().find_map(|a| match a {
        Action::Load {
            position_ms, track, ..
        } => Some((track.id.clone(), *position_ms)),
        _ => None,
    });
    assert_eq!(last, Some(("a".into(), 30_000)));
}

#[test]
fn queue_edits_based_on_an_old_revision_are_rejected() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200), track("b", "B", 200)], 0));
    let stale = h.core.snapshot().revision - 1;
    let envelope = CommandEnvelope {
        version: CONTRACT_VERSION,
        session_id: SessionId::new("s1"),
        command_id: CommandId::new("edit-1"),
        origin: Origin::Ui,
        base_revision: Some(stale),
        at_ms: 1,
        command: Command::Remove {
            entry_ids: vec![EntryId::new("e2")],
        },
    };
    let ack = h.feed(Input::Command { envelope }).ack.unwrap();
    assert_eq!(
        ack.outcome,
        Outcome::Rejected {
            error: ContractError::new(ErrorCode::StaleRevision)
        }
    );
    assert_eq!(h.order_tracks(), ["a", "b"]);
}

#[test]
fn smart_shuffle_is_reported_as_unsupported_until_63() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200)], 0));
    let ack = h.command(Command::SetShuffle {
        mode: ShuffleMode::Smart,
    });
    assert_eq!(
        ack.outcome,
        Outcome::Rejected {
            error: ContractError::new(ErrorCode::Unsupported)
        }
    );
}

#[test]
fn a_corrupt_saved_state_is_refused() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("a", "A", 200), track("b", "B", 200)], 0));
    let mut saved = h.core.save();
    saved.snapshot.order.push(EntryId::new("e99"));
    assert_eq!(
        Session::restore(saved).unwrap_err().code,
        ErrorCode::RestoreInvalid
    );
}

#[test]
fn a_long_session_keeps_refilling_and_bounds_played_suggestions() {
    let mut h = Harness::new(false);
    h.command(replace(&[track("seed", "S", 200)], 0));
    let mut served = 0;
    for _ in 0..40 {
        if let Some(request) = h.requests.last().cloned().filter(|r| {
            h.core.snapshot().continuation.pending_request.as_deref() == Some(r.request_id.as_str())
        }) {
            let ids: Vec<String> = (0..3).map(|i| format!("g{served}-{i}")).collect();
            served += 1;
            h.answer(
                &request,
                &ids.iter().map(String::as_str).collect::<Vec<_>>(),
            );
        }
        h.command(Command::Next {
            expected_current: None,
        });
    }
    let s = h.core.snapshot();
    assert!(s.current.is_some());
    let played_suggestions = s
        .order
        .iter()
        .take_while(|e| Some(*e) != s.current.as_ref())
        .count();
    assert!(played_suggestions <= Rules::default().played_suggestions_kept + 1);
    h.command(Command::SetContinuation { enabled: false });
    assert!(h.core.snapshot().continuation.pending_request.is_none());
}
