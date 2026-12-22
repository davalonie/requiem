//! Photos of the artists the library has none of (#51).
//!
//! - **The library first.** An artist with a picture in Navidrome keeps it, with its permissions.
//! - **Who it is.** The MusicBrainz id its files carry, or a MusicBrainz artist with that name and
//!   one of the titles this person has ([`home::identify`]). A name alone gives no face: a homonym
//!   keeps the default picture.
//! - **Which photo.** The one of the artist's Wikidata item, from Wikimedia Commons, only with a
//!   licence that allows showing it. Author, licence and page go with it.
//! - **When.** In the background, one artist at a time, for the lists and pages somebody opens.
//!   Nothing waits for a photo, and a failure leaves the artist without one.
//! - **Who asks.** Only this server, and only what the providers' switches allow
//!   ([`crate::providers`]): switched off, no photo is looked for or served.
use super::{artists::Index, *};
use crate::{
    home::{self, Heard},
    playlists::covers,
    providers::{self, Lookup, Why},
};
use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use requiem_providers::{Answer, Capability, LicensedImage, Mbid, Query};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    time::{Duration, Instant},
};

/// A digest of an artist's name and some of its titles.
pub(super) type Evidence = [u8; 16];

const PREFIX: &str = "requiem-photo-";
/// Artists waiting for their turn, and how many one visit to the list adds.
const QUEUE: usize = 500;
const EACH_VISIT: usize = 200;
/// Titles kept as evidence of who an artist is.
const TITLES: usize = 50;
/// Failures in a row after which the search rests, and for how long.
const STRIKES: usize = 2;
const REST: Duration = Duration::from_secs(15 * 60);
const PATIENCE: Duration = Duration::from_secs(20);
const DAY_MS: i64 = 24 * 3600 * 1000;
const FOUND_MS: i64 = 30 * DAY_MS;
const NOT_FOUND_MS: i64 = 14 * DAY_MS;
/// The longest side of each size kept; a list asks for at most the small one.
const LARGE: u32 = 500;
const SMALL: u32 = 256;

struct Wanted {
    account: i64,
    evidence: Evidence,
    who: Heard,
}

#[derive(Default)]
struct Waiting {
    list: VecDeque<Wanted>,
    /// The artist being looked for.
    now: Option<Evidence>,
    running: bool,
    rest_until: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct Photos {
    waiting: std::sync::Mutex<Waiting>,
}
impl Photos {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pending(&self, evidence: &Evidence) -> bool {
        let waiting = self.lock();
        waiting.now.as_ref() == Some(evidence)
            || waiting.list.iter().any(|w| w.evidence == *evidence)
    }

    #[cfg(test)]
    pub(super) fn idle(&self) -> bool {
        !self.lock().running
    }

    /// Starts or ends a rest.
    #[cfg(test)]
    pub(super) fn pause_for_tests(&self, rest: bool) {
        self.lock().rest_until = rest.then(|| Instant::now() + REST);
    }
}

pub(super) fn evidence(name: &str, mbid: Option<&str>, titles: &BTreeSet<&str>) -> Evidence {
    let mut hash = Sha256::new();
    match mbid {
        Some(mbid) => hash.update(mbid),
        None => {
            hash.update(name);
            for title in titles.iter().take(TITLES) {
                hash.update([0]);
                hash.update(title);
            }
        }
    }
    let mut out = [0; 16];
    out.copy_from_slice(&hash.finalize()[..16]);
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// A photo as a client gets it: the cover to ask for, and whose it is.
pub(super) struct Photo {
    pub(super) cover: String,
    pub(super) credit: Value,
}

#[derive(Default)]
pub(super) struct Face {
    pub(super) photo: Option<Photo>,
    /// Nobody looked yet, or long ago.
    due: bool,
    /// Asks for this photo again, while it is being looked for.
    pub(super) key: Option<String>,
}

fn face(c: &rusqlite::Connection, evidence: &Evidence, now: i64) -> rusqlite::Result<Face> {
    let mut q = c.prepare_cached(
        "SELECT p.artist_mbid IS NULL,p.expires_at_ms,h.expires_at_ms,h.token,h.author,h.license,
         h.license_url,h.page FROM artist_portraits p
         LEFT JOIN artist_photos h ON h.artist_mbid=p.artist_mbid WHERE p.evidence=?",
    )?;
    let found = q
        .query_row([&evidence[..]], |r| {
            let (nobody, known_until): (bool, i64) = (r.get(0)?, r.get(1)?);
            let photo_until: Option<i64> = r.get(2)?;
            let text = |i| r.get::<_, Option<String>>(i);
            let photo = match r.get::<_, Option<Vec<u8>>>(3)? {
                None => None,
                Some(token) => Some(Photo {
                    cover: format!("{PREFIX}{}", hex(&token)),
                    credit: json!({"author": text(4)?, "license": text(5)?,
                                   "licenseUrl": text(6)?, "page": text(7)?}),
                }),
            };
            Ok(Face {
                photo,
                due: known_until <= now || (!nobody && photo_until.is_none_or(|t| t <= now)),
                key: None,
            })
        })
        .optional()?;
    Ok(found.unwrap_or(Face {
        due: true,
        ..Face::default()
    }))
}

async fn faces(s: &Server, wanted: Vec<Evidence>) -> Option<Vec<Face>> {
    let now = now_ms();
    let read = s.store.cache.read(move |c| {
        let faces = wanted.iter().map(|e| face(c, e, now));
        Ok(faces.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    read.ok()?.await.ok()
}

/// The photos known for the artists of a library without a picture, all or `only` one. The rest
/// are looked for behind; one alone goes first. Empty when switched off or when anything fails.
pub(super) async fn find(
    s: &App,
    account: i64,
    index: &Index,
    only: Option<&str>,
) -> HashMap<String, Face> {
    let faceless: Vec<(String, Evidence)> = index
        .faceless
        .iter()
        .filter(|(id, _)| only.is_none_or(|one| one == id.as_str()))
        .map(|(id, evidence)| (id.clone(), *evidence))
        .collect();
    if faceless.is_empty() || !s.providers.photos() || !providers::allowed(s, account).await {
        return HashMap::new();
    }
    let evidence = faceless.iter().map(|(_, e)| *e).collect();
    let Some(faces) = faces(s, evidence).await else {
        return HashMap::new();
    };
    let mut wanted = Vec::new();
    for ((id, evidence), _) in faceless.iter().zip(&faces).filter(|(_, face)| face.due) {
        if wanted.len() >= EACH_VISIT {
            break;
        }
        if s.library.photos.pending(evidence) && only.is_none() {
            continue;
        }
        if let Some(who) = index.heard(id, TITLES) {
            wanted.push(Wanted {
                account,
                evidence: *evidence,
                who,
            });
        }
    }
    want(s, wanted, only.is_some());
    faceless
        .into_iter()
        .zip(faces)
        .map(|((id, evidence), mut face)| {
            if only.is_some() && face.photo.is_none() && s.library.photos.pending(&evidence) {
                face.key = Some(hex(&evidence));
            }
            (id, face)
        })
        .collect()
}

/// `requiemArtistPhoto`: the photo of the artist a page is open on, once it is found.
pub(super) async fn look_again(s: &App, account: i64, key: &str) -> Result<Value> {
    let evidence = unhex(key).ok_or_else(invalid)?;
    let mut answer = json!({"pending": s.library.photos.pending(&evidence)});
    if s.providers.photos()
        && providers::allowed(s, account).await
        && let Some(photo) = faces(s, vec![evidence])
            .await
            .and_then(|mut f| f.pop()?.photo)
    {
        answer["coverArt"] = json!(photo.cover);
        answer["credit"] = photo.credit;
    }
    Ok(json!({"subsonic-response": {"status": "ok", "photo": answer}}))
}

/// The bytes of a photo. Only a person whose library lists the artist was given its name.
pub(super) async fn serve(
    s: &App,
    p: &session::Principal,
    cover: &str,
    size: Option<u32>,
) -> Option<Result<Response>> {
    let token = cover.strip_prefix(PREFIX)?;
    let missing = || ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry);
    let Some(token) = unhex(token) else {
        return Some(Err(missing()));
    };
    Some(
        bytes(s, p, token, size.is_some_and(|n| n <= SMALL))
            .await
            .and_then(|b| b.ok_or_else(missing)),
    )
}

async fn bytes(
    s: &App,
    p: &session::Principal,
    token: [u8; 16],
    small: bool,
) -> Result<Option<Response>> {
    if !providers::allowed(s, p.id).await {
        return Ok(None);
    }
    let column = if small { "small" } else { "image" };
    let found: Option<(Vec<u8>, i64)> = s
        .store
        .cache
        .read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {column},used_at_ms FROM artist_photos WHERE token=?"),
                [&token[..]],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })?
        .await?;
    let Some((image, used)) = found else {
        return Ok(None);
    };
    let now = now_ms();
    if now - used > DAY_MS {
        // Which photos to keep when they are too many.
        let _ = s.store.cache.write(move |c| {
            c.execute(
                "UPDATE artist_photos SET used_at_ms=? WHERE token=?",
                params![now, &token[..]],
            )?;
            Ok(())
        });
    }
    still_valid(s, p).await?;
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
        (header::CACHE_CONTROL, "private, max-age=604800"),
    ];
    let mut response = (headers, image).into_response();
    response.extensions_mut().insert(KeepCacheControl);
    Ok(Some(response))
}

// Looking ----------------------------------------------------------------------------------------

fn want(s: &App, list: Vec<Wanted>, first: bool) {
    let mut waiting = s.library.photos.lock();
    if list.is_empty() || waiting.rest_until.is_some_and(|t| t > Instant::now()) {
        return;
    }
    for one in list {
        if waiting.now == Some(one.evidence) {
            continue;
        }
        waiting.list.retain(|w| w.evidence != one.evidence);
        if first {
            waiting.list.push_front(one);
        } else if waiting.list.len() < QUEUE {
            waiting.list.push_back(one);
        }
    }
    waiting.list.truncate(QUEUE);
    if !waiting.running && !waiting.list.is_empty() {
        waiting.running = true;
        tokio::spawn(work(s.clone()));
    }
}

/// Lets another search start should this one end in a panic.
struct Working(App);
impl Drop for Working {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut waiting = self.0.library.photos.lock();
            waiting.running = false;
            waiting.now = None;
        }
    }
}

async fn work(s: App) {
    let _working = Working(s.clone());
    let mut strikes = 0;
    loop {
        let next = {
            let mut waiting = s.library.photos.lock();
            let next = waiting.list.pop_front();
            waiting.now = next.as_ref().map(|w| w.evidence);
            waiting.running = next.is_some();
            next
        };
        let Some(next) = next else {
            return;
        };
        match look(&s, &next).await {
            Ok(()) => strikes = 0,
            Err(why) => {
                strikes += 1;
                if strikes >= STRIKES || !why.passes() {
                    // Whoever opens the list later puts them back.
                    *s.library.photos.lock() = Waiting {
                        rest_until: Some(Instant::now() + REST),
                        ..Waiting::default()
                    };
                    return;
                }
            }
        }
    }
}

/// Finds who the artist is and its photo, and keeps both, found or not. `Err` when a provider did
/// not answer: nothing is learned.
async fn look(s: &App, wanted: &Wanted) -> std::result::Result<(), Why> {
    let account = wanted.account;
    if !providers::allowed(s, account).await {
        return Ok(());
    }
    let (now, evidence) = (now_ms(), wanted.evidence);
    let known = s.store.cache.read(move |c| {
        Ok(c.query_row(
            "SELECT artist_mbid FROM artist_portraits WHERE evidence=? AND expires_at_ms>?",
            params![&evidence[..], now],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?)
    });
    let known = match known {
        Ok(read) => read.await.ok().flatten(),
        Err(_) => None,
    };
    let mbid = match known {
        Some(mbid) => mbid,
        None => {
            let seed = home::identify(s, account, &wanted.who).await;
            if let Some(why) = seed.trouble {
                return Err(why);
            }
            let mbid = seed.mbid.filter(|_| seed.status == "identified");
            let until = now
                + if mbid.is_some() {
                    FOUND_MS
                } else {
                    NOT_FOUND_MS
                };
            let keep = mbid.clone();
            write(s, move |c| {
                c.execute(
                    "INSERT INTO artist_portraits(evidence,artist_mbid,expires_at_ms) VALUES(?,?,?)
                     ON CONFLICT(evidence) DO UPDATE SET artist_mbid=excluded.artist_mbid,
                     expires_at_ms=excluded.expires_at_ms",
                    params![&evidence[..], keep, until],
                )
            })
            .await;
            mbid
        }
    };
    let Some(mbid) = mbid.as_deref().and_then(Mbid::parse) else {
        return Ok(());
    };
    let key = mbid.as_str().to_owned();
    let fresh = s.store.cache.read(move |c| {
        Ok(c.query_row(
            "SELECT 1 FROM artist_photos WHERE artist_mbid=? AND expires_at_ms>?",
            params![key, now],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
    });
    if let Ok(read) = fresh
        && read.await.unwrap_or(false)
    {
        return Ok(());
    }
    let photo = photo(s, account, &mbid).await?;
    let mbid = mbid.as_str().to_owned();
    write(s, move |c| {
        let (mut token, mut large, mut small, mut of) = (None, None, None, None);
        if let Some((image, sizes)) = photo {
            // With the artist: a duo and one of its members may have the same photo.
            let digest = Sha256::new().chain_update(&mbid).chain_update(&sizes.0);
            token = Some(digest.finalize()[..16].to_vec());
            (large, small, of) = (Some(sizes.0), Some(sizes.1), Some(image));
        }
        let until = now + if of.is_some() { FOUND_MS } else { NOT_FOUND_MS };
        c.execute(
            "INSERT OR REPLACE INTO artist_photos(artist_mbid,token,image,small,author,license,
             license_url,page,expires_at_ms,used_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![
                mbid,
                token,
                large,
                small,
                of.as_ref().and_then(|i| i.author.as_ref()),
                of.as_ref().and_then(|i| i.license.as_ref()),
                of.as_ref().and_then(|i| i.license_url.as_ref()),
                of.as_ref().map(|i| &i.page),
                until,
                now
            ],
        )
    })
    .await;
    Ok(())
}

async fn write(
    s: &Server,
    work: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<usize> + Send + 'static,
) {
    if let Ok(write) = s.store.cache.write(move |c| Ok(work(c)?)) {
        let _ = write.await;
    }
}

type Sizes = (Vec<u8>, Vec<u8>);

/// The artist's free photo in its two sizes; `None` when there is none.
async fn photo(
    s: &App,
    account: i64,
    mbid: &Mbid,
) -> std::result::Result<Option<(LicensedImage, Sizes)>, Why> {
    let ask = |capability, query| providers::ask(s, account, capability, query, PATIENCE);
    let details = Query::Artist(mbid.clone());
    let item = match ask(Capability::ArtistDetails, details).await {
        Lookup::Found(Answer::ArtistDetails(details)) => details.wikidata,
        Lookup::Unavailable(why) => return Err(why),
        _ => None,
    };
    let Some(item) = item else {
        return Ok(None);
    };
    let file = match ask(Capability::ArtistImage, Query::WikidataImage(item)).await {
        Lookup::Found(Answer::ImageFile(file)) => file,
        Lookup::Unavailable(why) => return Err(why),
        _ => return Ok(None),
    };
    let image = match ask(Capability::ArtistImage, Query::CommonsFile(file)).await {
        Lookup::Found(Answer::Image(image)) if image.reusable => image,
        Lookup::Unavailable(why) => return Err(why),
        _ => return Ok(None),
    };
    // Without what Commons adds to count its visits.
    let url = image.thumbnail.split('?').next().unwrap_or_default();
    if !commons(url) {
        // It moved: that says nothing about the artist.
        return Err(Why::Failed);
    }
    let bytes = match home::picture(s, url, commons, &[providers::agent()]).await {
        Ok(bytes) => bytes,
        Err(e) if e.status() == StatusCode::NOT_FOUND => return Ok(None),
        Err(_) => return Err(Why::Failed),
    };
    let sizes = tokio::task::spawn_blocking(move || {
        let large = covers::fit(&bytes, LARGE).ok()?;
        let small = covers::fit(&large, SMALL).ok()?;
        Some((large, small))
    });
    Ok(sizes
        .await
        .map_err(|_| Why::Failed)?
        .map(|sizes| (image, sizes)))
}

/// Where Commons keeps its files and their smaller copies: `upload` and `thumb.wikimedia.org`.
fn commons(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url
                .host_str()
                .is_some_and(|h| h.ends_with(".wikimedia.org"))
    })
}
