//! Conservative recording matching for imports (#85), as 0.X's `homelab/matcher.py`: a source
//! position and the provider's candidates get the same scores, reasons and choice. An ambiguous
//! version is never chosen on its own; the person decides. One rule is new: the ISRC asked for
//! decides between candidates (#93).

use crate::text::{credits, credits_known, normalized, primary, version};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

/// What a source or a provider says about a recording.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recording {
    pub source: String,
    pub source_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds.
    pub duration: Option<f64>,
    pub isrc: Option<String>,
    pub recording_mbid: Option<String>,
}

/// How a candidate's credits relate to the wanted ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credits {
    Equal,
    Subset,
    Different,
}
impl Credits {
    pub fn as_str(self) -> &'static str {
        match self {
            Credits::Equal => "equal",
            Credits::Subset => "subset",
            Credits::Different => "different",
        }
    }
}

/// One candidate, judged against the wanted recording (0.X `score`).
#[derive(Debug, Clone, PartialEq)]
pub struct Scored {
    pub recording: Recording,
    /// 0–100, one decimal, as Python's `round(value, 1)`.
    pub score: f64,
    /// Why it cannot be accepted on its own; empty when it can.
    pub reasons: Vec<String>,
    pub title_exact: bool,
    pub credits: Credits,
    pub close_duration: bool,
    pub artist_spacing: bool,
    pub artist_conjunction: bool,
    pub title_garbled: bool,
    /// Set on the one candidate chosen by the collaboration rule.
    pub evidence: Option<&'static str>,
}

/// Candidates best first, and the one chosen, if any (0.X `rank`).
#[derive(Debug, Clone, PartialEq)]
pub struct Ranked {
    pub candidates: Vec<Scored>,
    /// Index into `candidates`.
    pub selected: Option<usize>,
    /// `multiple_compatible_sources` when nothing was chosen and several could have been.
    pub choice_reason: Option<&'static str>,
}

/// Python's `difflib.SequenceMatcher(None, a, b).ratio()`, character for character, including
/// its automatic junk heuristic for sequences of 200 or more.
pub fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    if b.len() >= 200 {
        let limit = b.len() / 100 + 1;
        b2j.retain(|_, positions| positions.len() <= limit);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next: HashMap<usize, usize> = HashMap::new();
            if let Some(positions) = b2j.get(c) {
                for &j in positions {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j
                        .checked_sub(1)
                        .and_then(|p| j2len.get(&p))
                        .copied()
                        .unwrap_or(0)
                        + 1;
                    next.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = next;
        }
        // No element is junk (isjunk is None), so a match extends over popular elements too.
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && a[besti + bestsize] == b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    };
    let mut matches = 0usize;
    let mut queue = vec![(0, a.len(), 0, b.len())];
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            matches += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    2.0 * matches as f64 / total as f64
}

/// An ISRC without the hyphens, spaces and case some exports write.
pub fn isrc_key(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Python's `round(value, 1)`: correctly rounded, ties to even.
fn round1(value: f64) -> f64 {
    format!("{value:.1}").parse().unwrap_or(value)
}

static FEAT_FIRST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+").unwrap());
static JOINED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+(?:y|and|&)\s+").unwrap());

/// Spacing variants in collaborator names, corroborated: same main artist and a one-to-one
/// mapping of whole credits that differ only in spaces (never joining two artists).
fn spacing_only(
    wanted: &Recording,
    candidate: &Recording,
    left: &BTreeSet<String>,
    right: &BTreeSet<String>,
) -> bool {
    let main = primary(&wanted.artist);
    if left == right || main.is_empty() || main != primary(&candidate.artist) {
        return false;
    }
    let squeeze = |set: &BTreeSet<String>| -> HashMap<String, String> {
        set.iter()
            .map(|n| (n.replace(' ', ""), n.clone()))
            .collect()
    };
    let (a, b) = (squeeze(left), squeeze(right));
    if a.len() != left.len() || b.len() != right.len() {
        return false;
    }
    let keys_a: BTreeSet<&String> = a.keys().collect();
    let keys_b: BTreeSet<&String> = b.keys().collect();
    if keys_a != keys_b {
        return false;
    }
    a.iter()
        .filter(|(key, name)| b.get(*key) != Some(*name))
        .all(|(key, _)| key.chars().count() >= 6)
}

/// A joint credit («Ana y Bea») against its parts listed one by one, anchored by another
/// unchanged collaborator, with no extras or collisions (0.X `_conjoined_credits`).
fn conjoined(
    wanted: &Recording,
    candidate: &Recording,
    left: &BTreeSet<String>,
    right: &BTreeSet<String>,
) -> bool {
    fn expands(artist: &str, original: &BTreeSet<String>, other: &BTreeSet<String>) -> bool {
        let main = FEAT_FIRST.splitn(artist, 2).next().unwrap_or("");
        for raw in main.split(',') {
            let whole = normalized(raw);
            if !original.contains(&whole) || other.contains(&whole) {
                continue; // a complete matching band name always wins
            }
            let pieces: Vec<String> = JOINED.split(raw).map(normalized).collect();
            let parts: BTreeSet<String> = pieces.iter().cloned().collect();
            let mut remainder = original.clone();
            remainder.remove(&whole);
            let union: BTreeSet<String> = parts.union(&remainder).cloned().collect();
            if parts.len() > 1
                && parts.len() == pieces.len()
                && !parts.contains("")
                && !remainder.is_empty()
                && parts.is_disjoint(&remainder)
                && parts.is_subset(other)
                && &union == other
            {
                return true;
            }
        }
        false
    }
    left != right
        && (expands(&wanted.artist, left, right) || expands(&candidate.artist, right, left))
}

/// The same title with accented characters destroyed by a wrong encoding at the source
/// («Inversión» published as «Inversi—n»): same length, at most two positions differ, each a
/// non-ASCII character replaced by a non-letter or another non-ASCII one, six agreeing at least.
fn garbled(wanted: &str, candidate: &str) -> bool {
    let a: Vec<char> = wanted.to_lowercase().trim().chars().collect();
    let b: Vec<char> = candidate.to_lowercase().trim().chars().collect();
    if a == b || a.len() != b.len() {
        return false;
    }
    let differing: Vec<(char, char)> = a
        .iter()
        .zip(&b)
        .filter(|(x, y)| x != y)
        .map(|(x, y)| (*x, *y))
        .collect();
    differing.len() <= 2
        && a.len() - differing.len() >= 6
        && differing
            .iter()
            .all(|(x, y)| (*x as u32) > 127 && ((*y as u32) > 127 || !y.is_alphanumeric()))
}

fn joined(set: &BTreeSet<String>) -> String {
    set.iter().cloned().collect::<Vec<_>>().join(",")
}

/// One candidate against the wanted recording (0.X `score`).
pub fn score(wanted: &Recording, candidate: &Recording) -> Scored {
    let (_, first_candidate) = credits(&candidate.title, &candidate.artist);
    // Explicit guests move between fields, corroborated by the other side's list.
    let (wt, wa) = credits_known(&wanted.title, &wanted.artist, &first_candidate);
    let (ct, ca) = credits_known(&candidate.title, &candidate.artist, &wa);
    let t = ratio(&wt, &ct);
    let mut a = ratio(&joined(&wa), &joined(&ca));
    let mut reasons: Vec<String> = Vec::new();
    if wt.is_empty()
        || ct.is_empty()
        || wa.is_empty()
        || ca.is_empty()
        || wa.contains("unknown")
        || ca.contains("unknown")
    {
        reasons.push("metadata missing".into());
    }
    let wanted_version = version(&format!("{} {}", wanted.title, wanted.album));
    let candidate_version = version(&format!("{} {}", candidate.title, candidate.album));
    if wanted_version != candidate_version {
        reasons.push("different recording version".into());
    }
    let (wd, cd) = (
        wanted.duration.filter(|d| *d != 0.0),
        candidate.duration.filter(|d| *d != 0.0),
    );
    let close_duration =
        matches!((wd, cd), (Some(w), Some(c)) if (w - c).abs() <= f64::max(3.0, w * 0.02));
    if wd.is_some() && cd.is_some() && !close_duration {
        reasons.push("duration differs".into());
    }
    if wd.is_none() || cd.is_none() {
        reasons.push("duration unverified".into());
    }
    let near = matches!((wd, cd), (Some(w), Some(c)) if (w - c).abs() <= 3.0);
    let same_take = near && t == 1.0 && wanted_version == candidate_version;
    let spacing = same_take && spacing_only(wanted, candidate, &wa, &ca);
    let conjunction = same_take && conjoined(wanted, candidate, &wa, &ca);
    if spacing || conjunction {
        a = 1.0;
    }
    if t != 1.0 || a != 1.0 {
        reasons.push("title or artist is not exact enough".into());
    }
    let (album_w, album_c) = (normalized(&wanted.album), normalized(&candidate.album));
    let mut value = t * 35.0
        + a * 35.0
        + if close_duration { 20.0 } else { 0.0 }
        + if !album_w.is_empty() && album_w == album_c {
            10.0
        } else {
            0.0
        };
    let mut matching_id = false;
    for (name, x, y) in [
        (
            "recording_mbid",
            &wanted.recording_mbid,
            &candidate.recording_mbid,
        ),
        ("isrc", &wanted.isrc, &candidate.isrc),
    ] {
        match (
            x.as_deref().filter(|v| !v.is_empty()),
            y.as_deref().filter(|v| !v.is_empty()),
        ) {
            (Some(x), Some(y)) if isrc_key(x) != isrc_key(y) => {
                reasons.push(format!("conflicting {name}"));
            }
            (Some(_), Some(_)) => {
                matching_id = true;
                value = f64::min(100.0, value + 10.0);
            }
            _ => {}
        }
    }
    if matching_id && t == 1.0 && close_duration && !wa.is_disjoint(&ca) {
        reasons.retain(|r| r != "title or artist is not exact enough");
    }
    // Version labels do not identify the venue or the remixer: the whole title must agree.
    if !wanted_version.is_empty()
        && (t != 1.0 || (!album_w.is_empty() && !album_c.is_empty() && album_w != album_c))
    {
        reasons.push("version detail differs".into());
    }
    let main = primary(&wanted.artist);
    let relation = if wa == ca || spacing || conjunction {
        Credits::Equal
    } else if (wa.is_subset(&ca) || ca.is_subset(&wa))
        && !main.is_empty()
        && main == primary(&candidate.artist)
    {
        Credits::Subset
    } else {
        Credits::Different
    };
    Scored {
        recording: candidate.clone(),
        score: round1(value),
        reasons,
        title_exact: !wt.is_empty() && wt == ct,
        credits: relation,
        close_duration,
        artist_spacing: spacing,
        artist_conjunction: conjunction,
        title_garbled: garbled(&wanted.title, &candidate.title),
        evidence: None,
    }
}

/// Candidates best first, and the one chosen if it is clearly the recording: the only one with the
/// ISRC asked for; else, as 0.X's `rank`, one with a score of 90 or more, no reason against it and
/// 10 points over any other acceptable one; else the collaboration rule.
pub fn rank(wanted: &Recording, candidates: &[Recording]) -> Ranked {
    // One per source and id: the last report wins, in the place of the first.
    let mut order: Vec<(String, String)> = Vec::new();
    let mut unique: HashMap<(String, String), &Recording> = HashMap::new();
    for c in candidates {
        let key = (c.source.clone(), c.source_id.clone());
        if unique.insert(key.clone(), c).is_none() {
            order.push(key);
        }
    }
    let mut ranked: Vec<Scored> = order.iter().map(|k| score(wanted, unique[k])).collect();
    // Stable, best first, as Python's sorted(reverse=True).
    ranked.sort_by(|x, y| y.score.total_cmp(&x.score));
    let mut selected = None;
    if let Some(top) = ranked.first() {
        let rival = ranked[1..]
            .iter()
            .find(|c| c.reasons.is_empty())
            .map(|c| c.score);
        let margin = rival.map_or(100.0, |r| top.score - r);
        if top.score >= 90.0 && margin >= 10.0 && top.reasons.is_empty() {
            selected = Some(0);
        }
    }
    if let Some(same) = same_isrc(wanted, &ranked)
        && selected != Some(same)
    {
        ranked[same].evidence = Some("isrc");
        selected = Some(same);
    }
    if selected.is_none() {
        selected = collaboration(wanted, &mut ranked);
    }
    let compatible = ranked
        .iter()
        .filter(|c| c.reasons.is_empty() && c.score >= 90.0)
        .count();
    let choice_reason =
        (selected.is_none() && compatible > 1).then_some("multiple_compatible_sources");
    Ranked {
        candidates: ranked,
        selected,
        choice_reason,
    }
}

/// The only candidate with the wanted ISRC, when nothing but the way its title or credits are
/// written speaks against it (#93). 0.X tied it with others of the same title at 100, and asked.
/// An ISRC alone is not enough: one may name several recordings.
fn same_isrc(wanted: &Recording, ranked: &[Scored]) -> Option<usize> {
    let isrc = isrc_key(wanted.isrc.as_deref()?);
    let mut same = ranked.iter().enumerate().filter(|(_, c)| {
        !isrc.is_empty()
            && c.recording.isrc.as_deref().map(isrc_key).as_ref() == Some(&isrc)
            && c.credits != Credits::Different
            && c.reasons
                .iter()
                .all(|r| r == "title or artist is not exact enough")
    });
    let (only, _) = same.next()?;
    same.next().is_none().then_some(only)
}

/// Sources credit collaborators differently. The recording is still identified when exactly one
/// candidate has an exact (or garbled) title, the same version, the same main artist, one credit
/// list inside the other and a duration within 1.5 s.
fn collaboration(wanted: &Recording, ranked: &mut [Scored]) -> Option<usize> {
    let duration = wanted.duration.filter(|d| *d != 0.0)?;
    let strong: Vec<usize> = ranked
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            (c.title_exact || c.title_garbled)
                && matches!(c.credits, Credits::Equal | Credits::Subset)
                && c.recording
                    .duration
                    .filter(|d| *d != 0.0)
                    .is_some_and(|d| (d - duration).abs() <= 1.5)
                && c.reasons
                    .iter()
                    .all(|r| r == "title or artist is not exact enough")
        })
        .map(|(i, _)| i)
        .collect();
    let [only] = strong[..] else {
        return None;
    };
    let chosen = &mut ranked[only];
    if chosen.credits != Credits::Subset && !chosen.title_garbled {
        return None;
    }
    chosen.evidence = Some(if chosen.title_garbled {
        "garbled_title"
    } else {
        "collaborator_credits"
    });
    Some(only)
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn ratio_is_difflibs() {
        // Values printed by Python 3.12's difflib.
        assert_eq!(ratio("", ""), 1.0);
        assert_eq!(ratio("abc", ""), 0.0);
        assert_eq!(ratio("brisa", "brisa"), 1.0);
        assert_eq!(ratio("abcd", "bcde"), 0.75);
        assert_eq!(ratio("demons", "demons ii"), 0.8);
        assert_eq!(round1(87.25), 87.2);
        assert_eq!(round1(87.35), 87.3);
    }

    /// #93: `tests/matching` holds the study behind this rule.
    #[test]
    fn the_isrc_asked_for_decides_between_candidates_and_nothing_else() {
        let song = |id: &str, title: &str, isrc: Option<&str>| Recording {
            source: "navidrome".into(),
            source_id: id.into(),
            title: title.into(),
            artist: "Faro Sur".into(),
            album: "Costa".into(),
            duration: Some(200.0),
            isrc: isrc.map(str::to_owned),
            ..Recording::default()
        };
        let wanted = song("", "Brisa", Some("ES-A01-15-00001"));
        let chosen = |candidates: &[Recording]| {
            let ranked = rank(&wanted, candidates);
            ranked.selected.map(|i| {
                let c = &ranked.candidates[i];
                (c.recording.source_id.clone(), c.evidence)
            })
        };
        let (own, other) = (Some("esa011500001"), Some("ESA011500002"));
        // Two files of the same title, album and length tie at 100: 0.X asked.
        assert_eq!(
            chosen(&[song("a", "Brisa", None), song("b", "Brisa", own)]),
            Some(("b".into(), Some("isrc")))
        );
        // The title written in another way.
        assert_eq!(
            chosen(&[song("a", "Brisa de mar", own)]),
            Some(("a".into(), Some("isrc")))
        );
        // Two files say they are it, another version says so, or its length denies it: the person
        // decides.
        assert_eq!(
            chosen(&[song("a", "Brisa", own), song("b", "Brisa", own)]),
            None
        );
        assert_eq!(chosen(&[song("a", "Brisa (En directo)", own)]), None);
        let long = Recording {
            duration: Some(260.0),
            ..song("a", "Brisa", own)
        };
        assert_eq!(chosen(&[long]), None);
        // What was chosen already keeps its reason.
        assert_eq!(chosen(&[song("a", "Brisa", own)]), Some(("a".into(), None)));
        assert_eq!(chosen(&[song("a", "Brisa", other)]), None);
    }
}
