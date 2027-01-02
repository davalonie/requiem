//! `requiemArtists` and `requiemArtist`: the artist index as the person sees their library (#78).
//!
//! Port of 0.X `services/library_artists.py`. Navidrome lists artists by album artist and keeps
//! old joint credits («A, B») as one artist; this index gives each performer their page. 0.X split
//! only on commas; «A & B» is split too when it is two artists, and a duo stays one (#97).
//!
//! Memory: the index of one account holds its library's songs as raw JSON, so it is cached for
//! 60 s, for at most four accounts, and never for a library above 10,000 songs. Concurrent
//! requests of one account build it once.
use super::*;
use crate::home::Heard;
use requiem_engine::text::{credits_known, featuring, normalized, people};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use unicode_normalization::UnicodeNormalization;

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
    /// Also the joint names («A & B») that `order` leaves out: a link to one still opens its page.
    entries: HashMap<String, (Value, Vec<usize>)>,
    songs: Vec<Box<RawValue>>,
    /// The joint names in Navidrome whose albums are of this artist too.
    joined: HashMap<String, Vec<String>>,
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

    /// How many albums an artist has, and the joint names some are under.
    #[cfg(test)]
    pub(super) fn albums_of(&self, id: &str) -> (u64, Vec<String>) {
        let count = self.entries[id].0["albumCount"].as_u64().unwrap_or(0);
        (count, self.joined.get(id).cloned().unwrap_or_default())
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

/// [`key`] without accents, as Navidrome joins the names of an artist.
pub(super) fn plain(name: &str) -> String {
    let bare = name
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c));
    key(&bare.collect::<String>())
}

/// The names with «&», «y» or the like that YouTube Music credits as one artist with a page of
/// their own: duos.
pub(super) async fn credited_as_one(s: &Server) -> HashSet<String> {
    let read = s.store.facts.read(|c| {
        let mut q = c.prepare_cached(
            "SELECT DISTINCT name FROM video_artists WHERE channel_id IS NOT NULL AND
             (name LIKE '%&%' OR name LIKE '% y %' OR name LIKE '% and %' OR name LIKE '% x %')",
        )?;
        let names = q.query_map([], |r| Ok(plain(&r.get::<_, String>(0)?)))?;
        names
            .collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(Into::into)
    });
    match read {
        Ok(read) => read.await.unwrap_or_default(),
        Err(_) => HashSet::new(),
    }
}

/// Who the song credits, one by one: its structured list, or its text.
fn credited(song: &Fields) -> Vec<String> {
    let artist = song.artist.as_deref().unwrap_or("");
    let listed: Vec<String> = names(&song.artists)
        .filter_map(|a| Some(a.name.as_deref()?.trim().to_owned()))
        .collect();
    let listed = performers(artist, song.title.as_deref().unwrap_or(""), listed);
    let texts = if listed.len() > 1 {
        listed
    } else {
        artist.split(',').map(str::to_owned).collect()
    };
    let each = texts.iter().flat_map(|name| featuring(name));
    each.filter(|n| !n.is_empty()).map(str::to_owned).collect()
}

/// The album artists that are several people, and who they are: some song of theirs credits each
/// one apart, and no song is signed with the whole name. In doubt the name stays as it is. `signs`
/// starts with the known duos and ends with every name that signs a song.
fn joint_names(songs: &[Song], signs: &mut HashSet<String>) -> HashMap<String, Vec<String>> {
    for song in songs {
        let artist = song.f.artist.as_deref().unwrap_or("").trim();
        let listed: Vec<&str> = names(&song.f.artists)
            .filter_map(|a| a.name.as_deref())
            .collect();
        // With a list, the text of the song is only how it is shown.
        if listed.len() < 2 || listed.iter().any(|n| key(n) == key(artist)) {
            signs.insert(plain(artist));
            let parts = artist.split(',').flat_map(featuring);
            signs.extend(parts.map(plain));
        }
        signs.extend(listed.into_iter().flat_map(featuring).map(plain));
    }
    let mut joint = HashMap::new();
    for song in songs {
        let owners = names(&song.f.album_artists).filter_map(|a| a.name.as_deref());
        for owner in owners.chain(song.f.album_artist.as_deref()) {
            for part in featuring(owner) {
                for name in [part].into_iter().chain(part.split(',')) {
                    let name = plain(name);
                    if name.is_empty() || signs.contains(&name) || joint.contains_key(&name) {
                        continue;
                    }
                    if let Some(who) = people(&name, &credited(&song.f)).filter(|w| w.len() > 1) {
                        joint.insert(name, who);
                    }
                }
            }
        }
    }
    joint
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
    mut signs: HashSet<String>,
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
    let joint = joint_names(&songs, &mut signs);
    let mut compound: HashSet<String> = HashSet::new();
    let split_one = |name: &str, compound: &mut HashSet<String>| -> Vec<String> {
        if let Some(people) = joint.get(&plain(name)) {
            compound.insert(key(name));
            return people.clone();
        }
        if !name.contains(',') || individuals.contains(&key(name)) {
            return vec![name.to_owned()];
        }
        let parts: Vec<String> = name.split(',').map(|p| p.trim().to_owned()).collect();
        if parts.iter().all(|p| !p.is_empty()) && parts.iter().any(|p| known.contains(&key(p))) {
            compound.insert(key(name));
            let each = parts.into_iter();
            return each
                .flat_map(|p| joint.get(&plain(&p)).cloned().unwrap_or_else(|| vec![p]))
                .collect();
        }
        vec![name.to_owned()]
    };
    let split = |name: &str, compound: &mut HashSet<String>| -> Vec<String> {
        let parts = featuring(name);
        if parts.len() > 1 {
            compound.insert(key(name));
        }
        let each = parts.iter();
        each.flat_map(|part| split_one(part, compound)).collect()
    };
    let apart = |names: &[String]| -> Vec<String> {
        let each = names.iter().flat_map(|name| featuring(name));
        each.map(str::to_owned).collect()
    };
    let entry_of = |display: &str, song_ids: &HashMap<String, String>| -> Value {
        let name = key(display);
        let ids = name_ids.get(&name);
        let ident = song_ids.get(&name).cloned().or_else(|| {
            ids.filter(|s| s.len() == 1)
                .and_then(|s| s.iter().next().cloned())
        });
        if let Some(id) = ident {
            if let Some(&at) = by_id_pos.get(&id) {
                return by_id[at].1.clone();
            }
            let mut e = json!({"id": id, "name": display, "albumCount": 0});
            if let Some(cover) = portraits.get(&id).filter(|c| !c.is_empty()) {
                e["coverArt"] = json!(cover);
            }
            return e;
        }
        let listed = by_name
            .get(&name)
            .filter(|_| ids.is_none_or(|s| s.len() <= 1));
        listed.cloned().unwrap_or_else(|| {
            let digest: String = Sha256::digest(name.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            json!({"id": format!("credit-{digest}"), "name": display, "albumCount": 0})
        })
    };
    let mut left_out: HashMap<String, (Value, Vec<usize>)> = HashMap::new();
    let mut index = Index {
        order: Vec::new(),
        joined: HashMap::new(),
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
            [] => featuring(&artist)[0].to_owned(),
            [first, ..] => featuring(first)[0].to_owned(),
        };
        let lead = key(&lead);
        let album_artist = song
            .f
            .album_artist
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_owned();
        let owners = if !owners.is_empty() {
            owners
        } else if !album_artist.is_empty() {
            vec![album_artist]
        } else if !credits.is_empty() {
            credits.clone()
        } else {
            vec![artist.clone()]
        };
        // A duo keeps its album also when a song of it credits each of the two.
        let several = credits.len() > 1
            && owners.iter().all(|n| key(n) == key(&artist))
            && (artist.contains(',') || !signs.contains(&plain(&artist)));
        // Who owns the album, and the joint names that are not anybody.
        let mut chosen: Vec<String> = Vec::new();
        let mut joints: Vec<(String, Vec<String>)> = Vec::new();
        for owner in owners {
            let parts = match several {
                true => credits.clone(),
                false => vec![owner.clone()],
            };
            let parts: Vec<String> = parts.iter().flat_map(|n| split(n, &mut compound)).collect();
            chosen.extend(parts.iter().cloned());
            if parts.iter().all(|n| key(n) != key(&owner)) {
                joints.push((owner, parts));
            }
        }
        // Whoever performs on somebody else's album has a page too. 0.X left them without one.
        chosen.extend(match credits.as_slice() {
            [] | [_] if artist.contains(',') => {
                let parts = split(&artist, &mut compound);
                if parts.len() > 1 { parts } else { Vec::new() }
            }
            [] => apart(std::slice::from_ref(&artist)),
            _ => apart(&credits),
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
        let mut theirs: HashMap<String, String> = HashMap::new();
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
            let entry = entry_of(&display, &song_ids);
            let id = entry["id"].as_str().unwrap_or_default().to_owned();
            if name == lead {
                leads.insert(id.clone());
            }
            theirs.insert(name, id.clone());
            let slot = index.entries.entry(id.clone()).or_insert_with(|| {
                index.order.push(id.clone());
                (entry, Vec::new())
            });
            if seen_song.entry(id).or_default().insert(song_id.clone()) {
                slot.1.push(position);
            }
        }
        for (name, parts) in joints {
            let entry = entry_of(&name, &song_ids);
            let id = entry["id"].as_str().unwrap_or_default().to_owned();
            for part in parts.iter().filter_map(|part| theirs.get(&key(part))) {
                let albums = index.joined.entry(part.clone()).or_default();
                if by_id_pos.contains_key(&id) && !albums.contains(&id) {
                    albums.push(id.clone());
                }
            }
            let slot = left_out.entry(id).or_insert_with(|| (entry, Vec::new()));
            if slot.1.last() != Some(&position) {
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
    left_out.retain(|id, _| !index.entries.contains_key(id));
    for (id, joints) in &mut index.joined {
        joints.retain(|joint| left_out.contains_key(joint));
        let count = |entry: &Value| entry["albumCount"].as_u64().unwrap_or(0);
        let more: u64 = joints.iter().map(|joint| count(&left_out[joint].0)).sum();
        if let Some((entry, _)) = index.entries.get_mut(id).filter(|_| more > 0) {
            entry["albumCount"] = json!(count(entry) + more);
        }
    }
    index.joined.retain(|_, joints| !joints.is_empty());
    for id in &index.order {
        let (entry, positions) = &index.entries[id];
        if entry["coverArt"].as_str().is_none_or(str::is_empty) {
            let titles = positions.iter().map(|&i| titles[i].as_str());
            let name = key(entry["name"].as_str().unwrap_or(""));
            let evidence = photos::evidence(&name, mbid(entry), &titles.collect());
            index.faceless.push((id.clone(), evidence));
        }
    }
    index.entries.extend(left_out);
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
    let duos = credited_as_one(s).await;
    let cacheable = songs.len() <= CACHEABLE_SONGS;
    let index = tokio::task::spawn_blocking(move || {
        Arc::new(artist_index(listed, songs, &portraits, duos))
    })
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
    for joint in data.joined.get(&id).into_iter().flatten() {
        // Gone since the index was read, it has no albums to add.
        let Ok(result) = subsonic_answer(s, grant, "getArtist", &[("id", joint)]).await? else {
            continue;
        };
        let theirs = result["artist"]["album"].as_array().into_iter().flatten();
        for album in theirs {
            let albums = albums.as_array_mut().ok_or_else(ApiError::busy)?;
            if albums.iter().all(|a| a["id"] != album["id"]) {
                albums.push(album.clone());
            }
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
