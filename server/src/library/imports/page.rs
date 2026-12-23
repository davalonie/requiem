//! What the web shows of an import (0.X `_result` and `_progress`). A screen asks for it every
//! second or two while thousands of positions change, so the stored JSON goes out as it is stored:
//! nothing is read into a tree and written again.
use super::*;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

/// How many positions are in each state, with how they got there and whether their song waits in the
/// manual inbox.
pub(super) struct Tally(Vec<(String, Option<String>, bool, usize)>);

impl Tally {
    pub(super) fn read(c: &rusqlite::Connection, job: i64) -> rusqlite::Result<Self> {
        let mut q = c.prepare_cached(
            "SELECT state,outcome,
              state='skipped' AND json_valid(detail)
               AND COALESCE(json_type(detail,'$.manual_pending')='true',0),
              COUNT(*) FROM import_positions WHERE job_id=? GROUP BY 1,2,3",
        )?;
        let rows = q.query_map([job], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, i64>(3)? as usize,
            ))
        })?;
        Ok(Self(rows.collect::<rusqlite::Result<_>>()?))
    }

    pub(super) fn of(items: &[Item]) -> Self {
        let row = |i: &Item| {
            let inbox = i.detail.get("manual_pending") == Some(&json!(true));
            (i.state.clone(), i.outcome.clone(), inbox, 1)
        };
        Self(items.iter().map(row).collect())
    }

    pub(super) fn total(&self) -> usize {
        self.0.iter().map(|row| row.3).sum()
    }

    pub(super) fn count(&self, states: &[&str]) -> usize {
        let of = |row: &&(String, Option<String>, bool, usize)| states.contains(&row.0.as_str());
        self.0.iter().filter(of).map(|row| row.3).sum()
    }

    fn outcome(&self, outcome: &str) -> usize {
        let of = |row: &&(String, Option<String>, bool, usize)| row.1.as_deref() == Some(outcome);
        self.0.iter().filter(of).map(|row| row.3).sum()
    }

    /// Omitted by an older version, without a place in the inbox.
    fn legacy(&self) -> usize {
        let of = |row: &&(String, Option<String>, bool, usize)| row.0 == "skipped" && !row.2;
        self.0.iter().filter(of).map(|row| row.3).sum()
    }

    fn errors(&self) -> usize {
        self.count(&["not_found", "download_failed", "search_failed"])
    }

    fn failed(&self) -> usize {
        self.errors() + self.count(&["review"])
    }

    /// Counts of 0.X `_progress`: disjoint processing states. Stored audio waiting for Navidrome is
    /// not a failure.
    fn progress(&self, out: &mut Map<String, Value>) {
        let settled = [
            "ready",
            "indexing",
            "review",
            "not_found",
            "download_failed",
            "search_failed",
            "skipped",
            "source_unavailable",
        ];
        for (key, count) in [
            ("current", self.count(&settled)),
            ("downloaded", self.outcome("downloaded")),
            ("existing", self.outcome("existing")),
            ("failed", self.failed()),
            ("needsReview", self.count(&["review"])),
            ("errors", self.errors()),
            ("ready", self.count(&["ready"])),
            ("indexing", self.count(&["indexing"])),
            ("queued", self.count(&["pending"])),
            ("inProgress", self.count(&["searching", "downloading"])),
            ("skipped", self.count(&["skipped"])),
            ("legacySkipped", self.legacy()),
            ("unavailable", self.count(&["source_unavailable"])),
        ] {
            out.insert(key.into(), json!(count));
        }
    }

    /// The phase a finished import shows (an older saved phase may say review only because it was
    /// indexing).
    pub(super) fn finished_phase(&self, info: &Map<String, Value>) -> &'static str {
        if self.failed() > 0 {
            "review"
        } else if self.count(&["indexing"]) > 0 {
            "indexing_pending"
        } else if info.get("source_complete") != Some(&json!(true)) {
            "source_partial"
        } else {
            "complete"
        }
    }
}

/// 0.X `_result` without the positions: an import in the list.
pub(super) fn summary(imports: &Imports, job: &Job, tally: &Tally) -> Map<String, Value> {
    let run = imports.get(job.id);
    let total = tally.total();
    let complete = job.source_info.get("source_complete") == Some(&json!(true));
    let pending = job.state != "done"
        || job.error.as_deref().is_some_and(|e| !e.is_empty())
        || !complete
        || tally.count(&["ready", "skipped"]) != total
        || tally.legacy() > 0;
    let phase = if job.state == "done" {
        tally.finished_phase(&job.source_info)
    } else {
        job.phase.as_str()
    };
    let not_retrieved = match job.source_info.get("source_total") {
        Some(Value::Number(t)) => json!((t.as_u64().unwrap_or(0) as usize).saturating_sub(total)),
        _ => Value::Null,
    };
    let running = job.state == "running";
    let accepting = !running
        || run.as_ref().is_some_and(|r| {
            r.accepting.load(Ordering::SeqCst) && !r.cancelled.load(Ordering::SeqCst)
        });
    let status = if job.state == "paused" {
        "error"
    } else {
        job.state.as_str()
    };
    let mut out = Map::new();
    let mut put = |key: &str, value: Value| out.insert(key.into(), value);
    put("importId", json!(downloads::public_text(&job.public)));
    put("name", json!(job.name));
    put("status", json!(status));
    put("resumeAvailable", json!(job.state == "paused"));
    // Only for a saved choice that waits its turn: for this person's other import or the server.
    if job.state == "queued" {
        let what = match imports.full(job.account, job.id) {
            Some(Full::Account) => "account",
            _ => "server",
        };
        put("waitingFor", json!(what));
    }
    put("hasPendingWork", json!(pending));
    put("total", json!(total));
    put("sourceInfo", Value::Object(job.source_info.clone()));
    put("notRetrieved", not_retrieved);
    put("playlistId", json!(job.playlist));
    put("error", json!(job.error));
    put("acceptingDecisions", json!(accepting));
    put("manualInboxAvailable", json!(true));
    put("revision", json!(job.revision));
    put("phase", json!(phase));
    put("timings", Value::Object(job.timings.clone()));
    tally.progress(&mut out);
    out
}

/// An import with its positions, read in one go.
pub(super) struct Shown {
    job: Job,
    tally: Tally,
    /// JSON lists, without their brackets.
    failures: String,
    items: String,
}

fn object(text: &str) -> &str {
    let valid =
        text.trim_start().starts_with('{') && serde_json::from_str::<&RawValue>(text).is_ok();
    if valid { text } else { "{}" }
}

fn next(list: &mut String) {
    if !list.is_empty() {
        list.push(',');
    }
}

impl Shown {
    pub(super) fn read(c: &rusqlite::Connection, job: Job) -> requiem_store::Result<Self> {
        let tally = Tally::read(c, job.id)?;
        let (mut failures, mut items) = (String::new(), String::new());
        let mut q = c.prepare_cached(
            "SELECT position,evidence FROM import_candidates WHERE job_id=? ORDER BY position,rank",
        )?;
        let mut evidence = q
            .query_map([job.id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .peekable();
        let mut q = c.prepare_cached(
            "SELECT p.position,p.source_track,p.state,t.source_id,p.outcome,p.reason,p.review_order,
             p.revision,p.detail FROM import_positions p
             LEFT JOIN tracks t ON t.id=p.track_id WHERE p.job_id=? ORDER BY p.position",
        )?;
        let mut rows = q.query([job.id])?;
        while let Some(r) = rows.next()? {
            let position: i64 = r.get(0)?;
            let (source, state): (String, String) = (r.get(1)?, r.get(2)?);
            let (order, revision): (i64, i64) = (r.get(6)?, r.get(7)?);
            let detail: String = r.get(8)?;
            let mut candidates = String::new();
            while let Some(row) =
                evidence.next_if(|row| row.as_ref().map_or(true, |(of, _)| *of <= position))
            {
                let (of, text) = row?;
                if of == position {
                    next(&mut candidates);
                    let valid = serde_json::from_str::<&RawValue>(&text).is_ok();
                    candidates.push_str(if valid { &text } else { "null" });
                }
            }
            let track = object(&source);
            if FAILED.contains(&state.as_str()) {
                let track: Map<String, Value> = serde_json::from_str(track).unwrap_or_default();
                let text = |key: &str| source_text(track.get(key).unwrap_or(&Value::Null));
                next(&mut failures);
                let line = format!("{} - {} — {state}", text("artist"), text("title"));
                failures.push_str(&json!(line).to_string());
            }
            let fixed = [
                ("track", track.to_owned()),
                ("state", json!(state).to_string()),
                ("candidates", format!("[{candidates}]")),
                ("song_id", json!(r.get::<_, Option<String>>(3)?).to_string()),
                ("outcome", json!(r.get::<_, Option<String>>(4)?).to_string()),
                ("reason", json!(r.get::<_, Option<String>>(5)?).to_string()),
                ("choice_revision", revision.to_string()),
                ("choiceRevision", revision.to_string()),
                ("review_order", order.to_string()),
                ("reviewOrder", order.to_string()),
            ];
            let mut rest: BTreeMap<String, &RawValue> =
                serde_json::from_str(&detail).unwrap_or_default();
            next(&mut items);
            items.push('{');
            for (key, value) in &fixed {
                rest.remove(*key);
                items.push_str(&format!("\"{key}\":{value},"));
            }
            for (key, otherwise) in [("selected", "null"), ("timings", "{}")] {
                let value = rest.remove(key).map_or(otherwise, RawValue::get);
                items.push_str(&format!("\"{key}\":{value},"));
            }
            for (key, value) in rest.iter().filter(|(key, _)| *key != "manualPending") {
                items.push_str(&format!("{}:{},", json!(key), value.get()));
            }
            let pending = rest.get("manual_pending").map_or("false", |v| v.get());
            items.push_str(&format!("\"manualPending\":{pending}}}"));
        }
        Ok(Self {
            job,
            tally,
            failures,
            items,
        })
    }

    pub(super) fn answer(self, imports: &Imports) -> Page {
        let mut out = Value::Object(summary(imports, &self.job, &self.tally)).to_string();
        out.pop();
        out.reserve_exact(self.failures.len() + self.items.len() + 32);
        out.push_str(",\"failures\":[");
        out.push_str(&self.failures);
        out.push_str("],\"items\":[");
        out.push_str(&self.items);
        out.push_str("]}");
        Page(out)
    }
}

/// JSON written already.
pub(super) struct Page(String);

impl IntoResponse for Page {
    fn into_response(self) -> Response {
        ([(CONTENT_TYPE, "application/json")], self.0).into_response()
    }
}
