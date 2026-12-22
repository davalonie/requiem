//! The conversion of a 0.X installation (#90). Guide: `docs/multiplatform/conversion.md`.
//!
//! - The 0.X files are copied, never opened: they stay byte for byte as they were, for going back.
//! - Everything is written under `<to>/.converting` and checked there. The last step moves
//!   `requiem.db` into place, so a data folder is either whole or not there.
//! - Any stop leaves the origin as it was; running it again starts from the beginning.
//! - A row whose owner or content is not understood is kept in `migration_issues` and nothing is
//!   activated until the administrator says what to do with it.
mod people;
mod rows;
mod source;
#[cfg(test)]
pub(crate) mod tests;
mod verify;

use requiem_store::{StoreError, migrate, now_ms, schema};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

const STAGING: &str = ".converting";
const KEPT: &str = "from-0.x";
const REPORT: &str = "conversion.json";
const KEY: &str = "credential.key";
const FACTS: &str = "requiem.db";

const USAGE: &str = "usage: requiem-convert --from DIR --to DIR [options]

  --from DIR          the 0.X data folder (requiem.db, music.db, credential.key); 0.X stopped
  --to DIR            the 1.0 data folder to create
  --check             convert and check everything, then leave nothing behind
  --key FILE          the credential key, when it is not in the 0.X folder (MUSIC_SECRET_KEY_FILE)
  --attach OWNER=WHO  give the rows of an unknown owner to a user, by Navidrome id or name
  --discard OWNER     leave out the rows of an unknown owner; they are kept in migration_issues
  --discard-invalid   leave out the rows that cannot be read; they are kept in migration_issues
  --leave TABLE       go on although this unknown table is not converted
  --forget-oidc       drop the single sign-on links when their key is lost
  --if-present        do nothing, successfully, without 0.X data or once converted

exit code: 0 done, 1 stopped, 2 wrong arguments, 3 waiting for a decision about some rows";

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub from: PathBuf,
    pub to: PathBuf,
    pub key: Option<PathBuf>,
    pub check: bool,
    pub attach: Vec<(String, String)>,
    pub discard: BTreeSet<String>,
    pub discard_invalid: bool,
    pub leave: BTreeSet<String>,
    pub forget_oidc: bool,
    pub if_present: bool,
}

impl Options {
    fn parse(args: &[String]) -> Option<Self> {
        let mut o = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let mut value = || args.next().filter(|v| !v.is_empty()).cloned();
            let pair = |text: String| {
                let (a, b) = text.split_once('=')?;
                (!a.is_empty() && !b.is_empty()).then(|| (a.to_owned(), b.to_owned()))
            };
            match arg.as_str() {
                "--from" => o.from = value()?.into(),
                "--to" => o.to = value()?.into(),
                "--key" => o.key = Some(value()?.into()),
                "--check" => o.check = true,
                "--if-present" => o.if_present = true,
                "--attach" => o.attach.push(pair(value()?)?),
                "--discard" => {
                    o.discard.insert(value()?);
                }
                "--discard-invalid" => o.discard_invalid = true,
                "--leave" => {
                    o.leave.insert(value()?);
                }
                "--forget-oidc" => o.forget_oidc = true,
                _ => return None,
            }
        }
        let named = !o.from.as_os_str().is_empty() && !o.to.as_os_str().is_empty();
        named.then_some(o)
    }
}

/// Why a conversion stopped. The origin is intact in every case.
#[derive(Debug)]
pub enum Stop {
    Refused(String),
    /// Rows waiting for a decision: owner or table, reason and how many.
    Waiting(Vec<(String, String, i64)>),
}
type Result<T> = std::result::Result<T, Stop>;

fn refuse<T>(why: impl Into<String>) -> Result<T> {
    Err(Stop::Refused(why.into()))
}
impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Refused(e.to_string())
    }
}
impl From<rusqlite::Error> for Stop {
    fn from(e: rusqlite::Error) -> Self {
        Stop::Refused(format!("database: {e}"))
    }
}
impl From<StoreError> for Stop {
    fn from(e: StoreError) -> Self {
        Stop::Refused(format!("database: {e}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Copy,
    Convert,
    Verify,
    Activate,
}
impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Convert => "convert",
            Self::Verify => "verify",
            Self::Activate => "activate",
        }
    }
}

/// What tests change: a stop when a phase ends, and a disk that fills up.
#[derive(Default)]
struct Hooks<'a> {
    after: Option<&'a dyn Fn(Phase) -> io::Result<()>>,
    max_pages: Option<u32>,
    free_bytes: Option<u64>,
}

/// How many rows became what, by collection.
#[derive(Debug, Default)]
pub struct Report {
    pub accounts: i64,
    pub converted: BTreeMap<&'static str, i64>,
    /// Kept in `migration_issues` by decision of the administrator.
    pub set_aside: i64,
    /// Rows of 0.X with no place in 1.0, by table.
    pub left: BTreeMap<String, i64>,
    pub notes: Vec<String>,
}
impl Report {
    fn json(&self) -> Value {
        json!({"accounts": self.accounts, "converted": self.converted, "setAside": self.set_aside,
               "left": self.left, "notes": self.notes})
    }
}

pub fn command(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return 0;
    }
    let Some(mut options) = Options::parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    if options.key.is_none() {
        options.key = crate::env::path("MUSIC_SECRET_KEY_FILE").map(Into::into);
    }
    if options.if_present
        && let Some(why) = nothing_to_do(&options)
    {
        println!("{why}");
        return 0;
    }
    match run(&options) {
        Ok(report) => {
            println!("accounts: {}", report.accounts);
            for (name, n) in &report.converted {
                println!("{name}: {n}");
            }
            if report.set_aside > 0 {
                println!("set aside in migration_issues: {}", report.set_aside);
            }
            for (table, n) in &report.left {
                println!("not converted, {table}: {n}");
            }
            for note in &report.notes {
                println!("note: {note}");
            }
            if options.check {
                println!("checked: every row was converted and compared; nothing was left behind");
            } else {
                println!("ready: {}", options.to.display());
            }
            0
        }
        Err(Stop::Refused(why)) => {
            eprintln!("stopped, and the 0.X data is as it was: {why}");
            1
        }
        Err(Stop::Waiting(rows)) => {
            eprintln!("these rows need a decision, and nothing was activated:");
            for (owner, reason, n) in rows {
                eprintln!("  {owner}: {n} rows, {reason}");
            }
            eprintln!("run it again with --attach, --discard or --discard-invalid; see --help");
            3
        }
    }
}

/// For `--if-present`: an installation without 0.X data, or already converted.
fn nothing_to_do(options: &Options) -> Option<&'static str> {
    let changed = |path: PathBuf| fs::metadata(path).and_then(|m| m.modified()).ok();
    let old = ["requiem.db", "music.db", "requiem.db-wal", "music.db-wal"]
        .into_iter()
        .filter_map(|name| changed(options.from.join(name)))
        .max();
    if options.to.join(FACTS).exists() {
        let converted = changed(options.to.join(REPORT));
        return Some(match (old, converted) {
            (Some(old), Some(converted)) if old > converted => {
                "already converted. 0.X was used afterwards, and what was done there is not here: \
                 to convert it again, use an empty 1.0 folder"
            }
            _ => "the 1.0 data is there: nothing to convert",
        });
    }
    old.is_none()
        .then_some("there is no 0.X data: nothing to convert")
}

/// Whether a conversion stopped in this folder. The server must not start there: it would create an
/// empty installation in its place.
pub(crate) fn unfinished(data: &Path) -> io::Result<bool> {
    Ok(data.join(STAGING).try_exists()? && !data.join(FACTS).try_exists()?)
}

/// Converts and activates, or stops leaving the origin as it was.
pub fn run(options: &Options) -> Result<Report> {
    run_with(options, &Hooks::default())
}

fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(content)?;
    file.sync_all()
}

fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Removes what an earlier conversion left when it stopped. Anything else in the folder is somebody's.
fn clean(to: &Path, source_key: Option<&Path>) -> Result<()> {
    if to.join(FACTS).try_exists()? {
        return refuse(format!("{} already holds 1.0 data", to.display()));
    }
    let ours = to.join(REPORT).try_exists()? || to.join(STAGING).join(REPORT).try_exists()?;
    for entry in fs::read_dir(to)? {
        let entry = entry?;
        let name = entry.file_name();
        let known = [STAGING, KEPT, REPORT, KEY].iter().any(|k| name == *k);
        if !ours || !known {
            return refuse(format!(
                "{} is not empty ({})",
                to.display(),
                name.to_string_lossy()
            ));
        }
        if name == KEY {
            let same = match source_key {
                Some(key) => fs::read(key)? == fs::read(entry.path())?,
                None => false,
            };
            if !same {
                return refuse(format!("{} is not a copy", entry.path().display()));
            }
        }
    }
    for name in [STAGING, KEPT] {
        if to.join(name).try_exists()? {
            fs::remove_dir_all(to.join(name))?;
        }
    }
    for name in [KEY, REPORT] {
        if to.join(name).try_exists()? {
            fs::remove_file(to.join(name))?;
        }
    }
    Ok(())
}

fn run_with(options: &Options, hooks: &Hooks) -> Result<Report> {
    let from = options
        .from
        .canonicalize()
        .map_err(|e| Stop::Refused(format!("{}: {e}", options.from.display())))?;
    let created = !options.to.try_exists()?;
    fs::create_dir_all(&options.to)?;
    let to = options.to.canonicalize()?;
    if to == from {
        return refuse("--to must be another folder than --from");
    }
    // The server takes the same lock on its data folder.
    #[cfg(unix)]
    let lock = {
        let dir = fs::File::open(&to)?;
        if dir.try_lock().is_err() {
            return refuse(format!("{} is in use", to.display()));
        }
        dir
    };
    let key = options.key.clone().unwrap_or_else(|| from.join(KEY));
    let key = key.try_exists()?.then_some(key);
    clean(&to, key.as_deref())?;
    let staging = to.join(STAGING);
    fs::create_dir(&staging)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700))?;
    }
    let started = now_ms();
    let progress = std::cell::Cell::new(Phase::Copy);
    let write_report = |state: &str, error: Option<&str>, report: Option<&Report>| {
        let text = json!({
            "program": "requiem-convert", "version": env!("CARGO_PKG_VERSION"), "state": state,
            "phase": progress.get().name(), "error": error, "startedAtMs": started, "atMs": now_ms(),
            "from": from, "report": report.map(Report::json),
        });
        write_private(&staging.join(REPORT), format!("{text:#}\n").as_bytes())
    };
    write_report("running", None, None)?;
    let result = stages(
        options,
        hooks,
        (&from, &to),
        key.as_deref(),
        &progress,
        &write_report,
    );
    match &result {
        Ok(_) if options.check => fs::remove_dir_all(&staging)?,
        Ok(_) => {}
        // What was converted so far says nothing useful; the reason does. A full disk may refuse even this.
        Err(stop) => {
            let (state, why) = match stop {
                Stop::Refused(why) => ("stopped", why.clone()),
                Stop::Waiting(rows) => ("waiting", format!("{rows:?}")),
            };
            for name in [FACTS, KEPT] {
                let path = staging.join(name);
                let _ = if path.is_dir() {
                    fs::remove_dir_all(path)
                } else {
                    fs::remove_file(path)
                };
            }
            let _ = write_report(state, Some(&why), None);
        }
    }
    #[cfg(unix)]
    drop(lock);
    if options.check && created {
        let _ = fs::remove_dir(&to);
    }
    result
}

type Write<'a> = &'a dyn Fn(&str, Option<&str>, Option<&Report>) -> io::Result<()>;

fn stages(
    options: &Options,
    hooks: &Hooks,
    (from, to): (&Path, &Path),
    key: Option<&Path>,
    progress: &std::cell::Cell<Phase>,
    write_report: Write,
) -> Result<Report> {
    let staging = to.join(STAGING);
    let ended = |phase: Phase| match hooks.after {
        Some(hook) => hook(phase),
        None => Ok(()),
    };

    // Copy. A copy of each database besides the converted one and its journal.
    source::enough_space(from, &staging, hooks.free_bytes)?;
    let origin = source::copy(from, &staging.join(KEPT))?;
    let src = source::Source::open(&staging.join(KEPT), &options.leave)?;
    ended(Phase::Copy)?;

    progress.set(Phase::Convert);
    write_report("running", None, None)?;
    let file = staging.join(FACTS);
    write_private(&file, b"")?;
    let mut dst = Connection::open(&file)?;
    // Nobody else reads this file, and a stop throws it away: no journal is worth its cost.
    dst.execute_batch(
        "PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF; PRAGMA foreign_keys=ON;",
    )?;
    if let Some(pages) = hooks.max_pages {
        dst.pragma_update(None, "max_page_count", pages)?;
    }
    migrate::migrate(&mut dst, &schema::REQUIEM, &file)?;
    let mut report = Report::default();
    let cipher = people::cipher(&src, key, options.forget_oidc)?;
    let people = people::People::read(&src, &dst, options, cipher.as_ref(), &mut report)?;
    rows::convert(&src, &dst, &people, options, cipher.as_ref(), &mut report)?;
    ended(Phase::Convert)?;

    progress.set(Phase::Verify);
    write_report("running", None, None)?;
    let waiting = rows::waiting(&dst)?;
    if !waiting.is_empty() {
        return Err(Stop::Waiting(waiting));
    }
    verify::compare(&src, &dst, &people, cipher.as_ref())?;
    verify::sound(&dst)?;
    ended(Phase::Verify)?;
    if options.check {
        return Ok(report);
    }

    progress.set(Phase::Activate);
    dst.close().map_err(|(_, e)| e)?;
    drop(src);
    fs::File::open(&file)?.sync_all()?;
    if source::fingerprint(from)? != origin {
        return refuse("0.X changed its data meanwhile: stop it and run this again");
    }
    write_report("done", None, Some(&report))?;
    if let Some(key) = key.filter(|_| options.key.is_none()) {
        write_private(&to.join(KEY), &fs::read(key)?)?;
    }
    fs::rename(staging.join(REPORT), to.join(REPORT))?;
    fs::rename(staging.join(KEPT), to.join(KEPT))?;
    sync_dir(to)?;
    ended(Phase::Activate)?;
    fs::rename(&file, to.join(FACTS))?;
    fs::remove_dir_all(&staging)?;
    sync_dir(to)?;
    Ok(report)
}
