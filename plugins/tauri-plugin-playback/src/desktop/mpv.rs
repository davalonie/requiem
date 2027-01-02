//! One song playing and one prepared behind it. What to play and when is decided by Core, never here.

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use libmpv2_sys as sys;

use super::ffi::{Code, Handle, RawEvent};

/// One load. Never repeated while the engine lives, so a late event says which song it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntryId(i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// The sound device of the system.
    System,
    /// Plays at its pace without a device: for tests.
    Silent,
}

/// Where a song is read from. Its headers go with this load only.
#[derive(Clone, Default)]
pub struct Media {
    /// An address or the path of a file.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub start_ms: u64,
}

/// Without the values of the headers: one of them is the session.
impl fmt::Debug for Media {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self.headers.iter().map(|(name, _)| name).collect();
        f.debug_struct("Media")
            .field("url", &self.url)
            .field("headers", &names)
            .field("start_ms", &self.start_ms)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// It could not be opened. libmpv does not say if it was the network, the session or a song that is gone.
    Source,
    /// It was read and it is not a song.
    Decode,
    /// The sound device could not be opened.
    Output,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// Nothing more to read. Also when the connection was cut: compare the last position with the duration.
    End,
    /// Another load took its place, or it was stopped.
    Stopped,
    Failed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Opening. After a prepared song, the previous one ended by itself.
    Started {
        entry: EntryId,
    },
    Ready {
        entry: EntryId,
        duration_ms: Option<u64>,
    },
    /// The first sound after loading or seeking is ready.
    Positioned {
        entry: EntryId,
    },
    /// Out of data (`true`) or going on again. Not said while libmpv reconnects: the position stands still.
    Starved {
        entry: EntryId,
        waiting: bool,
    },
    Finished {
        entry: EntryId,
        how: Finish,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError(String);

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

impl From<Code> for EngineError {
    fn from(code: Code) -> Self {
        Self(code.text())
    }
}

const STARVED: u64 = 1;

pub struct Engine {
    mpv: Handle,
    /// The entry of the last start event heard: libmpv does not name it in the ones that follow.
    current: AtomicI64,
    starved: AtomicBool,
}

impl Engine {
    /// Trusts whom the system does. On macOS libmpv does not know whom, so there it opens nothing over HTTPS.
    pub fn new(output: Output) -> Result<Self, EngineError> {
        // Without a list it would check nothing.
        Self::start(output, cfg!(target_os = "macos").then_some("/dev/null"))
    }

    /// Trusts the certificates of a PEM file. Windows always asks the system.
    pub fn trusting(output: Output, authorities: &Path) -> Result<Self, EngineError> {
        let file = authorities.to_str().ok_or(Code::INVALID)?;
        Self::start(output, Some(file))
    }

    fn start(output: Output, authorities: Option<&str>) -> Result<Self, EngineError> {
        // Nothing of the person's own mpv, nor programs of others.
        let scripts = [("load-scripts", "no"), ("ytdl", "no")];
        let mut options = vec![
            ("config", "no"),
            ("terminal", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            // Only the sound of what was asked for: no covers, no files beside it, no list that names others.
            ("vid", "no"),
            ("sid", "no"),
            ("audio-display", "no"),
            ("audio-file-auto", "no"),
            ("sub-auto", "no"),
            ("access-references", "no"),
            ("idle", "yes"),
            ("audio-client-name", "Requiem"),
            // mpv accepts any certificate unless told otherwise, and the session travels in the request.
            ("tls-verify", "yes"),
            ("network-timeout", "15"),
            // The next song is opened before this one ends.
            ("prefetch-playlist", "yes"),
            ("gapless-audio", "weak"),
        ];
        if output == Output::Silent {
            options.push(("ao", "null"));
        }
        if let Some(file) = authorities {
            options.push(("tls-ca-file", file));
        }
        let mpv = Handle::new(&options, &scripts)?;
        mpv.observe_flag("paused-for-cache", STARVED)?;
        Ok(Self {
            mpv,
            current: AtomicI64::new(0),
            starved: AtomicBool::new(false),
        })
    }

    /// Plays this now. Whatever was playing or prepared is let go.
    pub fn load(&self, media: &Media, play: bool) -> Result<EntryId, EngineError> {
        let options = options(media)?;
        self.mpv.set_flag("pause", !play)?;
        Ok(EntryId(self.mpv.load(&media.url, "replace", &options)?))
    }

    /// Leaves this ready to start, without a gap, when the current song ends.
    pub fn preload(&self, media: &Media) -> Result<EntryId, EngineError> {
        Ok(EntryId(self.mpv.load(
            &media.url,
            "append",
            &options(media)?,
        )?))
    }

    /// Whether it was still waiting. A song already playing is not touched.
    pub fn cancel_preload(&self, entry: EntryId) -> bool {
        let playing = self.mpv.integer("playlist-playing-pos");
        let count = self.mpv.integer("playlist-count").unwrap_or(0);
        let found = (0..count).find(|i| {
            self.mpv.integer(&format!("playlist/{i}/id")) == Some(entry.0) && Some(*i) != playing
        });
        found.is_some_and(|i| {
            self.mpv
                .command(&["playlist-remove", &i.to_string()])
                .is_ok()
        })
    }

    pub fn play(&self) -> Result<(), EngineError> {
        Ok(self.mpv.set_flag("pause", false)?)
    }

    pub fn pause(&self) -> Result<(), EngineError> {
        Ok(self.mpv.set_flag("pause", true)?)
    }

    /// Fails while the song is still opening: start it at that second with [`Media::start_ms`].
    pub fn seek(&self, position_ms: u64) -> Result<(), EngineError> {
        Ok(self
            .mpv
            .command(&["seek", &seconds(position_ms), "absolute+exact"])?)
    }

    pub fn stop(&self) -> Result<(), EngineError> {
        Ok(self.mpv.command(&["stop"])?)
    }

    /// `level` from 0 to 1, as the volume of a web page: half of it is half the amplitude. mpv's own scale is cubic.
    pub fn set_volume(&self, level: f64) -> Result<(), EngineError> {
        let level = level.clamp(0.0, 1.0);
        Ok(self.mpv.set_number("volume", level.cbrt() * 100.0)?)
    }

    /// Whether the whole file was read. A song that ends before that was cut.
    pub fn read_to_the_end(&self) -> bool {
        match (
            self.mpv.integer("stream-pos"),
            self.mpv.integer("file-size"),
        ) {
            (Some(at), Some(size)) => at >= size,
            _ => false,
        }
    }

    pub fn position_ms(&self) -> Option<u64> {
        self.mpv.number("time-pos").map(millis)
    }

    /// Up to where the song can go on without the network.
    pub fn buffered_ms(&self) -> Option<u64> {
        self.mpv.number("demuxer-cache-time").map(millis)
    }

    /// The next event, or `None` after `timeout`. For one thread that does nothing else.
    pub fn wait(&self, timeout: Duration) -> Option<Event> {
        let until = std::time::Instant::now() + timeout;
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            let event = self.mpv.wait(left.as_secs_f64())?;
            if let Some(event) = self.heard(event) {
                return Some(event);
            }
        }
    }

    fn heard(&self, event: RawEvent) -> Option<Event> {
        let entry = EntryId(self.current.load(Ordering::Relaxed));
        Some(match event {
            RawEvent::Start { entry } => {
                self.current.store(entry, Ordering::Relaxed);
                Event::Started {
                    entry: EntryId(entry),
                }
            }
            RawEvent::Loaded => Event::Ready {
                entry,
                duration_ms: self.mpv.number("duration").map(millis),
            },
            RawEvent::Restarted => Event::Positioned { entry },
            // libmpv also reports the first value, which is no change.
            RawEvent::Flag { id: STARVED, on }
                if self.starved.swap(on, Ordering::Relaxed) != on =>
            {
                Event::Starved { entry, waiting: on }
            }
            RawEvent::End {
                entry,
                reason,
                error,
            } => Event::Finished {
                entry: EntryId(entry),
                how: finish(reason, error),
            },
            RawEvent::Flag { .. } | RawEvent::Shutdown | RawEvent::Other => return None,
        })
    }
}

fn finish(reason: u32, error: i32) -> Finish {
    match reason {
        sys::mpv_end_file_reason_MPV_END_FILE_REASON_EOF => Finish::End,
        sys::mpv_end_file_reason_MPV_END_FILE_REASON_ERROR => Finish::Failed(match error {
            sys::mpv_error_MPV_ERROR_LOADING_FAILED => Failure::Source,
            sys::mpv_error_MPV_ERROR_UNKNOWN_FORMAT | sys::mpv_error_MPV_ERROR_NOTHING_TO_PLAY => {
                Failure::Decode
            }
            sys::mpv_error_MPV_ERROR_AO_INIT_FAILED => Failure::Output,
            _ => Failure::Other,
        }),
        // A list of other addresses is not a song.
        sys::mpv_end_file_reason_MPV_END_FILE_REASON_REDIRECT => Finish::Failed(Failure::Decode),
        _ => Finish::Stopped,
    }
}

fn options(media: &Media) -> Result<Vec<(&'static str, String)>, EngineError> {
    let mut options = vec![("start", seconds(media.start_ms))];
    if !media.headers.is_empty() {
        let mut lines = Vec::new();
        for (name, value) in &media.headers {
            // mpv splits the list at commas, and a line break would start another header.
            if [name, value]
                .iter()
                .any(|t| t.contains(',') || t.contains(char::is_control))
            {
                return Err(EngineError(format!("the header {name:?} cannot be sent")));
            }
            lines.push(format!("{name}: {value}"));
        }
        options.push(("http-header-fields", lines.join(",")));
    }
    Ok(options)
}

fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1_000, ms % 1_000)
}

fn millis(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1_000.0).round() as u64
}
