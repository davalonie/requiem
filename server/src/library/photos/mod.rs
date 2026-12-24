//! Photos of the artists the library has none of (#51).
//!
//! - **The library first.** An artist with a picture in Navidrome keeps it, with its permissions.
//! - **Then the artist's own page** on YouTube Music ([`youtube`]), and then a free photo of
//!   Wikimedia Commons ([`commons`]). A name alone gives no face: whoever is not clear keeps the
//!   default picture.
//! - **Also who somebody listened to** without having them in the library ([`listened`]).
//! - **What a person chose** goes before all of it ([`chosen`]).
//! - **When.** Behind, for the lists and pages somebody opens. Nothing waits for a photo. One visit
//!   to the list asks for everybody it lacks, the ones with more songs first; accounts take turns,
//!   and an open page or somebody's statistics go before any list. YouTube Music is asked for
//!   several artists at once and before Wikimedia, which goes one artist at a time.
//! - **An open list** asks for what was found since ([`news`]), without reading the library again.
//! - **A failure is not an answer.** A source that does not answer teaches nothing: another one may
//!   give a photo meanwhile. The first rests, and then whoever waits is looked for again without
//!   another visit, until it has failed several times in a row.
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
    collections::{BTreeSet, HashSet, VecDeque},
    time::{Duration, Instant},
};

pub(super) mod chosen;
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
/// Artists waiting for their turn, of every account: as many as photos are kept. Each one takes its
/// titles, so a library adds at most a small part of its index.
const QUEUE: usize = 3000;
/// Videos somebody heard, waiting to know who performs them.
const HEARD: usize = 500;
/// Accounts whose open list is told of new photos.
const LISTS: usize = 8;
/// An answer being kept while a list was read is told again.
const OVERLAP_MS: i64 = 2000;
/// Artists asked to YouTube Music at once.
const BATCH: usize = 15;
/// Titles kept as evidence of who an artist is, and videos their songs came from.
const TITLES: usize = 50;
const VIDEOS: usize = 3;
/// Failures in a row after which Wikimedia rests. YouTube Music rests when a whole batch fails.
const STRIKES: usize = 2;
const REST: Duration = Duration::from_secs(15 * 60);
/// Rests in a row after which nobody waits for a source any more: the next visit asks again.
const RESTS: usize = 4;
/// Failures after which one artist is left for another visit.
const TRIES: usize = 3;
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
    /// Somebody is looking at this artist, on its page or in their statistics: before any list.
    open: bool,
    /// The times something did not answer about it.
    failed: usize,
}

/// The artists of a list without a picture in the library.
type Faceless = Arc<Vec<(String, Evidence)>>;

#[derive(Default)]
struct Waiting {
    /// For YouTube Music, and then for Wikimedia, with whether the first said it has none.
    first: VecDeque<Wanted>,
    second: VecDeque<(Wanted, bool)>,
    /// The ones to look for again, when a source has rested, as in `second`.
    later: Vec<(Instant, Wanted, bool)>,
    /// Videos somebody heard, to know who performs them.
    heard: VecDeque<listened::Heard>,
    /// The artists and videos being looked for.
    now: Vec<Evidence>,
    running: bool,
    /// Running, but only until the time of `later` comes.
    asleep: bool,
    /// The account that had the last turn.
    last: i64,
    /// The last list each account opened, the latest at the end.
    lists: Vec<(i64, Faceless)>,
    /// When something did not answer about an artist: a list opened again does not insist.
    unanswered: HashMap<Evidence, Instant>,
    first_rests: Option<Instant>,
    second_rests: Option<Instant>,
    /// How many times in a row each one has rested.
    rests: [usize; 2],
}
impl Waiting {
    fn len(&self) -> usize {
        self.first.len() + self.second.len() + self.later.len()
    }

    fn has(&self, evidence: &Evidence) -> bool {
        self.all().any(|one| one == evidence)
    }

    /// Everybody who is being looked for or waits.
    fn all(&self) -> impl Iterator<Item = &Evidence> {
        let later = self.later.iter().map(|(_, w, _)| w);
        let artists = self.first.iter().chain(self.second.iter().map(|(w, _)| w));
        let artists = artists.chain(later);
        let heard = self.heard.iter().map(|h| &h.evidence);
        self.now
            .iter()
            .chain(artists.map(|w| &w.evidence))
            .chain(heard)
    }

    fn forget(&mut self, evidence: &Evidence) {
        self.first.retain(|w| w.evidence != *evidence);
        self.second.retain(|(w, _)| w.evidence != *evidence);
        self.later.retain(|(_, w, _)| w.evidence != *evidence);
    }

    /// Puts in their queue the ones whose time has come, and aside whoever waits for a source that
    /// rests.
    fn sort_out(&mut self, sources: Sources) {
        let now = Instant::now();
        let first = sources.youtube && !resting(self.first_rests);
        for (when, one, answered) in std::mem::take(&mut self.later) {
            if when > now {
                self.later.push((when, one, answered));
            } else if first && !answered {
                self.first.push_back(one);
            } else {
                self.second.push_back((one, answered));
            }
        }
        if first && self.rests[0] < RESTS {
            // They only came here because YouTube Music rested, and it was never asked.
            for (one, answered) in std::mem::take(&mut self.second) {
                if answered || one.failed > 0 {
                    self.second.push_back((one, answered));
                } else {
                    self.first.push_back(one);
                }
            }
        }
        if let Some(until) = self.second_rests.filter(|until| *until > now) {
            let aside = self.second.drain(..);
            if self.rests[1] < RESTS {
                let aside = aside.map(|(one, answered)| (until, one, answered));
                self.later.extend(aside);
            }
        }
    }

    /// Something did not answer about an artist: it is looked for again when that has rested. After
    /// several times, or when nobody waits for that source, by the next visit after a while.
    fn unanswered(&mut self, one: Wanted, answered: bool) {
        let source = usize::from(answered);
        if one.channel.is_none() && one.failed < TRIES && self.rests[source] < RESTS {
            self.later.push((Instant::now() + REST, one, answered));
        } else {
            self.unanswered.insert(one.evidence, Instant::now());
        }
    }
}

fn resting(until: Option<Instant>) -> bool {
    until.is_some_and(|t| t > Instant::now())
}

#[derive(Default)]
pub(crate) struct Photos {
    waiting: std::sync::Mutex<Waiting>,
    /// Somebody new waits, while the search was asleep.
    woken: tokio::sync::Notify,
}
impl Photos {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pending(&self, evidence: &Evidence) -> bool {
        self.lock().has(evidence)
    }

    fn all_pending(&self) -> HashSet<Evidence> {
        self.lock().all().copied().collect()
    }

    /// Keeps which list an account has open, in place of its last one.
    fn follow(&self, account: i64, list: Vec<(String, Evidence)>) {
        let mut waiting = self.lock();
        waiting.lists.retain(|(who, _)| *who != account);
        waiting.lists.push((account, Arc::new(list)));
        if waiting.lists.len() > LISTS {
            waiting.lists.remove(0);
        }
    }

    fn list_of(&self, account: i64) -> Option<Faceless> {
        let waiting = self.lock();
        let list = waiting.lists.iter().find(|(who, _)| *who == account);
        list.map(|(_, list)| list.clone())
    }

    /// Nothing is being looked for, or only when a source has rested.
    #[cfg(test)]
    pub(super) fn idle(&self) -> bool {
        let waiting = self.lock();
        !waiting.running || waiting.asleep
    }

    /// Starts or ends the rest of both sources.
    #[cfg(test)]
    pub(super) fn pause_for_tests(&self, rest: bool) {
        let mut waiting = self.lock();
        waiting.first_rests = rest.then(|| Instant::now() + REST);
        waiting.second_rests = waiting.first_rests;
        waiting.unanswered.clear();
        for (when, ..) in &mut waiting.later {
            *when = Instant::now();
        }
        waiting.asleep = false;
        self.woken.notify_one();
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
    /// Of the two sources only Wikimedia Commons is left to ask.
    commons_left: bool,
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
        "SELECT p.subject,p.expires_at_ms,h.expires_at_ms,h.token,h.author,h.license,h.license_url,h.page,
         p.commons_left FROM artist_portraits p LEFT JOIN artist_photos h ON h.subject=p.subject WHERE p.evidence=?",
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
            let commons_left = r.get(8)? && until > now && sources.commons;
            Ok(Face {
                photo,
                due: until <= now || missing || commons_left,
                commons_left,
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

/// The photos known for the artists of a library without a picture, all or `only` one, and whether
/// more are being looked for. That goes on behind; one alone goes first. Nothing for the ones with
/// a photo `chosen` by the person, when switched off or when anything fails.
pub(super) async fn find(
    s: &App,
    account: i64,
    index: &Arc<Index>,
    chosen: &HashMap<String, Photo>,
    only: Option<&str>,
) -> (HashMap<String, Face>, bool) {
    let nothing = (HashMap::new(), false);
    let faceless: Vec<(String, Evidence)> = index
        .faceless
        .iter()
        .filter(|(id, _)| only.is_none_or(|one| one == id.as_str()))
        .filter(|(id, _)| chosen.is_empty() || !chosen.contains_key(&index.key_of(id)))
        .cloned()
        .collect();
    if faceless.is_empty() || !Sources::of(s).any() || !providers::allowed(s, account).await {
        return nothing;
    }
    let evidence = faceless.iter().map(|(_, e)| *e).collect();
    let Some(faces) = faces(s, evidence).await else {
        return nothing;
    };
    let waiting = match only {
        Some(_) => HashSet::new(),
        None => s.library.photos.all_pending(),
    };
    let due: Vec<(String, Evidence, bool)> = faceless
        .iter()
        .zip(&faces)
        .filter(|((_, evidence), face)| face.due && !waiting.contains(evidence))
        .map(|((id, evidence), face)| (id.clone(), *evidence, face.commons_left))
        .collect();
    if !due.is_empty() {
        let videos = youtube::Videos::of(s, account).await;
        let (index, open) = (index.clone(), only.is_some());
        // It reads the songs of everybody without a photo.
        let wanted =
            tokio::task::spawn_blocking(move || wanted(account, &index, &videos, due, open));
        want(s, wanted.await.unwrap_or_default(), open);
    }
    let waiting = s.library.photos.all_pending();
    let pending = faceless.iter().any(|(_, e)| waiting.contains(e));
    if only.is_none() {
        s.library.photos.follow(account, faceless.clone());
    }
    let faces = faceless
        .into_iter()
        .zip(faces)
        .map(|((id, evidence), mut face)| {
            if only.is_some() && face.photo.is_none() && waiting.contains(&evidence) {
                face.key = Some(hex(&evidence));
            }
            (id, face)
        });
    (faces.collect(), pending)
}

/// What there is to know of some artists to look for them, the ones with more songs first, and
/// whether only Wikimedia Commons is left to ask.
fn wanted(
    account: i64,
    index: &Index,
    videos: &youtube::Videos,
    mut artists: Vec<(String, Evidence, bool)>,
    open: bool,
) -> Vec<(Wanted, bool)> {
    artists.sort_by_cached_key(|(id, ..)| std::cmp::Reverse(index.count_of(id)));
    artists.truncate(QUEUE);
    let wanted = artists.into_iter().filter_map(|(id, evidence, half)| {
        let songs = index.songs_of(&id);
        let titles: BTreeSet<&String> = songs.iter().map(|(title, _)| title).collect();
        let titles: Vec<String> = titles.into_iter().take(TITLES).cloned().collect();
        // MusicBrainz names a song without its guests.
        let bases = titles.iter().map(|title| youtube::base(title));
        let who = index.heard(&id, titles.iter().cloned().chain(bases).collect())?;
        let one = Wanted {
            account,
            evidence,
            videos: videos.from(&who.name, &songs, VIDEOS),
            who,
            titles,
            channel: None,
            open,
            failed: 0,
        };
        // «Various Artists» has no face.
        (!youtube::nobody(&one.who.name)).then_some((one, half))
    });
    wanted.collect()
}

/// `requiemArtistPhotos`: what was found since `since` for the list this account has open, and
/// whether more is being looked for. The library is not read again.
pub(super) async fn news(s: &App, account: i64, since: i64) -> Value {
    let mark = now_ms();
    let list = s.library.photos.list_of(account);
    let sources = Sources::of(s);
    let mut found = serde_json::Map::new();
    let mut pending = false;
    if let Some(list) = list.filter(|_| sources.any())
        && providers::allowed(s, account).await
    {
        let waiting = s.library.photos.all_pending();
        pending = list.iter().any(|(_, e)| waiting.contains(e));
        let read = s.store.cache.read(move |c| {
            let mut q = c.prepare_cached(
                "SELECT 1 FROM artist_portraits WHERE evidence=? AND found_at_ms>=? AND subject IS NOT NULL",
            )?;
            let mut out = serde_json::Map::new();
            for (id, evidence) in list.iter() {
                if q.exists(params![&evidence[..], since.saturating_sub(OVERLAP_MS)])?
                    && let Some(photo) = face(c, evidence, sources, mark)?.photo
                {
                    out.insert(id.clone(), json!(photo.cover));
                }
            }
            Ok(out)
        });
        match read {
            Ok(read) => found = read.await.unwrap_or_default(),
            // Busy: the next question starts where this one did.
            Err(_) => return answer(since, true, found),
        }
    }
    answer(mark, pending, found)
}

fn answer(mark: i64, pending: bool, found: serde_json::Map<String, Value>) -> Value {
    let photos = json!({"mark": mark, "pending": pending, "found": found});
    json!({"subsonic-response": {"status": "ok", "photos": photos}})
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
    if let Some(photo) = chosen::serve(s, p, cover, size.is_some_and(|n| n <= SMALL)).await {
        return Some(photo);
    }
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
    Ok(Some(jpeg(image)))
}

fn jpeg(image: Vec<u8>) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
        (header::CACHE_CONTROL, "private, max-age=604800"),
    ];
    let mut response = (headers, image).into_response();
    response.extensions_mut().insert(KeepCacheControl);
    response
}

// Looking ----------------------------------------------------------------------------------------

/// Puts some artists in the queue, each with whether YouTube Music said it has none of them.
/// `page`: of a page somebody has opened, which is asked about even if it did not answer.
fn want(s: &App, list: Vec<(Wanted, bool)>, page: bool) {
    let sources = Sources::of(s);
    let mut waiting = s.library.photos.lock();
    waiting.unanswered.retain(|_, when| when.elapsed() < REST);
    let queued: HashSet<Evidence> = match page {
        true => waiting.now.iter().copied().collect(),
        false => waiting.all().copied().collect(),
    };
    for (one, half) in list {
        let insists = !page && waiting.unanswered.contains_key(&one.evidence);
        if insists || queued.contains(&one.evidence) {
            continue;
        }
        if page {
            waiting.forget(&one.evidence);
        } else if waiting.len() >= QUEUE && !one.open {
            break;
        }
        let youtube = sources.youtube && !half;
        let rest = waiting.first_rests.filter(|until| *until > Instant::now());
        if youtube && rest.is_none() {
            match one.open {
                true => waiting.first.push_front(one),
                false => waiting.first.push_back(one),
            }
        } else if one.channel.is_some() {
            // Only YouTube Music knows, and it rests.
        } else if sources.commons {
            // Without YouTube Music for good there is nothing else to ask it.
            let answered = half || !sources.youtube;
            match one.open {
                true => waiting.second.push_front((one, answered)),
                false => waiting.second.push_back((one, answered)),
            }
        } else if let Some(until) = rest.filter(|_| youtube) {
            waiting.later.push((until, one, false));
        }
    }
    start(s, &mut waiting);
}

fn start(s: &App, waiting: &mut Waiting) {
    let any = !waiting.first.is_empty() || !waiting.second.is_empty() || !waiting.heard.is_empty();
    if any && waiting.running {
        waiting.asleep = false;
        s.library.photos.woken.notify_one();
    } else if any || !waiting.later.is_empty() && !waiting.running {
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
    /// Everybody who waits does it for a source that rests until then.
    Rest(Instant),
}

/// What to do next, for one account at a time: what somebody is looking at, then YouTube Music
/// while anybody waits for it, and then Wikimedia.
fn next(s: &App) -> Option<Turn> {
    let mut waiting = s.library.photos.lock();
    let waiting = &mut *waiting;
    waiting.sort_out(Sources::of(s));
    let last = waiting.last;
    let first_open = waiting.first.front().is_some_and(|one| one.open);
    let second_open = waiting.second.front().is_some_and(|(one, _)| one.open);
    let turn = if !first_open && !second_open && !waiting.heard.is_empty() {
        let batch = one_account(&mut waiting.heard, BATCH, last, |h| (h.account, false));
        Some(Turn::Heard(batch))
    } else if !waiting.first.is_empty() && (first_open || !second_open) {
        let batch = one_account(&mut waiting.first, BATCH, last, |w| (w.account, w.open));
        Some(Turn::First(batch))
    } else if !waiting.second.is_empty() {
        let mut one = one_account(&mut waiting.second, 1, last, |(w, _)| (w.account, w.open));
        one.pop().map(|(one, answered)| Turn::Second(one, answered))
    } else {
        let until = waiting.later.iter().map(|(when, ..)| *when).min();
        until.map(Turn::Rest)
    };
    (waiting.now, waiting.last) = match &turn {
        Some(Turn::First(batch)) => (batch.iter().map(|w| w.evidence).collect(), batch[0].account),
        Some(Turn::Heard(batch)) => (batch.iter().map(|h| h.evidence).collect(), batch[0].account),
        Some(Turn::Second(one, _)) => (vec![one.evidence], one.account),
        Some(Turn::Rest(_)) | None => (Vec::new(), last),
    };
    waiting.running = turn.is_some();
    waiting.asleep = matches!(turn, Some(Turn::Rest(_)));
    turn
}

/// Takes the next `most` of a queue that are of one account: the one with an open page, or else
/// another than the last one, so that a big library does not make the rest wait for it.
fn one_account<T>(
    queue: &mut VecDeque<T>,
    most: usize,
    last: i64,
    of: fn(&T) -> (i64, bool),
) -> Vec<T> {
    let Some((front, open)) = queue.front().map(of) else {
        return Vec::new();
    };
    let other = queue.iter().map(|one| of(one).0).find(|who| *who != last);
    let turn = if open { front } else { other.unwrap_or(front) };
    let mut batch = Vec::new();
    let mut at = 0;
    while at < queue.len() && batch.len() < most {
        if of(&queue[at]).0 == turn {
            batch.extend(queue.remove(at));
        } else {
            at += 1;
        }
    }
    batch
}

/// YouTube Music does not answer: whoever waits for it goes on to the other source, if any, and
/// comes back when it has rested.
fn youtube_rests(s: &App) {
    let commons = Sources::of(s).commons;
    let mut waiting = s.library.photos.lock();
    let until = Instant::now() + REST;
    waiting.first_rests = Some(until);
    waiting.rests[0] += 1;
    waiting.heard.clear();
    let rest: Vec<Wanted> = waiting.first.drain(..).collect();
    for one in rest.into_iter().filter(|one| one.channel.is_none()) {
        if commons {
            waiting.second.push_back((one, false));
        } else if waiting.rests[0] < RESTS {
            waiting.later.push((until, one, false));
        }
    }
}

async fn work(s: App) {
    let _working = Working(s.clone());
    let commons = Sources::of(&s).commons;
    let mut strikes = 0;
    while let Some(turn) = next(&s) {
        match turn {
            Turn::Rest(until) => {
                tokio::select! {
                    () = tokio::time::sleep_until(until.into()) => {}
                    () = s.library.photos.woken.notified() => {}
                }
            }
            Turn::First(batch) => {
                let account = batch[0].account;
                if !providers::allowed(&s, account).await {
                    continue;
                }
                let (found, down) = youtube::look(&s, account, &batch).await;
                if down {
                    youtube_rests(&s);
                } else {
                    s.library.photos.lock().rests[0] = 0;
                }
                for (mut one, found) in batch.into_iter().zip(found) {
                    let answered = match found {
                        youtube::Found::Photo(subject) => {
                            remember(&s, one.evidence, Some(subject), FOUND_MS).await;
                            continue;
                        }
                        youtube::Found::Nothing => true,
                        youtube::Found::Unanswered => false,
                    };
                    let commons = commons && one.channel.is_none();
                    if answered && !commons {
                        remember(&s, one.evidence, None, NOT_FOUND_MS).await;
                        continue;
                    }
                    if answered {
                        // So that a restart does not ask YouTube Music again.
                        only_commons_left(&s, one.evidence).await;
                    } else {
                        one.failed += 1;
                    }
                    let mut waiting = s.library.photos.lock();
                    match (commons, one.open) {
                        (true, true) => waiting.second.push_front((one, answered)),
                        (true, false) => waiting.second.push_back((one, answered)),
                        (false, _) => waiting.unanswered(one, false),
                    }
                }
            }
            Turn::Heard(batch) => {
                if providers::allowed(&s, batch[0].account).await && listened::ask(&s, batch).await
                {
                    youtube_rests(&s);
                }
            }
            Turn::Second(mut one, answered) => {
                if !providers::allowed(&s, one.account).await {
                    continue;
                }
                match commons::look(&s, &one).await {
                    Ok(subject) => {
                        strikes = 0;
                        s.library.photos.lock().rests[1] = 0;
                        let kept_for = match (&subject, answered) {
                            (Some(_), true) => FOUND_MS,
                            (Some(_), false) => MEANWHILE_MS,
                            (None, true) => NOT_FOUND_MS,
                            // YouTube Music may have it: that is still to be known.
                            (None, false) => {
                                s.library.photos.lock().unanswered(one, false);
                                continue;
                            }
                        };
                        remember(&s, one.evidence, subject, kept_for).await;
                    }
                    Err(why) => {
                        one.failed += 1;
                        strikes += 1;
                        let mut waiting = s.library.photos.lock();
                        if strikes >= STRIKES || !why.passes() {
                            strikes = 0;
                            waiting.second_rests = Some(Instant::now() + REST);
                            // What does not pass by waiting is for another visit.
                            let rests = if why.passes() {
                                waiting.rests[1] + 1
                            } else {
                                RESTS
                            };
                            waiting.rests[1] = rests;
                        }
                        waiting.unanswered(one, answered);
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
            "INSERT OR REPLACE INTO artist_portraits(evidence,subject,expires_at_ms,found_at_ms)
             VALUES(?,?,?,?)",
            params![&evidence[..], subject, now_ms() + for_ms, now_ms()],
        )
    })
    .await;
}

/// YouTube Music has no photo of the artist of this evidence. One known from before stays.
async fn only_commons_left(s: &Server, evidence: Evidence) {
    write(s, move |c| {
        c.execute(
            "INSERT INTO artist_portraits(evidence,subject,expires_at_ms,found_at_ms,commons_left)
             VALUES(?,NULL,?,?,1) ON CONFLICT(evidence) DO UPDATE SET
             expires_at_ms=excluded.expires_at_ms,commons_left=1",
            params![&evidence[..], now_ms() + NOT_FOUND_MS, now_ms()],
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
