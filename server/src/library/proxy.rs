//! `GET /api/library/{verb}`: Subsonic with the person's own grant (#78).
//!
//! Only the verbs Requiem's clients use, plus a few read-only ones, pass. Repeated parameters
//! and their order are kept; any authentication a client sends is dropped and Requiem's grant is
//! appended. Covers stream through without being held in memory; the few answers Requiem rewrites
//! are read up to the same 8 MiB limit as 0.X.
use super::*;
use axum::{
    body::{Body, Bytes},
    extract::{Path, RawQuery},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use std::time::{Duration, Instant};

/// Verbs of the web, Android and iOS clients (tests/reference/ROUTES.md) and read-only browsing.
/// Account, scan, share, podcast, radio and jukebox administration stay with Navidrome.
const ALLOWED: &[&str] = &[
    // Used by the clients.
    "createPlaylist",
    "deletePlaylist",
    "getAlbum",
    "getAlbumList2",
    "getArtist",
    "getCoverArt",
    "getPlaylist",
    "getPlaylists",
    "getSong",
    "getStarred",
    "getStarred2",
    "scrobble",
    "search3",
    "setRating",
    "star",
    "unstar",
    "updatePlaylist",
    // Read-only browsing a client may add without a server release.
    "ping",
    "getLicense",
    "getOpenSubsonicExtensions",
    "getMusicFolders",
    "getIndexes",
    "getArtists",
    "getMusicDirectory",
    "getGenres",
    "getAlbumList",
    "getRandomSongs",
    "getSongsByGenre",
    "getTopSongs",
    "getSimilarSongs",
    "getSimilarSongs2",
    "getArtistInfo",
    "getArtistInfo2",
    "getAlbumInfo",
    "getAlbumInfo2",
    "getLyrics",
    "getLyricsBySongId",
    "search2",
];
/// Parameters only Requiem may set: Subsonic authentication and the 0.X session forms.
const RESERVED: &[&str] = &[
    "session", "key", "u", "t", "s", "v", "c", "f", "p", "jwt", "token", "account",
];
const LIMIT: usize = 8 * 1024 * 1024;

/// Responses that keep their own Cache-Control instead of the API's `private, no-store`.
#[derive(Clone, Copy)]
pub(crate) struct KeepCacheControl;

fn valid_path(path: &str) -> bool {
    let (name, suffix) = path.split_once('.').unwrap_or((path, ""));
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric())
        && (!path.contains('.')
            || (!suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_alphabetic())))
}

/// Navidrome names an album's or artist's cover after its last change (`al-<id>_<hex>`): under
/// one name it never changes. A song's cover (`mf-<id>`) keeps its name when it changes.
fn versioned_cover(id: &str) -> bool {
    let b = id.as_bytes();
    if b.len() < 5 || !b[..2].iter().all(u8::is_ascii_lowercase) || b[2] != b'-' {
        return false;
    }
    let Some((name, version)) = id[3..].split_once('_') else {
        return false;
    };
    !name.is_empty()
        && name.bytes().all(|c| c.is_ascii_alphanumeric())
        && !version.is_empty()
        && version
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) async fn proxy(
    State(s): State<App>,
    Path(subpath): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Result<Response> {
    if !valid_path(&subpath) {
        return Err(bad_request("invalid library path"));
    }
    let verb = subpath.split('.').next().unwrap_or_default();
    if matches!(verb.to_ascii_lowercase().as_str(), "stream" | "download") {
        return Err(bad_request(
            "use the dedicated authenticated audio endpoint",
        ));
    }
    let custom = matches!(
        verb,
        "requiemArtists" | "requiemArtist" | "requiemArtistPhoto" | "requiemArtistPhotos"
    );
    if !custom && !ALLOWED.contains(&verb) {
        return Err(bad_request("library verb not available"));
    }
    // A cover is an `<img>` read; everything else here keeps the web check (#68).
    let (p, grant) = if matches!(subpath.as_str(), "getCoverArt" | "getCoverArt.view") {
        session::media_grant(&s, &headers).await?
    } else {
        session::grant(&s, &headers).await?
    };
    let pairs: Vec<(String, String)> =
        serde_urlencoded::from_str(raw.as_deref().unwrap_or("")).map_err(|_| invalid())?;
    let param = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if verb == "requiemArtistPhoto" {
        let answer = photos::look_again(&s, p.id, param("key").unwrap_or("")).await?;
        still_valid(&s, &p).await?;
        return Ok(Json(answer).into_response());
    }
    if verb == "requiemArtistPhotos" {
        let since = param("since").and_then(|n| n.parse().ok());
        let answer = photos::news(&s, p.id, since.ok_or_else(invalid)?).await;
        still_valid(&s, &p).await?;
        return Ok(Json(answer).into_response());
    }
    if custom {
        let id = (verb == "requiemArtist").then(|| param("id").unwrap_or("").to_owned());
        let result = artists::browse(&s, &p, &grant, id).await?;
        still_valid(&s, &p).await?;
        return Ok(Json(result).into_response());
    }
    if verb == "createPlaylist"
        && param("playlistId").is_none()
        && let (Some(attempt), Some(name)) = (param("requiemAttempt"), param("name"))
    {
        let answer = made_once(&s, p.id, grant, attempt, name).await?;
        still_valid(&s, &p).await?;
        return Ok(Json(answer).into_response());
    }
    let cover = verb == "getCoverArt";
    let cover_id = param("id").unwrap_or("").to_owned();
    if cover && let Some(token) = cover_id.strip_prefix("requiem-art-") {
        return playlist_cover(&s, &p, &grant, token).await;
    }
    let size = param("size").and_then(|n| n.parse().ok());
    if cover && let Some(photo) = photos::serve(&s, &p, &cover_id, size).await {
        return photo;
    }
    let playlist_id = param("playlistId")
        .or_else(|| param("id"))
        .map(str::to_owned);
    let writes_playlist = matches!(verb, "createPlaylist" | "updatePlaylist" | "deletePlaylist");
    let lock = match (&playlist_id, writes_playlist) {
        (Some(id), true) => Some(s.library.playlists.get((p.id, id.clone()))),
        _ => None,
    };
    let _guard = match &lock {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    // Whatever Navidrome answers, the playlist's songs are read again for the membership index.
    let _changed = lock
        .as_ref()
        .zip(playlist_id.as_deref())
        .map(|(_, id)| Changed {
            s: &s,
            account: p.id,
            playlist: id.to_owned(),
        });
    let mut query: Vec<(String, String)> = pairs
        .iter()
        .filter(|(k, _)| !RESERVED.contains(&k.to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    query.extend(
        grant
            .params()
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    let mut conditional = reqwest::header::HeaderMap::new();
    if cover {
        for name in [header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE] {
            if let Some(v) = headers.get(&name) {
                conditional.insert(name, v.clone());
            }
        }
    }
    let (upstream_response, slot) = s
        .clients
        .library_open(&subpath, &query, conditional)
        .await
        .map_err(|_| upstream("music service unavailable"))?;
    let status = StatusCode::from_u16(upstream_response.status().as_u16())
        .map_err(|_| upstream("music service unavailable"))?;
    if upstream_response
        .content_length()
        .is_some_and(|n| n > LIMIT as u64)
    {
        return Err(upstream(
            "library response exceeds metadata limit; reduce page size",
        ));
    }
    let content_type = upstream_response
        .headers()
        .get(header::CONTENT_TYPE)
        .cloned();
    let validators: Vec<_> = [header::ETAG, header::LAST_MODIFIED]
        .into_iter()
        .filter(|_| cover)
        .filter_map(|name| {
            let value = upstream_response.headers().get(&name)?.clone();
            Some((name, value))
        })
        .collect();
    let albums = verb == "getAlbumList2"
        && headers
            .get("x-requiem-albums")
            .is_some_and(|v| v.as_bytes() == b"1");
    let rewrite = status == StatusCode::OK
        && (albums || matches!(verb, "getPlaylist" | "getPlaylists" | "deletePlaylist"));
    let body = if rewrite {
        let bytes = read_limited(upstream_response).await?;
        drop(slot);
        let changed = rewrite_answer(&s, &p, verb, albums, playlist_id.as_deref(), &bytes).await?;
        Body::from(changed.unwrap_or(bytes))
    } else {
        stream(upstream_response, slot, s.clients.stopping())
    };
    still_valid(&s, &p).await?;
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let out = response.headers_mut();
    if let Some(kind) = &content_type {
        out.insert(header::CONTENT_TYPE, kind.clone());
    }
    for (name, value) in validators {
        out.insert(name, value);
    }
    let image = content_type
        .as_ref()
        .is_some_and(|v| v.as_bytes().starts_with(b"image/"));
    if cover && ((status == StatusCode::OK && image) || status == StatusCode::NOT_MODIFIED) {
        out.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(if versioned_cover(&cover_id) {
                "private, max-age=31536000, immutable"
            } else {
                "private, max-age=604800"
            }),
        );
        response.extensions_mut().insert(KeepCacheControl);
    }
    Ok(response)
}

/// What each `createPlaylist` with its own `requiemAttempt` answered, for a while.
#[derive(Default)]
pub(crate) struct Made(std::sync::Mutex<std::collections::VecDeque<(Attempt, Instant, Value)>>);
type Attempt = (i64, String);
const MADE_KEPT: usize = 200;
const MADE_FOR: Duration = Duration::from_secs(600);

impl Made {
    fn get(&self, attempt: &Attempt) -> Option<Value> {
        let mut made = self.0.lock().unwrap_or_else(|e| e.into_inner());
        made.retain(|(_, at, _)| at.elapsed() < MADE_FOR);
        let found = made.iter().find(|(a, _, _)| a == attempt);
        found.map(|(_, _, answer)| answer.clone())
    }
    fn put(&self, attempt: Attempt, answer: Value) {
        let mut made = self.0.lock().unwrap_or_else(|e| e.into_inner());
        made.push_back((attempt, Instant::now(), answer));
        if made.len() > MADE_KEPT {
            made.pop_front();
        }
    }
}

/// A new playlist, once for each attempt. A browser sends a request again by itself when the
/// connection breaks before the answer, and Navidrome would make another one with that name.
async fn made_once(
    s: &App,
    account: i64,
    grant: Credential,
    attempt: &str,
    name: &str,
) -> Result<Value> {
    if attempt.len() != 36 || !attempt.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err(invalid());
    }
    let (s, attempt, name) = (s.clone(), (account, attempt.to_owned()), name.to_owned());
    // On its own, so a connection that closes half way does not forget what Navidrome made.
    let work = tokio::spawn(async move {
        let lock = (s.library.playlists).get((account, format!("attempt {}", attempt.1)));
        let _one = lock.lock().await;
        if let Some(answer) = s.library.made.get(&attempt) {
            return Ok(answer);
        }
        let made = subsonic_answer(&s, &grant, "createPlaylist", &[("name", &name)]).await?;
        let answer = json!({ "subsonic-response": made.map_err(refusal)? });
        s.library.made.put(attempt, answer.clone());
        Ok(answer)
    });
    work.await.map_err(|_| ApiError::busy())?
}

async fn read_limited(mut response: reqwest::Response) -> Result<Bytes> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| upstream("music service unavailable"))?
    {
        if chunk.len() > LIMIT - body.len() {
            return Err(upstream(
                "library response exceeds metadata limit; reduce page size",
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.into())
}

/// Forward the body as it arrives. Past the limit, or at shutdown, the body ends with an error.
fn stream(
    response: reqwest::Response,
    slot: tokio::sync::OwnedSemaphorePermit,
    stop: tokio_util::sync::CancellationToken,
) -> Body {
    let state = (response, slot, 0usize, stop);
    Body::from_stream(futures_util::stream::unfold(
        Some(state),
        |state| async move {
            let (mut response, slot, sent, stop) = state?;
            let next = tokio::select! {
                biased;
                ()=stop.cancelled()=>Err(std::io::Error::other("server stopping")),
                chunk=response.chunk()=>chunk.map_err(std::io::Error::other),
            };
            match next {
                Ok(Some(bytes)) if bytes.len() <= LIMIT - sent => {
                    let sent = sent + bytes.len();
                    Some((Ok(bytes), Some((response, slot, sent, stop))))
                }
                Ok(Some(_)) => Some((
                    Err(std::io::Error::other("library response too large")),
                    None,
                )),
                Ok(None) => None,
                Err(e) => Some((Err(e), None)),
            }
        },
    ))
}

async fn rewrite_answer(
    s: &Server,
    p: &session::Principal,
    verb: &str,
    albums: bool,
    playlist_id: Option<&str>,
    bytes: &[u8],
) -> Result<Option<Bytes>> {
    let mut result: Value =
        serde_json::from_slice(bytes).map_err(|_| upstream("invalid upstream album metadata"))?;
    let body = &mut result["subsonic-response"];
    if albums {
        if !body.is_object() {
            return Err(upstream("invalid upstream album metadata"));
        }
        let Some(page) = body.get_mut("albumList2").and_then(Value::as_object_mut) else {
            return Ok(None);
        };
        page.insert("defaultAlbum".into(), sources::DEFAULT_ALBUM.into());
        return Ok(Some(serde_json::to_vec(&result).unwrap_or_default().into()));
    }
    if body["status"] != "ok" {
        return Ok(None);
    }
    let account = p.id;
    if verb == "deletePlaylist" {
        if let Some(id) = playlist_id.map(str::to_owned) {
            s.store
                .facts
                .write(move |c| {
                    Ok(c.execute(
                        "DELETE FROM playlist_covers WHERE kind='local' AND playlist_ref=? AND account_id=?",
                        params![id, account],
                    )?)
                })?
                .await?;
        }
        return Ok(None);
    }
    let rows: Vec<&mut Value> = if body.get("playlist").is_some_and(Value::is_object) {
        vec![&mut body["playlist"]]
    } else {
        body["playlists"]["playlist"]
            .as_array_mut()
            .map(|list| list.iter_mut().collect())
            .unwrap_or_default()
    };
    if rows.is_empty() {
        return Ok(None);
    }
    let ids: Vec<String> = rows
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect();
    let covers = attach_covers(s, "local", ids).await?;
    if covers.is_empty() {
        return Ok(None);
    }
    for row in rows {
        if let Some(token) = row["id"].as_str().and_then(|id| covers.get(id)) {
            row["coverArt"] = json!(token);
        }
    }
    Ok(Some(serde_json::to_vec(&result).unwrap_or_default().into()))
}

struct Changed<'a> {
    s: &'a Server,
    account: i64,
    playlist: String,
}
impl Drop for Changed<'_> {
    fn drop(&mut self) {
        self.s.playlists.changed(self.account, &self.playlist);
    }
}

/// `{playlist id: cover id}` for the playlists of `kind` that have a custom cover (#79).
pub(crate) async fn attach_covers(
    s: &Server,
    kind: &'static str,
    ids: Vec<String>,
) -> Result<HashMap<String, String>> {
    Ok(s.store
        .facts
        .read(move |c| {
            let mut found = HashMap::new();
            let mut q = c.prepare_cached(
                "SELECT token FROM playlist_covers WHERE kind=? AND playlist_ref=?",
            )?;
            for id in ids {
                if let Some(token) = q
                    .query_row(params![kind, id], |r| r.get::<_, Vec<u8>>(0))
                    .optional()?
                {
                    found.insert(id, cover_name(&token));
                }
            }
            Ok(found)
        })?
        .await?)
}

pub(crate) fn cover_name(token: &[u8]) -> String {
    let hex: String = token.iter().map(|b| format!("{b:02x}")).collect();
    format!("requiem-art-{hex}")
}

/// A personal playlist cover, served only while its playlist is visible to this person.
async fn playlist_cover(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    token: &str,
) -> Result<Response> {
    let missing = || ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry);
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let key: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&token[2 * i..2 * i + 2], 16).unwrap_or(0))
        .collect();
    let account = p.id;
    let row = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT kind,playlist_ref,image,
                 kind='mixed' AND EXISTS(SELECT 1 FROM playlists p WHERE (p.account_id=?1
                         OR EXISTS(SELECT 1 FROM playlist_members m WHERE m.playlist_id=p.id AND m.account_id=?1))
                     AND lower(hex(public_id))=lower(replace(playlist_ref,'-','')))
                 FROM playlist_covers WHERE token=?2",
                params![account, key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?)
        })?
        .await?
        .ok_or_else(missing)?;
    let (kind, playlist, image, own_mixed) = row;
    let visible = if kind == "local" {
        let found = subsonic(s, grant, "getPlaylist", &[("id", &playlist)]).await;
        match found {
            Ok(v) => v["playlist"]["id"].as_str() == Some(playlist.as_str()),
            Err(e) if e.status() == StatusCode::NOT_FOUND => false,
            Err(e) => return Err(e),
        }
    } else {
        own_mixed
    };
    match (visible, kind.as_str()) {
        (true, _) => {}
        // As 0.X: a mixed playlist that is not one's own is named; anything else is a bare 404.
        (false, "mixed") => return Err(not_found("playlist not found")),
        (false, _) => return Err(missing()),
    }
    still_valid(s, p).await?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], image).into_response())
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn paths_and_versioned_covers() {
        for ok in ["getAlbum", "getCoverArt.view", "search3", "a"] {
            assert!(valid_path(ok), "{ok}");
        }
        for bad in [
            "",
            "3x",
            "get/../x",
            "a.b.c",
            "a.",
            "a.1",
            "get Song",
            "getAlbum/",
        ] {
            assert!(!valid_path(bad), "{bad}");
        }
        assert!(versioned_cover("al-3fA9_18c2f0"));
        assert!(!versioned_cover("mf-3fA9"));
        assert!(!versioned_cover("al-3fA9_XYZ"));
        assert!(!versioned_cover("requiem-art-00"));
    }
}
