//! `/api/mixed-playlists`: playlists of library songs and outside tracks, kept by Requiem.
use super::*;
use crate::catalog::{self, Source, Track};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use requiem_store::now_ms;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Item {
    #[serde(deserialize_with = "entry_id")]
    id: String,
    track: Track,
    /// Clients send entries back as they got them. What is on its way is only for the server to say.
    #[serde(default, rename = "pending")]
    _pending: serde::de::IgnoredAny,
}

fn entry_id<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let text = String::deserialize(d)?;
    catalog::normalize_uuid(&text).ok_or_else(|| serde::de::Error::custom("id"))
}

/// 0.X `PlaylistWrite`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Write {
    name: String,
    revision: i64,
    #[serde(default)]
    items: Vec<Item>,
}
impl Write {
    fn checked(self) -> Result<Self> {
        let length = self.name.chars().count();
        if !(1..=150).contains(&length) || self.revision < 0 || self.items.len() > MAX_ITEMS {
            return Err(invalid());
        }
        let mut seen = std::collections::HashSet::new();
        if !self.items.iter().all(|i| seen.insert(i.id.as_str())) {
            return Err(refused("duplicate playlist entry id"));
        }
        Ok(self)
    }
}

/// A body that is not a valid `PlaylistWrite` answers 422, after the session check.
fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| invalid())
}

fn key_of(key: &str) -> Result<String> {
    catalog::normalize_uuid(key).ok_or_else(invalid)
}

#[derive(Serialize)]
pub(super) struct Entry {
    id: String,
    track: Track,
    /// Somebody else added it and it is not in this person's library yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pending: bool,
}

/// A playlist as 0.X returned it, with its custom cover when there is one.
#[derive(Serialize)]
pub(super) struct Detail {
    #[serde(skip)]
    pub(super) row: i64,
    pub(super) id: String,
    pub(super) name: String,
    revision: i64,
    pub(super) items: Vec<Entry>,
    updated: i64,
    #[serde(rename = "coverArt", skip_serializing_if = "Option::is_none")]
    cover_art: Option<String>,
    /// Who else has it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    members: Vec<String>,
}
impl Detail {
    pub(super) fn cover_art(&self) -> Option<&str> {
        self.cover_art.as_deref()
    }
    /// 0.X `cover_refs`: the first four distinct tracks, for the artwork mosaic.
    pub(super) fn cover_refs(&self) -> Vec<Value> {
        let mut seen = std::collections::HashSet::new();
        self.items
            .iter()
            .filter(|e| seen.insert((e.track.source, e.track.source_id.as_str())))
            .take(4)
            .map(|e| json!({"source": e.track.source, "source_id": e.track.source_id, "cover": null}))
            .collect()
    }
}

fn cover_of(c: &Connection, key: &str) -> requiem_store::Result<Option<String>> {
    Ok(c.query_row(
        "SELECT token FROM playlist_covers WHERE kind='mixed' AND playlist_ref=?",
        [key],
        |r| r.get::<_, Vec<u8>>(0),
    )
    .optional()?
    .map(|t| library::cover_name(&t)))
}

/// A playlist this account has, or `None`. Library songs come with the id they have for it.
pub(super) fn read(
    c: &Connection,
    account: i64,
    key: &str,
) -> requiem_store::Result<Option<Detail>> {
    let Some(id) = shared::visible(c, account, key)? else {
        return Ok(None);
    };
    let (name, revision, updated) = c.query_row(
        "SELECT name,revision,updated_at_ms FROM playlists WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?)),
    )?;
    let mut q = c.prepare_cached(
        "SELECT entry_id,report_id FROM playlist_entries WHERE playlist_id=? ORDER BY position",
    )?;
    let rows: Vec<(Vec<u8>, i64)> = q
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = Vec::with_capacity(rows.len());
    for (entry, report) in rows {
        if let Some(mut track) = catalog::report(c, report)? {
            let mut pending = false;
            if track.source == Source::Navidrome {
                let (own, waiting) = shared::own_song(c, id, account, &track.source_id)?;
                track.source_id = own.unwrap_or(track.source_id);
                pending = waiting;
            }
            items.push(Entry {
                id: uuid_text(&entry),
                track,
                pending,
            });
        }
    }
    Ok(Some(Detail {
        row: id,
        id: key.to_owned(),
        name,
        revision,
        items,
        updated: updated / 1000,
        cover_art: cover_of(c, key)?,
        members: shared::others(c, id, account)?,
    }))
}

pub(super) async fn list(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let playlists = s
        .store
        .facts
        .read(move |c| {
            // The index needs summaries, not every entry: the first four name the artwork mosaic.
            let mut q = c.prepare_cached(
                "SELECT p.id,p.public_id,p.name,p.revision,p.updated_at_ms,
                        (SELECT count(*) FROM playlist_entries e WHERE e.playlist_id=p.id)
                 FROM playlists p WHERE p.account_id=?1
                     OR p.id IN (SELECT playlist_id FROM playlist_members WHERE account_id=?1) ORDER BY p.updated_at_ms DESC, p.id DESC",
            )?;
            let rows: Vec<(i64, Vec<u8>, String, i64, i64, i64)> = q
                .query_map([p.id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut first = c.prepare_cached(
                "SELECT r.source,CASE r.source WHEN 'navidrome' THEN coalesce((SELECT h.own_id FROM shared_songs h
                     WHERE h.source_id=r.source_id AND h.account_id=?2),r.source_id) ELSE r.source_id END
                 FROM playlist_entries e JOIN track_reports r ON r.id=e.report_id
                 WHERE e.playlist_id=?1 ORDER BY e.position LIMIT 4",
            )?;
            let mut out = Vec::with_capacity(rows.len());
            for (id, public, name, revision, updated, count) in rows {
                let key = uuid_text(&public);
                let covers: Vec<Value> = first
                    .query_map([id, p.id], |r| {
                        Ok(json!({"source": r.get::<_, String>(0)?, "source_id": r.get::<_, String>(1)?,
                                  "cover": null}))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let mut row = json!({"id": key, "name": name, "revision": revision, "updated": updated / 1000,
                                     "item_count": count, "covers": covers});
                if let Some(cover) = cover_of(c, &key)? {
                    row["coverArt"] = json!(cover);
                }
                let members = shared::others(c, id, p.id)?;
                if !members.is_empty() {
                    row["members"] = json!(members);
                }
                out.push(row);
            }
            Ok(out)
        })?
        .await?;
    Ok(Json(json!({ "playlists": playlists })))
}

pub(super) async fn detail(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Detail>> {
    let p = session::current(&s, &headers).await?;
    let key = key_of(&key)?;
    let found = s
        .store
        .facts
        .read(move |c| read(c, p.id, &key))?
        .await?
        .ok_or_else(not_found)?;
    if found.items.iter().any(|e| e.pending) {
        library::shared::start(&s, found.row, false);
    }
    Ok(Json(found))
}

pub(super) async fn create(
    State(s): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response> {
    let p = session::current(&s, &headers).await?;
    let body = parse::<Write>(&body)?.checked()?;
    let saved = save(&s, p, None, body).await?;
    Ok((StatusCode::CREATED, Json(saved)).into_response())
}

pub(super) async fn edit(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Detail>> {
    let p = session::current(&s, &headers).await?;
    let key = key_of(&key)?;
    let body = parse::<Write>(&body)?.checked()?;
    let saved = save(&s, p, Some(key), body).await?;
    if !saved.members.is_empty() {
        library::shared::start(&s, saved.row, true);
    }
    Ok(Json(saved))
}

type LibraryEntries = std::collections::HashMap<[u8; 16], (String, i64, i64)>;

/// The library songs of a playlist by entry: the id whoever added them gave, track and report.
fn library_entries(c: &Connection, playlist: i64) -> requiem_store::Result<LibraryEntries> {
    Ok(c.prepare_cached(
        "SELECT e.entry_id,r.source_id,e.track_id,e.report_id FROM playlist_entries e
         JOIN track_reports r ON r.id=e.report_id WHERE e.playlist_id=? AND r.source='navidrome'",
    )?
    .query_map([playlist], |r| {
        Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
    })?
    .collect::<rusqlite::Result<_>>()?)
}

/// Name, revision and entries change together in one transaction, or not at all.
async fn save(
    s: &Server,
    p: session::Principal,
    key: Option<String>,
    body: Write,
) -> Result<Detail> {
    let fresh = match key {
        Some(_) => None,
        None => Some(new_uuid()?),
    };
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let now = now_ms();
            let mut before = std::collections::HashMap::new();
            let (id, key) = match (&key, fresh) {
                (Some(key), _) => {
                    let Some(id) = shared::visible(c, p.id, key)? else {
                        return Ok(Err(not_found()));
                    };
                    let revision: i64 =
                        c.query_row("SELECT revision FROM playlists WHERE id=?", [id], |r| r.get(0))?;
                    if revision != body.revision {
                        return Ok(Err(conflict("playlist changed; reload before saving")));
                    }
                    c.execute(
                        "UPDATE playlists SET name=?,revision=?,updated_at_ms=? WHERE id=?",
                        params![body.name, body.revision + 1, now, id],
                    )?;
                    before = library_entries(c, id)?;
                    c.execute("DELETE FROM playlist_entries WHERE playlist_id=?", [id])?;
                    (id, key.clone())
                }
                (None, Some(key)) => {
                    if body.revision != 0 {
                        return Ok(Err(ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand)
                            .detail("new playlists start at revision zero")));
                    }
                    let count: i64 = c.query_row(
                        "SELECT count(*) FROM playlists WHERE account_id=?",
                        [p.id],
                        |r| r.get(0),
                    )?;
                    if count >= MAX_PLAYLISTS {
                        return Ok(Err(ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand)
                            .detail("playlist limit reached")));
                    }
                    let id = c.query_row(
                        "INSERT INTO playlists(public_id,account_id,name,revision,updated_at_ms)
                         VALUES(?,?,?,1,?) RETURNING id",
                        params![&uuid_bytes(&key)[..], p.id, body.name, now],
                        |r| r.get::<_, i64>(0),
                    )?;
                    (id, key)
                }
                (None, None) => unreachable!("a new playlist always has a fresh key"),
            };
            let mut insert = c.prepare_cached(
                "INSERT INTO playlist_entries(playlist_id,position,entry_id,track_id,report_id) VALUES(?,?,?,?,?)",
            )?;
            let is_shared = shared::is_shared(c, id)?;
            for (position, item) in body.items.iter().enumerate() {
                let library = item.track.source == Source::Navidrome;
                let old = before.get(&uuid_bytes(&item.id)).filter(|_| library);
                let (track, report) = match old {
                    // Sent back with the id it has for this person: it stays as whoever added it did.
                    Some((source, track, report))
                        if *source != item.track.source_id
                            && shared::own_song(c, id, p.id, source)?.0.as_ref()
                                == Some(&item.track.source_id) =>
                    {
                        (*track, *report)
                    }
                    _ => {
                        let known = old.is_some_and(|(source, ..)| *source == item.track.source_id);
                        if is_shared && library && !known {
                            shared::claim(c, id, p.id, &item.track.source_id)?;
                        }
                        catalog::intern(c, &item.track, now)?
                    }
                };
                insert.execute(params![id, position as i64, &uuid_bytes(&item.id)[..], track, report])?;
            }
            shared::drop_claims(c, id)?;
            Ok(read(c, p.id, &key)?.ok_or_else(not_found))
        })?
        .await?
}

#[derive(Deserialize)]
pub(super) struct Revision {
    revision: Option<String>,
}

pub(super) async fn remove(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Query(q): Query<Revision>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let key = key_of(&key)?;
    let revision: i64 = q
        .revision
        .and_then(|r| r.parse().ok())
        .filter(|r| *r >= 1)
        .ok_or_else(invalid)?;
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let Some(id) = shared::visible(c, p.id, &key)? else {
                return Ok(Err(not_found()));
            };
            let current: i64 =
                c.query_row("SELECT revision FROM playlists WHERE id=?", [id], |r| {
                    r.get(0)
                })?;
            // Leaving a shared playlist loses nobody's changes, so it does not wait for them.
            if current != revision && !shared::is_shared(c, id)? {
                return Ok(Err(conflict("playlist changed; reload before deleting")));
            }
            shared::leave(c, p.id, id, &key)?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(super) struct Export {
    revision: i64,
}

/// A Navidrome copy of the playlist's library songs. Other tracks are counted as omitted.
pub(super) async fn export(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let key = key_of(&key)?;
    let body: Export = parse(&body)?;
    if body.revision < 1 {
        return Err(invalid());
    }
    let account = p.id;
    let saved = s
        .store
        .facts
        .read(move |c| read(c, account, &key))?
        .await?
        .ok_or_else(not_found)?;
    if saved.revision != body.revision {
        return Err(conflict("playlist changed; reload before exporting"));
    }
    let ids: Vec<&str> = saved
        .items
        .iter()
        .filter(|e| e.track.source == Source::Navidrome)
        .map(|e| e.track.source_id.as_str())
        .collect();
    if ids.is_empty() {
        return Err(
            ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand)
                .detail("playlist has no local tracks"),
        );
    }
    let name = format!("{} (local copy)", saved.name);
    let mut pairs = vec![("name", name.as_str())];
    pairs.extend(ids.iter().map(|id| ("songId", *id)));
    let failed = || {
        ApiError::new(StatusCode::BAD_GATEWAY, ErrorCode::NetworkUnavailable)
            .detail("Navidrome export failed")
    };
    let created = match library::subsonic_answer(&s, &grant, "createPlaylist", &pairs).await {
        Ok(Ok(body)) => body["playlist"]["id"].as_str().map(str::to_owned),
        _ => None,
    }
    .ok_or_else(failed)?;
    Ok(Json(json!({
        "playlistId": created,
        "exported": ids.len(),
        "omitted": saved.items.len() - ids.len(),
    })))
}

pub(crate) enum Filled {
    /// This account has no such mixed playlist.
    Missing,
    /// It would hold too many songs: nothing was written.
    Full,
    Done,
}

/// The songs an import has found since it last wrote (`base`), into the mixed playlist its own one
/// became when it was shared. Each goes after the song it follows in the source, and whatever people
/// changed meanwhile stays: a song they took out does not come back. What was written is noted in
/// the same transaction, so an import cut short does not add a song twice.
pub(crate) async fn fill(
    s: &App,
    account: i64,
    key: &str,
    job: i64,
    base: Vec<String>,
) -> Result<Filled> {
    let Some(key) = catalog::normalize_uuid(key) else {
        return Ok(Filled::Missing);
    };
    // More than enough: a playlist holds no more.
    let mut fresh = Vec::with_capacity(MAX_ITEMS);
    for _ in 0..MAX_ITEMS {
        fresh.push(uuid_bytes(&new_uuid()?));
    }
    let (filled, row) = s
        .store
        .facts
        .write(move |c| {
            let Some(id) = shared::visible(c, account, &key)? else {
                return Ok((Filled::Missing, 0));
            };
            let found: Vec<(String, Track)> = c
                .prepare_cached(
                    "SELECT t.source_id,substr(t.title,1,300),substr(t.artist_credit,1,300),
                     substr(t.album,1,300),t.duration_ms,t.isrc
                     FROM import_positions p JOIN tracks t ON t.id=p.track_id
                     WHERE p.job_id=? ORDER BY p.position",
                )?
                .query_map([job], |r| {
                    let song: String = r.get(0)?;
                    let track = json!({
                        "source": "navidrome", "source_id": song,
                        "title": r.get::<_, String>(1)?, "artist": r.get::<_, String>(2)?,
                        "album": r.get::<_, String>(3)?,
                        "duration": r.get::<_, Option<i64>>(4)?.map(|ms| ms as f64 / 1000.0),
                        "isrc": r.get::<_, Option<String>>(5)?,
                    });
                    let track = serde_json::from_value(track).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            0,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?;
                    Ok((song, track))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut entries: Vec<(String, [u8; 16], i64, i64)> = c
                .prepare_cached(
                    "SELECT r.source_id,e.entry_id,e.track_id,e.report_id FROM playlist_entries e
                     JOIN track_reports r ON r.id=e.report_id WHERE e.playlist_id=? ORDER BY e.position",
                )?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut written = std::collections::HashMap::new();
            for song in &base {
                *written.entry(song.as_str()).or_insert(0usize) += 1;
            }
            let now = now_ms();
            let is_shared = shared::is_shared(c, id)?;
            let (mut next, mut added) = (0, 0);
            for (song, track) in &found {
                if let Some(left) = written.get_mut(song.as_str()).filter(|n| **n > 0) {
                    *left -= 1;
                    // Where it is now; one taken out leaves the place of the one before it.
                    let at = entries[next..].iter().position(|e| e.0 == *song);
                    let at = at.map(|i| i + next);
                    if let Some(at) = at.or_else(|| entries.iter().position(|e| e.0 == *song)) {
                        next = at + 1;
                    }
                    continue;
                }
                if entries.len() >= MAX_ITEMS {
                    return Ok((Filled::Full, id));
                }
                let (track, report) = catalog::intern(c, track, now)?;
                entries.insert(next, (song.clone(), fresh[added], track, report));
                next += 1;
                added += 1;
                if is_shared {
                    shared::claim(c, id, account, song)?;
                }
            }
            if added > 0 {
                c.execute("DELETE FROM playlist_entries WHERE playlist_id=?", [id])?;
                let mut insert = c.prepare_cached(
                    "INSERT INTO playlist_entries(playlist_id,position,entry_id,track_id,report_id) VALUES(?,?,?,?,?)",
                )?;
                for (position, (_, entry, track, report)) in entries.iter().enumerate() {
                    insert.execute(params![id, position as i64, &entry[..], track, report])?;
                }
                c.execute(
                    "UPDATE playlists SET revision=revision+1,updated_at_ms=? WHERE id=?",
                    [now, id],
                )?;
            }
            let songs: Vec<&String> = found.iter().map(|(song, _)| song).collect();
            c.execute(
                "UPDATE imports SET playlist_base=? WHERE job_id=?",
                params![json!(songs).to_string(), job],
            )?;
            Ok((Filled::Done, id))
        })?
        .await?;
    if matches!(filled, Filled::Done) {
        library::shared::start(s, row, true);
    }
    Ok(filled)
}

/// A new playlist holding `tracks`, as a person creating it would (#88 saves a generated list as
/// an independent copy): same limits, same transaction. Returns its id, name and length.
pub(crate) async fn save_copy(
    s: &Server,
    p: session::Principal,
    name: String,
    tracks: Vec<catalog::Track>,
) -> Result<(String, String, usize)> {
    let mut items = Vec::with_capacity(tracks.len());
    for track in tracks.into_iter().take(MAX_ITEMS) {
        items.push(Item {
            id: new_uuid()?,
            track,
            _pending: serde::de::IgnoredAny,
        });
    }
    let body = Write {
        name,
        revision: 0,
        items,
    }
    .checked()?;
    let saved = save(s, p, None, body).await?;
    let count = saved.items.len();
    Ok((saved.id, saved.name, count))
}
