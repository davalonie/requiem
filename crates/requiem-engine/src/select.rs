//! Choosing and ordering proposals. Every rule and weight is here, with the reason it leaves
//! on each pick.
//!
//! 1. Copies of one recording become one proposal. A library copy stands for it only when it
//!    is that same recording; otherwise every allowed source counts the same.
//! 2. Blocks, exclusions, the song a radio starts from and a song skipped in this session drop
//!    a proposal. These are never relaxed.
//! 3. Context: a proposal stays only if its artist is a seed, the provider's similarity is
//!    strong, the account's own sessions pair it often with a seed, or two independent pieces
//!    of evidence agree (a provider proposal, the seed's country, shared sessions). Never
//!    relaxed.
//! 4. Score, 0–1 in each part: context affinity, the account's taste for the artist, the
//!    person's marks, a rediscovery bonus and a small seeded jitter for variety.
//! 5. Mix of known and new songs by profile; then repetition rules. When the preferred kind runs
//!    out the other one is used, then a recently played song, then one artist more often.

use crate::model::*;
use crate::recording::{self, Parsed};
use crate::taste::Taste;
use crate::text;
use requiem_core::rng::SplitMix64;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The explicit weights. Changing one changes documented behaviour.
#[derive(Debug, Clone, Copy)]
pub struct Weights {
    pub affinity: f64,
    pub taste: f64,
    pub marks: f64,
    pub rediscovery: f64,
    pub jitter: f64,
}

pub const WEIGHTS: Weights = Weights {
    affinity: 0.45,
    taste: 0.25,
    marks: 0.15,
    rediscovery: 0.10,
    jitter: 0.05,
};

/// A provider similarity at least this high (relative to the seed's best) is context on its own.
pub const STRONG_SIMILARITY: f64 = 0.5;
/// Sessions an artist must share with a seed to count as evidence, and to be context alone
/// (with [`STRONG_SHARED_SHARE`] of the seed's sessions).
pub const SHARED_SESSIONS: u32 = 2;
pub const STRONG_SHARED_SESSIONS: u32 = 3;
pub const STRONG_SHARED_SHARE: f64 = 0.2;
/// A known song played this recently waits, unless nothing else fits.
pub const RECENT_MS: i64 = 18 * 3_600_000;
/// A known song not heard for this long is a rediscovery.
pub const REDISCOVERY_DAYS: u32 = 60;
/// Skips closer than this to the previous skip are one gesture: only the first one counts.
pub const BURST_MS: i64 = 10_000;
/// Each counted skip of an artist in this session lowers its taste by this much (at most 3).
pub const SKIP_PENALTY: f64 = 0.15;
pub const MAX_SIZE: usize = 200;

impl Profile {
    /// The share of known songs aimed at before the session's adjustment.
    pub fn known_share(self) -> f64 {
        match self {
            Profile::Familiar => 0.8,
            Profile::Balanced => 0.5,
            Profile::Discovery => 0.2,
        }
    }
}

/// Balanced starts at half and half and follows this session: if new songs are skipped more
/// than known ones it leans to known, and the reverse, by a quarter of the difference in skip
/// rates, between 30 % and 70 %. It needs three outcomes of each kind. The other profiles hold.
pub fn known_share(profile: Profile, counted: &[&Outcome]) -> f64 {
    let base = profile.known_share();
    if profile != Profile::Balanced {
        return base;
    }
    let rate = |kind| {
        let of: Vec<_> = counted.iter().filter(|o| o.kind == Some(kind)).collect();
        (of.len() >= 3).then(|| of.iter().filter(|o| o.skipped).count() as f64 / of.len() as f64)
    };
    match (rate(Kind::Known), rate(Kind::New)) {
        (Some(known), Some(new)) => (base + 0.25 * (new - known)).clamp(0.3, 0.7),
        _ => base,
    }
}

/// The session's outcomes with skip bursts collapsed: a skip right after another skip is
/// navigation, not an opinion, and is left out.
pub fn counted(session: &[Outcome]) -> Vec<&Outcome> {
    let mut ordered: Vec<&Outcome> = session.iter().collect();
    ordered.sort_by_key(|o| o.at_ms);
    let mut kept = Vec::new();
    let mut previous: Option<&Outcome> = None;
    for o in ordered {
        let burst =
            o.skipped && previous.is_some_and(|p| p.skipped && o.at_ms - p.at_ms < BURST_MS);
        if !burst {
            kept.push(o);
        }
        previous = Some(o);
    }
    kept
}

/// Who an artist is for this request: names shared by two MBIDs are ambiguous by name alone.
struct Identities {
    homonyms: HashSet<String>,
}

impl Identities {
    fn new(req: &Request) -> Self {
        let mut seen: HashMap<String, String> = HashMap::new();
        let mut homonyms = HashSet::new();
        let artists = req
            .seeds
            .iter()
            .chain(req.related.iter().map(|r| &r.artist))
            .chain(req.blocks.artists.iter())
            .chain(req.candidates.iter().flat_map(|c| c.artists.iter()));
        for artist in artists {
            if let Some(mbid) = &artist.mbid {
                let name = text::normalized(&artist.name);
                match seen.get(&name) {
                    Some(other) if !other.eq_ignore_ascii_case(mbid) => {
                        homonyms.insert(name);
                    }
                    Some(_) => {}
                    None => {
                        seen.insert(name, mbid.clone());
                    }
                }
            }
        }
        Self { homonyms }
    }

    /// The entries of `roster` that are `artist` (its normalised name given): the same MBID,
    /// or the same name when one side has no MBID and the name names no two artists here.
    fn find(&self, roster: &Roster, artist: &Artist, name: &str) -> Vec<usize> {
        let mut found: Vec<usize> = artist
            .mbid
            .as_ref()
            .and_then(|m| roster.by_mbid.get(&m.to_ascii_lowercase()))
            .cloned()
            .unwrap_or_default();
        if !name.is_empty() && !self.homonyms.contains(name) {
            for &(i, has_mbid) in roster.by_name.get(name).into_iter().flatten() {
                if (artist.mbid.is_none() || !has_mbid) && !found.contains(&i) {
                    found.push(i);
                }
            }
        }
        found.sort_unstable();
        found
    }
}

/// A list of artists indexed once per request by MBID and by normalised name.
struct Roster {
    by_mbid: HashMap<String, Vec<usize>>,
    by_name: HashMap<String, Vec<(usize, bool)>>,
}

impl Roster {
    fn new<'a>(artists: impl IntoIterator<Item = &'a Artist>) -> Self {
        let mut roster = Roster {
            by_mbid: HashMap::new(),
            by_name: HashMap::new(),
        };
        for (i, a) in artists.into_iter().enumerate() {
            if let Some(m) = &a.mbid {
                roster
                    .by_mbid
                    .entry(m.to_ascii_lowercase())
                    .or_default()
                    .push(i);
            }
            roster
                .by_name
                .entry(text::normalized(&a.name))
                .or_default()
                .push((i, a.mbid.is_some()));
        }
        roster
    }
}

/// The artists a candidate credits: the source's list with MBIDs, plus any other credited name.
fn credited(c: &Candidate, parsed: &Parsed) -> Vec<Artist> {
    let mut artists = c.artists.clone();
    for name in &parsed.names {
        if !artists.iter().any(|a| text::normalized(&a.name) == *name) {
            artists.push(Artist::named(name));
        }
    }
    artists
}

#[derive(Debug, Default)]
struct Context {
    seed_artist: Option<String>,
    similar: Option<(String, f64)>,
    radio: Option<String>,
    country: Option<String>,
    shared: Option<(String, u32, f64)>,
}

impl Context {
    fn accepted(&self) -> bool {
        let strong = self.seed_artist.is_some()
            || self
                .similar
                .as_ref()
                .is_some_and(|(_, s)| *s >= STRONG_SIMILARITY)
            || self.shared.as_ref().is_some_and(|(_, n, share)| {
                *n >= STRONG_SHARED_SESSIONS && *share >= STRONG_SHARED_SHARE
            });
        let evidence = [
            self.similar.is_some() || self.radio.is_some(),
            self.country.is_some(),
            self.shared.is_some(),
        ];
        strong || evidence.iter().filter(|e| **e).count() >= 2
    }

    fn affinity(&self) -> f64 {
        if self.seed_artist.is_some() {
            return 1.0;
        }
        let similarity = match (&self.similar, &self.radio) {
            (Some((_, s)), _) => *s,
            (None, Some(_)) => 0.4,
            (None, None) => 0.0,
        };
        let shared = self
            .shared
            .as_ref()
            .map_or(0.0, |(_, _, share)| (share * 2.0).min(1.0));
        let country = if self.country.is_some() { 1.0 } else { 0.0 };
        (0.5 * similarity + 0.2 * country + 0.3 * shared).min(1.0)
    }

    fn reasons(&self) -> Vec<Reason> {
        let mut reasons = Vec::new();
        if let Some(artist) = &self.seed_artist {
            reasons.push(Reason::SeedArtist {
                artist: artist.clone(),
            });
        }
        if let Some((seed, score)) = &self.similar {
            reasons.push(Reason::SimilarTo {
                seed: seed.clone(),
                score: (score * 100.0).round() / 100.0,
            });
        } else if let Some(seed) = &self.radio {
            reasons.push(Reason::ProposedByRadio { seed: seed.clone() });
        }
        if let Some(country) = &self.country {
            reasons.push(Reason::SameCountry {
                country: country.clone(),
            });
        }
        if let Some((seed, sessions, _)) = &self.shared {
            reasons.push(Reason::ListenedWith {
                seed: seed.clone(),
                sessions: *sessions,
            });
        }
        reasons
    }
}

struct Option_ {
    track: TrackRef,
    kind: Kind,
    score: f64,
    artist: String,
    recent: bool,
    reasons: Vec<Reason>,
    seed_artist: bool,
}

pub fn select(req: &Request, taste: &Taste) -> Selection {
    let size = req.size.min(MAX_SIZE);
    let mut dropped = Dropped::default();
    let counted = counted(&req.session);
    let share = known_share(req.profile, &counted);
    let ids = Identities::new(req);
    let seeds = Roster::new(&req.seeds);
    let related = Roster::new(req.related.iter().map(|r| &r.artist));
    let blocked_artists = Roster::new(&req.blocks.artists);
    let allowed: HashSet<&str> = req.sources.iter().map(String::as_str).collect();
    let excluded: HashSet<&TrackRef> = req.exclude.iter().collect();
    let blocked: HashSet<&TrackRef> = req.blocks.tracks.iter().collect();

    // The seed song joins the candidates so that its copies can be recognised.
    let mut candidates: Vec<Candidate> = req.candidates.clone();
    let seed_index = req.seed_track.as_ref().map(|c| {
        candidates.push(c.clone());
        candidates.len() - 1
    });
    let parsed: Vec<Parsed> = candidates.iter().map(Parsed::new).collect();

    // Skips that count, and the artists they lower.
    let mut skipped_tracks: HashSet<&TrackRef> = HashSet::new();
    let mut skipped_artists: HashMap<String, u32> = HashMap::new();
    for o in counted.iter().filter(|o| o.skipped) {
        skipped_tracks.insert(&o.track);
        *skipped_artists.entry(text::primary(&o.credit)).or_default() += 1;
    }

    let shared: Vec<(Vec<(String, u32)>, u32)> =
        req.seeds.iter().map(|s| taste.listened_with(s)).collect();
    let mut rng = SplitMix64::new(req.seed);
    let mut options: Vec<Option_> = Vec::new();

    for members in recording::group(&candidates, &parsed) {
        let jitter = (rng.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        if seed_index.is_some_and(|s| members.contains(&s)) {
            // The seed song itself is not a candidate; each other copy of it is.
            dropped.seed_track += (members.len() - 1) as u32;
            continue;
        }
        let usable: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&i| allowed.contains(candidates[i].track.source.as_str()))
            .collect();
        dropped.source_not_allowed += (members.len() - usable.len()) as u32;
        let Some(&chosen) = usable
            .iter()
            .find(|&&i| candidates[i].track.local())
            .or(usable.first())
        else {
            continue;
        };
        dropped.same_recording += (usable.len() - 1) as u32;
        let tracks = || members.iter().map(|&i| &candidates[i].track);
        if tracks().any(|t| blocked.contains(t)) {
            dropped.blocked_track += 1;
            continue;
        }
        if tracks().any(|t| excluded.contains(t)) {
            dropped.excluded += 1;
            continue;
        }
        if tracks().any(|t| skipped_tracks.contains(t)) {
            dropped.skipped_in_session += 1;
            continue;
        }
        let candidate = &candidates[chosen];
        let artists = credited(candidate, &parsed[chosen]);
        let names: Vec<String> = artists.iter().map(|a| text::normalized(&a.name)).collect();
        if artists
            .iter()
            .zip(&names)
            .any(|(a, n)| !ids.find(&blocked_artists, a, n).is_empty())
        {
            dropped.blocked_artist += 1;
            continue;
        }

        let mut context = Context::default();
        for (artist, name) in artists.iter().zip(&names) {
            if let Some(&seed) = ids.find(&seeds, artist, name).first() {
                context
                    .seed_artist
                    .get_or_insert_with(|| req.seeds[seed].name.clone());
            }
            let matches = ids.find(&related, artist, name);
            for related in matches.iter().map(|&i| &req.related[i]) {
                let seed = &req.seeds[related.seed.min(req.seeds.len().saturating_sub(1))].name;
                match related.via {
                    Via::Similar => {
                        if context
                            .similar
                            .as_ref()
                            .is_none_or(|(_, s)| related.score > *s)
                        {
                            context.similar = Some((seed.clone(), related.score.clamp(0.0, 1.0)));
                        }
                    }
                    Via::Radio => {
                        context.radio.get_or_insert_with(|| seed.clone());
                    }
                }
            }
            let country = artist.country.clone().or_else(|| {
                matches
                    .iter()
                    .find_map(|&i| req.related[i].artist.country.clone())
            });
            if let Some(country) = country
                && req
                    .seeds
                    .iter()
                    .any(|s| s.country.as_deref() == Some(country.as_str()))
            {
                context.country.get_or_insert(country);
            }
            for (seed, (pairs, total)) in req.seeds.iter().zip(&shared) {
                if let Some((_, n)) = pairs.iter().find(|(k, _)| k == name)
                    && *n >= SHARED_SESSIONS
                {
                    let share = f64::from(*n) / f64::from((*total).max(1));
                    if context.shared.as_ref().is_none_or(|(_, m, _)| n > m) {
                        context.shared = Some((seed.name.clone(), *n, share));
                    }
                }
            }
        }
        if !context.accepted() {
            dropped.out_of_context += 1;
            continue;
        }

        let keys: Vec<_> = members
            .iter()
            .flat_map(|&i| parsed[i].keys.iter().cloned())
            .collect();
        let heard = taste.heard(&keys);
        let mark = taste.mark(&keys);
        let mut reasons = context.reasons();
        let artist_taste = artists
            .iter()
            .map(|a| taste.affinity(a))
            .fold(0.0, f64::max);
        if artist_taste > 0.0 {
            reasons.push(Reason::KnownArtist);
        }
        let primary = parsed[chosen].primary.clone();
        let penalty =
            SKIP_PENALTY * f64::from(skipped_artists.get(&primary).copied().unwrap_or(0).min(3));
        let (favorite, stars) = mark.unwrap_or((false, 0));
        let marks = if favorite {
            reasons.push(Reason::Favorite);
            1.0
        } else if stars > 0 {
            reasons.push(Reason::Rated { stars });
            (f64::from(stars) - 3.0) / 2.0
        } else {
            0.0
        };
        let (kind, recent, rediscovery) = match heard {
            Some(h) => {
                reasons.push(Reason::Known { plays: h.plays });
                let days = ((req.now_ms - h.last_ms).max(0) / 86_400_000) as u32;
                let old = days >= REDISCOVERY_DAYS;
                if old {
                    reasons.push(Reason::Rediscovery { days });
                }
                (
                    Kind::Known,
                    req.now_ms - h.last_ms < RECENT_MS,
                    if old { 1.0 } else { 0.0 },
                )
            }
            None if favorite => (Kind::Known, false, 0.0),
            None => {
                reasons.push(Reason::New);
                (Kind::New, false, 0.0)
            }
        };
        if candidate.track.local() && usable.iter().any(|&i| !candidates[i].track.local()) {
            reasons.push(Reason::LocalCopy);
        }
        let w = WEIGHTS;
        let score = w.affinity * context.affinity()
            + w.taste * (artist_taste - penalty)
            + w.marks * marks
            + w.rediscovery * rediscovery
            + w.jitter * jitter;
        options.push(Option_ {
            track: candidate.track.clone(),
            kind,
            score,
            artist: if primary.is_empty() {
                parsed[chosen].title.clone()
            } else {
                primary
            },
            recent,
            reasons,
            seed_artist: context.seed_artist.is_some(),
        });
    }

    options.sort_by(|a, b| b.score.total_cmp(&a.score));
    let eligible = options.len();
    let picks = arrange(options, size, share);
    dropped.not_needed = (eligible - picks.len()) as u32;
    Selection {
        picks,
        dropped,
        known_share: share,
    }
}

/// Fills the list in score order, keeping the known share, then relaxing in this order: the
/// mix, a recently played song, the per-artist limit. Consecutive songs by one artist are
/// avoided while another option fits.
fn arrange(mut options: Vec<Option_>, size: usize, share: f64) -> Vec<Pick> {
    let limit = (size.div_ceil(4)).max(2);
    let seed_limit = (size.div_ceil(3)).max(2);
    let mut per_artist: BTreeMap<String, usize> = BTreeMap::new();
    let mut picks: Vec<Pick> = Vec::new();
    let mut known = 0usize;
    let mut last: Option<String> = None;
    while picks.len() < size && !options.is_empty() {
        let want = if (known as f64) < (share * (picks.len() + 1) as f64).round() {
            Kind::Known
        } else {
            Kind::New
        };
        let fits = |o: &Option_, kind: Option<Kind>, recent: bool, cap: bool, spaced: bool| {
            let cap_of = if o.seed_artist { seed_limit } else { limit };
            kind.is_none_or(|k| o.kind == k)
                && (recent || !o.recent)
                && (cap || per_artist.get(&o.artist).copied().unwrap_or(0) < cap_of)
                && (!spaced || last.as_deref() != Some(o.artist.as_str()))
        };
        // (kind, recent allowed, artist limit lifted, relaxations to record)
        let steps: [(Option<Kind>, bool, bool, &[Relaxation]); 4] = [
            (Some(want), false, false, &[]),
            (None, false, false, &[Relaxation::Mix]),
            (
                None,
                true,
                false,
                &[Relaxation::Mix, Relaxation::RecentlyPlayed],
            ),
            (
                None,
                true,
                true,
                &[
                    Relaxation::Mix,
                    Relaxation::RecentlyPlayed,
                    Relaxation::ArtistLimit,
                ],
            ),
        ];
        let found = steps.iter().find_map(|(kind, recent, cap, relaxed)| {
            options
                .iter()
                .position(|o| fits(o, *kind, *recent, *cap, true))
                .or_else(|| {
                    options
                        .iter()
                        .position(|o| fits(o, *kind, *recent, *cap, false))
                })
                .map(|i| (i, *relaxed))
        });
        let Some((index, relaxed)) = found else { break };
        let chosen = options.remove(index);
        let mut reasons = chosen.reasons;
        let cap_of = if chosen.seed_artist {
            seed_limit
        } else {
            limit
        };
        for rule in relaxed {
            let applies = match rule {
                Relaxation::Mix => chosen.kind != want,
                Relaxation::RecentlyPlayed => chosen.recent,
                Relaxation::ArtistLimit => {
                    per_artist.get(&chosen.artist).copied().unwrap_or(0) >= cap_of
                }
            };
            if applies {
                reasons.push(Reason::Relaxed { rule: *rule });
            }
        }
        *per_artist.entry(chosen.artist.clone()).or_default() += 1;
        if chosen.kind == Kind::Known {
            known += 1;
        }
        last = Some(chosen.artist.clone());
        picks.push(Pick {
            track: chosen.track,
            kind: chosen.kind,
            score: (chosen.score * 1000.0).round() / 1000.0,
            reasons,
        });
    }
    picks
}
