//! The lists of 1.0 that 0.X did not have (#88): the daily mix, one mix per genre and the weekly
//! radar of new releases. See `docs/multiplatform/recommendations.md`, «Generated lists».
use super::build::{LOCAL_MINIMUM, artist_songs, proposal, proposals, resolve, round_robin, size};
use super::profile::PATIENCE;
use super::*;
use requiem_engine::{
    Artist, Candidate, Mark, Related, Request, TrackRef, Via,
    text::{normalized, primary},
};
use requiem_providers::{Answer, Capability, Genre, Mbid, Query as Ask};

const DAILY_NAME: &str = "Mix diario";
const DAILY_DESCRIPTION: &str = "Lo que te gusta y canciones nuevas para ti. Cambia cada día.";
const RADAR_NAME: &str = "Radar de novedades";
const RADAR_DESCRIPTION: &str =
    "Lo último de los artistas que escuchas y de otros parecidos. Se renueva cada viernes.";
const YEAR_MS: i64 = 365 * 24 * 3600 * 1000;
const MONTH_MS: i64 = 28 * 24 * 3600 * 1000;
/// Songs of the past year a daily mix may draw from, and artists it is about.
const HISTORY: usize = 1000;
const ABOUT: usize = 60;
/// The mix weighs this many times its size of known songs, and as many new ones.
const CHOICE: usize = 3;
/// Genre mixes made without being asked for, and with the ones the person chose.
const GENRES: usize = 3;
const CHOSEN_GENRES: usize = 5;
/// Artists whose genres are read, artists of one mix, and artists a genre needs to have a mix.
const TAGGED: usize = 25;
const GENRE_ARTISTS: usize = 10;
const GENRE_MINIMUM: usize = 3;
/// Popular songs of a chosen genre located for one mix.
const GENRE_PROPOSALS: usize = 40;
const RADAR_MINIMUM: usize = 3;

/// SplitMix64: the same seed gives the same list, so an update repeated on one day changes nothing.
struct Dice(u64);
impl Dice {
    /// A number from 0 (excluded) to 1.
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (((z ^ (z >> 31)) >> 11) + 1) as f64 / (1u64 << 53) as f64
    }

    /// `count` of `list` without repeating, the heavier ones more often (Efraimidis and Spirakis).
    fn draw<T>(&mut self, list: Vec<(T, f64)>, count: usize) -> Vec<T> {
        let mut keyed: Vec<(f64, T)> = list
            .into_iter()
            .map(|(item, weight)| (self.roll().powf(1.0 / weight.max(0.01)), item))
            .collect();
        keyed.sort_by(|a, b| b.0.total_cmp(&a.0));
        keyed.truncate(count);
        keyed.into_iter().map(|(_, item)| item).collect()
    }
}

/// The Friday a week of releases starts on.
fn friday(today: Date) -> Date {
    let back = (today.weekday().to_monday_zero_offset() + 3) % 7;
    today
        .checked_sub(jiff::Span::new().days(i64::from(back)))
        .unwrap_or(today)
}

/// One update of an account's lists.
pub(super) struct Pass<'a> {
    pub(super) cx: &'a Context<'a>,
    pub(super) again: &'a Again,
    /// The person's day and the zone it is counted in.
    pub(super) today: Date,
    pub(super) zone: TimeZone,
}

/// A genre, how much its artists weigh together, and those artists (name and MBID).
type Tagged = (&'static genres::Family, f64, Vec<(String, String)>);

/// What a daily mix is made from.
struct Material {
    previous: Vec<Entry>,
    /// Heard in the past year, with their plays.
    heard: Vec<(catalog::Track, i64)>,
    /// Favourites outside the library.
    favourites: Vec<catalog::Track>,
    /// Songs of the other generated lists.
    listed: Vec<Entry>,
    taste: requiem_engine::Taste,
    profile: requiem_engine::Profile,
}

fn favourites(c: &Connection, account: i64) -> requiem_store::Result<Vec<catalog::Track>> {
    let ids: Vec<i64> = c
        .prepare_cached(
            "SELECT report_id FROM track_preferences WHERE account_id=? AND favorite=1
             ORDER BY updated_at_ms DESC LIMIT 1000",
        )?
        .query_map([account], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut found = Vec::new();
    for id in ids {
        found.extend(catalog::report(c, id)?);
    }
    Ok(found)
}

fn material(
    c: &Connection,
    account: i64,
    now: i64,
    marks: &[Mark],
) -> requiem_store::Result<Material> {
    let mut listed = Vec::new();
    for row in rows(c, account, None)? {
        if matches!(kind(&row.key), "weekly" | "similar" | "genre" | "radar") {
            listed.extend(entries(c, account, &row.key)?.into_iter().map(|e| e.entry));
        }
    }
    let previous = entries(c, account, "daily")?;
    Ok(Material {
        previous: previous.into_iter().map(|e| e.entry).collect(),
        heard: build::played(c, account, Some(now - YEAR_MS), None, 1, HISTORY)?,
        favourites: favourites(c, account)?,
        listed,
        taste: crate::recommend::taste(c, account, now, marks)?,
        profile: choices::welcome(c, account)?.unwrap_or_default().profile,
    })
}

/// The day's choice: about half known and half new, as the person's profile says, by the engine's
/// rules. `about` are the artists the mix is about.
fn choose(
    m: Material,
    about: Vec<Artist>,
    similar: &[profile::Related],
    now: i64,
    seed: u64,
) -> Vec<Entry> {
    let mut dice = Dice(seed);
    let plain = |track| Entry {
        track,
        cover: None,
        wanted: None,
    };
    let refer = |t: &catalog::Track| TrackRef::new(t.source.as_str(), &t.source_id);
    let mut artists: Vec<Artist> = about;
    let mut add = |credit: &str| {
        let key = primary(credit);
        if !key.is_empty()
            && artists.len() < ABOUT
            && !artists.iter().any(|a| normalized(&a.name) == key)
        {
            artists.push(Artist::named(&key));
        }
    };
    m.favourites.iter().for_each(|t| add(&t.artist));
    // One play says little of an artist: it may only have followed another song.
    let often = m.heard.iter().filter(|(_, plays)| *plays > 1);
    often.for_each(|(t, _)| add(&t.artist));
    if artists.is_empty() {
        return Vec::new();
    }
    let related = similar
        .iter()
        .flat_map(|a| a.seeds.iter().map(move |s| (a, s)))
        .filter_map(|(a, seed)| {
            Some(Related {
                artist: Artist {
                    name: a.name.clone(),
                    mbid: Some(a.mbid.clone()),
                    country: a.country.clone(),
                },
                seed: artists
                    .iter()
                    .position(|s| s.mbid.as_deref() == Some(&seed.mbid))?,
                via: Via::Similar,
                score: a.score,
            })
        })
        // Each stored list already chose its songs in this person's context.
        .chain(m.listed.iter().map(|e| Related {
            artist: Artist::named(&primary(&e.track.artist)),
            seed: 0,
            via: Via::Similar,
            score: requiem_engine::STRONG_SIMILARITY,
        }))
        .collect();
    let known = m
        .heard
        .into_iter()
        .map(|(t, plays)| (plain(t), (plays as f64).sqrt()))
        .chain(m.favourites.into_iter().map(|t| (plain(t), 2.0)))
        .collect();
    let new = m.listed.into_iter().map(|e| (e, 1.0)).collect();
    let mut pool = dice.draw(new, CHOICE * size());
    pool.extend(dice.draw(known, CHOICE * size()));
    let yesterday: HashSet<TrackRef> = m.previous.iter().map(|e| refer(&e.track)).collect();
    let mut by_ref: HashMap<TrackRef, Entry> = HashMap::new();
    let mut candidates = Vec::new();
    for e in pool {
        let track = refer(&e.track);
        if by_ref.contains_key(&track) {
            continue;
        }
        candidates.push(Candidate {
            track: track.clone(),
            title: e.track.title.clone(),
            credit: e.track.artist.clone(),
            artists: Vec::new(),
            recording: e.track.recording_mbid.clone(),
            isrc: e.track.isrc.clone(),
            duration_ms: e.track.duration.map(|s| (s * 1000.0) as u64),
        });
        by_ref.insert(track, e);
    }
    let fresh = by_ref.keys().filter(|t| !yesterday.contains(t)).count();
    let request = Request {
        seeds: artists,
        seed_track: None,
        related,
        candidates,
        profile: m.profile,
        size: size(),
        // A small library repeats songs rather than running out of them.
        exclude: if fresh >= size() {
            yesterday.into_iter().collect()
        } else {
            Vec::new()
        },
        sources: ["navidrome", "youtube", "authorized_http"]
            .map(str::to_owned)
            .into(),
        blocks: requiem_engine::Blocks::default(),
        session: Vec::new(),
        now_ms: now,
        seed,
    };
    requiem_engine::select(&request, &m.taste)
        .picks
        .iter()
        .filter_map(|p| by_ref.remove(&p.track))
        .collect()
}

impl Pass<'_> {
    async fn row(&self, key: &str) -> Result<Option<Row>> {
        let (account, key) = (self.cx.p.id, key.to_owned());
        Ok(self
            .cx
            .s
            .store
            .facts
            .read(move |c| Ok(rows(c, account, Some(&key))?))?
            .await?
            .into_iter()
            .next())
    }

    async fn ready(
        &self,
        key: String,
        name: &str,
        text: String,
        list: Vec<Entry>,
        shelf: i64,
    ) -> Result<()> {
        save_list(
            self.cx,
            Write {
                key,
                name: name.into(),
                description: text,
                state: "ready",
                error: None,
                entries: Some(list),
                touch: true,
                shelf,
            },
        )
        .await
    }

    /// «Mix diario»: songs this account knows and new ones from its other lists, chosen again each
    /// day of the person's calendar. It asks no provider.
    pub(super) async fn daily(&self, profile: &Profile) -> Result<()> {
        let asked = self.again.asks("daily");
        let row = self.row("daily").await?;
        if !asked && row.is_some_and(|r| day(r.updated_ms, &self.zone) >= self.today) {
            return Ok(());
        }
        let starred = self.cx.starred().await;
        let mut list = self.chosen(profile, &starred, asked).await?;
        // A song this person can no longer read leaves its place to another.
        for _ in 0..3 {
            self.cx.check(list.iter().map(|e| &e.track)).await;
            if list.iter().all(|e| self.cx.playable(&e.track)) {
                break;
            }
            list = self.chosen(profile, &starred, asked).await?;
        }
        list.retain(|e| self.cx.playable(&e.track));
        self.cx.active().await?;
        if list.len() < LOCAL_MINIMUM {
            return Ok(()); // Yesterday's, if there is one, is better than nothing.
        }
        let text = DAILY_DESCRIPTION.into();
        self.ready("daily".into(), DAILY_NAME, text, list, DAILY_SHELF)
            .await
    }

    /// The day's songs among the ones known to play.
    async fn chosen(
        &self,
        profile: &Profile,
        starred: &[Value],
        asked: bool,
    ) -> Result<Vec<Entry>> {
        let account = self.cx.p.id;
        let now = now_ms();
        let marks: Vec<Mark> = starred.iter().map(build::mark).collect();
        let mut m = self
            .cx
            .s
            .store
            .facts
            .read(move |c| material(c, account, now, &marks))?
            .await?;
        let library = starred.iter().filter_map(build::library_track);
        m.favourites.extend(library);
        m.heard.retain(|(t, _)| self.cx.playable(t));
        m.favourites.retain(|t| self.cx.playable(t));
        m.listed.retain(|e| self.cx.playable(&e.track));
        let about = profile::followed(self.cx.s, account)
            .await?
            .into_iter()
            .map(|h| {
                let key = normalized(&h.name);
                let seed = profile.seeds.iter().find(|s| normalized(&s.name) == key);
                Artist {
                    mbid: seed.and_then(|s| s.mbid.clone()),
                    name: h.name,
                    country: seed.and_then(|s| s.country.clone()),
                }
            })
            .collect();
        let seed = if asked {
            now as u64 // Asked for: other songs, not the same ones again.
        } else {
            let day = i64::from(self.today.year()) * 1000 + i64::from(self.today.day_of_year());
            day as u64 ^ ((account as u64) << 32)
        };
        let similar = profile.artists.clone();
        Ok(
            tokio::task::spawn_blocking(move || choose(m, about, &similar, now, seed))
                .await
                .unwrap_or_default(),
        )
    }

    /// The genres of the artists the account listens to and of the similar ones, with those artists
    /// and how much they weigh together. The flag says whether a provider failed.
    async fn tagged(&self, profile: &Profile) -> Result<(Vec<Tagged>, bool)> {
        let mut similar: Vec<&profile::Related> = profile.artists.iter().collect();
        similar.sort_by(|a, b| b.score.total_cmp(&a.score));
        let artists = profile
            .seeds
            .iter()
            .filter(|s| s.status == "identified")
            .filter_map(|s| Some((s.name.as_str(), s.mbid.as_deref()?, 2.0)))
            .chain(
                similar
                    .iter()
                    .map(|a| (a.name.as_str(), a.mbid.as_str(), a.score)),
            )
            .take(TAGGED);
        let mut found: Vec<Tagged> = Vec::new();
        let mut pages = profile::Pages::new(self.cx.s, self.cx.p.id);
        for (name, mbid, weight) in artists {
            let Some(mbid) = Mbid::parse(mbid) else {
                continue;
            };
            let key = mbid.as_str().to_owned();
            let Some(page) = pages.read(mbid).await else {
                continue;
            };
            // An artist counts for its two main genres: one that dabbles in many says little.
            for family in genres::of(profile::tags(&page)).into_iter().take(2) {
                let artist = (name.to_owned(), key.clone());
                match found.iter_mut().find(|(f, _, _)| f.slug == family.slug) {
                    Some((_, total, artists)) => {
                        *total += weight;
                        artists.push(artist);
                    }
                    None => found.push((family, weight, vec![artist])),
                }
            }
            self.cx.active().await?;
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        pages.trouble.iter().for_each(|why| self.cx.note(*why));
        Ok((found, !pages.trouble.is_empty()))
    }

    /// «Mix *genre*», weekly: the artists of one genre among the listened and the similar ones, in
    /// turns. The genres the person chose come first and are completed with popular songs of the
    /// genre while few of its artists are known.
    pub(super) async fn genres(
        &self,
        profile: &Profile,
        songs: &mut HashMap<String, Vec<Entry>>,
    ) -> Result<()> {
        let account = self.cx.p.id;
        let (stored, chosen, short) = self
            .cx
            .s
            .store
            .facts
            .read(move |c| {
                let mut stored = rows(c, account, None)?;
                stored.retain(|r| kind(&r.key) == "genre");
                // What a failed provider left short does not wait a week.
                let mut short = HashSet::new();
                if stored_state(c, account)?.is_some_and(|st| st.value.soon()) {
                    for row in &stored {
                        if entries(c, account, &row.key)?.len() < size() / 2 {
                            short.insert(row.key.clone());
                        }
                    }
                }
                let chosen = choices::welcome(c, account)?.unwrap_or_default();
                Ok((stored, chosen, short))
            })?
            .await?;
        let chosen: Vec<&genres::Family> = chosen
            .genres
            .iter()
            .filter_map(|slug| genres::find(slug))
            .take(CHOSEN_GENRES)
            .collect();
        let now = now_ms();
        let key = |f: &genres::Family| format!("genre:{}", f.slug);
        let current = |key: &str| {
            stored.iter().any(|r| {
                r.key == key && now - r.updated_ms < REBUILD_AFTER_MS && !short.contains(key)
            })
        };
        if *self.again == Again::Due
            && !stored.is_empty()
            && stored.iter().all(|r| current(&r.key))
            && chosen.iter().all(|f| current(&key(f)))
        {
            return Ok(());
        }
        let (tagged, failed) = self.tagged(profile).await?;
        let mut wanted: Vec<(&genres::Family, &[(String, String)])> = chosen
            .iter()
            .map(|f| {
                let known = tagged.iter().find(|(t, _, _)| t.slug == f.slug);
                (*f, known.map_or(&[][..], |(_, _, artists)| artists))
            })
            .collect();
        for (family, _, artists) in &tagged {
            if wanted.len() >= GENRES {
                break;
            }
            if artists.len() >= GENRE_MINIMUM && !chosen.iter().any(|f| f.slug == family.slug) {
                wanted.push((family, artists));
            }
        }
        for (index, (family, artists)) in wanted.iter().enumerate() {
            let key = key(family);
            if !self.again.asks(&key) && (*self.again != Again::Due || current(&key)) {
                continue;
            }
            let mut per_artist = Vec::new();
            for (name, mbid) in artists.iter().take(GENRE_ARTISTS) {
                per_artist.push(artist_songs(self.cx, name, mbid, songs).await?);
            }
            let mut list = round_robin(&per_artist);
            let used: Vec<&str> = artists
                .iter()
                .zip(&per_artist)
                .filter(|(_, songs)| !songs.is_empty())
                .map(|((name, _), _)| name.as_str())
                .collect();
            // Half a mix of artists in this person's context is better than popular strangers.
            if list.len() < size() / 2 && index < chosen.len() {
                self.popular(family, &key, &mut list).await?;
            }
            self.cx.active().await?;
            if list.len() < LOCAL_MINIMUM {
                continue;
            }
            let text = match used.as_slice() {
                [] => "Canciones conocidas de este género.".to_owned(),
                [a, b, c, _, ..] => format!("Canciones de {a}, {b}, {c} y mas."),
                names => format!("Canciones de {}.", build::listed(names)),
            };
            let name = format!("Mix {}", family.name);
            let shelf = GENRE_SHELF + index as i64;
            self.ready(key, &name, text, list, shelf).await?;
        }
        // A provider that failed may only hide a genre: nothing is dropped then.
        if !failed && matches!(profile.state.as_str(), "ready" | "no_similar_results") {
            for row in &stored {
                if !wanted.iter().any(|(f, _)| key(f) == row.key) {
                    drop_list(self.cx, row.key.clone()).await?;
                }
            }
        }
        Ok(())
    }

    /// Adds popular songs of a genre to its mix, at most two by one artist.
    async fn popular(
        &self,
        family: &genres::Family,
        key: &str,
        list: &mut Vec<Entry>,
    ) -> Result<()> {
        let account = self.cx.p.id;
        let Some(genre) = family.genres.first().and_then(|g| Genre::parse(g)) else {
            return Ok(());
        };
        let ask = || {
            providers::ask(
                self.cx.s,
                account,
                Capability::GenreRecordings,
                Ask::Genre(genre.clone()),
                PATIENCE,
            )
        };
        let mut found = ask().await;
        if matches!(found, Lookup::Unavailable(why) if why.passes()) {
            // It usually takes 8 s, and sometimes more than its limit (22-12-2026).
            self.cx.active().await?;
            found = ask().await;
        }
        let found = match found {
            Lookup::Found(Answer::GenreRecordings(found)) => found,
            Lookup::Unavailable(why) => {
                self.cx.note(why);
                return Ok(());
            }
            _ => return Ok(()),
        };
        let week = (now_ms() / WEEK_MS) as u64;
        let mut dice = Dice(if self.again.asks(key) {
            now_ms() as u64
        } else {
            week ^ ((account as u64) << 32)
        });
        let weighed = found
            .into_iter()
            .map(|r| (r.recording, (r.popularity / 100.0).powi(2)))
            .collect();
        // One metadata request.
        let ids: Vec<Mbid> =
            dice.draw(weighed, requiem_providers::adapters::RECORDINGS_PER_REQUEST);
        let ask = Ask::Recordings(ids.clone());
        let details = providers::ask(
            self.cx.s,
            account,
            Capability::RecordingDetails,
            ask,
            PATIENCE,
        );
        let details = match details.await {
            Lookup::Found(Answer::Recordings(details)) => details,
            Lookup::Unavailable(why) => {
                self.cx.note(why);
                return Ok(());
            }
            _ => return Ok(()),
        };
        let stored = key.to_owned();
        let previous: Vec<Entry> = self
            .cx
            .s
            .store
            .facts
            .read(move |c| entries(c, account, &stored))?
            .await?
            .into_iter()
            .map(|e| e.entry)
            .collect();
        let known = proposals(&previous);
        let mut artists: HashMap<String, usize> = HashMap::new();
        for e in list.iter() {
            *artists.entry(primary(&e.track.artist)).or_default() += 1;
        }
        // In the drawn order: the answer comes keyed by recording.
        let drawn = ids
            .iter()
            .filter_map(|id| details.iter().find(|d| d.mbid == *id));
        for d in drawn.take(GENRE_PROPOSALS) {
            if list.len() >= size() {
                break;
            }
            let count = artists.entry(primary(&d.credit)).or_default();
            if *count >= 2 {
                continue;
            }
            let wanted = proposal(d);
            let key = (normalized(&wanted.artist), normalized(&wanted.title));
            let entry = match known.get(&key) {
                Some(entry) => Some((*entry).clone()),
                None => resolve(self.cx, &wanted).await?.0,
            };
            if let Some(entry) = entry
                && list
                    .iter()
                    .all(|e| e.track.source_id != entry.track.source_id)
            {
                *count += 1;
                list.push(entry);
            }
            self.cx.active().await?;
        }
        Ok(())
    }

    /// «Radar de novedades»: the first songs of the calendar's releases already out, rebuilt every
    /// Friday, when most records come out.
    pub(super) async fn radar(&self) -> Result<()> {
        let account = self.cx.p.id;
        if !providers::allowed(self.cx.s, account).await {
            return Ok(());
        }
        let row = self.row("radar").await?;
        let current = |r: &Row| day(r.updated_ms, &self.zone) >= friday(self.today);
        if !self.again.asks("radar") && row.as_ref().is_some_and(current) {
            return Ok(());
        }
        let (_, previous) = stored_list(self.cx, "radar").await?;
        let list = round_robin(&releases::radar(self.cx, &proposals(&previous)).await?);
        self.cx.active().await?;
        if list.len() >= RADAR_MINIMUM {
            let text = RADAR_DESCRIPTION.into();
            return self
                .ready("radar".into(), RADAR_NAME, text, list, RADAR_SHELF)
                .await;
        }
        // A quiet week keeps last week's; after a month its releases are not news.
        if row.is_some_and(|r| now_ms() - r.updated_ms > MONTH_MS) {
            drop_list(self.cx, "radar".into()).await?;
        }
        Ok(())
    }
}

/// The radar once the calendar has looked for the week's releases, unless the person hid it.
pub(super) async fn after_calendar(cx: &Context<'_>) -> Result<()> {
    let account = cx.p.id;
    let (hidden, state) =
        cx.s.store
            .facts
            .read(move |c| Ok((choices::hidden(c, account)?, stored_state(c, account)?)))?
            .await?;
    if hidden.contains("radar") {
        return Ok(());
    }
    let zone = zone(state.and_then(|st| st.value.zone).as_deref());
    let pass = Pass {
        cx,
        again: &Again::Due,
        today: day(now_ms(), &zone),
        zone,
    };
    pass.radar().await
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn a_radar_week_starts_on_friday() {
        let day = |d: &str| d.parse::<Date>().unwrap();
        for (today, start) in [
            ("2026-12-18", "2026-12-18"),
            ("2026-12-22", "2026-12-18"),
            ("2026-12-24", "2026-12-18"),
            ("2026-12-25", "2026-12-25"),
        ] {
            assert_eq!(friday(day(today)), day(start), "{today}");
        }
    }

    #[test]
    fn the_dice_repeat_with_their_seed_and_favour_the_heavier() {
        let list = || {
            (0..100)
                .map(|n| (n, if n < 50 { 9.0 } else { 1.0 }))
                .collect()
        };
        let first = Dice(7).draw(list(), 30);
        assert_eq!(first, Dice(7).draw(list(), 30));
        assert_ne!(first, Dice(8).draw(list(), 30));
        assert_eq!(first.iter().collect::<HashSet<_>>().len(), 30);
        assert!(first.iter().filter(|n| **n < 50).count() > 20, "{first:?}");
        assert_eq!(Dice(1).draw(list(), 500).len(), 100);
    }
}
