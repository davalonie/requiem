//! Copies, downloads and playback without a connection (#70), against a simulated device.

use std::collections::BTreeMap;

use requiem_contract::*;
use requiem_core::offline::*;
use requiem_core::sim::{Behaviour, SimPlayer};
use requiem_core::{Config, Rules, Session};
use serde_json::Value;

const MIB: u64 = 1 << 20;
const WIFI: Connection = Connection {
    online: true,
    metered: false,
    poor: false,
};
const MOBILE: Connection = Connection {
    online: true,
    metered: true,
    poor: false,
};
const NONE: Connection = Connection {
    online: false,
    metered: false,
    poor: false,
};

fn library(id: &str) -> TrackRef {
    TrackRef {
        source: Source::Navidrome,
        id: id.into(),
    }
}

/// Files on a device: downloads apart, and a cache whose own engine drops what was used longest ago.
struct Disk {
    account: AccountKey,
    downloads: BTreeMap<String, bool>,
    cache: Vec<(String, u64, u64)>, // key, kept, total; the most recent last
    limit: u64,
}

impl Disk {
    fn new(account: &str, limit: u64) -> Self {
        Self {
            account: AccountKey::new(account),
            downloads: BTreeMap::new(),
            cache: Vec::new(),
            limit,
        }
    }

    fn stream(&mut self, id: &str, variant: Variant, kept: u64, total: u64) {
        let key = copy_key(&self.account, &library(id), Some(variant));
        self.cache.retain(|(k, ..)| *k != key);
        self.cache.push((key, kept, total));
        while self.cache.iter().map(|c| c.1).sum::<u64>() > self.limit {
            self.cache.remove(0);
        }
    }

    fn download(&mut self, id: &str, whole: bool) {
        self.downloads
            .insert(copy_key(&self.account, &library(id), None), whole);
    }

    fn copies(&self, id: &str) -> Copies {
        let track = library(id);
        Copies {
            downloaded: self.downloads.get(&copy_key(&self.account, &track, None)) == Some(&true),
            cached: [Variant::Light, Variant::Saving, Variant::Original]
                .into_iter()
                .filter_map(|variant| {
                    let key = copy_key(&self.account, &track, Some(variant));
                    let (_, kept, total) = self.cache.iter().find(|c| c.0 == key)?;
                    Some(CachedCopy {
                        variant,
                        from_start_bytes: *kept,
                        whole: kept == total,
                    })
                })
                .collect(),
        }
    }

    fn ask(&self, id: &str, connection: Connection, saver: DataSaver) -> CopyRequest {
        CopyRequest {
            account: self.account.clone(),
            track: library(id),
            connection,
            saver,
            copies: self.copies(id),
            resumed: false,
        }
    }
}

fn pick(variant: Variant, place: Place) -> Option<CopyChoice> {
    Some(CopyChoice { variant, place })
}

#[test]
fn a_part_of_a_song_is_never_available_offline() {
    let mut disk = Disk::new("s1/ana", 100 * MIB);
    disk.stream("part", Variant::Light, 4 * MIB - 1, 4 * MIB);
    disk.stream("whole", Variant::Saving, 2 * MIB, 2 * MIB);
    disk.download("going", false);
    disk.download("done", true);
    let mut chooser = Chooser::default();
    for (id, expected) in [
        ("part", None),
        ("going", None),
        ("never heard", None),
        ("whole", pick(Variant::Saving, Place::Cache)),
        ("done", pick(Variant::Original, Place::Download)),
    ] {
        assert_eq!(plays_offline(&disk.copies(id)), expected.is_some(), "{id}");
        let r = disk.ask(id, NONE, DataSaver::Never);
        assert_eq!(chooser.choose(&r, 0), expected, "{id}");
    }
}

#[test]
fn a_finished_download_survives_emptying_and_filling_the_cache() {
    let mut disk = Disk::new("s1/ana", 10 * MIB);
    disk.download("kept", true);
    disk.stream("kept", Variant::Light, 4 * MIB, 4 * MIB);
    for n in 0..20 {
        disk.stream(&format!("t{n}"), Variant::Light, 4 * MIB, 4 * MIB);
    }
    assert!(disk.copies("kept").cached.is_empty(), "the cache let it go");
    disk.cache.clear();
    assert!(plays_offline(&disk.copies("kept")));
    let r = disk.ask("kept", MOBILE, DataSaver::Always);
    assert_eq!(
        Chooser::default().choose(&r, 0),
        pick(Variant::Original, Place::Download),
        "and it costs no data"
    );
}

#[test]
fn copies_of_another_account_server_or_variant_are_never_mixed() {
    let mut keys = std::collections::HashSet::new();
    for account in ["s1/ana", "s1/bruno", "s2/ana"] {
        for source in [Source::Navidrome, Source::Youtube, Source::AuthorizedHttp] {
            for id in ["a", "b", "1:a|ligera"] {
                for variant in [
                    None,
                    Some(Variant::Light),
                    Some(Variant::Saving),
                    Some(Variant::Original),
                ] {
                    let track = TrackRef {
                        source,
                        id: id.into(),
                    };
                    assert!(keys.insert(copy_key(&AccountKey::new(account), &track, variant)));
                }
            }
        }
    }
    let mut ana = Disk::new("s1/ana", 100 * MIB);
    ana.stream("a", Variant::Light, 5, 5);
    ana.download("a", true);
    let bruno = Disk {
        account: AccountKey::new("s1/bruno"),
        ..ana
    };
    assert_eq!(bruno.copies("a"), Copies::default());
}

#[test]
fn the_network_changes_the_next_song_and_never_the_one_playing() {
    let disk = Disk::new("s1/ana", 100 * MIB);
    let mut chooser = Chooser::default();
    let start = |c: &mut Chooser, id, net| c.choose(&disk.ask(id, net, DataSaver::MobileData), 0);
    let resume = |c: &mut Chooser, id, net| {
        c.choose(
            &CopyRequest {
                resumed: true,
                ..disk.ask(id, net, DataSaver::MobileData)
            },
            0,
        )
    };
    assert_eq!(
        start(&mut chooser, "a", WIFI),
        pick(Variant::Light, Place::Network)
    );
    assert_eq!(
        resume(&mut chooser, "a", MOBILE),
        pick(Variant::Light, Place::Network)
    );
    assert_eq!(
        start(&mut chooser, "b", MOBILE),
        pick(Variant::Saving, Place::Network)
    );
    assert_eq!(
        resume(&mut chooser, "b", WIFI),
        pick(Variant::Saving, Place::Network)
    );
    assert_eq!(
        start(&mut chooser, "b", WIFI),
        pick(Variant::Light, Place::Network),
        "played again"
    );
    assert_eq!(
        resume(&mut chooser, "a", NONE),
        None,
        "no connection and no copy"
    );
}

#[test]
fn a_copy_the_server_cannot_give_goes_to_the_next_for_a_while() {
    let disk = Disk::new("s1/ana", 100 * MIB);
    let mut chooser = Chooser::default();
    let r = disk.ask("a", MOBILE, DataSaver::Always);
    assert_eq!(chooser.choose(&r, 0), pick(Variant::Saving, Place::Network));
    assert_eq!(
        chooser.refused(&r, Variant::Saving, 0),
        pick(Variant::Light, Place::Network)
    );
    let again = CopyRequest {
        resumed: true,
        ..r.clone()
    };
    assert_eq!(
        chooser.choose(&again, 1),
        pick(Variant::Light, Place::Network),
        "kept for this play"
    );
    assert_eq!(
        chooser.choose(&r, 599_999),
        pick(Variant::Light, Place::Network)
    );
    assert_eq!(
        chooser.choose(&r, 600_000),
        pick(Variant::Saving, Place::Network)
    );
    assert_eq!(
        chooser.refused(&r, Variant::Light, 600_000),
        pick(Variant::Original, Place::Network)
    );
    assert_eq!(chooser.refused(&r, Variant::Original, 600_000), None);
}

/// The table every adapter replays: the same network and copies give the same copy.
#[test]
fn the_shared_choices_hold() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/contracts/offline/choices.json");
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 12);
    for case in cases {
        let request: CopyRequest = serde_json::from_value(case["request"].clone()).unwrap();
        let expected: Option<CopyChoice> = serde_json::from_value(case["choice"].clone()).unwrap();
        assert_eq!(
            Chooser::default().choose(&request, 0),
            expected,
            "{}",
            case["note"]
        );
    }
}

// ── The start of the next song ─────────────────────────────────────────────

const GOOD: Hand = Hand {
    playing: true,
    buffered_ahead_ms: 30_000,
    loaded_to_end: false,
    slow: false,
    in_order: true,
};

#[test]
fn the_next_start_follows_the_queue_and_never_the_current_songs_needs() {
    let (a, b) = (library("a"), library("b"));
    let mut next = NextStart::default();
    for hand in [
        Hand {
            playing: false,
            ..GOOD
        },
        Hand {
            buffered_ahead_ms: 19_999,
            ..GOOD
        },
        Hand {
            loaded_to_end: true,
            ..GOOD
        },
        Hand {
            slow: true,
            in_order: false,
            ..GOOD
        },
    ] {
        assert_eq!(next.plan(Some(&a), hand, 0), StartPlan::default());
    }
    assert_eq!(next.plan(Some(&a), GOOD, 0).start, Some(a.clone()));
    assert_eq!(
        next.plan(Some(&a), GOOD, 1),
        StartPlan::default(),
        "one request"
    );
    // The person puts another song next: the first one stops and may come back later.
    let changed = next.plan(Some(&b), GOOD, 2);
    assert_eq!(
        (changed.cancel, changed.start),
        (Some(a.clone()), Some(b.clone()))
    );
    next.done(&b);
    assert_eq!(
        next.plan(Some(&b), GOOD, 3),
        StartPlan::default(),
        "already brought"
    );
    assert_eq!(next.plan(Some(&a), GOOD, 4).start, Some(a.clone()));
    assert_eq!(next.plan(None, GOOD, 5).cancel, Some(a), "nothing follows");
    let outside = TrackRef {
        source: Source::Youtube,
        id: "abcdefghijk".into(),
    };
    assert_eq!(next.plan(Some(&outside), GOOD, 6), StartPlan::default());
}

// ── Transfers ──────────────────────────────────────────────────────────────

fn transfer(account: &str, id: &str, kind: TransferKind, bytes: u64) -> Transfer {
    Transfer {
        account: AccountKey::new(account),
        track: library(id),
        kind,
        bytes,
    }
}

fn moment(account: Option<&str>, connection: Connection) -> Moment {
    Moment {
        account: account.map(AccountKey::new),
        connection,
        free_bytes: 10_000 * MIB,
        battery_low: false,
        song_starting: false,
    }
}

#[test]
fn downloads_go_first_two_at_a_time_and_what_is_kept_on_wifi_waits() {
    use TransferKind::*;
    let mut wanted = vec![transfer("a", "p", Prefill, 4)];
    wanted.extend((0..3).map(|n| transfer("a", &format!("d{n}"), Download, 4)));
    let turns_now = |wanted: &[Transfer], m: &Moment| turns(wanted, &Storage::default(), m);
    let wifi = moment(Some("a"), WIFI);
    assert_eq!(
        turns_now(&wanted, &wifi),
        [Turn::Queued, Turn::Run, Turn::Run, Turn::Queued]
    );
    assert_eq!(turns_now(&wanted[..1], &wifi), [Turn::Run]);
    let starting = Moment {
        song_starting: true,
        ..wifi.clone()
    };
    assert!(
        turns_now(&wanted, &starting)
            .iter()
            .all(|t| *t == Turn::SongStarting)
    );
    let low = Moment {
        battery_low: true,
        ..wifi
    };
    assert_eq!(turns_now(&wanted[..2], &low), [Turn::BatteryLow, Turn::Run]);
}

#[test]
fn signing_out_losing_the_connection_or_leaving_wifi_stops_transfers_without_losing_them() {
    use TransferKind::*;
    let wanted = [
        transfer("a", "d", Download, 4),
        transfer("a", "p", Prefill, 4),
    ];
    let storage = Storage::default();
    let all = |m: &Moment, s: &Storage| turns(&wanted, s, m);
    assert_eq!(all(&moment(None, WIFI), &storage), [Turn::OtherAccount; 2]);
    assert_eq!(
        all(&moment(Some("b"), WIFI), &storage),
        [Turn::OtherAccount; 2]
    );
    assert_eq!(all(&moment(Some("a"), NONE), &storage), [Turn::Offline; 2]);
    assert_eq!(
        all(&moment(Some("a"), MOBILE), &storage),
        [Turn::MobileData; 2]
    );
    let allowed = Storage {
        download_on_mobile_data: true,
        ..Storage::default()
    };
    assert_eq!(
        all(&moment(Some("a"), MOBILE), &allowed),
        [Turn::Run, Turn::MobileData]
    );
    let off = Storage {
        keep_on_wifi: false,
        ..storage
    };
    assert_eq!(
        all(&moment(Some("a"), WIFI), &off),
        [Turn::Run, Turn::SwitchedOff]
    );
}

#[test]
fn without_room_a_download_says_so_and_a_smaller_one_goes_on() {
    use TransferKind::Download;
    let wanted = [
        transfer("a", "big", Download, 300 * MIB),
        transfer("a", "small", Download, 5 * MIB),
    ];
    let room = |free| Moment {
        free_bytes: free,
        ..moment(Some("a"), WIFI)
    };
    let turns_with = |free| turns(&wanted, &Storage::default(), &room(free));
    assert_eq!(
        turns_with(RESERVE_BYTES + 100 * MIB),
        [Turn::NoSpace, Turn::Run]
    );
    assert_eq!(turns_with(RESERVE_BYTES), [Turn::NoSpace, Turn::NoSpace]);
    assert_eq!(turns_with(0), [Turn::NoSpace, Turn::NoSpace]);
    // Two that fit one by one but not together.
    assert_eq!(
        turns_with(RESERVE_BYTES + 302 * MIB),
        [Turn::Run, Turn::NoSpace]
    );
}

#[test]
fn wifi_keeps_the_weekly_list_then_favourites_then_the_most_played_within_its_part() {
    let c = |id: &str, bytes, here| Candidate {
        id: id.into(),
        bytes,
        here,
    };
    let storage = Storage {
        cache_bytes: 1_000,
        ..Storage::default()
    }; // 400 for this
    let weekly = [c("w1", 100, false), c("w2", 100, true)];
    let favourites = [c("w1", 100, false), c("f1", 100, false), c("", 1, false)];
    let most = [c("m1", 100, false), c("m2", 1, false)];
    assert_eq!(
        prefill([&weekly, &favourites, &most], &storage),
        ["w1", "f1", "m1"]
    );
    assert!(
        prefill(
            [&weekly, &[], &[]],
            &Storage {
                cache_bytes: 0,
                ..storage
            }
        )
        .is_empty()
    );
}

#[test]
fn a_collection_is_available_only_when_every_song_is_whole() {
    use Stage::*;
    let p = Progress::of([Whole, Pending, Failed]);
    assert_eq!((p.whole, p.failed, p.total), (1, 1, 3));
    assert!(!p.complete() && p.running());
    let p = Progress::of([Whole, Failed]);
    assert!(
        !p.complete() && !p.running(),
        "it ended, and not everything is here"
    );
    assert!(Progress::of([Whole, Whole]).complete());
}

// ── Playback without a connection ──────────────────────────────────────────

struct Phone {
    core: Session,
    player: SimPlayer,
    commands: u32,
    skipped: Vec<u32>,
    requests: usize,
}

impl Phone {
    fn new(gapless: bool) -> Self {
        Self {
            core: Session::new(Config {
                session_id: SessionId::new("s1"),
                account: AccountKey::new("s1/ana"),
                seed: 1,
                capabilities: Capabilities {
                    gapless_preload: gapless,
                    ..Capabilities::default()
                },
                rules: Rules::default(),
            }),
            player: SimPlayer::new(SessionId::new("s1"), 0),
            commands: 0,
            skipped: Vec::new(),
            requests: 0,
        }
    }

    fn feed(&mut self, input: Input) {
        let out = self.core.handle(input);
        for a in &out.actions {
            match a {
                Action::SkippedOffline { skipped } => self.skipped.push(*skipped),
                Action::RequestSuggestions { .. } => self.requests += 1,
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

    fn play(&mut self, ids: &[&str]) {
        self.command(Command::ReplaceQueue {
            tracks: ids
                .iter()
                .map(|id| Track {
                    source: Source::Navidrome,
                    id: (*id).into(),
                    title: id.to_uppercase(),
                    artist: "Ola Lenta".into(),
                    album: None,
                    duration_ms: Some(200_000),
                })
                .collect(),
            start_index: 0,
            position_ms: 0,
            context: None,
            play: true,
        });
    }

    fn wait(&mut self, ms: u64) {
        for envelope in self.player.advance(ms) {
            self.feed(Input::Player { envelope });
        }
    }

    /// The connection goes: the songs named are whole on the phone, every other one fails to load.
    fn offline(&mut self, here: &[&str], queued: &[&str]) {
        for id in queued {
            let plays = here.contains(id);
            self.player.script(
                id,
                if plays {
                    Behaviour::Plays
                } else {
                    Behaviour::FailsToLoad {
                        code: ErrorCode::NetworkUnavailable,
                        retryable: true,
                    }
                },
            );
        }
        self.feed(Input::Device {
            online: false,
            available: here.iter().map(|id| library(id)).collect(),
            at_ms: self.player.now_ms,
        });
    }

    fn online(&mut self, queued: &[&str]) {
        for id in queued {
            self.player.script(id, Behaviour::Plays);
        }
        self.feed(Input::Device {
            online: true,
            available: Vec::new(),
            at_ms: self.player.now_ms,
        });
    }

    fn fail(&mut self) {
        let load_id = self.player.current_load().unwrap().clone();
        self.feed(Input::Player {
            envelope: PlayerEventEnvelope {
                version: CONTRACT_VERSION,
                session_id: SessionId::new("s1"),
                at_ms: self.player.now_ms,
                entry_id: None,
                event: PlayerEvent::Error {
                    load_id,
                    code: ErrorCode::NetworkUnavailable,
                    retryable: true,
                },
            },
        });
    }

    fn current(&self) -> &str {
        let s = self.core.snapshot();
        let id = s.current.as_ref().unwrap();
        &s.entries
            .iter()
            .find(|e| e.entry_id == *id)
            .unwrap()
            .track
            .id
    }
}

const QUEUE: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

#[test]
fn offline_the_queue_goes_on_with_the_next_song_that_is_here() {
    for gapless in [false, true] {
        let mut p = Phone::new(gapless);
        p.play(&QUEUE);
        p.wait(150_000);
        p.offline(&["d", "f"], &QUEUE);
        assert_eq!(p.current(), "a", "what is loaded goes on sounding");
        p.wait(50_000); // a ends
        assert_eq!(
            (p.current(), p.player.playing_track()),
            ("d", Some("d")),
            "gapless {gapless}"
        );
        p.command(Command::Next {
            expected_current: None,
        });
        assert_eq!(p.current(), "f");
        p.command(Command::Previous {
            expected_current: None,
        });
        assert_eq!(p.current(), "d", "and back to one that is here");
        if !gapless {
            assert_eq!(p.skipped, [2, 1]);
        }
    }
}

#[test]
fn a_song_that_breaks_goes_on_from_its_copy_or_leaves_its_place() {
    let mut p = Phone::new(false);
    p.play(&QUEUE);
    p.wait(60_000);
    // The stream breaks, but this song is whole on the phone in another copy.
    p.offline(&["a", "c"], &QUEUE);
    p.fail();
    let s = p.core.snapshot();
    assert_eq!(
        (p.current(), s.position_ms, s.playback),
        ("a", 60_000, PlaybackState::Playing)
    );
    p.command(Command::Next {
        expected_current: None,
    });
    p.wait(30_000);
    // Now c breaks too and nothing else is here: it stops there, at its second.
    p.offline(&[], &QUEUE);
    p.fail();
    let s = p.core.snapshot();
    assert_eq!(
        (p.current(), s.position_ms, s.playback),
        ("c", 30_000, PlaybackState::Failed)
    );
    let error = s.last_error.as_ref().unwrap();
    assert_eq!(
        (error.code, error.retryable),
        (ErrorCode::NetworkUnavailable, true)
    );
    p.online(&QUEUE);
    p.command(Command::Play);
    let s = p.core.snapshot();
    assert_eq!(
        (p.current(), s.position_ms, s.playback),
        ("c", 30_000, PlaybackState::Playing)
    );
}

#[test]
fn with_nothing_here_the_next_song_waits_for_the_connection() {
    let mut p = Phone::new(false);
    p.play(&QUEUE[..2]);
    let asked = p.requests;
    p.wait(100_000);
    p.offline(&[], &QUEUE);
    p.wait(100_000);
    let s = p.core.snapshot();
    assert_eq!(
        (p.current(), s.position_ms, s.playback),
        ("b", 0, PlaybackState::Failed)
    );
    assert_eq!(p.requests, asked, "nobody is asked without a connection");
    p.online(&QUEUE);
    p.command(Command::Play);
    assert_eq!(p.player.playing_track(), Some("b"));
}

#[test]
fn the_next_songs_to_prepare_follow_the_real_order() {
    let mut p = Phone::new(false);
    p.command(Command::SetContinuation { enabled: false });
    p.play(&QUEUE[..4]);
    let next = |p: &Phone, n| {
        p.core
            .upcoming(n)
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(next(&p, 2), ["b", "c"]);
    p.command(Command::SkipTo {
        entry_id: EntryId::new("e4"),
    });
    assert!(next(&p, 2).is_empty());
    p.command(Command::SetRepeat {
        mode: RepeatMode::All,
    });
    assert_eq!(next(&p, 2), ["a", "b"]);
    p.command(Command::SetRepeat {
        mode: RepeatMode::One,
    });
    assert!(next(&p, 2).is_empty());
}
