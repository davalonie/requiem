//! Work that waits for room (#49): imports whose choice was saved while another one of the same
//! person ran, or while the server ran as many as it may, and batches with a playlist to start.
//!
//! - First come, first served, except those whose person still has an import running: they do not
//!   hold back the others.
//! - The choices are in the database before anything waits here. This list only says who goes next,
//!   and holds the session that asked. After a restart it is empty: those imports read as
//!   interrupted, with their choices, and «Continuar» needs a session.
//! - One task starts what waits, and lives only while something does.
use super::*;
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Import(i64),
    Batch(i64),
}
struct Entry {
    what: What,
    p: session::Principal,
    grant: Credential,
}
#[derive(Default)]
struct Queue {
    entries: VecDeque<Entry>,
    /// The task that starts them runs.
    served: bool,
}
#[derive(Default)]
pub(crate) struct Waiting {
    queue: std::sync::Mutex<Queue>,
    room: tokio::sync::Notify,
}

impl Waiting {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// An import left its place.
    pub(super) fn freed(&self) {
        self.room.notify_one();
    }
    pub(super) fn any(&self) -> bool {
        !self.lock().entries.is_empty()
    }
    pub(super) fn withdraw(&self, job: i64) {
        self.lock().entries.retain(|e| e.what != What::Import(job));
    }
}

/// The import starts when there is room. Asked again, it keeps its turn with the newer session.
pub(super) fn import(s: &App, p: &session::Principal, grant: &Credential, job: i64) {
    enqueue(s, p, grant, What::Import(job));
}
/// The batch starts its next playlist when there is room.
pub(super) fn batch(s: &App, p: &session::Principal, grant: &Credential, batch: i64) {
    enqueue(s, p, grant, What::Batch(batch));
}

fn enqueue(s: &App, p: &session::Principal, grant: &Credential, what: What) {
    let waiting = &s.library.imports.waiting;
    // Its turn came while the choice was being saved: the worker reads the choices when it starts.
    if matches!(what, What::Import(job) if s.library.imports.get(job).is_some()) {
        return;
    }
    let entry = Entry {
        what,
        p: p.clone(),
        grant: grant.clone(),
    };
    let first = {
        let mut queue = waiting.lock();
        match queue.entries.iter_mut().find(|e| e.what == what) {
            Some(old) => *old = entry,
            None => queue.entries.push_back(entry),
        }
        !std::mem::replace(&mut queue.served, true)
    };
    if first {
        tokio::spawn(serve(s.clone()));
    } else {
        waiting.room.notify_one();
    }
}

async fn serve(s: App) {
    let waiting = &s.library.imports.waiting;
    loop {
        while let Some((entry, run)) = next(&s.library.imports) {
            match (entry.what, run) {
                (What::Import(job), Some(run)) => start(&s, entry, job, run).await,
                (What::Batch(batch), _) => {
                    super::batch::advance(&s, &entry.p, &entry.grant, batch, true).await;
                }
                (What::Import(_), None) => {}
            }
        }
        {
            let mut queue = waiting.lock();
            if queue.entries.is_empty() {
                queue.served = false;
                return;
            }
        }
        waiting.room.notified().await;
    }
}

/// The first that has room, out of the list; an import comes with its place already taken.
fn next(imports: &Imports) -> Option<(Entry, Option<Arc<Run>>)> {
    let mut queue = imports.waiting.lock();
    for i in 0..queue.entries.len() {
        let entry = &queue.entries[i];
        let run = match entry.what {
            What::Import(job) => match imports.reserve(entry.p.id, job) {
                Ok(run) => Some(run),
                Err(_) => continue,
            },
            What::Batch(_) if imports.full(entry.p.id, 0).is_some() => continue,
            What::Batch(_) => None,
        };
        return queue.entries.remove(i).map(|entry| (entry, run));
    }
    None
}

/// Its turn: running, unless it was paused or deleted meanwhile. The worker checks the session and
/// the library again, and pauses it with its choices if they no longer stand.
async fn start(s: &App, entry: Entry, id: i64, run: Arc<Run>) {
    let _choosing = s.library.imports.choosing.lock().await;
    let job = started(s, id).await;
    match job {
        Ok(Some(job)) => run::spawn(s.clone(), entry.p, entry.grant, job, run, true),
        Ok(None) => s.library.imports.release(id),
        Err(_) => {
            eprintln!("import {id}: its turn could not be saved");
            s.library.imports.release(id);
        }
    }
}

async fn started(s: &App, id: i64) -> Result<Option<Job>> {
    Ok(s.store
        .facts
        .write(move |c| {
            let Some(job) = load_job(c, id)?.filter(|j| j.state == "queued") else {
                return Ok(None);
            };
            let mut header = Header::from(&job);
            header.state = "running".into();
            header.error = None;
            let mut save = Save {
                header: Some(header),
                bump: true,
                ..Save::default()
            };
            save_in(c, id, &mut save)?;
            load_job(c, id)
        })?
        .await?)
}
