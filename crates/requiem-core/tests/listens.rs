//! What counts as a listen (#69): the same events give one listen, whatever interrupts them.

use std::collections::HashSet;

use requiem_contract::*;
use requiem_core::listens::{Delivery, Outbox};
use requiem_core::sim::SimPlayer;
use requiem_core::{Config, Rules, Session};

fn track(id: &str, seconds: u64) -> Track {
    Track {
        source: Source::Navidrome,
        id: id.into(),
        title: id.to_uppercase(),
        artist: "Ola Lenta".into(),
        album: None,
        duration_ms: Some(seconds * 1000),
    }
}

struct Device {
    core: Session,
    player: SimPlayer,
    commands: u32,
    listens: Vec<Listen>,
    announced: Vec<String>,
}

impl Device {
    fn new(gapless: bool) -> Self {
        Self::seeded(gapless, 42)
    }

    fn seeded(gapless: bool, seed: u64) -> Self {
        Self {
            core: Session::new(Config {
                session_id: SessionId::new("s1"),
                account: AccountKey::new("acct-a"),
                seed,
                capabilities: Capabilities {
                    gapless_preload: gapless,
                    ..Capabilities::default()
                },
                rules: Rules::default(),
            }),
            player: SimPlayer::new(SessionId::new("s1"), 1_790_000_000_000),
            commands: 0,
            listens: Vec::new(),
            announced: Vec::new(),
        }
    }

    fn feed(&mut self, input: Input) {
        let out = self.core.handle(input);
        for action in &out.actions {
            match action {
                Action::ReportListen { listen } => self.listens.push(listen.clone()),
                Action::NowPlaying { track, .. } => self.announced.push(track.id.clone()),
                _ => {}
            }
        }
        for envelope in self.player.apply(&out.actions) {
            self.feed(Input::Player { envelope });
        }
    }

    fn command(&mut self, command: Command) {
        self.commands += 1;
        self.feed(Input::Command {
            envelope: CommandEnvelope {
                version: CONTRACT_VERSION,
                session_id: SessionId::new("s1"),
                command_id: CommandId(format!("c{}", self.commands)),
                origin: Origin::Ui,
                base_revision: None,
                at_ms: self.player.now_ms,
                command,
            },
        });
    }

    fn event(&mut self, event: PlayerEvent) {
        self.feed(Input::Player {
            envelope: PlayerEventEnvelope {
                version: CONTRACT_VERSION,
                session_id: SessionId::new("s1"),
                at_ms: self.player.now_ms,
                entry_id: None,
                event,
            },
        });
    }

    fn play(&mut self, tracks: &[Track]) {
        self.command(Command::SetContinuation { enabled: false });
        self.command(Command::ReplaceQueue {
            tracks: tracks.to_vec(),
            start_index: 0,
            position_ms: 0,
            context: None,
            play: true,
        });
    }

    /// `seconds` of playback, sampled every `every` milliseconds as the engine reports them.
    fn sound(&mut self, seconds: u64, every: u64) {
        let mut left = seconds * 1000;
        while left > 0 {
            let step = every.min(left);
            left -= step;
            for envelope in self.player.advance(step) {
                self.feed(Input::Player { envelope });
            }
        }
    }

    fn restart(&mut self) {
        let saved = serde_json::to_string(&self.core.save()).unwrap();
        self.core = Session::restore(serde_json::from_str(&saved).unwrap()).unwrap();
        self.player = SimPlayer::new(SessionId::new("s1"), self.player.now_ms + 60_000);
    }

    fn load(&self) -> LoadId {
        self.player.current_load().unwrap().clone()
    }
}

#[test]
fn half_the_song_or_four_minutes_and_never_a_short_one() {
    for (seconds, before, after) in [(30, 14, 1), (200, 99, 1), (480, 239, 1), (3600, 239, 1)] {
        let mut d = Device::new(false);
        d.play(&[track("a", seconds)]);
        d.sound(before, 250);
        assert!(d.listens.is_empty(), "{seconds} s: counted too early");
        d.sound(after, 250);
        assert_eq!(d.listens.len(), 1, "{seconds} s");
        let listen = &d.listens[0];
        assert_eq!(listen.listened_ms, (before + after) * 1000);
        assert_eq!(listen.started_at_ms, 1_790_000_000_000);
        assert_eq!(listen.duration_ms, Some(seconds * 1000));
        assert_eq!(listen.account, AccountKey::new("acct-a"));
        d.sound(seconds.min(500) - before - after, 250);
        assert_eq!(d.listens.len(), 1, "{seconds} s: counted twice");
    }
    let mut d = Device::new(false);
    d.play(&[track("jingle", 29)]);
    d.sound(29, 250);
    assert!(d.listens.is_empty());
}

#[test]
fn half_of_an_odd_length_is_never_a_millisecond_short() {
    // The server refuses a play below half the duration it is told.
    let mut d = Device::new(false);
    let mut song = track("a", 200);
    song.duration_ms = Some(200_001);
    d.play(&[song]);
    d.sound(100, 1000);
    assert!(d.listens.is_empty());
    d.sound(1, 1000);
    let l = &d.listens[0];
    assert!(l.listened_ms as f64 / 1000.0 >= l.duration_ms.unwrap() as f64 / 1000.0 / 2.0);
}

#[test]
fn pauses_waits_jumps_and_speed_add_no_time() {
    let mut d = Device::new(false);
    d.play(&[track("a", 200)]);
    d.sound(40, 250);
    d.command(Command::Pause);
    d.player.now_ms += 600_000; // Ten minutes in silence.
    d.command(Command::Play);
    d.sound(10, 250);
    // Waiting for data: time passes, the position does not.
    let load_id = d.load();
    d.event(PlayerEvent::Buffering {
        load_id: load_id.clone(),
        position_ms: 50_000,
    });
    d.player.now_ms += 30_000;
    d.event(PlayerEvent::Playing {
        load_id: load_id.clone(),
        position_ms: 50_000,
    });
    // Jumps through the interface, and one the engine reports without warning.
    d.command(Command::Seek {
        position_ms: 120_000,
    });
    d.player.now_ms += 250;
    d.event(PlayerEvent::Progress {
        load_id: load_id.clone(),
        position_ms: 170_000,
    });
    assert!(d.listens.is_empty(), "150 s of position, 50 s heard");
    d.command(Command::Seek { position_ms: 0 });
    // At double speed ten seconds of clock are ten seconds heard.
    for i in 1..=10 {
        d.player.now_ms += 1_000;
        d.event(PlayerEvent::Progress {
            load_id: load_id.clone(),
            position_ms: i * 2_000,
        });
    }
    assert!(d.listens.is_empty());
    for i in 1..=39 {
        d.player.now_ms += 1_000;
        d.event(PlayerEvent::Progress {
            load_id: load_id.clone(),
            position_ms: 20_000 + i * 1_000,
        });
    }
    assert!(d.listens.is_empty(), "99 s heard");
    d.player.now_ms += 1_000;
    d.event(PlayerEvent::Progress {
        load_id,
        position_ms: 60_000,
    });
    assert_eq!(d.listens.len(), 1);
    assert_eq!(d.listens[0].listened_ms, 100_000);
}

#[test]
fn how_often_the_player_reports_does_not_change_the_decision() {
    let heard = |every| {
        let mut d = Device::new(false);
        d.play(&[track("a", 200)]);
        d.sound(120, every);
        assert_eq!(d.listens.len(), 1);
        d.listens.remove(0)
    };
    // A browser four times a second, a native player every second, a sleeping screen every ten.
    let (web, native, idle) = (heard(250), heard(1_000), heard(10_000));
    assert_eq!(web, native);
    assert_eq!(web, idle);
}

#[test]
fn a_preview_a_preload_and_a_burst_of_skips_are_not_listens() {
    let mut d = Device::new(true);
    let songs: Vec<_> = (0..8).map(|i| track(&format!("t{i}"), 40)).collect();
    d.play(&songs);
    d.sound(15, 250);
    d.command(Command::Preview {
        track: track("sample", 40),
        resume_after: true,
    });
    d.sound(9, 250);
    assert!(d.listens.is_empty());
    assert_eq!(d.announced, ["t0"], "a preview is not announced either");
    d.command(Command::EndPreview);
    d.sound(4, 250);
    assert!(d.listens.is_empty(), "19 of 40 s");
    d.sound(1, 250);
    assert_eq!(d.listens.len(), 1, "back from the preview, it goes on");
    assert_eq!(d.announced, ["t0"]);
    for _ in 0..5 {
        d.command(Command::Next {
            expected_current: None,
        });
        d.sound(1, 250);
    }
    assert_eq!(d.listens.len(), 1);
}

#[test]
fn every_occurrence_played_counts_once_with_its_own_identity() {
    let mut d = Device::new(true);
    d.play(&[track("a", 40), track("a", 40)]);
    d.sound(80, 250); // The second one arrives by a gapless transition.
    assert_eq!(d.listens.len(), 2);
    d.command(Command::SetRepeat {
        mode: RepeatMode::One,
    });
    d.command(Command::ReplaceQueue {
        tracks: vec![track("a", 40)],
        start_index: 0,
        position_ms: 0,
        context: None,
        play: true,
    });
    d.sound(120, 250);
    assert_eq!(d.listens.len(), 5, "three rounds of the repeated song");
    let ids: HashSet<_> = d.listens.iter().map(|l| l.id.clone()).collect();
    assert_eq!(ids.len(), 5);
    for id in ids {
        let groups: Vec<_> = id.split('-').map(str::len).collect();
        assert_eq!(groups, [8, 4, 4, 4, 12], "{id}");
        assert!(id.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
    }
    assert_eq!(
        d.announced.len(),
        6,
        "and the fourth round has just started"
    );
}

#[test]
fn play_after_the_end_starts_the_song_again() {
    for reopened in [false, true] {
        let mut d = Device::new(false);
        d.play(&[track("a", 40)]);
        d.sound(40, 250);
        assert_eq!(d.core.snapshot().playback, PlaybackState::Ended);
        if reopened {
            d.restart();
        }
        d.command(Command::Play);
        assert_eq!(d.core.snapshot().position_ms, 0);
        d.sound(20, 250);
        assert_eq!(d.listens.len(), 2, "another play, another listen");
        assert_ne!(d.listens[0].id, d.listens[1].id);
    }
}

#[test]
fn a_restart_or_a_lost_engine_goes_on_with_the_same_listen() {
    let mut d = Device::new(false);
    d.play(&[track("mix", 3_600)]);
    d.sound(100, 1_000);
    d.restart();
    d.command(Command::Play);
    d.sound(100, 1_000);
    for envelope in d.player.lose_engine() {
        d.feed(Input::Player { envelope });
    }
    d.command(Command::Play);
    d.sound(39, 1_000);
    assert!(d.listens.is_empty());
    d.sound(1, 1_000);
    assert_eq!(d.listens.len(), 1);
    assert_eq!(d.listens[0].started_at_ms, 1_790_000_000_000);
    // Counted: opening the app again in the same long mix does not count it a second time.
    d.restart();
    d.command(Command::Play);
    d.sound(600, 1_000);
    assert_eq!(d.listens.len(), 1);
}

#[test]
fn a_restart_that_forgot_the_report_repeats_the_same_identity() {
    let mut d = Device::new(false);
    d.play(&[track("a", 200)]);
    d.sound(95, 1_000);
    let saved = d.core.save();
    d.sound(10, 1_000);
    d.core = Session::restore(saved).unwrap();
    d.player = SimPlayer::new(SessionId::new("s1"), d.player.now_ms);
    d.command(Command::Play);
    d.sound(10, 1_000);
    assert_eq!(d.listens.len(), 2);
    assert_eq!(d.listens[0].id, d.listens[1].id, "the server keeps one");
}

#[test]
fn another_account_never_inherits_what_was_heard() {
    let mut d = Device::new(false);
    d.play(&[track("a", 200)]);
    d.sound(99, 1_000);
    let old = d.load();
    d.feed(Input::AccountChanged {
        account: AccountKey::new("acct-b"),
        at_ms: d.player.now_ms,
    });
    d.player.now_ms += 1_000;
    d.event(PlayerEvent::Progress {
        load_id: old,
        position_ms: 100_000,
    });
    assert!(d.listens.is_empty());
    d.play(&[track("a", 200)]);
    d.sound(100, 1_000);
    assert_eq!(d.listens.len(), 1);
    assert_eq!(d.listens[0].account, AccountKey::new("acct-b"));
    assert_eq!(d.listens[0].listened_ms, 100_000);
}

#[test]
fn two_devices_of_one_account_never_share_an_identity() {
    let mut ids = HashSet::new();
    for seed in 0..500 {
        let mut d = Device::seeded(false, seed);
        d.play(&[track("a", 40)]);
        d.sound(20, 1_000);
        assert!(ids.insert(d.listens.remove(0).id), "seed {seed}");
    }
}

// ── Delivery ───────────────────────────────────────────────────────────────

/// A server that keeps one play per account and id, as `/api/listening/events` does.
#[derive(Default)]
struct Server {
    kept: HashSet<(AccountKey, String)>,
    requests: usize,
}

impl Server {
    fn receive(&mut self, account: &AccountKey, id: &str) -> Option<u16> {
        self.requests += 1;
        self.kept.insert((account.clone(), id.to_owned()));
        Some(202)
    }
}

fn reopen(outbox: Outbox<String>) -> Outbox<String> {
    serde_json::from_str(&serde_json::to_string(&outbox).unwrap()).unwrap()
}

#[test]
fn a_lost_answer_and_a_restart_leave_one_play_on_the_server() {
    let ana = AccountKey::new("server-1/ana");
    let (mut server, mut outbox) = (Server::default(), Outbox::default());
    for id in ["p1", "p2"] {
        outbox
            .keep(ana.clone(), id.into(), format!("{{{id}}}"))
            .unwrap();
    }
    // Offline: nothing leaves, nothing is lost.
    assert!(!outbox.settle(&ana, "p1", Delivery::of(None, false)));
    // The server keeps the first one and its answer never arrives.
    let first = outbox.next(&ana).unwrap().clone();
    server.receive(&ana, &first.id);
    assert!(!outbox.settle(&ana, &first.id, Delivery::of(None, false)));
    outbox = reopen(outbox);
    while let Some(w) = outbox.next(&ana).cloned() {
        assert_eq!(w.event, format!("{{{}}}", w.id), "sent as it was kept");
        let status = server.receive(&ana, &w.id);
        assert!(outbox.settle(&ana, &w.id, Delivery::of(status, false)));
    }
    assert_eq!((server.kept.len(), server.requests), (2, 3));
    // A decision repeated after a restart does not queue it again while it waits.
    outbox
        .keep(ana.clone(), "p3".into(), "first".into())
        .unwrap();
    outbox
        .keep(ana.clone(), "p3".into(), "second".into())
        .unwrap();
    assert_eq!(outbox.waiting(&ana), 1);
    assert_eq!(outbox.next(&ana).unwrap().event, "first");
}

#[test]
fn a_change_of_account_before_confirming_keeps_each_play_with_its_owner() {
    let (ana, bruno) = (AccountKey::new("s1/ana"), AccountKey::new("s1/bruno"));
    let elsewhere = AccountKey::new("s2/ana");
    let mut outbox = Outbox::default();
    outbox
        .keep(ana.clone(), "p1".into(), String::new())
        .unwrap();
    outbox
        .keep(elsewhere.clone(), "p1".into(), String::new())
        .unwrap();
    assert!(outbox.next(&bruno).is_none());
    // Bruno's session answers for Ana's play: a 401 or a session 409 never discards it.
    for status in [401, 409, 500, 502] {
        assert!(!outbox.settle(&ana, "p1", Delivery::of(Some(status), false)));
    }
    assert!(
        outbox.settle(&bruno, "p1", Delivery::Confirmed),
        "not his: nothing leaves"
    );
    assert_eq!((outbox.waiting(&ana), outbox.waiting(&elsewhere)), (1, 1));
    assert!(outbox.settle(&ana, "p1", Delivery::Confirmed));
    assert_eq!((outbox.waiting(&ana), outbox.waiting(&elsewhere)), (0, 1));
}

#[test]
fn a_refused_play_steps_aside_and_a_full_outbox_says_so() {
    let ana = AccountKey::new("s1/ana");
    let mut outbox = Outbox::default();
    outbox
        .keep(ana.clone(), "bad".into(), String::new())
        .unwrap();
    outbox
        .keep(ana.clone(), "good".into(), String::new())
        .unwrap();
    assert!(outbox.settle(&ana, "bad", Delivery::of(Some(422), false)));
    assert_eq!(outbox.next(&ana).unwrap().id, "good");
    assert_eq!((outbox.waiting(&ana), outbox.refused(&ana)), (1, 1));
    for i in 1..Outbox::<String>::LIMIT {
        outbox
            .keep(ana.clone(), format!("p{i}"), String::new())
            .unwrap();
    }
    assert!(
        outbox
            .keep(ana.clone(), "one more".into(), String::new())
            .is_err()
    );
    let bruno = AccountKey::new("s1/bruno");
    assert!(outbox.keep(bruno, "his".into(), String::new()).is_ok());
}

/// The table the web replays too (`frontend/tests/listenDelivery.test.js`).
#[test]
fn every_client_reads_the_servers_answer_the_same_way() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/contracts/listens/delivery.json");
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 8);
    for case in cases {
        let status = case["status"].as_u64().map(|s| s as u16);
        let conflict = case["detail"] == "event id already used with different content";
        let expected: Delivery = serde_json::from_value(case["delivery"].clone()).unwrap();
        assert_eq!(Delivery::of(status, conflict), expected, "{case}");
    }
}
