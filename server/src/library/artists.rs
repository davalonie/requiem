//! `requiemArtists` and `requiemArtist`: the artist index as the person sees their library (#78).
//!
//! Port of 0.X `services/library_artists.py`. Navidrome lists artists by album artist and keeps
//! old joint credits («A, B») as one artist; this index gives each performer their page.
//!
//! Memory: the index of one account holds its library's songs as raw JSON, so it is cached for
//! 60 s, for at most four accounts, and never for a library above 10,000 songs. Concurrent
//! requests of one account build it once.
use super::*;
use crate::home::Heard;
use requiem_engine::text::{credits_known, normalized};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const PAGE: usize = 500;
const TTL: Duration = Duration::from_secs(60);
const ENTRIES: usize = 4;
const CACHEABLE_SONGS: usize = 10_000;
/// How long another list waits for the index.
const PATIENCE: Duration = Duration::from_secs(3);

type Key = (i64, Vec<String>);

#[derive(Default)]
pub(crate) struct Cache {
    entries: std::sync::Mutex<Vec<(Key, Instant, Arc<Index>)>>,
    building: KeyedLocks<Key>,
}
impl Cache {
    fn get(&self, key: &Key) -> Option<Arc<Index>> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(_, at, _)| at.elapsed() < TTL);
        entries
            .iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, _, i)| i.clone())
    }
    fn put(&self, key: Key, index: Arc<Index>) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(k, at, _)| k != &key && at.elapsed() < TTL);
        entries.push((key, Instant::now(), index));
        if entries.len() > ENTRIES {
            entries.remove(0);
        }
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
    /// As when the index is too old.
    #[cfg(test)]
    pub(super) fn forget_for_tests(&self) {
        self.entries.lock().unwrap().clear();
    }
}

#[derive(Deserialize, Default)]
struct Credit {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Fields {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album_artist: Option<String>,
    #[serde(default)]
    artists: Option<Vec<Credit>>,
    #[serde(default)]
    album_artists: Option<Vec<Credit>>,
}
struct Song {
    raw: Box<RawValue>,
    f: Fields,
}

/// `{id: (entry, songs)}` in first-seen order.
pub(crate) struct Index {
    order: Vec<String>,
    entries: HashMap<String, (Value, Vec<usize>)>,
    songs: Vec<Box<RawValue>>,
    /// The artists without a picture in the library, and what says who each one is (#51).
    pub(super) faceless: Vec<(String, photos::Evidence)>,
}
impl Index {
    /// The songs of an artist, by title and by artist as written.
    pub(super) fn songs_of(&self, id: &str) -> Vec<(String, String)> {
        let positions = self.entries.get(id).map(|(_, positions)| positions);
        let songs = positions.into_iter().flatten().filter_map(|&i| {
            let song: Fields = serde_json::from_str(self.songs[i].get()).ok()?;
            Some((song.title?, song.artist.unwrap_or_default()))
        });
        songs.collect()
    }

    /// The name of an artist as the index joins it.
    pub(super) fn key_of(&self, id: &str) -> String {
        let entry = self.entries.get(id).map(|(entry, _)| entry);
        key(entry.and_then(|e| e["name"].as_str()).unwrap_or(""))
    }

    pub(super) fn count_of(&self, id: &str) -> usize {
        self.entries.get(id).map_or(0, |(_, songs)| songs.len())
    }

    /// The artists whose page lists each of these songs.
    fn credits_of(&self, songs: &HashSet<String>) -> HashMap<String, Vec<String>> {
        let ids: Vec<Option<String>> = self
            .songs
            .iter()
            .map(|raw| Some(song_key(raw)).filter(|id| songs.contains(id)))
            .collect();
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for id in &self.order {
            let (entry, positions) = &self.entries[id];
            for song in positions.iter().filter_map(|&i| ids[i].as_ref()) {
                let name = entry["name"].as_str().unwrap_or("").to_owned();
                out.entry(song.clone()).or_default().push(name);
            }
        }
        out
    }

    /// Each artist in order: name, whether it is only a guest, and its songs.
    #[cfg(test)]
    pub(super) fn summary(&self) -> Vec<(String, bool, usize)> {
        let entries = self.order.iter().map(|id| &self.entries[id]);
        entries
            .map(|(e, songs)| {
                let name = e["name"].as_str().unwrap_or("").to_owned();
                assert_eq!(e["songCount"], json!(songs.len()));
                (name, e["guest"] == json!(true), songs.len())
            })
            .collect()
    }

    /// An artist and some of its titles, to find out who it is.
    pub(super) fn heard(&self, id: &str, titles: Vec<String>) -> Option<Heard> {
        let (entry, _) = self.entries.get(id)?;
        Some(Heard::new(
            entry["name"].as_str()?.to_owned(),
            titles,
            mbid(entry).map(str::to_owned).into_iter().collect(),
        ))
    }
}

/// The MusicBrainz id the files of the library carry.
fn mbid(entry: &Value) -> Option<&str> {
    entry["musicBrainzId"].as_str().filter(|id| id.len() == 36)
}

/// 0.X `_key`: no case or extra spaces («EAZYBOI, Toteking» = «EAZYBOI ,  ToteKing»).
pub(crate) fn key(name: &str) -> String {
    let joined = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(joined.len());
    let mut parts = joined.split(',').peekable();
    while let Some(part) = parts.next() {
        out.push_str(if out.is_empty() && !joined.starts_with(',') {
            part.trim_end()
        } else {
            part.trim()
        });
        if parts.peek().is_some() {
            out.push_str(", ");
        }
    }
    // Python's casefold: lower case plus the folds that differ from it in practice.
    out.to_lowercase().replace('ß', "ss")
}

fn names(list: &Option<Vec<Credit>>) -> impl Iterator<Item = &Credit> {
    list.iter()
        .flatten()
        .filter(|c| c.name.as_deref().is_some_and(|n| !n.is_empty()))
}

pub(crate) fn artist_index(
    listed: Vec<Value>,
    songs: Vec<Box<RawValue>>,
    portraits: &HashMap<String, String>,
) -> Index {
    let songs: Vec<Song> = songs
        .into_iter()
        .map(|raw| Song {
            f: serde_json::from_str(raw.get()).unwrap_or_default(),
            raw,
        })
        .collect();
    let name_of = |a: &Value| a["name"].as_str().map(str::to_owned);
    let mut by_id: Vec<(String, Value)> = Vec::new();
    let mut by_id_pos: HashMap<String, usize> = HashMap::new();
    for a in &listed {
        if let (Some(id), Some(name)) = (a["id"].as_str(), name_of(a))
            && !id.is_empty()
            && !name.is_empty()
        {
            if let Some(&i) = by_id_pos.get(id) {
                by_id[i].1 = a.clone();
            } else {
                by_id_pos.insert(id.to_owned(), by_id.len());
                by_id.push((id.to_owned(), a.clone()));
            }
        }
    }
    let mut by_name: HashMap<String, Value> = HashMap::new();
    for a in &listed {
        if let Some(name) = name_of(a).filter(|n| !n.is_empty()) {
            by_name.insert(key(&name), a.clone());
        }
    }
    let mut name_ids: HashMap<String, HashSet<String>> = HashMap::new();
    for (id, a) in &by_id {
        name_ids
            .entry(key(&name_of(a).unwrap_or_default()))
            .or_default()
            .insert(id.clone());
    }
    let mut known: HashSet<String> = by_name.keys().cloned().collect();
    let mut individuals: HashSet<String> = HashSet::new();
    for song in &songs {
        let name = key(song.f.artist.as_deref().unwrap_or(""));
        if !name.is_empty() && !name.contains(',') {
            known.insert(name);
        }
        for list in [&song.f.artists, &song.f.album_artists] {
            for a in names(list) {
                let k = key(a.name.as_deref().unwrap_or(""));
                known.insert(k.clone());
                if let Some(id) = a.id.as_deref().filter(|i| !i.is_empty()) {
                    name_ids.entry(k).or_default().insert(id.to_owned());
                }
            }
        }
        let credits: Vec<_> = names(&song.f.artists).collect();
        if credits.len() > 1 {
            individuals.extend(credits.iter().map(|a| key(a.name.as_deref().unwrap_or(""))));
        }
    }
    let mut compound: HashSet<String> = HashSet::new();
    let split = |name: &str, compound: &mut HashSet<String>| -> Vec<String> {
        if !name.contains(',') || individuals.contains(&key(name)) {
            return vec![name.to_owned()];
        }
        let parts: Vec<String> = name.split(',').map(|p| p.trim().to_owned()).collect();
        if parts.iter().all(|p| !p.is_empty()) && parts.iter().any(|p| known.contains(&key(p))) {
            compound.insert(key(name));
            return parts;
        }
        vec![name.to_owned()]
    };
    let mut index = Index {
        order: Vec::new(),
        entries: HashMap::new(),
        songs: Vec::with_capacity(songs.len()),
        faceless: Vec::new(),
    };
    let mut titles: Vec<String> = Vec::with_capacity(songs.len());
    let mut seen_song: HashMap<String, HashSet<String>> = HashMap::new();
    let mut leads: HashSet<String> = HashSet::new();
    for song in songs {
        let artist = song.f.artist.as_deref().unwrap_or("").trim().to_owned();
        let credits: Vec<String> = names(&song.f.artists)
            .map(|a| a.name.as_deref().unwrap_or("").trim().to_owned())
            .collect();
        let owners: Vec<String> = names(&song.f.album_artists)
            .map(|a| a.name.as_deref().unwrap_or("").trim().to_owned())
            .collect();
        if credits.len() > 1 && !credits.iter().any(|n| key(n) == key(&artist)) {
            compound.insert(key(&artist));
        }
        let credits = performers(&artist, song.f.title.as_deref().unwrap_or(""), credits);
        let lead = match credits.as_slice() {
            [] | [_] if artist.contains(',') => split(&artist, &mut compound).swap_remove(0),
            [] => artist.clone(),
            [first, ..] => first.clone(),
        };
        let lead = key(&lead);
        let album_artist = song
            .f
            .album_artist
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_owned();
        let mut chosen = if !owners.is_empty() {
            owners
        } else if !album_artist.is_empty() {
            vec![album_artist]
        } else if !credits.is_empty() {
            credits.clone()
        } else {
            vec![artist.clone()]
        };
        if credits.len() > 1 && chosen.iter().all(|n| key(n) == key(&artist)) {
            chosen = credits.clone();
        }
        let mut chosen: Vec<String> = chosen
            .iter()
            .flat_map(|n| split(n, &mut compound))
            .collect();
        // Whoever performs on somebody else's album has a page too. 0.X left them without one.
        chosen.extend(match credits.as_slice() {
            [] | [_] if artist.contains(',') => {
                let parts = split(&artist, &mut compound);
                if parts.len() > 1 { parts } else { Vec::new() }
            }
            [] => vec![artist.clone()],
            [one] => vec![one.clone()],
            _ => credits.clone(),
        });
        // Later credits win, as in 0.X: album artists first, then performers.
        let mut song_ids: HashMap<String, String> = HashMap::new();
        for list in [&song.f.album_artists, &song.f.artists] {
            for a in names(list) {
                if let Some(id) = a.id.as_deref().filter(|i| !i.is_empty()) {
                    song_ids.insert(key(a.name.as_deref().unwrap_or("")), id.to_owned());
                }
            }
        }
        let song_id = song.f.id.clone().unwrap_or_default();
        let position = index.songs.len();
        index.songs.push(song.raw);
        titles.push(song.f.title.unwrap_or_default());
        let mut done: HashSet<String> = HashSet::new();
        for n in chosen.iter().filter(|n| !n.is_empty()) {
            let name = key(n);
            if !done.insert(name.clone()) {
                continue;
            }
            let display = chosen
                .iter()
                .find(|c| key(c) == name)
                .cloned()
                .unwrap_or_default();
            let ids = name_ids.get(&name);
            let ident = song_ids.get(&name).cloned().or_else(|| {
                ids.filter(|s| s.len() == 1)
                    .and_then(|s| s.iter().next().cloned())
            });
            let entry = match ident {
                Some(id) if by_id_pos.contains_key(&id) => by_id[by_id_pos[&id]].1.clone(),
                Some(id) => {
                    let mut e = json!({"id": id, "name": display, "albumCount": 0});
                    if let Some(cover) = portraits.get(&id).filter(|c| !c.is_empty()) {
                        e["coverArt"] = json!(cover);
                    }
                    e
                }
                None => {
                    let listed = if ids.is_none_or(|s| s.len() <= 1) {
                        by_name.get(&name).cloned()
                    } else {
                        None
                    };
                    listed.unwrap_or_else(|| {
                        let digest: String = Sha256::digest(name.as_bytes())
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                        json!({"id": format!("credit-{digest}"), "name": display, "albumCount": 0})
                    })
                }
            };
            let id = entry["id"].as_str().unwrap_or_default().to_owned();
            if name == lead {
                leads.insert(id.clone());
            }
            let slot = index.entries.entry(id.clone()).or_insert_with(|| {
                index.order.push(id.clone());
                (entry, Vec::new())
            });
            if seen_song.entry(id).or_default().insert(song_id.clone()) {
                slot.1.push(position);
            }
        }
    }
    for (id, entry) in by_id {
        if !compound.contains(&key(&name_of(&entry).unwrap_or_default()))
            && !index.entries.contains_key(&id)
        {
            index.order.push(id.clone());
            index.entries.insert(id, (entry, Vec::new()));
        }
    }
    for id in &index.order {
        let (entry, positions) = &index.entries[id];
        if entry["coverArt"].as_str().is_none_or(str::is_empty) {
            let titles = positions.iter().map(|&i| titles[i].as_str());
            let name = key(entry["name"].as_str().unwrap_or(""));
            let evidence = photos::evidence(&name, mbid(entry), &titles.collect());
            index.faceless.push((id.clone(), evidence));
        }
    }
    // How many songs there are, and who is only on somebody else's: a guest (#95).
    for (id, (entry, positions)) in &mut index.entries {
        if positions.is_empty() {
            continue;
        }
        entry["songCount"] = json!(positions.len());
        if entry["albumCount"].as_u64().unwrap_or(0) == 0 && !leads.contains(id) {
            entry["guest"] = json!(true);
        }
    }
    index
}

/// The names of a structured credit that the song itself shows, in its artist or as a guest in its
/// title. Downloads may also list who wrote it under a legal name, and that is not a performer.
/// When it shows none of them, all are taken.
fn performers(artist: &str, title: &str, credits: Vec<String>) -> Vec<String> {
    if credits.len() < 2 {
        return credits;
    }
    let known = credits.iter().map(|name| normalized(name)).collect();
    let (_, shown) = credits_known(title, artist, &known);
    let artist = format!(" {} ", normalized(artist));
    let performs = |name: &&String| {
        let name = normalized(name);
        shown.contains(&name) || artist.contains(&format!(" {name} "))
    };
    let performing: Vec<String> = credits.iter().filter(performs).cloned().collect();
    if performing.is_empty() {
        credits
    } else {
        performing
    }
}

fn song_key(raw: &RawValue) -> String {
    serde_json::from_str::<Fields>(raw.get())
        .ok()
        .and_then(|f| f.id)
        .unwrap_or_default()
}

async fn build(
    s: &Server,
    grant: &Credential,
) -> Result<(Vec<Value>, Vec<Box<RawValue>>, HashMap<String, String>)> {
    let answer = match subsonic_answer(s, grant, "getArtists", &[]).await? {
        // «Library not found or empty»: how Navidrome answers for a library with no songs yet.
        Err(Some(70)) => Value::Null,
        answer => answer.map_err(refusal)?,
    };
    let listed: Vec<Value> = answer["artists"]["index"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .flat_map(|g| g["artist"].as_array().cloned().unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    let mut songs = Vec::new();
    let mut seen = HashSet::new();
    let mut offset = 0usize;
    loop {
        let offset_text = offset.to_string();
        let page = subsonic(
            s,
            grant,
            "search3",
            &[
                ("query", " "),
                ("songOffset", &offset_text),
                ("songCount", "500"),
                ("artistCount", "0"),
                ("albumCount", "0"),
            ],
        )
        .await?;
        let batch: Vec<Box<RawValue>> =
            serde_json::from_value(page["searchResult3"]["song"].clone()).unwrap_or_default();
        let before = songs.len();
        let count = batch.len();
        for raw in batch {
            let id = song_key(&raw);
            if !id.is_empty() && seen.insert(id) {
                songs.push(raw);
            }
        }
        offset += count;
        if count < PAGE || songs.len() == before {
            break;
        }
    }
    let mut portraits = HashMap::new();
    let mut offset = 0usize;
    loop {
        let offset_text = offset.to_string();
        let page = subsonic(
            s,
            grant,
            "search3",
            &[
                ("query", " "),
                ("artistOffset", &offset_text),
                ("artistCount", "500"),
                ("songCount", "0"),
                ("albumCount", "0"),
            ],
        )
        .await?;
        let batch = page["searchResult3"]["artist"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for a in &batch {
            if let (Some(id), Some(cover)) = (a["id"].as_str(), a["coverArt"].as_str())
                && !id.is_empty()
                && !cover.is_empty()
            {
                portraits.insert(id.to_owned(), cover.to_owned());
            }
        }
        offset += batch.len();
        if batch.len() < PAGE {
            break;
        }
    }
    Ok((listed, songs, portraits))
}

async fn index(s: &Server, p: &session::Principal, grant: &Credential) -> Result<Arc<Index>> {
    let folders = subsonic(s, grant, "getMusicFolders", &[]).await?;
    let mut ids: Vec<String> = folders["musicFolders"]["musicFolder"]
        .as_array()
        .map(|list| list.iter().map(|f| f["id"].to_string()).collect())
        .unwrap_or_default();
    ids.sort();
    let key: Key = (p.id, ids);
    let lock = s.library.artists.building.get(key.clone());
    let _building = lock.lock().await;
    if let Some(index) = s.library.artists.get(&key) {
        return Ok(index);
    }
    let (listed, songs, portraits) = build(s, grant).await?;
    let cacheable = songs.len() <= CACHEABLE_SONGS;
    let index =
        tokio::task::spawn_blocking(move || Arc::new(artist_index(listed, songs, &portraits)))
            .await
            .map_err(|_| ApiError::busy())?;
    if cacheable {
        s.library.artists.put(key, index.clone());
    }
    Ok(index)
}

/// The artists the library gives each of these songs, by song, and whether the index was not ready
/// in time. It goes on being built, so whoever asks again finds it.
pub(crate) async fn performers_of(
    s: &App,
    p: &session::Principal,
    grant: Credential,
    songs: HashSet<String>,
) -> (HashMap<String, Vec<String>>, bool) {
    let (server, person) = (s.clone(), p.clone());
    let reading = tokio::spawn(async move { index(&server, &person, &grant).await });
    match tokio::time::timeout(PATIENCE, reading).await {
        Ok(Ok(Ok(index))) => (index.credits_of(&songs), false),
        Ok(_) => (HashMap::new(), false),
        Err(_) => (HashMap::new(), true),
    }
}

/// The name of an artist of the library, as the index joins it.
pub(super) async fn name_of(
    s: &Server,
    p: &session::Principal,
    grant: &Credential,
    id: &str,
) -> Result<String> {
    let index = index(s, p, grant).await?;
    let known = index.entries.contains_key(id).then(|| index.key_of(id));
    known.ok_or_else(|| not_found("artist not found"))
}

pub(super) async fn browse(
    s: &App,
    p: &session::Principal,
    grant: &Credential,
    id: Option<String>,
) -> Result<Value> {
    let data = index(s, p, grant).await?;
    let chosen = photos::chosen::of(s, p.id).await?;
    let Some(id) = id else {
        let mark = now_ms();
        let (faces, pending) = photos::find(s, p.id, &data, &chosen, None).await;
        let artists: Vec<Cow<Value>> = data
            .order
            .iter()
            .map(|id| {
                let mut entry = Cow::Borrowed(&data.entries[id].0);
                let theirs = (!chosen.is_empty()).then(|| chosen.get(&data.key_of(id)));
                let found = || faces.get(id).and_then(|f| f.photo.as_ref());
                if let Some(photo) = theirs.flatten().or_else(found) {
                    entry.to_mut()["coverArt"] = json!(photo.cover);
                }
                entry
            })
            .collect();
        let mut list = json!({"index": [{"name": "", "artist": artists}]});
        if pending {
            // `requiemArtistPhotos?since=…` tells the ones found after this.
            list["photosSince"] = json!(mark);
        }
        return Ok(json!({"subsonic-response": {"status": "ok", "artists": list}}));
    };
    let (entry, positions) = data
        .entries
        .get(&id)
        .ok_or_else(|| not_found("artist not found"))?;
    let mut albums = json!([]);
    if !id.starts_with("credit-") {
        let result = subsonic(s, grant, "getArtist", &[("id", &id)]).await?;
        albums = result["artist"]["album"].clone();
        if albums.is_null() {
            albums = json!([]);
        }
    }
    let songs: Vec<&RawValue> = positions.iter().map(|&i| &*data.songs[i]).collect();
    let mut artist = entry.clone();
    let (mut faces, _) = photos::find(s, p.id, &data, &chosen, Some(&id)).await;
    if let Some(photo) = chosen.get(&data.key_of(&id)) {
        artist["coverArt"] = json!(photo.cover);
        artist["photoCredit"] = photo.credit.clone();
        artist["photoChosen"] = json!(true);
    } else if let Some(face) = faces.remove(&id) {
        if let Some(photo) = face.photo {
            artist["coverArt"] = json!(photo.cover);
            artist["photoCredit"] = photo.credit;
        } else if let Some(key) = face.key {
            artist["photoKey"] = json!(key);
        }
    }
    if let Some(map) = artist.as_object_mut() {
        map.insert("album".into(), albums);
        map.insert(
            "song".into(),
            serde_json::to_value(&songs).unwrap_or_default(),
        );
    }
    Ok(json!({"subsonic-response":{"status":"ok","artist":artist}}))
}
