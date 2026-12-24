//! The photo of the artist's own page on YouTube Music.
//!
//! - **Which page.** The channel YouTube Music credits, under this artist's name, on the videos the
//!   person's songs came from (`song_videos`, `video_artists`). In a collaboration each performer
//!   has their own. Without one, a song or an artist's page found by name, and only when it has
//!   titles this person has.
//! - **Its name.** A page may be called otherwise («TOTE KING» for «ToteKing»). The one credited
//!   under this artist's name on the person's own songs is theirs whatever it is called; one found
//!   by searching has to have this very name.
//! - **What is not an artist.** The channel of a person or a label, and the names that stand for
//!   nobody («Various Artists»).
//! - **When it is not clear**, no page: two that fit are none.
//! - **What failed** is told apart from what is not there. A video that is gone is not a failure.
//!
//! An artist somebody listened to comes with their channel ([`listened`]): it is that one or none.
//!
//! The helper is asked for several artists at once, so that a library needs it for a short while.
use super::*;
use crate::helper::Priority;
use requiem_engine::text::{credits_known, normalized};
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::{AtomicUsize, Ordering},
};

pub(super) const PATIENCE: Duration = Duration::from_secs(60);
/// Artists' pages with the same name that are worth comparing.
const HOMONYMS: usize = 3;
/// Titles used to search an artist's song by its name.
const SEARCHES: usize = 2;

pub(super) enum Found {
    Photo(String),
    Nothing,
    /// YouTube Music did not answer something that mattered.
    Unanswered,
}

/// A name credited on a video, with its channel when YouTube Music has a page for it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Credited {
    pub(crate) name: String,
    pub(crate) channel_id: Option<String>,
}

#[derive(Clone, Deserialize)]
struct Page {
    artist: bool,
    #[serde(default)]
    name: String,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    titles: Vec<String>,
}

#[derive(Deserialize)]
struct Song {
    title: String,
    artists: Vec<Credited>,
}

/// Names that stand for nobody, normalised.
const NOBODY: [&str; 16] = [
    "various",
    "various artists",
    "various artist",
    "va",
    "v a",
    "varios",
    "varios artistas",
    "varios interpretes",
    "artistas varios",
    "vv aa",
    "artists various",
    "unknown",
    "unknown artist",
    "desconocido",
    "artista desconocido",
    "verschiedene interpreten",
];

pub(super) fn nobody(name: &str) -> bool {
    NOBODY.contains(&normalized(name).as_str())
}

pub(super) fn same(a: &str, b: &str) -> bool {
    let (x, y) = (normalized(a), normalized(b));
    // A name made only of signs («+++») is compared as it is written.
    x == y && (!x.is_empty() || a.trim() == b.trim())
}

/// A title without its guests: «Luz (feat. Mar)» is «Luz».
pub(super) fn base(title: &str) -> String {
    credits_known(title, "", &BTreeSet::new()).0
}

pub(super) fn channel(id: &str) -> bool {
    id.len() == 24
        && id.starts_with("UC")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// What the answer of the helper says of each item; an item left out or null was not answered.
pub(super) type Answers<T> = HashMap<String, Option<T>>;

pub(super) struct Asking<'a> {
    s: &'a App,
    account: i64,
    priority: Priority,
    /// What went without an answer since the last one. A single item may be at fault itself.
    silent: AtomicUsize,
}
impl<'a> Asking<'a> {
    pub(super) fn new(s: &'a App, account: i64) -> Self {
        Self {
            s,
            account,
            priority: Priority::Prefetch,
            silent: AtomicUsize::new(0),
        }
    }

    pub(super) fn down(&self) -> bool {
        self.silent.load(Ordering::Relaxed) >= 2
    }

    pub(super) async fn helper<T: serde::de::DeserializeOwned>(
        &self,
        op: &str,
        field: &str,
        items: BTreeSet<String>,
        titles: bool,
    ) -> Answers<T> {
        if items.is_empty() || self.down() {
            return HashMap::new();
        }
        let mut args = json!({ "titles": titles });
        args[field] = json!(items);
        let answer = self
            .s
            .helper
            .call(self.account, self.priority, op, args, PATIENCE, None)
            .await;
        let (answers, silent): (Answers<T>, usize) = match answer {
            Ok(Value::Object(map)) => {
                let answers = map
                    .into_iter()
                    .map(|(item, v)| (item, serde_json::from_value(v).ok().flatten()));
                (answers.collect(), items.len())
            }
            _ => (HashMap::new(), 2),
        };
        if answers.values().any(Option::is_some) {
            self.silent.store(0, Ordering::Relaxed);
        } else {
            self.silent.fetch_add(silent, Ordering::Relaxed);
        }
        answers
    }

    /// What these channels are. One whose photo is kept is not asked again.
    async fn pages(&self, mut channels: BTreeSet<String>, titles: bool) -> Answers<Page> {
        let mut known: Answers<Page> = HashMap::new();
        if !titles {
            for (id, name) in names_kept(self.s, channels.clone()).await {
                channels.remove(&id);
                let page = Page {
                    artist: true,
                    name,
                    image: None,
                    titles: Vec::new(),
                };
                known.insert(id, Some(page));
            }
        }
        let asked = self.helper("artist_pages", "channelIds", channels, titles);
        known.extend(asked.await);
        known
    }
}

/// One artist of the batch, while it is looked for.
struct Search<'a> {
    wanted: &'a Wanted,
    /// The channels that may be theirs, with how many songs say so.
    channels: BTreeMap<String, usize>,
    unanswered: bool,
    page: Option<(String, Page)>,
}
impl Search<'_> {
    fn name(&self) -> &str {
        &self.wanted.who.name
    }

    fn open(&self) -> bool {
        self.page.is_none() && self.wanted.channel.is_none()
    }

    /// Takes the page of the channel most songs point to, one with this artist's name first; none
    /// when two have the same support. Only a `credited` page may have another name.
    fn choose(&mut self, pages: &Answers<Page>, credited: bool) {
        let mut fit: Vec<((bool, usize), &String, &Page)> = Vec::new();
        for (id, support) in &self.channels {
            match pages.get(id) {
                Some(Some(page)) if page.artist && !nobody(&page.name) => {
                    let named = same(&page.name, &self.wanted.who.name);
                    if named || credited {
                        fit.push(((named, *support), id, page));
                    }
                }
                Some(Some(_)) => {}
                _ => self.unanswered = true,
            }
        }
        fit.sort_by_key(|(support, ..)| std::cmp::Reverse(*support));
        self.page = match fit.as_slice() {
            [(_, id, page)] => Some(((*id).clone(), (*page).clone())),
            [(a, id, page), (b, ..), ..] if a > b => Some(((*id).clone(), (*page).clone())),
            _ => None,
        };
        self.channels.clear();
    }
}

/// Looks for the artists of a batch, in its order, and keeps the photos it finds. Also whether
/// YouTube Music is not answering at all.
pub(super) async fn look(s: &App, account: i64, batch: &[Wanted]) -> (Vec<Found>, bool) {
    let ask = Asking::new(s, account);
    let mut all: Vec<Search> = batch
        .iter()
        .map(|wanted| Search {
            wanted,
            channels: BTreeMap::new(),
            unanswered: false,
            page: None,
        })
        .collect();
    from_songs(&ask, &mut all).await;
    from_titles(&ask, &mut all).await;
    from_names(&ask, &mut all).await;
    let mut out = Vec::new();
    for one in all {
        out.push(match one.page {
            Some((id, page)) => photo(s, &id, page).await,
            None if one.unanswered => Found::Unanswered,
            None => Found::Nothing,
        });
    }
    (out, ask.down())
}

/// The channels credited on the videos the songs came from, asking for the ones not known yet: one
/// video for each artist, and another for whoever the first does not credit.
async fn from_songs(ask: &Asking<'_>, all: &mut [Search<'_>]) {
    let videos: BTreeSet<String> = all.iter().flat_map(|a| a.wanted.videos.clone()).collect();
    let mut known = known_credits(ask.s, videos).await;
    let credited = |known: &HashMap<String, Vec<Credited>>, one: &Search| {
        let mut channels: BTreeMap<String, usize> = BTreeMap::new();
        for video in &one.wanted.videos {
            let credits = known.get(video).into_iter().flatten();
            for credit in credits.filter(|c| same(&c.name, one.name())) {
                if let Some(id) = credit.channel_id.as_ref().filter(|id| channel(id)) {
                    *channels.entry(id.clone()).or_default() += 1;
                }
            }
        }
        channels
    };
    let mut silent: HashSet<String> = HashSet::new();
    for _ in 0..2 {
        let mut next = BTreeSet::new();
        for one in all.iter().filter(|one| credited(&known, one).is_empty()) {
            let mut left = one.wanted.videos.iter();
            next.extend(
                left.find(|v| !known.contains_key(*v) && !silent.contains(*v))
                    .cloned(),
            );
        }
        let answers = ask
            .helper::<Vec<Credited>>("credits", "videoIds", next.clone(), false)
            .await;
        for video in next {
            match answers.get(&video).cloned().flatten() {
                Some(credits) => {
                    keep_credits(ask.s, &video, &credits).await;
                    known.insert(video, credits);
                }
                None => {
                    silent.insert(video);
                }
            }
        }
    }
    for one in all.iter_mut() {
        if let Some(id) = &one.wanted.channel {
            one.channels = BTreeMap::from([(id.clone(), 1)]);
            continue;
        }
        one.channels = credited(&known, one);
        one.unanswered =
            one.channels.is_empty() && one.wanted.videos.iter().any(|v| silent.contains(v));
    }
    choose(ask, all, true).await;
}

/// The channel credited on a song with this name and one of the person's titles.
async fn from_titles(ask: &Asking<'_>, all: &mut [Search<'_>]) {
    let searches = |one: &Search| -> Vec<(String, String)> {
        let mut titles: Vec<String> = one.wanted.titles.iter().map(|t| base(t)).collect();
        // The longest titles are the least likely to be another artist's too.
        titles.sort_by_key(|t| std::cmp::Reverse(t.chars().count().min(60)));
        titles.dedup();
        titles
            .into_iter()
            .filter(|t| !t.is_empty())
            .take(SEARCHES)
            .map(|title| (format!("{} {title}", one.name()), title))
            .collect()
    };
    let queries: BTreeSet<String> = all
        .iter()
        .filter(|one| one.open())
        .flat_map(|one| searches(one).into_iter().map(|(query, _)| query))
        .collect();
    let found = ask
        .helper::<Vec<Song>>("song_credits", "queries", queries, false)
        .await;
    for one in all.iter_mut().filter(|one| one.open()) {
        for (query, title) in searches(one) {
            let Some(Some(songs)) = found.get(&query) else {
                one.unanswered = true;
                continue;
            };
            let fit = songs.iter().filter(|song| base(&song.title) == title);
            let ids: BTreeSet<String> = fit
                .flat_map(|song| &song.artists)
                .filter(|credit| same(&credit.name, &one.wanted.who.name))
                .filter_map(|credit| credit.channel_id.clone().filter(|id| channel(id)))
                .collect();
            for id in ids {
                *one.channels.entry(id).or_default() += 1;
            }
        }
    }
    choose(ask, all, false).await;
}

/// The artist's page with this very name, when its songs include one of the person's.
async fn from_names(ask: &Asking<'_>, all: &mut [Search<'_>]) {
    let names: BTreeSet<String> = all
        .iter()
        .filter(|one| one.open())
        .map(|one| one.name().to_owned())
        .collect();
    let found = ask
        .helper::<Vec<Credited>>("artists_named", "names", names, false)
        .await;
    for one in all.iter_mut().filter(|one| one.open()) {
        match found.get(one.name()) {
            Some(Some(list)) => {
                let alike = list.iter().filter(|a| same(&a.name, &one.wanted.who.name));
                let ids: BTreeSet<String> = alike.filter_map(|a| a.channel_id.clone()).collect();
                if ids.len() <= HOMONYMS {
                    one.channels = ids
                        .into_iter()
                        .filter(|id| channel(id))
                        .map(|id| (id, 1))
                        .collect();
                }
            }
            _ => one.unanswered = true,
        }
    }
    let ids = all.iter().flat_map(|one| one.channels.keys().cloned());
    let pages = ask.pages(ids.collect(), true).await;
    for one in all.iter_mut().filter(|one| !one.channels.is_empty()) {
        let titles: BTreeSet<String> = one.wanted.titles.iter().map(|t| base(t)).collect();
        one.channels.retain(|id, _| match pages.get(id) {
            Some(Some(page)) => page
                .titles
                .iter()
                .any(|t| !base(t).is_empty() && titles.contains(&base(t))),
            // Not answered: `choose` says so.
            _ => true,
        });
        one.choose(&pages, false);
    }
}

async fn choose(ask: &Asking<'_>, all: &mut [Search<'_>], credited: bool) {
    let ids = all.iter().flat_map(|one| one.channels.keys().cloned());
    let pages = ask.pages(ids.collect(), false).await;
    for one in all.iter_mut().filter(|one| !one.channels.is_empty()) {
        one.choose(&pages, credited);
    }
}

/// The address of an artist's page.
pub(super) fn address(channel: &str) -> String {
    format!("https://music.youtube.com/channel/{channel}")
}

/// The photo of one page, for a person who waits for it.
pub(super) async fn photo_of(s: &App, account: i64, channel: &str) -> Found {
    let mut ask = Asking::new(s, account);
    ask.priority = Priority::Browse;
    let pages = ask.pages(BTreeSet::from([channel.to_owned()]), false).await;
    match pages.get(channel) {
        Some(Some(page)) if page.artist => photo(s, channel, page.clone()).await,
        Some(Some(_)) => Found::Nothing,
        _ => Found::Unanswered,
    }
}

async fn photo(s: &App, id: &str, page: Page) -> Found {
    let subject = format!("{YOUTUBE}{id}");
    if let Some(known) = kept(s, &subject).await {
        return if known {
            Found::Photo(subject)
        } else {
            Found::Nothing
        };
    }
    let Some(image) = page.image else {
        return Found::Nothing;
    };
    // The page gives a wide band; its server cuts the square, around the face when it finds one.
    let square = match image.rsplit_once('=') {
        Some((picture, _)) => format!("{picture}=w{LARGE}-h{LARGE}-p-l90-rj"),
        None => image,
    };
    let host = |url: &str| on_host(url, &[".googleusercontent.com", ".ggpht.com"]);
    match fetch(s, &square, host, &[]).await {
        Ok(Some(sizes)) => {
            let credit = Credit {
                name: Some(page.name),
                page: address(id),
                ..Credit::default()
            };
            keep(s, subject.clone(), Some((credit, sizes))).await;
            Found::Photo(subject)
        }
        Ok(None) => Found::Nothing,
        Err(_) => Found::Unanswered,
    }
}

/// The names of the channels whose photo is kept.
async fn names_kept(s: &Server, channels: BTreeSet<String>) -> Vec<(String, String)> {
    let read = s.store.cache.read(move |c| {
        let mut q = c.prepare_cached(
            "SELECT name FROM artist_photos
             WHERE subject=? AND expires_at_ms>? AND image IS NOT NULL AND name IS NOT NULL",
        )?;
        let mut out = Vec::new();
        for id in channels {
            let subject = format!("{YOUTUBE}{id}");
            let name = q.query_row(params![subject, now_ms()], |r| r.get(0));
            if let Some(name) = name.optional()? {
                out.push((id, name));
            }
        }
        Ok(out)
    });
    match read {
        Ok(read) => read.await.unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

// What is known of the videos ----------------------------------------------------------------------

/// Remembers which video a saved song came from, by the title and artist its file carries.
pub(crate) fn keep_video(
    c: &rusqlite::Connection,
    library: i64,
    video: &str,
    title: &str,
    artist: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "INSERT OR REPLACE INTO song_videos(library_id,video_id,title,artist) VALUES(?,?,?,?)",
        params![library, video, title, artist],
    )?;
    Ok(())
}

/// Keeps who a video credits. An empty list is not kept: the video may only be out of reach today.
pub(crate) async fn keep_credits(s: &Server, video: &str, credits: &[Credited]) {
    if credits.is_empty() {
        return;
    }
    let (video, credits) = (video.to_owned(), credits.to_vec());
    let write = s.store.facts.write(move |c| {
        c.execute("DELETE FROM video_artists WHERE video_id=?", [&video])?;
        for (position, credit) in credits.iter().take(50).enumerate() {
            c.execute(
                "INSERT INTO video_artists(video_id,position,name,channel_id) VALUES(?,?,?,?)",
                params![
                    video,
                    position as i64,
                    credit.name.chars().take(300).collect::<String>(),
                    credit.channel_id.as_deref().filter(|id| channel(id))
                ],
            )?;
        }
        Ok(())
    });
    if let Ok(write) = write {
        let _ = write.await;
    }
}

async fn known_credits(s: &Server, videos: BTreeSet<String>) -> HashMap<String, Vec<Credited>> {
    let read = s.store.facts.read(move |c| {
        let mut q = c.prepare_cached(
            "SELECT name,channel_id FROM video_artists WHERE video_id=? ORDER BY position",
        )?;
        let mut out = HashMap::new();
        for video in videos {
            let credits = q
                .query_map([&video], |r| {
                    Ok(Credited {
                        name: r.get(0)?,
                        channel_id: r.get(1)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if !credits.is_empty() {
                out.insert(video, credits);
            }
        }
        Ok(out)
    });
    match read {
        Ok(read) => read.await.unwrap_or_default(),
        Err(_) => HashMap::new(),
    }
}

/// The videos the songs an account may see came from, by title, with the artist of each.
#[derive(Default)]
pub(super) struct Videos(HashMap<String, Vec<(String, String)>>);
impl Videos {
    pub(super) async fn of(s: &Server, account: i64) -> Self {
        let read = s.store.facts.read(move |c| {
            let mut q = c.prepare_cached(
                "SELECT v.title,v.artist,v.video_id FROM song_videos v
                 JOIN account_libraries a ON a.library_id=v.library_id WHERE a.account_id=?",
            )?;
            let mut rows = q.query([account])?;
            let mut all: HashMap<String, Vec<(String, String)>> = HashMap::new();
            while let Some(r) = rows.next()? {
                let (title, artist): (String, String) = (r.get(0)?, r.get(1)?);
                let song = (artists::key(&artist), r.get(2)?);
                all.entry(artists::key(&title)).or_default().push(song);
            }
            Ok(Self(all))
        });
        match read {
            Ok(read) => read.await.unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// The videos of some songs, given by title and artist. First the ones this artist signs alone.
    pub(super) fn from(&self, name: &str, songs: &[(String, String)], most: usize) -> Vec<String> {
        let name = artists::key(name);
        let mut songs: Vec<(String, String)> = songs
            .iter()
            .map(|(title, artist)| (artists::key(title), artists::key(artist)))
            .collect();
        songs.sort_by_key(|(_, artist)| *artist != name);
        let mut out: Vec<String> = Vec::new();
        for (title, artist) in &songs {
            for (credit, video) in self.0.get(title).into_iter().flatten() {
                // A file tagged again keeps its title and at least this name.
                let theirs = credit == artist || credit.contains(&name);
                if theirs && out.len() < most && !out.contains(video) {
                    out.push(video.clone());
                }
            }
        }
        out
    }
}
