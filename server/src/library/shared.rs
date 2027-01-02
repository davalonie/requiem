//! The songs of shared playlists, in the library of everyone who has the playlist.
//!
//! Navidrome only plays a person the songs of their own library, so a song somebody adds is linked
//! into the others' libraries (the audio stays once on disk, #18) and scanned. Each copy has its
//! own Navidrome id: `shared_songs` says which one each person has.
//!
//! - **Whose song it is** is what Navidrome says, never the playlist: a song is linked only when the
//!   person who added it to this very playlist (`playlist_claims`) has it. Naming somebody else's id
//!   shares nothing, even when its owner shares it in another playlist.
//! - **Repeatable.** The link has a fixed name, so work cut short by a restart is taken up again
//!   without a second copy. Whoever opens a playlist with songs still to come starts it again.
use super::*;
use std::{collections::HashSet, path::Path, time::Duration, time::Instant};

/// After an attempt that left songs out, opening the playlist does not try again before this.
const RETRY: Duration = Duration::from_secs(60);
const SCAN: Duration = Duration::from_secs(120);
/// Songs asked for at once: the most Navidrome gives.
const PAGE: usize = 500;

#[derive(Default)]
struct Work {
    running: bool,
    again: bool,
    not_before: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct Sharing {
    /// One playlist at a time: each one scans.
    turn: tokio::sync::Mutex<()>,
    work: std::sync::Mutex<HashMap<i64, Work>>,
}
impl Sharing {
    fn work(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Work>> {
        self.work.lock().unwrap_or_else(|e| e.into_inner())
    }
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        self.work().values().all(|w| !w.running)
    }
}

/// Bring the songs of a playlist to everyone who has it, in the background. `changed`: the
/// playlist or its people have just changed, so an earlier failure does not make it wait.
pub(crate) fn start(s: &App, playlist: i64, changed: bool) {
    if !s.access.managed {
        return;
    }
    {
        let mut all = s.library.sharing.work();
        let work = all.entry(playlist).or_default();
        if work.running {
            work.again |= changed;
            return;
        }
        if !changed && work.not_before.is_some_and(|t| t > Instant::now()) {
            return;
        }
        work.running = true;
    }
    let s = s.clone();
    tokio::spawn(async move {
        loop {
            let server = s.clone();
            // In its own task, so that not even a panic leaves the playlist marked as running.
            let done = tokio::spawn(async move { settle(&server, playlist).await }).await;
            let complete = match done {
                Ok(Ok(complete)) => complete,
                _ => {
                    eprintln!("the songs of a shared playlist could not be linked");
                    false
                }
            };
            let mut all = s.library.sharing.work();
            let work = all.entry(playlist).or_default();
            if work.again {
                work.again = false;
                continue;
            }
            if complete {
                all.remove(&playlist);
            } else {
                work.running = false;
                work.not_before = Some(Instant::now() + RETRY);
            }
            return;
        }
    });
}

#[derive(Clone)]
struct Person {
    account: i64,
    library: i64,
    root: PathBuf,
}

#[derive(Clone)]
struct Song {
    id: String,
    /// Who added it to this playlist, saying it is theirs. Navidrome decides.
    claims: Vec<i64>,
    /// One of them is known to have it: it is their own, or they were given it before.
    given: bool,
    missing: Vec<Person>,
}

#[derive(Deserialize)]
struct Located {
    path: String,
    #[serde(rename = "libraryId")]
    library_id: i64,
}

/// The songs of a playlist that somebody who has it lacks, and everybody with a library, one of
/// whom each song belongs to.
fn missing(
    c: &rusqlite::Connection,
    music: &Path,
    playlist: i64,
) -> requiem_store::Result<(Vec<Song>, Vec<Person>)> {
    let person = |r: &rusqlite::Row<'_>| {
        Ok(Person {
            account: r.get(0)?,
            library: r.get(1)?,
            root: music.join(r.get::<_, String>(2)?),
        })
    };
    const OWNED: &str = "SELECT a.id,l.navidrome_library_id,a.navidrome_user_id FROM accounts a
         JOIN account_libraries o ON o.account_id=a.id AND o.access='owner'
         JOIN libraries l ON l.id=o.library_id AND l.managed=1";
    let people: Vec<Person> = c
        .prepare_cached(&format!(
            "{OWNED} WHERE a.state='active' AND (a.id=(SELECT account_id FROM playlists WHERE id=?1)
                 OR a.id IN (SELECT account_id FROM playlist_members WHERE playlist_id=?1))"
        ))?
        .query_map([playlist], person)?
        .collect::<rusqlite::Result<_>>()?;
    let ids: Vec<String> = c
        .prepare_cached(
            "SELECT DISTINCT r.source_id FROM playlist_entries e JOIN track_reports r ON r.id=e.report_id
             WHERE e.playlist_id=? AND r.source='navidrome'",
        )?
        .query_map([playlist], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut have = c.prepare_cached("SELECT account_id FROM shared_songs WHERE source_id=?")?;
    let mut claimed = c.prepare_cached(
        "SELECT account_id FROM playlist_claims WHERE playlist_id=? AND source_id=?",
    )?;
    let mut out = Vec::new();
    for id in ids {
        let have: HashSet<i64> = have
            .query_map([&id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let missing: Vec<Person> = people
            .iter()
            .filter(|p| !have.contains(&p.account))
            .cloned()
            .collect();
        if missing.is_empty() {
            continue;
        }
        let claims: Vec<i64> = claimed
            .query_map(rusqlite::params![playlist, id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if claims.is_empty() {
            continue; // Nobody who has the playlist could add it.
        }
        out.push(Song {
            given: claims.iter().any(|who| have.contains(who)),
            id,
            claims,
            missing,
        });
    }
    let everybody = c
        .prepare_cached(OWNED)?
        .query_map([], person)?
        .collect::<rusqlite::Result<_>>()?;
    Ok((out, everybody))
}

async fn locate(s: &Server, id: &str) -> Result<Located> {
    let token = crate::access::admin::technical(s).await?;
    crate::access::navidrome::call(
        s,
        reqwest::Method::GET,
        &format!("api/song/{id}"),
        crate::access::navidrome::Auth::Bearer(&token),
        None,
    )
    .await
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|_| unavailable("the song's file is not available"))
}

/// The id of a stored file in one person's library, by the file itself: tags only narrow the
/// search. Every match is looked at, because half a library may answer to «Intro».
async fn own_id(
    s: &Server,
    who: &Credential,
    person: &Person,
    tags: &Tags,
    file: files::FileId,
) -> Result<Option<String>> {
    let library = person.library.to_string();
    let mut seen = HashSet::new();
    let mut offset = 0;
    loop {
        let (from, most) = (offset.to_string(), PAGE.to_string());
        let found = subsonic(
            s,
            who,
            "search3",
            &[
                ("query", &tags.title),
                ("musicFolderId", &library),
                ("songOffset", &from),
                ("songCount", &most),
                ("artistCount", "0"),
                ("albumCount", "0"),
            ],
        )
        .await?;
        let page = found["searchResult3"]["song"].as_array();
        let page = page.map(Vec::as_slice).unwrap_or_default();
        let before = seen.len();
        for song in page {
            let Some(id) = song["id"].as_str() else {
                continue;
            };
            if !seen.insert(id.to_owned())
                || Tags::of(song).as_ref() != Some(tags)
                || !crate::catalog::valid_source_id(id)
            {
                continue;
            }
            // One that left meanwhile is not it.
            let Ok(at) = locate(s, id).await else {
                continue;
            };
            if at.library_id != person.library {
                continue;
            }
            let root = person.root.clone();
            if blocking(move || Ok(files::file_id(&root, &at.path).ok())).await? == Some(file) {
                return Ok(Some(id.to_owned()));
            }
        }
        offset += page.len();
        if page.len() < PAGE || seen.len() == before {
            return Ok(None);
        }
    }
}

async fn remember(s: &Server, rows: Vec<(String, i64, String)>) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    s.store
        .facts
        .write(move |c| {
            let mut q = c.prepare_cached(
                "INSERT INTO shared_songs(source_id,account_id,own_id) VALUES(?,?,?)
                 ON CONFLICT DO UPDATE SET own_id=excluded.own_id",
            )?;
            for row in rows {
                q.execute(row)?;
            }
            Ok(())
        })?
        .await?;
    Ok(())
}

/// What Navidrome says of a song, the same for every link of its file.
#[derive(Clone, PartialEq)]
struct Tags {
    title: String,
    artist: Option<String>,
}
impl Tags {
    fn of(song: &Value) -> Option<Self> {
        Some(Self {
            title: song["title"].as_str()?.to_owned(),
            artist: song["artist"].as_str().map(str::to_owned),
        })
    }
}

struct Linked {
    source: String,
    tags: Tags,
    file: files::FileId,
    person: Person,
}

/// Link what is missing. Whether every song ended up in every library.
async fn settle(s: &App, playlist: i64) -> Result<bool> {
    let _turn = s.library.sharing.turn.lock().await;
    let music = s.config.music.clone();
    let (songs, everybody) = s
        .store
        .facts
        .read(move |c| missing(c, &music, playlist))?
        .await?;
    if songs.is_empty() {
        return Ok(true);
    }
    let who = crate::access::admin::technical_grant(s).await?;
    let music = s.config.music.clone();
    let mut stored = blocking(move || files::store_index(&music)).await?;
    let (mut complete, mut linked, mut targets) = (true, Vec::new(), Vec::new());
    for song in songs {
        // One song that cannot be shared (its file is gone) does not keep back the rest.
        let one = share(
            s,
            &who,
            (playlist, &everybody),
            &song,
            &mut stored,
            &mut linked,
            &mut targets,
        )
        .await;
        complete &= one.is_ok();
    }
    if linked.is_empty() {
        return Ok(complete);
    }
    targets.sort();
    targets.dedup();
    // Only links were added, so a full scan is safe when the targeted one was not enough.
    for targets in [targets, Vec::new()] {
        scan::settle_as(s, &who, &targets, SCAN).await;
        let mut left = Vec::new();
        let mut rows = Vec::new();
        for l in linked {
            match own_id(s, &who, &l.person, &l.tags, l.file).await {
                Ok(Some(id)) => rows.push((l.source, l.person.account, id)),
                _ => left.push(l),
            }
        }
        remember(s, rows).await?;
        linked = left;
        if linked.is_empty() {
            break;
        }
    }
    Ok(complete && linked.is_empty())
}

/// Write down which video a linked song came from, as for the person's own: if the file is ever
/// lost, it can come back (#101).
async fn keep_source(s: &Server, account: i64, stored: &str, path: String) -> Result<()> {
    let Some((video, _)) = stored
        .strip_prefix("youtube-")
        .and_then(|name| name.rsplit_once('.'))
    else {
        return Ok(());
    };
    let source = format!("youtube:{video}");
    s.store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO publication_intents(library_id,source,path,created_at_ms)
                 SELECT library_id,?,?,? FROM account_libraries WHERE account_id=? AND access='owner'
                 ON CONFLICT DO NOTHING",
                params![source, path, now_ms(), account],
            )?;
            Ok(())
        })?
        .await?;
    Ok(())
}

async fn share(
    s: &Server,
    who: &Credential,
    (playlist, everybody): (i64, &[Person]),
    song: &Song,
    stored: &mut HashMap<files::FileId, String>,
    linked: &mut Vec<Linked>,
    targets: &mut Vec<String>,
) -> Result<()> {
    let at = locate(s, &song.id).await?;
    let owner = everybody.iter().find(|p| p.library == at.library_id);
    let Some(from) = owner.filter(|p| song.given || song.claims.contains(&p.account)) else {
        // Nobody who added it has it: forget who said so.
        let id = song.id.clone();
        s.store
            .facts
            .write(move |c| {
                Ok(c.execute(
                    "DELETE FROM playlist_claims WHERE playlist_id=? AND source_id=?",
                    rusqlite::params![playlist, id],
                )?)
            })?
            .await?;
        return Err(not_found("song not found"));
    };
    let found = subsonic(s, who, "getSong", &[("id", &song.id)]).await?;
    let tags = Tags::of(&found["song"]).ok_or_else(|| not_found("song not found"))?;
    let credit = tags.artist.as_deref().unwrap_or("Unknown");
    let (root, path) = (from.root.clone(), at.path.clone());
    let file = blocking(move || files::file_id(&root, &path)).await?;
    remember(s, vec![(song.id.clone(), from.account, song.id.clone())]).await?;
    let mut rows = Vec::new();
    for person in song.missing.iter().filter(|p| p.account != from.account) {
        if let Some(id) = own_id(s, who, person, &tags, file).await? {
            rows.push((song.id.clone(), person.account, id));
            continue;
        }
        let known = stored.get(&file).cloned();
        let (music, from, path, to) = (
            s.config.music.clone(),
            from.root.clone(),
            at.path.clone(),
            person.root.clone(),
        );
        let artist = files::sanitize(credit);
        let stem = files::sanitize(&format!("{credit} - {}", tags.title));
        let folder = to.join(&artist);
        let (name, path) = blocking(move || {
            let name = match known {
                Some(name) => name,
                None => files::adopt(&music, &from, &path)?,
            };
            let path = files::link_shared(&music, &to, &name, &artist, &stem)?;
            Ok((name, path))
        })
        .await?;
        keep_source(s, person.account, &name, path).await?;
        stored.insert(file, name);
        targets.extend(scan::scan_target(person.library, &person.root, &folder));
        linked.push(Linked {
            source: song.id.clone(),
            tags: tags.clone(),
            file,
            person: person.clone(),
        });
    }
    remember(s, rows).await
}
