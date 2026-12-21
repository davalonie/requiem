//! Versions and migrations. Every file is checked read-only before anything writes to it; start-up
//! stops, untouched, on a newer version, a file that is not Requiem's or a changed migration.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use sha2::{Digest, Sha256};

use crate::schema::Schema;
use crate::{Result, StoreError, now_ms};

fn foreign(file: &Path, reason: impl Into<String>) -> StoreError {
    StoreError::ForeignFile {
        file: file.to_path_buf(),
        reason: reason.into(),
    }
}

fn checksum(sql: &str) -> Vec<u8> {
    Sha256::digest(sql.as_bytes()).to_vec()
}

/// Checks a connection against a schema and returns the applied version (0 for an empty file).
pub fn check(conn: &Connection, schema: &Schema, file: &Path) -> Result<u32> {
    let not_db = |e: rusqlite::Error| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase => {
            foreign(file, "not an SQLite database")
        }
        e => StoreError::Sqlite(e),
    };
    let app: i32 = conn
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(not_db)?;
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(not_db)?;
    let objects: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
        .map_err(not_db)?;
    if app == 0 && version == 0 && objects == 0 {
        return Ok(0);
    }
    if app != schema.application_id {
        return Err(foreign(
            file,
            format!(
                "application_id {app:#x}, expected {:#x}",
                schema.application_id
            ),
        ));
    }
    if version > schema.latest() {
        return Err(StoreError::FutureVersion {
            file: file.to_path_buf(),
            found: version,
            supported: schema.latest(),
        });
    }
    let has_log: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_schema WHERE type = 'table' AND name = 'schema_migrations'",
        [],
        |r| r.get(0),
    )?;
    if !has_log {
        return Err(foreign(file, "no schema_migrations table"));
    }
    let mut stmt =
        conn.prepare("SELECT version, sha256 FROM schema_migrations ORDER BY version")?;
    let applied: Vec<(u32, Vec<u8>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let expected: Vec<(u32, Vec<u8>)> = schema
        .steps
        .iter()
        .filter(|s| s.version <= version)
        .map(|s| (s.version, checksum(s.sql)))
        .collect();
    if applied.len() != expected.len() {
        return Err(foreign(
            file,
            format!(
                "{} migrations recorded for version {version}",
                applied.len()
            ),
        ));
    }
    for ((got_v, got_sha), (want_v, want_sha)) in applied.iter().zip(&expected) {
        if got_v != want_v || got_sha != want_sha {
            return Err(StoreError::ChecksumMismatch {
                file: file.to_path_buf(),
                version: *want_v,
            });
        }
    }
    Ok(version)
}

/// The read-only check before opening for writing. A missing file is version 0.
pub fn inspect(path: &Path, schema: &Schema) -> Result<u32> {
    if !path.try_exists()? {
        return Ok(0);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    check(&conn, schema, path)
}

/// Applies the pending steps on an open read-write connection, each in its own `BEGIN IMMEDIATE`
/// transaction, re-checked inside it in case another process migrated meanwhile. Returns the
/// versions applied. Opening an up-to-date file changes nothing.
pub fn migrate(conn: &mut Connection, schema: &Schema, file: &Path) -> Result<Vec<u32>> {
    let mut applied = Vec::new();
    if check(conn, schema, file)? == 0 && schema.incremental_vacuum {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    for step in schema.steps {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if check(&tx, schema, file)? >= step.version {
            continue;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, \
             sha256 BLOB NOT NULL, applied_at_ms INTEGER NOT NULL) STRICT;",
        )?;
        tx.execute_batch(step.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![step.version, step.name, checksum(step.sql), now_ms()],
        )?;
        tx.pragma_update(None, "application_id", schema.application_id)?;
        tx.pragma_update(None, "user_version", step.version)?;
        let violations: i64 =
            tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })?;
        if violations > 0 {
            return Err(StoreError::ForeignKeys {
                file: file.to_path_buf(),
                version: step.version,
                violations,
            });
        }
        tx.commit()?;
        applied.push(step.version);
    }
    Ok(applied)
}

/// What blocks activating a converted generation (#90): open migration issues and broken keys.
pub fn activation_blockers(conn: &Connection) -> Result<(i64, i64)> {
    let issues = conn.query_row(
        "SELECT count(*) FROM migration_issues WHERE resolved_at_ms IS NULL",
        [],
        |r| r.get(0),
    )?;
    let keys = conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
        r.get(0)
    })?;
    Ok((issues, keys))
}
