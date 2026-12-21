//! One account's private listening, summarised for ranking: which recordings and artists it
//! knows, how recently, what it marked, and which artists it plays together. Built per request
//! from the account's own history; nothing leaves the server.

use crate::model::Artist;
use crate::recording::Key;
use crate::text;
use std::collections::{BTreeSet, HashMap};

/// Listening older than this counts half as much.
pub const HALF_LIFE_DAYS: f64 = 90.0;
/// A gap longer than this between two listens starts a new listening session.
pub const SESSION_GAP_MS: i64 = 30 * 60 * 1000;
const DAY_MS: f64 = 86_400_000.0;
/// Distinct artists kept per session: a whole-day shuffle says little about pairs.
const SESSION_ARTISTS: usize = 50;

/// One counted listen, as reported.
#[derive(Debug, Clone)]
pub struct Listen {
    pub title: String,
    pub credit: String,
    pub artist_mbids: Vec<String>,
    pub recording: Option<String>,
    pub played_at_ms: i64,
}

/// One distinct report of what was played, for [`Taste::from_plays`].
#[derive(Debug, Clone)]
pub struct Reported {
    pub title: String,
    pub credit: String,
    pub artist_mbids: Vec<String>,
    pub recording: Option<String>,
}

/// A favourite or a rating the person gave.
#[derive(Debug, Clone)]
pub struct Mark {
    pub title: String,
    pub credit: String,
    pub recording: Option<String>,
    pub favorite: bool,
    pub rating: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Heard {
    pub plays: u32,
    pub last_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ArtistTaste {
    pub name: String,
    pub plays: u32,
    /// Plays weighted by age (half-life [`HALF_LIFE_DAYS`]).
    pub weight: f64,
    pub last_ms: i64,
    pub mbids: BTreeSet<String>,
    sessions: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Taste {
    recordings: HashMap<Key, Heard>,
    artists: HashMap<String, ArtistTaste>,
    marks: HashMap<Key, (bool, u8)>,
    best_weight: f64,
    pub listens: usize,
}

impl Taste {
    /// `listens` in any order; `now_ms` dates the decay. Repeated reports are parsed once.
    pub fn build(listens: impl IntoIterator<Item = Listen>, marks: &[Mark], now_ms: i64) -> Self {
        let mut reports: Vec<Reported> = Vec::new();
        let mut index: HashMap<(String, String, Vec<String>, Option<String>), usize> =
            HashMap::new();
        let mut plays = Vec::new();
        for l in listens {
            let key = (l.title, l.credit, l.artist_mbids, l.recording);
            let n = *index.entry(key.clone()).or_insert_with(|| {
                reports.push(Reported {
                    title: key.0,
                    credit: key.1,
                    artist_mbids: key.2,
                    recording: key.3,
                });
                reports.len() - 1
            });
            plays.push((n, l.played_at_ms));
        }
        Self::from_plays(&reports, &plays, marks, now_ms)
    }

    /// The server's form: each distinct report once, and every play as (report, time).
    pub fn from_plays(
        reports: &[Reported],
        plays: &[(usize, i64)],
        marks: &[Mark],
        now_ms: i64,
    ) -> Self {
        let mut taste = Taste {
            listens: plays.len(),
            ..Taste::default()
        };
        // Per report: plays, last play and age-weighted plays.
        let mut per_report = vec![(0u32, i64::MIN, 0.0f64); reports.len()];
        for &(report, at) in plays {
            let age_days = ((now_ms - at).max(0) as f64) / DAY_MS;
            let entry = &mut per_report[report];
            entry.0 += 1;
            entry.1 = entry.1.max(at);
            entry.2 += 0.5f64.powf(age_days / HALF_LIFE_DAYS);
        }
        let mut names_of: Vec<Vec<String>> = Vec::with_capacity(reports.len());
        for (report, &(count, last, weight)) in reports.iter().zip(&per_report) {
            let (title, names) = text::credits(&report.title, &report.credit);
            let names: Vec<String> = names.into_iter().collect();
            if count > 0 {
                let text_key = Key::text(&names, &title, &text::version(&report.title));
                for key in [
                    Some(text_key),
                    report.recording.as_deref().map(Key::recording),
                ]
                .into_iter()
                .flatten()
                {
                    let heard = taste.recordings.entry(key).or_default();
                    heard.plays += count;
                    heard.last_ms = heard.last_ms.max(last);
                }
                // An MBID names the artist only when the credit has one artist (0.X `local_context`).
                let alone = names.len() == 1;
                for name in &names {
                    let artist = taste.artists.entry(name.clone()).or_default();
                    if artist.name.is_empty() {
                        // The spelling as reported when the credit is this artist alone.
                        artist.name = if alone {
                            report.credit.trim().to_owned()
                        } else {
                            name.clone()
                        };
                    }
                    artist.plays += count;
                    artist.weight += weight;
                    artist.last_ms = artist.last_ms.max(last);
                    if alone {
                        artist.mbids.extend(report.artist_mbids.iter().cloned());
                    }
                }
            }
            names_of.push(names);
        }
        taste.best_weight = taste.artists.values().map(|a| a.weight).fold(0.0, f64::max);

        // Listening sessions, and which artists each one had (at most SESSION_ARTISTS).
        let mut ordered: Vec<(i64, usize)> = plays.iter().map(|&(r, at)| (at, r)).collect();
        ordered.sort_unstable();
        let mut session = 0u32;
        let mut members = 0usize;
        let mut previous: Option<i64> = None;
        for (at, report) in ordered {
            if previous.is_some_and(|p| at - p > SESSION_GAP_MS) {
                session += 1;
                members = 0;
            }
            previous = Some(at);
            for name in &names_of[report] {
                if let Some(artist) = taste.artists.get_mut(name)
                    && artist.sessions.last() != Some(&session)
                    && members < SESSION_ARTISTS
                {
                    artist.sessions.push(session);
                    members += 1;
                }
            }
        }
        for mark in marks {
            let (title, names) = text::credits(&mark.title, &mark.credit);
            let key = Key::text(&names, &title, &text::version(&mark.title));
            for key in [Some(key), mark.recording.as_deref().map(Key::recording)]
                .into_iter()
                .flatten()
            {
                taste.marks.insert(key, (mark.favorite, mark.rating));
            }
        }
        taste
    }

    /// How this account heard a recording, by any of its keys.
    pub fn heard(&self, keys: &[Key]) -> Option<Heard> {
        keys.iter()
            .filter_map(|k| self.recordings.get(k))
            .copied()
            .reduce(|a, b| Heard {
                plays: a.plays.max(b.plays),
                last_ms: a.last_ms.max(b.last_ms),
            })
    }

    pub fn mark(&self, keys: &[Key]) -> Option<(bool, u8)> {
        keys.iter().find_map(|k| self.marks.get(k).copied())
    }

    /// The account's own taste for an artist, if it is the same artist: a listened name with
    /// other MBIDs is a homonym.
    pub fn artist(&self, artist: &Artist) -> Option<&ArtistTaste> {
        let found = self.artists.get(&text::normalized(&artist.name))?;
        match &artist.mbid {
            Some(mbid) if !found.mbids.is_empty() && !found.mbids.contains(mbid) => None,
            _ => Some(found),
        }
    }

    /// 0–1: this artist's weighted plays against the account's most played artist.
    pub fn affinity(&self, artist: &Artist) -> f64 {
        match self.artist(artist) {
            Some(a) if self.best_weight > 0.0 => a.weight / self.best_weight,
            _ => 0.0,
        }
    }

    /// Artists heard in the same listening sessions as `seed`, at least twice, with the number
    /// of shared sessions and the seed's sessions.
    pub fn listened_with(&self, seed: &Artist) -> (Vec<(String, u32)>, u32) {
        let Some(seed_taste) = self.artist(seed) else {
            return (Vec::new(), 0);
        };
        let sessions: BTreeSet<u32> = seed_taste.sessions.iter().copied().collect();
        let seed_key = text::normalized(&seed.name);
        let mut shared: Vec<(String, u32)> = self
            .artists
            .iter()
            .filter(|(key, _)| **key != seed_key)
            .filter_map(|(key, artist)| {
                let count = artist
                    .sessions
                    .iter()
                    .filter(|s| sessions.contains(s))
                    .count() as u32;
                (count >= 2).then(|| (key.clone(), count))
            })
            .collect();
        shared.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        (shared, sessions.len() as u32)
    }

    pub fn artist_name(&self, key: &str) -> Option<&str> {
        self.artists.get(key).map(|a| a.name.as_str())
    }
}
