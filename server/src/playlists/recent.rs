//! `/api/recent-playlists`: the playlists this person played last, for the home screen.
use super::*;
use crate::catalog;
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use requiem_store::now_ms;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;

/// The name 0.X gave the weekly generated playlist.
const WEEKLY_NAME: &str = "Requiem semanal";
/// The home screen shows at most this many; the store keeps twenty (`trim_recents`).
const SHOWN: i64 = 12;

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Local,
    Mixed,
    Generated,
}
impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Local => "local",
            Kind::Mixed => "mixed",
            Kind::Generated => "generated",
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Played {
    kind: Kind,
    id: String,
}

/// A generated playlist's name and artwork references (#81 builds them).
fn generated(
    c: &Connection,
    account: i64,
    key: &str,
) -> requiem_store::Result<Option<(String, Vec<Value>)>> {
    let Some(name) = c
        .query_row(
            "SELECT name FROM generated_playlists WHERE account_id=? AND key=?",
            params![account, key],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut q = c.prepare_cached(
        "SELECT t.source,t.source_id FROM generated_entries g JOIN tracks t ON t.id=g.track_id
         WHERE g.account_id=? AND g.key=? ORDER BY g.position",
    )?;
    let mut seen = std::collections::HashSet::new();
    let mut covers = Vec::new();
    let mut rows = q.query(params![account, key])?;
    while let Some(r) = rows.next()? {
        let (source, id): (String, String) = (r.get(0)?, r.get(1)?);
        if seen.insert((source.clone(), id.clone())) {
            covers.push(json!({"source": source, "source_id": id, "cover": null}));
            if covers.len() == 4 {
                break;
            }
        }
    }
    let name = if key == "weekly" {
        WEEKLY_NAME.to_owned()
    } else {
        name
    };
    Ok(Some((name, covers)))
}

pub(super) async fn remember(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: Played = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if !(1..=128).contains(&body.id.chars().count()) {
        return Err(invalid());
    }
    let account = p.id;
    let (name, cover) = match body.kind {
        Kind::Local => {
            let playlist = owned(&s, &p, &grant, &body.id).await?;
            (
                playlist["name"].as_str().unwrap_or_default().to_owned(),
                playlist["coverArt"].as_str().map(str::to_owned),
            )
        }
        Kind::Mixed => {
            let key = catalog::normalize_uuid(&body.id).ok_or_else(not_found)?;
            let saved = s
                .store
                .facts
                .read(move |c| mixed::read(c, account, &key))?
                .await?
                .ok_or_else(not_found)?;
            (saved.name.clone(), saved.cover_art().map(str::to_owned))
        }
        Kind::Generated => {
            let key = body.id.clone();
            let (name, _) = s
                .store
                .facts
                .read(move |c| generated(c, account, &key))?
                .await?
                .ok_or_else(not_found)?;
            (name, None)
        }
    };
    let reference = match body.kind {
        Kind::Mixed => catalog::normalize_uuid(&body.id).unwrap_or(body.id),
        _ => body.id,
    };
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            c.execute(
                "INSERT INTO recent_playlists(account_id,kind,ref,name,played_at_ms,cover_art) VALUES(?,?,?,?,?,?)
                 ON CONFLICT(account_id,kind,ref) DO UPDATE SET
                 name=excluded.name,played_at_ms=excluded.played_at_ms,cover_art=excluded.cover_art",
                params![p.id, body.kind.as_str(), reference, name, now_ms(), cover],
            )?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct Filter {
    #[serde(default)]
    kinds: String,
}

pub(super) async fn list(
    State(s): State<App>,
    headers: HeaderMap,
    Query(q): Query<Filter>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    // Android 0.2.0 only knows local and mixed playlists; newer clients ask for generated ones.
    let generated_too = headers
        .get("x-music-client")
        .is_some_and(|v| v.as_bytes() == b"web")
        || q.kinds == "generated";
    let playlists = s
        .store
        .facts
        .read(move |c| {
            let mut q = c.prepare_cached(
                "SELECT kind,ref,name,cover_art,played_at_ms FROM recent_playlists
                 WHERE account_id=? ORDER BY played_at_ms DESC, kind, ref LIMIT ?",
            )?;
            let rows: Vec<(String, String, String, Option<String>, i64)> = q
                .query_map(params![p.id, SHOWN], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut out = Vec::new();
            for (kind, id, name, cover, played) in rows {
                let mut entry = json!({"kind": kind, "id": id, "name": name, "coverArt": cover,
                                       "played_at": played as f64 / 1000.0});
                // Names and artwork come from the playlist as it is now; one deleted since is not offered.
                match kind.as_str() {
                    "mixed" => {
                        let Some(current) = mixed::read(c, p.id, &id)? else { continue };
                        entry["name"] = json!(current.name);
                        entry["covers"] = json!(current.cover_refs());
                        if let Some(custom) = current.cover_art() {
                            entry["coverArt"] = json!(custom);
                        }
                    }
                    "generated" => {
                        if !generated_too {
                            continue;
                        }
                        let Some((name, covers)) = generated(c, p.id, &id)? else { continue };
                        entry["name"] = json!(name);
                        entry["covers"] = json!(covers);
                    }
                    _ => {
                        if let Some(custom) = c
                            .query_row(
                                "SELECT token FROM playlist_covers WHERE kind='local' AND playlist_ref=?",
                                [&id],
                                |r| r.get::<_, Vec<u8>>(0),
                            )
                            .optional()?
                        {
                            entry["coverArt"] = json!(library::cover_name(&custom));
                        }
                    }
                }
                out.push(entry);
            }
            Ok(out)
        })?
        .await?;
    Ok(Json(json!({ "playlists": playlists })))
}
