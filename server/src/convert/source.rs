//! The 0.X side: a copy of its two databases, checked before anything is read from it.
use super::{Result, Stop, refuse};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

/// The files 0.X writes, its interrupted journals included.
const DATABASES: [&str; 2] = ["requiem.db", "music.db"];
const SUFFIXES: [&str; 3] = ["", "-wal", "-journal"];

/// The last version of each 0.X schema (`db.py` and `homelab/store.py`).
const VERSIONS: [(&str, i64); 2] = [("requiem.db", 1), ("music.db", 6)];

/// The tables read, with the columns they need.
const READ: [(&str, &str, &str); 14] = [
    (
        "requiem.db",
        "sessions",
        "user_id,username,library_id,library_path,expires_at",
    ),
    (
        "requiem.db",
        "oidc_links",
        "issuer,subject,user_id,credential",
    ),
    ("requiem.db", "oidc_tickets", "key"),
    (
        "requiem.db",
        "downloads",
        "id,video_id,artist,title,album,source,status,error,file_path,file_size_bytes,started_at,completed_at,username",
    ),
    (
        "requiem.db",
        "playlist_imports",
        "id,owner,payload,updated_at",
    ),
    (
        "requiem.db",
        "manual_inbox",
        "id,owner,origin_import_id,origin_index,payload,revision,updated_at",
    ),
    (
        "requiem.db",
        "import_batches",
        "id,owner,payload,updated_at",
    ),
    (
        "requiem.db",
        "music_preferences",
        "owner,key,payload,updated_at",
    ),
    (
        "music.db",
        "play_events",
        "owner,id,payload,created,canonical",
    ),
    (
        "music.db",
        "playlists",
        "id,owner,name,revision,items,updated",
    ),
    ("music.db", "playlist_covers", "kind,id,owner,token,image"),
    (
        "music.db",
        "accounts",
        "username,user_id,role,state,library_id,created",
    ),
    ("music.db", "setup_claim", "username"),
    ("music.db", "publication_intents", "library,source,path"),
];
/// Tables that are not converted: caches 1.0 fills again and what only Aurral used.
const LEFT: [&str; 15] = [
    "sessions",
    "oidc_tickets",
    "setup_claim",
    "credentials",
    "integration_accounts",
    "aurral_unlinked",
    "matches",
    "recommendations",
    "artist_identities",
    "discovery_identity",
    "discovery_personal",
    "discovery_weekly",
    "release_cache",
    "release_calendar",
    "release_resolved",
];
/// Read only for whether the weekly list was active; its songs are chosen again.
const GENERATED: &str = "generated_playlists";

pub(super) type Fingerprint = Vec<Option<(u64, SystemTime)>>;

pub(super) fn fingerprint(from: &Path) -> io::Result<Fingerprint> {
    let mut all = Vec::new();
    for name in DATABASES {
        for suffix in SUFFIXES {
            all.push(match fs::metadata(from.join(format!("{name}{suffix}"))) {
                // An empty journal is the same as none.
                Ok(m) if m.len() == 0 && !suffix.is_empty() => None,
                Ok(m) => Some((m.len(), m.modified()?)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            });
        }
    }
    Ok(all)
}

/// Room for the copy, the new database and as much again to work with.
pub(super) fn enough_space(from: &Path, staging: &Path, free: Option<u64>) -> Result<()> {
    let size: u64 = fingerprint(from)?.iter().flatten().map(|(n, _)| n).sum();
    let needed = 3 * size + (32 << 20);
    #[cfg(unix)]
    let free = match free {
        Some(free) => free,
        None => {
            let v = rustix::fs::statvfs(staging).map_err(io::Error::from)?;
            v.f_bavail * v.f_frsize
        }
    };
    #[cfg(not(unix))]
    let (free, _) = (free.unwrap_or(u64::MAX), staging);
    if free < needed {
        return refuse(format!(
            "it needs {} MB free and there are {} MB",
            needed >> 20,
            free >> 20
        ));
    }
    Ok(())
}

/// Copies both databases with their journals. A copy during which 0.X wrote is taken again.
pub(super) fn copy(from: &Path, kept: &Path) -> Result<Fingerprint> {
    for name in DATABASES {
        if !from.join(name).try_exists()? {
            return refuse(format!(
                "{} has no {name}: is it a 0.X data folder?",
                from.display()
            ));
        }
    }
    for _ in 0..3 {
        let before = fingerprint(from)?;
        if kept.try_exists()? {
            fs::remove_dir_all(kept)?;
        }
        fs::create_dir(kept)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(kept, fs::Permissions::from_mode(0o700))?;
        }
        for name in DATABASES {
            for suffix in SUFFIXES {
                let file = format!("{name}{suffix}");
                match fs::copy(from.join(&file), kept.join(&file)) {
                    Ok(_) => fs::File::open(kept.join(&file))?.sync_all()?,
                    Err(e) if e.kind() == io::ErrorKind::NotFound && !suffix.is_empty() => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if fingerprint(from)? == before {
            return Ok(before);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    refuse("0.X is writing to its data: stop it first")
}

pub(super) struct Source {
    pub(super) requiem: Connection,
    pub(super) music: Connection,
    /// Rows of the tables left out, by name.
    pub(super) left: BTreeMap<String, i64>,
    pub(super) generated: bool,
}

impl Source {
    pub(super) fn open(kept: &Path, leave: &BTreeSet<String>) -> Result<Self> {
        let mut open = Vec::new();
        let mut left = BTreeMap::new();
        let mut generated = false;
        for (name, expected) in VERSIONS {
            let path = kept.join(name);
            {
                // Finishes or undoes what an interrupted 0.X left in its journal, in the copy.
                let c = Connection::open(&path)?;
                c.execute_batch("PRAGMA journal_mode=DELETE;")
                    .map_err(|e| Stop::Refused(format!("{name}: {e}")))?;
            }
            let c = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let app: i64 = c.pragma_query_value(None, "application_id", |r| r.get(0))?;
            let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if app != 0 {
                return refuse(format!("{name} is not a 0.X database"));
            }
            if version > expected {
                return refuse(format!(
                    "{name} has version {version} and this program knows up to {expected}: use a newer one"
                ));
            }
            if version < expected {
                return refuse(format!(
                    "{name} has version {version} instead of {expected}: start the last 0.X once, so it updates it"
                ));
            }
            let health: String = c.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
            if health != "ok" {
                return refuse(format!("{name} is damaged: {health}"));
            }
            for (file, table, columns) in READ {
                if file == name
                    && c.prepare(&format!("SELECT {columns} FROM {table}"))
                        .is_err()
                {
                    return refuse(format!("{name}: {table} is not as 0.X writes it"));
                }
            }
            let tables: Vec<String> = c
                .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for table in tables {
                let read = READ.iter().any(|(file, t, _)| *file == name && *t == table);
                let known = LEFT.contains(&table.as_str());
                generated |= table == GENERATED;
                if !read && !known && table != GENERATED && !leave.contains(&table) {
                    return refuse(format!(
                        "{name} has a table this program does not know, {table}: --leave {table} goes on without it"
                    ));
                }
                if known || !read {
                    let quoted = table.replace('"', "\"\"");
                    let n: i64 =
                        c.query_row(&format!("SELECT count(*) FROM \"{quoted}\""), [], |r| {
                            r.get(0)
                        })?;
                    if n > 0 {
                        left.insert(table, n);
                    }
                }
            }
            open.push(c);
        }
        let music = open.pop().expect("two databases");
        let requiem = open.pop().expect("two databases");
        Ok(Self {
            requiem,
            music,
            left,
            generated,
        })
    }
}

/// 16 bytes for an identifier that is not a UUID: the same one each time.
pub(super) fn public_id(text: &str) -> [u8; 16] {
    match crate::catalog::normalize_uuid(text) {
        Some(uuid) => crate::listening::uuid_bytes(&uuid),
        None => Sha256::digest(text.as_bytes())[..16]
            .try_into()
            .unwrap_or_default(),
    }
}
