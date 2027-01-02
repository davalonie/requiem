//! The shared song store (#18) and removal from a library (#78), anchored to open directories.
//!
//! Each song is kept once in `<music>/.store`, outside every Navidrome library, named after where
//! it came from. A library holds a hard link to it for each song its person saved. Removing a song
//! removes that link; the stored copy goes when no library links it any more.
//!
//! Never resolve symlinks, guess a file by tags or fall back to another library. Every path is
//! walked from `/` one component at a time with `O_NOFOLLOW`, and every final operation is
//! relative to the directory it checked.
use super::*;
use axum::extract::Path as UrlPath;
use rustix::fs::{AtFlags, Mode, OFlags};
use std::{
    io,
    os::fd::{AsFd, OwnedFd},
    path::{Component, Path},
    time::Duration,
};

pub(crate) const STORE: &str = ".store";

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid music path")
}

/// Open `path` (absolute, no `..`) without following any symlink; optionally create missing
/// folders, private to the server's user as in 0.X.
pub(crate) fn directory(path: &Path, create: bool) -> io::Result<OwnedFd> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(invalid_path());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut fd = rustix::fs::open("/", flags, Mode::empty())?;
    for part in path.components().skip(1) {
        let Component::Normal(name) = part else {
            return Err(invalid_path());
        };
        if create {
            match rustix::fs::mkdirat(&fd, name, Mode::from_raw_mode(0o700)) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(e) => return Err(e.into()),
            }
        }
        fd = rustix::fs::openat(&fd, name, flags, Mode::empty())?;
    }
    Ok(fd)
}

/// A file named by Navidrome, as a path inside `root`: relative, or absolute under it.
pub(crate) fn relative_file(root: &Path, reported: &str) -> io::Result<std::path::PathBuf> {
    if reported.is_empty() || reported.contains('\0') {
        return Err(invalid_path());
    }
    let p = Path::new(reported);
    let rel = if p.is_absolute() {
        p.strip_prefix(root).map_err(|_| invalid_path())?
    } else {
        p
    };
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) || rel.file_name().is_none() {
        return Err(invalid_path());
    }
    Ok(rel.to_path_buf())
}

fn stat_at(dir: impl AsFd, name: &str) -> io::Result<rustix::fs::Stat> {
    Ok(rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?)
}
fn is_regular(st: &rustix::fs::Stat) -> bool {
    rustix::fs::FileType::from_raw_mode(st.st_mode) == rustix::fs::FileType::RegularFile
}

fn entries(dir: &OwnedFd) -> io::Result<Vec<String>> {
    let mut list = Vec::new();
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != "." && name != ".." {
            list.push(name);
        }
    }
    Ok(list)
}

/// The store entry a hard-linked library file belongs to. A file linked anywhere else is not ours.
fn stored_name(store: &OwnedFd, st: &rustix::fs::Stat) -> io::Result<Option<String>> {
    for name in entries(store)? {
        let other = stat_at(store, &name)?;
        if (other.st_dev, other.st_ino) == (st.st_dev, st.st_ino) && is_regular(&other) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

pub(crate) enum Removal {
    Removed(std::path::PathBuf),
    /// Another library has the song too (#44).
    Shared,
}

/// Remove a song from one library; its stored copy goes when no library links it any more.
///
/// A song another library also has is not removed: Navidrome (0.65 and earlier) would take that
/// library's copy for the removed one and give it the removed song's id, so its playlists,
/// favourites and ratings would lose it. Until navidrome/navidrome#6587 or an equivalent fix is
/// verified with both removal orders, only songs nobody else has go (#44).
pub(crate) fn unlink_music(music: &Path, root: &Path, reported: &str) -> io::Result<Removal> {
    let rel = relative_file(root, reported)?;
    let name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid_path)?;
    let folder = directory(&root.join(rel.parent().unwrap_or(Path::new(""))), false)?;
    let st = stat_at(&folder, name)?;
    if !is_regular(&st) {
        return Err(invalid_path());
    }
    let store = match directory(&music.join(STORE), false) {
        Ok(fd) => Some(fd),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let stored = if st.st_nlink == 1 {
        None
    } else {
        let found = match &store {
            Some(fd) => stored_name(fd, &st)?,
            None => None,
        };
        Some(found.ok_or_else(invalid_path)?)
    };
    if stored.is_some() && st.st_nlink > 2 {
        return Ok(Removal::Shared);
    }
    // unlinkat never follows the final component, including a concurrent swap.
    rustix::fs::unlinkat(&folder, name, AtFlags::empty())?;
    if let (Some(stored), Some(store)) = (stored, &store) {
        release(store, &stored, Some(&st))?;
    }
    Ok(Removal::Removed(root.join(rel)))
}

/// Drop a stored copy no library links. A library linking it meanwhile keeps the audio: a hard
/// link holds the data, and its file simply stops being a store link.
fn release(store: &OwnedFd, name: &str, st: Option<&rustix::fs::Stat>) -> io::Result<()> {
    let now = match stat_at(store, name) {
        Ok(now) => now,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if now.st_nlink == 1 && st.is_none_or(|st| (now.st_dev, now.st_ino) == (st.st_dev, st.st_ino)) {
        rustix::fs::unlinkat(store, name, AtFlags::empty())?;
    }
    Ok(())
}

/// At start, before any request: stored copies no library links (a save stopped between storing
/// and linking) and unfinished `.import-*` files. Returns how many were removed.
pub(crate) fn sweep_store(music: &Path) -> io::Result<usize> {
    let store = match directory(&music.join(STORE), false) {
        Ok(fd) => fd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for name in entries(&store)? {
        let st = stat_at(&store, &name)?;
        if name.starts_with(".import-") || (is_regular(&st) && st.st_nlink == 1) {
            rustix::fs::unlinkat(&store, name.as_str(), AtFlags::empty())?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Whether a recorded publication is still in the library, without following links or opening it.
pub(crate) fn private_file_exists(root: &Path, reported: &str) -> io::Result<bool> {
    let rel = relative_file(root, reported)?;
    let name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid_path)?;
    let folder = match directory(&root.join(rel.parent().unwrap_or(Path::new(""))), false) {
        Ok(fd) => fd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match stat_at(&folder, name) {
        Ok(st) => Ok(is_regular(&st)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The stored copy's name: a YouTube video keeps its id; anything else a fingerprint of its id.
pub(crate) fn store_key(origin: &str, ident: &str) -> String {
    use sha2::{Digest, Sha256};
    if origin == "youtube" && ident.len() == 11 && crate::catalog::valid_source_id(ident) {
        return format!("youtube-{ident}");
    }
    let hex: String = Sha256::digest(ident.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{origin}-{}", &hex[..40])
}

fn valid_key(key: &str) -> bool {
    let Some((origin, rest)) = key.split_once('-') else {
        return false;
    };
    matches!(origin, "youtube" | "http" | "upload")
        && (1..=64).contains(&rest.len())
        && crate::catalog::valid_source_id(rest)
}
fn valid_suffix(suffix: &str) -> bool {
    (2..=5).contains(&suffix.len())
        && suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn find_stored(store: &OwnedFd, key: &str) -> io::Result<Option<String>> {
    for name in entries(store)? {
        if let Some((stem, suffix)) = name.split_once('.')
            && stem == key
            && valid_suffix(suffix)
            && is_regular(&stat_at(store, &name)?)
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Whether a song is already in the store, saved by anyone.
pub(crate) fn stored(music: &Path, key: &str) -> io::Result<Option<String>> {
    if !valid_key(key) {
        return Err(invalid_path());
    }
    match directory(&music.join(STORE), false) {
        Ok(store) => find_stored(&store, key),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Put a staged, tagged file in the store under `key`, unless a copy is already there, and return
/// the stored name and whether this call created it. A partly written copy stays hidden as
/// `.import-*` until it is linked under its final name; a copy stored meanwhile by another library
/// is kept, never replaced.
pub(crate) fn store_copy(music: &Path, staged: &Path, key: &str) -> io::Result<(String, bool)> {
    let suffix = staged
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !valid_key(key) || !valid_suffix(&suffix) {
        return Err(invalid_path());
    }
    let store = directory(&music.join(STORE), true)?;
    if let Some(name) = find_stored(&store, key)? {
        return Ok((name, false));
    }
    let name = format!("{key}.{suffix}");
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("no randomness"))?;
    let temp = format!(
        ".import-{}",
        random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let out = rustix::fs::openat(
        &store,
        temp.as_str(),
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?;
    let result = (|| -> io::Result<bool> {
        let mut dst = std::fs::File::from(out);
        let mut src = std::fs::File::open(staged)?;
        io::copy(&mut src, &mut dst)?;
        dst.sync_all()?;
        let created = match rustix::fs::linkat(
            &store,
            temp.as_str(),
            &store,
            name.as_str(),
            AtFlags::empty(),
        ) {
            Ok(()) => true,
            Err(rustix::io::Errno::EXIST) => false,
            Err(e) => return Err(e.into()),
        };
        rustix::fs::fsync(&store)?;
        Ok(created)
    })();
    let _ = rustix::fs::unlinkat(&store, temp.as_str(), AtFlags::empty());
    Ok((name, result?))
}

/// A unique file name for a song in `artist`'s folder: older saves are never overwritten.
pub(crate) fn library_name(stem: &str, stored: &str) -> io::Result<String> {
    let stem: String = stem.chars().take(180).collect();
    let suffix = stored.rsplit_once('.').map(|(_, s)| s).unwrap_or("");
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("no randomness"))?;
    let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{stem} [{hex}].{suffix}"))
}

/// The folder and name of a song that comes back to `path`. The provider may give another format now.
pub(crate) fn same_name(path: &str, stored: &str) -> io::Result<(String, String)> {
    let (folder, name) = path.rsplit_once('/').ok_or_else(invalid_path)?;
    let suffix = stored.rsplit_once('.').ok_or_else(invalid_path)?.1;
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    Ok((folder.to_owned(), format!("{stem}.{suffix}")))
}

fn plain_name(text: &str) -> bool {
    !text.is_empty() && text != "." && text != ".." && !text.contains('/') && !text.contains('\0')
}

/// Link a stored copy into `<root>/<artist>/<name>`; `artist` may be a folder inside another. The
/// library root must already exist: no arbitrary host tree is ever created.
pub(crate) fn link(
    music: &Path,
    root: &Path,
    stored: &str,
    artist: &str,
    name: &str,
) -> io::Result<()> {
    if !artist.split('/').all(plain_name) || !plain_name(name) {
        return Err(invalid_path());
    }
    drop(directory(root, false)?);
    let store = directory(&music.join(STORE), false)?;
    let folder = directory(&root.join(artist), true)?;
    rustix::fs::linkat(&store, stored, &folder, name, AtFlags::empty())?;
    rustix::fs::fsync(&folder)?;
    Ok(())
}

/// What makes two names the same file: device and inode.
pub(crate) type FileId = (u64, u64);

#[allow(clippy::unnecessary_cast)] // On a Mac, where the labs of the iPhone run, it is an i32.
fn id_of(st: &rustix::fs::Stat) -> FileId {
    (st.st_dev as u64, st.st_ino)
}

/// The folder and name of a library file, checked to be a regular one.
fn regular(root: &Path, reported: &str) -> io::Result<(OwnedFd, String, rustix::fs::Stat)> {
    let rel = relative_file(root, reported)?;
    let name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid_path)?
        .to_owned();
    let folder = directory(&root.join(rel.parent().unwrap_or(Path::new(""))), false)?;
    let st = stat_at(&folder, &name)?;
    if !is_regular(&st) {
        return Err(invalid_path());
    }
    Ok((folder, name, st))
}

pub(crate) fn file_id(root: &Path, reported: &str) -> io::Result<FileId> {
    Ok(id_of(&regular(root, reported)?.2))
}

/// Every stored copy by its file.
pub(crate) fn store_index(music: &Path) -> io::Result<std::collections::HashMap<FileId, String>> {
    let store = directory(&music.join(STORE), true)?;
    let mut index = std::collections::HashMap::new();
    for name in entries(&store)? {
        // A removal may take one away meanwhile.
        if let Ok(st) = stat_at(&store, &name)
            && is_regular(&st)
            && !name.starts_with('.')
        {
            index.insert(id_of(&st), name);
        }
    }
    Ok(index)
}

/// Give a library file that is not in the store (put there by hand) its stored name, so that it
/// can be shared and removed like any other. A file with links elsewhere is not ours.
pub(crate) fn adopt(music: &Path, root: &Path, reported: &str) -> io::Result<String> {
    let (folder, name, st) = regular(root, reported)?;
    let suffix = name
        .rsplit_once('.')
        .map(|(_, s)| s.to_ascii_lowercase())
        .unwrap_or_default();
    if st.st_nlink != 1 || !valid_suffix(&suffix) {
        return Err(invalid_path());
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("no randomness"))?;
    let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let stored = format!("shared-{hex}.{suffix}");
    let store = directory(&music.join(STORE), true)?;
    rustix::fs::linkat(
        &folder,
        name.as_str(),
        &store,
        stored.as_str(),
        AtFlags::empty(),
    )?;
    rustix::fs::fsync(&store)?;
    Ok(stored)
}

/// Link a stored copy into another person's library, under a name that is always the same: doing
/// it twice leaves one link.
pub(crate) fn link_shared(
    music: &Path,
    root: &Path,
    stored: &str,
    artist: &str,
    stem: &str,
) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(stored.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    let suffix = stored.rsplit_once('.').map(|(_, s)| s).unwrap_or("");
    // A file name holds 255 bytes, and a character takes up to four.
    let stem = &stem[..stem.floor_char_boundary(200)];
    let name = format!("{stem} [{hex}].{suffix}");
    let path = format!("{artist}/{name}");
    match link(music, root, stored, artist, &name) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let store = directory(&music.join(STORE), false)?;
            if file_id(root, &path)? == id_of(&stat_at(&store, stored)?) {
                Ok(path)
            } else {
                Err(e)
            }
        }
        other => other.map(|()| path),
    }
}

/// Undo a copy this save created and could not link.
pub(crate) fn release_unlinked(music: &Path, stored: &str) -> io::Result<()> {
    let store = directory(&music.join(STORE), false)?;
    release(&store, stored, None)
}

/// 0.X `_sanitize`: forbidden characters become spaces, runs of spaces one, no leading or
/// trailing dots, at most 100 characters.
pub(crate) fn sanitize(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 {
                ' '
            } else {
                c
            }
        })
        .collect();
    let joined = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned: String = joined.trim_matches('.').chars().take(100).collect();
    if cleaned.is_empty() {
        "Unknown".into()
    } else {
        cleaned
    }
}

// ── DELETE /api/track/{id} ─────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct Located {
    path: String,
    #[serde(rename = "libraryId")]
    library_id: i64,
}

/// Remove a song from the person's own library (#18): its link, and the stored audio with it once
/// no other library has it.
pub(super) async fn delete_track(
    State(s): State<App>,
    UrlPath(track_id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    // The person's own library, checked before asking Navidrome anything about the song.
    let owned = require_library(&s, &p, &grant).await?;
    if !crate::catalog::valid_source_id(&track_id) {
        return Err(not_found("track not found"));
    }
    let song = match subsonic(&s, &grant, "getSong", &[("id", &track_id)]).await {
        Ok(v) if v["song"].is_object() => v["song"].clone(),
        Ok(_) => return Err(not_found("track not found")),
        Err(e) if e.status() == StatusCode::NOT_FOUND => return Err(not_found("track not found")),
        Err(e) => return Err(e),
    };
    // Subsonic reports a made-up Artist/Album/Title path; the native API knows the real one.
    let token = crate::access::admin::technical(&s).await?;
    let located: Located = crate::access::navidrome::call(
        &s,
        reqwest::Method::GET,
        &format!("api/song/{track_id}"),
        crate::access::navidrome::Auth::Bearer(&token),
        None,
    )
    .await
    .map_err(|_| upstream("Navidrome did not say where the song is"))?;
    let who = scan::scanner(&s, &grant).await?;
    if !scan::wait_until_idle(&s, &who, Duration::from_secs(30)).await {
        return Err(unavailable(
            "the library is being scanned; try again in a moment",
        ));
    }
    let outside = || conflict("file unavailable or outside the permitted library");
    if located.library_id != owned.navidrome_id {
        return Err(outside());
    }
    still_valid(&s, &p).await?;
    let (music, root) = (s.config.music.clone(), owned.root.clone());
    let removal = tokio::task::spawn_blocking(move || unlink_music(&music, &root, &located.path))
        .await
        .map_err(|_| ApiError::busy())?;
    let file = match removal {
        Ok(Removal::Removed(file)) => file,
        Ok(Removal::Shared) => {
            return Err(ApiError::new(StatusCode::LOCKED, ErrorCode::InvalidCommand)
                .detail("another library has this song too; shared songs cannot be removed yet"));
        }
        Err(_) => return Err(outside()),
    };
    // So that it is never taken for a song that was lost (#101).
    if let Some(path) = file.strip_prefix(&owned.root).ok().and_then(Path::to_str) {
        let (library, path) = (owned.local_id, path.to_owned());
        s.store
            .facts
            .write(move |c| {
                c.execute(
                    "DELETE FROM publication_intents WHERE library_id=? AND path=?",
                    params![library, path],
                )?;
                Ok(())
            })?
            .await?;
    }
    let title = song["title"].as_str().unwrap_or("").to_owned();
    let folder = file.parent().unwrap_or(&owned.root).to_path_buf();
    let targets = scan::scan_target(owned.navidrome_id, &owned.root, &folder)
        .into_iter()
        .collect();
    scan::scan_until(
        &s,
        &who,
        scan::Wait {
            targets,
            fallback: false,
            limit: Duration::from_secs(20),
        },
        || async {
            // Not getSong: Navidrome keeps a removed file's song as "missing", so only listings
            // show that it went.
            let found = subsonic(
                &s,
                &grant,
                "search3",
                &[
                    ("query", &title),
                    ("songCount", "50"),
                    ("artistCount", "0"),
                    ("albumCount", "0"),
                ],
            )
            .await?;
            Ok(found["searchResult3"]["song"]
                .as_array()
                .is_none_or(|list| list.iter().all(|s| s["id"].as_str() != Some(&track_id))))
        },
    )
    .await;
    // Navidrome hides the song from playlists without changing their stamps (#79).
    s.playlists.forget(p.id);
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod unit {
    use super::*;
    use std::fs;

    #[test]
    fn store_links_share_one_copy_and_block_shared_removal() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().canonicalize().unwrap();
        let (ana, bruno) = (music.join("u-ana"), music.join("u-bruno"));
        fs::create_dir_all(&ana).unwrap();
        fs::create_dir_all(&bruno).unwrap();
        let staged = music.join("staged.mp3");
        fs::write(&staged, b"audio").unwrap();
        let key = store_key("http", "source-1");
        assert!(stored(&music, &key).unwrap().is_none());
        let (name, created) = store_copy(&music, &staged, &key).unwrap();
        assert!(created);
        assert_eq!(
            store_copy(&music, &staged, &key).unwrap(),
            (name.clone(), false)
        );
        let first = library_name("Faro Sur - Brisa", &name).unwrap();
        link(&music, &ana, &name, "Faro Sur", &first).unwrap();
        let second = library_name("Faro Sur - Brisa", &name).unwrap();
        link(&music, &bruno, &name, "Faro Sur", &second).unwrap();
        assert!(matches!(
            unlink_music(&music, &ana, &format!("Faro Sur/{first}")).unwrap(),
            Removal::Shared
        ));
        assert!(private_file_exists(&ana, &format!("Faro Sur/{first}")).unwrap());
        let bruno_file = bruno.join("Faro Sur").join(&second);
        assert!(matches!(
            unlink_music(&music, &bruno, &bruno_file.to_string_lossy()).unwrap(),
            Removal::Shared
        ));
        // Once only one library has it, removal goes through and takes the stored copy with it.
        fs::remove_file(ana.join("Faro Sur").join(&first)).unwrap();
        assert!(matches!(
            unlink_music(&music, &bruno, &bruno_file.to_string_lossy()).unwrap(),
            Removal::Removed(_)
        ));
        assert!(stored(&music, &key).unwrap().is_none());
    }

    #[test]
    fn paths_symlinks_and_foreign_links_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().canonicalize().unwrap();
        let root = music.join("u-ana");
        fs::create_dir_all(root.join("A")).unwrap();
        fs::write(music.join("secret"), b"x").unwrap();
        std::os::unix::fs::symlink(music.join("secret"), root.join("A/link.mp3")).unwrap();
        std::os::unix::fs::symlink(&music, root.join("escape")).unwrap();
        fs::hard_link(music.join("secret"), root.join("A/foreign.mp3")).unwrap();
        for bad in [
            "../secret",
            "/etc/passwd",
            "A/link.mp3",
            "escape/secret",
            "A/foreign.mp3",
            "",
            "A/",
        ] {
            assert!(unlink_music(&music, &root, bad).is_err(), "{bad}");
        }
        assert!(music.join("secret").exists());
        assert!(link(&music, &root, "x.mp3", "../up", "n.mp3").is_err());
        assert!(stored(&music, "../../etc").is_err());
        fs::write(root.join("A/own.mp3"), b"x").unwrap();
        assert!(matches!(
            unlink_music(&music, &root, "A/own.mp3").unwrap(),
            Removal::Removed(_)
        ));
    }

    #[test]
    fn sweep_removes_unlinked_and_unfinished_copies() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().canonicalize().unwrap();
        let store = music.join(STORE);
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(music.join("u-ana/A")).unwrap();
        fs::write(store.join(".import-1"), b"x").unwrap();
        fs::write(store.join("http-orphan.mp3"), b"x").unwrap();
        fs::write(store.join("http-kept.mp3"), b"x").unwrap();
        fs::hard_link(store.join("http-kept.mp3"), music.join("u-ana/A/kept.mp3")).unwrap();
        assert_eq!(sweep_store(&music).unwrap(), 2);
        assert!(store.join("http-kept.mp3").exists());
        assert_eq!(sanitize(" a/b:c? "), "a b c");
        assert_eq!(sanitize("..."), "Unknown");
    }
}
