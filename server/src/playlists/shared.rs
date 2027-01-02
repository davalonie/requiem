//! Playlists shared between people: who has one, adding somebody and leaving it.
//!
//! A shared playlist is one mixed playlist that several people have. Everyone may do everything:
//! edit it, rename it and add more people. «Delete» only takes it away from whoever asks; the
//! playlist goes with the last person. Its songs reach everyone's library in the background
//! ([`library::shared`]).
use super::*;
use crate::catalog;
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use requiem_store::now_ms;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;

/// People who can have a shared playlist: active, with a library of their own.
const PEOPLE: &str = "SELECT a.id,a.username FROM accounts a WHERE a.state='active'
     AND EXISTS(SELECT 1 FROM account_libraries o JOIN libraries l ON l.id=o.library_id
         WHERE o.account_id=a.id AND o.access='owner' AND l.managed=1)";

/// The row of a playlist this account has, its own or shared with it.
pub(super) fn visible(
    c: &Connection,
    account: i64,
    key: &str,
) -> requiem_store::Result<Option<i64>> {
    Ok(c.query_row(
        "SELECT id FROM playlists p WHERE public_id=?1 AND (account_id=?2 OR EXISTS(
             SELECT 1 FROM playlist_members m WHERE m.playlist_id=p.id AND m.account_id=?2))",
        params![&uuid_bytes(key)[..], account],
        |r| r.get(0),
    )
    .optional()?)
}

/// Who else has the playlist, by name. Empty when it is not shared.
pub(super) fn others(
    c: &Connection,
    playlist: i64,
    account: i64,
) -> requiem_store::Result<Vec<String>> {
    Ok(c.prepare_cached(
        "SELECT a.username FROM accounts a WHERE a.state='active' AND a.id<>?2
         AND (a.id=(SELECT account_id FROM playlists WHERE id=?1)
             OR a.id IN (SELECT account_id FROM playlist_members WHERE playlist_id=?1))
         ORDER BY a.username",
    )?
    .query_map([playlist, account], |r| r.get(0))?
    .collect::<rusqlite::Result<_>>()?)
}

/// The mixed playlists of this account that hold a song of its library, whoever added it.
pub(super) fn holding(
    c: &Connection,
    account: i64,
    song: &str,
) -> requiem_store::Result<Vec<String>> {
    Ok(c.prepare_cached(
        "SELECT p.public_id FROM playlists p
         WHERE (p.account_id=?1 OR p.id IN (SELECT playlist_id FROM playlist_members WHERE account_id=?1))
         AND EXISTS(SELECT 1 FROM playlist_entries e JOIN track_reports r ON r.id=e.report_id
             WHERE e.playlist_id=p.id AND r.source='navidrome' AND (r.source_id=?2 OR EXISTS(
                 SELECT 1 FROM shared_songs h
                 WHERE h.source_id=r.source_id AND h.account_id=?1 AND h.own_id=?2)))
         ORDER BY p.id",
    )?
    .query_map(params![account, song], |r| r.get::<_, Vec<u8>>(0))?
    .map(|id| id.map(|id| uuid_text(&id)))
    .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn is_shared(c: &Connection, playlist: i64) -> requiem_store::Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM playlist_members WHERE playlist_id=?)",
        [playlist],
        |r| r.get(0),
    )?)
}

/// The id a library song of a playlist has for this account, and whether it is still on its way:
/// somebody else added it and it is not in this library yet.
pub(super) fn own_song(
    c: &Connection,
    playlist: i64,
    account: i64,
    source: &str,
) -> requiem_store::Result<(Option<String>, bool)> {
    let own: Option<String> = c
        .prepare_cached("SELECT own_id FROM shared_songs WHERE source_id=? AND account_id=?")?
        .query_row(params![source, account], |r| r.get(0))
        .optional()?;
    let pending = own.is_none()
        && c.prepare_cached(
            "SELECT count(*)>0 AND sum(account_id=?3)=0 FROM playlist_claims
             WHERE playlist_id=?1 AND source_id=?2",
        )?
        .query_row(params![playlist, source, account], |r| {
            Ok(r.get::<_, Option<bool>>(0)?.unwrap_or(false))
        })?;
    Ok((own, pending))
}

/// This account adds a song to a shared playlist, as one of its library. Navidrome is asked before
/// anything is linked, so naming somebody else's song brings it to nobody.
pub(super) fn claim(
    c: &Connection,
    playlist: i64,
    account: i64,
    source: &str,
) -> requiem_store::Result<()> {
    c.prepare_cached(
        "INSERT INTO playlist_claims(playlist_id,source_id,account_id) VALUES(?,?,?)
         ON CONFLICT DO NOTHING",
    )?
    .execute(params![playlist, source, account])?;
    Ok(())
}

/// Forget who added the songs the playlist no longer has.
pub(super) fn drop_claims(c: &Connection, playlist: i64) -> requiem_store::Result<()> {
    c.prepare_cached(
        "DELETE FROM playlist_claims WHERE playlist_id=?1 AND source_id NOT IN (
             SELECT r.source_id FROM playlist_entries e JOIN track_reports r ON r.id=e.report_id
             WHERE e.playlist_id=?1 AND r.source='navidrome')",
    )?
    .execute([playlist])?;
    Ok(())
}

/// `{"people": [...]}`: the names a playlist can be shared with. Empty where Requiem does not
/// manage the libraries, because it cannot put a song in them.
pub(super) async fn people(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    if !s.access.managed {
        return Ok(Json(json!({ "people": [] })));
    }
    let names: Vec<String> = s
        .store
        .facts
        .read(move |c| {
            Ok(
                c.prepare_cached(&format!("{PEOPLE} AND a.id<>? ORDER BY a.username"))?
                    .query_map([p.id], |r| r.get(1))?
                    .collect::<rusqlite::Result<_>>()?,
            )
        })?
        .await?;
    Ok(Json(json!({ "people": names })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct With {
    name: String,
}

fn no_person() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry).detail("person not found")
}

fn person(c: &Connection, name: &str) -> requiem_store::Result<Option<i64>> {
    Ok(
        c.query_row(&format!("{PEOPLE} AND a.username=?"), [name], |r| r.get(0))
            .optional()?,
    )
}

async fn join(s: &App, p: session::Principal, key: String, name: String) -> Result<mixed::Detail> {
    if !s.access.managed {
        return Err(
            ApiError::new(StatusCode::FORBIDDEN, ErrorCode::WrongSession)
                .detail("this server does not manage the libraries"),
        );
    }
    let detail = s
        .store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let Some(id) = visible(c, p.id, &key)? else {
                return Ok(Err(not_found()));
            };
            let Some(other) = person(c, &name)? else {
                return Ok(Err(no_person()));
            };
            // Until now only this person had it, so its songs are the ones they put there.
            if !is_shared(c, id)? {
                let songs: Vec<String> = c
                    .prepare_cached(
                        "SELECT DISTINCT r.source_id FROM playlist_entries e
                         JOIN track_reports r ON r.id=e.report_id
                         WHERE e.playlist_id=? AND r.source='navidrome'",
                    )?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for song in songs {
                    claim(c, id, p.id, &song)?;
                }
            }
            c.execute(
                "INSERT INTO playlist_members(playlist_id,account_id,joined_at_ms)
                 SELECT ?1,?2,?3 WHERE NOT EXISTS(SELECT 1 FROM playlists WHERE id=?1 AND account_id=?2)
                 ON CONFLICT DO NOTHING",
                params![id, other, now_ms()],
            )?;
            Ok(mixed::read(c, p.id, &key)?.ok_or_else(not_found))
        })?
        .await??;
    library::shared::start(s, detail.row, true);
    Ok(detail)
}

/// `POST /api/mixed-playlists/{key}/members`: somebody else has the playlist from now on.
pub(super) async fn add(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<mixed::Detail>> {
    let p = session::current(&s, &headers).await?;
    let key = catalog::normalize_uuid(&key).ok_or_else(invalid)?;
    let body: With = serde_json::from_slice(&body).map_err(|_| invalid())?;
    Ok(Json(join(&s, p, key, body.name).await?))
}

/// The playlist stops being this account's: it stays with the others, or goes with the last one.
pub(super) fn leave(
    c: &Connection,
    account: i64,
    playlist: i64,
    key: &str,
) -> requiem_store::Result<()> {
    if c.execute(
        "DELETE FROM playlist_members WHERE playlist_id=? AND account_id=?",
        [playlist, account],
    )? > 0
    {
        return Ok(());
    }
    let next: Option<i64> = c
        .query_row(
            "SELECT m.account_id FROM playlist_members m JOIN accounts a ON a.id=m.account_id
             WHERE m.playlist_id=? ORDER BY a.state<>'active', m.joined_at_ms, m.account_id LIMIT 1",
            [playlist],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(next) = next {
        c.execute(
            "UPDATE playlists SET account_id=? WHERE id=?",
            [next, playlist],
        )?;
        c.execute(
            "DELETE FROM playlist_members WHERE playlist_id=? AND account_id=?",
            [playlist, next],
        )?;
        return Ok(());
    }
    c.execute("DELETE FROM playlists WHERE id=?", [playlist])?;
    c.execute(
        "DELETE FROM playlist_covers WHERE kind='mixed' AND playlist_ref=?",
        [key],
    )?;
    Ok(())
}

/// `POST /api/playlists/{id}/share`: a Navidrome playlist becomes a shared one. Navidrome's is
/// deleted only once the shared one holds every song, so the music is never in neither.
pub(super) async fn convert(
    State(s): State<App>,
    headers: HeaderMap,
    Path(playlist): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<mixed::Detail>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: With = serde_json::from_slice(&body).map_err(|_| invalid())?;
    // An import of this playlist must not start again while it moves.
    let _choosing = s.library.imports.choosing().await;
    let _writing = navidrome::Writing::start(&s, p.id, &playlist).await;
    let found = owned(&s, &p, &grant, &playlist).await?;
    let (account, name, reference) = (p.id, body.name.clone(), playlist.clone());
    let (known, importing) = s
        .store
        .facts
        .read(move |c| {
            let importing: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM imports i JOIN jobs j ON j.id=i.job_id
                 WHERE j.account_id=? AND i.playlist_ref=? AND j.state IN ('queued','running'))",
                params![account, reference],
                |r| r.get(0),
            )?;
            Ok((person(c, &name)?.is_some(), importing))
        })?
        .await?;
    if !known {
        return Err(no_person());
    }
    if importing {
        return Err(conflict("an import is still filling this playlist"));
    }
    let songs = found["entry"].as_array().cloned().unwrap_or_default();
    if songs.len() > MAX_ITEMS {
        return Err(refused("a shared playlist holds at most 500 songs"));
    }
    let tracks = songs
        .iter()
        .map(library::imports::song_track)
        .map(|mut t| {
            // The limits a client's own report has.
            for text in [&mut t.title, &mut t.artist, &mut t.album] {
                *text = text.chars().take(300).collect();
            }
            t
        })
        .collect();
    let title: String = found["name"]
        .as_str()
        .unwrap_or("Playlist")
        .chars()
        .take(150)
        .collect();
    let (key, _, _) = save_copy(&s, p.clone(), title, tracks).await?;
    let (from, to) = (playlist.clone(), key.clone());
    s.store
        .facts
        .write(move |c| {
            c.execute(
                "UPDATE playlist_covers SET kind='mixed',playlist_ref=? WHERE kind='local'
                 AND playlist_ref=? AND account_id=?",
                params![to, from, account],
            )?;
            // What an import still finds, once its questions are answered, goes to the shared one.
            c.execute(
                "UPDATE imports SET playlist_ref=? WHERE playlist_ref=?
                 AND job_id IN (SELECT id FROM jobs WHERE account_id=?)",
                params![to, from, account],
            )?;
            // Inicio goes on offering it among the last ones played.
            Ok(c.execute(
                "UPDATE recent_playlists SET kind='mixed',ref=?,cover_art=NULL WHERE kind='local'
                 AND ref=? AND account_id=?",
                params![to, from, account],
            )?)
        })?
        .await?;
    let detail = join(&s, p, key, body.name).await?;
    // Failing here leaves the old playlist beside the shared one: nothing is lost.
    strict(&s, &grant, "deletePlaylist", &[("id", &playlist)]).await?;
    Ok(Json(detail))
}
