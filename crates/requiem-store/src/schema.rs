//! The two database files and their migrations. The SQL lives in `migrations/`, so the lab
//! measurements (`tools/lab/storage_bench.py`) load exactly what the server applies.

/// One migration step. Its SHA-256 is recorded when applied and checked on every start.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// A kind of database file.
#[derive(Debug, Clone, Copy)]
pub struct Schema {
    /// Human name in errors and logs.
    pub name: &'static str,
    /// `PRAGMA application_id`: tells a Requiem file of this kind from any other SQLite file.
    pub application_id: i32,
    /// Freed pages are returned to the file system by maintenance (`auto_vacuum = INCREMENTAL`), so
    /// a size budget is a real file size. Set before the first table exists.
    pub incremental_vacuum: bool,
    pub steps: &'static [Step],
}

impl Schema {
    /// The version this binary brings the file to.
    pub fn latest(&self) -> u32 {
        self.steps.last().map_or(0, |s| s.version)
    }
}

/// Fills `song_videos` from the downloads and imports of an installation: part of version 12, and of
/// the conversion from 0.X once its rows are in.
pub const SONG_VIDEOS_FROM_HISTORY: &str =
    include_str!("../migrations/requiem/0012_song_videos_from_history.sql");

/// `requiem.db`: the facts of an installation. Backed up.
pub const REQUIEM: Schema = Schema {
    name: "requiem.db",
    application_id: 0x5251_4442, // "RQDB"
    incremental_vacuum: false,
    steps: &[
        Step {
            version: 1,
            name: "initial",
            sql: include_str!("../migrations/requiem/0001_initial.sql"),
        },
        Step {
            version: 2,
            name: "retention",
            sql: include_str!("../migrations/requiem/0002_retention.sql"),
        },
        Step {
            version: 3,
            name: "personal_reports",
            sql: include_str!("../migrations/requiem/0003_personal_reports.sql"),
        },
        Step {
            version: 4,
            name: "listen_resolution",
            sql: include_str!("../migrations/requiem/0004_listen_resolution.sql"),
        },
        Step {
            version: 5,
            name: "recent_cover",
            sql: include_str!("../migrations/requiem/0005_recent_cover.sql"),
        },
        Step {
            version: 6,
            name: "download_jobs",
            sql: include_str!("../migrations/requiem/0006_download_jobs.sql"),
        },
        Step {
            version: 7,
            name: "import_positions",
            sql: include_str!("../migrations/requiem/0007_import_positions.sql"),
        },
        Step {
            version: 8,
            name: "import_batches",
            sql: include_str!("../migrations/requiem/0008_import_batches.sql"),
        },
        Step {
            version: 9,
            name: "inbox_uploads",
            sql: include_str!("../migrations/requiem/0009_inbox_uploads.sql"),
        },
        Step {
            version: 10,
            name: "home_lists",
            sql: include_str!("../migrations/requiem/0010_home_lists.sql"),
        },
        Step {
            version: 11,
            name: "release_calendar",
            sql: include_str!("../migrations/requiem/0011_release_calendar.sql"),
        },
        Step {
            version: 12,
            name: "song_videos",
            sql: concat!(
                include_str!("../migrations/requiem/0012_song_videos.sql"),
                include_str!("../migrations/requiem/0012_song_videos_from_history.sql")
            ),
        },
        Step {
            version: 13,
            name: "chosen_artist_photos",
            sql: include_str!("../migrations/requiem/0013_chosen_artist_photos.sql"),
        },
        Step {
            version: 14,
            name: "shared_playlists",
            sql: include_str!("../migrations/requiem/0014_shared_playlists.sql"),
        },
        Step {
            version: 15,
            name: "recoveries",
            sql: include_str!("../migrations/requiem/0015_recoveries.sql"),
        },
    ],
};

/// `cache.db`: public provider data, shared by every account. Never backed up; deleting it only
/// costs requests.
pub const CACHE: Schema = Schema {
    name: "cache.db",
    application_id: 0x5251_4348, // "RQCH"
    incremental_vacuum: true,
    steps: &[
        Step {
            version: 1,
            name: "initial",
            sql: include_str!("../migrations/cache/0001_initial.sql"),
        },
        Step {
            version: 2,
            name: "release_calendar",
            sql: include_str!("../migrations/cache/0002_release_calendar.sql"),
        },
        Step {
            version: 3,
            name: "artist_photos",
            sql: include_str!("../migrations/cache/0003_artist_photos.sql"),
        },
        Step {
            version: 4,
            name: "photo_sources",
            sql: include_str!("../migrations/cache/0004_photo_sources.sql"),
        },
        Step {
            version: 5,
            name: "photos_again",
            sql: include_str!("../migrations/cache/0005_photos_again.sql"),
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_numbered_from_one_without_gaps() {
        for schema in [REQUIEM, CACHE] {
            for (i, step) in schema.steps.iter().enumerate() {
                assert_eq!(step.version as usize, i + 1, "{}", schema.name);
            }
        }
        assert_ne!(REQUIEM.application_id, CACHE.application_id);
    }
}
