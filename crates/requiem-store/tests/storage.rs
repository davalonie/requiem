use requiem_store::{
    Config, Result, Store, StoreError, migrate, recover_interrupted_jobs,
    schema::{CACHE, REQUIEM, Schema, Step},
};
use rusqlite::Connection;
use std::{fs, sync::mpsc, time::Duration};
use tempfile::tempdir;

fn count(c: &Connection, sql: &str) -> Result<i64> {
    Ok(c.query_row(sql, [], |r| r.get(0))?)
}
fn config() -> Config {
    Config {
        readers: 2,
        busy_timeout: Duration::from_millis(50),
        ..Config::default()
    }
}

const FIXTURE:&str="
INSERT INTO accounts VALUES (1,'a','Alice','user','active',0,0),(2,'b','Bob','user','active',0,0);
INSERT INTO tracks(id,source,source_id,title,artist_credit,first_seen_at_ms) VALUES(1,'youtube','video','Song','Artist',0);
INSERT INTO track_reports(id,digest,source,source_id,title,artist_credit,album) VALUES(1,zeroblob(16),'youtube','video','Song','Artist','Album');
INSERT INTO listens VALUES(1,1,zeroblob(16),1,1,10,20,5,zeroblob(16),NULL),(2,2,zeroblob(16),1,1,15,30,7,zeroblob(16),NULL);
INSERT INTO jobs(id,public_id,account_id,kind,state,created_at_ms,updated_at_ms) VALUES(1,zeroblob(16),1,'playlist_import','running',1,1);
INSERT INTO imports(job_id,source_kind,source_ref,source_name) VALUES(1,'file','csv','sample');
INSERT INTO import_positions(job_id,position,report_id,state,updated_at_ms) VALUES(1,1,1,'review',0),(1,2,1,'review',0);";

#[tokio::test]
async fn fresh_then_reopen_is_idempotent_and_limits_apply() -> Result<()> {
    let dir = tempdir()?;
    for _ in 0..2 {
        let s = Store::open(dir.path(), config())?;
        for (db, version) in [(&s.facts, REQUIEM.latest()), (&s.cache, CACHE.latest())] {
            db.read(move |c| {
                assert_eq!(
                    count(c, "select count(*) from schema_migrations")?,
                    version as i64
                );
                assert_eq!(count(c, "pragma query_only")?, 1);
                assert_eq!(count(c, "pragma foreign_keys")?, 1);
                assert_eq!(count(c, "pragma busy_timeout")?, 50);
                assert_eq!(count(c, "pragma cache_size")?, -8192);
                assert_eq!(count(c, "pragma hard_heap_limit")?, 96 << 20);
                assert_eq!(
                    count(
                        c,
                        "select count(*) from pragma_journal_mode where journal_mode='wal'"
                    )?,
                    1
                );
                assert!(c.execute("delete from schema_migrations", []).is_err());
                Ok(())
            })?
            .await?;
        }
        assert_eq!(s.cache.read(|c| count(c, "pragma auto_vacuum"))?.await?, 2);
    }
    Ok(())
}

#[test]
fn rejects_both_foreign_and_future_without_migrating_companion() -> Result<()> {
    let dir = tempdir()?;
    let cache = dir.path().join(CACHE.name);
    fs::write(&cache, b"foreign file")?;
    assert!(matches!(
        Store::open(dir.path(), config()),
        Err(StoreError::ForeignFile { .. })
    ));
    assert_eq!(fs::read(&cache)?, b"foreign file");
    fs::remove_file(&cache)?;
    let c = Connection::open(&cache)?;
    c.execute_batch("CREATE TABLE unrelated(a INTEGER)")?;
    assert!(matches!(
        Store::open(dir.path(), config()),
        Err(StoreError::ForeignFile { .. })
    ));
    c.pragma_update(None, "application_id", CACHE.application_id)?;
    c.pragma_update(None, "user_version", 999)?;
    drop(c);
    let bytes = fs::read(&cache)?;
    assert!(matches!(
        Store::open(dir.path(), config()),
        Err(StoreError::FutureVersion { .. })
    ));
    assert_eq!(bytes, fs::read(&cache)?);
    assert!(!dir.path().join(REQUIEM.name).exists());
    Ok(())
}

#[test]
fn tampered_migration_and_failed_step_are_rejected() -> Result<()> {
    let d = tempdir()?;
    let f = d.path().join(REQUIEM.name);
    let mut conn = Connection::open(&f)?;
    let invalid = Schema {
        steps: &[Step {
            version: 1,
            name: "invalid",
            sql: "CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED); INSERT INTO child VALUES(1);",
        }],
        ..REQUIEM
    };
    assert!(matches!(
        migrate::migrate(&mut conn, &invalid, &f),
        Err(StoreError::ForeignKeys { .. })
    ));
    assert_eq!(count(&conn, "select count(*) from sqlite_schema")?, 0);
    migrate::migrate(&mut conn, &REQUIEM, &f)?;
    conn.execute(
        "UPDATE schema_migrations SET sha256=zeroblob(32) WHERE version=1",
        [],
    )?;
    drop(conn);
    assert!(matches!(
        Store::open(d.path(), config()),
        Err(StoreError::ChecksumMismatch { version: 1, .. })
    ));
    Ok(())
}

#[tokio::test]
async fn account_isolation_progress_cascades_and_recovery() -> Result<()> {
    let dir = tempdir()?;
    let s = Store::open(dir.path(), config())?;
    s.facts.write(|c|{
        c.execute_batch(FIXTURE)?;
        assert_eq!(count(c,"select count(*) from listens where event_id=zeroblob(16)")?,2);
        assert!(c.execute("UPDATE listens SET account_id=1 WHERE id=2",[]).is_err());
        assert_eq!(count(c,"select count from import_progress where state='review'")?,2);
        c.execute("update import_positions set state='ready' where position=1",[])?;
        c.execute("delete from import_positions where position=2",[])?;
        assert_eq!(count(c,"select count from import_progress where state='review'")?,0);
        assert_eq!(count(c,"select count from import_progress where state='ready'")?,1);
        assert!(c.execute("update import_positions set state='matched' where position=1",[]).is_err());
        c.execute("insert into jobs(public_id,account_id,kind,state,created_at_ms,updated_at_ms) values(randomblob(16),2,'playlist_import','queued',1,1)",[])?;
        c.execute("insert into jobs(id,public_id,account_id,kind,state,created_at_ms,updated_at_ms) values(90,randomblob(16),2,'download','queued',1,1)",[])?;
        c.execute("insert into downloads(account_id,job_id,video_id,stage) values(2,90,'abcdefghijk',NULL)",[])?;
        assert_eq!(recover_interrupted_jobs(c,200)?,2);
        assert_eq!(recover_interrupted_jobs(c,300)?,0);
        // An import waiting for its turn is paused too: what waits lives in memory.
        assert_eq!(count(c,"select count(*) from jobs where state='queued'")?,0);
        assert_eq!(count(c,"select count(*) from jobs where id=90 and state='error'")?,1);
        // An import is paused to be resumed, with its revision and last change untouched.
        assert_eq!(count(c,"select count(*) from jobs where id=1 and state='paused' and revision=0 and updated_at_ms=1")?,1);
        assert_eq!(count(c,"select count(*) from imports where job_id=1 and phase='interrupted'")?,1);
        assert_eq!(count(c,"select completed_at_ms from downloads where job_id=90")?,200);
        c.execute("delete from accounts where id=1",[])?;
        assert_eq!(count(c,"select count(*) from import_progress")?,0);
        assert_eq!(count(c,"select account_id from listens")?,2);
        assert_eq!(migrate::activation_blockers(c)?,(0,0));
        c.execute("insert into migration_issues(source_file,source_table,owner_form,row,reason) values('old','listens','unresolved','{}','owner')",[])?;
        assert_eq!(migrate::activation_blockers(c)?,(1,0));
        Ok(())
    })?.await
}

#[tokio::test]
async fn writer_backpressure_lock_panic_and_failed_write() -> Result<()> {
    let dir = tempdir()?;
    let s = Store::open(
        dir.path(),
        Config {
            queue_capacity: 1,
            ..config()
        },
    )?;
    let (release, gate) = mpsc::channel();
    let (entered, started) = tokio::sync::oneshot::channel();
    let first = s.facts.write(move |c| -> Result<()> {
        c.execute_batch(FIXTURE)?;
        entered.send(()).unwrap();
        gate.recv_timeout(Duration::from_secs(5)).unwrap();
        panic!("simulated write failure");
    })?;
    started.await.unwrap();
    let second = s
        .facts
        .write(|c| count(c, "SELECT count(*) FROM accounts"))?;
    assert!(matches!(s.facts.write(|_| Ok(())), Err(StoreError::Busy)));
    assert_eq!(
        s.facts
            .read(|c| count(c, "SELECT count(*) FROM accounts"))?
            .await?,
        0
    );
    release.send(()).unwrap();
    assert!(matches!(first.await, Err(StoreError::Panicked)));
    assert_eq!(second.await?, 0);
    let error = s
        .facts
        .write(|c| {
            c.execute_batch(FIXTURE)?;
            Err::<(), _>(StoreError::Closed)
        })?
        .await;
    assert!(error.is_err());
    let other = Connection::open(dir.path().join(REQUIEM.name))?;
    other.execute_batch("BEGIN IMMEDIATE")?;
    assert!(s.facts.write(|_| Ok(()))?.await.unwrap_err().is_busy());
    other.execute_batch("ROLLBACK")?;
    s.facts.write(|c| Ok(c.execute_batch(FIXTURE)?))?.await?;
    Ok(())
}

#[tokio::test]
async fn maintenance_preserves_facts_and_rolls_over_per_account() -> Result<()> {
    let d = tempdir()?;
    let s = Store::open(d.path(), config())?;
    s.facts.write(|c|{
        c.execute_batch(FIXTURE)?;
        c.execute_batch("
            INSERT INTO sessions VALUES(zeroblob(32),1,X'FF',1,0,1);
            INSERT INTO migration_issues(source_file,source_table,owner_form,row,reason,resolved_at_ms)
            VALUES('old','a','unresolved','{}','owner',1),('old','a','unresolved','{}','owner',NULL);
            UPDATE jobs SET finished_at_ms=1,state='done';
            INSERT INTO downloads(account_id,job_id,video_id,track_id) VALUES(1,1,'a',1);
            INSERT INTO recordings VALUES(1,NULL,'A',0),(2,NULL,'B',0);
            INSERT INTO recording_isrcs VALUES('ESA012600001',1,'tag'),('ESA012600001',1,'import');
            UPDATE tracks SET recording_id=1;
            INSERT INTO tracks(source,source_id,title,artist_credit,first_seen_at_ms) VALUES('youtube','orphan','title','artist',1);
            INSERT INTO artists(name) VALUES('orphan');
            INSERT INTO libraries VALUES(7,7,'Seven',1);
            INSERT INTO song_videos VALUES(7,'saved','Song','Artist');
            INSERT INTO video_artists VALUES('saved',0,'Artist','UC1'),('nobodys',0,'Artist','UC1'),
                ('video',0,'Artist','UC1');
            -- A listen's resolved report (#80) is kept; a report nothing names is not.
            INSERT INTO track_reports(id,digest,source,source_id,title,artist_credit,album)
            VALUES(2,randomblob(16),'youtube','video','Song','Artist',''),(3,randomblob(16),'youtube','video','Old','Artist','');
            UPDATE listens SET resolved_report_id=2 WHERE id=1;
            INSERT INTO recent_playlists VALUES (2,'local','other','other',0,NULL);
            WITH RECURSIVE seq(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM seq WHERE x<35)
            INSERT INTO recommendations(account_id,created_at_ms,value) SELECT 1,x,'{}' FROM seq;
            INSERT INTO recent_playlists SELECT 1,'local',id,'list',id,NULL FROM recommendations;
        ")?;
        assert_eq!(count(c,"select count(*) from recent_playlists")?,21);
        assert_eq!(count(c,"select count(*) from recommendations")?,30);
        Ok(())
    })?.await?;
    for _ in 0..2 {
        s.maintain(1_800_000_000_000).await?;
    }
    s.facts
        .read(|c| {
            for table in ["jobs", "imports", "artists", "sessions"] {
                assert_eq!(count(c, &format!("select count(*) from {table}"))?, 0);
            }
            for table in ["tracks", "recordings", "migration_issues"] {
                assert_eq!(count(c, &format!("select count(*) from {table}"))?, 1);
            }
            assert_eq!(
                c.query_row("select group_concat(id) from track_reports", [], |r| r
                    .get::<_, String>(
                    0
                ))?,
                "1,2"
            );
            assert_eq!(count(c, "select count(*) from recording_isrcs")?, 2);
            // Who a video credits is kept while somebody has a song from it, or heard it.
            assert_eq!(count(c, "select count(*) from video_artists")?, 2);
            assert_eq!(
                count(c, "select count(*) from downloads where job_id is null")?,
                1
            );
            assert_eq!(count(c, "select count(*) from listens")?, 2);
            Ok(())
        })?
        .await
}

#[tokio::test]
async fn cache_removes_expired_then_lru_and_returns_pages() -> Result<()> {
    let dir = tempdir()?;
    let budget = 220_000;
    let s = Store::open(
        dir.path(),
        Config {
            cache_bytes: budget,
            ..config()
        },
    )?;
    s.cache.write(|c|{
        c.execute_batch("
            INSERT INTO provider_answers VALUES('expired','p','cap',X'00',1,1,3,9999,1),
            ('negative','p','cap',NULL,1,2,9999,9999,0),
            ('stale','p','cap',X'00',1,2,9999,9999,1);
            WITH RECURSIVE seq(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM seq WHERE x<8)
            INSERT INTO provider_answers SELECT x,'p','cap',zeroblob(48000),1,500,500,x,48000 FROM seq;
        ")?;
        Ok(())
    })?.await?;
    s.maintain(100).await?;
    s.cache
        .read(|c| {
            assert_eq!(
                count(
                    c,
                    "SELECT count(*) FROM provider_answers WHERE key IN ('1','expired','negative')"
                )?,
                0
            );
            assert_eq!(
                count(
                    c,
                    "SELECT count(*) FROM provider_answers WHERE key IN ('8','stale')"
                )?,
                2
            );
            assert_eq!(count(c, "pragma freelist_count")?, 0);
            Ok(())
        })?
        .await?;
    drop(s);
    assert!(fs::metadata(dir.path().join(CACHE.name))?.len() <= budget);
    Ok(())
}

/// Artist photos (#51) outlive their date by two months, leave before anything else when the file is
/// too large, the least used first, and take nobody's identity with them.
#[tokio::test]
async fn artist_photos_expire_and_leave_first() -> Result<()> {
    let dir = tempdir()?;
    let s = Store::open(
        dir.path(),
        Config {
            cache_bytes: 330_000,
            ..config()
        },
    )?;
    let day: i64 = 24 * 3600 * 1000;
    let now = 100 * day;
    s.cache
        .write(move |c| {
            for (n, expires, used) in [
                (1, now - 61 * day, now),
                (2, now - 59 * day, now),
                (3, now + day, now - 3 * day),
                (4, now + day, now - 2 * day),
                (5, now + day, now - day),
            ] {
                let mbid = format!("{n:08}-0000-4000-8000-000000000000");
                let (key, size) = (vec![n as u8; 16], 60_000);
                c.execute(
                    "INSERT INTO artist_portraits(evidence,subject,expires_at_ms) VALUES(?,?,?)",
                    rusqlite::params![key, mbid, expires],
                )?;
                c.execute(
                    "INSERT INTO artist_photos(subject,token,image,small,expires_at_ms,used_at_ms)
                     VALUES(?1,?2,zeroblob(?3),X'00',?4,?5)",
                    rusqlite::params![mbid, key, size, expires, used],
                )?;
            }
            c.execute(
                "INSERT INTO provider_answers VALUES('kept','p','cap',X'00',1,?1,?1,1,1)",
                [now + day],
            )?;
            Ok(())
        })?
        .await?;
    s.maintain(now).await?;
    s.cache
        .read(|c| {
            let mut q = c.prepare(
                "SELECT CAST(substr(subject,1,8) AS INTEGER) FROM artist_photos ORDER BY 1",
            )?;
            let left = q.query_map([], |r| r.get(0))?;
            let left = left.collect::<rusqlite::Result<Vec<i64>>>()?;
            assert_eq!(left, [2, 4, 5], "expired and least used are gone");
            assert_eq!(count(c, "SELECT count(*) FROM artist_portraits")?, 4);
            assert_eq!(count(c, "SELECT count(*) FROM provider_answers")?, 1);
            Ok(())
        })?
        .await
}

#[tokio::test]
async fn supersession_and_expired_calendar_maintain_references() -> Result<()> {
    let dir = tempdir()?;
    let s = Store::open(dir.path(), config())?;
    s.facts.write(|c|{
        c.execute_batch(FIXTURE)?;
        for id in (1..=8).rev() {
            c.execute("INSERT INTO matches(id,account_id,origin_kind,origin_id,track_id,state,method,confidence,
                provenance,decided_at_ms,superseded_by) VALUES (?1,1,'file','original',1,'verified','user',1,'manual',?1,?2)",
                rusqlite::params![id,(id<8).then_some(id+1)])?;
        }
        c.execute_batch("INSERT INTO libraries VALUES (1,1,'lib',1);
            INSERT INTO library_tracks VALUES(1,1,1,5);")?;
        Ok(())
    })?.await?;
    s.cache.write(|c|{
        c.execute_batch("INSERT INTO releases(id,public_id,title,match_key,kind,credit,date,status,confidence,
                corroborated,first_seen_at_ms,last_seen_at_ms)
            VALUES(1,printf('%036d',1),'old','old','ep','artist','2020','confirmed',1,1,1,1),
            (2,printf('%036d',2),'newer','newer','ep','artist','2026','confirmed',1,1,1,1);
            INSERT INTO release_artists VALUES(1,printf('%036d',1),0,'main');
            INSERT INTO release_sources(provider,external_id,release_id,title,first_seen_at_ms,last_seen_at_ms)
            VALUES('musicBrainz','one',1,'old',1,1);")?;
        Ok(())
    })?.await?;
    s.maintain(1_800_000_000_000).await?;
    s.facts
        .read(|c| {
            assert_eq!(count(c, "select count(*) from matches")?, 6);
            assert_eq!(count(c, "select min(id) from matches")?, 3);
            assert_eq!(count(c, "select count(*) from library_tracks")?, 0);
            Ok(())
        })?
        .await?;
    s.cache
        .read(|c| {
            assert_eq!(count(c, "select id from releases")?, 2);
            assert_eq!(count(c, "select count(*) from release_sources")?, 0);
            assert_eq!(count(c, "select count(*) from release_artists")?, 0);
            Ok(())
        })?
        .await
}

#[tokio::test]
async fn preferences_cannot_silently_displace_an_older_favorite() -> Result<()> {
    let dir = tempdir()?;
    let s = Store::open(dir.path(), config())?;
    s.facts
        .write(|c| {
            c.execute_batch(FIXTURE)?;
            c.execute_batch(
                "WITH RECURSIVE seq(x) AS (VALUES(2) UNION ALL SELECT x+1 FROM seq WHERE x<5001)
            INSERT INTO tracks(id,source,source_id,title,artist_credit,first_seen_at_ms)
            SELECT x,'youtube',x,'track','artist',1 FROM seq;
            INSERT INTO track_preferences SELECT 1,id,1,1,0,1 FROM tracks WHERE id<=5000;",
            )?;
            assert!(
                c.execute("INSERT INTO track_preferences VALUES(1,5001,1,1,0,1)", [])
                    .is_err()
            );
            assert_eq!(count(c, "select count(*) from track_preferences")?, 5000);
            c.execute("INSERT INTO track_preferences VALUES(2,5001,1,1,0,1)", [])?;
            Ok(())
        })?
        .await
}

#[test]
fn personal_rows_written_before_reports_keep_their_track() -> Result<()> {
    let d = tempdir()?;
    let f = d.path().join(REQUIEM.name);
    let mut conn = Connection::open(&f)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    let v2 = Schema {
        steps: &REQUIEM.steps[..2],
        ..REQUIEM
    };
    migrate::migrate(&mut conn, &v2, &f)?;
    conn.execute_batch(
        "INSERT INTO accounts VALUES (1,'a','Alice','user','active',0,0);
        INSERT INTO tracks(id,source,source_id,title,artist_credit,album,duration_ms,first_seen_at_ms)
            VALUES(7,'youtube','video','Song','Artist','Album',180000,0),(8,'youtube','other','Other','B','',NULL,0);
        INSERT INTO track_preferences VALUES(1,7,1,4,5);
        INSERT INTO playlists VALUES(1,zeroblob(16),1,'list',1,0);
        INSERT INTO playlist_entries VALUES(1,0,zeroblob(16),7),(1,1,randomblob(16),8),(1,2,randomblob(16),7);",
    )?;
    migrate::migrate(&mut conn, &REQUIEM, &f)?;
    assert_eq!(count(&conn, "select count(*) from track_reports")?, 2);
    assert_eq!(
        count(
            &conn,
            "select count(*) from playlist_entries e join track_reports r on r.id=e.report_id
             join tracks t on t.id=e.track_id where r.source_id=t.source_id and r.title=t.title"
        )?,
        3
    );
    assert_eq!(
        count(
            &conn,
            "select rating from track_preferences p join track_reports r on r.id=p.report_id
             where r.duration_ms=180000 and r.album='Album'"
        )?,
        4
    );
    assert!(
        conn.execute("INSERT INTO track_preferences VALUES(1,8,99,1,0,1)", [])
            .is_err()
    );
    Ok(())
}

/// The songs saved before version 12 get the video they came from: single downloads that ended in a
/// file, and what an import downloaded into the library of its account.
#[test]
fn songs_saved_before_know_their_video() -> Result<()> {
    let d = tempdir()?;
    let f = d.path().join(REQUIEM.name);
    let mut conn = Connection::open(&f)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    let v11 = Schema {
        steps: &REQUIEM.steps[..11],
        ..REQUIEM
    };
    migrate::migrate(&mut conn, &v11, &f)?;
    conn.execute_batch(
        "INSERT INTO accounts VALUES (1,'a','Alice','user','active',0,0);
        INSERT INTO libraries VALUES(5,1,'Alice',1),(6,2,'Family',1);
        INSERT INTO account_libraries VALUES(1,5,'owner'),(1,6,'read');
        INSERT INTO tracks(id,source,source_id,title,artist_credit,first_seen_at_ms) VALUES
            (1,'youtube','chosen','Found','B',0),(2,'navidrome','n1','Kept','B',0);
        INSERT INTO track_reports(id,digest,source,source_id,title,artist_credit,album) VALUES
            (1,randomblob(16),'youtube','single','Single','A','Album'),(2,randomblob(16),'spotify','x','Wanted','B, C','');
        INSERT INTO jobs(id,public_id,account_id,kind,state,created_at_ms,updated_at_ms) VALUES
            (1,randomblob(16),1,'download','done',0,0),(2,randomblob(16),1,'download','error',0,0),
            (3,randomblob(16),1,'playlist_import','done',0,0);
        INSERT INTO downloads(account_id,job_id,library_id,video_id,report_id,file_path) VALUES
            (1,1,5,'single',1,'A/Single.m4a'),(1,2,5,'failed',1,NULL);
        INSERT INTO imports(job_id,source_kind,source_ref,source_name) VALUES(3,'spotify','p','List');
        INSERT INTO import_positions(job_id,position,report_id,state,track_id,selected_track_id,outcome,updated_at_ms) VALUES
            (3,0,2,'ready',2,1,'downloaded',0),(3,1,2,'ready',2,2,'existing',0),(3,2,2,'pending',NULL,1,NULL,0);",
    )?;
    migrate::migrate(&mut conn, &REQUIEM, &f)?;
    let known: String = conn.query_row(
        "SELECT group_concat(library_id||' '||video_id||' '||title||' - '||artist,'; ')
         FROM (SELECT * FROM song_videos ORDER BY video_id)",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(known, "5 chosen Wanted - B, C; 5 single Single - A");
    Ok(())
}
