//! One artist's part of the shared calendar: what MusicBrainz, the store and YouTube Music know of
//! their recent releases, weighed with [`super::rules`] and written to `cache.db` for every account
//! that follows them.
//!
//! - **The store** (iTunes Search API) lists the releases and their days. It has no MusicBrainz id,
//!   so its profile is linked by the titles it shares with the artist's recordings.
//! - **MusicBrainz** dates what the store sells again as new, and tells homonyms apart.
//! - **YouTube Music** corroborates what only the store knows, and gives the covers MusicBrainz's
//!   archive lacks. Nothing of the store but names, dates and lengths is kept or shown.
use super::super::*;
use super::rules::{self, Evidence, Kind, Known, Link, Role, Song, Status, release_key};
use jiff::civil::Date;
use requiem_engine::text::normalized;
use requiem_providers::{
    Answer, Capability, Mbid, ProviderId, Query, ReleaseGroupInfo, ReleaseTrack, StoreRelease,
    StoreReleaseKind, Storefront,
};
use sha2::{Digest, Sha256};

const HOUR_MS: i64 = 3600 * 1000;
pub(super) const DAY_MS: i64 = 24 * HOUR_MS;
/// How long a linked profile is trusted, and how long one without evidence is left alone.
const LINK_MS: i64 = 30 * DAY_MS;
const UNLINKED_MS: i64 = 7 * DAY_MS;
/// Exact-name profiles read to link one artist: each is a request to the store.
const PROFILES: usize = 20;
const ITUNES: &str = "itunesSearch";
const YOUTUBE: &str = "youtubeMusic";

/// The store country: catalogues and days differ between them. `MUSIC_STOREFRONT`, two letters (ES).
pub(super) fn storefront() -> Storefront {
    std::env::var("MUSIC_STOREFRONT")
        .ok()
        .and_then(|v| Storefront::parse(&v))
        .or_else(|| Storefront::parse("es"))
        .expect("a two-letter default")
}

pub(super) struct Artist {
    pub(super) mbid: Mbid,
    pub(super) name: String,
}

/// A release id that stays the same when the cache is rebuilt, in the form clients accept.
fn derived_id(source: &str) -> String {
    let hash = Sha256::digest(format!("requiem-release:{source}"));
    let mut id = [0u8; 16];
    id.copy_from_slice(&hash[..16]);
    id[6] = (id[6] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    crate::playlists::uuid_text(&id)
}

fn kind_of(kind: StoreReleaseKind) -> Kind {
    match kind {
        StoreReleaseKind::Album => Kind::Album,
        StoreReleaseKind::Ep => Kind::Ep,
        StoreReleaseKind::Single => Kind::Single,
    }
}

fn song(t: &ReleaseTrack) -> Song {
    Song {
        title: t.title.clone(),
        artist: t.credit.clone(),
        duration: t.length_ms.map(|ms| ms as f64 / 1000.0),
    }
}

/// One release as YouTube Music's artist page lists it: a year, never a day.
#[derive(Debug, Clone)]
struct Listed {
    browse: String,
    key: String,
    title: String,
    kind: Option<Kind>,
    year: String,
    thumbnail: Option<String>,
}

/// A release about to be written: the store's records of it (an explicit and a clean edition are
/// one release), its MusicBrainz group and its YouTube Music page.
struct Found {
    store: Vec<StoreRelease>,
    group: Option<ReleaseGroupInfo>,
    page: Option<Listed>,
    title: String,
    key: String,
    kind: Kind,
    credit: String,
    date: String,
    status: Status,
    confidence: f64,
    tracks: Vec<Song>,
    cover: Option<String>,
    role: Role,
    position: usize,
}

/// The store profile linked to the artist and its releases.
struct Profile {
    id: u64,
    releases: Vec<StoreRelease>,
    /// The store answers 200 releases at most: a full page left some out.
    full: bool,
}

/// How long a request may wait for a busy provider, and before it is tried a second time.
/// MusicBrainz refuses about half the requests of a bad hour (#86), and an artist it fails for
/// waits an hour, so one refusal is not taken for an answer.
#[derive(Clone, Copy)]
pub(super) struct Patience {
    wait: Duration,
    again: Option<Duration>,
}
impl Patience {
    pub(super) fn usual() -> Self {
        #[cfg(test)]
        if std::env::var_os("REQUIEM_LIVE_PROVIDERS").is_none() {
            return Self {
                wait: Duration::from_millis(100),
                again: Some(Duration::from_millis(10)),
            };
        }
        Self {
            wait: Duration::from_secs(45),
            again: Some(Duration::from_secs(5)),
        }
    }
    /// Several artists in a row failed: the rest of the pass does not wait for a provider that is
    /// down.
    pub(super) const NONE: Self = Self {
        wait: Duration::ZERO,
        again: None,
    };
}

struct Refresh<'a> {
    cx: &'a Context<'a>,
    artist: &'a Artist,
    storefront: Storefront,
    patience: Patience,
    /// A provider failed or served an older answer: asked again within the hour.
    complete: bool,
}

/// Whether this artist is due, and how many times in a row its refresh failed.
fn due(c: &Connection, artist: &str, now: i64) -> rusqlite::Result<bool> {
    Ok(c.query_row(
        "SELECT next_at_ms FROM calendar_refresh WHERE artist_mbid=?",
        [artist],
        |r| r.get::<_, i64>(0),
    )
    .optional()?
    .is_none_or(|next| next <= now))
}

/// Refresh one artist unless another account just did. Whether what is stored is current.
pub(super) async fn artist(
    cx: &Context<'_>,
    artist: &Artist,
    today: Date,
    patience: Patience,
) -> Result<bool> {
    let mbid = artist.mbid.as_str().to_owned();
    let wanted = mbid.clone();
    if !cx
        .s
        .store
        .cache
        .read(move |c| Ok(due(c, &wanted, now_ms())?))?
        .await?
    {
        return cx
            .s
            .store
            .cache
            .read(move |c| {
                Ok(c.query_row(
                    "SELECT failures FROM calendar_refresh WHERE artist_mbid=?",
                    [mbid],
                    |r| r.get::<_, i64>(0),
                )? == 0)
            })?
            .await
            .map_err(Into::into);
    }
    let mut refresh = Refresh {
        cx,
        artist,
        storefront: storefront(),
        patience,
        complete: true,
    };
    let found = refresh.gather(today).await?;
    let complete = refresh.complete && found.is_some();
    let front = refresh.storefront.as_str().to_owned();
    let name = artist.name.clone();
    cx.s.store
        .cache
        .write(move |c| {
            if let Some(found) = found {
                write(c, &mbid, &name, &front, &found, complete, today)?;
            }
            schedule(c, &mbid, complete)?;
            Ok(())
        })?
        .await?;
    Ok(complete)
}

/// A day until the next refresh; after failures, an hour that doubles up to that day.
fn schedule(c: &Connection, artist: &str, complete: bool) -> rusqlite::Result<()> {
    let now = now_ms();
    let failures: i64 = if complete {
        0
    } else {
        c.query_row(
            "SELECT failures FROM calendar_refresh WHERE artist_mbid=?",
            [artist],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0)
            + 1
    };
    let wait = match failures {
        0 => DAY_MS,
        n => (HOUR_MS << (n - 1).min(5)).min(DAY_MS),
    };
    c.execute(
        "INSERT INTO calendar_refresh(artist_mbid,next_at_ms,last_ok_at_ms,failures) VALUES(?1,?2,?3,?4)
         ON CONFLICT(artist_mbid) DO UPDATE SET next_at_ms=excluded.next_at_ms,
         last_ok_at_ms=coalesce(excluded.last_ok_at_ms,last_ok_at_ms),failures=excluded.failures",
        params![artist, now + wait, complete.then_some(now), failures],
    )?;
    Ok(())
}

impl Refresh<'_> {
    async fn ask(&mut self, capability: Capability, query: Query) -> Lookup {
        let (s, account, wait) = (self.cx.s, self.cx.p.id, self.patience.wait);
        let (mut found, mut current) =
            providers::ask_dated(s, account, capability, query.clone(), wait).await;
        if !current && let Some(pause) = self.patience.again {
            tokio::time::sleep(pause).await;
            (found, current) = providers::ask_dated(s, account, capability, query, wait).await;
        }
        if !current {
            self.complete = false;
            // Once is enough for an artist that will be asked again anyway.
            self.patience = Patience::NONE;
        }
        found
    }

    /// The artist's recent releases; `None` when MusicBrainz is down and nothing can be dated or
    /// told apart: what was known stays.
    async fn gather(&mut self, today: Date) -> Result<Option<Vec<Found>>> {
        let id = self.artist.mbid.clone();
        let groups = match self
            .ask(Capability::ReleaseCalendar, Query::Artist(id.clone()))
            .await
        {
            Lookup::Found(Answer::ReleaseGroups { items, .. }) => items,
            Lookup::Unavailable => return Ok(None),
            _ => Vec::new(),
        };
        let known: Vec<Known> = groups
            .iter()
            .filter_map(|g| {
                Some(Known {
                    key: release_key(&g.title),
                    kind: g.primary_type.as_deref().and_then(Kind::parse),
                    date: g.first_release_date.clone()?,
                })
            })
            .collect();
        let mut reference: BTreeSet<String> =
            groups.iter().map(|g| release_key(&g.title)).collect();
        if let Lookup::Found(Answer::RecordingTitles { titles, .. }) = self
            .ask(Capability::ArtistRecordings, Query::Artist(id))
            .await
        {
            reference.extend(titles.iter().map(|t| release_key(t)));
        }
        reference.remove("");

        let mut page: Option<Vec<Listed>> = None;
        let profile = self.store(&reference, &mut page).await?;
        self.cx.active().await?;
        let recent = |date: &str| {
            rules::day(date).is_some_and(|d| d > today || rules::in_window(d, today, 1))
        };
        let (catalogue, mut songs) = match profile {
            Some(profile) => self.songs(profile, recent).await,
            None => Default::default(),
        };

        // The store's own earlier records of a title date its later uploads.
        let earlier: Vec<Known> = catalogue
            .iter()
            .map(|r| Known {
                key: release_key(&r.title),
                kind: Some(kind_of(r.kind)),
                date: r.date.clone(),
            })
            .collect();
        let mut found: Vec<Found> = Vec::new();
        for r in catalogue.iter().filter(|r| recent(&r.date)) {
            let Some((role, position)) = rules::role(&r.credit, &r.title, &self.artist.name) else {
                continue;
            };
            let (key, kind) = (release_key(&r.title), kind_of(r.kind));
            let same = found
                .iter_mut()
                .find(|f| f.key == key && f.kind == kind && close(&f.date, &r.date, rules::WINDOW));
            match same {
                Some(f) => f.store.push(r.clone()),
                None => found.push(Found {
                    store: vec![r.clone()],
                    group: None,
                    page: None,
                    title: r.title.clone(),
                    key,
                    kind,
                    credit: r.credit.clone(),
                    date: r.date.clone(),
                    status: Status::Confirmed,
                    confidence: 0.7,
                    tracks: Vec::new(),
                    cover: None,
                    role,
                    position,
                }),
            }
        }
        for g in &groups {
            let (Some(kind), Some(date)) = (
                g.primary_type.as_deref().and_then(Kind::parse),
                g.first_release_date.as_deref(),
            ) else {
                continue;
            };
            let key = release_key(&g.title);
            if let Some(f) = found.iter_mut().find(|f| {
                f.group.is_none()
                    && f.key == key
                    && (f.kind == Kind::Single) == (kind == Kind::Single)
                    && (close(&f.date, date, rules::WINDOW) || f.date.starts_with(date))
            }) {
                if date.len() == 10 {
                    f.date = date.to_owned();
                }
                f.group = Some(g.clone());
                f.confidence = 1.0;
                continue;
            }
            if !recent(date) {
                continue;
            }
            let credit = g.credit.clone().unwrap_or_else(|| self.artist.name.clone());
            let (role, position) =
                rules::role(&credit, &g.title, &self.artist.name).unwrap_or((Role::Main, 0));
            found.push(Found {
                store: Vec::new(),
                group: Some(g.clone()),
                page: None,
                title: g.title.clone(),
                key,
                kind,
                credit,
                date: date.to_owned(),
                status: Status::Confirmed,
                confidence: 0.9,
                tracks: Vec::new(),
                cover: None,
                role,
                position,
            });
        }

        for f in &mut found {
            if let Some(g) = &f.group
                && let Lookup::Found(Answer::Cover { front }) = self
                    .ask(Capability::CoverArt, Query::ReleaseGroup(g.mbid.clone()))
                    .await
            {
                f.cover = Some(front);
            }
        }
        if page.is_none() && found.iter().any(|f| f.group.is_none() || f.cover.is_none()) {
            let mut titles = reference.clone();
            titles.extend(earlier.iter().map(|k| k.key.clone()));
            page = Some(self.channel(&titles).await?);
        }
        let page = page.unwrap_or_default();
        self.judge(&mut found, &catalogue, &known, &earlier, &page);
        for f in &mut found {
            if f.status == Status::Confirmed {
                f.tracks = self.tracks(f, &mut songs).await;
            }
        }
        self.cx.active().await?;
        Ok(Some(found))
    }

    /// What the evidence says of each release (`docs/multiplatform/storage.md`).
    fn judge(
        &self,
        found: &mut [Found],
        catalogue: &[StoreRelease],
        known: &[Known],
        earlier: &[Known],
        page: &[Listed],
    ) {
        let corroborated: BTreeSet<String> = known
            .iter()
            .map(|k| k.key.clone())
            .chain(page.iter().map(|l| l.key.clone()))
            .collect();
        let holders: BTreeSet<String> = catalogue
            .iter()
            .filter(|r| corroborated.contains(&release_key(&r.title)))
            .filter_map(|r| r.copyright_holder.as_deref().map(normalized))
            .collect();
        let dated: Vec<Known> = page
            .iter()
            .map(|l| Known {
                key: l.key.clone(),
                kind: l.kind,
                date: l.year.clone(),
            })
            .collect();
        for f in found {
            let same = |l: &&Listed| {
                l.key == f.key
                    && l.kind
                        .is_none_or(|k| (k == Kind::Single) == (f.kind == Kind::Single))
            };
            f.page = page
                .iter()
                .filter(same)
                .max_by(|a, b| a.year.cmp(&b.year))
                .cloned();
            if f.cover.is_none() {
                f.cover = f.page.as_ref().and_then(|l| l.thumbnail.clone());
            }
            let Some(day) = rules::day(&f.date) else {
                continue;
            };
            let known = known.iter().chain(earlier).chain(&dated);
            if let Some(original) = rules::original_date(&f.key, f.kind, day, known) {
                f.status = Status::Reissue;
                f.date = original;
                continue;
            }
            if f.group.is_some() {
                continue;
            }
            if f.page.is_some() {
                f.confidence = 0.9;
            }
            let evidence = Evidence {
                key: &f.key,
                credit: &f.credit,
                holder: f.store.iter().find_map(|r| r.copyright_holder.as_deref()),
            };
            if rules::suspect(&evidence, &self.artist.name, &corroborated, &holders) {
                f.status = Status::Unconfirmed;
                f.confidence = 0.3;
            }
        }
    }

    // The store --------------------------------------------------------------------------------

    /// The linked profile's releases; none while no profile is trusted or the store is off.
    async fn store(
        &mut self,
        reference: &BTreeSet<String>,
        page: &mut Option<Vec<Listed>>,
    ) -> Result<Option<Profile>> {
        if !self.cx.s.providers.enabled(ProviderId::ItunesSearch) {
            return Ok(None);
        }
        let front = self.storefront.clone();
        let id = match self.link(ITUNES, front.as_str()).await? {
            Some((link, id)) if link.trusted() => id.parse().ok(),
            Some(_) => return Ok(None),
            None => None,
        };
        if let Some(id) = id {
            return Ok(self.releases(id).await);
        }
        let key = normalized(&self.artist.name);
        let query = Query::StoreArtistName {
            name: self.artist.name.clone(),
            storefront: front.clone(),
        };
        let ids: Vec<u64> = match self.ask(Capability::StoreArtists, query).await {
            Lookup::Found(Answer::StoreArtists(list)) => list
                .iter()
                .filter(|a| normalized(&a.name) == key)
                .map(|a| a.id)
                .take(PROFILES)
                .collect(),
            Lookup::Unavailable => return Ok(None),
            _ => Vec::new(),
        };
        let named = ids.len();
        let mut profiles = Vec::new();
        for id in ids {
            // One unread profile could be the artist: nothing is linked without all of them.
            let Some(profile) = self.releases(id).await else {
                return Ok(None);
            };
            self.cx.active().await?;
            let found = rules::decisive(&keys(&profile.releases), reference);
            profiles.push(profile);
            if found {
                break;
            }
        }
        let titles: Vec<BTreeSet<String>> = profiles.iter().map(|p| keys(&p.releases)).collect();
        let mut choice = rules::choose_profile(&titles, reference);
        if let Some((_, _, link)) = &mut choice
            && *link == Link::Single
            && named > 1
        {
            *link = Link::Confirmed; // The rest were not even read.
        }
        if choice.is_some_and(|(_, _, link)| !link.trusted()) {
            let listed = self.channel(reference).await?;
            let mut wider = reference.clone();
            wider.extend(listed.iter().map(|l| l.key.clone()));
            choice = rules::choose_profile(&titles, &wider);
            *page = Some(listed);
        }
        let Some((index, shared, link)) = choice else {
            return Ok(None);
        };
        let profile = profiles.swap_remove(index);
        if self.complete || link.trusted() {
            let id = profile.id.to_string();
            self.save_link(ITUNES, front.as_str(), id, link, shared)
                .await?;
        }
        Ok(link.trusted().then_some(profile))
    }

    /// One profile's releases; `None` when the store did not answer.
    async fn releases(&mut self, id: u64) -> Option<Profile> {
        let query = Query::StoreArtist {
            id,
            storefront: self.storefront.clone(),
        };
        match self.ask(Capability::ReleaseCalendar, query).await {
            Lookup::Found(Answer::StoreReleases { items, truncated }) => Some(Profile {
                id,
                releases: items,
                full: truncated,
            }),
            Lookup::Unavailable => None,
            _ => Some(Profile {
                id,
                releases: Vec::new(),
                full: false,
            }),
        }
    }

    /// The profile's latest songs when it has recent releases or its page came full: the songs of
    /// each release, its right day, and the releases the page left out.
    async fn songs(
        &mut self,
        profile: Profile,
        recent: impl Fn(&str) -> bool,
    ) -> (Vec<StoreRelease>, HashMap<u64, Vec<ReleaseTrack>>) {
        let Profile {
            id,
            releases: mut catalogue,
            full,
        } = profile;
        let mut songs: HashMap<u64, Vec<ReleaseTrack>> = HashMap::new();
        if !full && !catalogue.iter().any(|r| recent(&r.date)) {
            return (catalogue, songs);
        }
        let query = Query::StoreSongs {
            id,
            storefront: self.storefront.clone(),
        };
        let Lookup::Found(Answer::Tracks(list)) =
            self.ask(Capability::ReleaseCalendar, query).await
        else {
            return (catalogue, songs);
        };
        for t in list {
            if let Some(release) = &t.release {
                songs.entry(release.id).or_default().push(t);
            }
        }
        for (id, list) in &songs {
            let Some(last) = list.iter().filter_map(|t| t.date.as_deref()).max() else {
                continue;
            };
            match catalogue.iter_mut().find(|r| r.id == *id) {
                Some(r) => {
                    if let (Some(day), Some(end)) = (rules::day(&r.date), rules::day(last))
                        && rules::days_between(day, end) == 1
                    {
                        r.date = last.to_owned();
                    }
                }
                None => {
                    // A song may be out before its record: the last one dates it only when all are.
                    let Some(release) = list
                        .first()
                        .and_then(|t| t.release.as_ref())
                        .filter(|r| r.track_count.is_some_and(|n| list.len() >= n as usize))
                    else {
                        continue;
                    };
                    catalogue.push(StoreRelease {
                        id: *id,
                        title: release.title.clone(),
                        kind: release.kind,
                        date: last.to_owned(),
                        track_count: release.track_count,
                        credit: release.credit.clone(),
                        credit_id: None,
                        copyright_year: None,
                        copyright_holder: None,
                    });
                }
            }
        }
        catalogue.sort_by_key(|r| r.id);
        (catalogue, songs)
    }

    /// The release's songs in order: from the latest ones when they are all there, or asked apart.
    async fn tracks(
        &mut self,
        f: &Found,
        songs: &mut HashMap<u64, Vec<ReleaseTrack>>,
    ) -> Vec<Song> {
        for r in &f.store {
            if let Some(mut list) = songs.remove(&r.id)
                && r.track_count.is_some_and(|n| list.len() >= n as usize)
            {
                list.sort_by_key(|t| (t.disc, t.position));
                return list.iter().map(song).collect();
            }
        }
        let query = match (f.store.first(), &f.group) {
            (Some(r), _) => Query::StoreCollection {
                id: r.id,
                storefront: self.storefront.clone(),
            },
            (None, Some(g)) => Query::ReleaseGroup(g.mbid.clone()),
            (None, None) => return Vec::new(),
        };
        match self.ask(Capability::ReleaseTracks, query).await {
            Lookup::Found(Answer::Tracks(list)) => list.iter().map(song).take(100).collect(),
            _ => Vec::new(),
        }
    }

    // YouTube Music ------------------------------------------------------------------------------

    /// The releases of the artist's channel, linked as a store profile is: by shared titles.
    async fn channel(&mut self, reference: &BTreeSet<String>) -> Result<Vec<Listed>> {
        if self.cx.s.config.sources.youtube.is_empty() {
            return Ok(Vec::new());
        }
        let known = match self.link(YOUTUBE, "").await? {
            Some((link, id)) if link.trusted() => Some(id),
            Some(_) => return Ok(Vec::new()),
            None => None,
        };
        if let Some(id) = known {
            return Ok(self.listed(&id).await.map(|(l, _)| l).unwrap_or_default());
        }
        let key = normalized(&self.artist.name);
        let args = json!({"query": self.artist.name, "limit": 5});
        let Some(found) = self.cx.external("search_artists", args).await else {
            self.complete = false;
            return Ok(Vec::new());
        };
        let channels: Vec<String> = found
            .iter()
            .filter(|f| f["name"].as_str().is_some_and(|n| normalized(n) == key))
            .filter_map(|f| f["channelId"].as_str().map(str::to_owned))
            .filter(|c| !c.is_empty())
            .take(3)
            .collect();
        let mut profiles = Vec::new();
        for id in channels {
            let Some((list, titles)) = self.listed(&id).await else {
                return Ok(Vec::new());
            };
            self.cx.active().await?;
            profiles.push((id, list, titles));
        }
        let titles: Vec<BTreeSet<String>> = profiles.iter().map(|p| p.2.clone()).collect();
        let Some((index, shared, link)) = rules::choose_profile(&titles, reference) else {
            return Ok(Vec::new());
        };
        let (id, list, _) = profiles.swap_remove(index);
        self.save_link(YOUTUBE, "", id, link, shared).await?;
        Ok(if link.trusted() { list } else { Vec::new() })
    }

    /// A channel's releases, and every title it shows as evidence; `None` when the helper failed.
    async fn listed(&mut self, channel: &str) -> Option<(Vec<Listed>, BTreeSet<String>)> {
        let Some(page) = self
            .cx
            .helper("artist", json!({"channelId": channel}))
            .await
        else {
            self.complete = false;
            return None;
        };
        let rows = |key: &str| page[key].as_array().cloned().unwrap_or_default();
        let list: Vec<Listed> = [("albums", Kind::Album), ("singles", Kind::Single)]
            .into_iter()
            .flat_map(|(section, fallback)| rows(section).into_iter().map(move |r| (r, fallback)))
            .filter_map(|(r, fallback)| {
                let title = r["title"].as_str()?.to_owned();
                let text = |v: &Value| match v {
                    Value::Number(n) => n.to_string(),
                    v => v.as_str().unwrap_or("").to_owned(),
                };
                Some(Listed {
                    browse: r["browseId"].as_str()?.to_owned(),
                    key: release_key(&title),
                    title,
                    kind: r["type"].as_str().and_then(Kind::parse).or(Some(fallback)),
                    year: text(&r["year"]),
                    thumbnail: r["thumbnail"]
                        .as_str()
                        .filter(|t| super::image_host(t))
                        .map(str::to_owned),
                })
            })
            .collect();
        let mut titles: BTreeSet<String> = list.iter().map(|l| l.key.clone()).collect();
        titles.extend(
            rows("topSongs")
                .iter()
                .filter_map(|s| s["title"].as_str().map(release_key)),
        );
        titles.remove("");
        Some((list, titles))
    }

    // Links --------------------------------------------------------------------------------------

    /// The profile this artist was linked to, while that is still trusted.
    async fn link(&self, provider: &'static str, front: &str) -> Result<Option<(Link, String)>> {
        let (artist, front) = (self.artist.mbid.as_str().to_owned(), front.to_owned());
        let now = now_ms();
        Ok(self
            .cx
            .s
            .store
            .cache
            .read(move |c| {
                let row = c
                    .query_row(
                        "SELECT verdict,external_id,checked_at_ms FROM artist_links
                         WHERE artist_mbid=? AND provider=? AND storefront=?
                         ORDER BY checked_at_ms DESC LIMIT 1",
                        params![artist, provider, front],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, i64>(2)?,
                            ))
                        },
                    )
                    .optional()?;
                Ok(row.and_then(|(verdict, id, checked)| {
                    let link = match verdict.as_str() {
                        "confirmed" => Link::Confirmed,
                        "single" => Link::Single,
                        "tied" => Link::Tied,
                        _ => Link::Unconfirmed,
                    };
                    let lasts = if link.trusted() { LINK_MS } else { UNLINKED_MS };
                    (now - checked < lasts).then_some((link, id))
                }))
            })?
            .await?)
    }

    async fn save_link(
        &self,
        provider: &'static str,
        front: &str,
        id: String,
        link: Link,
        shared: usize,
    ) -> Result<()> {
        let (artist, front) = (self.artist.mbid.as_str().to_owned(), front.to_owned());
        self.cx
            .s
            .store
            .cache
            .write(move |c| {
                c.execute(
                    "DELETE FROM artist_links WHERE artist_mbid=? AND provider=? AND storefront=?",
                    params![artist, provider, front],
                )?;
                c.execute(
                    "INSERT INTO artist_links(artist_mbid,provider,storefront,external_id,verdict,
                     shared_titles,checked_at_ms) VALUES(?,?,?,?,?,?,?)",
                    params![
                        artist,
                        provider,
                        front,
                        id,
                        link.stored(),
                        shared as i64,
                        now_ms()
                    ],
                )?;
                Ok(())
            })?
            .await
            .map_err(Into::into)
    }
}

fn keys(releases: &[StoreRelease]) -> BTreeSet<String> {
    releases.iter().map(|r| release_key(&r.title)).collect()
}

fn close(a: &str, b: &str, days: i64) -> bool {
    match (rules::day(a), rules::day(b)) {
        (Some(a), Some(b)) => rules::days_between(a, b).abs() <= days,
        _ => false,
    }
}

// Storage ----------------------------------------------------------------------------------------

/// Write what one artist's refresh found. A release another artist's refresh wrote (the same store
/// record, group or page, or the same title and day crediting this artist) is that same row.
fn write(
    c: &Connection,
    artist: &str,
    name: &str,
    front: &str,
    found: &[Found],
    complete: bool,
    today: Date,
) -> requiem_store::Result<()> {
    let now = now_ms();
    let mut touched = Vec::new();
    for f in found {
        let id = upsert(c, (artist, name), front, f, now)?;
        c.execute(
            "INSERT INTO release_artists(release_id,artist_mbid,position,role) VALUES(?,?,?,?)
             ON CONFLICT(release_id,artist_mbid) DO UPDATE SET position=excluded.position,role=excluded.role",
            params![
                id,
                artist,
                f.position as i64,
                match f.role {
                    Role::Main => "main",
                    Role::Featured => "featured",
                }
            ],
        )?;
        touched.push(id);
    }
    if complete {
        // Withdrawn or moved to another artist since: no longer this artist's news.
        let oldest = today
            .checked_sub(jiff::Span::new().days(rules::WINDOW))
            .map(|d| d.to_string())
            .unwrap_or_default();
        c.execute(
            "DELETE FROM release_artists WHERE artist_mbid=?1
             AND release_id NOT IN (SELECT value FROM json_each(?2))
             AND release_id IN (SELECT id FROM releases WHERE date>=?3)",
            params![artist, json!(touched).to_string(), oldest],
        )?;
        c.execute(
            "DELETE FROM releases WHERE date>=? AND NOT EXISTS
             (SELECT 1 FROM release_artists WHERE release_id=releases.id)",
            [oldest],
        )?;
    }
    Ok(())
}

fn upsert(
    c: &Connection,
    (mbid, artist): (&str, &str),
    front: &str,
    f: &Found,
    now: i64,
) -> requiem_store::Result<i64> {
    let mut sources: Vec<(&str, &str, String)> = Vec::new();
    for r in &f.store {
        sources.push((ITUNES, front, r.id.to_string()));
    }
    if let Some(g) = &f.group {
        sources.push(("musicBrainz", "", g.mbid.as_str().to_owned()));
    }
    if let Some(l) = &f.page {
        sources.push((YOUTUBE, "", l.browse.clone()));
    }
    let mut rows = BTreeSet::new();
    for (provider, front, id) in &sources {
        let known: Option<i64> = c
            .query_row(
                "SELECT release_id FROM release_sources WHERE provider=? AND storefront=? AND external_id=?",
                params![provider, front, id],
                |r| r.get(0),
            )
            .optional()?;
        rows.extend(known);
    }
    let mut q =
        c.prepare_cached("SELECT id,title,credit,kind,date FROM releases WHERE match_key=?")?;
    let twins = q
        .query_map([&f.key], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, title, credit, kind, date) in twins {
        if (kind == "single") == (f.kind == Kind::Single)
            && close(&date, &f.date, 1)
            && rules::role(&credit, &title, artist).is_some()
        {
            rows.insert(id);
        }
    }
    let mut rows = rows.into_iter();
    let keep = rows.next();
    for other in rows {
        let Some(keep) = keep else { break };
        c.execute(
            "UPDATE release_sources SET release_id=? WHERE release_id=?",
            params![keep, other],
        )?;
        c.execute(
            "INSERT OR IGNORE INTO release_artists(release_id,artist_mbid,position,role)
             SELECT ?,artist_mbid,position,role FROM release_artists WHERE release_id=?",
            params![keep, other],
        )?;
        c.execute("DELETE FROM releases WHERE id=?", [other])?;
    }
    let group = f.group.as_ref().map(|g| g.mbid.as_str());
    let tracks = json!(f.tracks).to_string();
    let id = match keep {
        Some(id) => {
            // A record another artist's sources showed to be old stays old, and a source that failed
            // today does not erase the songs or the cover it gave before.
            c.execute(
                "UPDATE releases SET release_group_mbid=coalesce(?2,release_group_mbid),title=?3,match_key=?4,
                 kind=?5,credit=?6,date=CASE WHEN status='reissue' AND ?8<>'reissue' AND shared THEN date ELSE ?7 END,
                 status=CASE WHEN status='reissue' AND shared THEN status ELSE ?8 END,
                 confidence=?9,corroborated=max(corroborated,?10),
                 tracks=CASE WHEN ?11='[]' THEN tracks ELSE ?11 END,
                 cover=coalesce(?12,cover),last_seen_at_ms=?13
                 FROM (SELECT EXISTS(SELECT 1 FROM release_artists
                       WHERE release_id=?1 AND artist_mbid<>?14) AS shared) WHERE id=?1",
                params![
                    id,
                    group,
                    f.title,
                    f.key,
                    f.kind.stored(),
                    f.credit,
                    f.date,
                    f.status.stored(),
                    f.confidence,
                    group.is_some(),
                    tracks,
                    f.cover,
                    now,
                    mbid
                ],
            )?;
            id
        }
        None => {
            let public = match (f.store.iter().map(|r| r.id).min(), group) {
                (Some(id), _) => derived_id(&format!("itunes:{id}")),
                (None, Some(mbid)) => mbid.to_owned(),
                (None, None) => derived_id(&f.key),
            };
            c.query_row(
                "INSERT INTO releases(public_id,release_group_mbid,title,match_key,kind,credit,date,status,
                 confidence,corroborated,tracks,cover,first_seen_at_ms,last_seen_at_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13) RETURNING id",
                params![
                    public,
                    group,
                    f.title,
                    f.key,
                    f.kind.stored(),
                    f.credit,
                    f.date,
                    f.status.stored(),
                    f.confidence,
                    group.is_some(),
                    tracks,
                    f.cover,
                    now
                ],
                |r| r.get(0),
            )?
        }
    };
    let mut insert = c.prepare_cached(
        "INSERT INTO release_sources(provider,storefront,external_id,release_id,title,date,kind,credit,
         copyright_holder,signals,first_seen_at_ms,last_seen_at_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11)
         ON CONFLICT(provider,storefront,external_id) DO UPDATE SET release_id=excluded.release_id,
         title=excluded.title,date=excluded.date,kind=excluded.kind,credit=excluded.credit,
         copyright_holder=coalesce(excluded.copyright_holder,copyright_holder),
         signals=excluded.signals,last_seen_at_ms=excluded.last_seen_at_ms",
    )?;
    for r in &f.store {
        insert.execute(params![
            ITUNES,
            front,
            r.id.to_string(),
            id,
            r.title,
            r.date,
            kind_of(r.kind).stored(),
            r.credit,
            r.copyright_holder,
            json!({"tracks": r.track_count, "copyrightYear": r.copyright_year}).to_string(),
            now
        ])?;
    }
    if let Some(g) = &f.group {
        insert.execute(params![
            "musicBrainz",
            "",
            g.mbid.as_str(),
            id,
            g.title,
            g.first_release_date,
            g.primary_type.as_deref().map(str::to_lowercase),
            g.credit,
            None::<String>,
            "{}",
            now
        ])?;
    }
    if let Some(l) = &f.page {
        insert.execute(params![
            YOUTUBE,
            "",
            l.browse,
            id,
            l.title,
            l.year,
            l.kind.map(Kind::stored),
            None::<String>,
            None::<String>,
            "{}",
            now
        ])?;
    }
    Ok(id)
}
