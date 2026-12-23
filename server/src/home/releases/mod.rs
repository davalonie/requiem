//! «Novedades para ti» (#89): the releases of the last and next four weeks by the artists an
//! account listens to and the ones similar to them (0.X `homelab/releases.py`, without Deezer).
//!
//! - **Shared and private.** Releases live in `cache.db`, refreshed once a day per artist
//!   ([`refresh`]); an account only keeps which artists it follows and which releases it already
//!   has ([`prepare`]). Nothing about an account goes with a request.
//! - **Shown as it is found.** The list is chosen when it is read ([`rules::choose`]), so the
//!   releases of each artist appear as soon as that artist is ready.
//! - **Switched off.** With the providers off, for the installation or the person, nothing is
//!   asked and nothing kept is shown.
mod refresh;
mod rules;
#[cfg(test)]
mod tests;

use super::*;
use jiff::civil::Date;
use refresh::{Artist, DAY_MS, Patience};
use requiem_engine::{matching::Recording, text::normalized};
use requiem_providers::{Mbid, ProviderId};
use rules::{Kind, Row, Song, release_key};

/// After a failure the calendar is prepared again in an hour instead of the next day.
const RETRY_MS: i64 = 3600 * 1000;
/// Failed artists in a row after which a pass stops waiting for providers.
const STRIKES: usize = 2;
/// Similar artists followed, besides the listened ones.
const SIMILAR: usize = 20;
/// Releases whose songs one person may have in preparation, and on the whole server.
const RESOLVING_EACH: usize = 2;
const RESOLVING: usize = 2;
/// Song lists kept in memory, for a day (five minutes when a provider failed).
const RESOLVED: usize = 200;
const COVERS: usize = 4;
const COVER_BYTES: usize = 4 * 1024 * 1024;

#[cfg(test)]
pub(crate) type FakeImages = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

struct Resolved {
    until: Instant,
    items: Value,
}

pub(crate) struct Calendar {
    preparing: Mutex<HashSet<i64>>,
    /// One artist refreshed at a time: accounts preparing at once take turns.
    turn: tokio::sync::Semaphore,
    resolving: Mutex<HashSet<(i64, String)>>,
    resolved: Mutex<HashMap<(i64, String), Resolved>>,
    slots: tokio::sync::Semaphore,
    covers: tokio::sync::Semaphore,
    /// Tests only: pictures in place of the network.
    #[cfg(test)]
    pub(crate) images: Mutex<Option<FakeImages>>,
}
impl Default for Calendar {
    fn default() -> Self {
        Self {
            preparing: Mutex::default(),
            turn: tokio::sync::Semaphore::new(1),
            resolving: Mutex::default(),
            resolved: Mutex::default(),
            slots: tokio::sync::Semaphore::new(RESOLVING),
            covers: tokio::sync::Semaphore::new(COVERS),
            #[cfg(test)]
            images: Mutex::default(),
        }
    }
}

/// Clears an account's mark however its preparation ends.
struct Preparing(App, i64);
impl Drop for Preparing {
    fn drop(&mut self) {
        self.0
            .home
            .calendar
            .preparing
            .lock()
            .unwrap()
            .remove(&self.1);
    }
}
struct Resolving(App, (i64, String));
impl Drop for Resolving {
    fn drop(&mut self) {
        self.0
            .home
            .calendar
            .resolving
            .lock()
            .unwrap()
            .remove(&self.1);
    }
}

fn today() -> Date {
    jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .date()
}

fn unknown() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry).detail("Novedad no disponible")
}

/// Where a release's cover may come from: Cover Art Archive and YouTube Music, never a store.
fn image_host(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && (ProviderId::CoverArtArchive.allows(&host)
            || [".googleusercontent.com", ".ytimg.com", ".ggpht.com"]
                .iter()
                .any(|suffix| host.ends_with(suffix)))
}

// Reading ----------------------------------------------------------------------------------------

/// A release an account may open, with what its routes need.
struct Visible {
    row: Row,
    owned: bool,
    /// MusicBrainz dates it, so it is never an old record sold again.
    corroborated: bool,
    cover: Option<String>,
    /// Its YouTube Music page.
    page: Option<String>,
}

struct Follows {
    /// MBID → (name, listened rather than similar).
    artists: HashMap<String, (String, bool)>,
    owned: HashSet<String>,
}

fn follows(c: &Connection, account: i64) -> rusqlite::Result<Follows> {
    let artists = c
        .prepare_cached("SELECT artist_mbid,name,weight FROM calendar_artists WHERE account_id=?")?
        .query_map([account], |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get::<_, f64>(2)? >= 1.0)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let owned: Option<String> = c
        .query_row(
            "SELECT owned FROM calendar_state WHERE account_id=?",
            [account],
            |r| r.get(0),
        )
        .optional()?;
    let blocks = Blocks::read(c, account)?;
    let mut artists: HashMap<String, (String, bool)> = artists;
    artists.retain(|_, (name, _)| !blocks.artist(name));
    Ok(Follows {
        artists,
        owned: owned
            .and_then(|o| serde_json::from_str(&o).ok())
            .unwrap_or_default(),
    })
}

/// The confirmed releases of the followed artists; unconfirmed ones and reissues never leave the
/// cache.
fn releases(c: &Connection, follows: &Follows, since: &str) -> rusqlite::Result<Vec<Visible>> {
    let ids = json!(follows.artists.keys().collect::<Vec<_>>()).to_string();
    let mut q = c.prepare_cached(
        "SELECT r.public_id,r.title,r.credit,r.kind,r.date,r.tracks,r.cover,r.corroborated,a.artist_mbid,
         (SELECT external_id FROM release_sources s WHERE s.release_id=r.id AND s.provider='youtubeMusic' LIMIT 1)
         FROM release_artists a JOIN releases r ON r.id=a.release_id
         WHERE a.artist_mbid IN (SELECT value FROM json_each(?1)) AND r.status='confirmed'
         AND length(r.date)=10 AND r.date>=?2 ORDER BY r.id,a.position",
    )?;
    let mut rows = q.query(params![ids, since])?;
    let mut out: Vec<Visible> = Vec::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let artist: String = r.get(8)?;
        let Some((name, listened)) = follows.artists.get(&artist) else {
            continue;
        };
        let group = u8::from(!listened);
        if let Some(last) = out.last_mut()
            && last.row.id == id
        {
            last.row.followed.insert(name.clone());
            last.row.group = last.row.group.min(group);
            continue;
        }
        let (kind, date): (String, String) = (r.get(3)?, r.get(4)?);
        let (Some(kind), Some(date)) = (Kind::parse(&kind), rules::day(&date)) else {
            continue;
        };
        let cover: Option<String> = r.get(6)?;
        out.push(Visible {
            owned: follows.owned.contains(&id),
            corroborated: r.get(7)?,
            page: r.get(9)?,
            row: Row {
                id,
                title: r.get(1)?,
                credit: r.get(2)?,
                kind,
                date,
                tracks: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                has_cover: cover.is_some(),
                followed: [name.clone()].into(),
                group,
            },
            cover,
        });
    }
    Ok(out)
}

async fn visible(s: &App, account: i64) -> Result<Vec<Visible>> {
    let follows = s
        .store
        .facts
        .read(move |c| Ok(follows(c, account)?))?
        .await?;
    if follows.artists.is_empty() {
        return Ok(Vec::new());
    }
    // A page opened from the shelf stays readable a while after its release leaves it.
    let since = today()
        .checked_sub(jiff::Span::new().days(2 * rules::WINDOW))
        .map(|d| d.to_string())
        .unwrap_or_default();
    Ok(s.store
        .cache
        .read(move |c| Ok(releases(c, &follows, &since)?))?
        .await?)
}

async fn lookup(s: &App, account: i64, key: &str) -> Result<Visible> {
    if !providers::allowed(s, account).await {
        return Err(unknown());
    }
    visible(s, account)
        .await?
        .into_iter()
        .find(|v| v.row.id == key)
        .ok_or_else(unknown)
}

// Preparing --------------------------------------------------------------------------------------

/// Never prepared, a day old, or empty because the account had not listened to anything yet.
fn due(c: &Connection, account: i64, now: i64) -> rusqlite::Result<bool> {
    let state: Option<(i64, bool)> = c
        .query_row(
            "SELECT checked_at_ms,seeded FROM calendar_state WHERE account_id=?",
            [account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match state {
        None => true,
        Some((checked, _)) if now - checked >= DAY_MS => true,
        Some((_, seeded)) => !seeded && has_listen(c, account)?,
    })
}

async fn start(s: &App, p: &session::Principal, grant: &Credential) -> Result<bool> {
    let account = p.id;
    let calendar = &s.home.calendar;
    if calendar.preparing.lock().unwrap().contains(&account) {
        return Ok(true);
    }
    let now = now_ms();
    if !s
        .store
        .facts
        .read(move |c| Ok(due(c, account, now)?))?
        .await?
    {
        return Ok(false);
    }
    if !calendar.preparing.lock().unwrap().insert(account) {
        return Ok(true);
    }
    let marker = Preparing(s.clone(), account);
    let (s, p, grant) = (s.clone(), p.clone(), grant.clone());
    tokio::spawn(async move {
        let _marker = marker;
        let Ok(cx) = Context::open(&s, &p, &grant).await else {
            return;
        };
        // An expired session or a full store leaves the calendar as it was: due at the next visit.
        let _ = prepare(&cx).await;
    });
    Ok(true)
}

/// One account's daily pass: who it follows, each artist refreshed when due, and which of the
/// releases it already has.
struct Pass<'a> {
    cx: &'a Context<'a>,
    today: Date,
    followed: Vec<String>,
    /// Releases found in the library by this pass.
    owned: BTreeSet<String>,
    failed: bool,
    /// Artists in a row whose providers failed.
    strikes: usize,
}

async fn prepare(cx: &Context<'_>) -> Result<()> {
    let account = cx.p.id;
    let had_listen =
        cx.s.store
            .facts
            .write(move |c| {
                // Still due: only what this pass learns as it goes has a place to stay.
                c.execute(
                    "INSERT OR IGNORE INTO calendar_state(account_id,checked_at_ms,seeded) VALUES(?,0,0)",
                    [account],
                )?;
                Ok(has_listen(c, account)?)
            })?
            .await?;
    let mut pass = Pass {
        cx,
        today: today(),
        followed: Vec::new(),
        owned: BTreeSet::new(),
        failed: false,
        strikes: 0,
    };
    choices::evidence(cx).await?;
    let heard = profile::followed(cx.s, account).await?;
    let count = heard.len() as f64;
    for (position, h) in heard.iter().enumerate() {
        cx.active().await?;
        let seed = profile::identify(cx.s, account, h).await;
        pass.failed |= seed.status == "unavailable";
        if let Some(mbid) = seed.mbid.as_deref().and_then(Mbid::parse) {
            let weight = 2.0 - position as f64 / count;
            pass.follow(mbid, &seed.name, weight).await?;
        }
    }
    let profile = profile::build(cx.s, account).await?;
    pass.failed |= profile.partial || profile.state == "unavailable";
    let mut similar = profile.artists;
    similar.sort_by(|a, b| b.score.total_cmp(&a.score));
    similar.truncate(SIMILAR);
    let seeded = had_listen || !similar.is_empty();
    for artist in &similar {
        cx.active().await?;
        if let Some(mbid) = Mbid::parse(&artist.mbid) {
            pass.follow(mbid, &artist.name, artist.score.clamp(0.0, 0.99))
                .await?;
        }
    }
    pass.finish(seeded).await?;
    mixes::after_calendar(cx).await
}

impl Pass<'_> {
    async fn follow(&mut self, mbid: Mbid, name: &str, weight: f64) -> Result<()> {
        if self.followed.iter().any(|m| m == mbid.as_str()) {
            return Ok(());
        }
        self.followed.push(mbid.as_str().to_owned());
        let artist = Artist {
            mbid,
            name: name.to_owned(),
        };
        let current = {
            let _turn = self.cx.s.home.calendar.turn.acquire().await;
            let patience = if self.strikes < STRIKES {
                Patience::usual()
            } else {
                Patience::NONE
            };
            refresh::artist(self.cx, &artist, self.today, patience).await?
        };
        self.failed |= !current;
        self.strikes = if current { 0 } else { self.strikes + 1 };
        let found = self.in_library(&artist).await?;
        self.owned.extend(found.iter().cloned());
        let (account, p) = (self.cx.p.id, self.cx.p.clone());
        self.cx
            .s
            .store
            .facts
            .write(move |c| {
                if !p.valid(c, false)? {
                    return Ok(Err(ApiError::expired()));
                }
                let mut owned = follows(c, account)?.owned;
                owned.extend(found);
                // Known before the artist shows, so an owned release never flashes on the shelf.
                c.execute(
                    "UPDATE calendar_state SET owned=? WHERE account_id=?",
                    params![json!(owned).to_string(), account],
                )?;
                c.execute(
                    "INSERT INTO calendar_artists(account_id,artist_mbid,name,weight,updated_at_ms)
                     VALUES(?,?,?,?,?) ON CONFLICT(account_id,artist_mbid) DO UPDATE SET
                     name=excluded.name,weight=excluded.weight,updated_at_ms=excluded.updated_at_ms",
                    params![account, artist.mbid.as_str(), artist.name, weight, now_ms()],
                )?;
                Ok(Ok(()))
            })?
            .await?
    }

    /// This artist's releases that the person's library already holds: a record sold again that no
    /// source dates, or a new one already saved.
    async fn in_library(&self, artist: &Artist) -> Result<Vec<String>> {
        let follows = Follows {
            artists: [(artist.mbid.as_str().to_owned(), (artist.name.clone(), true))].into(),
            owned: HashSet::new(),
        };
        let since = self
            .today
            .checked_sub(jiff::Span::new().days(rules::WINDOW))
            .map(|d| d.to_string())
            .unwrap_or_default();
        let recent = self
            .cx
            .s
            .store
            .cache
            .read(move |c| Ok(releases(c, &follows, &since)?))?
            .await?;
        let mut owned = Vec::new();
        for v in recent {
            if v.corroborated || v.row.date > self.today {
                continue;
            }
            // A failed library lookup must not hide a release.
            let songs = self.cx.library(&v.row.title, 20).await.unwrap_or_default();
            let key = release_key(&v.row.title);
            if songs.iter().any(|s| {
                let text = |k: &str| s[k].as_str().unwrap_or("").to_owned();
                release_key(album_title(&text("album"))) == key
                    && rules::role(&text("artist"), &text("title"), &artist.name).is_some()
            }) {
                owned.push(v.row.id);
            }
        }
        Ok(owned)
    }

    async fn finish(self, seeded: bool) -> Result<()> {
        self.cx.active().await?;
        let now = now_ms();
        let checked = if self.failed {
            now - (DAY_MS - RETRY_MS)
        } else {
            now
        };
        let (account, p) = (self.cx.p.id, self.cx.p.clone());
        self.cx
            .s
            .store
            .facts
            .write(move |c| {
                if !p.valid(c, false)? {
                    return Ok(Err(ApiError::expired()));
                }
                // An unidentified artist may only be a provider's failure: who was followed stays.
                if !self.failed {
                    c.execute(
                        "DELETE FROM calendar_artists WHERE account_id=?
                         AND artist_mbid NOT IN (SELECT value FROM json_each(?))",
                        params![account, json!(self.followed).to_string()],
                    )?;
                }
                c.execute(
                    "INSERT INTO calendar_state(account_id,checked_at_ms,seeded,owned) VALUES(?,?,?,?)
                     ON CONFLICT(account_id) DO UPDATE SET checked_at_ms=excluded.checked_at_ms,
                     seeded=excluded.seeded,owned=excluded.owned",
                    params![account, checked, seeded, json!(self.owned).to_string()],
                )?;
                Ok(Ok(()))
            })?
            .await?
    }
}

/// An album tag without the store's « - Single» or « - EP».
fn album_title(album: &str) -> &str {
    album
        .strip_suffix(" - Single")
        .or_else(|| album.strip_suffix(" - EP"))
        .unwrap_or(album)
}

// Routes -----------------------------------------------------------------------------------------

pub(super) async fn listing(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    if !providers::allowed(&s, p.id).await {
        return Ok(Json(json!({"preparing": false, "items": []})));
    }
    let preparing = start(&s, &p, &grant).await?;
    let today = today();
    let candidates = visible(&s, p.id)
        .await?
        .into_iter()
        .filter(|v| !v.owned)
        .map(|v| v.row)
        .collect();
    let items: Vec<Value> = rules::choose(candidates, today)
        .into_iter()
        .map(|r| {
            json!({"id": r.id, "title": r.title, "artist": r.credit, "type": r.kind.shown(),
                   "date": r.date.to_string(), "upcoming": r.date > today, "hasCover": r.has_cover})
        })
        .collect();
    Ok(Json(json!({"preparing": preparing, "items": items})))
}

/// A release's songs as the player can stream them: the library's, then the release's own YouTube
/// Music page, then a search. Found in the background; the client asks again meanwhile.
pub(super) async fn tracks(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let release = lookup(&s, p.id, &key).await?;
    if release.row.date > today() {
        return Err(
            ApiError::new(StatusCode::CONFLICT, ErrorCode::InvalidCommand)
                .detail("Todavia no se ha publicado"),
        );
    }
    let calendar = &s.home.calendar;
    let mine = (p.id, key);
    {
        let mut resolved = calendar.resolved.lock().unwrap();
        let now = Instant::now();
        resolved.retain(|_, r| r.until > now);
        if let Some(r) = resolved.get(&mine) {
            return Ok(Json(json!({"items": r.items, "preparing": false})));
        }
    }
    {
        let mut resolving = calendar.resolving.lock().unwrap();
        if !resolving.contains(&mine) {
            if resolving.iter().filter(|(a, _)| *a == p.id).count() >= RESOLVING_EACH {
                return Err(ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    ErrorCode::InvalidCommand,
                )
                .detail("Hay dos listas en preparacion"));
            }
            resolving.insert(mine.clone());
            let marker = Resolving(s.clone(), mine);
            tokio::spawn(resolve(s.clone(), p, grant, release, marker));
        }
    }
    Ok(Json(json!({"items": [], "preparing": true})))
}

/// How a printed credit may be read: whole, with «&» between two artists, or its first name alone
/// with no guests (a source that lists more, or in another order, has the same recording).
fn readings(song: &Song, release: &Row) -> Vec<Recording> {
    let split = song.artist.replace(" & ", ", ");
    let first = split.split(',').next().unwrap_or("").trim().to_owned();
    [
        (song.title.clone(), song.artist.clone()),
        (song.title.clone(), split),
        (rules::without_guests(&song.title), first),
    ]
    .into_iter()
    .filter(|(_, artist)| !artist.is_empty())
    .map(|(title, artist)| Recording {
        source: "calendar".into(),
        source_id: release.id.clone(),
        title,
        artist,
        album: release.title.clone(),
        duration: song.duration,
        isrc: None,
        recording_mbid: None,
    })
    .collect()
}

/// The first `limit` songs of a release that can be played, and whether something was left unasked
/// by a failure. `known` holds songs already located, by the artist and title each was found for.
async fn locate(
    cx: &Context<'_>,
    release: Visible,
    limit: usize,
    known: &HashMap<(String, String), &Entry>,
) -> Result<(Vec<Entry>, bool)> {
    let mut row = release.row;
    if row.tracks.is_empty() && row.kind == Kind::Single {
        row.tracks.push(Song {
            title: row.title.clone(),
            artist: row.credit.clone(),
            duration: None,
        });
    }
    let mut incomplete = row.tracks.is_empty();
    let wanted: Vec<(Vec<Recording>, Option<&Entry>)> = row
        .tracks
        .iter()
        .take(limit)
        .map(|song| {
            let readings = readings(song, &row);
            let found = readings
                .first()
                .and_then(|r| known.get(&(normalized(&r.artist), normalized(&r.title))))
                .copied();
            (readings, found)
        })
        .collect();
    let youtube = !cx.s.config.sources.youtube.is_empty();
    let page = match &release.page {
        Some(id) if youtube && wanted.iter().any(|(_, found)| found.is_none()) => {
            cx.helper("album", json!({"browseId": id})).await
        }
        _ => None,
    };
    let listed: Vec<catalog::Track> = page
        .as_ref()
        .and_then(|a| a["tracks"].as_array())
        .into_iter()
        .flatten()
        .filter(|t| t["videoId"].as_str().is_some_and(|v| cx.streamable(v)))
        .filter_map(|t| {
            let mut t = t.clone();
            t["album"] = json!(row.title);
            build::youtube_track(&t)
        })
        .collect();
    let mut songs = Vec::new();
    for (readings, found) in wanted {
        if let Some(entry) = found {
            songs.push(entry.clone());
            continue;
        }
        let (entry, outcome) = build::resolve_among(cx, &readings, &listed).await?;
        incomplete |= outcome == "provider_error";
        songs.extend(entry);
    }
    Ok((songs, incomplete))
}

/// The first songs of each release already out, the listened artists' and the latest first, for the
/// weekly radar.
pub(super) async fn radar(
    cx: &Context<'_>,
    known: &HashMap<(String, String), &Entry>,
) -> Result<Vec<Vec<Entry>>> {
    let today = today();
    let mut open: HashMap<String, Visible> = HashMap::new();
    let mut candidates = Vec::new();
    for v in visible(cx.s, cx.p.id).await? {
        if !v.owned && v.row.date <= today {
            candidates.push(v.row.clone());
            open.insert(v.row.id.clone(), v);
        }
    }
    let mut songs = Vec::new();
    for row in rules::choose(candidates, today) {
        if let Some(release) = open.remove(&row.id) {
            let limit = if row.kind == Kind::Single {
                1
            } else {
                build::PER_ARTIST
            };
            songs.push(locate(cx, release, limit, known).await?.0);
            cx.active().await?;
        }
    }
    Ok(songs)
}

async fn resolve(
    s: App,
    p: session::Principal,
    grant: Credential,
    release: Visible,
    marker: Resolving,
) {
    let calendar = &s.home.calendar;
    let Ok(_slot) = calendar.slots.acquire().await else {
        return;
    };
    let Ok(cx) = Context::open(&s, &p, &grant).await else {
        return;
    };
    let Ok((found, incomplete)) = locate(&cx, release, usize::MAX, &HashMap::new()).await else {
        return;
    };
    let items = found
        .into_iter()
        .map(|e| json!({"track": e.track, "cover": e.cover}))
        .collect();
    let lasts = Duration::from_secs(if incomplete { 300 } else { 24 * 3600 });
    let mut resolved = calendar.resolved.lock().unwrap();
    if resolved.len() >= RESOLVED
        && let Some(oldest) = resolved
            .iter()
            .min_by_key(|(_, r)| r.until)
            .map(|(k, _)| k.clone())
    {
        resolved.remove(&oldest);
    }
    resolved.insert(
        marker.1.clone(),
        Resolved {
            until: Instant::now() + lasts,
            items: Value::Array(items),
        },
    );
}

pub(super) async fn cover(
    State(s): State<App>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Response> {
    let p = session::current(&s, &headers).await?;
    let url = lookup(&s, p.id, &key).await?.cover.ok_or_else(unknown)?;
    let bytes = {
        let _slot = s.home.calendar.covers.acquire().await;
        picture(&s, &url, image_host, &[]).await?
    };
    let jpeg = tokio::task::spawn_blocking(move || crate::playlists::covers::jpeg(&bytes))
        .await
        .map_err(|_| unknown())?
        .map_err(|_| unknown())?;
    crate::library::still_valid(&s, &p).await?;
    let mut response = (
        [
            (axum::http::header::CONTENT_TYPE, "image/jpeg"),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        jpeg,
    )
        .into_response();
    response
        .extensions_mut()
        .insert(crate::library::KeepCacheControl);
    Ok(response)
}

/// A picture's bytes, following redirects only to the hosts it may come from. 404 when there is no
/// such picture, another status when it could not be fetched.
pub(crate) async fn picture(
    s: &App,
    url: &str,
    from: fn(&str) -> bool,
    headers: &[(String, String)],
) -> Result<Vec<u8>> {
    let failed = || {
        ApiError::new(StatusCode::BAD_GATEWAY, ErrorCode::NetworkUnavailable)
            .detail("cover unavailable")
    };
    #[cfg(test)]
    if let Some(fake) = s.home.calendar.images.lock().unwrap().clone() {
        return fake(url).ok_or_else(failed);
    }
    let mut url = reqwest::Url::parse(url).map_err(|_| unknown())?;
    for _ in 0..5 {
        if !from(url.as_str()) {
            return Err(unknown());
        }
        let mut response = s
            .clients
            .media_get(url.clone(), headers, None)
            .await
            .map_err(|_| failed())?;
        if response.status().is_redirection() {
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| url.join(v).ok());
            url = next.ok_or_else(failed)?;
            // The archive names some of its hosts without TLS.
            if url.scheme() == "http" {
                let _ = url.set_scheme("https");
            }
            continue;
        }
        match response.status().as_u16() {
            200 => {}
            401 | 403 | 408 | 429 | 500..=599 => return Err(failed()),
            _ => return Err(unknown()),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
            if bytes.len() + chunk.len() > COVER_BYTES {
                return Err(failed());
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(bytes);
    }
    Err(failed())
}
