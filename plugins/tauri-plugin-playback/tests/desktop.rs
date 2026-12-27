//! libmpv behind the engine, without a sound device: a file, a server that asks for the session and one that fails.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri_plugin_playback::desktop::{Engine, EntryId, Event, Failure, Finish, Media, Output};

/// 8 kHz, 16 bits, one channel.
const BYTES_PER_SECOND: usize = 16_000;

fn tone(seconds: usize) -> Vec<u8> {
    let size = seconds * BYTES_PER_SECOND;
    let mut wav = Vec::with_capacity(size + 44);
    wav.extend(b"RIFF");
    wav.extend((size as u32 + 36).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(8_000u32.to_le_bytes());
    wav.extend((BYTES_PER_SECOND as u32).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((size as u32).to_le_bytes());
    for i in 0..size / 2 {
        let value = (i as f64 * 440.0 * std::f64::consts::TAU / 8_000.0).sin() * 8_000.0;
        wav.extend((value as i16).to_le_bytes());
    }
    wav
}

#[derive(Debug, Clone)]
struct Seen {
    path: String,
    headers: HashMap<String, String>,
}

/// `/song/N` N seconds for who brings the session, `/cut/N` closes the connection after a third of them, `/text`
/// is not music. The rest is 404.
struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                std::thread::spawn(move || answer(stream, &log));
            }
        });
        Self { base, seen }
    }

    fn song(&self, path: &str) -> Media {
        Media {
            url: format!("{}{path}", self.base),
            headers: vec![("X-Session-Id".into(), "session-of-ana".into())],
            start_ms: 0,
        }
    }

    fn seen(&self, path: &str) -> Vec<Seen> {
        let all = self.seen.lock().unwrap();
        all.iter().filter(|s| s.path == path).cloned().collect()
    }
}

fn answer(mut stream: TcpStream, log: &Mutex<Vec<Seen>>) -> Option<()> {
    let mut lines = BufReader::new(stream.try_clone().ok()?).lines();
    let path = lines.next()?.ok()?.split(' ').nth(1)?.to_owned();
    let headers: HashMap<_, _> = lines
        .map_while(Result::ok)
        .take_while(|l| !l.is_empty())
        .filter_map(|l| {
            l.split_once(": ")
                .map(|(n, v)| (n.to_lowercase(), v.to_owned()))
        })
        .collect();
    let allowed = headers.get("x-session-id").map(String::as_str) == Some("session-of-ana");
    let from = headers
        .get("range")
        .and_then(|r| r.strip_prefix("bytes=")?.split('-').next()?.parse().ok())
        .unwrap_or(0usize);
    log.lock().unwrap().push(Seen {
        path: path.clone(),
        headers,
    });
    let (kind, seconds) = path[1..].split_once('/').unwrap_or((&path[1..], "0"));
    let body = match kind {
        "song" | "cut" if !allowed => return status(&mut stream, "401 Unauthorized"),
        "song" | "cut" => tone(seconds.parse().ok()?),
        "text" => b"this is not music\n".repeat(400),
        _ => return status(&mut stream, "404 Not Found"),
    };
    let from = from.min(body.len());
    write!(
        stream,
        "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\n\
         Content-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
        body.len() - from,
        body.len() - 1,
        body.len()
    )
    .ok()?;
    let to = if kind == "cut" {
        body.len() / 3
    } else {
        body.len()
    };
    stream.write_all(body.get(from..to)?).ok()
}

fn status(stream: &mut TcpStream, line: &str) -> Option<()> {
    write!(
        stream,
        "HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .ok()
}

fn engine() -> Engine {
    Engine::new(Output::Silent).unwrap()
}

/// Every event until `last`, which comes at the end.
fn until(engine: &Engine, last: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut heard = Vec::new();
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if let Some(event) = engine.wait(Duration::from_millis(200)) {
            heard.push(event);
            if last(&event) {
                return heard;
            }
        }
    }
    panic!("it never came; heard {heard:?}");
}

fn positioned(entry: EntryId) -> impl Fn(&Event) -> bool {
    move |e| *e == Event::Positioned { entry }
}

fn finished(entry: EntryId) -> impl Fn(&Event) -> bool {
    move |e| matches!(e, Event::Finished { entry: of, .. } if *of == entry)
}

fn how(events: &[Event]) -> Finish {
    match events.last() {
        Some(Event::Finished { how, .. }) => *how,
        other => panic!("{other:?}"),
    }
}

struct File(PathBuf);

impl File {
    fn new(name: &str, seconds: usize) -> Self {
        let path = std::env::temp_dir().join(format!("requiem-{}-{name}.wav", std::process::id()));
        std::fs::write(&path, tone(seconds)).unwrap();
        Self(path)
    }

    fn media(&self, start_ms: u64) -> Media {
        Media {
            url: self.0.to_str().unwrap().into(),
            start_ms,
            ..Media::default()
        }
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn a_file_plays_pauses_seeks_and_ends() {
    let (file, engine) = (File::new("whole", 30), engine());
    let entry = engine.load(&file.media(5_000), true).unwrap();
    let events = until(&engine, positioned(entry));
    assert!(
        events.contains(&Event::Ready {
            entry,
            duration_ms: Some(30_000)
        }),
        "{events:?}"
    );
    std::thread::sleep(Duration::from_millis(600));
    let position = engine.position_ms().unwrap();
    assert!((5_200..7_000).contains(&position), "{position}");

    engine.pause().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let paused = engine.position_ms();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(engine.position_ms(), paused);

    engine.seek(29_000).unwrap();
    until(&engine, positioned(entry));
    // The silent device counts its own buffer: up to 0.2 s less.
    let position = engine.position_ms().unwrap();
    assert!((28_750..=29_000).contains(&position), "{position}");
    engine.play().unwrap();
    assert_eq!(how(&until(&engine, finished(entry))), Finish::End);
}

#[test]
fn the_session_travels_with_its_load_only() {
    let (server, engine) = (Server::start(), engine());
    let entry = engine.load(&server.song("/song/20"), true).unwrap();
    until(&engine, positioned(entry));
    let seen = server.seen("/song/20");
    assert_eq!(seen[0].headers["x-session-id"], "session-of-ana");

    let stranger = Media {
        headers: Vec::new(),
        ..server.song("/song/21")
    };
    let entry = engine.load(&stranger, true).unwrap();
    let events = until(&engine, finished(entry));
    assert_eq!(how(&events), Finish::Failed(Failure::Source));
    assert!(
        !server.seen("/song/21")[0]
            .headers
            .contains_key("x-session-id")
    );
}

#[test]
fn the_prepared_song_follows_by_itself() {
    let (server, engine) = (Server::start(), engine());
    let first = engine.load(&server.song("/song/3"), true).unwrap();
    let second = engine.preload(&server.song("/song/4")).unwrap();
    let events = until(&engine, positioned(second));
    let place = |wanted: Event| events.iter().position(|e| *e == wanted);
    let ended = place(Event::Finished {
        entry: first,
        how: Finish::End,
    });
    let started = place(Event::Started { entry: second });
    assert!(ended.is_some() && ended < started, "{events:?}");
}

#[test]
fn a_cancelled_song_does_not_follow() {
    let (server, engine) = (Server::start(), engine());
    let first = engine.load(&server.song("/song/3"), true).unwrap();
    until(&engine, positioned(first));
    let second = engine.preload(&server.song("/song/4")).unwrap();
    assert!(!engine.cancel_preload(first));
    assert!(engine.cancel_preload(second));
    assert!(!engine.cancel_preload(second));
    until(&engine, finished(first));
    assert_eq!(engine.wait(Duration::from_secs(1)), None);
}

#[test]
fn a_late_end_names_the_song_it_is_of() {
    let (server, engine) = (Server::start(), engine());
    let first = engine.load(&server.song("/song/20"), true).unwrap();
    until(&engine, positioned(first));
    let second = engine.load(&server.song("/song/21"), true).unwrap();
    assert_ne!(first, second);
    let events = until(&engine, positioned(second));
    assert!(
        events.contains(&Event::Finished {
            entry: first,
            how: Finish::Stopped
        }),
        "{events:?}"
    );
}

#[test]
fn what_cannot_play_says_so() {
    let (server, engine) = (Server::start(), engine());
    for (path, why) in [("/gone", Failure::Source), ("/text", Failure::Decode)] {
        let entry = engine.load(&server.song(path), true).unwrap();
        assert_eq!(
            how(&until(&engine, finished(entry))),
            Finish::Failed(why),
            "{path}"
        );
    }
}

/// libmpv asks for the rest several times and then takes it for the end of the song. Whoever hears that end must look
/// at the second it reached. Meanwhile the position stands still, and not always with a `Starved`.
#[test]
fn a_cut_connection_ends_like_a_song_but_too_soon() {
    let (server, engine) = (Server::start(), engine());
    let entry = engine.load(&server.song("/cut/9"), true).unwrap();
    let mut reached = 0;
    let end = Instant::now() + Duration::from_secs(40);
    let how = loop {
        assert!(Instant::now() < end, "it never ended");
        reached = engine.position_ms().unwrap_or(reached);
        if let Some(Event::Finished { how, entry: of }) = engine.wait(Duration::from_millis(50)) {
            assert_eq!(of, entry);
            break how;
        }
    };
    assert_eq!(how, Finish::End);
    assert!((2_000..3_500).contains(&reached), "{reached}");
    let asked = server.seen("/cut/9");
    assert!(asked.len() > 1, "it was not asked for again");
    assert!(
        asked
            .iter()
            .all(|s| s.headers["x-session-id"] == "session-of-ana")
    );
}

#[test]
fn a_header_cannot_bring_another() {
    let engine = engine();
    for value in ["a\r\nX-Other: b", "a,X-Other: b"] {
        let media = Media {
            url: "http://127.0.0.1:9/".into(),
            headers: vec![("X-Session-Id".into(), value.into())],
            start_ms: 0,
        };
        assert!(engine.load(&media, true).is_err());
        assert!(!format!("{media:?}").contains("X-Other"));
    }
}
