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
use requiem_providers::{Answer, Capability, Mbid, Query};

const SEEDS: usize = 5;
const SIMILAR: usize = 10;
const MONTH_MS: i64 = 30 * 24 * 3600 * 1000;
/// The calendar follows more artists over a longer time (0.X `artist_seeds`).
const FOLLOWED: usize = 20;
const QUARTER_MS: i64 = 90 * 24 * 3600 * 1000;
/// Artists with one name told apart by their recordings: one request each, kept a month. 0.X gave
/// up at three; Nach has five.
const HOMONYMS: usize = 8;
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Profile {
    /// ready, no_similar_results, insufficient_profile or unavailable, as 0.X.
    pub(crate) state: String,
    pub(crate) seeds: Vec<Seed>,
    pub(crate) artists: Vec<Related>,
    pub(crate) partial: bool,
}

/// One seed and what this account heard by it.
pub(super) struct Heard {
    pub(super) name: String,
    titles: Vec<String>,
    ids: Vec<String>,
}

/// 0.X `seed_names`: the artists of one ranking entry, split only when the split reads the
/// credit the same way.
fn seed_names(name: &str) -> Vec<String> {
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

/// 0.X `identify`, with the providers of #86 in place of its own MusicBrainz client.
pub(super) async fn identify(s: &App, account: i64, heard: &Heard) -> Seed {
    let seed = |status: &str, reason: &str, mbid: Option<String>| Seed {
        name: heard.name.clone(),
        mbid,
        status: status.into(),
        reason: reason.into(),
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
        Lookup::Unavailable => return seed("unavailable", "metadata_unavailable", None),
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
            Lookup::Unavailable => return seed("unavailable", "metadata_unavailable", None),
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
        .read(move |c| Ok(heard(c, account, since, FOLLOWED)?))?
        .await?)
}

/// 0.X `recommendations`: the seeds and the artists related to the identified ones.
pub(super) async fn build(s: &App, account: i64) -> Result<Profile> {
    let since = now_ms() - MONTH_MS;
    let heard = s
        .store
        .facts
        .read(move |c| Ok(heard(c, account, since, SEEDS)?))?
        .await?;
    let mut seeds = Vec::new();
    for h in &heard {
        seeds.push(identify(s, account, h).await);
    }
    let seed_keys: BTreeSet<String> = seeds.iter().map(|s| normalized(&s.name)).collect();
    let mut artists: Vec<Related> = Vec::new();
    let mut failures = false;
    for seed in seeds.iter().filter(|s| s.status == "identified") {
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
            Lookup::Unavailable => {
                failures = true;
                continue;
            }
        };
        let best = list.iter().map(|a| a.score).fold(0.0, f64::max);
        for candidate in list.into_iter().take(SIMILAR) {
            let name = candidate.name.trim();
            if name.is_empty() || name.chars().count() > 300 {
                continue;
            }
            let key = normalized(name);
            if key.is_empty() || seed_keys.contains(&key) {
                continue;
            }
            let score = if best > 0.0 {
                candidate.score / best
            } else {
                0.0
            };
            let entry = match artists.iter_mut().position(|a| normalized(&a.name) == key) {
                Some(i) => &mut artists[i],
                None => {
                    artists.push(Related {
                        name: name.to_owned(),
                        mbid: candidate.mbid.as_str().to_owned(),
                        source_artist: String::new(),
                        seeds: Vec::new(),
                        score,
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
    })
}

#[cfg(test)]
mod unit {
    use super::seed_names;

    #[test]
    fn a_shared_credit_names_each_artist_and_a_band_stays_whole() {
        assert_eq!(seed_names("Faro Sur, Ola Lenta"), ["Faro Sur", "Ola Lenta"]);
        assert_eq!(seed_names("Faro Sur feat. Mar"), ["Faro Sur", "Mar"]);
        assert_eq!(seed_names("Ojos & Manos"), ["Ojos & Manos"]);
    }
}
