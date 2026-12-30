//! `/api/playlists/membership`: which of one's own Navidrome playlists hold a song, for the
//! player's heart and the playlist picker. `mixed=true` counts the mixed ones too, in
//! `mixed`; without it the answer is 0.X's.
//!
//! Each account keeps an index of its playlists' songs, refreshed per playlist when Navidrome's
//! `changed` and `songCount` move. At most eight accounts are indexed, the least recent dropped.
use super::*;
use crate::library::KeyedLocks;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

const ACCOUNTS: usize = 8;

#[derive(Default, Clone)]
pub(super) struct Index {
    /// Navidrome's `[changed, songCount]` when the playlist was read.
    stamps: HashMap<String, Value>,
    pub(super) songs: HashMap<String, HashSet<String>>,
}

struct Slot {
    /// Bumped by every invalidation: a lookup that read before it does not store its copy.
    generation: u64,
    index: Index,
}

#[derive(Default)]
pub(super) struct Membership {
    locks: KeyedLocks<i64>,
    slots: Mutex<IndexMap<i64, Slot>>,
}
impl Membership {
    pub(super) fn lock(&self, account: i64) -> Arc<tokio::sync::Mutex<()>> {
        self.locks.get(account)
    }
    fn slots(&self) -> std::sync::MutexGuard<'_, IndexMap<i64, Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn forget(&self, account: i64) {
        if let Some(slot) = self.slots().get_mut(&account) {
            slot.generation += 1;
            slot.index = Index::default();
        }
    }
    pub(super) fn changed(&self, account: i64, playlist: &str) {
        if let Some(slot) = self.slots().get_mut(&account) {
            slot.generation += 1;
            slot.index.stamps.remove(playlist);
            slot.index.songs.remove(playlist);
        }
    }
    /// The account's index and its generation, marking it the most recent.
    pub(super) fn take(&self, account: i64) -> (u64, Index) {
        let mut slots = self.slots();
        let slot = slots.shift_remove(&account).unwrap_or(Slot {
            generation: 0,
            index: Index::default(),
        });
        let copy = (slot.generation, slot.index.clone());
        slots.insert(account, slot);
        while slots.len() > ACCOUNTS {
            slots.shift_remove_index(0);
        }
        copy
    }
    pub(super) fn store(&self, account: i64, generation: u64, index: Index) {
        if let Some(slot) = self.slots().get_mut(&account)
            && slot.generation == generation
        {
            slot.index = index;
        }
    }
    #[cfg(test)]
    pub(super) fn indexed(&self) -> Vec<i64> {
        self.slots().keys().copied().collect()
    }
}

#[derive(Deserialize)]
pub(super) struct Question {
    song: Option<String>,
    summary: Option<String>,
    mixed: Option<String>,
}

/// Pydantic's lax booleans.
fn boolean(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "1" | "true" | "t" | "yes" | "y" | "on" => Some(true),
        "0" | "false" | "f" | "no" | "n" | "off" => Some(false),
        _ => None,
    }
}

pub(super) async fn lookup(
    State(s): State<App>,
    headers: HeaderMap,
    Query(q): Query<Question>,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let song = q
        .song
        .filter(|s| (1..=128).contains(&s.chars().count()))
        .ok_or_else(invalid)?;
    let summary = match q.summary {
        Some(text) => boolean(&text).ok_or_else(invalid)?,
        None => false,
    };
    let with_mixed = match q.mixed {
        Some(text) => boolean(&text).ok_or_else(invalid)?,
        None => false,
    };
    let membership = &s.playlists.membership;
    let lock = membership.lock(p.id);
    let _account = lock.lock().await;
    let (generation, mut index) = membership.take(p.id);
    let listing = strict(&s, &grant, "getPlaylists", &[]).await?;
    let own: HashMap<String, Value> = listing["playlists"]["playlist"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter(|pl| pl["owner"].as_str() == Some(p.name.as_str()))
                .filter_map(|pl| {
                    let id = pl["id"].as_str()?.to_owned();
                    Some((id, json!([pl.get("changed"), pl.get("songCount")])))
                })
                .collect()
        })
        .unwrap_or_default();
    index.stamps.retain(|k, _| own.contains_key(k));
    index.songs.retain(|k, _| own.contains_key(k));
    for (key, stamp) in &own {
        let unknown = *stamp == json!([null, null]);
        if unknown || index.stamps.get(key) != Some(stamp) {
            let playlist = owned(&s, &p, &grant, key).await?;
            index
                .songs
                .insert(key.clone(), song_ids(&playlist).into_iter().collect());
            index.stamps.insert(key.clone(), stamp.clone());
        }
    }
    let track = strict(&s, &grant, "getSong", &[("id", &song)]).await?;
    let favorite = match &track["song"]["starred"] {
        Value::Null | Value::Bool(false) => false,
        Value::String(t) => !t.is_empty(),
        _ => true,
    };
    let holding: BTreeSet<&String> = index
        .songs
        .iter()
        .filter(|(_, songs)| songs.contains(&song))
        .map(|(key, _)| key)
        .collect();
    let account = p.id;
    let mixed = if with_mixed {
        s.store
            .facts
            .read(move |c| shared::holding(c, account, &song))?
            .await?
    } else {
        Vec::new()
    };
    library::still_valid(&s, &p).await?;
    let answer = if summary {
        json!({ "saved": favorite || !holding.is_empty() || !mixed.is_empty() })
    } else {
        let mut answer = json!({ "favorite": favorite, "playlists": holding });
        if with_mixed {
            answer["mixed"] = json!(mixed);
        }
        answer
    };
    membership.store(p.id, generation, index);
    Ok(Json(answer))
}

#[derive(Deserialize)]
pub(super) struct Selection {
    song: String,
    included: bool,
}

pub(super) async fn change(
    State(s): State<App>,
    headers: HeaderMap,
    Path(playlist_id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let body: Selection = serde_json::from_slice(&body).map_err(|_| invalid())?;
    if body.song.chars().count() > 128 || !library_song(&body.song) {
        return Err(invalid());
    }
    let _writing = navidrome::Writing::start(&s, p.id, &playlist_id).await;
    let current = song_ids(&owned(&s, &p, &grant, &playlist_id).await?);
    let positions: Vec<usize> = current
        .iter()
        .enumerate()
        .filter(|(_, id)| **id == body.song)
        .map(|(i, _)| i)
        .collect();
    let mut pairs = vec![("playlistId".to_owned(), playlist_id.clone())];
    if body.included && positions.is_empty() {
        pairs.push(("songIdToAdd".into(), body.song.clone()));
    } else if !body.included {
        pairs.extend(
            positions
                .iter()
                .rev()
                .map(|i| ("songIndexToRemove".to_owned(), i.to_string())),
        );
    }
    if pairs.len() > 1 {
        let pairs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        strict(&s, &grant, "updatePlaylist", &pairs).await?;
    }
    Ok(Json(json!({ "ok": true })))
}
