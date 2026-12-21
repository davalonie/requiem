//! The manual inbox (0.X `homelab/manual_inbox.py`): songs the person skipped in an import, kept
//! as private references to find by hand. They outlive the import and never touch a playlist.
use super::*;

/// 0.X `enqueue_omitted`: called only for an explicit skip, in the import's own save. A position
/// is queued once.
pub(crate) fn enqueue(
    c: &rusqlite::Connection,
    job: &Job,
    item: &Item,
    public: [u8; 16],
) -> requiem_store::Result<()> {
    let track: Map<String, Value> = ["title", "artist", "album", "duration"]
        .iter()
        .map(|k| {
            (
                (*k).to_owned(),
                item.track.get(*k).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    let report = super::intern_source(c, &item.track)?;
    c.execute(
        "INSERT INTO inbox_items(public_id,account_id,origin_job_id,origin_position,report_id,state,
         revision,updated_at_ms,origin_name,origin_public,source_track)
         VALUES(?,?,?,?,?,'pending',0,?,?,?,?)
         ON CONFLICT(account_id,origin_job_id,origin_position) DO NOTHING",
        params![
            public.as_slice(),
            job.account,
            job.id,
            item.position,
            report,
            now_ms(),
            job.name,
            job.public.as_slice(),
            Value::Object(track).to_string()
        ],
    )?;
    Ok(())
}

/// GET /api/manual-inbox
pub(crate) async fn inbox_list(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    still_valid(&s, &p).await?;
    let account = p.id;
    let items = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare(
                "SELECT i.public_id,i.source_track,i.origin_name,i.origin_public,i.origin_position,
                 i.state,t.source_id,i.revision,i.error FROM inbox_items i
                 LEFT JOIN tracks t ON t.id=i.track_id
                 WHERE i.account_id=? AND i.state<>'discarded'
                 ORDER BY i.updated_at_ms DESC, i.id DESC",
            )?;
            let rows = q
                .query_map([account], |r| {
                    let public: Vec<u8> = r.get(0)?;
                    let origin: Option<Vec<u8>> = r.get(3)?;
                    let state: String = r.get(5)?;
                    Ok(json!({
                        "id": downloads::public_text(&public),
                        "track": serde_json::from_str::<Value>(&r.get::<_, String>(1)?)
                            .unwrap_or(Value::Null),
                        "originName": r.get::<_, String>(2)?,
                        "originImportId": origin.map(|o| downloads::public_text(&o)),
                        "originIndex": r.get::<_, Option<i64>>(4)?,
                        "status": if state == "ready" { "saved" } else { "pending" },
                        "songId": r.get::<_, Option<String>>(6)?,
                        "revision": r.get::<_, i64>(7)?,
                        "error": r.get::<_, Option<String>>(8)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<Value>>>()?;
            Ok(rows)
        })?
        .await?;
    Ok(Json(json!({ "items": items })))
}

/// DELETE /api/manual-inbox/{id}: forget a reference; the audio and playlists stay.
pub(crate) async fn inbox_remove(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let body: Revision = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if body.revision < 0 {
        return Err(invalid());
    }
    still_valid(&s, &p).await?;
    let missing = || not_found("pending reference not found");
    let public = downloads::parse_public(&ident).ok_or_else(missing)?;
    let account = p.id;
    let outcome = s
        .store
        .facts
        .write(move |c| {
            let revision: Option<i64> = c
                .query_row(
                    "SELECT revision FROM inbox_items WHERE public_id=? AND account_id=?
                     AND state<>'discarded'",
                    params![public.as_slice(), account],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(revision) = revision else {
                return Ok(Err(false));
            };
            if revision != body.revision {
                return Ok(Err(true));
            }
            c.execute(
                "DELETE FROM inbox_items WHERE public_id=? AND account_id=? AND revision=?",
                params![public.as_slice(), account, revision],
            )?;
            Ok(Ok(()))
        })?
        .await?;
    match outcome {
        Ok(()) => Ok(Json(json!({ "deleted": true }))),
        Err(false) => Err(missing()),
        Err(true) => Err(conflict(
            "pending reference changed; reload before continuing",
        )),
    }
}
