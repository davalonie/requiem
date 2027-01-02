//! The playback session of the iPhone (#55): Requiem Core and what the page knows of each song, beside it.
//!
//! Core decides the queue, its order, every change of song, what counts as a listen and what to do without a connection.
//! [`Live`] only translates, as `host.js` does in the browser and `PlaybackHost.kt` on Android, and nothing here chooses a
//! song. It asks for nothing by itself: what Core wants done waits in [`Live::wishes`] for whoever holds the session.

use std::collections::{HashMap, HashSet, VecDeque};

use requiem_contract::{
    AccountKey, Action, Availability, CONTRACT_VERSION, Capabilities, Command, CommandEnvelope,
    CommandId, EntryId, EntryOrigin, Input, Listen, LoadId, Millis, Origin, PlayerEvent,
    PlayerEventEnvelope, SessionId, ShuffleMode, Snapshot, Source, Suggestion, SuggestionBatch,
    SuggestionRequest, Track, TrackRef,
};
use requiem_core::{Config, Rules, Saved, Session};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Grouped skips settle after Core's window (1.5 s): a tick a little later reports them once.
const SETTLE_MS: Millis = 1_600;

/// What the player must do.
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Load {
        load: LoadId,
        song: Song,
        position_ms: Millis,
        play: bool,
    },
    /// Some seconds from the middle of the song, over the queue.
    Preview {
        load: LoadId,
        song: Song,
        limit_ms: Millis,
    },
    Preload {
        load: LoadId,
        song: Song,
    },
    CancelPreload(LoadId),
    Play(LoadId),
    Pause(LoadId),
    Seek(LoadId, Millis),
    Stop,
}

/// What Core wants done, in order.
#[derive(Debug)]
pub enum Wish {
    Player(Order),
    /// Songs to go on with. The answer goes to [`Live::suggested`].
    Suggest {
        request: SuggestionRequest,
        exclude: Vec<String>,
        last: Option<Value>,
    },
    NowPlaying(Song),
    Listened(Listen, Song),
    SkippedOffline(u32),
    /// Worth keeping at once: a restart must not lose it, nor count a listen again.
    Save,
}

/// A song of the queue: who it is, and all that the page knows of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub track: Track,
    pub page: Value,
}

impl Song {
    pub fn library(&self) -> bool {
        self.track.source == Source::Navidrome
    }

    /// Where the person's server has its audio.
    pub fn path(&self) -> String {
        let id = segment(&self.track.id);
        match self.track.source {
            Source::Navidrome => format!("/api/stream/{id}"),
            Source::Youtube => format!("/api/preview/{id}"),
            Source::AuthorizedHttp => format!("/api/external/{id}"),
        }
    }
}

/// An id in an address, whatever it has inside.
fn segment(id: &str) -> String {
    id.bytes()
        .map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What is kept for the next start.
#[derive(Serialize, Deserialize)]
struct Kept {
    core: Saved,
    songs: HashMap<String, Value>,
}

pub struct Live {
    core: Session,
    songs: HashMap<String, Value>,
    wishes: Vec<Wish>,
    heard: VecDeque<String>,
    dismissed: VecDeque<String>,
    commands: u64,
    settle_at: Option<Millis>,
    /// The load that sounds, or is going to.
    load: Option<LoadId>,
    shuffle: ShuffleMode,
}

fn key(track: &Track) -> String {
    reference_key(&track.reference())
}

fn reference_key(track: &TrackRef) -> String {
    let source = match track.source {
        Source::Navidrome => "navidrome",
        Source::Youtube => "youtube",
        Source::AuthorizedHttp => "authorized_http",
    };
    format!("{source}:{}", track.id)
}

fn remember(list: &mut VecDeque<String>, key: String, most: usize) {
    list.push_back(key);
    if list.len() > most {
        list.pop_front();
    }
}

fn text(value: &Value, name: &str) -> Option<String> {
    let text = value.get(name)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The contract's form of a song of the page: a library one is its `id`, an outside one says who it is in `_musicTrack`,
/// or in `musicTrack` when the page had it from here.
pub fn track_of(page: &Value) -> Option<Track> {
    let about = ["_musicTrack", "musicTrack"]
        .into_iter()
        .find_map(|name| page.get(name).filter(|v| v.is_object()));
    let (source, id) = match about {
        Some(about) => (
            serde_json::from_value(about.get("source")?.clone()).ok()?,
            text(about, "source_id")?,
        ),
        None => (Source::Navidrome, text(page, "id")?),
    };
    let from = about.unwrap_or(page);
    let seconds = [from, page]
        .iter()
        .find_map(|v| v.get("duration")?.as_f64())
        .filter(|s| *s > 0.0);
    Some(Track {
        source,
        id,
        title: text(from, "title").unwrap_or_else(|| "Unknown".into()),
        artist: text(from, "artist").unwrap_or_else(|| "Unknown".into()),
        album: text(from, "album"),
        duration_ms: seconds.map(|s| (s * 1_000.0).round() as Millis),
    })
}

/// An entry whose details were lost still plays.
fn fallback(track: &Track) -> Value {
    let source = serde_json::to_value(track.source).unwrap_or_default();
    let seconds = track.duration_ms.map(|ms| ms as f64 / 1_000.0);
    let id = match track.source {
        Source::Navidrome => track.id.clone(),
        Source::Youtube => format!("youtube|{}", track.id),
        Source::AuthorizedHttp => format!("authorized_http|{}", track.id),
    };
    let mut page = json!({"id": id, "title": track.title, "artist": track.artist, "album": track.album, "duration": seconds,
        "musicTrack": {"source": source, "source_id": track.id, "title": track.title, "artist": track.artist,
            "album": track.album.clone().unwrap_or_default(), "duration": seconds}});
    if track.source == Source::Navidrome {
        page["coverArt"] = json!(track.id);
    }
    page
}

impl Live {
    /// The session of `account`: the one kept in `saved`, or an empty one when it is missing, damaged or another
    /// account's. Never a half-restored queue.
    pub fn open(account: &str, saved: Option<&str>, seed: u64) -> Self {
        let kept = saved
            .and_then(|text| serde_json::from_str::<Kept>(text).ok())
            .filter(|kept| kept.core.snapshot.account.as_str() == account)
            .and_then(|kept| Some((Session::restore(kept.core).ok()?, kept.songs)));
        let (core, songs) = kept.unwrap_or_else(|| (Self::empty(account, seed), HashMap::new()));
        let shuffle = match core.snapshot().shuffle {
            ShuffleMode::Off => ShuffleMode::Classic,
            mode => mode,
        };
        Self {
            core,
            songs,
            wishes: Vec::new(),
            heard: VecDeque::new(),
            dismissed: VecDeque::new(),
            commands: 0,
            settle_at: None,
            load: None,
            shuffle,
        }
    }

    fn empty(account: &str, seed: u64) -> Session {
        Session::new(Config {
            session_id: SessionId::new(format!("ios-{seed:x}")),
            account: AccountKey::new(account),
            seed,
            capabilities: Capabilities {
                gapless_preload: true,
                background_playback: true,
                media_controls: true,
                offline_downloads: true,
                ..Capabilities::default()
            },
            rules: Rules::default(),
        })
    }

    pub fn saved(&self) -> Option<String> {
        let core = self.core.save();
        if core.snapshot.entries.is_empty() {
            return None; // Nothing to go on with.
        }
        let songs = core.snapshot.entries.iter().filter_map(|e| {
            let key = key(&e.track);
            Some((key.clone(), self.songs.get(&key)?.clone()))
        });
        let songs = songs.collect();
        serde_json::to_string(&Kept { core, songs }).ok()
    }

    pub fn snapshot(&self) -> &Snapshot {
        self.core.snapshot()
    }

    pub fn wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    /// The load that sounds, or is going to.
    pub fn load(&self) -> Option<&LoadId> {
        self.load.as_ref()
    }

    /// When [`Self::tick`] is next of use.
    pub fn due(&self) -> Option<Millis> {
        self.settle_at
    }

    // ---- What the page sees.

    /// What the page knows of a song, or what can be said of it.
    pub fn page(&self, track: &Track) -> Value {
        self.songs
            .get(&key(track))
            .cloned()
            .unwrap_or_else(|| fallback(track))
    }

    fn song(&self, track: &Track) -> Song {
        Song {
            track: track.clone(),
            page: self.page(track),
        }
    }

    pub fn position_of(&self, entry: &EntryId) -> Option<usize> {
        self.snapshot()
            .entries
            .iter()
            .position(|e| e.entry_id == *entry)
    }

    pub fn current(&self) -> Option<usize> {
        self.position_of(self.snapshot().current.as_ref()?)
    }

    pub fn entry(&self, index: usize) -> Option<EntryId> {
        Some(self.snapshot().entries.get(index)?.entry_id.clone())
    }

    /// Places of the queue in the order they play.
    pub fn order(&self) -> Vec<usize> {
        let places: HashMap<&EntryId, usize> = self
            .snapshot()
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (&e.entry_id, i))
            .collect();
        let order = self.snapshot().order.iter();
        order.filter_map(|id| places.get(id).copied()).collect()
    }

    /// The place of the song before (-1) or after (1) in the order they play.
    pub fn neighbour(&self, step: isize) -> Option<usize> {
        let order = self.order();
        let at = order.iter().position(|i| Some(*i) == self.current())?;
        if order.len() < 2 {
            return None;
        }
        let to = at as isize + step;
        match order.get(usize::try_from(to).unwrap_or(usize::MAX)) {
            Some(place) => Some(*place),
            None if self.snapshot().repeat == requiem_contract::RepeatMode::All => {
                Some(order[to.rem_euclid(order.len() as isize) as usize])
            }
            None => None,
        }
    }

    /// Ids of the songs that the continuation added.
    pub fn automatic(&self) -> Vec<Value> {
        let entries = self.snapshot().entries.iter();
        entries
            .filter(|e| e.origin == EntryOrigin::Suggestion)
            .map(|e| self.page(&e.track)["id"].clone())
            .collect()
    }

    // ---- What the person and the system ask.

    /// Keeps what the page knows of a song, and answers its contract form.
    pub fn known(&mut self, mut page: Value) -> Option<Track> {
        let track = track_of(&page)?;
        let about = page.as_object_mut()?;
        for of_a_place in ["_queueEntry", "_auto", "_from", "_playlist"] {
            about.remove(of_a_place);
        }
        if let Some(who) = about.get("_musicTrack").filter(|v| v.is_object()).cloned() {
            about.insert("musicTrack".into(), who);
        }
        self.songs.insert(key(&track), page);
        Some(track)
    }

    /// Sends a command; the answer is the entries it added.
    pub fn command(&mut self, command: Command, origin: Origin, now: Millis) -> Vec<EntryId> {
        let steps = matches!(
            command,
            Command::Next { .. } | Command::Previous { .. } | Command::SkipTo { .. }
        );
        let before: HashSet<EntryId> = self
            .snapshot()
            .entries
            .iter()
            .map(|e| e.entry_id.clone())
            .collect();
        self.commands += 1;
        let revision = self.snapshot().revision;
        let envelope = CommandEnvelope {
            version: CONTRACT_VERSION,
            session_id: self.snapshot().session_id.clone(),
            command_id: CommandId::new(format!("c{}-{now}", self.commands)),
            origin,
            base_revision: command.edits_queue().then_some(revision),
            at_ms: now,
            command,
        };
        self.feed(Input::Command { envelope });
        if steps {
            self.settle_at = Some(now + SETTLE_MS);
        }
        let entries = self.snapshot().entries.iter();
        entries
            .map(|e| e.entry_id.clone())
            .filter(|id| !before.contains(id))
            .collect()
    }

    /// How shuffle orders the queue, for the next time it is turned on. With it on, what remains changes at once.
    pub fn shuffle_as(&mut self, mode: ShuffleMode, now: Millis) {
        if mode == ShuffleMode::Off || self.shuffle == mode {
            return;
        }
        self.shuffle = mode;
        if self.snapshot().shuffle != ShuffleMode::Off {
            self.shuffle(true, now);
        }
    }

    pub fn shuffle(&mut self, on: bool, now: Millis) {
        let mode = if on { self.shuffle } else { ShuffleMode::Off };
        self.command(Command::SetShuffle { mode }, Origin::Ui, now);
    }

    /// An empty queue, with the person's choices as they were.
    pub fn clear(&mut self, now: Millis) {
        let before = self.snapshot();
        let (account, seed) = (before.account.as_str().to_owned(), now);
        let (shuffle, repeat) = (before.shuffle, before.repeat);
        let enabled = before.continuation.enabled;
        self.core = Self::empty(&account, seed);
        self.songs.clear();
        self.settle_at = None;
        self.load = None;
        self.wishes.push(Wish::Player(Order::Stop));
        for command in [
            Command::SetShuffle { mode: shuffle },
            Command::SetRepeat { mode: repeat },
            Command::SetContinuation { enabled },
        ] {
            self.command(command, Origin::Ui, now);
        }
        self.wishes.push(Wish::Save);
    }

    /// The page or the server changed the details of some songs, such as a like.
    pub fn update(&mut self, mut change: impl FnMut(&mut Value)) {
        self.songs.values_mut().for_each(&mut change);
    }

    pub fn device(&mut self, online: bool, available: Vec<TrackRef>, now: Millis) {
        self.feed(Input::Device {
            online,
            available,
            at_ms: now,
        });
    }

    pub fn tick(&mut self, now: Millis) {
        if self.settle_at.is_some_and(|at| at <= now) {
            self.settle_at = None;
            self.feed(Input::Tick { at_ms: now });
        }
    }

    /// What really happened, always naming its load.
    pub fn player(&mut self, event: PlayerEvent, now: Millis) {
        if let PlayerEvent::Transitioned { to_load_id, .. } = &event {
            self.load = Some(to_load_id.clone());
        }
        let paused = matches!(event, PlayerEvent::Paused { .. });
        let envelope = PlayerEventEnvelope {
            version: CONTRACT_VERSION,
            session_id: self.snapshot().session_id.clone(),
            at_ms: now,
            entry_id: None,
            event,
        };
        self.feed(Input::Player { envelope });
        if paused {
            self.wishes.push(Wish::Save);
        }
    }

    /// The songs the server answered to a request, as the page has them. None after any failure.
    pub fn suggested(&mut self, request: &SuggestionRequest, songs: Vec<Value>, now: Millis) {
        let mut candidates = Vec::new();
        for page in songs {
            if let Some(track) = self.known(page) {
                candidates.push(Suggestion {
                    candidate_id: format!("{}:{}", request.request_id, candidates.len()),
                    track,
                    availability: Availability::Candidate,
                });
            }
        }
        let batch = SuggestionBatch {
            version: CONTRACT_VERSION,
            request_id: request.request_id.clone(),
            account: request.account.clone(),
            queue_generation: request.queue_generation,
            context: request.context.clone(),
            candidates,
        };
        self.feed(Input::Suggestions { batch, at_ms: now });
    }

    fn feed(&mut self, input: Input) {
        for action in self.core.handle(input).actions {
            if let Some(wish) = self.wish(action) {
                self.wishes.push(wish);
            }
        }
        self.forget_old_songs();
    }

    fn wish(&mut self, action: Action) -> Option<Wish> {
        Some(match action {
            Action::Load {
                load_id,
                track,
                position_ms,
                play,
                ..
            } => {
                remember(&mut self.heard, key(&track), 300);
                self.load = Some(load_id.clone());
                Wish::Player(Order::Load {
                    load: load_id,
                    song: self.song(&track),
                    position_ms,
                    play,
                })
            }
            Action::Preview {
                load_id,
                track,
                limit_ms,
            } => {
                self.load = Some(load_id.clone());
                Wish::Player(Order::Preview {
                    load: load_id,
                    song: self.song(&track),
                    limit_ms,
                })
            }
            Action::Preload { load_id, track, .. } => Wish::Player(Order::Preload {
                load: load_id,
                song: self.song(&track),
            }),
            Action::CancelPreload { load_id } => Wish::Player(Order::CancelPreload(load_id)),
            Action::Play { load_id } => Wish::Player(Order::Play(load_id)),
            Action::Pause { load_id } => Wish::Player(Order::Pause(load_id)),
            Action::Seek {
                load_id,
                position_ms,
            } => Wish::Player(Order::Seek(load_id, position_ms)),
            Action::Stop => {
                self.load = None;
                Wish::Player(Order::Stop)
            }
            Action::RequestSuggestions { request } => {
                let mut exclude = Vec::new();
                let queued = self.snapshot().entries.iter().map(|e| key(&e.track));
                let others = self.heard.iter().chain(&self.dismissed).cloned();
                for key in queued.chain(others) {
                    if !exclude.contains(&key) {
                        exclude.push(key);
                    }
                }
                let exclude = exclude.split_off(exclude.len().saturating_sub(600));
                let last = request.seeds.last().map(|t| self.page(t));
                Wish::Suggest {
                    request,
                    exclude,
                    last,
                }
            }
            // A suggestion skipped is not offered again.
            Action::ReportSkips { skipped, .. } => {
                let keys: Vec<_> = self
                    .snapshot()
                    .entries
                    .iter()
                    .filter(|e| e.origin == EntryOrigin::Suggestion)
                    .filter(|e| skipped.contains(&e.entry_id))
                    .map(|e| key(&e.track))
                    .collect();
                for key in keys {
                    remember(&mut self.dismissed, key, 200);
                }
                return None;
            }
            Action::NowPlaying { track, .. } => Wish::NowPlaying(self.song(&track)),
            Action::SkippedOffline { skipped } => Wish::SkippedOffline(skipped),
            Action::ReportListen { listen } => {
                let song = self.song(&listen.track);
                self.wishes.push(Wish::Listened(listen, song));
                Wish::Save
            }
        })
    }

    fn forget_old_songs(&mut self) {
        let snapshot = self.core.snapshot();
        if self.songs.len() <= snapshot.entries.len() + 200 {
            return;
        }
        let here: HashSet<String> = snapshot
            .entries
            .iter()
            .map(|e| &e.track)
            .chain(&snapshot.preview)
            .map(key)
            .collect();
        self.songs.retain(|key, _| here.contains(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use requiem_contract::{PlaybackState, RepeatMode};

    fn song(id: &str) -> Value {
        json!({"id": id, "title": id.to_uppercase(), "artist": "Mar", "duration": 60, "coverArt": format!("mf-{id}"), "starred": null,
            "_queueEntry": "e9", "_from": "Somewhere"})
    }

    fn started(ids: &[&str]) -> Live {
        let mut live = Live::open("ana", None, 7);
        let tracks = ids.iter().map(|id| live.known(song(id)).unwrap()).collect();
        let play = Command::ReplaceQueue {
            tracks,
            start_index: 0,
            position_ms: 0,
            context: None,
            play: true,
        };
        live.command(play, Origin::Ui, 1_000);
        live
    }

    fn orders(live: &mut Live) -> Vec<Order> {
        let wishes = live.wishes().into_iter();
        wishes
            .filter_map(|w| match w {
                Wish::Player(order) => Some(order),
                _ => None,
            })
            .collect()
    }

    fn sounds(live: &mut Live, position_ms: Millis, now: Millis) {
        let load_id = live.load().unwrap().clone();
        live.player(
            PlayerEvent::Ready {
                load_id: load_id.clone(),
                duration_ms: Some(60_000),
            },
            now,
        );
        live.player(
            PlayerEvent::Playing {
                load_id,
                position_ms,
            },
            now,
        );
    }

    #[test]
    fn a_queue_plays_prepares_the_next_and_goes_on_by_itself() {
        let mut live = started(&["a", "b"]);
        let mut asked = orders(&mut live);
        let Order::Load { load, song, .. } = &asked[0] else {
            panic!("the first song is loaded");
        };
        assert_eq!(live.load(), Some(load));
        assert_eq!(song.page["coverArt"], "mf-a");
        assert_eq!(
            song.page.get("_queueEntry"),
            None,
            "what belongs to a place is not of the song"
        );
        sounds(&mut live, 0, 2_000);
        asked.extend(orders(&mut live));
        let ahead = asked.into_iter().find_map(|o| match o {
            Order::Preload { load, song } => Some((load, song)),
            _ => None,
        });
        let (next, song) = ahead.expect("the next song is prepared");
        assert_eq!(song.track.id, "b");
        let event = PlayerEvent::Transitioned {
            from_load_id: None,
            to_load_id: next.clone(),
        };
        live.player(event, 62_000);
        assert_eq!((live.current(), live.load()), (Some(1), Some(&next)));
    }

    #[test]
    fn it_comes_back_as_it_was_and_only_for_its_account() {
        let mut live = started(&["a", "b"]);
        sounds(&mut live, 0, 2_000);
        let load_id = live.load().unwrap().clone();
        live.player(
            PlayerEvent::Paused {
                load_id,
                position_ms: 21_000,
            },
            23_000,
        );
        assert!(live.wishes().iter().any(|w| matches!(w, Wish::Save)));
        let kept = live.saved().unwrap();
        let back = Live::open("ana", Some(&kept), 8);
        assert_eq!(
            (back.current(), back.snapshot().position_ms),
            (Some(0), 21_000)
        );
        assert_eq!(
            back.page(&back.snapshot().entries[1].track)["coverArt"],
            "mf-b"
        );
        assert!(!back.snapshot().play_when_ready);
        for (account, kept) in [
            ("berta", kept.as_str()),
            ("ana", "{\"core\":1}"),
            ("ana", ""),
        ] {
            assert!(
                Live::open(account, Some(kept), 9)
                    .snapshot()
                    .entries
                    .is_empty()
            );
        }
    }

    #[test]
    fn clearing_keeps_the_choices() {
        let mut live = started(&["a", "b", "c"]);
        live.shuffle_as(ShuffleMode::Smart, 1_100);
        live.shuffle(true, 1_200);
        let mode = RepeatMode::All;
        live.command(Command::SetRepeat { mode }, Origin::Ui, 1_300);
        live.command(
            Command::SetContinuation { enabled: false },
            Origin::Ui,
            1_400,
        );
        live.wishes();
        live.clear(2_000);
        assert_eq!(orders(&mut live), [Order::Stop]);
        let now = live.snapshot();
        assert!(now.entries.is_empty() && live.saved().is_none());
        assert_eq!(now.shuffle, ShuffleMode::Smart);
        assert_eq!((now.repeat, now.continuation.enabled), (mode, false));
        assert_eq!(now.playback, PlaybackState::Idle);
    }

    #[test]
    fn an_outside_song_says_who_it_is() {
        let page = json!({"id": "youtube|abcdefghijk", "title": "x", "duration": 12.5, "_previewUrl": "/api/preview/abcdefghijk",
            "_musicTrack": {"source": "youtube", "source_id": "abcdefghijk", "title": "Lisboa", "artist": "Vera", "album": "", "duration": 12.5}});
        let mut live = Live::open("ana", None, 1);
        let track = live.known(page).unwrap();
        assert_eq!(
            (track.source, track.id.as_str(), track.duration_ms),
            (Source::Youtube, "abcdefghijk", Some(12_500))
        );
        assert_eq!(live.song(&track).path(), "/api/preview/abcdefghijk");
        assert_eq!(live.page(&track)["musicTrack"]["source_id"], "abcdefghijk");
        // And it is the same one when the page gives back what it had from here.
        assert_eq!(track_of(&live.page(&track)).unwrap(), track);
        assert_eq!(track_of(&fallback(&track)).unwrap(), track);
        for nobody in [
            json!({"title": "x"}),
            json!({"id": ""}),
            json!({"_musicTrack": {"source": "elsewhere", "source_id": "1"}}),
        ] {
            assert!(track_of(&nobody).is_none(), "{nobody}");
        }
        assert_eq!(segment("a b/ñ"), "a%20b%2F%C3%B1");
    }

    #[test]
    fn suggestions_come_after_the_last_song_and_a_skipped_one_does_not_come_back() {
        let mut live = started(&["a"]);
        sounds(&mut live, 0, 2_000);
        let asked = live.wishes().into_iter().find_map(|w| match w {
            Wish::Suggest {
                request, exclude, ..
            } => Some((request, exclude)),
            _ => None,
        });
        let (request, exclude) = asked.expect("songs to go on with");
        assert_eq!(exclude, ["navidrome:a"]);
        live.suggested(&request, vec![song("s"), json!({}), song("t")], 3_000);
        assert_eq!(live.snapshot().entries.len(), 3);
        assert_eq!(live.automatic(), ["s", "t"]);
        for now in [4_000, 4_200] {
            let next = Command::Next {
                expected_current: None,
            };
            live.command(next, Origin::Ui, now);
        }
        assert_eq!(live.due(), Some(4_200 + SETTLE_MS));
        live.tick(5_000);
        assert!(live.dismissed.is_empty());
        live.tick(6_000);
        assert_eq!(live.dismissed, ["navidrome:s"]);
        assert_eq!(live.due(), None);
    }

    #[test]
    fn without_a_connection_it_goes_on_with_what_is_here() {
        let mut live = started(&["a", "b", "c"]);
        sounds(&mut live, 0, 2_000);
        live.wishes();
        let here = vec![TrackRef {
            source: Source::Navidrome,
            id: "c".into(),
        }];
        live.device(false, here, 3_000);
        live.command(
            Command::Next {
                expected_current: None,
            },
            Origin::LockScreen,
            4_000,
        );
        assert_eq!(live.current(), Some(2));
        let skipped = live.wishes().into_iter().find_map(|w| match w {
            Wish::SkippedOffline(n) => Some(n),
            _ => None,
        });
        assert_eq!(skipped, Some(1));
    }
}
