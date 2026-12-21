//! A fixed number of SQLite connections. Each is owned by a blocking thread for its lifetime.
//! Admission never blocks the caller. Dropping the last handle drains accepted writes.
use crate::{
    Result, StoreError, migrate,
    schema::{CACHE, REQUIEM, Schema},
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex,
        mpsc::{self, TrySendError},
    },
    task::{Context, Poll},
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub struct Config {
    pub queue_capacity: usize,
    pub readers: usize,
    pub page_cache_kib: u32,
    pub heap_bytes: u64,
    pub busy_timeout: Duration,
    pub cache_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            queue_capacity: 256,
            readers: 4,
            page_cache_kib: 8192,
            heap_bytes: 96 << 20,
            busy_timeout: Duration::from_secs(5),
            cache_bytes: 256_000_000,
        }
    }
}

pub struct Pending<T>(oneshot::Receiver<Result<T>>);

impl<T> Future for Pending<T> {
    type Output = Result<T>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0)
            .poll(cx)
            .map(|result| result.unwrap_or(Err(StoreError::Closed)))
    }
}

type Task = Box<dyn FnOnce(&mut Connection) -> bool + Send>;
struct Pool {
    sender: Option<mpsc::SyncSender<Task>>,
    workers: Vec<JoinHandle<()>>,
}

impl Pool {
    fn new(name: &str, connections: Vec<Connection>, capacity: usize) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Task>(capacity);
        let receiver = Arc::new(Mutex::new(receiver));
        let mut pool = Self {
            sender: Some(sender),
            workers: vec![],
        };
        for mut conn in connections {
            let rx = receiver.clone();
            pool.workers
                .push(thread::Builder::new().name(name.into()).spawn(move || {
                    loop {
                        // Release the queue lock before doing I/O so reads can run concurrently.
                        let task = rx.lock().expect("queue poisoned").recv();
                        let Ok(task) = task else { break };
                        if !task(&mut conn) {
                            break;
                        }
                    }
                })?);
        }
        Ok(pool)
    }

    fn submit<T: Send + 'static>(
        &self,
        skip_cancelled: bool,
        op: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<Pending<T>> {
        let (tx, rx) = oneshot::channel();
        let task = move |conn: &mut Connection| {
            if skip_cancelled && tx.is_closed() {
                return true;
            }
            let mut result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| op(conn)))
                .unwrap_or(Err(StoreError::Panicked));
            if !conn.is_autocommit() {
                if let Err(e) = conn.execute_batch("ROLLBACK") {
                    let _ = tx.send(Err(e.into()));
                    return false; // never reuse a connection in an unknown state
                }
                if result.is_ok() {
                    result = Err(StoreError::UnfinishedTransaction);
                }
            }
            let _ = tx.send(result);
            true
        };
        self.sender
            .as_ref()
            .ok_or(StoreError::Closed)?
            .try_send(Box::new(task))
            .map_err(|e| match e {
                TrySendError::Full(_) => StoreError::Busy,
                TrySendError::Disconnected(_) => StoreError::Closed,
            })?;
        Ok(Pending(rx))
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.sender.take();
        for worker in self.workers.drain(..) {
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}

pub struct Database {
    writer: Pool,
    readers: Pool,
}

fn configure(conn: &Connection, cfg: &Config) -> Result<()> {
    conn.busy_timeout(cfg.busy_timeout)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "cache_size", -i64::from(cfg.page_cache_kib))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "mmap_size", 0)?;
    Ok(())
}

impl Database {
    fn open(root: &Path, schema: &Schema, cfg: &Config) -> Result<Self> {
        let path = root.join(schema.name);
        let mut writer = Connection::open(&path)?;
        configure(&writer, cfg)?;
        // SQLite's process-wide hard limit can only be lowered by PRAGMA.
        writer.pragma_update(None, "hard_heap_limit", cfg.heap_bytes as i64)?;
        migrate::migrate(&mut writer, schema, &path)?;
        let mode: String =
            writer.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(std::io::Error::other("SQLite WAL mode unavailable").into());
        }
        let mut readers = Vec::new();
        for _ in 0..cfg.readers {
            let conn = Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure(&conn, cfg)?;
            conn.pragma_update(None, "query_only", true)?;
            readers.push(conn);
        }
        Ok(Self {
            writer: Pool::new("sqlite-write", vec![writer], cfg.queue_capacity)?,
            readers: Pool::new("sqlite-read", readers, cfg.queue_capacity)?,
        })
    }

    /// Each accepted write commits once, even if its caller disconnects. An error or panic rolls back.
    pub fn write<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<Pending<T>> {
        self.writer.submit(false, move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = op(&tx)?;
            tx.commit()?;
            Ok(result)
        })
    }

    pub fn read<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<Pending<T>> {
        self.readers.submit(true, move |conn| op(conn))
    }

    pub(crate) fn maintain<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<Pending<T>> {
        self.writer.submit(false, op)
    }
}

pub struct Store {
    pub facts: Database,
    pub cache: Database,
    pub(crate) cache_bytes: u64,
}

impl Store {
    /// Blocking startup. Inspect both files before migrating either. A 0.X installation needs #90.
    pub fn open(root: impl AsRef<Path>, cfg: Config) -> Result<Self> {
        let root = root.as_ref();
        if !(1..=64).contains(&cfg.readers)
            || !(1..=65536).contains(&cfg.queue_capacity)
            || !(1..=i32::MAX as u32).contains(&cfg.page_cache_kib)
            || !(1..=i64::MAX as u64).contains(&cfg.heap_bytes)
            || cfg.cache_bytes == 0
            || cfg.busy_timeout.as_millis() > i32::MAX as u128
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid SQLite limits",
            )
            .into());
        }
        for schema in [REQUIEM, CACHE] {
            migrate::inspect(&root.join(schema.name), &schema)?;
        }
        std::fs::create_dir_all(root)?;
        Ok(Self {
            facts: Database::open(root, &REQUIEM, &cfg)?,
            cache: Database::open(root, &CACHE, &cfg)?,
            cache_bytes: cfg.cache_bytes,
        })
    }
}
