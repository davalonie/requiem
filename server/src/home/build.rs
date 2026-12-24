//! Building the generated lists of one account (0.X `homelab/generated_playlists.py`, without
//! Aurral). Every proposal becomes something the player can stream: the account's library first,
//! then a YouTube Music result the administrator allows to stream. Nothing is downloaded or
//! written to Navidrome.
use super::profile::{PATIENCE, Profile};
use super::*;
use requiem_engine::{
    Artist, Candidate, Related as EngineRelated, Request, TrackRef, Via,
    matching::{Credits, Recording, rank},
    text::{credits, normalized},
};
use requiem_providers::{Answer, Capability, Mbid, Query, RadioMode, RecordingInfo};

pub(super) const PER_ARTIST: usize = 3;
/// Songs looked for in the library at once.
const LIBRARY_AT_ONCE: usize = 4;
/// Recordings asked of LB Radio per seed, and how many proposals a weekly list weighs.
const RADIO_PER_SEED: usize = 50;
const WEEKLY_PROPOSALS: usize = 100;
/// A list needs this many songs to be worth a card.
pub(super) const LOCAL_MINIMUM: usize = 5;
const REPEAT_DAYS: i64 = 30;
const REDISCOVER_DAYS: i64 = 60;
const DAY_MS: i64 = 24 * 3600 * 1000;

/// Songs per generated list; `MUSIC_GENERATED_PLAYLIST_SIZE`, from 10 to 50 (30).
pub(super) fn size() -> usize {
    crate::env::text("MUSIC_GENERATED_PLAYLIST_SIZE")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(30, |n| n.clamp(10, 50))
}

/// One entry of a list as it is stored.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub(super) track: catalog::Track,
    pub(super) cover: Option<String>,
    /// The artist and title of the proposal it answers, so the next update reuses it.
    pub(super) wanted: Option<(String, String)>,
}

/// What one building pass may use: the person, their credential for the library and the account.
pub(super) struct Context<'a> {
    pub(super) s: &'a App,
    pub(super) p: &'a session::Principal,
    pub(super) grant: &'a Credential,
    pub(super) found: Found,
    /// What this person does not want suggested.
    pub(super) blocks: Blocks,
    /// How soon the helper attends it: behind what somebody waits for, unless this is that.
    pub(super) priority: crate::helper::Priority,
}

/// What a pass learns on its way.
#[derive(Default)]
pub(super) struct Found {
    /// Why something is missing.
    trouble: Mutex<BTreeSet<Why>>,
    /// Library songs looked for, and whether this person can read them.
    readable: Mutex<HashMap<String, bool>>,
}
impl<'a> Context<'a> {
    pub(super) async fn open(
        s: &'a App,
        p: &'a session::Principal,
        grant: &'a Credential,
    ) -> Result<Self> {
        Ok(Self {
            s,
            p,
            grant,
            found: Found::default(),
            blocks: Blocks::of(s, p.id).await?,
            priority: crate::helper::Priority::Prefetch,
        })
    }
}
impl Context<'_> {
    pub(super) async fn active(&self) -> Result<()> {
        crate::library::still_valid(self.s, self.p).await
    }

    /// Library songs for a query, as Navidrome lists them to this person.
    pub(super) async fn library(&self, query: &str, count: usize) -> Result<Vec<Value>> {
        let count = count.to_string();
        let answer = crate::library::subsonic(
            self.s,
            self.grant,
            "search3",
            &[
                ("query", query),
                ("songCount", &count),
                ("artistCount", "0"),
                ("albumCount", "0"),
            ],
        )
        .await?;
        Ok(answer["searchResult3"]["song"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// A provider did not answer.
    pub(super) fn note(&self, why: Why) {
        self.found.trouble.lock().unwrap().insert(why);
    }

    pub(super) fn trouble(&self) -> BTreeSet<Why> {
        self.found.trouble.lock().unwrap().clone()
    }

    async fn readable(&self, id: &str) -> Option<bool> {
        let pairs = [("id", id)];
        match crate::library::subsonic_answer(self.s, self.grant, "getSong", &pairs).await {
            Ok(Ok(answer)) => Some(answer["song"].is_object()),
            // Deleted, or in a library this person no longer has.
            Ok(Err(Some(50 | 70))) => Some(false),
            _ => None,
        }
    }

    /// Asks the library which of these songs this person can still read, for [`Self::playable`]. A
    /// library that does not answer takes nothing away.
    pub(super) async fn check(&self, tracks: impl Iterator<Item = &catalog::Track>) {
        let wanted: Vec<String> = {
            let known = self.found.readable.lock().unwrap();
            let ids: BTreeSet<&String> = tracks
                .filter(|t| t.source == catalog::Source::Navidrome)
                .map(|t| &t.source_id)
                .filter(|id| !known.contains_key(*id))
                .collect();
            ids.into_iter().cloned().collect()
        };
        for some in wanted.chunks(LIBRARY_AT_ONCE) {
            let answers = futures_util::future::join_all(some.iter().map(|id| self.readable(id)));
            for (id, answer) in some.iter().zip(answers.await) {
                let Some(answer) = answer else {
                    return;
                };
                self.found
                    .readable
                    .lock()
                    .unwrap()
                    .insert(id.clone(), answer);
            }
        }
    }

    /// YouTube Music through the helper; `None` when it failed.
    pub(super) async fn external(&self, op: &str, args: Value) -> Option<Vec<Value>> {
        if self.s.config.sources.youtube.is_empty() {
            return Some(Vec::new());
        }
        let Some(answer) = self.helper(op, args).await else {
            self.note(Why::Failed);
            return None;
        };
        Some(answer.as_array().cloned().unwrap_or_default())
    }

    /// [`Self::external`], with nothing for an answer that did not come.
    pub(super) async fn asked(&self, op: &str, args: Value) -> Vec<Value> {
        self.external(op, args).await.unwrap_or_default()
    }

    /// One helper operation.
    pub(super) async fn helper(&self, op: &str, args: Value) -> Option<Value> {
        self.s
            .helper
            .call(
                self.p.id,
                self.priority,
                op,
                args,
                Duration::from_secs(30),
                None,
            )
            .await
            .ok()
    }

    /// The favourites of the person's library; none when it does not answer.
    pub(super) async fn starred(&self) -> Vec<Value> {
        crate::library::subsonic(self.s, self.grant, "getStarred2", &[])
            .await
            .ok()
            .and_then(|a| a["starred2"]["song"].as_array().cloned())
            .unwrap_or_default()
    }

    /// Whether a song may still play: one of the library, unless [`Self::check`] found it out of
    /// reach; one outside it, only while its source is allowed. Never one the person blocked.
    pub(super) fn playable(&self, track: &catalog::Track) -> bool {
        if !self.blocks.allows(track) {
            return false;
        }
        if track.source == catalog::Source::Navidrome {
            let readable = self.found.readable.lock().unwrap();
            return readable.get(&track.source_id) != Some(&false);
        }
        self.s
            .library
            .catalogue
            .allowed(track.source.as_str(), &track.source_id, "stream")
            .is_ok()
    }

    pub(super) fn streamable(&self, video: &str) -> bool {
        self.s
            .library
            .catalogue
            .allowed("youtube", video, "stream")
            .is_ok()
    }
}

pub(super) fn library_track(song: &Value) -> Option<catalog::Track> {
    let track = crate::library::imports::song_track(song);
    (!track.source_id.is_empty()).then_some(track)
}

pub(super) fn youtube_track(found: &Value) -> Option<catalog::Track> {
    let video = found["videoId"].as_str()?;
    serde_json::from_value(json!({
        "source": "youtube",
        "source_id": video,
        "title": found["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Unknown"),
        "artist": found["channel"].as_str().or(found["artist"].as_str())
            .filter(|t| !t.is_empty()).unwrap_or("Unknown"),
        "album": found["album"].as_str().unwrap_or(""),
        "duration": found["duration"].as_f64().filter(|d| *d > 0.0),
    }))
    .ok()
}

/// A library favourite as the engine reads it.
pub(super) fn mark(song: &Value) -> requiem_engine::Mark {
    let text = |k: &str| song[k].as_str().unwrap_or("").to_owned();
    requiem_engine::Mark {
        title: text("title"),
        credit: text("artist"),
        recording: None,
        favorite: true,
        rating: song["userRating"].as_u64().unwrap_or(0).min(5) as u8,
    }
}

/// A provider's recording as something to locate.
pub(super) fn proposal(d: &RecordingInfo) -> Recording {
    Recording {
        source: "musicbrainz".into(),
        source_id: d.mbid.as_str().to_owned(),
        title: d.title.clone(),
        artist: d.credit.clone(),
        album: d.release.clone().unwrap_or_default(),
        duration: d.length_ms.map(|ms| ms as f64 / 1000.0),
        isrc: None,
        recording_mbid: Some(d.mbid.as_str().to_owned()),
    }
}

/// A song as the engine weighs it.
pub(super) fn candidate(t: &catalog::Track) -> Candidate {
    Candidate {
        track: TrackRef::new(t.source.as_str(), &t.source_id),
        title: t.title.clone(),
        credit: t.artist.clone(),
        artists: Vec::new(),
        recording: t.recording_mbid.clone(),
        isrc: t.isrc.clone(),
        duration_ms: t.duration.map(|s| (s * 1000.0) as u64),
    }
}

/// The same for a provider's recording.
fn proposed(d: &RecordingInfo) -> Candidate {
    Candidate {
        track: TrackRef::new("musicbrainz", d.mbid.as_str()),
        title: d.title.clone(),
        credit: d.credit.clone(),
        artists: d
            .artists
            .iter()
            .map(|a| Artist {
                name: a.name.clone(),
                mbid: Some(a.mbid.as_str().to_owned()),
                country: None,
            })
            .collect(),
        recording: Some(d.mbid.as_str().to_owned()),
        isrc: None,
        duration_ms: d.length_ms,
    }
}

/// 0.X `_reusable`: the songs already located, by the artist and title each was found for, or its
/// own.
pub(super) fn proposals(list: &[Entry]) -> HashMap<(String, String), &Entry> {
    list.iter()
        .map(|e| {
            let (artist, title) = match &e.wanted {
                Some((artist, title)) => (artist, title),
                None => (&e.track.artist, &e.track.title),
            };
            ((normalized(artist), normalized(title)), e)
        })
        .collect()
}

pub(super) fn recording(t: &catalog::Track) -> Recording {
    Recording {
        source: t.source.as_str().to_owned(),
        source_id: t.source_id.clone(),
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        duration: t.duration,
        isrc: t.isrc.clone(),
        recording_mbid: t.recording_mbid.clone(),
    }
}

/// 0.X `_acceptable`: the recommended recording, or nothing; never a looser guess. A candidate
/// whose credit only adds guests to the same title and version is the same proposal, unless
/// several such candidates differ in length.
pub(super) fn acceptable(
    wanted: &Recording,
    candidates: &[catalog::Track],
) -> Option<catalog::Track> {
    let list: Vec<Recording> = candidates.iter().map(recording).collect();
    let ranked = rank(wanted, &list);
    let pick = |r: &Recording| {
        candidates
            .iter()
            .find(|t| t.source.as_str() == r.source && t.source_id == r.source_id)
            .cloned()
    };
    for entry in &ranked.candidates {
        if entry.reasons.iter().all(|r| r == "duration unverified") {
            return pick(&entry.recording);
        }
    }
    let partial: Vec<_> = ranked
        .candidates
        .iter()
        .filter(|e| {
            e.title_exact
                && e.credits == Credits::Subset
                && e.reasons.iter().all(|r| {
                    r == "duration unverified" || r == "title or artist is not exact enough"
                })
        })
        .collect();
    let first = partial.first()?;
    let length = first.recording.duration.unwrap_or(0.0);
    if partial[1..]
        .iter()
        .any(|e| (e.recording.duration.unwrap_or(0.0) - length).abs() > 3.0)
    {
        return None;
    }
    pick(&first.recording)
}

/// Where a proposal plays from, and how: `local`, `external`, `no_source` or `provider_error`.
pub(super) async fn resolve(
    cx: &Context<'_>,
    wanted: &Recording,
) -> Result<(Option<Entry>, &'static str)> {
    resolve_among(cx, std::slice::from_ref(wanted), &[]).await
}

/// [`resolve`] for a song whose credit may be read in several ways (`wanted`, the likeliest
/// first), trying `known` songs (the release's own page) before searching.
pub(super) async fn resolve_among(
    cx: &Context<'_>,
    readings: &[Recording],
    known: &[catalog::Track],
) -> Result<(Option<Entry>, &'static str)> {
    let Some(wanted) = readings.first() else {
        return Ok((None, "no_source"));
    };
    let acceptable =
        |candidates: &[catalog::Track]| readings.iter().find_map(|w| acceptable(w, candidates));
    let local: Vec<catalog::Track> = cx
        .library(&wanted.title, 20)
        .await
        .unwrap_or_default()
        .iter()
        .filter_map(library_track)
        .collect();
    let key = Some((wanted.artist.clone(), wanted.title.clone()));
    if let Some(track) = acceptable(&local) {
        return Ok((
            Some(Entry {
                track,
                cover: None,
                wanted: key,
            }),
            "local",
        ));
    }
    if let Some(track) = acceptable(known) {
        return Ok((
            Some(Entry {
                track,
                cover: None,
                wanted: key,
            }),
            "external",
        ));
    }
    cx.active().await?;
    let Some(found) = cx
        .external(
            "search",
            json!({"query": format!("{} {}", wanted.artist, wanted.title), "limit": 5,
                   "source": "youtube_music"}),
        )
        .await
    else {
        return Ok((None, "provider_error"));
    };
    let mut covers = HashMap::new();
    let external: Vec<catalog::Track> = found
        .iter()
        .filter(|f| f["videoId"].as_str().is_some_and(|v| cx.streamable(v)))
        .filter_map(|f| {
            let track = youtube_track(f)?;
            covers.insert(
                track.source_id.clone(),
                f["thumbnail"].as_str().map(str::to_owned),
            );
            Some(track)
        })
        .collect();
    Ok(match acceptable(&external) {
        Some(track) => {
            let cover = covers.remove(&track.source_id).flatten();
            (
                Some(Entry {
                    track,
                    cover,
                    wanted: key,
                }),
                "external",
            )
        }
        None => (None, "no_source"),
    })
}

/// The weekly list's counts, so a short list is explained instead of guessed at.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct Report {
    pub(super) proposed: usize,
    pub(super) eligible: usize,
    pub(super) reused: usize,
    pub(super) local: usize,
    pub(super) external: usize,
    pub(super) no_source: usize,
    pub(super) provider_error: usize,
    pub(super) duplicate: usize,
    pub(super) over_limit: usize,
    pub(super) listed: usize,
}

/// What the weekly pass decided.
pub(super) enum Weekly {
    Built {
        entries: Vec<Entry>,
        report: Report,
        failed: bool,
    },
    /// Nothing to list; why, in the person's words, and whether a provider failed.
    Nothing {
        message: &'static str,
        report: Report,
        failed: bool,
    },
}

/// The weekly discovery list: LB Radio around the identified seeds, chosen by the engine with the
/// Discovery profile (mostly songs this account has not heard), then located. `other_songs` leaves
/// out the ones already listed, when enough remain.
pub(super) async fn weekly(
    cx: &Context<'_>,
    profile: &Profile,
    previous: &[Entry],
    week: u64,
    other_songs: bool,
) -> Result<Weekly> {
    let seeds: Vec<(&str, Mbid, Option<String>)> = profile
        .seeds
        .iter()
        .filter(|s| s.status == "identified")
        .filter_map(|s| {
            let mbid = Mbid::parse(s.mbid.as_deref()?)?;
            Some((s.name.as_str(), mbid, s.country.clone()))
        })
        .collect();
    let account = cx.p.id;
    let mut radio = Vec::new();
    let mut failed = false;
    for (_, mbid, _) in &seeds {
        let found = providers::ask(
            cx.s,
            account,
            Capability::RadioRecordings,
            Query::Radio {
                artist: mbid.clone(),
                mode: RadioMode::Medium,
            },
            PATIENCE,
        )
        .await;
        match found {
            Lookup::Found(Answer::Radio(list)) => radio.extend(
                list.into_iter()
                    .take(RADIO_PER_SEED)
                    .map(|r| (mbid.clone(), r)),
            ),
            Lookup::Found(_) | Lookup::Empty => {}
            Lookup::Unavailable(why) => {
                cx.note(why);
                failed = true;
            }
        }
        cx.active().await?;
    }
    // The recordings' titles, credits and lengths, fifty at a time.
    let mut ids: Vec<Mbid> = Vec::new();
    for (_, r) in &radio {
        if !ids.contains(&r.recording) {
            ids.push(r.recording.clone());
        }
    }
    let mut details = Vec::new();
    for chunk in ids.chunks(50) {
        match providers::ask(
            cx.s,
            account,
            Capability::RecordingDetails,
            Query::Recordings(chunk.to_vec()),
            PATIENCE,
        )
        .await
        {
            Lookup::Found(Answer::Recordings(list)) => details.extend(list),
            Lookup::Found(_) | Lookup::Empty => {}
            Lookup::Unavailable(why) => {
                cx.note(why);
                failed = true;
            }
        }
    }
    details.retain(|d| cx.blocks.allows_song(&proposed(d)));
    let known = proposals(previous);
    if other_songs {
        let listed =
            |d: &RecordingInfo| known.contains_key(&(normalized(&d.credit), normalized(&d.title)));
        if details.iter().filter(|d| !listed(d)).count() >= size() {
            details.retain(|d| !listed(d));
        }
    }
    let mut report = Report {
        proposed: details.len(),
        ..Report::default()
    };
    if details.is_empty() {
        let message = if failed {
            "No se pudo consultar la lista semanal. Se conserva la ultima version."
        } else {
            "No hay propuestas para tus artistas esta semana. Prueba a regenerarla mas tarde."
        };
        return Ok(Weekly::Nothing {
            message,
            report,
            failed,
        });
    }
    // The engine picks: context and taste decide, the Discovery mix keeps it mostly new.
    let request = Request {
        seeds: seeds
            .iter()
            .map(|(name, mbid, country)| Artist {
                name: (*name).to_owned(),
                mbid: Some(mbid.as_str().to_owned()),
                country: country.clone(),
            })
            .collect(),
        seed_track: None,
        related: profile
            .artists
            .iter()
            .flat_map(|a| {
                a.seeds.iter().filter_map(|seed| {
                    let index = seeds.iter().position(|(_, m, _)| m.as_str() == seed.mbid)?;
                    Some(EngineRelated {
                        artist: Artist {
                            name: a.name.clone(),
                            mbid: Some(a.mbid.clone()),
                            country: a.country.clone(),
                        },
                        seed: index,
                        via: Via::Similar,
                        score: a.score,
                    })
                })
            })
            .chain(radio.iter().filter_map(|(seed, r)| {
                let index = seeds.iter().position(|(_, m, _)| m == seed)?;
                Some(EngineRelated {
                    artist: Artist {
                        name: r.artist_name.clone(),
                        mbid: Some(r.artist.as_str().to_owned()),
                        country: None,
                    },
                    seed: index,
                    via: Via::Radio,
                    score: 0.0,
                })
            }))
            .collect(),
        candidates: details.iter().map(proposed).collect(),
        profile: requiem_engine::Profile::Discovery,
        size: WEEKLY_PROPOSALS.min(requiem_engine::MAX_SIZE),
        exclude: Vec::new(),
        sources: vec!["musicbrainz".into()],
        blocks: requiem_engine::Blocks::default(),
        session: Vec::new(),
        now_ms: now_ms(),
        seed: week ^ account as u64,
    };
    let taste = {
        let now = now_ms();
        let marks: Vec<_> = cx.starred().await.iter().map(mark).collect();
        cx.s.store
            .facts
            .read(move |c| Ok(crate::recommend::taste(c, account, now, &marks)?))?
            .await?
    };
    let selection = requiem_engine::select(&request, &taste);
    report.eligible = selection.picks.len();
    let by_id: HashMap<&str, _> = details.iter().map(|d| (d.mbid.as_str(), d)).collect();
    let mut entries: Vec<Entry> = Vec::new();
    for pick in &selection.picks {
        if entries.len() >= size() {
            report.over_limit += 1;
            continue;
        }
        let Some(d) = by_id.get(pick.track.id.as_str()) else {
            continue;
        };
        let wanted = proposal(d);
        let key = (normalized(&wanted.artist), normalized(&wanted.title));
        let (entry, outcome) = match known.get(&key) {
            Some(entry) => (Some((*entry).clone()), "reused"),
            None => resolve(cx, &wanted).await?,
        };
        if let Some(entry) = &entry
            && entries
                .iter()
                .any(|e| e.track.source_id == entry.track.source_id)
        {
            report.duplicate += 1;
            continue;
        }
        match outcome {
            "reused" => report.reused += 1,
            "local" => report.local += 1,
            "external" => report.external += 1,
            "no_source" => report.no_source += 1,
            _ => report.provider_error += 1,
        }
        if let Some(entry) = entry {
            entries.push(entry);
        }
    }
    cx.active().await?;
    report.listed = entries.len();
    if entries.is_empty() {
        return Ok(Weekly::Nothing {
            message: "No hay una fuente disponible para las canciones propuestas esta semana.",
            failed: report.provider_error > 0,
            report,
        });
    }
    failed |= report.provider_error > 0;
    Ok(Weekly::Built {
        entries,
        report,
        failed,
    })
}

pub(super) fn same_credit(name: &str, artist: &str) -> bool {
    credits("x", artist).1.contains(&normalized(name))
}

/// How many recordings MusicBrainz must know to judge a name: fewer say little of the artist, and
/// its answer holds a hundred.
const JUDGED: std::ops::RangeInclusive<usize> = 20..=100;

/// Whether songs found by an artist's name are a homonym's: MusicBrainz lists the artist's
/// recordings and none is there. Measured on 22-12-2026: Denom (32 recordings) and Gata Cattana (34)
/// share 3 and 9 of ten titles; the Hungarian Charlie shares none with the Spanish one (41).
async fn homonym(cx: &Context<'_>, mbid: &str, titles: &[&str]) -> bool {
    let Some(mbid) = Mbid::parse(mbid) else {
        return false;
    };
    let ask = Query::Artist(mbid);
    let known = providers::ask(cx.s, cx.p.id, Capability::ArtistRecordings, ask, PATIENCE);
    let Lookup::Found(Answer::RecordingTitles { titles: all, total }) = known.await else {
        return false;
    };
    let key = |t: &str| credits(t, "x").0;
    let all: BTreeSet<_> = all.iter().map(|t| key(t)).collect();
    JUDGED.contains(&(total as usize)) && !titles.iter().any(|t| all.contains(&key(t)))
}

/// 0.X `_artist_songs`: up to three songs credited to `name`, from the library, then YouTube.
pub(super) async fn artist_songs(
    cx: &Context<'_>,
    name: &str,
    mbid: &str,
    cache: &mut HashMap<String, Vec<Entry>>,
) -> Result<Vec<Entry>> {
    let key = normalized(name);
    if let Some(found) = cache.get(&key) {
        return Ok(found.clone());
    }
    let mut found: Vec<Entry> = Vec::new();
    for song in cx.library(name, 20).await.unwrap_or_default() {
        if found.len() >= PER_ARTIST {
            break;
        }
        if same_credit(name, song["artist"].as_str().unwrap_or(""))
            && let Some(track) = library_track(&song)
            && cx.blocks.allows(&track)
        {
            found.push(Entry {
                track,
                cover: None,
                wanted: None,
            });
        }
    }
    if found.len() < PER_ARTIST {
        cx.active().await?;
        let results = cx
            .external(
                "search",
                json!({"query": name, "limit": 8, "source": "youtube_music"}),
            )
            .await
            .unwrap_or_default();
        let titles: Vec<&str> = results
            .iter()
            .filter(|r| same_credit(name, r["channel"].as_str().unwrap_or("")))
            .filter_map(|r| r["title"].as_str())
            .collect();
        let strangers = !titles.is_empty() && homonym(cx, mbid, &titles).await;
        for r in results.iter().filter(|_| !strangers) {
            if found.len() >= PER_ARTIST {
                break;
            }
            let Some(video) = r["videoId"].as_str() else {
                continue;
            };
            if !cx.streamable(video) || !same_credit(name, r["channel"].as_str().unwrap_or("")) {
                continue;
            }
            let Some(track) = youtube_track(r).filter(|t| cx.blocks.allows(t)) else {
                continue;
            };
            if found
                .iter()
                .all(|e| normalized(&e.track.title) != normalized(&track.title))
            {
                found.push(Entry {
                    track,
                    cover: r["thumbnail"].as_str().map(str::to_owned),
                    wanted: None,
                });
            }
        }
    }
    cache.insert(key, found.clone());
    Ok(found)
}

/// 0.X `_listed`: «A», «A y B», «A, B y C».
pub(super) fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} y {last}", rest.join(", ")),
    }
}

/// A similar-artists mix: songs of the artists related to one seed, in turns, so one artist
/// never plays three times in a row.
pub(super) fn round_robin(per_artist: &[Vec<Entry>]) -> Vec<Entry> {
    let mut items: Vec<Entry> = Vec::new();
    for position in 0..PER_ARTIST {
        for songs in per_artist {
            if let Some(song) = songs.get(position)
                && items.len() < size()
                && items
                    .iter()
                    .all(|i| i.track.source_id != song.track.source_id)
            {
                items.push(song.clone());
            }
        }
    }
    items
}

/// The artists row: related artists found on YouTube Music with that exact name.
pub(super) async fn artist_row(cx: &Context<'_>, profile: &Profile, known: &[Value]) -> Vec<Value> {
    let mut row = Vec::new();
    for artist in profile.artists.iter().take(12) {
        let key = normalized(&artist.name);
        let cached = known
            .iter()
            .find(|a| a["name"].as_str().is_some_and(|n| normalized(n) == key));
        let entry = match cached {
            Some(entry) => Some(entry.clone()),
            None => cx
                .external("search_artists", json!({"query": artist.name, "limit": 3}))
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|f| {
                    f["name"].as_str().is_some_and(|n| normalized(n) == key)
                        && f["channelId"].as_str().is_some_and(|c| !c.is_empty())
                })
                .map(|f| {
                    json!({"name": artist.name, "channelId": f["channelId"],
                           "thumbnail": f["thumbnail"]})
                }),
        };
        if let Some(mut entry) = entry {
            entry["similarTo"] = json!(artist.source_artist);
            row.push(entry);
        }
    }
    row
}

/// Songs this account played, as the history reports them, with their play counts, most played
/// first.
pub(super) fn played(
    c: &rusqlite::Connection,
    account: i64,
    since: Option<i64>,
    before: Option<i64>,
    minimum: i64,
    limit: usize,
) -> rusqlite::Result<Vec<(catalog::Track, i64)>> {
    let mut q = c.prepare(
        "SELECT r.source,r.source_id,r.title,r.artist_credit,r.album,r.duration_ms,r.recording_mbid,
         r.artist_mbids,r.isrc,count(*) AS plays,max(l.played_at_ms) AS last
         FROM listens l JOIN track_reports r ON r.id=coalesce(l.resolved_report_id,l.report_id)
         WHERE l.account_id=?1 AND (?2 IS NULL OR l.played_at_ms>=?2)
         GROUP BY r.source,r.source_id HAVING plays>=?4 AND (?3 IS NULL OR last<?3)
         ORDER BY plays DESC,last DESC LIMIT ?5",
    )?;
    let rows = q
        .query_map(
            params![account, since, before, minimum, limit as i64],
            |r| {
                let mbids: String = r.get(7)?;
                let track = json!({
                    "source": r.get::<_, String>(0)?,
                    "source_id": r.get::<_, String>(1)?,
                    "title": r.get::<_, String>(2)?,
                    "artist": r.get::<_, String>(3)?,
                    "album": r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    "duration": r.get::<_, Option<i64>>(5)?.map(|ms| ms as f64 / 1000.0),
                    "recording_mbid": r.get::<_, Option<String>>(6)?,
                    "artist_mbids": serde_json::from_str::<Value>(&mbids).unwrap_or(json!([])),
                    "isrc": r.get::<_, Option<String>>(8)?,
                });
                Ok((track, r.get(9)?))
            },
        )?
        .collect::<rusqlite::Result<Vec<(Value, i64)>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(v, plays)| Some((serde_json::from_value(v).ok()?, plays)))
        .collect())
}

/// The two lists made from the account's own history, without any provider: «En bucle» (most
/// played in the last 30 days) and «Vuelve a escuchar» (often played, not for 60 days). A song
/// outside the library plays only while its source is still allowed.
pub(super) async fn local(cx: &Context<'_>) -> Result<[Vec<Entry>; 2]> {
    let account = cx.p.id;
    let now = now_ms();
    let (repeat, rediscover) =
        cx.s.store
            .facts
            .read(move |c| {
                Ok((
                    played(c, account, Some(now - REPEAT_DAYS * DAY_MS), None, 3, 200)?,
                    played(
                        c,
                        account,
                        None,
                        Some(now - REDISCOVER_DAYS * DAY_MS),
                        3,
                        200,
                    )?,
                ))
            })?
            .await?;
    let first = |tracks: &'_ [(catalog::Track, i64)]| tracks.len().min(2 * size());
    let likely = repeat[..first(&repeat)]
        .iter()
        .chain(&rediscover[..first(&rediscover)]);
    cx.check(likely.map(|(track, _)| track)).await;
    let keep = |tracks: Vec<(catalog::Track, i64)>| -> Vec<Entry> {
        tracks
            .into_iter()
            .map(|(track, _)| track)
            .filter(|t| cx.playable(t))
            .take(size())
            .map(|track| Entry {
                track,
                cover: None,
                wanted: None,
            })
            .collect()
    };
    let lists = [keep(repeat), keep(rediscover)];
    Ok(lists.map(|l| {
        if l.len() >= LOCAL_MINIMUM {
            l
        } else {
            Vec::new()
        }
    }))
}
