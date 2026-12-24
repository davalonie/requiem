//! Every way a conversion can stop, over databases with 0.X's own schema. What a real 0.X writes is
//! converted and compared in `tests/reference/test_conversion.py`.
use super::*;
use crate::{Config, Server};
use fernet::Fernet;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use tempfile::{TempDir, tempdir};

/// `middleware/db.py` and `middleware/homelab/store.py` at 0.9.1, versions 1 and 6.
const REQUIEM: &str = "
CREATE TABLE sessions (id TEXT PRIMARY KEY, username TEXT NOT NULL, salt TEXT NOT NULL, token TEXT NOT NULL,
  library_path TEXT, is_admin INTEGER NOT NULL DEFAULT 0, expires_at INTEGER NOT NULL, library_id INTEGER,
  credential_version INTEGER NOT NULL DEFAULT 1, user_id TEXT);
CREATE TABLE oidc_links (issuer TEXT NOT NULL, subject TEXT NOT NULL, user_id TEXT NOT NULL UNIQUE,
  credential TEXT NOT NULL, PRIMARY KEY(issuer,subject));
CREATE TABLE oidc_tickets (key TEXT PRIMARY KEY, kind TEXT NOT NULL, binding TEXT NOT NULL, payload TEXT NOT NULL,
  expires REAL NOT NULL);
CREATE TABLE downloads (id TEXT PRIMARY KEY, video_id TEXT NOT NULL, artist TEXT NOT NULL, title TEXT NOT NULL,
  album TEXT, source TEXT, status TEXT NOT NULL DEFAULT 'pending', error TEXT, file_path TEXT,
  file_size_bytes INTEGER, started_at INTEGER NOT NULL, completed_at INTEGER, username TEXT);
CREATE TABLE playlist_imports (id TEXT PRIMARY KEY, owner TEXT NOT NULL, payload TEXT NOT NULL,
  updated_at REAL NOT NULL);
CREATE TABLE manual_inbox (id TEXT PRIMARY KEY, owner TEXT NOT NULL, origin_import_id TEXT NOT NULL,
  origin_index INTEGER NOT NULL, payload TEXT NOT NULL, revision INTEGER NOT NULL, updated_at REAL NOT NULL,
  UNIQUE(owner,origin_import_id,origin_index));
CREATE TABLE import_batches (id TEXT PRIMARY KEY, owner TEXT NOT NULL, payload TEXT NOT NULL, updated_at REAL NOT NULL);
CREATE TABLE music_preferences (owner TEXT NOT NULL, key TEXT NOT NULL, payload TEXT NOT NULL, updated_at REAL NOT NULL,
  PRIMARY KEY(owner,key));
PRAGMA user_version=1;";
const MUSIC: &str = "
CREATE TABLE playlists (id TEXT PRIMARY KEY, owner TEXT NOT NULL, name TEXT NOT NULL, revision INTEGER NOT NULL,
  items TEXT NOT NULL, updated INTEGER NOT NULL);
CREATE TABLE credentials (owner TEXT NOT NULL, service TEXT NOT NULL, remote_id TEXT NOT NULL, token TEXT NOT NULL,
  PRIMARY KEY(owner, service), UNIQUE(service, remote_id));
CREATE TABLE matches (owner TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, expires INTEGER NOT NULL,
  PRIMARY KEY(owner, key));
CREATE TABLE recommendations (id TEXT PRIMARY KEY, owner TEXT NOT NULL, created INTEGER NOT NULL, value TEXT NOT NULL);
CREATE TABLE play_events (owner TEXT NOT NULL, id TEXT NOT NULL, payload TEXT NOT NULL, created INTEGER NOT NULL,
  canonical TEXT, PRIMARY KEY(owner, id));
CREATE TABLE artist_identities (owner TEXT NOT NULL,name TEXT NOT NULL,mbid TEXT NOT NULL,PRIMARY KEY(owner,name,mbid));
CREATE TABLE publication_intents (library TEXT NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL,
  PRIMARY KEY(library,source,path));
CREATE TABLE playlist_covers (kind TEXT, id TEXT, owner TEXT NOT NULL, token TEXT NOT NULL UNIQUE,
  image BLOB NOT NULL, PRIMARY KEY(kind,id));
CREATE TABLE aurral_unlinked (owner TEXT PRIMARY KEY);
CREATE TABLE integration_accounts (owner TEXT PRIMARY KEY, aurral_user_id TEXT, bridge_key TEXT NOT NULL UNIQUE);
CREATE TABLE accounts (username TEXT PRIMARY KEY COLLATE NOCASE, user_id TEXT UNIQUE,
  role TEXT NOT NULL DEFAULT 'user', state TEXT NOT NULL DEFAULT 'active', library_id INTEGER,
  aurral TEXT NOT NULL DEFAULT 'pending', error TEXT, created INTEGER NOT NULL);
CREATE TABLE setup_claim (id INTEGER PRIMARY KEY CHECK (id = 1), username TEXT NOT NULL COLLATE NOCASE,
  created INTEGER NOT NULL);
PRAGMA user_version=6;";

const T0: i64 = 1_796_126_400;
const LIST: &str = "6b1f0d5e-0000-4000-8000-00000000a001";
const IMPORT: &str = "6b1f0d5e-0000-4000-8000-00000000b001";
const QUEUE: &str = "6b1f0d5e-0000-4000-8000-00000000c001";

struct Old {
    dir: TempDir,
    key: String,
}
impl Old {
    /// An installation that manages its accounts, or one beside an external Navidrome.
    fn new(managed: bool) -> Self {
        let old = Self {
            dir: tempdir().unwrap(),
            key: Fernet::generate_key(),
        };
        fs::create_dir(old.from()).unwrap();
        fs::write(old.from().join(KEY), &old.key).unwrap();
        old.requiem().execute_batch(REQUIEM).unwrap();
        old.music().execute_batch(MUSIC).unwrap();
        if managed {
            old.music()
                .execute_batch(&format!(
                    "INSERT INTO accounts(username,user_id,role,state,library_id,created) VALUES
                     ('Ana','u-ana','admin','active',3,{T0}),('bruno','u-bruno','user','disabled',4,{T0}+1),
                     ('a medias',NULL,'user','active',NULL,{T0}+2)"
                ))
                .unwrap();
        }
        old.session("u-ana", "Ana", 3, "/music/u-ana");
        old.seed();
        old
    }
    fn from(&self) -> PathBuf {
        self.dir.path().join("old")
    }
    fn to(&self) -> PathBuf {
        self.dir.path().join("new")
    }
    fn requiem(&self) -> Connection {
        Connection::open(self.from().join("requiem.db")).unwrap()
    }
    fn music(&self) -> Connection {
        Connection::open(self.from().join("music.db")).unwrap()
    }
    fn new_db(&self) -> Connection {
        Connection::open(self.to().join(FACTS)).unwrap()
    }
    fn options(&self) -> Options {
        Options {
            from: self.from(),
            to: self.to(),
            ..Options::default()
        }
    }
    fn session(&self, uid: &str, name: &str, library: i64, path: &str) {
        self.requiem()
            .execute(
                "INSERT INTO sessions(id,username,salt,token,library_path,expires_at,library_id,user_id)
                 VALUES(?,?,'x','x',?,?,?,?)",
                (format!("s-{uid}-{name}"), name, path, T0, library, uid),
            )
            .unwrap();
    }
    fn listen(&self, owner: &str, n: i64) {
        let id = format!("5f0c3a52-0000-4000-8000-{n:012}");
        let payload = json!({"id": id, "track": track("navidrome", "s-a1", "Brisa"), "started_at": T0 + n,
                             "listened_seconds": 200.5});
        self.music()
            .execute(
                "INSERT INTO play_events(owner,id,payload,created,canonical) VALUES(?,?,?,?,NULL)",
                (owner, id, payload.to_string(), T0 + n + 201),
            )
            .unwrap();
    }
    fn preference(&self, owner: &str, key: &str, value: &Value, at: f64) {
        self.requiem()
            .execute(
                "INSERT INTO music_preferences VALUES(?,?,?,?)",
                (owner, key, value.to_string(), at),
            )
            .unwrap();
    }
    fn link(&self, credential: &[u8], key: &str) {
        let sealed = Fernet::new(key).unwrap().encrypt(credential);
        self.requiem()
            .execute(
                "INSERT INTO oidc_links VALUES('https://id.example/','sub-ana','u-ana',?)",
                [sealed],
            )
            .unwrap();
    }

    /// One of everything a person of 0.X can have.
    fn seed(&self) {
        for n in 1..=3 {
            self.listen("u-ana", n);
        }
        self.listen("u-bruno", 1);
        let items = json!([
            {"id": "7b1f0d5e-0000-4000-8000-000000000001", "track": track("navidrome", "s-a1", "Brisa")},
            {"id": "7b1f0d5e-0000-4000-8000-000000000002", "track": track("youtube", "yt-1", "Remoto")},
            {"id": "7b1f0d5e-0000-4000-8000-000000000003", "track": track("navidrome", "s-a1", "Brisa")}]);
        let c = self.music();
        c.execute(
            "INSERT INTO playlists VALUES(?,'u-ana','Mezcla',3,?,?)",
            (LIST, items.to_string(), T0),
        )
        .unwrap();
        c.execute(
            "INSERT INTO playlist_covers VALUES('mixed',?,'u-ana',?,x'ffd8ff')",
            (LIST, format!("requiem-art-{}", "ab".repeat(32))),
        )
        .unwrap();
        c.execute(
            "INSERT INTO publication_intents VALUES('/music/u-ana','youtube:yt-3','/music/u-ana/Ola/Completa.m4a')",
            [],
        )
        .unwrap();
        let favourite =
            json!({"track": track("youtube", "yt-1", "Remoto"), "favorite": true, "rating": 4});
        self.preference("u-ana", "track:youtube:yt-1", &favourite, 1.5);
        let recent = json!({"kind": "mixed", "id": LIST, "name": "Mezcla", "coverArt": null});
        self.preference("u-ana", &format!("recent:mixed:{LIST}"), &recent, 2.5);
        self.preference("u-ana", "setting:continue_similar", &json!(false), 3.5);
        self.preference(
            "nd:u-ana",
            "spotify_login_client_id",
            &json!({"clientId": ""}),
            4.5,
        );
        let c = self.requiem();
        c.execute_batch(&format!(
            "INSERT INTO downloads VALUES('{}','yt-2','Ola','A medias','','youtube','tagging',NULL,NULL,NULL,{T0},NULL,
             'nd:u-ana');
             INSERT INTO downloads VALUES('{}','yt-3','Ola','Completa',NULL,NULL,'done',NULL,
             '/music/u-ana/Ola/Completa.m4a',41000,{T0},{T0}+40,'nd:u-ana');",
            "6b1f0d5e-0000-4000-8000-00000000d001", "6b1f0d5e-0000-4000-8000-00000000d002"
        ))
        .unwrap();
        let source = json!({"title": "Niebla", "artist": "Sal", "album": "", "duration": 190.0, "source_id": "sp:1"});
        let candidate = json!({"track": track("youtube", "yt-9", "Niebla"), "score": 0.71, "reasons": ["title"]});
        let import = json!({
            "import_id": IMPORT, "name": "Viaje", "total": 2, "username": "nd:u-ana", "status": "running",
            "playlist_id": "pl-1", "error": null, "revision": 7, "timings": {"search": 1.25},
            "playlist_base": ["s-b1"], "create_intent": true, "review_only": false, "cancelled": false,
            "phase": "searching", "durable": true, "source_url": "", "current": 1,
            "source_info": {"metadata_source": "file", "source_complete": true, "source_total": 2, "batch_id": QUEUE},
            "items": [
                {"track": source, "state": "ready", "candidates": [], "selected": null, "song_id": "s-b1",
                 "outcome": "existing", "timings": {}, "reason": null, "choice_revision": 0, "review_order": 0},
                {"track": source, "state": "review", "candidates": [candidate], "selected": null, "song_id": null,
                 "outcome": null, "timings": {"search": 1.25}, "reason": "ambiguous", "choice_revision": 2,
                 "review_order": 5, "attempts": 1}]});
        c.execute(
            "INSERT INTO playlist_imports VALUES(?,'nd:u-ana',?,10.25)",
            (IMPORT, import.to_string()),
        )
        .unwrap();
        let queue = json!({"source": "zip", "status": "running", "reason": null, "playlists": [
            {"name": "Viaje", "total": 2, "note": null, "playlist": null, "existing": false, "state": "running",
             "importId": IMPORT, "error": null},
            {"name": "Otra", "total": 1, "note": null, "existing": true, "state": "waiting", "importId": null,
             "error": null, "playlist": {"name": "Otra", "tracks": [source], "source_complete": true}}]});
        c.execute(
            "INSERT INTO import_batches VALUES(?,'nd:u-ana',?,10.5)",
            (QUEUE, queue.to_string()),
        )
        .unwrap();
        let left_out = json!({"track": source, "originName": "Viaje", "originImportId": IMPORT, "originIndex": 1,
                              "status": "saved", "songId": null, "error": "index_pending",
                              "uploadMarker": "requiem-manual:1", "libraryRoot": "/music/u-ana"});
        c.execute(
            "INSERT INTO manual_inbox VALUES('6b1f0d5e-0000-4000-8000-00000000e001','nd:u-ana',?,1,?,3,11.0)",
            (IMPORT, left_out.to_string()),
        )
        .unwrap();
    }

    fn fingerprint(&self) -> Vec<(String, Vec<u8>)> {
        let mut all: Vec<_> = fs::read_dir(self.from())
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| {
                let digest = Sha256::digest(fs::read(e.path()).unwrap()).to_vec();
                (e.file_name().to_string_lossy().into_owned(), digest)
            })
            .collect();
        all.sort();
        all
    }
}

/// A converted managed installation, for the tests of what comes after.
pub(crate) fn converted(to: &Path) {
    let old = Old::new(true);
    let options = Options {
        to: to.to_owned(),
        ..old.options()
    };
    run(&options).unwrap();
}

fn track(source: &str, id: &str, title: &str) -> Value {
    json!({"source": source, "source_id": id, "title": title, "artist": "Faro", "album": "", "duration": 200.0,
           "recording_mbid": null, "artist_mbids": [], "isrc": null})
}

fn refused(result: Result<Report>) -> String {
    match result {
        Err(Stop::Refused(why)) => why,
        other => panic!("{other:?}"),
    }
}
fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(&format!("SELECT count(*) FROM {sql}"), [], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn a_whole_installation_is_converted_and_the_server_opens_it() {
    let old = Old::new(true);
    old.link(br#"{"username":"Ana","salt":"aa","token":"bb"}"#, &old.key);
    let before = old.fingerprint();
    let report = run(&old.options()).unwrap();
    assert_eq!(old.fingerprint(), before);
    assert_eq!(report.accounts, 2);
    assert_eq!(report.set_aside, 0);
    assert_eq!(report.left["sessions"], 1);
    // Its Navidrome user was never created: there is nothing to sign in to.
    assert!(report.notes.iter().any(|n| n.contains("a medias")));
    {
        let c = old.new_db();
        let text = |sql: &str| c.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(
            count(
                &c,
                "listens l JOIN accounts a ON a.id=l.account_id WHERE a.username='Ana'"
            ),
            3
        );
        assert_eq!(
            text("SELECT role||state FROM accounts WHERE navidrome_user_id='u-bruno'"),
            "userdisabled"
        );
        assert_eq!(
            text(
                "SELECT access||managed||navidrome_library_id FROM account_libraries JOIN libraries
                         ON id=library_id WHERE account_id=1"
            ),
            "owner13"
        );
        assert_eq!(
            text("SELECT state||phase FROM jobs JOIN imports ON job_id=id"),
            "pausedinterrupted"
        );
        assert_eq!(text("SELECT group_concat(state||coalesce(error,'')) FROM (SELECT * FROM jobs WHERE kind='download'
                         ORDER BY id)"), "done,errorinterrupted by restart");
        assert_eq!(
            text("SELECT file_path FROM downloads WHERE file_path IS NOT NULL"),
            "Ola/Completa.m4a"
        );
        assert_eq!(
            text("SELECT group_concat(v.library_id||v.title) FROM song_videos v JOIN downloads d USING(video_id)
                  WHERE d.file_path IS NOT NULL"),
            "1Completa"
        );
        assert_eq!(
            text("SELECT path FROM publication_intents"),
            "Ola/Completa.m4a"
        );
        assert_eq!(
            count(
                &c,
                "inbox_items WHERE state='ready' AND origin_job_id IS NOT NULL AND library_id=1"
            ),
            1
        );
        assert_eq!(
            count(
                &c,
                "imports i JOIN jobs j ON j.id=i.batch_job_id AND j.kind='import_batch'"
            ),
            1
        );
    }
    // The 0.X copy and the key come along, and only their owner reads them.
    assert_eq!(fs::read_to_string(old.to().join(KEY)).unwrap(), old.key);
    assert!(old.to().join(KEPT).join("music.db").is_file());
    let report: Value = serde_json::from_slice(&fs::read(old.to().join(REPORT)).unwrap()).unwrap();
    assert_eq!(report["state"], "done");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in [KEY, FACTS, KEPT, REPORT] {
            let mode = fs::metadata(old.to().join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "{name}");
        }
    }
    let keys = old.dir.path().join("keys");
    fs::create_dir(&keys).unwrap();
    fs::write(keys.join("managed"), "").unwrap();
    let mut config = Config {
        data: old.to(),
        music: old.dir.path().join("music"),
        ..Config::default()
    };
    config.access.keys_dir = Some(keys);
    Server::open(config).await.unwrap();
    // It is an installation now: another conversion must not touch it.
    assert!(refused(run(&old.options())).contains("already holds 1.0 data"));
}

#[test]
fn a_0x_nobody_used_yet_is_converted_too() {
    let old = Old::new(false);
    old.requiem()
        .execute_batch(
            "DELETE FROM sessions; DELETE FROM downloads; DELETE FROM playlist_imports; DELETE FROM manual_inbox;
             DELETE FROM import_batches; DELETE FROM music_preferences;",
        )
        .unwrap();
    old.music()
        .execute_batch(
            "DELETE FROM playlists; DELETE FROM play_events; DELETE FROM playlist_covers;
             DELETE FROM publication_intents;",
        )
        .unwrap();
    fs::remove_file(old.from().join(KEY)).unwrap();
    let report = run(&old.options()).unwrap();
    assert_eq!((report.accounts, report.converted.len()), (0, 0));
}

#[test]
fn an_external_navidrome_names_people_by_their_sessions() {
    let old = Old::new(false);
    old.session("u-old", "Ana", 9, "/music/old");
    old.listen("u-nobody", 9);
    let report = run(&old.options()).unwrap();
    let c = old.new_db();
    let names: Vec<(String, String)> = c
        .prepare("SELECT navidrome_user_id,username FROM accounts ORDER BY 1")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let name = |uid: &str| names.iter().find(|n| n.0 == uid).unwrap().1.clone();
    // One name, two people over time: only one of them keeps it until they sign in.
    let mut anas = [name("u-ana"), name("u-old")];
    anas.sort();
    assert!(anas.contains(&"Ana".to_owned()) && anas[0] != anas[1]);
    assert_eq!(name("u-bruno"), "u-bruno");
    assert_eq!(name("u-nobody"), "u-nobody");
    assert!(report.notes.iter().any(|n| n.starts_with("2 people")));
    assert_eq!(count(&c, "libraries WHERE managed=0 AND name='u-ana'"), 1);
}

#[test]
fn a_lost_or_foreign_key_stops_it_before_converting() {
    let old = Old::new(true);
    old.link(br#"{"username":"Ana","salt":"aa","token":"bb"}"#, &old.key);
    let key = old.from().join(KEY);
    let elsewhere = old.dir.path().join("secret");
    fs::rename(&key, &elsewhere).unwrap();
    assert!(refused(run(&old.options())).contains("is missing"));
    fs::write(&key, Fernet::generate_key()).unwrap();
    assert!(refused(run(&old.options())).contains("does not open"));
    fs::write(&key, "not a key").unwrap();
    assert!(refused(run(&old.options())).contains("not a credential key"));
    fs::remove_file(&key).unwrap();
    // A key kept apart (MUSIC_SECRET_KEY_FILE) stays apart.
    let report = run(&Options {
        key: Some(elsewhere),
        ..old.options()
    })
    .unwrap();
    assert_eq!(report.converted["single sign-on links"], 1);
    assert!(!old.to().join(KEY).exists());
}

#[test]
fn without_its_key_single_sign_on_can_be_forgotten() {
    let old = Old::new(true);
    old.link(br#"{"username":"Ana","salt":"aa","token":"bb"}"#, &old.key);
    fs::remove_file(old.from().join(KEY)).unwrap();
    let report = run(&Options {
        forget_oidc: true,
        ..old.options()
    })
    .unwrap();
    assert_eq!(report.left["oidc_links"], 1);
    assert_eq!(count(&old.new_db(), "oidc_links"), 0);
}

#[tokio::test]
async fn a_stop_at_any_phase_leaves_0x_as_it_was_and_can_be_repeated() {
    let old = Old::new(true);
    let before = old.fingerprint();
    for phase in [Phase::Copy, Phase::Convert, Phase::Verify, Phase::Activate] {
        let stop = |now: Phase| {
            if now == phase {
                Err(io::Error::other("power cut"))
            } else {
                Ok(())
            }
        };
        let hooks = Hooks {
            after: Some(&stop),
            ..Hooks::default()
        };
        assert_eq!(refused(run_with(&old.options(), &hooks)), "power cut");
        assert_eq!(old.fingerprint(), before);
        assert!(!old.to().join(FACTS).exists());
        let report = fs::read(old.to().join(STAGING).join(REPORT)).unwrap();
        let report: Value = serde_json::from_slice(&report).unwrap();
        assert_eq!(
            (&report["state"], &report["phase"]),
            (&json!("stopped"), &json!(phase.name()))
        );
        // 1.0 does not start on it, which would put an empty installation in its place.
        let config = Config {
            data: old.to(),
            ..Config::default()
        };
        let error = Server::open(config).await.err().unwrap().to_string();
        assert!(error.contains("did not finish"), "{error}");
    }
    assert_eq!(run(&old.options()).unwrap().converted["listens"], 4);
    assert!(!old.to().join(STAGING).exists());
}

#[test]
fn a_process_killed_at_any_phase_is_cleaned_by_the_next() {
    let old = Old::new(true);
    let before = old.fingerprint();
    for phase in [Phase::Copy, Phase::Convert, Phase::Verify, Phase::Activate] {
        // A panic runs none of the cleaning, as a cut: the files stay half done.
        let killed = std::thread::scope(|s| {
            s.spawn(|| {
                let kill = |now: Phase| {
                    assert!(now != phase, "killed");
                    Ok(())
                };
                let hooks = Hooks {
                    after: Some(&kill),
                    ..Hooks::default()
                };
                let _ = run_with(&old.options(), &hooks);
            })
            .join()
        });
        assert!(killed.is_err());
        assert!(unfinished(&old.to()).unwrap());
        assert_eq!(old.fingerprint(), before);
    }
    assert_eq!(run(&old.options()).unwrap().converted["listens"], 4);
    assert!(!unfinished(&old.to()).unwrap());
    assert_eq!(old.fingerprint(), before);
}

#[test]
fn a_full_disk_stops_it() {
    let old = Old::new(true);
    old.music()
        .execute(
            "INSERT INTO playlist_covers VALUES('local','pl-1','u-ana',?,zeroblob(400000))",
            [format!("requiem-art-{}", "cd".repeat(32))],
        )
        .unwrap();
    let before = old.fingerprint();
    let little = Hooks {
        free_bytes: Some(1 << 20),
        ..Hooks::default()
    };
    assert!(refused(run_with(&old.options(), &little)).contains("MB free"));
    let schema = {
        let dir = tempdir().unwrap();
        let file = dir.path().join("x.db");
        let mut c = Connection::open(&file).unwrap();
        migrate::migrate(&mut c, &schema::REQUIEM, &file).unwrap();
        c.pragma_query_value(None, "page_count", |r| r.get::<_, u32>(0))
            .unwrap()
    };
    let full = Hooks {
        max_pages: Some(schema + 2),
        ..Hooks::default()
    };
    assert!(refused(run_with(&old.options(), &full)).contains("full"));
    assert_eq!(old.fingerprint(), before);
    assert!(run(&old.options()).is_ok());
}

#[test]
fn other_versions_and_files_are_not_touched() {
    for (file, version, says) in [
        ("requiem.db", 2, "use a newer one"),
        ("music.db", 7, "use a newer one"),
        ("music.db", 5, "start the last 0.X once"),
        ("requiem.db", 0, "start the last 0.X once"),
    ] {
        let old = Old::new(true);
        let c = Connection::open(old.from().join(file)).unwrap();
        c.pragma_update(None, "user_version", version).unwrap();
        drop(c);
        assert!(
            refused(run(&old.options())).contains(says),
            "{file} {version}"
        );
    }
    let old = Old::new(true);
    run(&old.options()).unwrap();
    let again = Options {
        from: old.to(),
        to: old.dir.path().join("third"),
        ..Options::default()
    };
    fs::copy(old.from().join("music.db"), old.to().join("music.db")).unwrap();
    assert!(refused(run(&again)).contains("not a 0.X database"));
    fs::write(old.from().join("music.db"), "something else").unwrap();
    let elsewhere = Options {
        to: old.dir.path().join("fourth"),
        ..old.options()
    };
    assert!(refused(run(&elsewhere)).contains("music.db"));
    fs::remove_file(old.from().join("music.db")).unwrap();
    assert!(refused(run(&elsewhere)).contains("is it a 0.X data folder"));
}

#[test]
fn a_table_nobody_knows_stops_it_unless_it_is_named() {
    let old = Old::new(true);
    old.music()
        .execute_batch("CREATE TABLE extra(a); INSERT INTO extra VALUES(1);")
        .unwrap();
    assert!(refused(run(&old.options())).contains("--leave extra"));
    let mut options = old.options();
    options.leave.insert("extra".into());
    assert_eq!(run(&options).unwrap().left["extra"], 1);
}

#[test]
fn the_destination_must_be_a_folder_of_its_own() {
    let old = Old::new(true);
    let same = Options {
        to: old.from(),
        ..old.options()
    };
    assert!(refused(run(&same)).contains("another folder"));
    fs::create_dir(old.to()).unwrap();
    fs::write(old.to().join("holiday.jpg"), "photo").unwrap();
    assert!(refused(run(&old.options())).contains("not empty"));
    assert!(old.to().join("holiday.jpg").exists());
}

#[test]
fn a_0x_still_writing_is_noticed() {
    let old = Old::new(true);
    let wrote = Cell::new(false);
    let write = |phase: Phase| {
        if phase == Phase::Convert {
            old.listen("u-ana", 77);
            wrote.set(true);
        }
        Ok(())
    };
    let hooks = Hooks {
        after: Some(&write),
        ..Hooks::default()
    };
    assert!(refused(run_with(&old.options(), &hooks)).contains("stop it and run this again"));
    assert!(wrote.get() && !old.to().join(FACTS).exists());
    assert_eq!(run(&old.options()).unwrap().converted["listens"], 5);
}

#[test]
fn what_a_stopped_0x_left_in_its_journal_is_converted() {
    let old = Old::new(true);
    let open = old.music();
    open.pragma_update(None, "journal_mode", "WAL").unwrap();
    old.listen("u-ana", 50);
    assert_eq!(count(&open, "play_events"), 5);
    old.listen("u-ana", 51);
    assert!(old.from().join("music.db-wal").metadata().unwrap().len() > 0);
    let before = old.fingerprint();
    assert_eq!(run(&old.options()).unwrap().converted["listens"], 6);
    assert_eq!(old.fingerprint(), before);
}

#[test]
fn rows_of_somebody_unknown_wait_for_a_decision() {
    let old = Old::new(true);
    old.listen("u-gone", 5);
    old.listen("u-gone", 1); // The same play id ana has.
    old.preference("u-gone", "setting:continue_similar", &json!(true), 9.0);
    old.requiem()
        .execute(
            "UPDATE downloads SET username='antiguo' WHERE status='done'",
            [],
        )
        .unwrap();
    let Err(Stop::Waiting(rows)) = run(&old.options()) else {
        panic!()
    };
    let rows: Vec<_> = rows.iter().map(|r| (r.0.as_str(), r.2)).collect();
    assert_eq!(rows, [("owner antiguo", 1), ("owner u-gone", 3)]);
    assert!(!old.to().join(FACTS).exists());

    let wrong = |attach: (&str, &str)| {
        refused(run(&Options {
            attach: vec![(attach.0.into(), attach.1.into())],
            ..old.options()
        }))
    };
    assert!(wrong(("u-gone", "nobody")).contains("no account nobody"));
    assert!(wrong(("u-bruno", "ana")).contains("already has an account"));

    let mut options = old.options();
    options.attach.push(("u-gone".into(), "ana".into()));
    options.discard.insert("antiguo".into());
    let report = run(&options).unwrap();
    assert_eq!(report.set_aside, 1);
    let c = old.new_db();
    // Ana keeps her own play and her own setting.
    assert_eq!(count(&c, "listens WHERE account_id=1"), 4);
    assert_eq!(
        count(
            &c,
            "account_settings WHERE key='setting:continue_similar' AND value='false'"
        ),
        1
    );
    let (row, resolution): (String, String) = c
        .query_row("SELECT row,resolution FROM migration_issues", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(resolution, "discarded_by_admin");
    let row: Value = serde_json::from_str(&row).unwrap();
    assert_eq!(
        (&row["video_id"], &row["username"]),
        (&json!("yt-3"), &json!("antiguo"))
    );
}

#[test]
fn rows_that_cannot_be_read_wait_too() {
    let old = Old::new(true);
    old.link(b"not a credential", &old.key);
    old.music()
        .execute(
            "UPDATE play_events SET payload='{}' WHERE owner='u-bruno'",
            [],
        )
        .unwrap();
    old.requiem()
        .execute("UPDATE downloads SET status='lost' WHERE status='done'", [])
        .unwrap();
    let Err(Stop::Waiting(rows)) = run(&old.options()) else {
        panic!()
    };
    assert_eq!(rows.len(), 3);
    let report = run(&Options {
        discard_invalid: true,
        ..old.options()
    })
    .unwrap();
    assert_eq!((report.set_aside, report.converted["downloads"]), (3, 1));
    let c = old.new_db();
    // The credential itself is not copied anywhere.
    assert_eq!(
        count(&c, "migration_issues WHERE row LIKE '%credential%'"),
        0
    );
    assert_eq!(
        count(&c, "migration_issues WHERE resolved_at_ms IS NULL"),
        0
    );
}

#[test]
fn checking_leaves_nothing_behind() {
    let old = Old::new(true);
    let options = Options {
        check: true,
        ..old.options()
    };
    assert_eq!(run(&options).unwrap().converted["listens"], 4);
    assert!(!old.to().exists());
}

#[test]
fn only_the_newest_twenty_lists_stay_recent() {
    let old = Old::new(true);
    old.preference("u-gone", "setting:x", &json!(1), 1.0);
    for n in 0..25 {
        let owner = if n % 2 == 0 { "u-ana" } else { "u-gone" };
        let value =
            json!({"kind": "local", "id": format!("pl-{n}"), "name": "x", "coverArt": "al-1"});
        old.preference(
            owner,
            &format!("recent:local:pl-{n}"),
            &value,
            100.0 + f64::from(n),
        );
    }
    let mut options = old.options();
    options.attach.push(("u-gone".into(), "u-ana".into()));
    run(&options).unwrap();
    let c = old.new_db();
    assert_eq!(count(&c, "recent_playlists"), 20);
    assert_eq!(count(&c, "recent_playlists WHERE played_at_ms>=105000"), 20);
}

#[test]
fn the_weekly_list_stays_on() {
    let old = Old::new(true);
    old.music()
        .execute_batch(
            "CREATE TABLE generated_playlists (owner TEXT NOT NULL,key TEXT NOT NULL,name TEXT NOT NULL,
             description TEXT NOT NULL,items TEXT NOT NULL,state TEXT NOT NULL,error TEXT,updated INTEGER NOT NULL,
             PRIMARY KEY(owner,key));
             INSERT INTO generated_playlists VALUES('u-ana','weekly','x','x','[]','ready',NULL,1),
             ('u-bruno','weekly','x','x','[]','inactive',NULL,1);",
        )
        .unwrap();
    let report = run(&old.options()).unwrap();
    assert_eq!(report.left["generated_playlists"], 2);
    let c = old.new_db();
    assert_eq!(
        count(
            &c,
            "account_settings WHERE key='setting:home_weekly' AND value='true'"
        ),
        1
    );
}

#[test]
fn the_command_reads_its_arguments() {
    let args = |text: &str| {
        text.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let o = Options::parse(&args(
        "--from a --to b --check --attach u-x=ana --discard u-y --leave t --key k --forget-oidc --discard-invalid",
    ))
    .unwrap();
    assert_eq!(o.attach, [("u-x".to_owned(), "ana".to_owned())]);
    assert!(o.check && o.forget_oidc && o.discard_invalid && o.discard.contains("u-y"));
    for bad in [
        "--from a",
        "--to b",
        "--from a --to b --attach x",
        "--from a --to b --force",
        "--from",
    ] {
        assert!(Options::parse(&args(bad)).is_none(), "{bad}");
    }
    assert_eq!(command(&args("--help")), 0);
    assert_eq!(command(&args("--nonsense")), 2);
}

#[test]
fn every_start_may_ask_for_it() {
    let old = Old::new(true);
    let ask = |from: &Path| {
        let text = |p: &Path| p.to_str().unwrap().to_owned();
        let args = [
            "--from",
            &text(from),
            "--to",
            &text(&old.to()),
            "--if-present",
        ];
        command(&args.map(str::to_owned))
    };
    // A new installation: no folder, or an empty one.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(ask(&empty.path().join("music-app")), 0);
    assert_eq!(ask(empty.path()), 0);
    assert!(!old.to().join(FACTS).exists());
    // The first start converts, and the next ones leave it alone.
    assert_eq!(ask(&old.from()), 0);
    let done = fs::read(old.to().join(FACTS)).unwrap();
    let options = Options {
        if_present: true,
        ..old.options()
    };
    assert!(nothing_to_do(&options).unwrap().starts_with("the 1.0 data"));
    assert_eq!(ask(&old.from()), 0);
    assert_eq!(fs::read(old.to().join(FACTS)).unwrap(), done);
    // Somebody went back to 0.X for a while: it says so.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options()
        .append(true)
        .open(old.from().join("music.db"))
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(nothing_to_do(&options).unwrap().contains("used afterwards"));
}
