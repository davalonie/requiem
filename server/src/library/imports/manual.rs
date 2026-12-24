//! The owner's own MP3 for a song of the manual inbox (0.X `routes/manual_inbox.py`): converted,
//! tagged with an opaque marker, published into the person's library like any save and found
//! again in Navidrome by that marker. Playlists never change.
use super::*;
use axum::{http::header, response::IntoResponse};
use futures_util::StreamExt;
use std::{path::Path, time::Duration};
use tokio::io::AsyncWriteExt;

const MAX_UPLOAD: u64 = 64 << 20;
const MAX_OUTPUT: u64 = 96 << 20;
/// The time an upload may take to arrive, and ffmpeg to convert it.
const RECEIVE: Duration = Duration::from_secs(180);
const CONVERT: Duration = Duration::from_secs(120);
/// How long the index is waited for after a save or a refresh.
const INDEX: Duration = Duration::from_secs(8);

/// Two uploads converting at a time in the whole server; a third waits at most a second.
pub(crate) struct Uploads(tokio::sync::Semaphore);
impl Default for Uploads {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(2))
    }
}

fn status(code: StatusCode, error: ErrorCode, detail: &'static str) -> ApiError {
    ApiError::new(code, error).detail(detail)
}
fn storage_full(detail: &'static str) -> ApiError {
    status(
        StatusCode::INSUFFICIENT_STORAGE,
        ErrorCode::StorageFailed,
        detail,
    )
}
fn processing_unavailable() -> ApiError {
    status(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::StorageFailed,
        "music upload processing is unavailable",
    )
}
/// 0.X answered a full disk with 507 and any other file error with 503.
fn io_error(e: &std::io::Error) -> ApiError {
    if matches!(e.raw_os_error(), Some(28 | 122)) {
        storage_full("music upload storage is full")
    } else {
        processing_unavailable()
    }
}
fn changed() -> ApiError {
    conflict("pending reference changed; reload before continuing")
}

/// One inbox reference, as these routes read and write it.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    id: i64,
    public: [u8; 16],
    pub(super) revision: i64,
    ready: bool,
    track: Map<String, Value>,
    marker: Option<String>,
    library: Option<i64>,
}
impl Entry {
    fn text(&self, key: &str) -> String {
        self.track
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    }
}

/// 0.X `owned`: the person's reference, at the revision they saw.
async fn owned(s: &Server, account: i64, ident: &str, revision: i64) -> Result<Entry> {
    let missing = || not_found("pending reference not found");
    let public = downloads::parse_public(ident).ok_or_else(missing)?;
    let entry = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                "SELECT id,revision,state,source_track,upload_marker,library_id FROM inbox_items
                 WHERE public_id=? AND account_id=? AND state<>'discarded'",
                params![public.as_slice(), account],
                |r| {
                    let track: String = r.get(3)?;
                    Ok(Entry {
                        id: r.get(0)?,
                        public,
                        revision: r.get(1)?,
                        ready: r.get::<_, String>(2)? == "ready",
                        track: serde_json::from_str(&track).unwrap_or_default(),
                        marker: r.get(4)?,
                        library: r.get(5)?,
                    })
                },
            )
            .optional()?)
        })?
        .await?
        .ok_or_else(missing)?;
    if entry.revision != revision {
        return Err(changed());
    }
    Ok(entry)
}

/// What one save of a reference changes.
#[derive(Default)]
struct Change {
    ready: Option<bool>,
    /// `Some(None)` clears the error.
    error: Option<Option<&'static str>>,
    /// The library song found, as Navidrome listed it; `Some(None)` clears it.
    song: Option<Option<Value>>,
    marker: Option<String>,
    library: Option<i64>,
}

/// 0.X `update`: one save, refused when the reference changed meanwhile or the session ended.
async fn update(
    s: &Server,
    p: &session::Principal,
    entry: &Entry,
    change: Change,
) -> Result<Entry> {
    let mut next = entry.clone();
    next.revision += 1;
    if let Some(ready) = change.ready {
        next.ready = ready;
    }
    if let Some(marker) = &change.marker {
        next.marker = Some(marker.clone());
    }
    if let Some(library) = change.library {
        next.library = Some(library);
    }
    let (p, saved) = (p.clone(), next.clone());
    let outcome = s
        .store
        .facts
        .write(move |c| {
            if !p.valid(c, false)? {
                return Ok(Err(ApiError::expired()));
            }
            let song = match &change.song {
                Some(Some(song)) => Some(Some(
                    catalog::intern(c, &song_track(song), now_ms())?.0,
                )),
                Some(None) => Some(None),
                None => None,
            };
            let rows = c.execute(
                "UPDATE inbox_items SET state=?,revision=?,updated_at_ms=?,upload_marker=?,library_id=?,
                 error=CASE WHEN ? THEN ? ELSE error END,
                 track_id=CASE WHEN ? THEN ? ELSE track_id END
                 WHERE id=? AND account_id=? AND revision=?",
                params![
                    if saved.ready { "ready" } else { "pending" },
                    saved.revision,
                    now_ms(),
                    saved.marker,
                    saved.library,
                    change.error.is_some(),
                    change.error.flatten(),
                    song.is_some(),
                    song.flatten(),
                    saved.id,
                    p.id,
                    saved.revision - 1
                ],
            )?;
            Ok(if rows == 1 { Ok(()) } else { Err(changed()) })
        })?
        .await?;
    outcome?;
    Ok(next)
}

/// The reference as the inbox lists it.
async fn answer(s: &Server, account: i64, entry: &Entry) -> Result<Json<Value>> {
    let public = entry.public;
    let item = s
        .store
        .facts
        .read(move |c| {
            Ok(c.query_row(
                &format!("{} AND i.public_id=?", inbox::SELECT),
                params![account, public.as_slice()],
                inbox::public,
            )
            .optional()?)
        })?
        .await?
        .ok_or_else(|| not_found("pending reference not found"))?;
    Ok(Json(item))
}

/// 0.X `_context`: the reference, the person's library as Navidrome lists it now, and its folder.
async fn context(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    ident: &str,
    revision: i64,
) -> Result<(Entry, Owned)> {
    let entry = owned(s, p.id, ident, revision).await?;
    let owned = require_library(s, p, grant).await?;
    let root = owned.root.clone();
    let present = tokio::task::spawn_blocking(move || files::directory(&root, false).is_ok())
        .await
        .unwrap_or(false);
    if !present {
        return Err(forbidden("assigned music directory unavailable"));
    }
    if entry.library.is_some_and(|l| l != owned.local_id) {
        return Err(conflict(
            "assigned library changed; review the earlier upload",
        ));
    }
    Ok((entry, owned))
}

/// 0.X `_receipt`: the file this reference published into the library, if it is still there.
async fn receipt(s: &Server, owned: &Owned, public: [u8; 16]) -> Result<Option<String>> {
    let (library, source) = (owned.local_id, source_name(public));
    let paths = s
        .store
        .facts
        .read(move |c| {
            let mut q =
                c.prepare("SELECT path FROM publication_intents WHERE library_id=? AND source=?")?;
            let rows = q
                .query_map(params![library, source], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?
        .await?;
    let root = owned.root.clone();
    let present = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<String>> {
        let mut present = Vec::new();
        for path in paths {
            if files::private_file_exists(&root, &path)? {
                present.push(path);
            }
        }
        Ok(present)
    })
    .await
    .map_err(|_| ApiError::busy())?
    .map_err(|_| conflict("saved file cannot be verified in your library"))?;
    if present.len() > 1 {
        return Err(conflict("multiple publications need administrator review"));
    }
    Ok(present.into_iter().next())
}

fn source_name(public: [u8; 16]) -> String {
    format!("manual:{}", downloads::public_text(&public))
}

/// 0.X `_matching_ids`: the library songs carrying this upload's marker and the reference's title
/// and artist. Tags alone could match another import racing with the scan.
async fn matching(s: &Server, grant: &Credential, entry: &Entry) -> Result<Vec<Value>> {
    use requiem_engine::text::normalized;
    let Some(marker) = entry.marker.as_deref() else {
        return Ok(Vec::new());
    };
    let (title, artist) = (entry.text("title"), entry.text("artist"));
    let found = subsonic(
        s,
        grant,
        "search3",
        &[
            ("query", &title),
            ("songCount", "50"),
            ("artistCount", "0"),
            ("albumCount", "0"),
        ],
    )
    .await?;
    let mut songs: Vec<Value> = found["searchResult3"]["song"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|song| {
            song["id"].as_str().is_some_and(|id| !id.is_empty())
                && song["comment"].as_str() == Some(marker)
                && normalized(song["title"].as_str().unwrap_or("")) == normalized(&title)
                && normalized(song["artist"].as_str().unwrap_or("")) == normalized(&artist)
        })
        .cloned()
        .collect();
    songs.dedup_by(|a, b| a["id"] == b["id"]);
    Ok(songs)
}

/// 0.X `_index`: a targeted scan of the song's folder until Navidrome lists exactly one song
/// with this upload's marker, at most 8 s; otherwise the reference stays `index_pending`.
async fn index(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    entry: Entry,
    owned: &Owned,
    path: &str,
) -> Result<Entry> {
    if entry.library != Some(owned.local_id) {
        return Err(conflict("assigned library changed; recheck the saved file"));
    }
    let mut entry = entry;
    if !entry.ready {
        entry = update(
            s,
            p,
            &entry,
            Change {
                ready: Some(true),
                error: Some(Some("index_pending")),
                ..Change::default()
            },
        )
        .await?;
    }
    let found = std::sync::Mutex::new(Vec::new());
    let folder = Path::new(path)
        .parent()
        .map(|f| owned.root.join(f))
        .unwrap_or_else(|| owned.root.clone());
    let targets = scan::scan_target(owned.navidrome_id, &owned.root, &folder)
        .into_iter()
        .collect();
    let indexed = match scan::scanner(s, grant).await {
        Ok(who) => {
            scan::scan_until(
                s,
                &who,
                scan::Wait {
                    targets,
                    fallback: true,
                    limit: INDEX,
                },
                || async {
                    still_valid(s, p).await?;
                    let songs = matching(s, grant, &entry).await?;
                    let one = songs.len() == 1;
                    *found.lock().unwrap_or_else(|e| e.into_inner()) = songs;
                    Ok(one)
                },
            )
            .await
        }
        Err(_) => false,
    };
    still_valid(s, p).await?;
    let mut songs = found.into_inner().unwrap_or_else(|e| e.into_inner());
    let song = (indexed && songs.len() == 1).then(|| songs.remove(0));
    let error = if song.is_some() {
        None
    } else {
        Some("index_pending")
    };
    update(
        s,
        p,
        &entry,
        Change {
            error: Some(error),
            song: Some(song),
            ..Change::default()
        },
    )
    .await
}

/// The person's own reservation of a reference: one request at a time works on it.
fn reserve<'a>(s: &'a Server, account: i64, ident: &str) -> Result<sources::Reservation<'a>> {
    s.library.saves.reserve(account, format!("manual:{ident}"))
}

/// `{"revision": n}` with n ≥ 0, read as pydantic did.
fn revision_body(body: &[u8]) -> Result<i64> {
    let body: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    match body.get("revision").and_then(batch::lax_int) {
        Some(batch::Int::Small(n)) if n >= 0 => Ok(n),
        _ => Err(invalid()),
    }
}

/// POST /api/manual-inbox/{ident}/refresh: look for the uploaded song in the index again.
pub(crate) async fn refresh(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let revision = revision_body(&body)?;
    let _reservation = reserve(&s, p.id, &ident)?;
    let (entry, owned) = context(&s, &p, &grant, &ident, revision).await?;
    let Some(path) = receipt(&s, &owned, entry.public).await? else {
        return Err(conflict("no verified uploaded file is available"));
    };
    let entry = index(&s, &p, &grant, entry, &owned, &path).await?;
    answer(&s, p.id, &entry).await
}

/// POST /api/manual-inbox/{ident}/upload: the owner's MP3 (`audio/mpeg`, at most 64 MiB), with
/// the reference's revision in `X-Item-Revision`.
pub(crate) async fn upload(
    State(s): State<App>,
    headers: HeaderMap,
    UrlPath(ident): UrlPath<String>,
    body: axum::body::Body,
) -> Result<axum::response::Response> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let revision = headers
        .get("x-item-revision")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| batch::lax_int(&Value::String(v.to_owned())));
    let Some(batch::Int::Small(revision)) =
        revision.filter(|r| matches!(r, batch::Int::Small(n) if *n >= 0))
    else {
        return Err(invalid());
    };
    let _reservation = reserve(&s, p.id, &ident)?;
    let (entry, owned) = context(&s, &p, &grant, &ident, revision).await?;
    if let Some(path) = receipt(&s, &owned, entry.public).await? {
        let entry = index(&s, &p, &grant, entry, &owned, &path).await?;
        return Ok(answer(&s, p.id, &entry).await?.into_response());
    }
    if entry.ready {
        return Err(conflict(
            "previously uploaded file is missing; review your library",
        ));
    }
    let mpeg = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        });
    if mpeg.as_deref() != Some("audio/mpeg") {
        return Err(status(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCode::Unsupported,
            "provide an MP3 using audio/mpeg",
        ));
    }
    let slot = match tokio::time::timeout(
        Duration::from_secs(1),
        s.library.imports.uploads.0.acquire(),
    )
    .await
    {
        Ok(Ok(slot)) => slot,
        _ => {
            let busy = status(
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::InvalidCommand,
                "two MP3 uploads are already being processed",
            );
            return Ok(([(header::RETRY_AFTER, "5")], busy).into_response());
        }
    };
    let (entry, path) = save(&s, &p, &grant, &headers, body, entry, &owned).await?;
    drop(slot);
    let entry = index(&s, &p, &grant, entry, &owned, &path).await?;
    Ok(answer(&s, p.id, &entry).await?.into_response())
}

/// 0.X `_receive`: the body into `path`, bounded in size and time.
async fn receive(
    s: &Server,
    p: &session::Principal,
    headers: &HeaderMap,
    body: axum::body::Body,
    path: &Path,
) -> Result<()> {
    let too_large = || {
        status(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::InvalidCommand,
            "MP3 exceeds the 64 MiB limit",
        )
    };
    if let Some(length) = headers.get(header::CONTENT_LENGTH) {
        let declared = length
            .to_str()
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .ok_or_else(|| bad_request("invalid upload size"))?;
        if declared > MAX_UPLOAD {
            return Err(too_large());
        }
    }
    let full = |e: &std::io::Error| {
        if matches!(e.raw_os_error(), Some(28 | 122)) {
            storage_full("upload storage is full")
        } else {
            processing_unavailable()
        }
    };
    let mut output = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await
        .map_err(|e| full(&e))?;
    let receiving = async {
        let mut total = 0u64;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| bad_request("upload interrupted"))?;
            total += chunk.len() as u64;
            if total > MAX_UPLOAD {
                return Err(too_large());
            }
            still_valid(s, p).await?;
            output.write_all(&chunk).await.map_err(|e| full(&e))?;
        }
        output.flush().await.map_err(|e| full(&e))?;
        Ok(total)
    };
    let total = tokio::time::timeout(RECEIVE, receiving)
        .await
        .map_err(|_| {
            status(
                StatusCode::REQUEST_TIMEOUT,
                ErrorCode::NetworkUnavailable,
                "upload timed out",
            )
        })??;
    if total == 0 {
        return Err(status(
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::InvalidCommand,
            "an MP3 file is required",
        ));
    }
    Ok(())
}

/// 0.X `_convert`: ffmpeg reads only an MP3 from a local file and writes a 192 kbit/s MP3
/// without the upload's metadata, chapters or pictures, of at most 96 MiB.
async fn convert(original: &Path, converted: &Path) -> Result<()> {
    let undecodable = || {
        status(
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::DecodeFailed,
            "the file could not be decoded as MP3",
        )
    };
    let mut child = tokio::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-xerror", "-max_alloc"])
        .arg((64u64 << 20).to_string())
        .args(["-threads", "1", "-protocol_whitelist", "file,pipe"])
        .args(["-format_whitelist", "mp3", "-f", "mp3", "-i"])
        .arg(original)
        .args([
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
        ])
        .args(["-vn", "-sn", "-dn", "-fs"])
        .arg(MAX_OUTPUT.to_string())
        .args(["-c:a", "libmp3lame", "-threads", "1", "-b:a", "192k"])
        .arg(converted)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| io_error(&e))?;
    let code = match tokio::time::timeout(CONVERT, child.wait()).await {
        Ok(code) => code.map_err(|e| io_error(&e))?,
        Err(_) => {
            let _ = child.kill().await;
            return Err(status(
                StatusCode::UNPROCESSABLE_ENTITY,
                ErrorCode::DecodeFailed,
                "MP3 conversion timed out",
            ));
        }
    };
    let size = tokio::fs::metadata(converted)
        .await
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len());
    match size {
        Some(size) if code.success() && size > 0 => {
            if size >= MAX_OUTPUT {
                Err(status(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    ErrorCode::InvalidCommand,
                    "converted audio exceeds the size limit",
                ))
            } else {
                Ok(())
            }
        }
        _ => Err(undecodable()),
    }
}

/// Title, artist, album and album artist as 0.X's tagger wrote them, and the marker as the only
/// comment, which Navidrome reports as the song's `comment`.
fn tag_upload(file: &Path, entry: &Entry, marker: &str) -> std::io::Result<()> {
    use id3::{Tag, TagLike, Version, frame::Comment};
    let (artist, title) = (entry.text("artist"), entry.text("title"));
    let album = entry.text("album");
    let mut tag = Tag::new();
    tag.set_title(&title);
    tag.set_artist(&artist);
    tag.set_album(if album.is_empty() {
        tag::DEFAULT_ALBUM
    } else {
        &album
    });
    tag.set_album_artist(tag::album_artist(&artist, &[], None));
    tag.add_frame(Comment {
        lang: "eng".into(),
        description: String::new(),
        text: marker.to_owned(),
    });
    tag.write_to_path(file, Version::Id3v24)
        .map_err(|e| std::io::Error::other(e.to_string()))
}

/// Receive, convert, tag and publish the upload; the reference saved with its marker and
/// library first, so a restart after the link finds the file again. Returns the reference and
/// the file's path inside the library.
async fn save(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    headers: &HeaderMap,
    body: axum::body::Body,
    entry: Entry,
    owned: &Owned,
) -> Result<(Entry, String)> {
    let staging = s.config.data.join("staging");
    tokio::fs::create_dir_all(&staging)
        .await
        .map_err(|e| io_error(&e))?;
    let stage = tempfile::Builder::new()
        .prefix("music-manual-")
        .tempdir_in(&staging)
        .map_err(|e| io_error(&e))?;
    let (original, converted) = (
        stage.path().join("source.mp3"),
        stage.path().join("audio.mp3"),
    );
    receive(s, p, headers, body, &original).await?;
    convert(&original, &converted).await?;
    let size = tokio::fs::metadata(&converted)
        .await
        .map_err(|e| io_error(&e))?
        .len();
    let (root, reserve) = (owned.root.clone(), s.library.catalogue.config.free_reserve);
    let free = tokio::task::spawn_blocking(move || sources::free_bytes(&root))
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|e| io_error(&e))?;
    if free < size.saturating_add(reserve) {
        return Err(storage_full("library free space reserve reached"));
    }
    let marker = match &entry.marker {
        Some(marker) => marker.clone(),
        None => format!(
            "requiem-manual:{}",
            downloads::public_text(&downloads::new_public_id()?)
        ),
    };
    let (tagged, tag_entry, tag_marker) = (converted.clone(), entry.clone(), marker.clone());
    tokio::task::spawn_blocking(move || tag_upload(&tagged, &tag_entry, &tag_marker))
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|e| io_error(&e))?;
    let entry = update(
        s,
        p,
        &entry,
        Change {
            marker: Some(marker.clone()),
            library: Some(owned.local_id),
            ..Change::default()
        },
    )
    .await?;
    let now = require_library(s, p, grant).await?;
    let root_present = {
        let root = owned.root.clone();
        tokio::task::spawn_blocking(move || files::directory(&root, false).is_ok())
            .await
            .unwrap_or(false)
    };
    if now.local_id != owned.local_id || now.root != owned.root || !root_present {
        return Err(conflict("assigned library changed during upload"));
    }
    // The copy is this library's alone: an upload is never shared with another library.
    let music = s.config.music.clone();
    let key = files::store_key("upload", &marker);
    let (store_music, store_key) = (music.clone(), key);
    let (stored, _) = tokio::task::spawn_blocking(move || {
        files::store_copy(&store_music, &converted, &store_key)
    })
    .await
    .map_err(|_| ApiError::busy())?
    .map_err(|e| io_error(&e))?;
    let release = |name: String| {
        let music = music.clone();
        async move {
            let _ =
                tokio::task::spawn_blocking(move || files::release_unlinked(&music, &name)).await;
        }
    };
    let artist = files::sanitize(&entry.text("artist"));
    let stem = files::sanitize(&entry.text("title"));
    let name = match files::library_name(&stem, &stored) {
        Ok(name) => name,
        Err(e) => {
            release(stored).await;
            return Err(io_error(&e));
        }
    };
    let relative = format!("{artist}/{name}");
    // Recorded before the link: a restart in between tells an unfinished save from a file
    // Navidrome has not indexed yet.
    let (library, source, path) = (owned.local_id, source_name(entry.public), relative.clone());
    let recorded = s.store.facts.write(move |c| {
        c.execute(
            "INSERT INTO publication_intents(library_id,source,path,created_at_ms) VALUES(?,?,?,?)
             ON CONFLICT DO NOTHING",
            params![library, source, path, now_ms()],
        )?;
        Ok(())
    });
    let recorded = match recorded {
        Ok(write) => write.await.map_err(ApiError::from),
        Err(e) => Err(ApiError::from(e)),
    };
    if let Err(e) = recorded {
        release(stored).await;
        return Err(e);
    }
    if let Err(e) = still_valid(s, p).await {
        release(stored).await;
        return Err(e);
    }
    let (link_music, root, link_stored, link_artist, link_name) = (
        music.clone(),
        owned.root.clone(),
        stored.clone(),
        artist.clone(),
        name.clone(),
    );
    let linked = tokio::task::spawn_blocking(move || {
        files::link(&link_music, &root, &link_stored, &link_artist, &link_name)
    })
    .await
    .map_err(|_| ApiError::busy())?;
    if let Err(e) = linked {
        release(stored).await;
        return Err(io_error(&e));
    }
    drop(stage);
    let entry = update(
        s,
        p,
        &entry,
        Change {
            ready: Some(true),
            error: Some(Some("index_pending")),
            ..Change::default()
        },
    )
    .await?;
    Ok((entry, relative))
}
