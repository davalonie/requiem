//! One account's discovery profile (0.X `homelab/discovery_profile.py`, without Aurral): the
//! artists it listened to most this month, who each of them is in MusicBrainz, and the artists
//! ListenBrainz relates to them.
//!
//! - **Seeds** are the month's five most listened artists; a credit «A, B» or «A feat. B» gives
//!   each artist.
//! - **Identity.** A seed is identified by the MusicBrainz id its own songs carry (credited to it
//!   alone), or by a MusicBrainz artist with that exact name whose recordings include a title
//!   this account heard. A name alone never identifies: homonyms stay `ambiguous`.
//! - **Similar artists** come from ListenBrainz's labs dataset, at most ten per identified seed.
//!   Only catalogue names and MBIDs leave the server ([`crate::providers`]).
use super::*;
use requiem_engine::text::{credits, normalized};
use requiem_providers::{Answer, ArtistDetails, Capability, Mbid, Query};

const SEEDS: usize = 5;
const SIMILAR: usize = 10;
const MONTH_MS: i64 = 30 * 24 * 3600 * 1000;
/// The calendar follows more artists over a longer time (0.X `artist_seeds`).
const FOLLOWED: usize = 20;
const QUARTER_MS: i64 = 90 * 24 * 3600 * 1000;
/// Artists with one name told apart by their recordings: one request each, kept a month. 0.X gave
/// up at three; Nach has five.
const HOMONYMS: usize = 8;
/// Unanswered lookups in a row after which a provider is left alone.
const STRIKES: usize = 2;
/// Titles heard by an artist kept as evidence of who it is.
const EVIDENCE: usize = 50;
/// How long a lookup may wait for a provider's quota.
pub(super) const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct Seed {
    pub(crate) name: String,
    pub(crate) mbid: Option<String>,
    /// identified, ambiguous, unresolved or unavailable, as 0.X.
    pub(crate) status: String,
    pub(crate) reason: String,
    /// ISO 3166 code, once [`build`] reads it.
    #[serde(default)]
    pub(crate) country: Option<String>,
    /// Why a provider did not say who it is.
    #[serde(skip)]
    pub(crate) trouble: Option<Why>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SeedRef {
    pub(crate) name: String,
    pub(crate) mbid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Related {
    pub(crate) name: String,
    pub(crate) mbid: String,
    /// The seeds' names, as 0.X showed them.
    pub(crate) source_artist: String,
    pub(crate) seeds: Vec<SeedRef>,
    /// The best similarity to one of its seeds, relative to that seed's best match (0–1).
    pub(crate) score: f64,
    #[serde(default)]
    pub(crate) country: Option<String>,
}

/// MusicBrainz's page of artists. After [`STRIKES`] unanswered lookups in a row the rest do not
/// wait: only what is stored answers.
pub(super) struct Pages<'a> {
    s: &'a App,
    account: i64,
    strikes: usize,
    /// Why some pages did not come.
    pub(super) trouble: BTreeSet<Why>,
}
impl<'a> Pages<'a> {
    pub(super) fn new(s: &'a App, account: i64) -> Self {
        Self {
            s,
            account,
            strikes: 0,
            trouble: BTreeSet::new(),
        }
    }

    pub(super) async fn read(&mut self, mbid: Mbid) -> Option<ArtistDetails> {
        let wait = if self.strikes < STRIKES {
            PATIENCE
        } else {
            Duration::ZERO
        };
        let (s, account) = (self.s, self.account);
        let page = Query::Artist(mbid);
        match providers::ask(s, account, Capability::ArtistDetails, page, wait).await {
            Lookup::Found(Answer::ArtistDetails(details)) => {
                self.strikes = 0;
                Some(details)
            }
            Lookup::Found(_) | Lookup::Empty => None,
            Lookup::Unavailable(why) => {
                self.strikes += 1;
                self.trouble.insert(why);
                None
            }
        }
    }
}

/// The genres MusicBrainz gives an artist, or its tags without them.
pub(super) fn tags(artist: &ArtistDetails) -> &[String] {
    if artist.genres.is_empty() {
        &artist.tags
    } else {
        &artist.genres
    }
}

/// Whether an artist listened to with a seed belongs beside it. Few people listen to a small
/// artist, and the mainstream they also hear scores like its own scene: Christina Aguilera 0.36 and
/// Gata Cattana 0.28 for Natos y Waor (22-12-2026). Below the engine's threshold it must share the
/// seed's country or a genre. An unknown country excludes nobody.
fn fits(score: f64, seed: Option<&ArtistDetails>, artist: Option<&ArtistDetails>) -> bool {
    let (Some(seed), Some(artist)) = (seed, artist) else {
        return true;
    };
    score >= requiem_engine::STRONG_SIMILARITY
        || seed.country.is_none()
        || artist.country.is_none()
        || seed.country == artist.country
        || tags(artist)
            .iter()
            .any(|g| tags(seed).iter().any(|s| normalized(s) == normalized(g)))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Profile {
    /// ready, no_similar_results, insufficient_profile or unavailable, as 0.X.
    pub(crate) state: String,
    pub(crate) seeds: Vec<Seed>,
    pub(crate) artists: Vec<Related>,
    pub(crate) partial: bool,
    /// Why something is missing, when a provider did not answer.
    #[serde(default)]
    pub(crate) trouble: BTreeSet<Why>,
}

/// One seed and what this account heard by it.
pub(crate) struct Heard {
    pub(crate) name: String,
    titles: Vec<String>,
    ids: Vec<String>,
}
impl Heard {
    pub(crate) fn new(name: String, titles: Vec<String>, ids: Vec<String>) -> Self {
        Self { name, titles, ids }
    }
}

/// 0.X `seed_names`: the artists of one ranking entry, split only when the split reads the
/// credit the same way.
pub(super) fn seed_names(name: &str) -> Vec<String> {
    static FEAT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+").unwrap()
    });
    let mut pieces = FEAT.split(name);
    let main = pieces.next().unwrap_or("");
    let mut parts: Vec<&str> = main.split(',').map(str::trim).collect();
    for guest in pieces {
        parts.extend(guest.split([',', ';']).map(str::trim));
    }
    let mut unique: Vec<(String, String)> = Vec::new();
    for part in parts {
        let key = normalized(part);
        if !key.is_empty() && !unique.iter().any(|(k, _)| *k == key) {
            unique.push((key, part.to_owned()));
        }
    }
    let keys: BTreeSet<String> = unique.iter().map(|(k, _)| k.clone()).collect();
    if keys != credits("x", name).1 {
        return vec![name.to_owned()];
    }
    unique.into_iter().map(|(_, part)| part).collect()
}

/// The `limit` most listened artists since `since`, with the titles heard by each and the MBIDs
/// its own songs carry. Read in one pass over the account's recent listens.
fn heard(
    c: &rusqlite::Connection,
    account: i64,
    since: i64,
    limit: usize,
) -> rusqlite::Result<Vec<Heard>> {
    let mut q = c.prepare(
        "SELECT r.title,r.artist_credit,r.artist_mbids,l.listened_ms FROM listens l
         JOIN track_reports r ON r.id=coalesce(l.resolved_report_id,l.report_id)
         WHERE l.account_id=? AND l.played_at_ms>=? ORDER BY l.played_at_ms DESC LIMIT 5000",
    )?;
    let rows: Vec<(String, String, Vec<String>, i64)> = q
        .query_map(params![account, since], |r| {
            let mbids: String = r.get(2)?;
            Ok((
                r.get(0)?,
                r.get(1)?,
                serde_json::from_str(&mbids).unwrap_or_default(),
                r.get(3)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // The ranking: listened time by the first performer, as the summaries rank artists.
    let mut time: HashMap<String, (String, i64)> = HashMap::new();
    for (_, credit, _, ms) in &rows {
        let key = requiem_engine::text::primary(credit);
        if key.is_empty() {
            continue;
        }
        // Shown as the credit spelled it: the first performer, as written.
        let shown = seed_names(credit)
            .into_iter()
            .find(|n| normalized(n) == key)
            .unwrap_or_else(|| key.clone());
        let entry = time.entry(key).or_insert_with(|| (shown, 0));
        entry.1 += ms;
    }
    let mut ranking: Vec<(String, i64)> = time.into_values().collect();
    ranking.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut wanted: Vec<String> = Vec::new();
    for (name, _) in ranking.into_iter().take(limit) {
        for name in seed_names(&name) {
            if !wanted.iter().any(|w| normalized(w) == normalized(&name)) {
                wanted.push(name);
            }
        }
    }
    Ok(wanted
        .into_iter()
        .map(|name| {
            let key = normalized(&name);
            let mut titles = BTreeSet::new();
            let mut ids = BTreeSet::new();
            for (title, credit, mbids, _) in &rows {
                let alone = normalized(credit) == key;
                if !alone && !credits("x", credit).1.contains(&key) {
                    continue;
                }
                titles.insert(title.clone());
                if alone {
                    ids.extend(
                        mbids
                            .iter()
                            .filter_map(|m| Mbid::parse(m))
                            .map(|m| m.as_str().to_owned()),
                    );
                }
            }
            Heard {
                name,
                titles: titles.into_iter().take(EVIDENCE).collect(),
                ids: ids.into_iter().collect(),
            }
        })
        .collect())
}

/// Completes the listened artists with the ones chosen in the welcome, up to `limit`: as the person
/// listens, what they hear takes their place.
fn with_chosen(
    c: &rusqlite::Connection,
    account: i64,
    mut heard: Vec<Heard>,
    limit: usize,
) -> rusqlite::Result<Vec<Heard>> {
    let chosen = choices::welcome(c, account)?.unwrap_or_default().artists;
    for artist in chosen {
        let key = normalized(&artist.name);
        if let Some(h) = heard.iter_mut().find(|h| normalized(&h.name) == key) {
            h.titles.extend(artist.titles);
        } else if heard.len() < limit {
            heard.push(Heard {
                name: artist.name,
                titles: artist.titles,
                ids: Vec::new(),
            });
        }
    }
    Ok(heard)
}

/// The artists the account's suggestions start from: the listened ones, then the chosen ones,
/// without the blocked ones.
fn wanted(
    c: &rusqlite::Connection,
    account: i64,
    since: i64,
    limit: usize,
    blocks: &Blocks,
) -> rusqlite::Result<Vec<Heard>> {
    let mut heard = heard(c, account, since, limit + blocks.artists())?;
    heard.retain(|h| !blocks.artist(&h.name));
    heard.truncate(limit);
    let mut all = with_chosen(c, account, heard, limit)?;
    all.retain(|h| !blocks.artist(&h.name));
    Ok(all)
}

/// 0.X `identify`, with the providers of #86 in place of its own MusicBrainz client.
pub(crate) async fn identify(s: &App, account: i64, heard: &Heard) -> Seed {
    let seed = |status: &str, reason: &str, mbid: Option<String>| Seed {
        name: heard.name.clone(),
        mbid,
        status: status.into(),
        reason: reason.into(),
        country: None,
        trouble: None,
    };
    let unanswered = |why| Seed {
        trouble: Some(why),
        ..seed("unavailable", "metadata_unavailable", None)
    };
    match heard.ids.as_slice() {
        [one] => return seed("identified", "recording_metadata", Some(one.clone())),
        [_, _, ..] => return seed("ambiguous", "conflicting_ids", None),
        [] => {}
    }
    let key = normalized(&heard.name);
    let found = providers::ask(
        s,
        account,
        Capability::ArtistIdentity,
        Query::ArtistName(heard.name.clone()),
        PATIENCE,
    )
    .await;
    let candidates: Vec<Mbid> = match found {
        Lookup::Found(Answer::Artists(list)) => list
            .into_iter()
            .filter(|a| normalized(&a.name) == key)
            .map(|a| a.mbid)
            .collect(),
        Lookup::Found(_) | Lookup::Empty => Vec::new(),
        Lookup::Unavailable(why) => return unanswered(why),
    };
    if candidates.is_empty() {
        return seed("unresolved", "not_found", None);
    }
    if candidates.len() > HOMONYMS {
        return seed("ambiguous", "multiple_artists", None);
    }
    let titles: BTreeSet<String> = heard.titles.iter().map(|t| normalized(t)).collect();
    let mut supported = Vec::new();
    for mbid in &candidates {
        let recordings = providers::ask(
            s,
            account,
            Capability::ArtistRecordings,
            Query::Artist(mbid.clone()),
            PATIENCE,
        )
        .await;
        match recordings {
            Lookup::Found(Answer::RecordingTitles { titles: theirs, .. }) => {
                if theirs.iter().any(|t| titles.contains(&normalized(t))) {
                    supported.push(mbid.as_str().to_owned());
                }
            }
            Lookup::Found(_) | Lookup::Empty => {}
            Lookup::Unavailable(why) => return unanswered(why),
        }
    }
    match supported.as_slice() {
        [one] => seed("identified", "name_and_recording", Some(one.clone())),
        _ if candidates.len() > 1 => seed("ambiguous", "multiple_artists", None),
        _ => seed("unresolved", "missing_recording_evidence", None),
    }
}

/// 0.X `artist_seeds`: the artists the release calendar follows, most listened first.
pub(super) async fn followed(s: &App, account: i64) -> Result<Vec<Heard>> {
    let since = now_ms() - QUARTER_MS;
    Ok(s.store
        .facts
        .read(move |c| {
            let blocks = Blocks::read(c, account)?;
            Ok(wanted(c, account, since, FOLLOWED, &blocks)?)
        })?
        .await?)
}

/// 0.X `recommendations`: the seeds and the artists related to the identified ones.
pub(super) async fn build(s: &App, account: i64) -> Result<Profile> {
    let since = now_ms() - MONTH_MS;
    let (heard, blocks) = s
        .store
        .facts
        .read(move |c| {
            let blocks = Blocks::read(c, account)?;
            Ok((wanted(c, account, since, SEEDS, &blocks)?, blocks))
        })?
        .await?;
    let mut seeds = Vec::new();
    for h in &heard {
        seeds.push(identify(s, account, h).await);
    }
    let seed_keys: BTreeSet<String> = seeds.iter().map(|s| normalized(&s.name)).collect();
    let mut artists: Vec<Related> = Vec::new();
    let mut failures = false;
    let mut trouble: BTreeSet<Why> = seeds.iter().filter_map(|s| s.trouble).collect();
    let mut pages = Pages::new(s, account);
    for seed in seeds.iter_mut().filter(|s| s.status == "identified") {
        let Some(mbid) = seed.mbid.as_deref().and_then(Mbid::parse) else {
            continue;
        };
        let similar = providers::ask(
            s,
            account,
            Capability::SimilarArtists,
            Query::Artist(mbid.clone()),
            PATIENCE,
        )
        .await;
        let list = match similar {
            Lookup::Found(Answer::Similar(list)) => list,
            Lookup::Found(_) | Lookup::Empty => continue,
            Lookup::Unavailable(why) => {
                failures = true;
                trouble.insert(why);
                continue;
            }
        };
        let best = list.iter().map(|a| a.score).fold(0.0, f64::max);
        let page = pages.read(mbid.clone()).await;
        seed.country = page.as_ref().and_then(|p| p.country.clone());
        for candidate in list.into_iter().take(SIMILAR) {
            let name = candidate.name.trim();
            if name.is_empty() || name.chars().count() > 300 {
                continue;
            }
            let key = normalized(name);
            if key.is_empty() || seed_keys.contains(&key) || blocks.artist(name) {
                continue;
            }
            let score = if best > 0.0 {
                candidate.score / best
            } else {
                0.0
            };
            // Only a weak match needs its page.
            let theirs = if score < requiem_engine::STRONG_SIMILARITY {
                pages.read(candidate.mbid.clone()).await
            } else {
                None
            };
            if !fits(score, page.as_ref(), theirs.as_ref()) {
                continue;
            }
            let country = theirs.and_then(|p| p.country);
            let entry = match artists.iter_mut().position(|a| normalized(&a.name) == key) {
                Some(i) => &mut artists[i],
                None => {
                    artists.push(Related {
                        name: name.to_owned(),
                        mbid: candidate.mbid.as_str().to_owned(),
                        source_artist: String::new(),
                        seeds: Vec::new(),
                        score,
                        country,
                    });
                    artists.last_mut().unwrap()
                }
            };
            entry.score = entry.score.max(score);
            entry.seeds.push(SeedRef {
                name: seed.name.clone(),
                mbid: mbid.as_str().to_owned(),
            });
            entry.source_artist = entry
                .seeds
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    let identified = seeds.iter().any(|s| s.status == "identified");
    let state = if !artists.is_empty() {
        "ready"
    } else if failures || seeds.iter().any(|s| s.status == "unavailable") {
        "unavailable"
    } else if identified {
        "no_similar_results"
    } else {
        "insufficient_profile"
    };
    Ok(Profile {
        state: state.into(),
        seeds,
        artists,
        partial: failures,
        trouble,
    })
}

#[cfg(test)]
mod unit {
    use super::{fits, seed_names};
    use requiem_providers::{ArtistDetails, Mbid};

    #[test]
    fn a_weak_match_shares_the_country_or_a_genre_with_its_seed() {
        let page = |country: Option<&str>, genres: &[&str]| ArtistDetails {
            mbid: Mbid::parse("11111111-1111-4111-8111-111111111111").unwrap(),
            name: "x".into(),
            country: country.map(str::to_owned),
            area: None,
            disambiguation: None,
            genres: genres.iter().map(|g| (*g).to_owned()).collect(),
            tags: Vec::new(),
            wikidata: None,
        };
        let seed = page(Some("ES"), &["hip hop"]);
        let fits = |score, other: &ArtistDetails| fits(score, Some(&seed), Some(other));
        assert!(!fits(0.36, &page(Some("US"), &["pop"])));
        assert!(fits(0.28, &page(Some("ES"), &[])), "same country");
        assert!(fits(0.34, &page(Some("PR"), &["Hip Hop"])), "same genre");
        assert!(fits(0.34, &page(None, &[])), "unknown country");
        assert!(fits(0.5, &page(Some("US"), &["pop"])), "a strong match");
    }

    #[test]
    fn a_shared_credit_names_each_artist_and_a_band_stays_whole() {
        assert_eq!(seed_names("Faro Sur, Ola Lenta"), ["Faro Sur", "Ola Lenta"]);
        assert_eq!(seed_names("Faro Sur feat. Mar"), ["Faro Sur", "Mar"]);
        assert_eq!(seed_names("Ojos & Manos"), ["Ojos & Manos"]);
    }
}
