//! Shares, room and disk of the audio copies (#84), alone and behind the HTTP routes.
use super::super::external_tests::{Media, file, get, lab_set, media, timing};
use super::*;
use crate::library::tests::Lab;
use axum::http::Method;
use std::collections::HashSet;
use tempfile::{TempDir, tempdir};

const LIMITS: Limits = Limits {
    total: 100,
    share: 40,
    single: 60,
};

fn key(owner: &str, item: &str) -> Key {
    Key {
        owner: owner.into(),
        item: item.into(),
    }
}

/// `(owner, item, size, age)`: whole songs on disk; `open` keeps the ones somebody has.
fn kept(list: &[(&str, &str, u64, u64)], open: &[(&str, &Arc<Song>)]) -> Songs {
    list.iter()
        .map(|(owner, item, size, age)| {
            let held = Held::File {
                path: PathBuf::new(),
                open: open
                    .iter()
                    .find(|(i, _)| i == item)
                    .map_or_else(Weak::new, |(_, song)| Arc::downgrade(song)),
            };
            let entry = Entry {
                size: *size,
                used: SystemTime::now() - Duration::from_secs(*age),
                held,
            };
            (key(owner, item), entry)
        })
        .collect()
}

fn leaving(songs: &Songs, owner: &str, size: u64) -> Option<Vec<String>> {
    room(songs, true, LIMITS, owner, size).map(|keys| keys.into_iter().map(|k| k.item).collect())
}

fn song() -> Arc<Song> {
    Arc::new(Song {
        total: 1,
        content_type: "audio/mp4".into(),
        place: Place::Memory(Mutex::new(memmap2::MmapMut::map_anon(1).unwrap())),
        progress: watch::channel(Progress::default()).0,
        touched: Mutex::new(SystemTime::now()),
        readers: AtomicUsize::new(0),
        source: None,
        task: Mutex::new(None),
    })
}

#[test]
fn an_account_borrows_free_room_and_gives_it_back() {
    let nothing: Vec<String> = Vec::new();
    // Ana alone goes past her share while there is room.
    let songs = kept(&[("ana", "a1", 30, 9), ("ana", "a2", 30, 8)], &[]);
    assert_eq!(leaving(&songs, "ana", 30), Some(nothing.clone()));
    // Without room she only replaces her own, the oldest first.
    let songs = kept(
        &[
            ("bruno", "b1", 20, 99),
            ("ana", "a1", 30, 9),
            ("ana", "a2", 30, 8),
        ],
        &[],
    );
    assert_eq!(leaving(&songs, "ana", 30), Some(vec!["a1".into()]));
    // Bruno, within his share, takes back what she borrowed: not his own older song.
    assert_eq!(leaving(&songs, "bruno", 20), Some(nothing));
    let songs = kept(
        &[
            ("bruno", "b1", 10, 99),
            ("ana", "a1", 30, 9),
            ("ana", "a2", 30, 8),
            ("ana", "a3", 30, 7),
        ],
        &[],
    );
    assert_eq!(leaving(&songs, "bruno", 30), Some(vec!["a1".into()]));
}

#[test]
fn everyone_within_their_share_loses_the_oldest() {
    let songs = kept(
        &[
            ("ana", "a1", 35, 5),
            ("bruno", "b1", 35, 50),
            ("carla", "c1", 30, 7),
        ],
        &[],
    );
    assert_eq!(leaving(&songs, "dora", 30), Some(vec!["b1".into()]));
}

#[test]
fn a_song_in_use_never_leaves() {
    let (one, two) = (song(), song());
    let list = [("ana", "a1", 50, 9), ("ana", "a2", 45, 8)];
    let songs = kept(&list, &[("a1", &one)]);
    assert_eq!(leaving(&songs, "bruno", 30), Some(vec!["a2".into()]));
    let songs = kept(&list, &[("a1", &one), ("a2", &two)]);
    assert_eq!(leaving(&songs, "bruno", 30), None);
    // Nor does a song larger than the largest allowed enter.
    assert_eq!(leaving(&Songs::new(), "ana", 61), None);
    assert_eq!(leaving(&Songs::new(), "ana", 0), None);
}

fn config(dir: &TempDir) -> CacheConfig {
    CacheConfig {
        dir: dir.path().join("audio"),
        min_free: 0,
        ..CacheConfig::default()
    }
}

fn put(dir: &TempDir, key: &Key, bytes: usize, size: u64, age: u64) -> PathBuf {
    let folder = dir.path().join("audio").join(&key.owner);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{}-{size}.m4a", key.item));
    std::fs::write(&path, vec![7; bytes]).unwrap();
    let used = SystemTime::now() - Duration::from_secs(age);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(used)
        .unwrap();
    path
}

#[test]
fn a_start_keeps_whole_songs_only() {
    let dir = tempdir().unwrap();
    let named = |id: &str| Key::new("u-ana", "youtube", id, "");
    let whole = put(&dir, &named("whole"), 500, 500, 60);
    let cut = put(&dir, &named("cut"), 300, 500, 60);
    let old = put(&dir, &named("old"), 500, 500, 8 * 86400);
    let part = whole.with_file_name(".part-0badc0de");
    std::fs::write(&part, "x").unwrap();
    let foreign = whole.with_file_name("notes.txt");
    std::fs::write(&foreign, "x").unwrap();

    let cache = AudioCache::open(config(&dir));
    assert!(whole.exists() && foreign.exists());
    assert!(!cut.exists() && !old.exists() && !part.exists());
    let song = cache.get(&named("whole"), true).unwrap();
    assert!(song.complete() && song.on_disk());
    assert_eq!(song.content_type(), "audio/mp4");
    assert!(cache.get(&named("cut"), true).is_none());
    // Nobody else gets it, and its use renews it.
    assert!(
        cache
            .get(&Key::new("u-bruno", "youtube", "whole", ""), true)
            .is_none()
    );
    let used = std::fs::metadata(&whole).unwrap().modified().unwrap();
    assert!(used.elapsed().unwrap() < Duration::from_secs(30));
    // In use: neither the administrator nor the time removes it.
    let later = SystemTime::now() + Duration::from_secs(30 * 86400);
    assert_eq!((cache.clear(), cache.sweep(later)), ((0, 0), 0));
    drop(song);
    assert_eq!(cache.sweep(later), 1);
    assert!(!whole.exists());
}

#[test]
fn smaller_limits_and_no_disk_apply_at_start() {
    let dir = tempdir().unwrap();
    let paths: Vec<_> = (0..4)
        .map(|n| {
            let key = Key::new("u-ana", "youtube", &n.to_string(), "");
            put(&dir, &key, 400, 400, 100 - n)
        })
        .collect();
    let mut smaller = config(&dir);
    smaller.disk = Limits {
        total: 900,
        share: 900,
        single: 900,
    };
    AudioCache::open(smaller.clone());
    let left: Vec<bool> = paths.iter().map(|p| p.exists()).collect();
    assert_eq!(left, [false, false, true, true]);
    // Seven days, but none of it when the time is zero.
    smaller.max_age = Duration::ZERO;
    let cache = AudioCache::open(smaller);
    assert_eq!(cache.status()["disk"]["songs"], 0);
    assert!(paths.iter().all(|p| !p.exists()));
}

#[test]
fn a_folder_that_cannot_be_used_turns_the_disk_off() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("audio"), "a file").unwrap();
    let cache = AudioCache::open(config(&dir));
    assert_eq!(cache.status()["disk"]["limitBytes"], 0);
    // A folder set by hand is never the library's.
    let mut cfg = CacheConfig {
        dir: dir.path().join("music/cache"),
        ..CacheConfig::default()
    };
    let music = dir.path().join("music");
    let web = dir.path().join("web");
    assert!(cfg.placed(dir.path(), &music, &web).is_err());
    cfg.dir = dir.path().join("apart");
    let placed = cfg.placed(dir.path(), &music, &web).unwrap();
    assert!(placed.dir.ends_with("apart/audio"));
}

/// A server where YouTube songs may be kept on disk.
async fn disk_lab(origin: &str, adjust: impl FnOnce(&mut CacheConfig)) -> Lab {
    lab_set(origin, None, |cfg| {
        cfg.sources.youtube.push("cache".into());
        cfg.copies.min_free = 0;
        adjust(&mut cfg.copies);
    })
    .await
}

fn add(m: &Media, id: &str, size: usize, seed: u8) -> Vec<u8> {
    let song = file(size, seed);
    m.files.lock().unwrap().insert(id.into(), song.clone());
    song
}

fn hits(m: &Media) -> usize {
    m.hits.load(Ordering::SeqCst)
}

/// Every file of the cache folder.
fn files(lab: &Lab) -> Vec<PathBuf> {
    let root = lab.s.config.data.join("cache/audio");
    let mut found: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.unwrap().path()).unwrap())
        .map(|f| f.unwrap().path())
        .collect();
    found.sort();
    found
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{what} did not happen");
}

#[tokio::test]
async fn a_song_kept_on_disk_is_private_and_outlives_the_session() {
    let (m, origin) = media().await;
    let song = add(&m, "aaaaaaaaaaa", 3_000_000, 1);
    let lab = disk_lab(&origin, |_| ()).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let path = "/api/preview/aaaaaaaaaaa";
    let (status, _, body) = get(&lab, &ana, path, None).await;
    assert_eq!((status, body == song), (200, true));
    until("the final name", || {
        files(&lab).iter().any(|f| f.extension().is_some())
    })
    .await;
    let kept = files(&lab);
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read(&kept[0]).unwrap(), song);
    let name = kept[0].to_string_lossy().into_owned();
    assert!(!name.contains("aaaaaaaaaaa") && !name.contains("u-ana"));

    let before = hits(&m);
    let (status, h, body) = get(&lab, &ana, path, Some("bytes=2000000-2000099")).await;
    assert_eq!((status, &body[..]), (206, &song[2_000_000..2_000_100]));
    assert!(timing(&h).contains("disk;desc=\"hit\""), "{}", timing(&h));
    assert_eq!(hits(&m), before);

    // Bruno never gets Ana's copy.
    let (_, h, _) = get(&lab, &bruno, path, None).await;
    assert!(!timing(&h).contains("disk;"), "{}", timing(&h));
    assert!(hits(&m) > before);
    until("the second file", || files(&lab).len() == 2).await;
    let status = lab.s.audio.copies.status();
    assert_eq!(status["disk"]["accounts"], 2);
    assert_eq!(status["disk"]["usedBytes"], 6_000_000);
    assert_eq!(status["memory"]["songs"], 0, "never in both places");

    // Signing out keeps the file, and nobody reads it without a session.
    lab.json(Method::POST, "/api/logout", &ana, None).await;
    assert_eq!(get(&lab, &ana, path, None).await.0, 401);
    let ana = lab.login("ana").await;
    let before = hits(&m);
    assert_eq!(get(&lab, &ana, path, None).await.0, 200);
    assert_eq!(hits(&m), before);
    // A disabled account leaves nothing.
    lab.s.audio.copies.purge("u-ana");
    assert_eq!(files(&lab).len(), 1);
}

#[tokio::test]
async fn without_the_permission_nothing_is_written() {
    let (m, origin) = media().await;
    add(&m, "aaaaaaaaaaa", 200_000, 1);
    let lab = lab_set(&origin, None, |cfg| cfg.copies.min_free = 0).await;
    let ana = lab.login("ana").await;
    get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
    let status = lab.s.audio.copies.status();
    assert_eq!(status["memory"]["songs"], 1);
    assert_eq!(status["disk"]["songs"], 0);
    assert!(files(&lab).is_empty());
}

#[tokio::test]
async fn a_withdrawn_permission_removes_the_file() {
    let (m, origin) = media().await;
    add(&m, "cc", 200_000, 5);
    let record = |cache: bool| {
        json!({"authorized_http:kept": {"authorization": "CC BY 4.0 (fixture)", "stream": true,
            "cache": cache, "url": format!("{origin}/cc"), "metadata": {"artist": "A", "title": "T"}}})
    };
    let lab = lab_set(&origin, Some(record(true)), |cfg| cfg.copies.min_free = 0).await;
    let ana = lab.login("ana").await;
    get(&lab, &ana, "/api/external/kept", None).await;
    until("the file", || {
        files(&lab).iter().any(|f| f.extension().is_some())
    })
    .await;
    let list = lab.s.config.sources.file.clone().unwrap();
    std::fs::write(list, record(false).to_string()).unwrap();
    let before = hits(&m);
    let (status, _, body) = get(&lab, &ana, "/api/external/kept", None).await;
    assert_eq!((status, body.len()), (200, 200_000));
    assert!(hits(&m) > before, "asked to the source again");
    assert!(files(&lab).is_empty());
}

#[tokio::test]
async fn without_disk_songs_go_to_memory_and_without_memory_they_are_relayed() {
    let (m, origin) = media().await;
    let song = add(&m, "aaaaaaaaaaa", 3_000_000, 1);
    // A full disk: its reserve can never be met.
    let lab = disk_lab(&origin, |c| c.min_free = u64::MAX).await;
    let ana = lab.login("ana").await;
    let (status, _, body) = get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
    assert_eq!((status, body == song), (200, true));
    let status = lab.s.audio.copies.status();
    assert_eq!(
        (&status["memory"]["songs"], &status["disk"]["songs"]),
        (&json!(1), &json!(0))
    );
    assert!(files(&lab).is_empty());

    let lab = disk_lab(&origin, |c| {
        let none = Limits {
            total: 0,
            share: 0,
            single: 0,
        };
        (c.memory, c.disk) = (none, none);
    })
    .await;
    let ana = lab.login("ana").await;
    for _ in 0..2 {
        let (status, _, body) = get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
        assert_eq!((status, body == song), (200, true));
    }
    assert_eq!(lab.s.audio.copies.status()["relayed"], 2);
}

#[tokio::test]
async fn a_write_that_fails_half_way_does_not_stop_the_song() {
    let (m, origin) = media().await;
    let song = add(&m, "aaaaaaaaaaa", 5_000_000, 1);
    let lab = disk_lab(&origin, |_| ()).await;
    lab.s
        .audio
        .copies
        .breaks_at
        .store(2_500_000, Ordering::SeqCst);
    let ana = lab.login("ana").await;
    let (status, h, body) = get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
    assert_eq!(
        (status, &h["content-length"]),
        (200, &"5000000".parse().unwrap())
    );
    assert!(body == song, "the rest came from the provider");
    until("the cleaning", || files(&lab).is_empty()).await;
    let status = lab.s.audio.copies.status();
    assert_eq!(status["disk"]["songs"], 0);
    assert_eq!(status["diskErrors"], 1);
}

#[tokio::test]
async fn another_device_keeps_playing_after_one_signs_out() {
    let (m, origin) = media().await;
    let song = add(&m, "aaaaaaaaaaa", 5_000_000, 1);
    for disk in [false, true] {
        let lab = lab_set(&origin, None, |cfg| {
            cfg.copies.min_free = 0;
            if disk {
                cfg.sources.youtube.push("cache".into());
            }
        })
        .await;
        m.held.lock().unwrap().insert(2 * 2_097_152);
        let (phone, web) = (lab.login("ana").await, lab.login("ana").await);
        let listening = get(&lab, &phone, "/api/preview/aaaaaaaaaaa", None);
        let sign_out = async {
            until("the start of the song", || {
                lab.s.audio.copies.songs.lock().unwrap().values().any(|e| {
                    e.busy()
                        && matches!(&e.held, Held::Here(s) if s.progress.borrow().len >= 4_000_000)
                })
            })
            .await;
            lab.json(Method::POST, "/api/logout", &web, None).await;
            // Not even the administrator's cleaning touches it.
            assert_eq!(lab.s.audio.copies.clear(), (0, 0));
            m.held.lock().unwrap().clear();
        };
        let ((status, _, body), ()) = tokio::join!(listening, sign_out);
        assert_eq!((status, body == song), (200, true), "disk: {disk}");
        lab.json(Method::POST, "/api/logout", &phone, None).await;
        assert_eq!(lab.s.audio.copies.status()["memory"]["songs"], 0);
    }
}

#[tokio::test]
async fn many_at_once_never_pass_the_limit() {
    let (m, origin) = media().await;
    let ids: Vec<String> = (0..12).map(|n| format!("song{n:07}")).collect();
    for id in &ids {
        add(&m, id, 400_000, 3);
    }
    let lab = disk_lab(&origin, |c| {
        c.disk = Limits {
            total: 1_000_000,
            share: 500_000,
            single: 500_000,
        };
        c.memory = c.disk;
    })
    .await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let asked = ids.iter().enumerate().map(|(n, id)| {
        let token = if n % 2 == 0 { &ana } else { &bruno };
        let (lab, path) = (&lab, format!("/api/preview/{id}"));
        async move { get(lab, token, &path, None).await }
    });
    let watch = async {
        let mut most = (0, 0);
        for _ in 0..60 {
            let s = lab.s.audio.copies.status();
            most.0 = most.0.max(s["memory"]["usedBytes"].as_u64().unwrap());
            most.1 = most.1.max(s["disk"]["usedBytes"].as_u64().unwrap());
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
        most
    };
    let (answers, most) = tokio::join!(futures_util::future::join_all(asked), watch);
    for (status, _, body) in answers {
        assert_eq!((status, body.len()), (200, 400_000));
    }
    assert!(most.0 <= 1_000_000 && most.1 <= 1_000_000, "{most:?}");
    let sizes: HashSet<u64> = files(&lab)
        .iter()
        .map(|f| std::fs::metadata(f).unwrap().len())
        .collect();
    assert!(sizes.len() <= 1, "whole files only: {sizes:?}");
}

#[tokio::test]
async fn the_administrator_sees_and_empties_it() {
    let (m, origin) = media().await;
    add(&m, "aaaaaaaaaaa", 200_000, 1);
    let lab = disk_lab(&origin, |_| ()).await;
    let ana = lab.login("ana").await;
    get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
    until("the file", || {
        lab.s.audio.copies.status()["disk"]["songs"] == 1
            && files(&lab).iter().any(|f| f.extension().is_some())
    })
    .await;
    let path = "/api/admin/audio-cache";
    assert_eq!(lab.json(Method::GET, path, &ana, None).await.0, 403);
    assert_eq!(lab.json(Method::DELETE, path, &ana, None).await.0, 403);
    lab.s
        .store
        .facts
        .write(|c| Ok(c.execute("UPDATE accounts SET role='admin' WHERE id=1", [])?))
        .unwrap()
        .await
        .unwrap();
    let (status, answer) = lab.json(Method::GET, path, &ana, None).await;
    assert_eq!(status, 200);
    assert_eq!(answer["disk"]["usedBytes"], 200_000);
    assert_eq!(answer["saving"]["songs"], 0);
    let text = answer.to_string();
    for secret in ["aaaaaaaaaaa", "http", "ana"] {
        assert!(!text.contains(secret), "{text}");
    }
    until("the end of the reading", || {
        lab.s.audio.copies.status()["disk"]["inUse"] == 0
    })
    .await;
    let (status, answer) = lab.json(Method::DELETE, path, &ana, None).await;
    assert_eq!(
        (status, answer),
        (200, json!({"removed": 1, "freedBytes": 200_000}))
    );
    assert!(files(&lab).is_empty());
}
