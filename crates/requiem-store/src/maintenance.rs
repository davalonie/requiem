//! Write-side housekeeping. The schedule survives restarts. A failed pass does not advance its clock.
use crate::{Result, Store};
use rusqlite::{Connection, TransactionBehavior, params};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

fn due(c: &Connection, task: &str, now: i64, interval: i64) -> Result<bool> {
    Ok(c.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM maintenance_runs WHERE task=?1
        AND last_run_at_ms > ?2 AND last_run_at_ms <= ?3)",
        params![task, now.saturating_sub(interval), now],
        |r| r.get(0),
    )?)
}

fn record(c: &Connection, task: &str, now: i64, rows: usize) -> Result<()> {
    c.execute(
        "INSERT OR REPLACE INTO maintenance_runs VALUES (?1,?2,?3)",
        params![task, now, rows as i64],
    )?;
    Ok(())
}

fn prune_facts(c: &Connection, now: i64) -> Result<()> {
    if due(c, "sessions", now, HOUR)? {
        let n = c.execute("DELETE FROM sessions WHERE expires_at_ms <= ?", [now])?;
        record(c, "sessions", now, n)?;
    }
    if due(c, "retention", now, DAY)? {
        let cutoff = now.saturating_sub(90 * DAY);
        let mut n = c.execute(
            "DELETE FROM migration_issues WHERE resolved_at_ms <= ?",
            [cutoff],
        )?;
        n+=c.execute("DELETE FROM jobs WHERE state IN ('done','cancelled','error') AND finished_at_ms <= ?
            AND NOT EXISTS (SELECT 1 FROM imports i JOIN jobs j ON i.job_id=j.id
                WHERE i.batch_job_id=jobs.id AND j.state IN ('queued','running','paused','review'))",[cutoff])?;
        n += c.execute(
            "DELETE FROM library_tracks WHERE gone_at_ms <= ?",
            [now.saturating_sub(30 * DAY)],
        )?;
        // Never expire a current decision. Supersession points forward to its replacement.
        n+=c.execute("DELETE FROM matches WHERE id IN (
            SELECT id FROM (SELECT id, row_number() OVER (
              PARTITION BY account_id,library_id,origin_kind,origin_id ORDER BY decided_at_ms DESC,id DESC
            ) AS n FROM matches WHERE superseded_by IS NOT NULL) WHERE n>5)",[])?;
        record(c, "retention", now, n)?;
    }
    if due(c, "orphaned", now, 7 * DAY)? {
        let mut n = c.execute(
            "DELETE FROM track_reports
            WHERE NOT EXISTS (SELECT 1 FROM listens WHERE report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM listens WHERE resolved_report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM import_positions WHERE report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM inbox_items WHERE report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM track_preferences WHERE report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM playlist_entries WHERE report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM downloads WHERE report_id=track_reports.id)
            AND NOT EXISTS (SELECT 1 FROM generated_entries WHERE report_id=track_reports.id)",
            [],
        )?;
        n += c.execute(
            "DELETE FROM tracks
            WHERE NOT EXISTS (SELECT 1 FROM listens WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM matches WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM playlist_entries WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM track_preferences WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM library_tracks WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM import_positions WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM import_positions WHERE selected_track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM import_candidates WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM inbox_items WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM downloads WHERE track_id=tracks.id)
            AND NOT EXISTS (SELECT 1 FROM generated_entries WHERE track_id=tracks.id)",
            [],
        )?;
        n += c.execute(
            "DELETE FROM recordings WHERE NOT EXISTS (
            SELECT 1 FROM tracks WHERE recording_id=recordings.id)
            AND NOT EXISTS (SELECT 1 FROM track_reports WHERE recording_mbid=recordings.mbid)",
            [],
        )?;
        n += c.execute(
            "DELETE FROM video_artists
            WHERE NOT EXISTS (SELECT 1 FROM song_videos WHERE video_id=video_artists.video_id)
            AND video_id NOT IN (SELECT source_id FROM track_reports WHERE source='youtube')",
            [],
        )?;
        n+=c.execute("DELETE FROM artists WHERE NOT EXISTS (SELECT 1 FROM track_artists WHERE artist_id=artists.id)
            AND NOT EXISTS (SELECT 1 FROM recording_artists WHERE artist_id=artists.id)
            AND NOT EXISTS (SELECT 1 FROM calendar_artists WHERE artist_mbid=artists.mbid)",[])?;
        record(c, "orphaned", now, n)?;
    }
    Ok(())
}

/// Physical size of the main file after reclaiming free pages. The WAL has its own lifecycle.
fn live_bytes(c: &Connection) -> Result<u64> {
    Ok(c.query_row(
        "SELECT (page_count-freelist_count)*page_size
        FROM pragma_page_count,pragma_freelist_count,pragma_page_size",
        [],
        |r| r.get::<_, i64>(0).map(|n| n as u64),
    )?)
}

/// Artist photos kept, the last used ones: about 55 KB each. As many as the server looks for in one
/// go.
const PHOTOS: i64 = 3000;

fn prune_cache(c: &mut Connection, now: i64, budget: u64) -> Result<()> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if due(&tx, "expiry", now, DAY)? {
        let mut n = tx.execute(
            "DELETE FROM provider_answers WHERE stale_until_ms<=?1
            OR (value IS NULL AND expires_at_ms<=?1)",
            [now],
        )?;
        n+=tx.execute("DELETE FROM releases WHERE last_seen_at_ms <= ?1
            AND coalesce(date(substr(date || '-01-01',1,10)), date(first_seen_at_ms/1000,'unixepoch'))
                < date(?2/1000,'unixepoch','-2 years')
            AND NOT EXISTS (SELECT 1 FROM release_sources WHERE release_id=releases.id AND last_seen_at_ms>?1)",
            params![now.saturating_sub(365*DAY),now])?;
        // A photo is shown for two months after it should have been looked at again, then forgotten.
        n += tx.execute(
            "DELETE FROM artist_portraits WHERE expires_at_ms<=?",
            [now.saturating_sub(60 * DAY)],
        )?;
        n += tx.execute(
            "DELETE FROM artist_photos WHERE expires_at_ms<=?1 OR subject IN
                (SELECT subject FROM artist_photos WHERE image IS NOT NULL
                 ORDER BY used_at_ms DESC LIMIT -1 OFFSET ?2)",
            params![now.saturating_sub(60 * DAY), PHOTOS],
        )?;
        record(&tx, "expiry", now, n)?;
    }
    // Count actual pages, including indexes, rather than trusting a provider's length field.
    // The remaining catalogue can also be rebuilt if it alone exceeds the disk budget.
    let mut removed = 0;
    for sql in [
        "DELETE FROM artist_photos WHERE subject IN (SELECT subject FROM artist_photos ORDER BY used_at_ms LIMIT ?)",
        "DELETE FROM provider_answers WHERE key IN (SELECT key FROM provider_answers ORDER BY used_at_ms,key LIMIT ?)",
        "DELETE FROM releases WHERE id IN (SELECT id FROM releases ORDER BY last_seen_at_ms,id LIMIT ?)",
        "DELETE FROM artist_links WHERE (artist_mbid,provider,storefront,external_id) IN
            (SELECT artist_mbid,provider,storefront,external_id FROM artist_links ORDER BY checked_at_ms LIMIT ?)",
        "DELETE FROM calendar_refresh WHERE artist_mbid IN (SELECT artist_mbid FROM calendar_refresh ORDER BY next_at_ms LIMIT ?)",
    ] {
        loop {
            let size=live_bytes(&tx)?;
            if size <= budget { break; }
            let batch=((size-budget)/65536).clamp(1,128);
            let n=tx.execute(sql,[batch as i64])?;
            if n==0 {break}
            removed+=n;
        }
    }
    if removed > 0 {
        record(&tx, "budget", now, removed)?;
    }
    tx.commit()?;
    // Consume every row of this pragma. SQLite returns one per reclaimed page.
    let mut vacuum = c.prepare("PRAGMA incremental_vacuum")?;
    let mut pages = vacuum.query([])?;
    while pages.next()?.is_some() {}
    Ok(())
}

impl Store {
    /// Call hourly. Queuing is subject to the same backpressure as a request.
    pub async fn maintain(&self, now: i64) -> Result<()> {
        self.facts
            .write(move |conn| prune_facts(conn, now))?
            .await?;
        let limit = self.cache_bytes;
        self.cache
            .maintain(move |conn| prune_cache(conn, now, limit))?
            .await
    }
}
