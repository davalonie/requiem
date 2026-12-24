//! Photos of the artists the library has none of (#51).
//!
//! - **The library first.** An artist with a picture in Navidrome keeps it, with its permissions.
//! - **Then the artist's own page** on YouTube Music ([`youtube`]), and then a free photo of
//!   Wikimedia Commons ([`commons`]). A name alone gives no face: whoever is not clear keeps the
//!   default picture.
//! - **Also who somebody listened to** without having them in the library ([`listened`]).
//! - **When.** Behind, for the lists and pages somebody opens. Nothing waits for a photo. YouTube
//!   Music is asked for several artists at once and before anything else, so that its helper is
//!   needed for a short while; Wikimedia, one artist at a time.
//! - **A failure is not an answer.** A source that does not answer teaches nothing: another one may
//!   give a photo meanwhile, and the first is asked again soon.
//! - **Who asks.** Only this server, and only what the installation and the person allow: switched
//!   off, no photo is looked for or served.
use super::{artists::Index, *};
use crate::{
    home::{self, Heard},
    playlists::covers,
    providers::{self, Why},
};
use axum::{
    http::header,
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    time::{Duration, Instant},
};

mod commons;
pub(crate) mod listened;
#[cfg(test)]
mod tests;
pub(crate) mod youtube;

/// A digest of an artist's name and some of its titles.
pub(super) type Evidence = [u8; 16];

const PREFIX: &str = "requiem-photo-";
/// What names a photo where it was found.
const YOUTUBE: &str = "youtube:";
const MUSICBRAINZ: &str = "musicbrainz:";
/// Artists waiting for their turn, and how many one visit to the list adds.
const QUEUE: usize = 500;
const EACH_VISIT: usize = 200;
/// Artists asked to YouTube Music at once.
const BATCH: usize = 15;
/// Titles kept as evidence of who an artist is, and videos their songs came from.
const TITLES: usize = 50;
const VIDEOS: usize = 3;
/// Failures in a row after which Wikimedia rests. YouTube Music rests when a whole batch fails.
const STRIKES: usize = 2;
const REST: Duration = Duration::from_secs(15 * 60);
const HOUR_MS: i64 = 3600 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
const FOUND_MS: i64 = 30 * DAY_MS;
const NOT_FOUND_MS: i64 = 14 * DAY_MS;
/// For a photo of the second source while the first did not answer.
const MEANWHILE_MS: i64 = 6 * HOUR_MS;
/// The longest side of each size kept; a list asks for at most the small one.
const LARGE: u32 = 500;
const SMALL: u32 = 256;

struct Wanted {
    account: i64,
    evidence: Evidence,
    who: Heard,
    titles: Vec<String>,
    /// The videos some of their songs came from.
    videos: Vec<String>,
    /// Whose page it is, when that is known: no other source or page is asked about them.
    channel: Option<String>,
}

#[derive(Default)]
struct Waiting {
    /// For YouTube Music, and then for Wikimedia, with whether the first said it has none.
    first: VecDeque<Wanted>,
    second: VecDeque<(Wanted, bool)>,
    /// Videos somebody heard, to know who performs them.
    heard: VecDeque<listened::Heard>,
    /// The artists and videos being looked for.
    now: Vec<Evidence>,
    running: bool,
    /// When something did not answer about an artist: a list opened again does not insist.
    unanswered: HashMap<Evidence, Instant>,
    first_rests: Option<Instant>,
    second_rests: Option<Instant>,
}
impl Waiting {
    fn has(&self, evidence: &Evidence) -> bool {
        self.now.contains(evidence)
            || self.first.iter().any(|w| w.evidence == *evidence)
            || self.second.iter().any(|(w, _)| w.evidence == *evidence)
            || self.heard.iter().any(|h| h.evidence == *evidence)
    }

    fn forget(&mut self, evidence: &Evidence) {
        self.first.retain(|w| w.evidence != *evidence);
        self.second.retain(|(w, _)| w.evidence != *evidence);
    }
}

fn resting(until: Option<Instant>) -> bool {
    until.is_some_and(|t| t > Instant::now())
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
        self.lock().has(evidence)
    }

    #[cfg(test)]
    pub(super) fn idle(&self) -> bool {
        !self.lock().running
    }

    /// Starts or ends the rest of both sources.
    #[cfg(test)]
    pub(super) fn pause_for_tests(&self, rest: bool) {
        let mut waiting = self.lock();
        waiting.first_rests = rest.then(|| Instant::now() + REST);
        waiting.second_rests = waiting.first_rests;
        waiting.unanswered.clear();
    }
}

/// The sources the installation has on.
#[derive(Clone, Copy)]
struct Sources {
    youtube: bool,
    commons: bool,
}
impl Sources {
    fn of(s: &Server) -> Self {
        Self {
            youtube: s.providers.external() && !s.config.sources.youtube.is_empty(),
            commons: s.providers.photos(),
        }
    }
    fn any(self) -> bool {
        self.youtube || self.commons
    }
    /// Whether a photo of this subject may be shown.
    fn has(self, subject: &str) -> bool {
        (self.youtube && subject.starts_with(YOUTUBE))
            || (self.commons && subject.starts_with(MUSICBRAINZ))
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

fn face(
    c: &rusqlite::Connection,
    evidence: &Evidence,
    sources: Sources,
    now: i64,
) -> rusqlite::Result<Face> {
    let mut q = c.prepare_cached(
        "SELECT p.subject,p.expires_at_ms,h.expires_at_ms,h.token,h.author,h.license,h.license_url,h.page
         FROM artist_portraits p LEFT JOIN artist_photos h ON h.subject=p.subject WHERE p.evidence=?",
    )?;
    let found = q
        .query_row([&evidence[..]], |r| {
            let subject: Option<String> = r.get(0)?;
            let text = |i| r.get::<_, Option<String>>(i);
            let token: Option<Vec<u8>> = r.get(3)?;
            let shown = subject.as_deref().filter(|name| sources.has(name));
            let photo = match (shown, token) {
                (Some(name), Some(token)) => Some(Photo {
                    cover: format!("{PREFIX}{}", hex(&token)),
                    credit: json!({
                        "source": if name.starts_with(YOUTUBE) { "YouTube Music" } else { "Wikimedia Commons" },
                        "author": text(4)?, "license": text(5)?, "licenseUrl": text(6)?, "page": text(7)?,
                    }),
                }),
                _ => None,
            };
            let until: i64 = r.get(1)?;
            let photo_until: Option<i64> = r.get(2)?;
            let missing = subject.is_some() && (photo.is_none() || photo_until.is_none_or(|t| t <= now));
            Ok(Face {
                photo,
                due: until <= now || missing,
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
    let (now, sources) = (now_ms(), Sources::of(s));
    let read = s.store.cache.read(move |c| {
        let faces = wanted.iter().map(|e| face(c, e, sources, now));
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
    if faceless.is_empty() || !Sources::of(s).any() || !providers::allowed(s, account).await {
        return HashMap::new();
    }
    let evidence = faceless.iter().map(|(_, e)| *e).collect();
    let Some(faces) = faces(s, evidence).await else {
        return HashMap::new();
    };
    let due = faceless.iter().zip(&faces).filter(|(_, face)| face.due);
    let due: Vec<&(String, Evidence)> = due
        .map(|(one, _)| one)
        .filter(|(_, evidence)| only.is_some() || !s.library.photos.pending(evidence))
        .take(EACH_VISIT)
        .collect();
    if !due.is_empty() {
        let videos = youtube::Videos::of(s, account).await;
        let wanted = due.into_iter().filter_map(|(id, evidence)| {
            let songs = index.songs_of(id);
            let titles: BTreeSet<&String> = songs.iter().map(|(title, _)| title).collect();
            let titles: Vec<String> = titles.into_iter().take(TITLES).cloned().collect();
            // MusicBrainz names a song without its guests.
            let bases = titles.iter().map(|title| youtube::base(title));
            let who = index.heard(id, titles.iter().cloned().chain(bases).collect())?;
            // «Various Artists» has no face.
            (!youtube::nobody(&who.name)).then(|| Wanted {
                account,
                evidence: *evidence,
                videos: videos.from(&who.name, &songs, VIDEOS),
                who,
                titles,
                channel: None,
            })
        });
        want(s, wanted.collect(), only.is_some());
    }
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
    if providers::allowed(s, account).await
        && let Some(photo) = faces(s, vec![evidence])
            .await
            .and_then(|mut f| f.pop()?.photo)
    {
        answer["coverArt"] = json!(photo.cover);
        answer["credit"] = photo.credit;
    }
    Ok(json!({"subsonic-response": {"status": "ok", "photo": answer}}))
}

/// The bytes of a photo. Only a person who has or heard the artist was given its name.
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
    let sources = Sources::of(s);
    let found: Option<(Vec<u8>, i64, String)> = s
        .store
        .cache
        .read(move |c| {
            Ok(c.query_row(
                &format!("SELECT {column},used_at_ms,subject FROM artist_photos WHERE token=?"),
                [&token[..]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
        })?
        .await?;
    let Some((image, used, _)) = found.filter(|(.., subject)| sources.has(subject)) else {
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
    let sources = Sources::of(s);
    let mut waiting = s.library.photos.lock();
    let youtube = sources.youtube && !resting(waiting.first_rests);
    let commons = sources.commons && !resting(waiting.second_rests);
    waiting.unanswered.retain(|_, when| when.elapsed() < REST);
    for one in list {
        let insists = !first && waiting.unanswered.contains_key(&one.evidence);
        let asked = youtube || (commons && one.channel.is_none());
        if !asked || insists || waiting.now.contains(&one.evidence) {
            continue;
        }
        waiting.forget(&one.evidence);
        if waiting.first.len() + waiting.second.len() >= QUEUE && !first {
            continue;
        }
        match (youtube, first) {
            (true, true) => waiting.first.push_front(one),
            (true, false) => waiting.first.push_back(one),
            // Without YouTube Music for good there is nothing else to ask it.
            (false, true) => waiting.second.push_front((one, !sources.youtube)),
            (false, false) => waiting.second.push_back((one, !sources.youtube)),
        }
    }
    start(s, &mut waiting);
}

fn start(s: &App, waiting: &mut Waiting) {
    let any = !waiting.first.is_empty() || !waiting.second.is_empty() || !waiting.heard.is_empty();
    if any && !waiting.running {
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
            waiting.now.clear();
        }
    }
}

enum Turn {
    First(Vec<Wanted>),
    Heard(Vec<listened::Heard>),
    Second(Wanted, bool),
}

/// What to do next: YouTube Music while anybody waits for it, for one account at a time.
fn next(s: &App) -> Option<Turn> {
    let mut waiting = s.library.photos.lock();
    waiting.now.clear();
    let batch = one_account(&mut waiting.first, |one| one.account);
    let heard = match batch.is_empty() {
        true => one_account(&mut waiting.heard, |one| one.account),
        false => Vec::new(),
    };
    let turn = if !batch.is_empty() {
        Some(Turn::First(batch))
    } else if !heard.is_empty() {
        Some(Turn::Heard(heard))
    } else {
        waiting
            .second
            .pop_front()
            .map(|(one, answered)| Turn::Second(one, answered))
    };
    waiting.now = match &turn {
        Some(Turn::First(batch)) => batch.iter().map(|w| w.evidence).collect(),
        Some(Turn::Heard(batch)) => batch.iter().map(|h| h.evidence).collect(),
        Some(Turn::Second(one, _)) => vec![one.evidence],
        None => Vec::new(),
    };
    waiting.running = turn.is_some();
    turn
}

/// The next ones of a queue that are of the same account.
fn one_account<T>(queue: &mut VecDeque<T>, account: fn(&T) -> i64) -> Vec<T> {
    let mut batch: Vec<T> = Vec::new();
    while batch.len() < BATCH
        && let Some(one) = queue.front()
        && batch.first().is_none_or(|b| account(b) == account(one))
        && let Some(one) = queue.pop_front()
    {
        batch.push(one);
    }
    batch
}

/// YouTube Music does not answer: whoever waits for it goes on to the other source, if any.
fn youtube_rests(s: &App) {
    let mut waiting = s.library.photos.lock();
    waiting.first_rests = Some(Instant::now() + REST);
    waiting.heard.clear();
    let rest: Vec<Wanted> = waiting.first.drain(..).collect();
    waiting.second.extend(
        rest.into_iter()
            .filter(|one| one.channel.is_none())
            .map(|one| (one, false)),
    );
}

async fn work(s: App) {
    let _working = Working(s.clone());
    let commons = Sources::of(&s).commons;
    let mut strikes = 0;
    while let Some(turn) = next(&s) {
        match turn {
            Turn::First(batch) => {
                let account = batch[0].account;
                if !providers::allowed(&s, account).await {
                    continue;
                }
                let (found, down) = youtube::look(&s, account, &batch).await;
                if down {
                    youtube_rests(&s);
                }
                for (one, found) in batch.into_iter().zip(found) {
                    match found {
                        youtube::Found::Photo(subject) => {
                            remember(&s, one.evidence, Some(subject), FOUND_MS).await;
                        }
                        missing => {
                            let answered = matches!(missing, youtube::Found::Nothing);
                            if commons && one.channel.is_none() {
                                s.library.photos.lock().second.push_back((one, answered));
                            } else if answered {
                                remember(&s, one.evidence, None, NOT_FOUND_MS).await;
                            } else {
                                unanswered(&s, one.evidence);
                            }
                        }
                    }
                }
            }
            Turn::Heard(batch) => {
                if providers::allowed(&s, batch[0].account).await && listened::ask(&s, batch).await
                {
                    youtube_rests(&s);
                }
            }
            Turn::Second(one, answered) => {
                if resting(s.library.photos.lock().second_rests)
                    || !providers::allowed(&s, one.account).await
                {
                    continue;
                }
                match commons::look(&s, &one).await {
                    Ok(subject) => {
                        strikes = 0;
                        let kept_for = match (&subject, answered) {
                            (Some(_), true) => FOUND_MS,
                            (Some(_), false) => MEANWHILE_MS,
                            (None, true) => NOT_FOUND_MS,
                            // YouTube Music may have it: that is still to be known.
                            (None, false) => {
                                unanswered(&s, one.evidence);
                                continue;
                            }
                        };
                        remember(&s, one.evidence, subject, kept_for).await;
                    }
                    Err(why) => {
                        unanswered(&s, one.evidence);
                        strikes += 1;
                        if strikes >= STRIKES || !why.passes() {
                            // Whoever opens the list later puts them back.
                            let mut waiting = s.library.photos.lock();
                            waiting.second.clear();
                            waiting.second_rests = Some(Instant::now() + REST);
                        }
                    }
                }
            }
        }
    }
}

fn unanswered(s: &App, evidence: Evidence) {
    let mut waiting = s.library.photos.lock();
    waiting.unanswered.insert(evidence, Instant::now());
}

// Keeping ----------------------------------------------------------------------------------------

/// Whose a photo is, and where it was found.
#[derive(Default)]
struct Credit {
    /// Of the page it comes from.
    name: Option<String>,
    author: Option<String>,
    license: Option<String>,
    license_url: Option<String>,
    page: String,
}

type Sizes = (Vec<u8>, Vec<u8>);

async fn write(
    s: &Server,
    work: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<usize> + Send + 'static,
) {
    if let Ok(write) = s.store.cache.write(move |c| Ok(work(c)?)) {
        let _ = write.await;
    }
}

/// Which photo is the one of the artist of this evidence; `None`: there is none.
async fn remember(s: &Server, evidence: Evidence, subject: Option<String>, for_ms: i64) {
    write(s, move |c| {
        c.execute(
            "INSERT OR REPLACE INTO artist_portraits(evidence,subject,expires_at_ms) VALUES(?,?,?)",
            params![&evidence[..], subject, now_ms() + for_ms],
        )
    })
    .await;
}

/// Whether a subject whose photo is recent has one; `None` when it has to be looked at.
async fn kept(s: &Server, subject: &str) -> Option<bool> {
    let subject = subject.to_owned();
    let read = s.store.cache.read(move |c| {
        Ok(c.query_row(
            "SELECT image IS NOT NULL FROM artist_photos WHERE subject=? AND expires_at_ms>?",
            params![subject, now_ms()],
            |r| r.get(0),
        )
        .optional()?)
    });
    read.ok()?.await.ok().flatten()
}

async fn keep(s: &Server, subject: String, photo: Option<(Credit, Sizes)>) {
    write(s, move |c| {
        let now = now_ms();
        let until = now
            + if photo.is_some() {
                FOUND_MS
            } else {
                NOT_FOUND_MS
            };
        let (credit, sizes) = photo.unzip();
        let (large, small) = sizes.unzip();
        // With the subject: a duo and one of its members may have the same photo.
        let token = large.as_ref().map(|large| {
            let digest = Sha256::new().chain_update(&subject).chain_update(large);
            digest.finalize()[..16].to_vec()
        });
        let credit = credit.unwrap_or_default();
        c.execute(
            "INSERT OR REPLACE INTO artist_photos(subject,name,token,image,small,author,license,
             license_url,page,expires_at_ms,used_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            params![
                subject,
                credit.name,
                token,
                large,
                small,
                credit.author,
                credit.license,
                credit.license_url,
                credit.page,
                until,
                now
            ],
        )
    })
    .await;
}

/// The picture at `url` in its two sizes; `None` when there is no such picture.
async fn fetch(
    s: &App,
    url: &str,
    from: fn(&str) -> bool,
    headers: &[(String, String)],
) -> std::result::Result<Option<Sizes>, Why> {
    if !from(url) {
        // It moved: that says nothing about the artist.
        return Err(Why::Failed);
    }
    let bytes = match home::picture(s, url, from, headers).await {
        Ok(bytes) => bytes,
        Err(e) if e.status() == StatusCode::NOT_FOUND => return Ok(None),
        Err(_) => return Err(Why::Failed),
    };
    let sizes = tokio::task::spawn_blocking(move || {
        let large = covers::fit(&bytes, LARGE).ok()?;
        let small = covers::fit(&large, SMALL).ok()?;
        Some((large, small))
    });
    sizes.await.map_err(|_| Why::Failed)
}

fn on_host(url: &str, suffixes: &[&str]) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url
                .host_str()
                .is_some_and(|host| suffixes.iter().any(|suffix| host.ends_with(suffix)))
    })
}
