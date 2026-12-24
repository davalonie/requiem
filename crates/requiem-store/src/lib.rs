//! SQLite storage of Requiem 1.0 (#76). Design: `docs/multiplatform/storage.md`.
//!
//! - [`schema`]: the two files, `requiem.db` and `cache.db`, and their versioned migrations.
//! - [`migrate`]: the read-only check before any write, and the migration runner.
//! - [`Store`]: one writer behind a bounded queue and a fixed pool of read-only readers. Nothing here
//!   grows without bound: a full queue answers [`StoreError::Busy`] at once.
//! - [`maintenance`]: the policy of every table that grows by itself.
//!
//! The conversion of 0.X data is not here: it is #90.

mod error;
pub mod maintenance;
pub mod migrate;
pub mod schema;
mod store;

pub use error::{Result, StoreError};
pub use store::{Config, Database, Pending, Store};

/// Milliseconds since the Unix epoch: every `*_at_ms` column.
pub fn now_ms() -> i64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}

/// Jobs left `running` by a stopped server become errors, as 0.X does on start. A single download
/// waits for its turn in memory, so a queued one is interrupted too; other queued jobs stay queued
/// and resume. A playlist import is paused instead, in phase `interrupted`, with its revision
/// unchanged: 0.X offers to resume it, and the person's choices stay valid. Returns how many were
/// interrupted.
pub fn recover_interrupted_jobs(conn: &rusqlite::Connection, now_ms: i64) -> Result<usize> {
    let imports = conn.execute(
        "UPDATE imports SET phase = 'interrupted' WHERE job_id IN \
         (SELECT id FROM jobs WHERE state IN ('running', 'queued') AND kind = 'playlist_import')",
        [],
    )?;
    // updated_at_ms stays: 0.X lists imports by their last saved change, and loading one is not.
    conn.execute(
        "UPDATE jobs SET state = 'paused' \
         WHERE state IN ('running', 'queued') AND kind = 'playlist_import'",
        [],
    )?;
    // A running batch stays running: it reads as paused (interrupted) until «Continuar», as 0.X.
    // One between two playlists has no import to tell it by, so it is paused here.
    conn.execute(
        "UPDATE import_batches SET reason = 'interrupted' WHERE job_id IN \
         (SELECT id FROM jobs WHERE state = 'running' AND kind = 'import_batch') AND NOT EXISTS \
         (SELECT 1 FROM import_batch_playlists p \
          WHERE p.job_id = import_batches.job_id AND p.state = 'running')",
        [],
    )?;
    conn.execute(
        "UPDATE jobs SET state = 'paused' WHERE state = 'running' AND kind = 'import_batch' AND id IN \
         (SELECT job_id FROM import_batches WHERE reason = 'interrupted')",
        [],
    )?;
    let interrupted = "(state = 'running' AND kind NOT IN ('playlist_import', 'import_batch')) \
                       OR (state = 'queued' AND kind = 'download')";
    conn.execute(
        &format!(
            "UPDATE downloads SET stage = NULL, completed_at_ms = ?1 \
             WHERE job_id IN (SELECT id FROM jobs WHERE {interrupted})"
        ),
        [now_ms],
    )?;
    let others = conn.execute(
        &format!(
            "UPDATE jobs SET state = 'error', error = 'interrupted by restart', finished_at_ms = ?1, \
             updated_at_ms = ?1, revision = revision + 1 WHERE {interrupted}"
        ),
        [now_ms],
    )?;
    Ok(imports + others)
}
