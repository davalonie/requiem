//! Queue operations shared by native and WebAssembly sessions.
use crate::rng::SplitMix64;
use requiem_contract::{Entry, EntryId, EntryOrigin, ShuffleMode, Snapshot, Track};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// A new shuffle starts a fresh pass, including songs before the starting index.
/// Keep automatic continuation behind the list. Never replay old suggestions
/// just because the user toggled shuffle.
pub(super) fn shuffle(s: &mut Snapshot, current: usize, rng: &mut SplitMix64) {
    let tracks: HashMap<_, _> = s.entries.iter().map(|e| (e.entry_id.clone(), e)).collect();
    let mut list = Vec::new();
    let mut history = Vec::new();
    let mut tail = Vec::new();
    for (i, id) in s.order.drain(..).enumerate() {
        if (current..=current + s.manual.len()).contains(&i) {
            continue;
        }
        if tracks[&id].origin == EntryOrigin::Suggestion {
            if i < current {
                history.push(id);
            } else {
                tail.push(id);
            }
        } else {
            list.push(id);
        }
    }
    history.push(s.current.clone().expect("current index"));
    history.extend_from_slice(&s.manual);
    rng.shuffle(&mut list);
    if s.shuffle == ShuffleMode::Smart {
        let last = &tracks[history.last().expect("current entry")].track;
        space(&mut list, last, &tracks);
    }
    history.extend(list);
    history.extend(tail);
    s.order = history;
}

/// Space the most frequent credit first. Break ties with Fisher-Yates
/// positions, never map iteration order. Unknown credits impose no constraint.
fn credit(t: &Track) -> (String, String) {
    (
        t.artist.trim().to_lowercase(),
        t.album.as_deref().unwrap_or("").trim().to_lowercase(),
    )
}

fn space(ids: &mut [EntryId], last: &Track, entries: &HashMap<EntryId, &Entry>) {
    let mut previous = credit(last);
    let mut credits: Vec<_> = ids.iter().map(|id| credit(&entries[id].track)).collect();
    let mut artists = HashMap::new();
    let mut albums = HashMap::new();
    for (a, b) in &credits {
        if !a.is_empty() {
            *artists.entry(a).or_insert(0) += 1;
        }
        if !b.is_empty() {
            *albums.entry(b).or_insert(0) += 1;
        }
    }
    // A compilation can have many artists. Conversely one artist can have
    // many albums. Choose the most constrained dimension that has alternatives.
    let use_album =
        albums.len() > 1 && (artists.len() < 2 || albums.values().max() > artists.values().max());
    if use_album {
        previous = (previous.1, previous.0);
        for (a, b) in &mut credits {
            std::mem::swap(a, b);
        }
    }
    let mut groups = Vec::<Vec<usize>>::new();
    let mut by_key = HashMap::new();
    for (index, (key, _)) in credits.iter().enumerate() {
        let slot = if key.is_empty() {
            groups.len()
        } else {
            *by_key.entry(key).or_insert(groups.len())
        };
        if slot == groups.len() {
            groups.push(Vec::new());
        }
        groups[slot].push(index);
    }
    let mut heap = BinaryHeap::new();
    for (slot, group) in groups.iter_mut().enumerate() {
        group.reverse();
        heap.push((group.len(), Reverse(group[group.len() - 1]), slot));
    }
    let original = ids.to_vec();
    let mut deferred = Vec::new();
    for out in ids {
        // Bound secondary lookahead even for huge single-album playlists.
        let mut best = None;
        while let Some(item @ (_, Reverse(index), _)) = heap.pop() {
            let (primary, secondary) = &credits[index];
            let cost = (
                !primary.is_empty() && *primary == previous.0,
                !secondary.is_empty() && *secondary == previous.1,
            );
            if best.is_none_or(|(old, _)| cost < old) {
                best = Some((cost, deferred.len()));
            }
            deferred.push(item);
            if cost == (false, false) || deferred.len() == 8 {
                break;
            }
        }
        let (_, Reverse(index), slot) = deferred.swap_remove(best.expect("nonempty heap").1);
        heap.extend(deferred.drain(..));
        let group = &mut groups[slot];
        group.pop();
        if let Some(&next) = group.last() {
            heap.push((group.len(), Reverse(next), slot));
        }
        previous.clone_from(&credits[index]);
        out.clone_from(&original[index]);
    }
}

/// Keep pending manual entries in playback order, even after dragging one
/// farther down. Appended songs belong to the old list.
pub(super) fn carry(s: &mut Snapshot, i: usize) -> Vec<Entry> {
    let mut pending: HashMap<_, _> = s
        .entries
        .drain(..)
        .filter(|e| e.origin == EntryOrigin::Manual)
        .map(|e| (e.entry_id.clone(), e))
        .collect();
    s.order[i + 1..]
        .iter()
        .filter_map(|id| pending.remove(id))
        .collect()
}

pub(super) fn append(s: &mut Snapshot, entries: Vec<Entry>) {
    let suggestions: HashSet<_> = s
        .entries
        .iter()
        .filter(|e| e.origin == EntryOrigin::Suggestion)
        .map(|e| &e.entry_id)
        .collect();
    let at = s
        .order
        .iter()
        .rposition(|id| Some(id) == s.current.as_ref() || !suggestions.contains(id))
        .map_or(0, |i| i + 1);
    s.order
        .splice(at..at, entries.iter().map(|e| e.entry_id.clone()));
    let at = s
        .entries
        .iter()
        .rposition(|e| {
            Some(&e.entry_id) == s.current.as_ref() || e.origin != EntryOrigin::Suggestion
        })
        .map_or(0, |i| i + 1);
    s.entries.splice(at..at, entries);
}
