//! When two candidates are the same recording. The same recording from several sources is
//! proposed once; a live take, a remix or a re-recording stays a different recording.

use crate::model::Candidate;
use crate::text::{self, Version};
use std::collections::{BTreeSet, HashMap};

/// Durations further apart than this are different recordings (0.X `_acceptable`).
pub const SAME_LENGTH_MS: u64 = 3_000;

/// A key under which listens, marks and candidates of one recording meet.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(String);

impl Key {
    pub fn text<'a>(
        names: impl IntoIterator<Item = &'a String>,
        title: &str,
        versions: &BTreeSet<Version>,
    ) -> Self {
        let mut names: Vec<&str> = names.into_iter().map(String::as_str).collect();
        names.sort_unstable();
        Key(format!("t:{}|{title}|{versions:?}", names.join(",")))
    }

    pub fn recording(mbid: &str) -> Self {
        Key(format!("mb:{}", mbid.to_ascii_lowercase()))
    }
}

/// A candidate's text keys, computed once.
#[derive(Debug, Clone)]
pub struct Parsed {
    pub title: String,
    pub names: BTreeSet<String>,
    pub primary: String,
    pub versions: BTreeSet<Version>,
    pub keys: Vec<Key>,
}

impl Parsed {
    pub fn new(c: &Candidate) -> Self {
        // The credit alone, as in the history: the key must not depend on the source's detail.
        let (title, names) = text::credits(&c.title, &c.credit);
        let versions = text::version(&c.title);
        let mut keys = vec![Key::text(&names, &title, &versions)];
        keys.extend(c.recording.as_deref().map(Key::recording));
        Self {
            primary: text::primary(&c.credit),
            title,
            names,
            versions,
            keys,
        }
    }
}

/// Same recording: the same MusicBrainz recording; or the same ISRC and version; or the same
/// title, version and main artist, credits where one lists the other's plus guests, and
/// lengths within [`SAME_LENGTH_MS`] when both are known. Two MBIDs that differ never match.
pub fn same(a: (&Candidate, &Parsed), b: (&Candidate, &Parsed)) -> bool {
    let ((ca, pa), (cb, pb)) = (a, b);
    if let (Some(x), Some(y)) = (&ca.recording, &cb.recording) {
        return x.eq_ignore_ascii_case(y);
    }
    if pa.versions != pb.versions {
        return false;
    }
    if let (Some(x), Some(y)) = (&ca.isrc, &cb.isrc)
        && x == y
    {
        return true;
    }
    let lengths = match (ca.duration_ms, cb.duration_ms) {
        (Some(x), Some(y)) => x.abs_diff(y) <= SAME_LENGTH_MS,
        _ => true,
    };
    let credits = pa.names == pb.names
        || (pa.primary == pb.primary
            && !pa.primary.is_empty()
            && (pa.names.is_subset(&pb.names) || pb.names.is_subset(&pa.names)));
    pa.title == pb.title && !pa.title.is_empty() && credits && lengths
}

/// Groups of indices into `candidates` that are one recording, in order of first appearance.
pub fn group(candidates: &[Candidate], parsed: &[Parsed]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..candidates.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut buckets: HashMap<(&str, &BTreeSet<Version>), Vec<usize>> = HashMap::new();
    let mut by_isrc: HashMap<(&str, &BTreeSet<Version>), usize> = HashMap::new();
    let mut by_recording: HashMap<String, usize> = HashMap::new();
    for i in 0..candidates.len() {
        let join = |j: usize, parent: &mut Vec<usize>| {
            let (a, b) = (root(parent, i), root(parent, j));
            parent[a.max(b)] = a.min(b);
        };
        if let Some(mbid) = &candidates[i].recording {
            match by_recording.get(&mbid.to_ascii_lowercase()) {
                Some(&j) => join(j, &mut parent),
                None => {
                    by_recording.insert(mbid.to_ascii_lowercase(), i);
                }
            }
        }
        if let Some(isrc) = &candidates[i].isrc {
            let key = (isrc.as_str(), &parsed[i].versions);
            match by_isrc.get(&key) {
                Some(&j) if same((&candidates[i], &parsed[i]), (&candidates[j], &parsed[j])) => {
                    join(j, &mut parent)
                }
                Some(_) => {}
                None => {
                    by_isrc.insert(key, i);
                }
            }
        }
        let bucket = buckets
            .entry((parsed[i].title.as_str(), &parsed[i].versions))
            .or_default();
        for &j in bucket.iter() {
            if same((&candidates[i], &parsed[i]), (&candidates[j], &parsed[j])) {
                join(j, &mut parent);
            }
        }
        bucket.push(i);
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut index: HashMap<usize, usize> = HashMap::new();
    for i in 0..candidates.len() {
        let r = root(&mut parent, i);
        let g = *index.entry(r).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }
    groups
}
