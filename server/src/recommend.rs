//! The account's history as the recommendation engine reads it (#87). Only this account's
//! listens and marks are read; the engine sees them for one request and keeps nothing.
//!
//! Navidrome favourites and ratings stay in Navidrome: the routes that use the engine (#88,
//! #63) add them as marks after asking Navidrome with the person's own session.

use requiem_engine::{Mark, Reported, Taste};
use rusqlite::Connection;
use std::collections::HashMap;

// Called by the routes of #88 and #63, which are not ported yet.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn taste(c: &Connection, account: i64, now_ms: i64) -> rusqlite::Result<Taste> {
    // Plays as (report, time); each report's text is read once. The report is the one resolved
    // when the listen arrived, as the summaries read it (#80).
    let mut plays = c.prepare_cached(
        "SELECT coalesce(resolved_report_id, report_id), played_at_ms FROM listens WHERE account_id = ?",
    )?;
    let mut index: HashMap<i64, usize> = HashMap::new();
    let plays: Vec<(usize, i64)> = plays
        .query_map([account], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?
        .map(|row| {
            row.map(|(report, at)| {
                let next = index.len();
                (*index.entry(report).or_insert(next), at)
            })
        })
        .collect::<rusqlite::Result<_>>()?;
    let mut ids: Vec<(i64, usize)> = index.into_iter().collect();
    ids.sort_unstable_by_key(|(_, n)| *n);
    let mut report = c.prepare_cached(
        "SELECT title, artist_credit, artist_mbids, recording_mbid FROM track_reports WHERE id = ?",
    )?;
    let reports: Vec<Reported> = ids
        .iter()
        .map(|(id, _)| {
            report.query_row([id], |r| {
                let mbids: String = r.get(2)?;
                Ok(Reported {
                    title: r.get(0)?,
                    credit: r.get(1)?,
                    artist_mbids: serde_json::from_str(&mbids).unwrap_or_default(),
                    recording: r.get(3)?,
                })
            })
        })
        .collect::<rusqlite::Result<_>>()?;
    let mut marks = c.prepare_cached(
        "SELECT r.title, r.artist_credit, r.recording_mbid, p.favorite, p.rating
         FROM track_preferences p JOIN track_reports r ON r.id = p.report_id
         WHERE p.account_id = ? AND (p.favorite = 1 OR p.rating > 0)",
    )?;
    let marks: Vec<Mark> = marks
        .query_map([account], |r| {
            Ok(Mark {
                title: r.get(0)?,
                credit: r.get(1)?,
                recording: r.get(2)?,
                favorite: r.get::<_, i64>(3)? == 1,
                rating: r.get::<_, i64>(4)?.clamp(0, 5) as u8,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Taste::from_plays(&reports, &plays, &marks, now_ms))
}

#[cfg(test)]
mod tests;
