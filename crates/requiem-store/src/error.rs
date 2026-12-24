use std::fmt;
use std::path::PathBuf;

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum StoreError {
    /// The file was written by a newer Requiem. Nothing was changed.
    FutureVersion {
        file: PathBuf,
        found: u32,
        supported: u32,
    },
    /// Not a Requiem file of this kind. Nothing was changed.
    ForeignFile {
        file: PathBuf,
        reason: String,
    },
    /// An applied migration differs from the one this binary carries. Nothing was changed.
    ChecksumMismatch {
        file: PathBuf,
        version: u32,
    },
    /// A migration left rows that break a foreign key; it was rolled back.
    ForeignKeys {
        file: PathBuf,
        version: u32,
        violations: i64,
    },
    /// The queue is full: answer 503 with `Retry-After` instead of waiting.
    Busy,
    /// The store is closed or its worker stopped.
    Closed,
    /// The operation panicked; its transaction was rolled back and the worker kept running.
    Panicked,
    /// The operation returned with a transaction still open; it was rolled back.
    UnfinishedTransaction,
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl StoreError {
    /// True when the caller should retry later: a full queue or a database lock past the timeout.
    pub fn is_busy(&self) -> bool {
        match self {
            Self::Busy => true,
            Self::Sqlite(rusqlite::Error::SqliteFailure(e, _)) => matches!(
                e.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ),
            _ => false,
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FutureVersion {
                file,
                found,
                supported,
            } => write!(
                f,
                "{}: schema version {found} is newer than this binary ({supported}); nothing was changed",
                file.display()
            ),
            Self::ForeignFile { file, reason } => {
                write!(
                    f,
                    "{}: not a Requiem file of this kind ({reason}); nothing was changed",
                    file.display()
                )
            }
            Self::ChecksumMismatch { file, version } => write!(
                f,
                "{}: applied migration {version} differs from this binary's; nothing was changed",
                file.display()
            ),
            Self::ForeignKeys {
                file,
                version,
                violations,
            } => write!(
                f,
                "{}: migration {version} left {violations} foreign key violations and was rolled back",
                file.display()
            ),
            Self::Busy => f.write_str("storage busy: retry later"),
            Self::Closed => f.write_str("storage closed"),
            Self::Panicked => f.write_str("storage operation panicked and was rolled back"),
            Self::UnfinishedTransaction => {
                f.write_str("storage operation left a transaction open; it was rolled back")
            }
            Self::Sqlite(e) => write!(f, "sqlite: {e}"),
            Self::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
