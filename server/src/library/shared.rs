//! The songs of shared playlists, in the library of everyone who has the playlist.
//!
//! Navidrome only plays a person the songs of their own library, so a song somebody adds is linked
//! into the others' libraries (the audio stays once on disk, #18) and scanned. Each copy has its
//! own Navidrome id: `shared_songs` says which one each person has.
//!
//! - **Whose song it is** is what Navidrome says, never the playlist: a song is linked only when it
//!   is in the library of the person who added it, so naming somebody else's id shares nothing.
//! - **Repeatable.** The link has a fixed name, so work cut short by a restart is taken up again
//!   without a second copy. Whoever opens a playlist with songs still to come starts it again.
use super::*;
use std::{collections::HashSet, path::Path, time::Duration, time::Instant};

/// After an attempt that left songs out, opening the playlist does not try again before this.
const RETRY: Duration = Duration::from_secs(60);
const SCAN: Duration = Duration::from_secs(120);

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
    /// Who says the song is theirs. Navidrome decides.
    claims: Vec<Person>,
    missing: Vec<Person>,
}

#[derive(Deserialize)]
struct Located {
    path: String,
    #[serde(rename = "libraryId")]
    library_id: i64,
}

/// The songs of a playlist that somebody who has it lacks.
fn missing(
    c: &rusqlite::Connection,
    music: &Path,
    playlist: i64,
) -> requiem_store::Result<Vec<Song>> {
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
    let mut claimed = c.prepare_cached(&format!(
        "{OWNED} JOIN shared_songs h ON h.account_id=a.id AND h.own_id=h.source_id WHERE h.source_id=?"
    ))?;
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
        let claims = claimed
            .query_map([&id], person)?
            .collect::<rusqlite::Result<_>>()?;
        out.push(Song {
            id,
            claims,
            missing,
        });
    }
    Ok(out)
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

/// The id of a stored file in one person's library, by the file itself: tags only narrow the search.
async fn own_id(
    s: &Server,
    who: &Credential,
    person: &Person,
    title: &str,
    file: files::FileId,
) -> Result<Option<String>> {
    let library = person.library.to_string();
    let found = subsonic(
        s,
        who,
        "search3",
        &[
            ("query", title),
            ("musicFolderId", &library),
            ("songCount", "100"),
            ("artistCount", "0"),
            ("albumCount", "0"),
        ],
    )
    .await?;
    for song in found["searchResult3"]["song"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let (Some(id), Some(name)) = (song["id"].as_str(), song["title"].as_str()) else {
            continue;
        };
        if name != title || !crate::catalog::valid_source_id(id) {
            continue;
        }
        let at = locate(s, id).await?;
        if at.library_id != person.library {
            continue;
        }
        let root = person.root.clone();
        if blocking(move || Ok(files::file_id(&root, &at.path).ok())).await? == Some(file) {
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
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

struct Linked {
    source: String,
    title: String,
    file: files::FileId,
    person: Person,
}

/// Link what is missing. Whether every song ended up in every library.
async fn settle(s: &App, playlist: i64) -> Result<bool> {
    let _turn = s.library.sharing.turn.lock().await;
    let music = s.config.music.clone();
    let songs = s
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
        let one = share(s, &who, &song, &mut stored, &mut linked, &mut targets).await;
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
            match own_id(s, &who, &l.person, &l.title, l.file).await {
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

async fn share(
    s: &Server,
    who: &Credential,
    song: &Song,
    stored: &mut HashMap<files::FileId, String>,
    linked: &mut Vec<Linked>,
    targets: &mut Vec<String>,
) -> Result<()> {
    let at = locate(s, &song.id).await?;
    let Some(from) = song.claims.iter().find(|p| p.library == at.library_id) else {
        // Nobody who added it has it: forget who said so.
        let id = song.id.clone();
        s.store
            .facts
            .write(move |c| {
                Ok(c.execute(
                    "DELETE FROM shared_songs WHERE source_id=?1 AND own_id=?1",
                    [id],
                )?)
            })?
            .await?;
        return Err(not_found("song not found"));
    };
    let found = subsonic(s, who, "getSong", &[("id", &song.id)]).await?;
    let title = found["song"]["title"]
        .as_str()
        .ok_or_else(|| not_found("song not found"))?
        .to_owned();
    let credit = found["song"]["artist"].as_str().unwrap_or("Unknown");
    let (root, path) = (from.root.clone(), at.path.clone());
    let file = blocking(move || files::file_id(&root, &path)).await?;
    let mut rows = Vec::new();
    for person in &song.missing {
        if let Some(id) = own_id(s, who, person, &title, file).await? {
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
        let stem = files::sanitize(&format!("{credit} - {title}"));
        let folder = to.join(&artist);
        let name = blocking(move || {
            let name = match known {
                Some(name) => name,
                None => files::adopt(&music, &from, &path)?,
            };
            files::link_shared(&music, &to, &name, &artist, &stem)?;
            Ok(name)
        })
        .await?;
        stored.insert(file, name);
        targets.extend(scan::scan_target(person.library, &person.root, &folder));
        linked.push(Linked {
            source: song.id.clone(),
            title: title.clone(),
            file,
            person: person.clone(),
        });
    }
    remember(s, rows).await
}
