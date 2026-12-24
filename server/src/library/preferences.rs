//! Favourites and ratings of tracks outside Navidrome (#78). Navidrome keeps its own; these are
//! private to the account and are signals for the engine (#87).
use super::*;
use crate::catalog::{self, Source, Track};

const LIMIT: i64 = 5000;

#[derive(Deserialize)]
pub(super) struct Preference {
    track: Track,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    rating: u8,
}

pub(super) async fn list(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let items = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare(
                "SELECT report_id,favorite,rating FROM track_preferences WHERE account_id=?
                 ORDER BY updated_at_ms DESC LIMIT 5000",
            )?;
            let rows = q
                .query_map([p.id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, u8>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut items = Vec::with_capacity(rows.len());
            for (report, favorite, rating) in rows {
                if let Some(track) = catalog::report(c, report)? {
                    items.push(json!({"track":track,"favorite":favorite,"rating":rating}));
                }
            }
            Ok(items)
        })?
        .await?;
    Ok(Json(json!({ "items": items })))
}

pub(super) async fn set(
    State(s): State<App>,
    headers: HeaderMap,
    Json(body): Json<Preference>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    if body.rating > 5 {
        return Err(invalid());
    }
    if body.track.source == Source::Navidrome {
        return Err(
            ApiError::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidCommand)
                .detail("use native library favorites and rating"),
        );
    }
    let value = json!({"track":body.track,"favorite":body.favorite,"rating":body.rating});
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let source = body.track.source.as_str();
            if !body.favorite && body.rating == 0 {
                c.execute(
                    "DELETE FROM track_preferences WHERE account_id=? AND track_id=
                     (SELECT id FROM tracks WHERE source=? AND source_id=?)",
                    params![p.id, source, body.track.source_id],
                )?;
                return Ok(Ok(()));
            }
            let (count, exists): (i64, bool) = c.query_row(
                "SELECT count(*), coalesce(sum(t.source=? AND t.source_id=?),0)>0
                 FROM track_preferences p JOIN tracks t ON t.id=p.track_id WHERE p.account_id=?",
                params![source, body.track.source_id, p.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if count >= LIMIT && !exists {
                return Ok(Err(ApiError::new(
                    StatusCode::CONFLICT,
                    ErrorCode::InvalidCommand,
                )
                .detail("preference storage limit reached")));
            }
            let now = now_ms();
            let (track, report) = catalog::intern(c, &body.track, now)?;
            c.execute(
                "INSERT INTO track_preferences(account_id,track_id,report_id,favorite,rating,updated_at_ms)
                 VALUES(?,?,?,?,?,?) ON CONFLICT(account_id,track_id) DO UPDATE SET
                 report_id=excluded.report_id,favorite=excluded.favorite,rating=excluded.rating,
                 updated_at_ms=excluded.updated_at_ms",
                params![p.id, track, report, body.favorite, body.rating, now],
            )?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(value))
}
