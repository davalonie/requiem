//! The music of the phone: one thread holds the session and does what Core wants done, whoever asked for it: the page, the
//! lock screen or the player. It goes on with the page asleep, as iOS leaves it in the background.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Listener, Manager};
use tauri_plugin_playback::contract::{
    AccountKey, Command, Connection, ContractError, CopyChoice, DataSaver, EntryId, ErrorCode,
    InterruptReason, LoadId, Origin, Place, PlaybackState, PlayerEvent, RepeatMode, ShuffleMode,
    Source, SuggestionRequest, Track, TrackRef, Variant,
};
use tauri_plugin_playback::core::offline::{Chooser, CopyRequest};
use tauri_plugin_playback::live::{Live, Order, Song, Wish, track_of};

use super::listens::Listens;
use crate::home::downloads::Downloads;
use crate::home::server::{Server, private};

/// Told to the page after a change it did not ask for.
pub const CHANGED: &str = "changed";
pub const NOTICE: &str = "notice";
const SETTINGS: &str = "player.json";
/// What the server is told the network carries, in kbit/s: see the computer's `audio.rs`.
const RATE: &str = "8000";
/// A song that stops because of the network is asked for again after these, from the same second.
const AGAIN: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];
/// And one that the server could not send: a server that restarts, or a source that asks to wait.
const SERVER_AGAIN: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
];
/// Playing this long gives a song its attempts back.
const STEADY: Duration = Duration::from_secs(30);
/// Silence in the middle of a song, while the player says that it waits. Longer than this is a lost connection.
const STUCK: Duration = Duration::from_secs(12);

/// Where a song is read from.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Media {
    /// Its address, or the path of a file of this phone.
    pub url: String,
    pub headers: HashMap<String, String>,
}

/// What the player of the system is told.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Told {
    Load {
        load: LoadId,
        media: Media,
        position_ms: u64,
        play: bool,
    },
    Preview {
        load: LoadId,
        media: Media,
        from_ms: u64,
        limit_ms: u64,
    },
    Preload {
        load: LoadId,
        media: Media,
    },
    CancelPreload {
        load: LoadId,
    },
    Play {
        load: LoadId,
    },
    Pause {
        load: LoadId,
    },
    Seek {
        load: LoadId,
        position_ms: u64,
    },
    Stop,
    /// What the lock screen shows.
    Song {
        title: String,
        artist: String,
        album: Option<String>,
        duration_ms: Option<u64>,
        cover: Option<PathBuf>,
    },
    /// A tap in the hand: a row was pulled far enough.
    Haptic,
    /// Which of its buttons can be pressed.
    Steps {
        next: bool,
        previous: bool,
    },
}

/// What the player of the system says.
#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Heard {
    Ready {
        load: LoadId,
        duration_ms: Option<u64>,
    },
    Playing {
        load: LoadId,
        position_ms: u64,
    },
    Paused {
        load: LoadId,
        position_ms: u64,
    },
    Waiting {
        load: LoadId,
        position_ms: u64,
    },
    Progress {
        load: LoadId,
        position_ms: u64,
        #[serde(default)]
        buffered_ms: u64,
    },
    Ended {
        load: LoadId,
    },
    Transitioned {
        load: LoadId,
    },
    Interrupted {
        load: LoadId,
        reason: InterruptReason,
    },
    /// It could not be opened, or stopped in the middle. Why is asked to the server.
    Failed {
        load: LoadId,
        #[serde(default)]
        decode: bool,
    },
    /// A button of the lock screen, the headphones or the car.
    Pressed {
        button: Button,
        #[serde(default)]
        position_ms: u64,
    },
    Network {
        online: bool,
        metered: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek,
}

/// The player of the system.
pub trait Sound: Send {
    fn tell(&mut self, told: Told);
}

type Job = Box<dyn FnOnce(&mut Desk) + Send>;

enum Message {
    Job(Job),
    Heard(Heard),
}

/// The way in, for everybody else.
#[derive(Clone)]
pub struct Player(Sender<Message>);

impl Player {
    /// `sound` is made with the way back for what the player says.
    pub fn start(
        app: &AppHandle,
        sound: impl FnOnce(
            Box<dyn Fn(Heard) + Send + Sync>,
        ) -> Result<Box<dyn Sound>, Box<dyn std::error::Error>>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (tell, hear) = channel();
        let back = tell.clone();
        let sound = sound(Box::new(move |heard| {
            let _ = back.send(Message::Heard(heard));
        }))?;
        let player = Self(tell);
        app.manage(player.clone());
        let folder = app.path().app_data_dir()?.join("player");
        std::fs::create_dir_all(&folder)?;
        let desk = Desk::new(app.clone(), player.clone(), sound, folder);
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || desk.work(hear))?;
        // The server went or came back, and the songs that are here changed: both decide what can play.
        let told = player.clone();
        app.listen_any("server", move |event| {
            let answers = event.payload() == "true";
            told.run(move |desk| desk.server(answers));
        });
        let told = player;
        app.listen_any("downloads", move |_| {
            told.run(|desk| desk.connection(false))
        });
        Ok(())
    }

    pub fn run(&self, job: impl FnOnce(&mut Desk) + Send + 'static) {
        let _ = self.0.send(Message::Job(Box::new(job)));
    }

    pub async fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Desk) -> T + Send + 'static,
    ) -> Result<T, String> {
        let (tell, hear) = tokio::sync::oneshot::channel();
        self.run(move |desk| {
            let _ = tell.send(job(desk));
        });
        hear.await.map_err(|_| "the player is gone".into())
    }
}

/// The person's choices on this phone.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    shuffle: bool,
    pub mode: ShuffleMode,
    pub saver: DataSaver,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shuffle: false,
            mode: ShuffleMode::Classic,
            saver: DataSaver::default(),
        }
    }
}

/// The list a queue was started from, for its own page and for the recent ones.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct List {
    pub kind: String,
    pub id: String,
}

#[derive(Default)]
struct Ears {
    playing: bool,
    waiting: bool,
    position_ms: u64,
    buffered_ms: u64,
    duration_ms: Option<u64>,
    /// When that position was told.
    at: Option<Instant>,
}

/// A song that failed and is asked for again.
#[derive(Default)]
struct Recovery {
    load: Option<LoadId>,
    attempts: usize,
    failed_at: Option<Instant>,
    /// Being asked why, or waiting to try.
    busy: bool,
    again_at: Option<Instant>,
    /// It has nothing loaded now: Play must load it.
    lost: bool,
    /// Its file here was bad: it comes from the server.
    file_was_bad: bool,
}

pub struct Desk {
    app: AppHandle,
    me: Player,
    sound: Box<dyn Sound>,
    folder: PathBuf,
    /// Whose session it is: [`Server::home`].
    home: Option<String>,
    live: Option<Live>,
    pub settings: Settings,
    pub listens: Listens,
    copies: Chooser,
    ears: Ears,
    recovery: Recovery,
    last_ms: u64,
    online: bool,
    metered: bool,
    answers: bool,
    /// What Core was last told of the connection: the songs that are here, or that there is a server.
    told_here: Option<Vec<TrackRef>>,
    save_at: Option<Instant>,
    saved_revision: u64,
    sleep_at: Option<u64>,
    sleep_at_end: bool,
    list: Option<List>,
    from: Option<String>,
    /// The queue that `list` and `from` speak of.
    generation: u64,
    told_list: bool,
    error: Option<&'static str>,
    shown_error: Option<ContractError>,
    shown_song: Option<(EntryId, Option<u64>)>,
    /// Rises when the page must read the queue again.
    page_revision: u64,
    page_seen: u64,
}

fn epoch_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

impl Desk {
    fn new(app: AppHandle, me: Player, sound: Box<dyn Sound>, folder: PathBuf) -> Self {
        let settings = std::fs::read(folder.join(SETTINGS))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let listens = Listens::open(folder.join("listens.json"));
        Self {
            app,
            me,
            sound,
            folder,
            home: None,
            live: None,
            settings,
            listens,
            copies: Chooser::default(),
            ears: Ears::default(),
            recovery: Recovery::default(),
            last_ms: 0,
            online: true,
            metered: false,
            answers: true,
            told_here: None,
            save_at: None,
            saved_revision: 0,
            sleep_at: None,
            sleep_at_end: false,
            list: None,
            from: None,
            generation: 0,
            told_list: false,
            error: None,
            shown_error: None,
            shown_song: None,
            page_revision: 1,
            page_seen: 0,
        }
    }

    fn work(mut self, hear: Receiver<Message>) {
        self.account();
        loop {
            self.done();
            match hear.recv_timeout(self.rest()) {
                Ok(Message::Job(job)) => {
                    self.account();
                    job(&mut self);
                }
                Ok(Message::Heard(heard)) => self.heard(heard),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.time();
        }
    }

    /// How long nothing needs to be done if nobody says anything.
    fn rest(&self) -> Duration {
        let now = Instant::now();
        let clock = epoch_ms();
        let clocks = [self.live.as_ref().and_then(Live::due), self.sleep_at];
        let instants = [self.save_at, self.recovery.again_at, self.stuck_at()];
        let most = if self.ears.playing { 5 } else { 60 };
        clocks
            .into_iter()
            .flatten()
            .map(|at| Duration::from_millis(at.saturating_sub(clock)))
            .chain(
                instants
                    .into_iter()
                    .flatten()
                    .map(|at| at.saturating_duration_since(now)),
            )
            .min()
            .unwrap_or(Duration::MAX)
            .clamp(Duration::from_millis(1), Duration::from_secs(most))
    }

    /// Epoch milliseconds that never go back, although the phone's clock is corrected.
    fn now(&mut self) -> u64 {
        self.last_ms = self.last_ms.max(epoch_ms());
        self.last_ms
    }

    /// For what takes its time: the app, and the way back here.
    pub fn ways(&self) -> (AppHandle, Player) {
        (self.app.clone(), self.me.clone())
    }

    fn server_state(&self) -> tauri::State<'_, Server> {
        self.app.state::<Server>()
    }

    // ---- The session of whoever is signed in.

    fn account(&mut self) {
        let home = self.server_state().home();
        if home == self.home {
            return;
        }
        if self.live.take().is_some() {
            self.sound.tell(Told::Stop);
            self.forget_place();
        }
        // Signing out or changing account takes its queue away. The downloads stay.
        for entry in std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("queue-") && home.as_deref().map(queue_file).as_ref() != Some(&name)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        self.home = home;
        let Some(home) = self.home.clone() else {
            return;
        };
        let saved = std::fs::read_to_string(self.folder.join(queue_file(&home))).ok();
        let now = self.now();
        let mut live = Live::open(&home, saved.as_deref(), now);
        live.shuffle_as(self.settings.mode, now);
        let on = live.snapshot().shuffle != ShuffleMode::Off;
        if on != self.settings.shuffle {
            live.shuffle(self.settings.shuffle, now);
        }
        self.saved_revision = live.snapshot().revision;
        self.live = Some(live);
        self.told_here = None;
        self.page_revision += 1;
        self.connection(true);
        self.ask_continuation();
        self.send_listens();
    }

    fn forget_place(&mut self) {
        self.ears = Ears::default();
        self.recovery = Recovery::default();
        self.sleep_at = None;
        self.sleep_at_end = false;
        self.list = None;
        self.from = None;
        self.shown_song = None;
        self.error = None;
        self.shown_error = None;
    }

    fn ask_continuation(&self) {
        let (app, me, home) = (self.app.clone(), self.me.clone(), self.home.clone());
        tauri::async_runtime::spawn(async move {
            let server = app.state::<Server>();
            let Some((_, said)) = server.call("GET", "/api/home/settings", None).await else {
                return;
            };
            let Some(enabled) = said["continue_similar"].as_bool() else {
                return;
            };
            me.run(move |desk| {
                if desk.home == home {
                    desk.command(Command::SetContinuation { enabled }, Origin::Ui);
                }
            });
        });
    }

    fn save(&mut self) {
        self.save_at = None;
        let (Some(live), Some(home)) = (&self.live, &self.home) else {
            return;
        };
        self.saved_revision = live.snapshot().revision;
        let file = self.folder.join(queue_file(home));
        let Some(text) = live.saved() else {
            let _ = std::fs::remove_file(file);
            return;
        };
        // It takes its name once it is whole: closing the app in the middle leaves the one before.
        let new = self.folder.join("queue.new");
        let kept = private(&new, &text).and_then(|()| std::fs::rename(&new, file));
        if let Err(e) = kept {
            eprintln!("the queue was not kept: {e}");
        }
    }

    pub fn save_settings(&self) {
        let kept = serde_json::to_string(&self.settings)
            .map_err(std::io::Error::from)
            .and_then(|text| private(&self.folder.join(SETTINGS), &text));
        if let Err(e) = kept {
            eprintln!("the settings were not kept: {e}");
        }
    }

    // ---- Time.

    fn time(&mut self) {
        let (now, clock) = (Instant::now(), self.now());
        if let Some(live) = &mut self.live {
            live.tick(clock);
        }
        if self.sleep_at.is_some_and(|at| at <= clock) {
            self.sleep_at = None;
            self.command(Command::Pause, Origin::Ui);
        }
        if self.stuck_at().is_some_and(|at| at <= now)
            && let Some(load) = self.live.as_ref().and_then(Live::load).cloned()
        {
            self.failed(&load, false);
        }
        if self.recovery.again_at.is_some_and(|at| at <= now) {
            self.recovery.again_at = None;
            self.load_again();
        }
        if self.save_at.is_some_and(|at| at <= now) {
            self.save();
        }
    }

    /// When a player that waits in the middle of a song is given up.
    fn stuck_at(&self) -> Option<Instant> {
        let ears = &self.ears;
        let in_the_middle = ears.waiting && ears.duration_ms.is_some() && !self.recovery.busy;
        ears.at
            .filter(|_| in_the_middle && self.recovery.again_at.is_none())
            .map(|at| at + STUCK)
    }

    /// Does what Core wants done, and tells the page if something is not as it was.
    fn done(&mut self) {
        while let Some(wishes) = self
            .live
            .as_mut()
            .map(Live::wishes)
            .filter(|w| !w.is_empty())
        {
            for wish in wishes {
                self.grant(wish);
            }
        }
        let Some(live) = &self.live else {
            return;
        };
        let now = live.snapshot();
        if now.revision != self.page_seen {
            self.page_seen = now.revision;
            self.page_revision += 1;
            let error = now.last_error.clone();
            if now.continuation.queue_generation != self.generation && self.list.is_some() {
                // The lock screen or a suggestion started another list: it no longer comes from the one chosen here.
                self.list = None;
                self.from = None;
            }
            if error != self.shown_error {
                self.error = error.as_ref().map(|e| self.say(e));
                self.shown_error = error;
            }
            if self.save_at.is_none() && self.saved_revision != self.page_seen {
                self.save_at = Some(Instant::now() + Duration::from_secs(1));
            }
            self.connection(false);
            self.show();
            let _ = self.app.emit(CHANGED, ());
        }
    }

    /// The word that the page translates.
    fn say(&self, error: &ContractError) -> &'static str {
        let outside = error.entry_id.as_ref().is_some_and(|id| {
            let live = self.live.as_ref();
            let entries = live.map(|l| &l.snapshot().entries);
            let entry = entries.and_then(|all| all.iter().find(|e| e.entry_id == *id));
            entry.is_some_and(|e| e.track.source != Source::Navidrome)
        });
        match error.code {
            ErrorCode::SourceUnavailable if outside => "source",
            ErrorCode::SourceUnavailable => "server",
            ErrorCode::SessionExpired => "session",
            ErrorCode::TrackUnavailable => "gone",
            ErrorCode::NetworkUnavailable => "network",
            _ => "song",
        }
    }

    // ---- What Core wants.

    fn grant(&mut self, wish: Wish) {
        match wish {
            Wish::Player(order) => self.order(order),
            Wish::Suggest {
                request,
                exclude,
                last,
            } => self.suggest(request, exclude, last),
            Wish::NowPlaying(song) => {
                if song.library() {
                    self.scrobble(&song.track.id, false);
                }
                self.recent();
            }
            Wish::Listened(listen, song) => {
                if let Some(home) = &self.home {
                    self.listens.keep(AccountKey::new(home), &listen, &song);
                }
                if song.library() {
                    self.scrobble(&song.track.id, true);
                }
                self.send_listens();
            }
            Wish::SkippedOffline(songs) => self.notice(json!({"skipped": songs})),
            Wish::Save => self.save(),
        }
    }

    pub fn notice(&self, notice: Value) {
        let _ = self.app.emit(NOTICE, notice);
    }

    fn order(&mut self, order: Order) {
        let told = match order {
            Order::Load {
                load,
                song,
                position_ms,
                play,
            } => {
                self.recovery = Recovery {
                    load: Some(load.clone()),
                    ..Recovery::default()
                };
                self.ears = Ears {
                    position_ms,
                    waiting: play,
                    at: Some(Instant::now()),
                    ..Ears::default()
                };
                let media = self.media(&song, false);
                Told::Load {
                    load,
                    media,
                    position_ms,
                    play,
                }
            }
            Order::Preview {
                load,
                song,
                limit_ms,
            } => {
                self.recovery = Recovery {
                    load: Some(load.clone()),
                    ..Recovery::default()
                };
                self.ears = Ears {
                    waiting: true,
                    ..Ears::default()
                };
                let whole = song.track.duration_ms.unwrap_or(0);
                Told::Preview {
                    load,
                    media: self.media(&song, false),
                    from_ms: (whole / 2).saturating_sub(limit_ms / 2),
                    limit_ms,
                }
            }
            Order::Preload { load, song } => Told::Preload {
                load,
                media: self.media(&song, false),
            },
            Order::CancelPreload(load) => Told::CancelPreload { load },
            Order::Play(_) if self.recovery.lost => {
                self.recovery.attempts = 0;
                return self.load_again();
            }
            Order::Play(load) => Told::Play { load },
            Order::Pause(load) => {
                self.recovery.again_at = None;
                if self.recovery.lost || self.recovery.busy {
                    // Nothing sounds, so the player has nothing to say.
                    let position_ms = self.ears.position_ms;
                    self.hear(PlayerEvent::Paused {
                        load_id: load.clone(),
                        position_ms,
                    });
                }
                Told::Pause { load }
            }
            Order::Seek(load, position_ms) => {
                self.ears.position_ms = position_ms;
                self.ears.at = Some(Instant::now());
                Told::Seek { load, position_ms }
            }
            Order::Stop => {
                self.recovery = Recovery::default();
                self.ears = Ears::default();
                self.shown_song = None;
                Told::Stop
            }
        };
        self.sound.tell(told);
    }

    /// The file of this phone, or the copy of the server that this connection asks for.
    fn media(&mut self, song: &Song, resumed: bool) -> Media {
        let downloads = self.app.state::<Downloads>();
        if song.library()
            && !self.recovery.file_was_bad
            && let Some(file) = downloads.file(&song.track.id)
        {
            return Media {
                url: file.display().to_string(),
                headers: HashMap::new(),
            };
        }
        let mut path = song.path();
        if song.library()
            && let Some(choice) = self.copy(song, resumed)
            && let Some(variant) = serde_json::to_value(choice.variant).ok()
            && choice.place == Place::Network
        {
            path += &format!("?variante={}", variant.as_str().unwrap_or("original"));
        }
        let (url, session) = self.server_state().media(&path).unwrap_or_default();
        Media {
            url,
            headers: HashMap::from([
                ("X-Session-Id".into(), session),
                ("X-Requiem-Ritmo".into(), RATE.into()),
            ]),
        }
    }

    fn copy_request(&self, song: &Song, resumed: bool) -> CopyRequest {
        CopyRequest {
            account: AccountKey::new(self.home.clone().unwrap_or_default()),
            track: song.track.reference(),
            connection: Connection {
                online: true,
                metered: self.metered,
                poor: false,
            },
            saver: self.settings.saver,
            copies: Default::default(),
            resumed,
        }
    }

    fn copy(&mut self, song: &Song, resumed: bool) -> Option<CopyChoice> {
        let now = self.now();
        self.copies.choose(&self.copy_request(song, resumed), now)
    }

    fn suggest(&self, request: SuggestionRequest, exclude: Vec<String>, last: Option<Value>) {
        let seeds: Vec<_> = request.seeds.iter().rev().collect();
        let mut artists: Vec<&str> = Vec::new();
        for artist in seeds.iter().map(|t| t.artist.as_str()) {
            if !artist.is_empty() && !artists.contains(&artist) {
                artists.push(artist);
            }
        }
        artists.truncate(3);
        let mut body = json!({"artists": artists, "exclude": exclude});
        if let Some(track) = last.as_ref().and_then(reference) {
            body["track"] = track;
        }
        if let Some(track) = seeds.first().filter(|t| t.source == Source::Youtube) {
            body["videoId"] = json!(track.id);
        }
        let (app, me, home) = (self.app.clone(), self.me.clone(), self.home.clone());
        tauri::async_runtime::spawn(async move {
            let server = app.state::<Server>();
            let said = server.call("POST", "/api/home/continue", Some(body)).await;
            // Any failure: the queue simply ends.
            let said = said.filter(|(status, _)| status.is_success());
            let songs = said.map_or_else(Vec::new, |(_, said)| {
                if said["enabled"] == false {
                    return Vec::new();
                }
                let items = said["items"].as_array().cloned().unwrap_or_default();
                items.iter().filter_map(offered).collect()
            });
            me.run(move |desk| {
                let now = desk.now();
                if desk.home == home
                    && let Some(live) = &mut desk.live
                {
                    live.suggested(&request, songs, now);
                }
            });
        });
    }

    fn scrobble(&self, id: &str, submission: bool) {
        let query = [
            ("id", id),
            ("submission", if submission { "true" } else { "false" }),
        ];
        let Ok(url) = reqwest::Url::parse_with_params("http://x/api/library/scrobble", query)
        else {
            return;
        };
        let path = format!("{}?{}", url.path(), url.query().unwrap_or_default());
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            app.state::<Server>().call("GET", &path, None).await;
        });
    }

    /// The list goes first among the recent ones, once it sounds.
    fn recent(&mut self) {
        if self.told_list {
            return;
        }
        let Some(list) = &self.list else {
            return;
        };
        self.told_list = true;
        let (app, body) = (self.app.clone(), json!(list));
        tauri::async_runtime::spawn(async move {
            let server = app.state::<Server>();
            server
                .call("POST", "/api/recent-playlists", Some(body))
                .await;
        });
    }

    pub fn send_listens(&mut self) {
        let Some(account) = self.home.as_ref().map(AccountKey::new) else {
            return;
        };
        let Some((id, event)) = self.listens.next(&account) else {
            return;
        };
        let (app, me) = (self.app.clone(), self.me.clone());
        tauri::async_runtime::spawn(async move {
            let server = app.state::<Server>();
            let said = server
                .call("POST", "/api/listening/events", Some(event))
                .await;
            me.run(move |desk| {
                let (status, said) = match &said {
                    Some((status, said)) => (Some(status.as_u16()), said.clone()),
                    None => (None, Value::Null),
                };
                if desk.listens.answered(&account, &id, status, &said) {
                    desk.send_listens();
                }
            });
        });
    }

    // ---- What the player says.

    fn hear(&mut self, event: PlayerEvent) {
        let now = self.now();
        if let Some(live) = &mut self.live {
            live.player(event, now);
        }
    }

    fn is_current(&self, load: &LoadId) -> bool {
        self.live.as_ref().and_then(Live::load) == Some(load)
    }

    fn at(&mut self, position_ms: u64) {
        if position_ms != self.ears.position_ms || self.ears.at.is_none() {
            self.ears.position_ms = position_ms;
            self.ears.at = Some(Instant::now());
        }
    }

    fn sounding(&mut self, playing: bool, waiting: bool) {
        if (self.ears.playing, self.ears.waiting) == (playing, waiting) {
            return;
        }
        if waiting && !self.ears.waiting {
            self.ears.at = Some(Instant::now());
        }
        self.ears.playing = playing;
        self.ears.waiting = waiting;
        let _ = self.app.emit(CHANGED, ());
    }

    fn heard(&mut self, heard: Heard) {
        match heard {
            Heard::Ready { load, duration_ms } => {
                if self.is_current(&load) {
                    self.ears.duration_ms = duration_ms;
                }
                self.hear(PlayerEvent::Ready {
                    load_id: load,
                    duration_ms,
                });
                self.show();
            }
            Heard::Playing { load, position_ms } => {
                if !self.is_current(&load) {
                    return;
                }
                self.at(position_ms);
                self.sounding(true, false);
                self.recovery.lost = false;
                self.recovery.again_at = None;
                self.error = None;
                self.hear(PlayerEvent::Playing {
                    load_id: load,
                    position_ms,
                });
            }
            Heard::Paused { load, position_ms } => {
                if !self.is_current(&load) {
                    return;
                }
                self.at(position_ms);
                self.sounding(false, false);
                self.hear(PlayerEvent::Paused {
                    load_id: load,
                    position_ms,
                });
            }
            Heard::Waiting { load, position_ms } => {
                if !self.is_current(&load) {
                    return;
                }
                self.at(position_ms);
                self.sounding(false, true);
                if self.ears.duration_ms.is_some() {
                    self.hear(PlayerEvent::Buffering {
                        load_id: load,
                        position_ms,
                    });
                }
            }
            Heard::Progress {
                load,
                position_ms,
                buffered_ms,
            } => {
                if !self.is_current(&load) {
                    return;
                }
                self.at(position_ms);
                self.ears.buffered_ms = buffered_ms;
                let steady = self
                    .recovery
                    .failed_at
                    .is_some_and(|at| at.elapsed() > STEADY);
                if steady {
                    self.recovery.attempts = 0;
                    self.recovery.failed_at = None;
                }
                self.hear(PlayerEvent::Progress {
                    load_id: load,
                    position_ms,
                });
            }
            Heard::Ended { load } => {
                if self.is_current(&load) {
                    self.sounding(false, false);
                }
                self.hear(PlayerEvent::Ended { load_id: load });
                self.song_ended();
            }
            Heard::Transitioned { load } => {
                self.recovery = Recovery {
                    load: Some(load.clone()),
                    ..Recovery::default()
                };
                self.ears.position_ms = 0;
                self.ears.buffered_ms = 0;
                self.ears.duration_ms = None;
                self.ears.at = Some(Instant::now());
                self.hear(PlayerEvent::Transitioned {
                    from_load_id: None,
                    to_load_id: load,
                });
                self.song_ended();
            }
            Heard::Interrupted { load, reason } => {
                self.sounding(false, false);
                self.hear(PlayerEvent::Interrupted {
                    load_id: load,
                    reason,
                });
            }
            Heard::Failed { load, decode } => self.failed(&load, decode),
            Heard::Pressed {
                button,
                position_ms,
            } => self.pressed(button, position_ms),
            Heard::Network { online, metered } => {
                let back = online && !self.online;
                self.online = online;
                self.metered = metered;
                self.app.state::<Downloads>().metered(metered);
                self.connection(false);
                if back {
                    self.app.state::<Downloads>().go_on();
                    self.send_listens();
                    if self.recovery.again_at.is_some() {
                        self.recovery.again_at = Some(Instant::now());
                    }
                }
            }
        }
    }

    /// A song played to its end by itself.
    fn song_ended(&mut self) {
        if std::mem::take(&mut self.sleep_at_end) {
            self.command(Command::Pause, Origin::Ui);
        }
    }

    // ---- A song that stopped by itself.

    /// The player does not say why. The server does.
    fn failed(&mut self, load: &LoadId, decode: bool) {
        // One prepared that failed is asked for again when its turn comes.
        if !self.is_current(load) || self.recovery.busy {
            return;
        }
        let Some(song) = self.playing_song() else {
            return;
        };
        self.recovery.lost = true;
        self.recovery.busy = true;
        self.recovery.failed_at = Some(Instant::now());
        self.ears.playing = false;
        self.ears.waiting = true;
        let _ = self.app.emit(CHANGED, ());
        let from_here = song.library()
            && !self.recovery.file_was_bad
            && self.app.state::<Downloads>().file(&song.track.id).is_some();
        if from_here {
            // The file is bad: it is downloaded again, and meanwhile the server plays it.
            self.app.state::<Downloads>().broken(&song.track.id);
            self.recovery.file_was_bad = true;
            self.recovery.busy = false;
            return self.load_again();
        }
        let (app, me, load, path) = (self.app.clone(), self.me.clone(), load.clone(), song.path());
        tauri::async_runtime::spawn(async move {
            let status = app.state::<Server>().status_of(&path).await;
            me.run(move |desk| desk.why(&load, status, decode));
        });
    }

    fn why(&mut self, load: &LoadId, status: Option<StatusCode>, decode: bool) {
        if !self.is_current(load) || self.recovery.load.as_ref() != Some(load) {
            return;
        }
        self.recovery.busy = false;
        let wants = |l: &Live| l.snapshot().play_when_ready || l.snapshot().preview.is_some();
        if !self.live.as_ref().is_some_and(wants) {
            return self.sounding(false, false); // Paused, it is nobody's problem yet. Play asks for it again.
        }
        let passing = |s: StatusCode| {
            s.is_server_error()
                || matches!(
                    s,
                    StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
                )
        };
        let attempts = self.recovery.attempts;
        let (wait, code) = match status {
            // With no network at all, one wait covers a change of network. More is silence.
            None => {
                let most = if self.online { AGAIN.len() } else { 1 };
                (AGAIN[..most].get(attempts), ErrorCode::NetworkUnavailable)
            }
            Some(s) if passing(s) => (SERVER_AGAIN.get(attempts), ErrorCode::SourceUnavailable),
            Some(StatusCode::UNAUTHORIZED) => (None, ErrorCode::SessionExpired),
            Some(StatusCode::NOT_FOUND) => (None, ErrorCode::TrackUnavailable),
            Some(s) if s.is_success() => {
                // The server has it: another copy of it may play here, or the same one once more.
                let another = decode && self.other_copy();
                let once = attempts == 0 || another;
                (
                    SERVER_AGAIN.first().filter(|_| once),
                    ErrorCode::DecodeFailed,
                )
            }
            Some(_) => (None, ErrorCode::SourceUnavailable),
        };
        if let Some(wait) = wait {
            self.recovery.attempts += 1;
            self.recovery.again_at = Some(Instant::now() + *wait);
            if status.is_none() {
                self.error = Some("reconnecting");
                let _ = self.app.emit(CHANGED, ());
            }
            return;
        }
        if status.is_none() {
            self.answers = false;
            self.connection(false);
            let here = self.told_here.as_ref().is_some_and(|h| !h.is_empty());
            if !here {
                self.notice(json!({"nothingHere": true}));
            }
        }
        self.sounding(false, false);
        self.hear(PlayerEvent::Error {
            load_id: load.clone(),
            code,
            retryable: false,
        });
    }

    /// The copy that did not play is not asked for again for a while.
    fn other_copy(&mut self) -> bool {
        let Some(song) = self.playing_song().filter(Song::library) else {
            return false;
        };
        let variant = self
            .copy(&song, true)
            .map_or(Variant::Original, |c| c.variant);
        let (request, now) = (self.copy_request(&song, true), self.now());
        self.copies.refused(&request, variant, now).is_some()
    }

    fn playing_song(&self) -> Option<Song> {
        let live = self.live.as_ref()?;
        let now = live.snapshot();
        let track = match &now.preview {
            Some(track) => track.clone(),
            None => now.entries.get(live.current()?)?.track.clone(),
        };
        let page = live.page(&track);
        Some(Song { track, page })
    }

    /// The same load, from where it was.
    fn load_again(&mut self) {
        let Some(load) = self.recovery.load.clone().filter(|l| self.is_current(l)) else {
            return;
        };
        let Some(song) = self.playing_song() else {
            return;
        };
        let play = self
            .live
            .as_ref()
            .is_some_and(|l| l.snapshot().play_when_ready);
        let media = self.media(&song, true);
        self.recovery.lost = false;
        self.ears.at = Some(Instant::now());
        self.ears.duration_ms = None;
        self.sounding(false, play);
        self.sound.tell(Told::Load {
            load,
            media,
            position_ms: self.ears.position_ms,
            play,
        });
    }

    // ---- The connection.

    fn server(&mut self, answers: bool) {
        self.answers = answers;
        self.connection(false);
        if answers {
            self.send_listens();
            if self.recovery.again_at.is_some() {
                self.recovery.again_at = Some(Instant::now());
            }
        }
    }

    pub fn reachable(&self) -> bool {
        self.online && self.answers
    }

    /// Core is told what can play: everything, or the songs of the queue that are on the phone.
    fn connection(&mut self, always: bool) {
        let reachable = self.reachable();
        let now = self.now();
        let Some(live) = &mut self.live else {
            return;
        };
        let here = (!reachable).then(|| {
            let downloads = self.app.state::<Downloads>();
            let tracks = live.snapshot().entries.iter().map(|e| e.track.reference());
            tracks
                .filter(|t| t.source == Source::Navidrome && downloads.file(&t.id).is_some())
                .collect::<Vec<_>>()
        });
        if here == self.told_here && !always {
            return;
        }
        let changed = here.is_some() != self.told_here.is_some();
        live.device(reachable, here.clone().unwrap_or_default(), now);
        self.told_here = here;
        if changed || always {
            let _ = self.app.emit("network", json!({"online": reachable}));
        }
    }

    /// The person asked for something: the server is given another chance.
    fn try_again(&mut self) {
        if self.online && !self.answers {
            self.answers = true;
            self.connection(false);
        }
    }

    // ---- What the person asks.

    pub fn command(&mut self, command: Command, origin: Origin) -> Vec<EntryId> {
        let now = self.now();
        let Some(live) = &mut self.live else {
            return Vec::new();
        };
        if matches!(command, Command::Previous { .. } | Command::Preview { .. })
            && let Some(load_id) = live.load().cloned()
        {
            // Both depend on the second really sounding.
            let since = self.ears.at.filter(|_| self.ears.playing);
            let more = since.map_or(0, |at| at.elapsed().as_millis() as u64);
            let position_ms = self.ears.position_ms + more.min(1_500);
            live.player(
                PlayerEvent::Progress {
                    load_id,
                    position_ms,
                },
                now,
            );
        }
        live.command(command, origin, now)
    }

    fn pressed(&mut self, button: Button, position_ms: u64) {
        let seen = self
            .live
            .as_ref()
            .and_then(|l| l.snapshot().current.clone());
        let playing = self.wants_to_play();
        let command = match button {
            Button::Play => Command::Play,
            Button::Pause => Command::Pause,
            Button::Toggle if playing => Command::Pause,
            Button::Toggle => Command::Play,
            Button::Next => Command::Next {
                expected_current: seen,
            },
            Button::Previous => Command::Previous {
                expected_current: seen,
            },
            Button::Seek => Command::Seek { position_ms },
        };
        if command != Command::Pause {
            self.try_again();
        }
        self.command(command, Origin::LockScreen);
    }

    fn wants_to_play(&self) -> bool {
        self.live.as_ref().is_some_and(|live| {
            let now = live.snapshot();
            now.play_when_ready
                && matches!(
                    now.playback,
                    PlaybackState::Loading | PlaybackState::Buffering | PlaybackState::Playing
                )
        })
    }

    pub fn play(
        &mut self,
        pages: Vec<Value>,
        index: usize,
        list: Option<List>,
        from: Option<String>,
    ) {
        self.try_again();
        let Some(live) = &mut self.live else {
            return;
        };
        if live.snapshot().preview.is_some() {
            self.command(Command::EndPreview, Origin::Ui);
        }
        let Some(live) = &mut self.live else {
            return;
        };
        let mut start_index = 0;
        let mut tracks = Vec::new();
        for (place, page) in pages.into_iter().enumerate() {
            if place == index {
                start_index = tracks.len();
            }
            tracks.extend(live.known(page));
        }
        if tracks.is_empty() {
            return;
        }
        self.list = None;
        self.command(
            Command::ReplaceQueue {
                tracks,
                start_index,
                position_ms: 0,
                context: None,
                play: true,
            },
            Origin::Ui,
        );
        self.list = list;
        self.from = from;
        self.told_list = false;
        self.generation = self.generation_now();
    }

    fn generation_now(&self) -> u64 {
        let live = self.live.as_ref();
        live.map_or(0, |l| l.snapshot().continuation.queue_generation)
    }

    /// Puts a song in the queue by hand. The answer is what undoes it.
    pub fn queue(
        &mut self,
        page: Value,
        place: impl FnOnce(Vec<Track>) -> Command,
    ) -> Option<String> {
        let live = self.live.as_mut()?;
        if live.snapshot().preview.is_some() {
            self.command(Command::EndPreview, Origin::Ui);
        }
        let live = self.live.as_mut()?;
        if live.snapshot().entries.is_empty() {
            self.play(vec![page], 0, None, None);
            return None;
        }
        let track = live.known(page)?;
        let added = self.command(place(vec![track]), Origin::Ui);
        added.first().map(ToString::to_string)
    }

    pub fn audition(&mut self, page: Value, resume_after: bool) {
        self.try_again();
        let Some(track) = self.live.as_mut().and_then(|l| l.known(page)) else {
            return;
        };
        let command = Command::Preview {
            track,
            resume_after,
        };
        self.command(command, Origin::Ui);
    }

    pub fn stop_audition(&mut self, resume: bool) {
        let on = |l: &Live| l.snapshot().preview.is_some();
        if self.live.as_ref().is_some_and(on) {
            // Pause ends the preview without going back to the music.
            let command = if resume {
                Command::EndPreview
            } else {
                Command::Pause
            };
            self.command(command, Origin::Ui);
        }
    }

    pub fn toggle(&mut self) {
        if self.wants_to_play() {
            self.command(Command::Pause, Origin::Ui);
        } else {
            self.try_again();
            self.command(Command::Play, Origin::Ui);
        }
    }

    pub fn step(&mut self, by: isize) {
        self.try_again();
        if by > 0 {
            self.command(
                Command::Next {
                    expected_current: None,
                },
                Origin::Ui,
            );
        } else if let Some(place) = self.live.as_ref().and_then(|l| l.neighbour(-1)) {
            self.jump(place);
        }
    }

    pub fn previous(&mut self) {
        self.try_again();
        self.command(
            Command::Previous {
                expected_current: None,
            },
            Origin::Ui,
        );
    }

    fn entry(&self, index: usize) -> Option<EntryId> {
        self.live.as_ref()?.entry(index)
    }

    pub fn jump(&mut self, index: usize) {
        if let Some(entry_id) = self.entry(index) {
            self.try_again();
            self.command(Command::SkipTo { entry_id }, Origin::Ui);
        }
    }

    pub fn seek(&mut self, fraction: f64) {
        if let Some(duration) = self.duration().filter(|d| *d > 0) {
            let position_ms = (fraction.clamp(0.0, 1.0) * duration as f64) as u64;
            self.command(Command::Seek { position_ms }, Origin::Ui);
            self.ears.position_ms = position_ms;
        }
    }

    pub fn shuffle(&mut self) {
        let on = !self.settings.shuffle;
        self.settings.shuffle = on;
        self.save_settings();
        let now = self.now();
        if let Some(live) = &mut self.live {
            live.shuffle(on, now);
        }
    }

    pub fn shuffle_as(&mut self, mode: ShuffleMode) {
        self.settings.mode = mode;
        self.save_settings();
        let now = self.now();
        if let Some(live) = &mut self.live {
            live.shuffle_as(mode, now);
        }
    }

    pub fn repeat(&mut self) {
        let now = self.live.as_ref().map(|l| l.snapshot().repeat);
        let mode = match now.unwrap_or_default() {
            RepeatMode::Off => RepeatMode::One,
            RepeatMode::One => RepeatMode::All,
            RepeatMode::All => RepeatMode::Off,
        };
        self.command(Command::SetRepeat { mode }, Origin::Ui);
    }

    pub fn remove(&mut self, index: usize) {
        if let Some(entry) = self.entry(index) {
            let entry_ids = vec![entry];
            self.command(Command::Remove { entry_ids }, Origin::Ui);
        }
    }

    /// The song of one place takes the place of another in the order they play.
    pub fn move_to(&mut self, from: usize, to: usize) {
        let Some(live) = &self.live else {
            return;
        };
        let order = live.order();
        let place = |of: Option<usize>| order.iter().position(|i| Some(*i) == of);
        let (Some(start), Some(end)) = (place(Some(from)), place(Some(to))) else {
            return;
        };
        if from == to || place(live.current()).is_some_and(|now| end <= now) {
            return;
        }
        // Down, it goes behind the one there. Up, ahead of it.
        let after = if start < end {
            Some(end)
        } else {
            end.checked_sub(1)
        };
        let after = after
            .and_then(|at| order.get(at).copied())
            .filter(|i| Some(*i) != live.current())
            .and_then(|i| live.entry(i));
        let Some(entry_id) = live.entry(from) else {
            return;
        };
        self.command(Command::Move { entry_id, after }, Origin::Ui);
    }

    /// Takes away everything that would still play after this song.
    pub fn clear_upcoming(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        let order = live.order();
        let Some(at) = order.iter().position(|i| Some(*i) == live.current()) else {
            return;
        };
        let entry_ids: Vec<_> = order[at + 1..]
            .iter()
            .filter_map(|i| live.entry(*i))
            .collect();
        if !entry_ids.is_empty() {
            self.command(Command::Remove { entry_ids }, Origin::Ui);
        }
    }

    pub fn close(&mut self) {
        let now = self.now();
        if let Some(live) = &mut self.live {
            live.clear(now);
        }
        self.forget_place();
    }

    /// Without minutes, at the end of this song. With 0, no longer.
    pub fn sleep(&mut self, minutes: Option<u64>) -> Value {
        self.sleep_at_end = minutes.is_none();
        self.sleep_at = minutes.filter(|m| *m > 0).map(|m| epoch_ms() + m * 60_000);
        self.sleeps()
    }

    fn sleeps(&self) -> Value {
        json!({"endsAt": self.sleep_at, "atEnd": self.sleep_at_end})
    }

    pub fn haptic(&mut self) {
        self.sound.tell(Told::Haptic);
    }

    pub fn dismiss_error(&mut self) {
        self.error = None;
    }

    /// The page or a list changed the heart of some songs.
    pub fn starred(&mut self, ids: &[String], starred: Option<String>) {
        if let Some(live) = &mut self.live {
            live.update(|page| {
                let here = page["id"]
                    .as_str()
                    .is_some_and(|id| ids.iter().any(|i| i == id));
                if here && page["starred"].is_string() != starred.is_some() {
                    page["starred"] = json!(starred);
                }
            });
        }
        self.page_revision += 1;
        let _ = self.app.emit(CHANGED, ());
    }

    /// The id of the library song that plays, and since when it has a heart.
    pub fn liked(&self) -> Option<(String, Option<String>)> {
        let live = self.live.as_ref()?;
        let track = &live.snapshot().entries.get(live.current()?)?.track;
        let starred = live.page(track)["starred"].as_str().map(str::to_owned);
        (track.source == Source::Navidrome).then(|| (track.id.clone(), starred))
    }

    pub fn songs(&self) -> Vec<Value> {
        let Some(live) = &self.live else {
            return Vec::new();
        };
        let entries = live.snapshot().entries.iter();
        entries.map(|e| live.page(&e.track)).collect()
    }

    // ---- What is shown.

    fn duration(&self) -> Option<u64> {
        let live = self.live.as_ref()?;
        let known = self.ears.duration_ms.or(live.snapshot().duration_ms);
        known.or_else(|| self.playing_song()?.track.duration_ms)
    }

    /// The lock screen. The cover comes later, if it is still that song.
    fn show(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        let now = live.snapshot();
        let Some(entry) = live.current().and_then(|i| now.entries.get(i)) else {
            return;
        };
        let shown = (entry.entry_id.clone(), self.ears.duration_ms);
        let (next, previous) = (
            live.neighbour(1).is_some() || now.continuation.enabled,
            true,
        );
        if self.shown_song.as_ref() == Some(&shown) || now.preview.is_some() {
            return;
        }
        let page = live.page(&entry.track);
        let track = entry.track.clone();
        self.shown_song = Some(shown.clone());
        self.sound.tell(Told::Steps { next, previous });
        let duration_ms = self.ears.duration_ms.or(track.duration_ms);
        let told = move |cover| Told::Song {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_ms,
            cover,
        };
        self.sound.tell(told(None));
        let (app, me, file) = (self.app.clone(), self.me.clone(), self.folder.join("cover"));
        tauri::async_runtime::spawn(async move {
            let Some(bytes) = cover_of(&app, &page).await else {
                return;
            };
            me.run(move |desk| {
                if desk.shown_song.as_ref() == Some(&shown) && std::fs::write(&file, bytes).is_ok()
                {
                    desk.sound.tell(told(Some(file)));
                }
            });
        });
    }

    /// What the page draws, with the names it already knows from Android. The queue, only when it does not have it.
    pub fn snapshot(&self, known: Option<u64>) -> Value {
        let Some(live) = &self.live else {
            return json!({"revision": 0, "queue": [], "playOrder": [], "handPicked": [], "autoSongs": [], "index": -1, "position": 0,
                "duration": 0, "playing": false, "repeat": "off", "online": self.reachable(), "sleep": self.sleeps()});
        };
        let now = live.snapshot();
        let index = |at: Option<usize>| at.map_or(-1, |i| i as i64);
        let (previous, next) = (live.neighbour(-1), live.neighbour(1));
        let preview = now.preview.as_ref().map(|t| live.page(t));
        let position = if live.load().is_some() {
            self.ears.position_ms
        } else {
            now.position_ms
        };
        let mut told = json!({
            "revision": self.page_revision, "index": index(live.current()), "position": position, "duration": self.duration().unwrap_or(0),
            "buffered": self.ears.buffered_ms, "online": self.reachable(), "playing": self.ears.playing || self.ears.waiting && self.wants_to_play(),
            "buffering": self.ears.waiting, "canPrevious": previous.is_some(), "canNext": next.is_some(), "previousIndex": index(previous),
            "nextIndex": index(next), "shuffle": now.shuffle != ShuffleMode::Off, "repeat": now.repeat, "similar": now.continuation.enabled,
            "playlistKind": self.list.as_ref().map(|l| &l.kind), "playlist": self.list.as_ref().map(|l| &l.id), "from": self.from,
            "error": self.error, "audition": preview, "auditionId": preview.as_ref().map(|p| &p["id"]),
            "sleep": self.sleeps(), "listenProblem": self.listens.problem(),
        });
        if known != Some(self.page_revision) {
            let manual: Vec<_> = now
                .manual
                .iter()
                .filter_map(|id| live.position_of(id))
                .collect();
            told["queue"] = json!(self.songs());
            told["playOrder"] = json!(live.order());
            told["handPicked"] = json!(manual);
            told["autoSongs"] = json!(live.automatic());
        }
        told
    }
}

fn queue_file(home: &str) -> String {
    format!("queue-{home}.json")
}

/// A song of the server's suggestions, as the page has one of its lists.
fn offered(item: &Value) -> Option<Value> {
    let about = item.get("track")?;
    let (source, id) = (about["source"].as_str()?, about["source_id"].as_str()?);
    let library = source == "navidrome";
    let mut page = json!({"id": if library { id.to_owned() } else { format!("{source}|{id}") }, "title": about["title"],
        "artist": about["artist"], "album": about["album"], "duration": about["duration"], "musicTrack": about});
    page["coverArt"] = match item["cover"].as_str() {
        _ if library => json!(id),
        Some(cover) => json!(cover),
        None if source == "youtube" => json!(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")),
        None => Value::Null,
    };
    Some(page)
}

/// Who a song is, as the server's API takes it.
pub fn reference(page: &Value) -> Option<Value> {
    if let Some(about) = ["_musicTrack", "musicTrack"]
        .iter()
        .find_map(|n| page.get(n).filter(|v| v.is_object()))
    {
        return Some(about.clone());
    }
    let track = track_of(page)?;
    Some(
        json!({"source": track.source, "source_id": track.id, "title": track.title, "artist": track.artist,
        "album": track.album.unwrap_or_default(), "duration": track.duration_ms.map(|ms| ms as f64 / 1_000.0)}),
    )
}

async fn cover_of(app: &AppHandle, page: &Value) -> Option<Vec<u8>> {
    let server = app.state::<Server>();
    let cover = ["_previewThumb", "coverArt"]
        .iter()
        .find_map(|n| page[n].as_str().filter(|c| !c.is_empty()))?;
    if cover.starts_with("https://") {
        return server.picture(cover).await;
    }
    if cover.starts_with("/api/") {
        return server.cover(cover).await;
    }
    let url = reqwest::Url::parse_with_params(
        "http://x/api/library/getCoverArt",
        [("id", cover), ("size", "512")],
    )
    .ok()?;
    server
        .cover(&format!("{}?{}", url.path(), url.query()?))
        .await
}
