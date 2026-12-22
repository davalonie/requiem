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
    for _ in 0..400 {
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

fn next() -> Command {
    Command::Next {
        expected_current: None,
    }
}
fn song(id: &str) -> Track {
    track(id, id, 200)
}

#[test]
fn smart_spaces_artists_or_albums_without_losing_duplicate_entries() {
    for by_album in [false, true] {
        let songs: Vec<_> = ["Aa", " aa ", "Aa", "B", "B", "B"]
            .iter()
            .map(|name| {
                let mut t = track("same", if by_album { "artist" } else { name }, 200);
                t.album = Some(if by_album {
                    name.to_string()
                } else {
                    "compilation".into()
                });
                t
            })
            .collect();
        for seed in 0..20 {
            let mut h = Harness::new(false);
            let mut saved = h.core.save();
            saved.seed = seed;
            h.core = Session::restore(saved).unwrap();
            h.command(replace(&songs, 1));
            assert_eq!(
                h.command(Command::SetShuffle {
                    mode: ShuffleMode::Smart
                })
                .outcome,
                Outcome::Applied
            );
            let s = h.core.snapshot();
            assert_eq!(s.order[0], EntryId::new("e2"));
            let groups: Vec<_> = s
                .order
                .iter()
                .map(|id| {
                    let t = &s.entries.iter().find(|e| e.entry_id == *id).unwrap().track;
                    if by_album {
                        t.album.as_ref().unwrap()
                    } else {
                        &t.artist
                    }
                    .trim()
                    .to_lowercase()
                })
                .collect();
            assert_eq!(groups, ["aa", "b", "aa", "b", "aa", "b"]);
            assert_eq!(s.order.len(), 6);
            assert_eq!(
                Session::restore(h.core.save()).unwrap().snapshot().order,
                s.order
            );
        }
    }
}

#[test]
fn shuffled_edits_preserve_the_list_and_undo_targets_one_upcoming_occurrence() {
    for mode in [ShuffleMode::Classic, ShuffleMode::Smart] {
        let mut h = Harness::new(true);
        h.command(replace(&[song("1"), song("2"), song("3")], 1));
        h.command(Command::Enqueue {
            tracks: vec![song("A"), song("A")],
        });
        h.command(Command::SetShuffle { mode });
        let s = h.core.snapshot();
        assert_eq!(&h.order_tracks()[..3], ["2", "A", "A"]);
        let list = s.entries.clone();
        let second = s.manual[1].clone();
        let last = s.order.last().cloned();
        h.command(Command::Move {
            entry_id: second.clone(),
            after: last,
        });
        assert_eq!(h.core.snapshot().entries, list);
        assert_eq!(h.core.snapshot().manual.len(), 1);
        h.command(Command::Enqueue {
            tracks: vec![song("C")],
        });
        assert_eq!(&h.order_tracks()[..3], ["2", "A", "C"]);
        h.command(Command::UndoQueued { entry_id: second });
        assert_eq!(h.order_tracks().iter().filter(|t| *t == "A").count(), 1);
        h.command(next());
        let current = h.core.snapshot().current.clone().unwrap();
        assert_eq!(
            h.command(Command::UndoQueued { entry_id: current }).outcome,
            Outcome::AlreadySatisfied
        );
        h.command(Command::SetShuffle {
            mode: ShuffleMode::Off,
        });
        assert_eq!(h.order_tracks(), ["1", "2", "A", "C", "3"]);
    }
}

#[test]
fn replace_carries_only_pending_hand_picked_entries_in_play_order() {
    let mut h = Harness::new(false);
    h.command(replace(&[song("a"), song("b")], 0));
    h.command(Command::Enqueue {
        tracks: vec![song("x"), song("y"), song("z")],
    });
    h.command(Command::Append {
        tracks: vec![song("tail")],
    });
    h.command(next());
    h.command(Command::Move {
        entry_id: EntryId::new("e4"),
        after: Some(EntryId::new("e2")),
    });
    h.command(replace(&[song("1"), song("2"), song("3")], 1));
    assert_eq!(h.order_tracks(), ["1", "2", "z", "y", "3"]);
    h.command(next());
    h.command(Command::Enqueue {
        tracks: vec![song("more")],
    });
    assert_eq!(h.order_tracks(), ["1", "2", "z", "y", "more", "3"]);
    h.command(Command::SkipTo {
        entry_id: EntryId::new("e9"),
    });
    assert!(h.core.snapshot().manual.is_empty());
}

#[test]
fn an_empty_queue_has_no_phantom_load_and_accepts_play_next() {
    let mut h = Harness::new(true);
    assert!(matches!(
        h.command(next()).outcome,
        Outcome::Rejected { .. }
    ));
    h.command(Command::SetShuffle {
        mode: ShuffleMode::Smart,
    });
    h.command(Command::PlayNext {
        tracks: vec![song("a")],
    });
    assert!(h.loads.is_empty());
    let request = h.requests[0].clone();
    h.command(Command::Remove {
        entry_ids: vec![EntryId::new("e1")],
    });
    h.answer(&request, &["late"]);
    assert!(h.order_tracks().is_empty());
    Session::restore(h.core.save()).unwrap();
}

#[test]
fn preview_preserves_position_and_shuffle_preference_and_cannot_cross_accounts() {
    let mut h = Harness::new(true);
    h.command(replace(&[song("a"), song("b"), song("c")], 1));
    h.wait(4500);
    h.command(Command::Preview {
        track: song("p"),
        resume_after: true,
    });
    let preview = h.player.current_load().unwrap().clone();
    h.command(Command::SetShuffle {
        mode: ShuffleMode::Smart,
    });
    h.wait(5000);
    assert_eq!(h.player.playing_track(), Some("p"));
    let saved = h.core.save();
    assert!(saved.snapshot.preview.is_none());
    assert_eq!(saved.snapshot.position_ms, 4500);
    h.wait(5000);
    assert_eq!(h.player.playing_track(), Some("b"));
    assert_eq!(h.core.snapshot().position_ms, 4500);
    assert_eq!(h.core.snapshot().shuffle, ShuffleMode::Smart);
    h.command(Command::Preview {
        track: song("p2"),
        resume_after: true,
    });
    h.feed(Input::AccountChanged {
        account: AccountKey::new("other"),
        at_ms: 16000,
    });
    h.feed(Input::Player {
        envelope: PlayerEventEnvelope {
            version: CONTRACT_VERSION,
            session_id: SessionId::new("s1"),
            at_ms: 17000,
            entry_id: None,
            event: PlayerEvent::Ended { load_id: preview },
        },
    });
    assert!(h.player.playing_track().is_none());
    assert!(h.core.snapshot().preview.is_none());
}

#[test]
fn repeat_one_affects_natural_end_and_repeat_all_wraps_without_continuation() {
    let mut h = Harness::new(true);
    h.command(replace(&[song("a"), song("b")], 0));
    let req = h.requests[0].clone();
    h.command(Command::SetRepeat {
        mode: RepeatMode::One,
    });
    h.wait(200_000);
    assert_eq!(h.current_track().unwrap(), "a");
    h.command(next());
    assert_eq!(h.current_track().unwrap(), "b");
    h.command(Command::SetRepeat {
        mode: RepeatMode::All,
    });
    h.answer(&req, &["stale"]);
    h.wait(200_000);
    assert_eq!(h.current_track().unwrap(), "a");
    h.command(Command::Previous {
        expected_current: None,
    });
    assert_eq!(h.current_track().unwrap(), "b");
    assert_eq!(h.requests.len(), 1);
}

#[test]
fn a_new_manual_song_satisfies_pending_next_before_the_batch_and_pause_cancels_the_wait() {
    for pause in [false, true] {
        let mut h = Harness::new(true);
        h.command(replace(&[song("a")], 0));
        let req = h.requests[0].clone();
        h.command(next());
        assert_eq!(h.command(next()).outcome, Outcome::AlreadySatisfied);
        if pause {
            h.command(Command::Pause);
        }
        h.command(Command::PlayNext {
            tracks: vec![song("x")],
        });
        h.answer(&req, &["s", "s", "a", "x", "t"]);
        assert_eq!(h.order_tracks(), ["a", "x", "s", "t"]);
        assert_eq!(
            h.player.playing_track(),
            if pause { None } else { Some("x") }
        );
        h.command(Command::Append {
            tracks: vec![song("z")],
        });
        assert_eq!(h.order_tracks(), ["a", "x", "z", "s", "t"]);
        h.command(Command::SetContinuation { enabled: false });
        assert_eq!(h.order_tracks(), ["a", "x", "z"]);
    }
}

#[test]
fn exclusions_survive_restore_but_are_bounded_and_local_to_the_queue() {
    let mut h = Harness::new(false);
    h.command(replace(&[song("seed")], 0));
    for n in 0usize..220 {
        let req = h.requests.last().unwrap().clone();
        h.answer(
            &req,
            &[&format!("s{n}"), &format!("s{}", n.saturating_sub(1))],
        );
        assert_eq!(h.order_tracks().len(), 2);
        h.command(Command::Remove {
            entry_ids: vec![h.core.snapshot().order[1].clone()],
        });
    }
    let saved = h.core.save();
    assert_eq!(saved.excluded.len(), 200);
    h.core = Session::restore(saved).unwrap();
    h.command(Command::Play);
    let req = h.requests.last().unwrap().clone();
    h.answer(&req, &["s219", "s0", "t"]);
    assert_eq!(h.order_tracks(), ["seed", "s0", "t"]);
    h.command(replace(&[song("seed")], 0));
    let req = h.requests.last().unwrap().clone();
    h.answer(&req, &["s219", "t"]);
    assert_eq!(h.order_tracks(), ["seed", "s219", "t"]);
}

#[test]
fn restore_rejects_inconsistent_priority_identity_and_counter_data() {
    let mut h = Harness::new(false);
    h.command(replace(&[song("1"), song("2")], 0));
    h.command(Command::Enqueue {
        tracks: vec![song("x"), song("y")],
    });
    let saved = h.core.save();
    for change in [
        (|s: &mut requiem_core::Saved| s.snapshot.manual.reverse()) as fn(&mut requiem_core::Saved),
        |s| s.snapshot.manual.push(s.snapshot.manual[0].clone()),
        |s| s.snapshot.current = None,
        |s| s.snapshot.order[0] = s.snapshot.order[1].clone(),
        |s| s.next_entry = 4,
        |s| s.next_request = 0,
        |s| s.next_load = u64::MAX,
        |s| s.schema += 1,
        |s| s.snapshot.version = 0,
    ] {
        let mut invalid = saved.clone();
        change(&mut invalid);
        assert_eq!(
            Session::restore(invalid).unwrap_err().code,
            ErrorCode::RestoreInvalid
        );
    }
    for bad in ["", "null", "{}", "{", "{\"song\":{}}"] {
        assert!(serde_json::from_str::<requiem_core::Saved>(bad).is_err());
    }
}

#[test]
fn repeat_all_does_not_turn_failed_loads_into_an_endless_loop() {
    let mut h = Harness::new(true);
    h.command(Command::SetRepeat {
        mode: RepeatMode::All,
    });
    for id in ["a", "b"] {
        h.player.script(
            id,
            Behaviour::FailsToLoad {
                code: ErrorCode::SourceUnavailable,
                retryable: false,
            },
        );
    }
    h.command(replace(&[song("a"), song("b")], 0));
    assert_eq!(h.loads.len(), 2);
    assert_eq!(h.core.snapshot().playback, PlaybackState::Failed);
}

#[test]
fn a_server_that_fails_with_every_song_does_not_run_through_a_long_queue() {
    let mut h = Harness::new(false);
    let tracks: Vec<Track> = (0..40).map(|i| track(&format!("t{i}"), "A", 200)).collect();
    for t in &tracks[..20] {
        h.player.script(
            &t.id,
            Behaviour::FailsToLoad {
                code: ErrorCode::SourceUnavailable,
                retryable: false,
            },
        );
    }
    h.command(replace(&tracks, 0));
    assert_eq!(h.loads.len(), 5);
    assert_eq!(h.core.snapshot().playback, PlaybackState::Failed);
    // Each Next tries one more song.
    h.command(next());
    assert_eq!(h.loads.len(), 6);
    assert_eq!(h.core.snapshot().playback, PlaybackState::Failed);
    // One that plays starts the count again.
    for _ in 0..15 {
        h.command(next());
    }
    assert_eq!(h.current_track().as_deref(), Some("t20"));
    assert_eq!(h.core.snapshot().playback, PlaybackState::Playing);
}

#[test]
fn account_change_discards_pending_skip_reports_and_command_ids() {
    let mut h = Harness::new(false);
    h.command(replace(&[song("a"), song("b")], 0));
    h.command(next());
    h.feed(Input::AccountChanged {
        account: AccountKey::new("other"),
        at_ms: 5000,
    });
    h.commands = 0;
    assert_eq!(
        h.command(replace(&[song("c")], 0)).outcome,
        Outcome::Applied
    );
    assert!(h.skips.is_empty());
    assert_eq!(h.order_tracks(), ["c"]);
}

#[test]
fn arrival_of_a_cancelled_gapless_transition_keeps_the_replacement_preload() {
    let mut h = Harness::new(true);
    h.command(replace(&[song("a"), song("b"), song("c")], 0));
    let stale = h
        .player
        .log
        .iter()
        .find_map(|action| match action {
            Action::Preload { load_id, .. } => Some(load_id.clone()),
            _ => None,
        })
        .unwrap();
    h.command(Command::PlayNext {
        tracks: vec![song("x")],
    });
    h.feed(Input::Player {
        envelope: PlayerEventEnvelope {
            version: CONTRACT_VERSION,
            session_id: SessionId::new("s1"),
            at_ms: 0,
            entry_id: None,
            event: PlayerEvent::Transitioned {
                from_load_id: h.player.current_load().cloned(),
                to_load_id: stale,
            },
        },
    });
    h.wait(200_000);
    assert_eq!(h.current_track().unwrap(), "x");
    assert_eq!(h.player.playing_track(), Some("x"));
}

#[test]
fn smart_shuffle_keeps_every_entry_of_a_large_single_artist_playlist() {
    let mut h = Harness::new(false);
    let tracks: Vec<_> = (0..5000)
        .map(|i| track(&i.to_string(), "single artist", 120))
        .collect();
    h.command(replace(&tracks, 4900));
    h.command(Command::SetShuffle {
        mode: ShuffleMode::Smart,
    });
    let s = h.core.snapshot();
    assert_eq!(s.order.len(), tracks.len());
    assert_eq!(s.order[0], EntryId::new("e4901"));
    Session::restore(h.core.save()).unwrap();
}
