//! Administrator-curated sources (#78). Clients cannot submit remote URLs or rights.
//!
//! Playing, keeping a copy on the device and saving into the library are separate capabilities,
//! checked again before any cached audio is reused or a source is resolved (#83, #84). Enabling a
//! provider confers no rights over content and never bypasses a provider's own checks; arbitrary
//! URLs never inherit YouTube's permissions.
use super::*;
use crate::catalog::{Source, Track, valid_source_id};
use axum::extract::Path as UrlPath;
use indexmap::IndexMap;
use std::{
    collections::HashSet,
    path::Path,
    sync::Mutex,
    time::{Duration, SystemTime},
};
use tokio::{io::AsyncWriteExt, sync::Semaphore};

pub(crate) const DEFAULT_ALBUM: &str = "Singles";
const CAPABILITIES: [&str; 4] = ["stream", "offline", "cache", "persist"];
const CATALOGUE_ENTRIES: usize = 2000;
const CATALOGUE_BYTES: u64 = 4 << 20;
const SOURCE_BYTES: u64 = 64 << 20;
const CONVERTED_BYTES: u64 = 100_663_296;
const AUDIO_TYPES: &[&str] = &[
    "audio/mpeg",
    "audio/mp4",
    "audio/aac",
    "audio/flac",
    "audio/x-flac",
    "audio/wav",
    "audio/x-wav",
    "audio/ogg",
    "audio/webm",
    "application/ogg",
];

#[derive(Clone, Debug)]
pub struct SourcesConfig {
    /// `MUSIC_SOURCES_FILE`: optional. An empty installation has no catalogue until the
    /// administrator writes one.
    pub file: Option<std::path::PathBuf>,
    /// `MUSIC_YOUTUBE_CAPABILITIES`: any of stream, offline, persist. Empty: YouTube off.
    pub youtube: Vec<String>,
    /// `MUSIC_ALLOW_HTTP_SOURCES=true` lets a catalogue entry use plain HTTP.
    pub allow_http: bool,
    /// `MUSIC_FREE_SPACE_RESERVE_BYTES`: free space a save must leave in the library.
    pub free_reserve: u64,
}
impl Default for SourcesConfig {
    fn default() -> Self {
        Self {
            file: None,
            youtube: Vec::new(),
            allow_http: false,
            free_reserve: 1 << 30,
        }
    }
}
impl SourcesConfig {
    pub fn from_env() -> std::io::Result<Self> {
        let mut cfg = Self {
            file: std::env::var_os("MUSIC_SOURCES_FILE")
                .filter(|v| !v.is_empty())
                .map(Into::into),
            youtube: std::env::var("MUSIC_YOUTUBE_CAPABILITIES")
                .unwrap_or_default()
                .split(',')
                .map(|c| c.trim().to_owned())
                .filter(|c| !c.is_empty())
                .collect(),
            allow_http: std::env::var("MUSIC_ALLOW_HTTP_SOURCES").is_ok_and(|v| v == "true"),
            ..Self::default()
        };
        if let Ok(text) = std::env::var("MUSIC_FREE_SPACE_RESERVE_BYTES") {
            cfg.free_reserve = text
                .parse()
                .map_err(|_| std::io::Error::other("invalid MUSIC_FREE_SPACE_RESERVE_BYTES"))?;
        }
        Ok(cfg)
    }
}

type Records = IndexMap<String, Value>;
/// Modification time, length and inode of the parsed file.
type Stamp = (SystemTime, u64, u64);

/// The catalogue file, parsed again only when it changes: a revoked permission applies to the
/// next check without a restart.
pub(crate) struct Catalogue {
    pub(crate) config: SourcesConfig,
    parsed: Mutex<Option<(Stamp, Arc<Records>)>>,
}
impl Catalogue {
    pub(crate) fn new(config: SourcesConfig) -> Self {
        Self {
            config,
            parsed: Mutex::new(None),
        }
    }

    fn records(&self) -> Result<Arc<Records>> {
        let broken = || {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::StorageFailed)
                .detail("invalid source catalog")
        };
        let Some(file) = &self.config.file else {
            return Ok(Arc::default());
        };
        let meta = match std::fs::metadata(file) {
            Ok(m) if m.is_file() => m,
            _ => return Ok(Arc::default()),
        };
        use std::os::unix::fs::MetadataExt;
        let stamp = (
            meta.modified().map_err(|_| broken())?,
            meta.len(),
            meta.ino(),
        );
        let mut parsed = self.parsed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, records)) = &*parsed
            && *at == stamp
        {
            return Ok(records.clone());
        }
        if meta.len() > CATALOGUE_BYTES {
            return Err(broken());
        }
        let text = std::fs::read(file).map_err(|_| broken())?;
        let records: Records = serde_json::from_slice(&text).map_err(|_| broken())?;
        if records.len() > CATALOGUE_ENTRIES {
            return Err(broken());
        }
        let records = Arc::new(records);
        *parsed = Some((stamp, records.clone()));
        Ok(records)
    }

    /// Explicit recording rules override the administrator's optional provider access.
    pub(crate) fn policy(&self, source: &str, key: &str) -> Result<Value> {
        let records = self.records()?;
        if let Some(record) = records.get(&format!("{source}:{key}")) {
            return Ok(record.clone());
        }
        if source == "youtube" && key.len() == 11 && valid_source_id(key) {
            let mut record = json!({"authorization": "administrator-enabled provider"});
            for cap in ["stream", "offline", "persist"] {
                record[cap] = json!(self.config.youtube.iter().any(|c| c == cap));
            }
            return Ok(record);
        }
        Ok(json!({}))
    }

    pub(crate) fn capabilities(&self, source: &str, key: &str) -> Result<Value> {
        if source == "navidrome" {
            return Ok(json!({"stream":true,"offline":true,"cache":true,"persist":false}));
        }
        let record = self.policy(source, key)?;
        let authorized = truthy(&record["authorization"]);
        let mut out = serde_json::Map::new();
        for cap in CAPABILITIES {
            out.insert(cap.into(), json!(authorized && record[cap] == json!(true)));
        }
        Ok(Value::Object(out))
    }

    /// The record, if it grants `capability`; otherwise 403.
    pub(crate) fn allowed(
        &self,
        source: &str,
        key: &str,
        capability: &'static str,
    ) -> Result<Value> {
        let record = self.policy(source, key)?;
        if !truthy(&record["authorization"]) || record[capability] != json!(true) {
            return Err(
                ApiError::new(StatusCode::FORBIDDEN, ErrorCode::SourceUnavailable)
                    .detail(format!("source has no configured {capability} permission")),
            );
        }
        Ok(record)
    }

    /// The audio URL of an authorised HTTP source, checked against server policy.
    pub(crate) fn audio_url(&self, key: &str, capability: &'static str) -> Result<reqwest::Url> {
        let record = self.allowed("authorized_http", key, capability)?;
        let refused = || unavailable("source URL is not permitted by server policy");
        let url = reqwest::Url::parse(record["url"].as_str().ok_or_else(refused)?)
            .map_err(|_| refused())?;
        let scheme_ok =
            url.scheme() == "https" || (url.scheme() == "http" && self.config.allow_http);
        if !scheme_ok
            || url.host_str().is_none_or(str::is_empty)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(refused());
        }
        Ok(url)
    }

    /// Streamable, authorised tracks whose artist, title and album hold every word of `query`.
    pub(crate) fn public_tracks(&self, query: &str) -> Result<Vec<Track>> {
        let records = self.records()?;
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut found = Vec::new();
        for (key, record) in records.iter() {
            if !truthy(&record["stream"]) || !truthy(&record["authorization"]) {
                continue;
            }
            let Some((kind, ident)) = key.split_once(':') else {
                continue;
            };
            let mut fields = record["metadata"].clone();
            let Some(map) = fields.as_object_mut() else {
                continue;
            };
            map.insert("source".into(), json!(kind));
            map.insert("source_id".into(), json!(ident));
            // 0.X failed the whole list on one malformed entry; 1.0 leaves that entry out.
            let Ok(track) = serde_json::from_value::<Track>(fields) else {
                continue;
            };
            let haystack =
                format!("{} {} {}", track.artist, track.title, track.album).to_lowercase();
            if words.iter().all(|w| haystack.contains(w.as_str())) {
                found.push(track);
                if found.len() == 50 {
                    break;
                }
            }
        }
        Ok(found)
    }
}

/// Python truthiness of a JSON value, as 0.X tested catalogue fields.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub(super) async fn catalogue(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let tracks = s.library.catalogue.public_tracks("")?;
    still_valid(&s, &p).await?;
    Ok(Json(json!({ "tracks": tracks })))
}

pub(super) async fn capabilities(
    State(s): State<App>,
    UrlPath((source, source_id)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    session::current(&s, &headers).await?;
    Ok(Json(s.library.catalogue.capabilities(&source, &source_id)?))
}

/// Saves in flight: one per library and source, twelve in all, two converting at a time.
pub(crate) struct Saves {
    active: Mutex<HashSet<(i64, String)>>,
    slots: Semaphore,
}
impl Default for Saves {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            slots: Semaphore::new(2),
        }
    }
}
pub(super) struct Reservation<'a> {
    saves: &'a Saves,
    key: (i64, String),
}
impl Saves {
    pub(super) fn reserve(&self, library: i64, source: String) -> Result<Reservation<'_>> {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let key = (library, source);
        if active.contains(&key) {
            return Err(conflict("this recording is already being saved"));
        }
        if active.len() >= 12 {
            return Err(
                ApiError::new(StatusCode::TOO_MANY_REQUESTS, ErrorCode::InvalidCommand)
                    .detail("save queue is full"),
            );
        }
        active.insert(key.clone());
        Ok(Reservation { saves: self, key })
    }
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.saves
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

/// Copies already published from this source into this library that are still there.
pub(super) async fn require_unpublished(s: &Server, owned: &Owned, source: String) -> Result<()> {
    let library = owned.local_id;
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
    let exists = tokio::task::spawn_blocking(move || -> std::io::Result<bool> {
        for path in paths {
            if files::private_file_exists(&root, &path)? {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
    .map_err(|_| ApiError::busy())?
    .map_err(|_| conflict("saved file cannot be verified in your library"))?;
    if exists {
        return Err(conflict("recording already saved; rescan your library"));
    }
    Ok(())
}

/// Fetch an authorised source into `target`, refusing anything that is not audio or too big.
async fn fetch(s: &Server, url: reqwest::Url, target: &Path) -> Result<()> {
    let failed = || upstream("authorized audio source unavailable");
    let too_large = || {
        ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::InvalidCommand)
            .detail("authorized source exceeds the import size limit")
    };
    let work = async {
        let mut response = s.clients.source_get(url).await.map_err(|_| failed())?;
        if !response.status().is_success() {
            return Err(failed());
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !AUDIO_TYPES.contains(&mime.as_str()) {
            return Err(upstream("source did not return a supported audio format"));
        }
        if response.content_length().is_some_and(|n| n > SOURCE_BYTES) {
            return Err(too_large());
        }
        let mut file = tokio::fs::File::create(target)
            .await
            .map_err(|_| ApiError::busy())?;
        let mut written = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
            written += chunk.len() as u64;
            if written > SOURCE_BYTES {
                return Err(too_large());
            }
            file.write_all(&chunk).await.map_err(|_| ApiError::busy())?;
        }
        if written == 0 {
            return Err(upstream("empty audio source"));
        }
        file.sync_all().await.map_err(|_| ApiError::busy())?;
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(90), work)
        .await
        .map_err(|_| failed())?
}

/// ffmpeg, restricted to local files and audio formats, to a 192 kbit/s MP3 of at most 96 MiB.
async fn convert(original: &Path, converted: &Path) -> Result<()> {
    let refused = || {
        ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::DecodeFailed)
            .detail("source could not be imported as audio")
    };
    let mut child = tokio::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
        ])
        .args([
            "-format_whitelist",
            "mp3,flac,wav,ogg,mov,matroska,webm,aac",
            "-i",
        ])
        .arg(original)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-sn",
            "-fs",
            "100663296",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "192k",
        ])
        .arg(converted)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| refused())?;
    let status = match tokio::time::timeout(Duration::from_secs(120), child.wait()).await {
        Ok(status) => status.map_err(|_| refused())?,
        Err(_) => {
            let _ = child.kill().await;
            return Err(refused());
        }
    };
    if !status.success() {
        return Err(refused());
    }
    Ok(())
}

/// Title, artist, album and album artist as 0.X wrote them, plus the identities the catalogue
/// states, in ID3v2.4 frames Navidrome reads.
pub(crate) fn tag_mp3(file: &Path, meta: &Track) -> std::io::Result<()> {
    use id3::{
        Frame, Tag, TagLike, Version,
        frame::{ExtendedText, UniqueFileIdentifier},
    };
    let mut tag = Tag::new();
    tag.set_title(&meta.title);
    tag.set_artist(&meta.artist);
    tag.set_album(if meta.album.is_empty() {
        DEFAULT_ALBUM
    } else {
        &meta.album
    });
    tag.set_album_artist(&meta.artist);
    if !meta.artist_mbids.is_empty() {
        tag.add_frame(ExtendedText {
            description: "MusicBrainz Artist Id".into(),
            value: meta.artist_mbids.join("\u{0}"),
        });
    }
    if let Some(mbid) = &meta.recording_mbid {
        tag.add_frame(UniqueFileIdentifier {
            owner_identifier: "http://musicbrainz.org".into(),
            identifier: mbid.as_bytes().to_vec(),
        });
    }
    if let Some(isrc) = &meta.isrc {
        tag.add_frame(Frame::text("TSRC", isrc));
    }
    tag.write_to_path(file, Version::Id3v24)
        .map_err(|e| std::io::Error::other(e.to_string()))
}

pub(super) fn free_bytes(path: &Path) -> std::io::Result<u64> {
    let st = rustix::fs::statvfs(path)?;
    Ok(st.f_bavail.saturating_mul(st.f_frsize))
}

/// Save an authorised HTTP source into the person's own library, sharing a copy another library
/// already saved instead of fetching it again (#18).
pub(super) async fn save(
    State(s): State<App>,
    UrlPath(source_id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let catalogue = &s.library.catalogue;
    let record = catalogue.allowed("authorized_http", &source_id, "persist")?;
    let mut fields = record["metadata"].clone();
    if let Some(map) = fields.as_object_mut() {
        map.insert("source".into(), json!("authorized_http"));
        map.insert("source_id".into(), json!(source_id));
    }
    let meta: Track =
        serde_json::from_value(fields).map_err(|_| unavailable("invalid source catalog entry"))?;
    if meta.source != Source::AuthorizedHttp {
        return Err(invalid());
    }
    let owned = require_library(&s, &p, &grant).await?;
    let source = format!("authorized_http:{source_id}");
    let _reservation = s.library.saves.reserve(owned.local_id, source.clone())?;
    require_unpublished(&s, &owned, source.clone()).await?;
    let _slot = s
        .library
        .saves
        .slots
        .acquire()
        .await
        .map_err(|_| ApiError::busy())?;
    let known = scan::matching_songs(&s, &grant, &meta.artist, &meta.title).await?;
    if !known.is_empty() {
        return Err(conflict("this recording is already in your library"));
    }
    let key = files::store_key("http", &source_id);
    let music = s.config.music.clone();
    let lookup = (music.clone(), key.clone());
    let existing = tokio::task::spawn_blocking(move || files::stored(&lookup.0, &lookup.1))
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|_| ApiError::busy())?;
    // Staging lives on disk under the data directory, never in memory or a RAM-backed /tmp.
    let staging_root = s.config.data.join("staging");
    tokio::fs::create_dir_all(&staging_root)
        .await
        .map_err(|_| ApiError::busy())?;
    let stage = tempfile::Builder::new()
        .prefix("music-import-")
        .tempdir_in(&staging_root)
        .map_err(|_| ApiError::busy())?;
    let (stored_name, created) = match existing {
        Some(name) => (name, false),
        None => {
            let original = stage.path().join("source");
            let converted = stage.path().join("audio.mp3");
            fetch(&s, catalogue.audio_url(&source_id, "persist")?, &original).await?;
            convert(&original, &converted).await?;
            let size = tokio::fs::metadata(&converted)
                .await
                .map_err(|_| ApiError::busy())?
                .len();
            if size >= CONVERTED_BYTES {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    ErrorCode::InvalidCommand,
                )
                .detail("import exceeds converted audio size limit"));
            }
            let (root, reserve) = (owned.root.clone(), catalogue.config.free_reserve);
            let (tagged, meta_copy, store_music, store_key) =
                (converted.clone(), meta.clone(), music.clone(), key.clone());
            tokio::task::spawn_blocking(move || -> Result<(String, bool)> {
                let free = free_bytes(&root).map_err(|_| ApiError::busy())?;
                if free < size.saturating_add(reserve) {
                    return Err(ApiError::new(
                        StatusCode::INSUFFICIENT_STORAGE,
                        ErrorCode::StorageFailed,
                    )
                    .detail("library free space reserve reached"));
                }
                tag_mp3(&tagged, &meta_copy).map_err(|_| ApiError::busy())?;
                files::store_copy(&store_music, &tagged, &store_key).map_err(|_| ApiError::busy())
            })
            .await
            .map_err(|_| ApiError::busy())??
        }
    };
    // Permissions and the grant may have changed while fetching and converting.
    let release = |music: std::path::PathBuf, name: String| async move {
        if created {
            let _ =
                tokio::task::spawn_blocking(move || files::release_unlinked(&music, &name)).await;
        }
    };
    let checked = async {
        require_library(&s, &p, &grant).await?;
        catalogue.allowed("authorized_http", &source_id, "persist")?;
        Ok::<_, ApiError>(())
    }
    .await;
    if let Err(e) = checked {
        release(music, stored_name).await;
        return Err(e);
    }
    let artist = files::sanitize(&meta.artist);
    let stem = files::sanitize(&meta.title);
    let name = files::library_name(&stem, &stored_name).map_err(|_| ApiError::busy())?;
    let relative = format!("{artist}/{name}");
    // Record the destination before linking, so a restart tells an unfinished intention from a
    // published file that is not indexed yet.
    let (library, intent_source, intent_path) = (owned.local_id, source.clone(), relative.clone());
    s.store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO publication_intents(library_id,source,path,created_at_ms) VALUES(?,?,?,?)
                 ON CONFLICT DO NOTHING",
                params![library, intent_source, intent_path, now_ms()],
            )?;
            Ok(())
        })?
        .await?;
    if let Err(e) = still_valid(&s, &p).await {
        release(music, stored_name).await;
        return Err(e);
    }
    let (link_music, root, link_stored, link_artist, link_name) = (
        music.clone(),
        owned.root.clone(),
        stored_name.clone(),
        artist.clone(),
        name.clone(),
    );
    let linked = tokio::task::spawn_blocking(move || {
        files::link(&link_music, &root, &link_stored, &link_artist, &link_name)
    })
    .await
    .map_err(|_| ApiError::busy())?;
    if linked.is_err() {
        release(music, stored_name).await;
        return Err(ApiError::busy());
    }
    drop(stage);
    // Saved even if the scan that follows is temporarily unavailable.
    let indexed = match scan::scanner(&s, &grant).await {
        Ok(who) => {
            let folder = owned.root.join(&artist);
            let targets = scan::scan_target(owned.navidrome_id, &owned.root, &folder)
                .into_iter()
                .collect();
            scan::scan_until(
                &s,
                &who,
                scan::Wait {
                    targets,
                    fallback: true,
                    limit: Duration::from_secs(20),
                },
                || async {
                    let now = scan::matching_songs(&s, &grant, &meta.artist, &meta.title).await?;
                    Ok(now.difference(&known).next().is_some())
                },
            )
            .await
        }
        Err(_) => false,
    };
    Ok(Json(json!({"saved": true, "indexed": indexed})))
}

#[cfg(test)]
mod unit {
    use super::*;

    fn catalogue(dir: &Path, body: Value, youtube: &[&str]) -> Catalogue {
        let file = dir.join("sources.json");
        std::fs::write(&file, body.to_string()).unwrap();
        Catalogue::new(SourcesConfig {
            file: Some(file),
            youtube: youtube.iter().map(|s| (*s).to_owned()).collect(),
            ..SourcesConfig::default()
        })
    }

    #[test]
    fn capabilities_follow_the_administrator_and_reload_on_change() {
        let dir = tempfile::tempdir().unwrap();
        let entry = json!({"authorization":"CC BY 4.0","stream":true,"offline":false,"cache":true,"persist":true,
            "url":"https://audio.example/a.mp3","metadata":{"artist":"Ola Lenta","title":"Remoto","album":""}});
        let c = catalogue(
            dir.path(),
            json!({"authorized_http:cc-1": entry}),
            &["stream"],
        );
        assert_eq!(
            c.capabilities("authorized_http", "cc-1").unwrap(),
            json!({"stream":true,"offline":false,"cache":true,"persist":true})
        );
        assert_eq!(
            c.capabilities("youtube", "dQw4w9WgXcQ").unwrap(),
            json!({"stream":true,"offline":false,"cache":false,"persist":false})
        );
        assert_eq!(
            c.capabilities("youtube", "short").unwrap(),
            json!({"stream":false,"offline":false,"cache":false,"persist":false})
        );
        assert_eq!(
            c.capabilities("navidrome", "x").unwrap()["persist"],
            json!(false)
        );
        assert_eq!(c.public_tracks("remoto ola").unwrap().len(), 1);
        assert!(c.public_tracks("otra").unwrap().is_empty());
        assert!(c.audio_url("cc-1", "persist").is_ok());
        // Revocation takes effect at the next check.
        std::thread::sleep(Duration::from_millis(10));
        let revoked = json!({"authorized_http:cc-1": {"authorization":"","stream":true,"persist":true,
            "url":"https://audio.example/a.mp3","metadata":{"artist":"Ola Lenta","title":"Remoto"}}});
        std::fs::write(dir.path().join("sources.json"), revoked.to_string()).unwrap();
        assert_eq!(
            c.capabilities("authorized_http", "cc-1").unwrap()["stream"],
            json!(false)
        );
        assert_eq!(
            c.allowed("authorized_http", "cc-1", "persist")
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert!(c.public_tracks("").unwrap().is_empty());
    }

    #[test]
    fn urls_need_https_unless_the_administrator_allows_http() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = catalogue(
            dir.path(),
            json!({
                "authorized_http:plain": {"authorization":"x","persist":true,"url":"http://audio.example/a.mp3","metadata":{}},
                "authorized_http:user": {"authorization":"x","persist":true,"url":"https://u:p@audio.example/a","metadata":{}},
                "authorized_http:frag": {"authorization":"x","persist":true,"url":"https://audio.example/a#x","metadata":{}}
            }),
            &[],
        );
        for key in ["plain", "user", "frag"] {
            assert_eq!(
                c.audio_url(key, "persist").unwrap_err().status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        c.config.allow_http = true;
        assert!(c.audio_url("plain", "persist").is_ok());
        assert_eq!(
            c.audio_url("missing", "persist").unwrap_err().status(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn tags_are_readable_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.mp3");
        std::fs::write(&file, [0xFFu8, 0xFB, 0x90, 0x00].repeat(64)).unwrap();
        let meta: Track =
            serde_json::from_value(json!({"source":"authorized_http","source_id":"cc-1",
            "title":"Remoto","artist":"Ola Lenta","isrc":"ESA012600001",
            "recording_mbid":"6b1f0d5e-0000-4000-8000-00000000a001"}))
            .unwrap();
        tag_mp3(&file, &meta).unwrap();
        use id3::TagLike;
        let tag = id3::Tag::read_from_path(&file).unwrap();
        assert_eq!(
            (tag.title(), tag.artist(), tag.album(), tag.album_artist()),
            (
                Some("Remoto"),
                Some("Ola Lenta"),
                Some("Singles"),
                Some("Ola Lenta")
            )
        );
        assert_eq!(
            tag.get("TSRC").and_then(|f| f.content().text()),
            Some("ESA012600001")
        );
        assert!(
            tag.unique_file_identifiers()
                .any(|u| u.identifier == b"6b1f0d5e-0000-4000-8000-00000000a001")
        );
    }
}
