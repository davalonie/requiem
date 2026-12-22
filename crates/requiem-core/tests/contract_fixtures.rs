//! Shared playback examples (#61): `tests/contracts/playback/*.json`.
//!
//! Each file holds a session configuration and every input with the exact output Core must produce, then the
//! final snapshot. Any binding (native, WASM, a platform's own test) replays the inputs and compares. The
//! files are written from these scenarios with `REQUIEM_BLESS=1 cargo test -p requiem-core --test
//! contract_fixtures`; without it the test fails if Core and the files disagree. Review `git diff` after blessing.

use std::path::PathBuf;

use requiem_contract::*;
use requiem_core::sim::{Behaviour, SimPlayer};
use requiem_core::{Config, Rules, Session};
use serde_json::{Value, json};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/contracts/playback")
}

fn track(id: &str, artist: &str, seconds: u64) -> Track {
    Track {
        source: Source::Navidrome,
        id: id.into(),
        title: id.to_uppercase(),
        artist: artist.into(),
        album: Some("Costa".into()),
        duration_ms: Some(seconds * 1000),
    }
}

struct Recorder {
    config: Config,
    core: Session,
    player: SimPlayer,
    steps: Vec<Value>,
    commands: u32,
}

impl Recorder {
    fn new(gapless: bool) -> Self {
        Self::with_rules(gapless, Rules::default())
    }

    fn with_rules(gapless: bool, rules: Rules) -> Self {
        let config = Config {
            session_id: SessionId::new("s1"),
            account: AccountKey::new("acct-7f3a"),
            seed: 59,
            capabilities: Capabilities {
                gapless_preload: gapless,
                background_playback: true,
                media_controls: true,
                ..Capabilities::default()
            },
            rules,
        };
        Self {
            core: Session::new(config.clone()),
            config,
            player: SimPlayer::new(SessionId::new("s1"), 1_000),
            steps: Vec::new(),
            commands: 0,
        }
    }

    fn feed(&mut self, note: &str, input: Input) -> requiem_core::Output {
        let out = self.core.handle(input.clone());
        self.steps
            .push(json!({"note": note, "input": input, "expect": out}));
        let events = self.player.apply(&out.actions);
        for event in events {
            self.feed("player confirms", Input::Player { envelope: event });
        }
        out
    }

    fn command(&mut self, note: &str, origin: Origin, command: Command) -> requiem_core::Output {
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
        self.feed(note, Input::Command { envelope })
    }

    fn player_event(&mut self, note: &str, event: PlayerEvent) {
        let envelope = PlayerEventEnvelope {
            version: CONTRACT_VERSION,
            session_id: SessionId::new("s1"),
            at_ms: self.player.now_ms,
            entry_id: None,
            event,
        };
        self.feed(note, Input::Player { envelope });
    }

    fn restart(&mut self) {
        let saved = serde_json::to_string(&self.core.save()).unwrap();
        self.core = Session::restore(serde_json::from_str(&saved).unwrap()).unwrap();
        self.player = SimPlayer::new(self.config.session_id.clone(), self.player.now_ms);
        self.steps
            .push(json!({"restart":true,"expectSnapshot":self.core.snapshot()}));
    }

    fn wait(&mut self, note: &str, ms: u64) {
        for event in self.player.advance(ms) {
            self.feed(note, Input::Player { envelope: event });
        }
    }

    fn answer(&mut self, note: &str, request: &SuggestionRequest, ids: &[&str]) {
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
                    track: track(id, "Ola Lenta", 210),
                    availability: Availability::SourceAvailable,
                })
                .collect(),
        };
        let at_ms = self.player.now_ms;
        self.feed(note, Input::Suggestions { batch, at_ms });
    }

    /// The current song and what follows it, by track.
    fn upcoming(&self) -> Vec<String> {
        let s = self.core.snapshot();
        s.order
            .iter()
            .skip_while(|id| Some(*id) != s.current.as_ref())
            .map(|id| {
                let entry = s.entries.iter().find(|e| e.entry_id == *id).unwrap();
                entry.track.id.clone()
            })
            .collect()
    }

    fn enqueue(&mut self, note: &str, id: &str) {
        let tracks = vec![track(id, "Mano", 180)];
        self.command(note, Origin::Ui, Command::Enqueue { tracks });
    }

    fn skip(&mut self, note: &str) {
        let next = Command::Next {
            expected_current: None,
        };
        self.command(note, Origin::MediaButton, next);
    }

    fn last_request(&self) -> SuggestionRequest {
        self.steps
            .iter()
            .rev()
            .flat_map(|s| {
                s["expect"]["actions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .find_map(|a| {
                (a["type"] == "requestSuggestions")
                    .then(|| serde_json::from_value(a["request"].clone()).unwrap())
            })
            .expect("a request was made")
    }

    fn finish(self, name: &str, description: &str) {
        let document = json!({
            "name": name,
            "description": description,
            "contractVersion": CONTRACT_VERSION,
            "config": self.config,
            "steps": self.steps,
            "finalSnapshot": self.core.snapshot(),
        });
        let text = serde_json::to_string_pretty(&document).unwrap() + "\n";
        let path = dir().join(format!("{name}.json"));
        if std::env::var_os("REQUIEM_BLESS").is_some() {
            std::fs::create_dir_all(dir()).unwrap();
            std::fs::write(&path, text).unwrap();
        } else {
            let frozen = std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("missing {}", path.display()));
            assert_eq!(
                frozen, text,
                "{name}: Core and the shared example disagree; review, then bless"
            );
        }
    }
}

fn album(ids: &[&str]) -> Command {
    Command::ReplaceQueue {
        tracks: ids.iter().map(|id| track(id, "Faro Sur", 200)).collect(),
        start_index: 0,
        position_ms: 0,
        context: Some(QueueContext {
            kind: ContextKind::Album,
            id: Some("al-costa".into()),
        }),
        play: true,
    }
}

#[test]
fn headset_next_with_a_late_ended() {
    let mut r = Recorder::new(false);
    r.command("play an album", Origin::Ui, album(&["a", "b", "c"]));
    let old = r.player.current_load().cloned().unwrap();
    r.wait("playing", 5_000);
    r.command(
        "headset Next while a plays",
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    r.player_event(
        "the engine's ended for the old load of a arrives late: no effect",
        PlayerEvent::Ended { load_id: old },
    );
    r.finish(
        "headset-next-late-ended",
        "The docs/multiplatform/platform-contract.md example: one headset Next loads b; the late `ended` of a's load is discarded; b plays once.",
    );
}

#[test]
fn single_song_next_at_start() {
    let mut r = Recorder::new(false);
    r.command(
        "play one song: continuation is requested at once",
        Origin::Ui,
        album(&["solo"]),
    );
    let request = r.last_request();
    r.command(
        "Next at second zero, suggestions not here yet",
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    r.answer(
        "the batch arrives: its first entry plays",
        &request,
        &["s1", "s2", "s3"],
    );
    r.finish(
        "single-song-next-at-start",
        "Required by #61: a one-song queue, Next at second zero while the continuation is pending. The session waits and plays the first suggestion when it arrives.",
    );
}

#[test]
fn late_batch_after_replacing_the_queue() {
    let mut r = Recorder::new(false);
    r.command("play one song", Origin::Ui, album(&["solo"]));
    let stale = r.last_request();
    r.command(
        "the person starts another album before the answer",
        Origin::Ui,
        album(&["m", "n", "o"]),
    );
    r.answer(
        "the answer for the replaced queue arrives: discarded",
        &stale,
        &["late1", "late2"],
    );
    r.finish(
        "late-batch-after-replace",
        "Required by #61: a suggestion batch for an older queue generation is discarded and counted; the new queue is untouched and its revision does not change.",
    );
}

#[test]
fn manual_entries_shuffle_headset_next() {
    let mut r = Recorder::new(true);
    r.command(
        "play an album with B twice",
        Origin::Ui,
        album(&["a", "b", "c", "b"]),
    );
    r.command(
        "add X by hand",
        Origin::Ui,
        Command::Enqueue {
            tracks: vec![track("x", "Xenia", 200)],
        },
    );
    r.command(
        "add Y by hand",
        Origin::Ui,
        Command::Enqueue {
            tracks: vec![track("y", "Yago", 200)],
        },
    );
    r.command(
        "shuffle: a, then x, y, then the rest",
        Origin::Ui,
        Command::SetShuffle {
            mode: ShuffleMode::Classic,
        },
    );
    r.command(
        "headset Next",
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    r.wait(
        "x ends; the engine moves to the preloaded y by itself",
        200_000,
    );
    r.finish(
        "manual-shuffle-headset-next",
        "The first shared scenario of #59: manual X and Y keep priority over shuffle; a headset Next and a gapless transition each advance once.",
    );
}

#[test]
fn load_error_retry_then_skip() {
    let mut r = Recorder::new(false);
    r.player.script(
        "roto",
        Behaviour::FailsToLoad {
            code: ErrorCode::SourceUnavailable,
            retryable: true,
        },
    );
    r.command(
        "play: the first entry cannot load",
        Origin::Ui,
        album(&["roto", "bien"]),
    );
    r.finish(
        "load-error-retry-skip",
        "A retryable load error is retried once with a new load id, then the entry is skipped and the error is kept in the snapshot for the interface to localise.",
    );
}

#[test]
fn every_shared_example_replays_exactly() {
    // The runner other bindings copy: replay inputs, compare outputs and the final snapshot.
    if std::env::var_os("REQUIEM_BLESS").is_some() {
        return; // The files are being rewritten by the other tests.
    }
    for file in std::fs::read_dir(dir()).unwrap() {
        let path = file.unwrap().path();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut core = Session::new(serde_json::from_value(doc["config"].clone()).unwrap());
        for (i, step) in doc["steps"].as_array().unwrap().iter().enumerate() {
            if step["restart"] == true {
                let saved = serde_json::to_string(&core.save()).unwrap();
                core = Session::restore(serde_json::from_str(&saved).unwrap()).unwrap();
                assert_eq!(
                    json!(core.snapshot()),
                    step["expectSnapshot"],
                    "{} step {i}",
                    path.display()
                );
                continue;
            }
            let input: Input = serde_json::from_value(step["input"].clone()).unwrap();
            let output = serde_json::to_value(core.handle(input)).unwrap();
            assert_eq!(output, step["expect"], "{} step {i}", path.display());
        }
        assert_eq!(
            serde_json::to_value(core.snapshot()).unwrap(),
            doc["finalSnapshot"],
            "{}",
            path.display()
        );
    }
}

#[test]
fn smart_shuffle_from_the_middle_and_restore() {
    let mut r = Recorder::new(false);
    let mut songs = album(&["b", "a", "b", "c", "d"]);
    if let Command::ReplaceQueue {
        start_index,
        tracks,
        ..
    } = &mut songs
    {
        *start_index = 1;
        tracks[3].artist = "C".into();
        tracks[4].artist = "D".into();
    }
    r.command("start from a in the middle", Origin::Ui, songs);
    r.command(
        "queue x then y by hand",
        Origin::Ui,
        Command::Enqueue {
            tracks: vec![track("x", "X", 180), track("y", "Y", 180)],
        },
    );
    r.command(
        "keep both hand-picked entries ahead of shuffle",
        Origin::Ui,
        Command::SetShuffle {
            mode: ShuffleMode::Smart,
        },
    );
    assert_eq!(
        &r.core.snapshot().order[..3],
        &[EntryId::new("e2"), EntryId::new("e6"), EntryId::new("e7")]
    );
    r.command(
        "insert z ahead of x",
        Origin::Ui,
        Command::PlayNext {
            tracks: vec![track("z", "Z", 180)],
        },
    );
    r.command(
        "undo z only",
        Origin::Ui,
        Command::UndoQueued {
            entry_id: EntryId::new("e8"),
        },
    );
    r.wait("save at 4500 ms", 4500);
    r.restart();
    r.command(
        "next after reopening",
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    assert_eq!(r.player.playing_track(), Some("x"));
    r.finish("smart-manual-restore","Shuffle from the middle starts with the current song, x and y, even after undo and restart. Both b entries survive.");
}

#[test]
fn preview_and_edit_the_shuffled_order() {
    let mut r = Recorder::new(true);
    r.command("play a list", Origin::Ui, album(&["a", "b", "c", "d"]));
    r.wait("queue position", 2600);
    r.command(
        "audition p",
        Origin::Ui,
        Command::Preview {
            track: track("p", "P", 90),
            resume_after: true,
        },
    );
    r.command(
        "change shuffle during preview",
        Origin::Ui,
        Command::SetShuffle {
            mode: ShuffleMode::Classic,
        },
    );
    r.wait("end preview", 10000);
    let last = r.core.snapshot().order.last().unwrap().clone();
    r.command(
        "bring the last entry forward",
        Origin::Ui,
        Command::Move {
            entry_id: last,
            after: None,
        },
    );
    r.command(
        "recover original list",
        Origin::Ui,
        Command::SetShuffle {
            mode: ShuffleMode::Off,
        },
    );
    assert_eq!(r.core.snapshot().position_ms, 2600);
    assert_eq!(r.core.snapshot().order[1], EntryId::new("e2"));
    r.finish("preview-shuffle-move","Shuffle chosen during a preview applies to the queue. Moving an entry while shuffled leaves list order intact.");
}

#[test]
fn append_undo_and_edit_suggestions() {
    let mut r = Recorder::new(false);
    r.command(
        "build an empty queue without autoplay",
        Origin::Ui,
        Command::PlayNext {
            tracks: vec![track("a", "A", 180)],
        },
    );
    r.command("start playback", Origin::Ui, Command::Play);
    r.answer(
        "two distinct suggestions",
        &r.last_request(),
        &["b", "b", "c"],
    );
    r.command(
        "insert before automatic tail",
        Origin::Ui,
        Command::Append {
            tracks: vec![track("d", "D", 180)],
        },
    );
    r.command(
        "remove one suggestion",
        Origin::Ui,
        Command::Remove {
            entry_ids: vec![EntryId::new("e2")],
        },
    );
    r.command(
        "skip immediately",
        Origin::MediaButton,
        Command::Next {
            expected_current: None,
        },
    );
    r.answer("discard excluded b", &r.last_request(), &["b", "e", "f"]);
    assert_eq!(r.core.snapshot().entries.len(), 5);
    r.command(
        "disable automatic continuation",
        Origin::Ui,
        Command::SetContinuation { enabled: false },
    );
    assert_eq!(r.core.snapshot().entries.len(), 2);
    r.finish("append-and-exclude","Append precedes pending suggestions. A removed suggestion stays excluded during a refill and turning continuation off leaves the manual list.");
}

/// The cases of Android's `HandPickedQueueTest` that the other examples leave out.
#[test]
fn hand_picked_songs_queued_at_any_moment() {
    let mut r = Recorder::new(false);
    r.command("play a list", Origin::Ui, album(&["1", "2", "3", "4", "5"]));
    r.enqueue("queue A", "A");
    r.enqueue("queue B: behind A", "B");
    r.skip("A plays");
    r.enqueue("queue C while a hand-picked song plays: behind B", "C");
    assert_eq!(r.upcoming(), ["A", "B", "C", "2", "3", "4", "5"]);
    for note in ["B plays", "C plays", "2 plays: no hand-picked song is left"] {
        r.skip(note);
    }
    r.enqueue("queue D: right after the current song", "D");
    assert_eq!(r.upcoming(), ["2", "D", "3", "4", "5"]);
    r.command(
        "shuffle",
        Origin::Ui,
        Command::SetShuffle {
            mode: ShuffleMode::Classic,
        },
    );
    let rest = r.upcoming().split_off(2);
    r.enqueue("queue E while shuffled: the rest keeps its turn", "E");
    assert_eq!(r.upcoming()[..3], ["2", "D", "E"]);
    assert_eq!(r.upcoming()[3..], rest);
    r.skip("D plays");
    r.enqueue("queue F", "F");
    assert_eq!(r.upcoming()[..3], ["D", "E", "F"]);
    assert_eq!(r.upcoming()[3..], rest);
    let mut list = album(&["x", "y", "z"]);
    if let Command::ReplaceQueue { start_index, .. } = &mut list {
        *start_index = 1;
    }
    r.command(
        "turn shuffle off",
        Origin::Ui,
        Command::SetShuffle {
            mode: ShuffleMode::Off,
        },
    );
    r.command("another list from y: E and F are carried", Origin::Ui, list);
    assert_eq!(r.upcoming(), ["y", "E", "F", "z"]);
    r.finish(
        "hand-picked-any-moment",
        "Songs queued by hand play in the order they were queued, also while one of them plays or shuffle is on, and the pending ones follow the first song of a new list.",
    );
}

#[test]
fn quick_skips_and_an_account_change() {
    let mut r = Recorder::new(false);
    r.command(
        "play a list",
        Origin::Ui,
        album(&["a", "b", "c", "d", "e", "f", "g"]),
    );
    for _ in 0..5 {
        r.player.now_ms += 200;
        r.skip("a quick skip");
    }
    assert_eq!(r.upcoming(), ["f", "g"]);
    r.player.now_ms += 2_000;
    let at_ms = r.player.now_ms;
    let settled = r.feed("one report for the five skips", Input::Tick { at_ms });
    assert!(
        matches!(&settled.actions[..], [Action::ReportSkips { skipped, .. }] if skipped.len() == 5)
    );
    let old = r.last_request();
    r.skip("another skip, not reported yet");
    let at_ms = r.player.now_ms;
    r.feed(
        "another account signs in",
        Input::AccountChanged {
            account: AccountKey::new("acct-9c21"),
            at_ms,
        },
    );
    r.answer("the first account's batch arrives late", &old, &["s1"]);
    r.player.now_ms += 2_000;
    let at_ms = r.player.now_ms;
    let after = r.feed(
        "nothing of the first account is reported",
        Input::Tick { at_ms },
    );
    assert!(after.actions.is_empty());
    assert!(r.core.snapshot().entries.is_empty());
    r.finish(
        "quick-skips-account-change",
        "Five quick skips land on the last target with one report. A change of account empties the queue, drops the pending report and discards the late batch.",
    );
}

#[test]
fn a_long_session_with_refills() {
    let rules = Rules {
        batch_size: 3,
        played_suggestions_kept: 4,
        ..Rules::default()
    };
    let mut r = Recorder::with_rules(false, rules);
    r.command("play one song", Origin::Ui, album(&["solo"]));
    for round in 0..4 {
        let ids: Vec<String> = (1..=3).map(|n| format!("r{round}-{n}")).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let request = r.last_request();
        r.answer("a refill before the queue runs out", &request, &ids);
        for _ in 0..3 {
            r.skip("next suggestion");
        }
        if round == 1 {
            r.restart();
            r.command("play after reopening", Origin::Ui, Command::Play);
        }
        assert!(r.core.snapshot().current.is_some());
    }
    // The person's own song stays; only the last played suggestions do.
    let s = r.core.snapshot();
    assert_eq!(s.entries[0].track.id, "solo");
    assert!(s.entries.len() <= 1 + 4 + 1 + 3, "{}", s.entries.len());
    r.command(
        "turn continuation off: the current song stays",
        Origin::Ui,
        Command::SetContinuation { enabled: false },
    );
    assert_eq!(r.upcoming().len(), 1);
    r.finish(
        "long-session-refills",
        "Four refills of a one-song queue, with a restart in between. Old played suggestions leave the queue and the person's song does not. Continuation can be turned off.",
    );
}

#[test]
fn listens_through_interruptions() {
    let mut r = Recorder::new(false);
    let listens = |r: &Recorder| -> Vec<Listen> {
        r.steps
            .iter()
            .flat_map(|s| {
                s["expect"]["actions"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .filter(|a| a["type"] == "reportListen")
            .map(|a| serde_json::from_value(a["listen"].clone()).unwrap())
            .collect()
    };
    r.command(
        "without continuation",
        Origin::Ui,
        Command::SetContinuation { enabled: false },
    );
    r.command("play a 200 s song", Origin::Ui, album(&["a", "b"]));
    r.wait("40 s heard", 40_000);
    r.command(
        "jump over most of it",
        Origin::Ui,
        Command::Seek {
            position_ms: 170_000,
        },
    );
    r.command("and back", Origin::Ui, Command::Seek { position_ms: 0 });
    r.wait("70 s heard", 30_000);
    r.command(
        "audition another song",
        Origin::Ui,
        Command::Preview {
            track: track("sample", "Mano", 180),
            resume_after: true,
        },
    );
    r.wait("a preview adds nothing", 9_000);
    r.command("back to the song", Origin::Ui, Command::EndPreview);
    r.restart();
    r.player.now_ms += 60_000;
    r.command("play after reopening", Origin::Ui, Command::Play);
    r.wait("99 s heard", 29_000);
    assert!(listens(&r).is_empty());
    r.wait("half the song: it counts", 1_000);
    r.wait("only once", 30_000);
    assert_eq!(listens(&r).len(), 1);
    r.command(
        "repeat one",
        Origin::Ui,
        Command::SetRepeat {
            mode: RepeatMode::One,
        },
    );
    r.skip("next song");
    r.wait("b counts", 100_000);
    r.wait("b ends and starts again", 100_000);
    r.wait("another play of b", 100_000);
    let all = listens(&r);
    assert_eq!(
        all.iter().map(|l| l.track.id.as_str()).collect::<Vec<_>>(),
        ["a", "b", "b"]
    );
    assert_eq!(all[0].listened_ms, 100_000);
    assert_ne!(all[1].id, all[2].id);
    r.finish(
        "listens-through-interruptions",
        "Jumps, a preview and a restart neither add listening time nor lose it. A song counts once at half its length; each round of a repeated song is another listen.",
    );
}

#[test]
fn a_queue_without_a_connection() {
    let mut r = Recorder::new(false);
    let device = |r: &mut Recorder, note: &str, online: bool, available: &[&str]| {
        let available = available
            .iter()
            .map(|id| track(id, "", 0).reference())
            .collect();
        let at_ms = r.player.now_ms;
        r.feed(
            note,
            Input::Device {
                online,
                available,
                at_ms,
            },
        );
    };
    r.command(
        "play six songs",
        Origin::Ui,
        album(&["a", "b", "c", "d", "e", "f"]),
    );
    r.wait("30 s heard", 30_000);
    device(
        &mut r,
        "the connection goes: only b and e are whole on the device",
        false,
        &["b", "e"],
    );
    r.skip("next: b is there");
    r.skip("next: c and d are passed over");
    assert_eq!(r.upcoming(), ["e", "f"]);
    r.wait("e ends: nothing else is there, so it stays", 200_000);
    let state = r.core.snapshot();
    assert_eq!(state.playback, PlaybackState::Failed);
    device(&mut r, "the connection returns", true, &[]);
    r.command("play goes on", Origin::Ui, Command::Play);
    assert_eq!(r.core.snapshot().playback, PlaybackState::Playing);
    r.finish(
        "offline-queue",
        "Without a connection the queue goes on with the songs that are whole on the device, tells how many it passed over, asks for no suggestions and waits at its place when none is left.",
    );
}
