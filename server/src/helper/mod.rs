//! The Python helper, supervised (#81). Rust starts one helper process when work arrives,
//! queues work by priority and account, enforces deadlines and cancellation, keeps results
//! (stream URLs included) after the process is gone, and stops it when idle.
//!
//! - **One instance.** Starting and stopping are serialised: concurrent first requests share
//!   one start, and a request that arrives while the helper stops waits and starts a new one.
//! - **Modes.** `ondemand` stops as soon as nothing runs; `idle` (the default) after
//!   [`Config::idle`] without work; `persistent` never stops on its own. The idle time counts
//!   from the end of the last operation: a running download is never stopped by it.
//! - **Queue.** Two lanes. Short operations (searches, pages, stream resolution): at most
//!   [`Config::workers`] run, [`Config::per_account`] per account. Downloads, which take seconds
//!   to minutes, have their own lane: at most [`Config::downloads`] run,
//!   [`Config::downloads_per_account`] per account. A person's downloads never make their
//!   searches or playback wait. In each lane playback goes before browsing, browsing before
//!   prefetch and prefetch before imports. The queue holds at most [`Config::queue`] waiting
//!   (beyond that: busy).
//! - **Failures.** If the process dies, every pending operation fails as `crashed`
//!   (retryable), its process group (yt-dlp's ffmpeg included) is killed and its temporary
//!   folder removed. Three crashes in a minute pause new starts for 30 s.
//! - **Privacy.** The helper never receives an account or a session: Rust checks permissions
//!   before asking.

// Operations beyond `resolve`, and the priorities of prefetch and imports, are used by #82,
// #83 and #85 as their routes move to Rust.
#![cfg_attr(not(test), allow(dead_code))]

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

pub(crate) mod streams;

pub(crate) const PROTOCOL: u64 = 1;
const CRASH_WINDOW: Duration = Duration::from_secs(60);
const CRASH_LIMIT: usize = 3;
const CRASH_PAUSE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    OnDemand,
    Idle,
    Persistent,
}

impl Mode {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "ondemand" => Some(Mode::OnDemand),
            "idle" => Some(Mode::Idle),
            "persistent" => Some(Mode::Persistent),
            _ => None,
        }
    }
}

/// Explicit playback first, then what a person waits for on screen (search, an artist page),
/// then prefetching, then imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Priority {
    Playback,
    Browse,
    Prefetch,
    Import,
}

#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub python: PathBuf,
    pub script: PathBuf,
    /// Extra environment for the helper (cookies file, test operations).
    pub env: Vec<(String, String)>,
    pub mode: Mode,
    pub idle: Duration,
    pub workers: usize,
    pub per_account: usize,
    /// The download lane: at most this many at once, as the server's shared download slots.
    pub downloads: usize,
    pub downloads_per_account: usize,
    pub queue: usize,
    /// Each instance gets its own folder here as TMPDIR, removed when it ends.
    pub temp_root: PathBuf,
    pub start_timeout: Duration,
    pub stop_grace: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Failure {
    /// The queue is full.
    Busy,
    /// The helper cannot start now (missing, crashing repeatedly); with the reason.
    Unavailable(String),
    /// The process ended while the operation ran.
    Crashed,
    TimedOut,
    Cancelled,
    /// The helper answered an error.
    Remote {
        kind: String,
        message: String,
        retryable: bool,
        /// The start of the provider's own message, without anything private, when it is a new one.
        said: Option<String>,
    },
}

/// What a failure means for whoever asked for the song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    /// It cannot be had: removed, private, not in this country.
    Unavailable,
    /// The provider wants fewer requests.
    Limited,
    /// A bad moment of the provider, the network or the helper.
    Temporary,
    TimedOut,
    /// Too many songs wait to be resolved.
    Busy,
    /// An answer that is not valid, or that nobody has a name for.
    Unknown,
}

impl Cause {
    /// As the log line says it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Cause::Unavailable => "unavailable",
            Cause::Limited => "limited",
            Cause::Temporary => "temporary",
            Cause::TimedOut => "timeout",
            Cause::Busy => "busy",
            Cause::Unknown => "unknown",
        }
    }
}

impl Failure {
    pub(crate) fn cause(&self) -> Cause {
        match self {
            Failure::Busy => Cause::Busy,
            Failure::Unavailable(_) | Failure::Crashed | Failure::Cancelled => Cause::Temporary,
            Failure::TimedOut => Cause::TimedOut,
            Failure::Remote { kind, .. } => match kind.as_str() {
                "unavailable" => Cause::Unavailable,
                "limited" => Cause::Limited,
                "transient" => Cause::Temporary,
                _ => Cause::Unknown,
            },
        }
    }

    /// A few words about it for the log.
    pub(crate) fn words(&self) -> String {
        match self {
            Failure::Busy => "queue full".into(),
            Failure::Unavailable(why) => why.clone(),
            Failure::Crashed => "the helper died".into(),
            Failure::TimedOut => "no answer in time".into(),
            Failure::Cancelled => "cancelled".into(),
            Failure::Remote { message, said, .. } => match said {
                Some(said) => format!("{message}: {said}"),
                None => message.clone(),
            },
        }
    }

    pub(crate) fn retryable(&self) -> bool {
        match self {
            Failure::Busy | Failure::Crashed | Failure::TimedOut => true,
            Failure::Unavailable(_) | Failure::Cancelled => false,
            Failure::Remote { retryable, .. } => *retryable,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            python: "python3".into(),
            script: "server/helper/requiem_helper.py".into(),
            env: Vec::new(),
            mode: Mode::Idle,
            idle: Duration::from_secs(60),
            workers: 3,
            per_account: 2,
            downloads: 3,
            downloads_per_account: 2,
            queue: 64,
            temp_root: PathBuf::new(),
            start_timeout: Duration::from_secs(20),
            stop_grace: Duration::from_secs(5),
        }
    }
}

impl Config {
    /// REQUIEM_HELPER_PYTHON, REQUIEM_HELPER_SCRIPT, REQUIEM_HELPER_MODE (ondemand, idle,
    /// persistent), REQUIEM_HELPER_IDLE_SECONDS, REQUIEM_HELPER_WORKERS and 0.X's
    /// YTDLP_COOKIES_FILE.
    pub(crate) fn from_env() -> std::io::Result<Self> {
        use crate::env::{invalid, number, path, text};
        let mut cfg = Self::default();
        if let Some(v) = path("REQUIEM_HELPER_PYTHON") {
            cfg.python = v.into();
        }
        if let Some(v) = path("REQUIEM_HELPER_SCRIPT") {
            cfg.script = v.into();
        }
        if let Some(v) = text("REQUIEM_HELPER_MODE") {
            cfg.mode = Mode::parse(&v).ok_or_else(|| invalid("REQUIEM_HELPER_MODE"))?;
        }
        if let Some(seconds) = number("REQUIEM_HELPER_IDLE_SECONDS")? {
            cfg.idle = Duration::from_secs(seconds);
        }
        if let Some(n) = number("REQUIEM_HELPER_WORKERS")? {
            if !(1..=16).contains(&n) {
                return Err(invalid("REQUIEM_HELPER_WORKERS"));
            }
            cfg.workers = n;
        }
        if let Some(file) = text("YTDLP_COOKIES_FILE") {
            cfg.env.push(("REQUIEM_HELPER_COOKIES".into(), file));
        }
        Ok(cfg)
    }

    /// Its temporary folders go under the data directory unless set.
    pub(crate) fn placed(&self, data: &std::path::Path) -> Self {
        let mut cfg = self.clone();
        if cfg.temp_root.as_os_str().is_empty() {
            cfg.temp_root = data.join("helper");
        }
        cfg
    }
}

/// Time as the supervisor reads it: real in the server, moved by hand in tests.
pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub(crate) struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

enum Message {
    Progress(Value),
    Done(Result<Value, Failure>),
}

type Pending = Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<Message>>>>;

/// A running helper process.
struct Process {
    generation: u64,
    child: Child,
    pid: u32,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
    temp: PathBuf,
}

#[derive(Clone)]
struct Handle {
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Pending,
}

#[derive(Default)]
struct Life {
    process: Option<Process>,
    generation: u64,
    crashes: VecDeque<Instant>,
    paused_until: Option<Instant>,
    starts: u64,
}

/// Which limits an operation counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Lane {
    Short,
    Download,
}
impl Lane {
    fn of(op: &str) -> Self {
        if op == "download" {
            Lane::Download
        } else {
            Lane::Short
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}

struct Waiting {
    account: i64,
    lane: Lane,
    grant: oneshot::Sender<()>,
}

#[derive(Default)]
struct Slots {
    running: [usize; 2],
    per_account: HashMap<(Lane, i64), usize>,
    waiting: BTreeMap<(Priority, u64), Waiting>,
    /// Operations past the queue, being sent or running.
    active: usize,
    last_active: Option<Instant>,
}

pub(crate) struct Helper {
    config: Config,
    clock: Arc<dyn Clock>,
    life: tokio::sync::Mutex<Life>,
    slots: Mutex<Slots>,
    next: AtomicU64,
}

/// Measured facts about the helper, for the lab and the stats.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub running: bool,
    pub pid: Option<u32>,
    pub starts: u64,
    pub active: usize,
    pub waiting: usize,
}

impl Helper {
    pub(crate) fn new(config: Config, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            config,
            clock,
            life: tokio::sync::Mutex::new(Life::default()),
            slots: Mutex::new(Slots::default()),
            next: AtomicU64::new(1),
        })
    }

    pub(crate) async fn status(&self) -> Status {
        let life = self.life.lock().await;
        let slots = self.slots.lock().unwrap();
        Status {
            running: life.process.is_some(),
            pid: life.process.as_ref().map(|p| p.pid),
            starts: life.starts,
            active: slots.active,
            waiting: slots.waiting.len(),
        }
    }

    /// Runs `op` for `account`. `progress` receives the helper's progress messages.
    pub(crate) async fn call(
        self: &Arc<Self>,
        account: i64,
        priority: Priority,
        op: &str,
        args: Value,
        deadline: Duration,
        progress: Option<mpsc::UnboundedSender<Value>>,
    ) -> Result<Value, Failure> {
        let work = async {
            let _slot = self.acquire(account, priority, Lane::of(op)).await?;
            let _active = Active::new(self);
            let handle = self.ensure_started().await?;
            self.send(&handle, op, args, progress).await
        };
        match tokio::time::timeout(deadline, work).await {
            Ok(result) => result,
            Err(_) => Err(Failure::TimedOut),
        }
    }

    async fn send(
        self: &Arc<Self>,
        handle: &Handle,
        op: &str,
        args: Value,
        progress: Option<mpsc::UnboundedSender<Value>>,
    ) -> Result<Value, Failure> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::unbounded_channel();
        handle.pending.lock().unwrap().insert(id, tx);
        // Dropped on success, timeout or a caller that went away: the helper is told to stop.
        let mut guard = InFlight {
            id,
            handle: handle.clone(),
            done: false,
        };
        let line = json!({"id": id, "op": op, "args": args}).to_string() + "\n";
        if handle
            .stdin
            .lock()
            .await
            .write_all(line.as_bytes())
            .await
            .is_err()
        {
            guard.done = true;
            handle.pending.lock().unwrap().remove(&id);
            return Err(Failure::Crashed);
        }
        loop {
            match rx.recv().await {
                Some(Message::Progress(value)) => {
                    if let Some(p) = &progress {
                        let _ = p.send(value);
                    }
                }
                Some(Message::Done(result)) => {
                    guard.done = true;
                    return result;
                }
                None => {
                    guard.done = true;
                    return Err(Failure::Crashed);
                }
            }
        }
    }

    fn limits(&self, lane: Lane) -> (usize, usize) {
        match lane {
            Lane::Short => (self.config.workers, self.config.per_account),
            Lane::Download => (self.config.downloads, self.config.downloads_per_account),
        }
    }

    /// Room for one more operation of `account` in `lane`.
    fn room(&self, slots: &Slots, account: i64, lane: Lane) -> bool {
        let (total, mine) = self.limits(lane);
        slots.running[lane.index()] < total
            && slots
                .per_account
                .get(&(lane, account))
                .copied()
                .unwrap_or(0)
                < mine
    }

    fn take(slots: &mut Slots, account: i64, lane: Lane) {
        slots.running[lane.index()] += 1;
        *slots.per_account.entry((lane, account)).or_default() += 1;
    }

    fn give_back(slots: &mut Slots, account: i64, lane: Lane) {
        slots.running[lane.index()] -= 1;
        if let Some(n) = slots.per_account.get_mut(&(lane, account)) {
            *n -= 1;
            if *n == 0 {
                slots.per_account.remove(&(lane, account));
            }
        }
    }

    async fn acquire(
        self: &Arc<Self>,
        account: i64,
        priority: Priority,
        lane: Lane,
    ) -> Result<Slot, Failure> {
        let receiver = {
            let mut slots = self.slots.lock().unwrap();
            // Waiters that went away no longer hold a place.
            slots.waiting.retain(|_, w| !w.grant.is_closed());
            if self.room(&slots, account, lane) {
                Self::take(&mut slots, account, lane);
                None
            } else if slots.waiting.len() >= self.config.queue {
                return Err(Failure::Busy);
            } else {
                let (grant, receiver) = oneshot::channel();
                let seq = self.next.fetch_add(1, Ordering::Relaxed);
                slots.waiting.insert(
                    (priority, seq),
                    Waiting {
                        account,
                        lane,
                        grant,
                    },
                );
                Some(receiver)
            }
        };
        if let Some(receiver) = receiver {
            let mut waiting = Wait {
                receiver: Some(receiver),
                helper: self.clone(),
                account,
                lane,
            };
            let receiver = waiting.receiver.as_mut().unwrap();
            receiver.await.map_err(|_| Failure::Cancelled)?;
            waiting.receiver = None;
        }
        Ok(Slot {
            helper: self.clone(),
            account,
            lane,
        })
    }

    fn release(&self, account: i64, lane: Lane) {
        let mut slots = self.slots.lock().unwrap();
        Self::give_back(&mut slots, account, lane);
        // Grant waiters, by priority then arrival, whose account has room in their lane.
        loop {
            let next = slots
                .waiting
                .iter()
                .find(|(_, w)| self.room(&slots, w.account, w.lane))
                .map(|(k, _)| *k);
            let Some(key) = next else { break };
            let waiting = slots.waiting.remove(&key).unwrap();
            if waiting.grant.is_closed() {
                continue;
            }
            Self::take(&mut slots, waiting.account, waiting.lane);
            if waiting.grant.send(()).is_err() {
                // Cancelled between the check and the send: give the slot back and go on.
                Self::give_back(&mut slots, waiting.account, waiting.lane);
            }
        }
    }

    async fn ensure_started(self: &Arc<Self>) -> Result<Handle, Failure> {
        let mut life = self.life.lock().await;
        if let Some(p) = &life.process {
            return Ok(Handle {
                stdin: p.stdin.clone(),
                pending: p.pending.clone(),
            });
        }
        let now = self.clock.now();
        if let Some(until) = life.paused_until {
            if now < until {
                return Err(Failure::Unavailable("helper restarting too often".into()));
            }
            life.paused_until = None;
        }
        life.generation += 1;
        let generation = life.generation;
        let process = self.spawn(generation).await?;
        life.starts += 1;
        let handle = Handle {
            stdin: process.stdin.clone(),
            pending: process.pending.clone(),
        };
        life.process = Some(process);
        Ok(handle)
    }

    async fn spawn(self: &Arc<Self>, generation: u64) -> Result<Process, Failure> {
        let temp = self
            .config
            .temp_root
            .join(format!("helper-{}-{generation}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp)
            .map_err(|_| Failure::Unavailable("cannot create the helper folder".into()))?;
        let mut command = Command::new(&self.config.python);
        command
            .arg(&self.config.script)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TMPDIR", &temp)
            .env("HOME", &temp)
            .env("PYTHONUNBUFFERED", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            // One thread per operation that may run: both lanes.
            .env(
                "REQUIEM_HELPER_WORKERS",
                (self.config.workers + self.config.downloads).to_string(),
            )
            .envs(self.config.env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            // Its own process group: stopping it also stops what it started (ffmpeg).
            .process_group(0)
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| {
            let _ = std::fs::remove_dir_all(&temp);
            Failure::Unavailable("cannot start the helper".into())
        })?;
        let pid = child.id().unwrap_or(0);
        let stdin = child.stdin.take().expect("piped stdin");
        let mut lines = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
        let hello = tokio::time::timeout(self.config.start_timeout, lines.next_line()).await;
        let ok = matches!(&hello, Ok(Ok(Some(line)))
            if serde_json::from_str::<Value>(line).ok()
                .and_then(|v| v["hello"]["protocol"].as_u64()) == Some(PROTOCOL));
        if !ok {
            kill_group(pid);
            let _ = child.wait().await;
            let _ = std::fs::remove_dir_all(&temp);
            return Err(Failure::Unavailable(
                "the helper did not answer protocol 1".into(),
            ));
        }
        let pending: Pending = Arc::default();
        let reader_pending = pending.clone();
        let helper = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let Some(id) = message["id"].as_u64() else {
                    continue;
                };
                let mut pending = reader_pending.lock().unwrap();
                if let Some(progress) = message.get("progress") {
                    if let Some(tx) = pending.get(&id) {
                        let _ = tx.send(Message::Progress(progress.clone()));
                    }
                    continue;
                }
                let result = match (message.get("result"), message.get("error")) {
                    (Some(result), _) => Ok(result.clone()),
                    (None, Some(e)) if e["kind"] == "cancelled" => Err(Failure::Cancelled),
                    (None, Some(e)) => Err(Failure::Remote {
                        kind: e["kind"].as_str().unwrap_or("failed").into(),
                        message: e["message"].as_str().unwrap_or("").into(),
                        retryable: e["retryable"].as_bool().unwrap_or(false),
                        said: e["said"].as_str().map(str::to_owned),
                    }),
                    _ => continue,
                };
                if let Some(tx) = pending.remove(&id) {
                    let _ = tx.send(Message::Done(result));
                }
            }
            // End of output: the process ended. Every pending call fails as crashed.
            reader_pending.lock().unwrap().clear();
            if let Some(helper) = helper.upgrade() {
                helper.ended(generation).await;
            }
        });
        Ok(Process {
            generation,
            child,
            pid,
            stdin: Arc::new(tokio::sync::Mutex::new(stdin)),
            pending,
            temp,
        })
    }

    /// The process of `generation` closed its output without being asked to stop.
    async fn ended(&self, generation: u64) {
        let mut life = self.life.lock().await;
        if life.process.as_ref().map(|p| p.generation) != Some(generation) {
            return; // Already stopped on purpose.
        }
        let process = life.process.take().unwrap();
        let now = self.clock.now();
        life.crashes.push_back(now);
        while life
            .crashes
            .front()
            .is_some_and(|t| now.duration_since(*t) > CRASH_WINDOW)
        {
            life.crashes.pop_front();
        }
        if life.crashes.len() >= CRASH_LIMIT {
            life.paused_until = Some(now + CRASH_PAUSE);
            life.crashes.clear();
        }
        reap(process, Duration::ZERO).await;
    }

    /// Stops the helper if its mode says it should now. Called by the server every second and
    /// after each operation.
    pub(crate) async fn check_idle(&self) {
        if self.config.mode == Mode::Persistent {
            return;
        }
        let mut life = self.life.lock().await;
        if life.process.is_none() {
            return;
        }
        {
            let slots = self.slots.lock().unwrap();
            if slots.active > 0 || !slots.waiting.is_empty() {
                return;
            }
            if self.config.mode == Mode::Idle {
                let since = slots.last_active.map_or(Duration::MAX, |t| {
                    self.clock.now().saturating_duration_since(t)
                });
                if since < self.config.idle {
                    return;
                }
            }
        }
        let process = life.process.take().unwrap();
        let _ = process
            .stdin
            .lock()
            .await
            .write_all(b"{\"shutdown\":true}\n")
            .await;
        reap(process, self.config.stop_grace).await;
    }

    /// Stops the helper whatever runs (server shutdown).
    pub(crate) async fn stop(&self) {
        let mut life = self.life.lock().await;
        if let Some(process) = life.process.take() {
            let _ = process
                .stdin
                .lock()
                .await
                .write_all(b"{\"shutdown\":true}\n")
                .await;
            reap(process, self.config.stop_grace).await;
        }
    }

    /// Persistent mode: start at once and after a crash.
    pub(crate) async fn keep_running(self: &Arc<Self>) {
        if self.config.mode == Mode::Persistent {
            let _ = self.ensure_started().await;
        }
    }
}

/// Waits up to `grace` for the process to exit, then kills its group and removes its folder.
async fn reap(mut process: Process, grace: Duration) {
    let exited = tokio::time::timeout(grace, process.child.wait()).await;
    // The group goes in any case: a child the helper started may outlive it.
    kill_group(process.pid);
    if !matches!(exited, Ok(Ok(_))) {
        let _ = process.child.wait().await;
    }
    process.pending.lock().unwrap().clear();
    let _ = tokio::fs::remove_dir_all(&process.temp).await;
}

fn kill_group(pid: u32) {
    if let Some(pid) = Pid::from_raw(pid as i32) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
}

/// A queue slot, given back on drop.
struct Slot {
    helper: Arc<Helper>,
    account: i64,
    lane: Lane,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.helper.release(self.account, self.lane);
    }
}

/// A place in the queue. If the caller goes away just after its slot was granted, the slot is
/// given back here.
struct Wait {
    receiver: Option<oneshot::Receiver<()>>,
    helper: Arc<Helper>,
    account: i64,
    lane: Lane,
}

impl Drop for Wait {
    fn drop(&mut self) {
        if let Some(mut receiver) = self.receiver.take()
            && receiver.try_recv().is_ok()
        {
            self.helper.release(self.account, self.lane);
        }
    }
}

/// Counts an operation as active until it ends, then dates the end for the idle time.
struct Active {
    helper: Arc<Helper>,
}

impl Active {
    fn new(helper: &Arc<Helper>) -> Self {
        helper.slots.lock().unwrap().active += 1;
        Self {
            helper: helper.clone(),
        }
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        let mut slots = self.helper.slots.lock().unwrap();
        slots.active -= 1;
        slots.last_active = Some(self.helper.clock.now());
        if slots.active == 0 && self.helper.config.mode == Mode::OnDemand {
            drop(slots);
            let helper = self.helper.clone();
            tokio::spawn(async move { helper.check_idle().await });
        }
    }
}

/// An operation sent to the helper; if dropped before its answer, the helper is told to cancel.
struct InFlight {
    id: u64,
    handle: Handle,
    done: bool,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.handle.pending.lock().unwrap().remove(&self.id);
        let stdin = self.handle.stdin.clone();
        let line = format!("{{\"cancel\":{}}}\n", self.id);
        tokio::spawn(async move {
            let _ = stdin.lock().await.write_all(line.as_bytes()).await;
        });
    }
}

#[cfg(test)]
pub(crate) mod tests;
