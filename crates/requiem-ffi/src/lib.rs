//! Requiem Core for a service written in another language (#67). JSON in, JSON out: the same documents as the
//! browser binding and the shared examples.
//!
//! A session is named by a number, never by an address: a call with one that was released is an error, not a crash.

mod java;

use std::collections::HashMap;
use std::fmt;
use std::sync::{LazyLock, Mutex};

use requiem_contract::{Entry, EntryId, ErrorCode, Input, Snapshot, Variant};
use requiem_core::offline::{Chooser, CopyRequest, saving};
use requiem_core::{Config, Saved, Session};
use serde::Serialize;

#[derive(Debug)]
pub enum Error {
    /// The document is not one of the contract.
    Document(serde_json::Error),
    /// The saved session cannot be used.
    Saved(ErrorCode),
    /// Released, or never made.
    Unknown,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // serde_json says where, not what: no title or identifier of the document reaches a log.
            Self::Document(e) => write!(f, "invalid document at {}:{}", e.line(), e.column()),
            Self::Saved(code) => write!(f, "saved session refused: {code:?}"),
            Self::Unknown => f.write_str("unknown session"),
        }
    }
}

impl std::error::Error for Error {}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Document(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What the other language holds by its number.
struct Held<T> {
    last: i64,
    items: HashMap<i64, T>,
}

type Table<T> = LazyLock<Mutex<Held<T>>>;

const fn table<T>() -> Table<T> {
    LazyLock::new(|| {
        Mutex::new(Held {
            last: 0,
            items: HashMap::new(),
        })
    })
}

/// A session and the queue its host already has, so that [`view`] sends a long one only when it changes.
struct Live {
    core: Session,
    /// Number of the queue below; starts at 1, so a host that has none asks with 0.
    queue: u64,
    seen: Option<u64>,
    entries: Vec<Entry>,
    order: Vec<EntryId>,
}

impl Live {
    fn new(core: Session) -> Self {
        Self {
            core,
            queue: 0,
            seen: None,
            entries: Vec::new(),
            order: Vec::new(),
        }
    }

    fn view(&mut self, known: u64) -> View<'_> {
        let s = self.core.snapshot();
        // Every change of the queue raises the revision; progress and ticks do not.
        if self.seen != Some(s.revision) {
            self.seen = Some(s.revision);
            if self.queue == 0 || self.entries != s.entries || self.order != s.order {
                self.queue += 1;
                self.entries.clone_from(&s.entries);
                self.order.clone_from(&s.order);
            }
        }
        let changed = self.queue != known;
        View {
            queue: self.queue,
            entries: changed.then_some(&self.entries),
            order: changed.then_some(&self.order),
            state: without_queue(s),
        }
    }
}

/// The snapshot in two parts: the queue, only when the host does not have it, and the rest.
#[derive(Serialize)]
struct View<'a> {
    queue: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    entries: Option<&'a [Entry]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<&'a [EntryId]>,
    /// A snapshot whose `entries` and `order` are empty.
    state: Snapshot,
}

fn without_queue(s: &Snapshot) -> Snapshot {
    Snapshot {
        version: s.version,
        session_id: s.session_id.clone(),
        account: s.account.clone(),
        revision: s.revision,
        entries: Vec::new(),
        order: Vec::new(),
        current: s.current.clone(),
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
        playback: s.playback,
        play_when_ready: s.play_when_ready,
        preview: s.preview.clone(),
        shuffle: s.shuffle,
        repeat: s.repeat,
        context: s.context.clone(),
        manual: s.manual.clone(),
        continuation: s.continuation.clone(),
        last_error: s.last_error.clone(),
        capabilities: s.capabilities.clone(),
    }
}

static SESSIONS: Table<Live> = table();
static CHOOSERS: Table<Chooser> = table();

fn locked<T>(table: &Table<T>) -> std::sync::MutexGuard<'_, Held<T>> {
    table.lock().unwrap_or_else(|e| e.into_inner())
}

fn hold<T>(table: &Table<T>, item: T) -> i64 {
    let mut held = locked(table);
    held.last += 1;
    let id = held.last;
    held.items.insert(id, item);
    id
}

fn with<T, R>(table: &Table<T>, id: i64, run: impl FnOnce(&mut T) -> R) -> Result<R> {
    locked(table)
        .items
        .get_mut(&id)
        .map(run)
        .ok_or(Error::Unknown)
}

fn json(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

/// `config`: a [`Config`] document.
pub fn create(config: &str) -> Result<i64> {
    let config: Config = serde_json::from_str(config)?;
    Ok(hold(&SESSIONS, Live::new(Session::new(config))))
}

/// `saved`: what [`save`] answered.
pub fn restore(saved: &str) -> Result<i64> {
    let saved: Saved = serde_json::from_str(saved)?;
    let session = Session::restore(saved).map_err(|e| Error::Saved(e.code))?;
    Ok(hold(&SESSIONS, Live::new(session)))
}

/// Feeds one [`Input`] document; answers the [`requiem_core::Output`] document.
pub fn handle(session: i64, input: &str) -> Result<String> {
    let input: Input = serde_json::from_str(input)?;
    json(&with(&SESSIONS, session, |s| s.core.handle(input))?)
}

pub fn snapshot(session: i64) -> Result<String> {
    with(&SESSIONS, session, |s| json(s.core.snapshot()))?
}

/// The snapshot without its queue, plus the queue when `known` is not its number: `{queue, entries?, order?, state}`.
/// For a host that looks at every progress of a long queue.
pub fn view(session: i64, known: u64) -> Result<String> {
    with(&SESSIONS, session, |s| json(&s.view(known)))?
}

pub fn save(session: i64) -> Result<String> {
    with(&SESSIONS, session, |s| json(&s.core.save()))?
}

/// The next tracks in the real play order.
pub fn upcoming(session: i64, count: usize) -> Result<String> {
    with(&SESSIONS, session, |s| json(&s.core.upcoming(count)))?
}

pub fn release(session: i64) {
    locked(&SESSIONS).items.remove(&session);
}

/// Which copy of a song each play asks for (#70).
pub fn copies() -> i64 {
    hold(&CHOOSERS, Chooser::default())
}

/// `request`: a [`CopyRequest`] document. Answers a [`requiem_contract::CopyChoice`] document or `null`.
pub fn choose(copies: i64, request: &str, now_ms: u64) -> Result<String> {
    let request: CopyRequest = serde_json::from_str(request)?;
    json(&with(&CHOOSERS, copies, |c| c.choose(&request, now_ms))?)
}

/// The server could not start with `variant`: the next one, or `null`.
pub fn refused(copies: i64, request: &str, variant: &str, now_ms: u64) -> Result<String> {
    let request: CopyRequest = serde_json::from_str(request)?;
    let variant: Variant = serde_json::from_value(variant.into())?;
    json(&with(&CHOOSERS, copies, |c| {
        c.refused(&request, variant, now_ms)
    })?)
}

/// Whether songs started now would be asked in their data-saving copy.
pub fn saves(request: &str) -> Result<bool> {
    let request: CopyRequest = serde_json::from_str(request)?;
    Ok(saving(request.saver, request.connection))
}

pub fn release_copies(copies: i64) {
    locked(&CHOOSERS).items.remove(&copies);
}
