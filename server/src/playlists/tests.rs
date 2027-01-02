//! Mixed playlists, covers and the membership index (#79). Navidrome playlist edits and
//! membership answers are compared with 0.X in tests/reference (`playlists-native`).
use super::*;
use crate::library::tests::Lab;
use axum::{
    body::Body,
    http::{Method, Request, header},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

fn track(source: &str, id: &str, title: &str, artist: &str) -> Value {
    json!({"source": source, "source_id": id, "title": title, "artist": artist, "duration": 200})
}
fn entry(n: u8, track: Value) -> Value {
    json!({"id": format!("0e5d7c11-0000-4000-8000-0000000000{n:02x}"), "track": track})
}

async fn upload(lab: &Lab, token: &str, path: &str, body: Vec<u8>) -> (u16, Value) {
    let request = Request::builder()
        .method(Method::PUT)
        .uri(path)
        .header("x-session-id", token)
        .body(Body::from(body))
        .unwrap();
    let response = lab.s.router().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A JPEG whose EXIF says "rotate 90° clockwise to display" (orientation 6).
fn sideways_jpeg(width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb([200, 40, 40]));
    let mut plain = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 90)
        .encode_image(&picture)
        .unwrap();
    let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
    tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
    let mut exif = b"Exif\0\0".to_vec();
    exif.extend_from_slice(&tiff);
    let mut out = plain[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&exif);
    out.extend_from_slice(&plain[2..]);
    out
}

fn dimensions(jpeg: &[u8]) -> (u32, u32) {
    let picture = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).unwrap();
    (picture.width(), picture.height())
}

#[test]
fn covers_are_upright_bounded_and_refused_politely() {
    assert_eq!(
        dimensions(&covers::jpeg(&png(800, 400)).unwrap()),
        (640, 320)
    );
    assert_eq!(
        dimensions(&covers::jpeg(&png(120, 90)).unwrap()),
        (120, 90),
        "never enlarged"
    );
    assert_eq!(
        dimensions(&covers::jpeg(&sideways_jpeg(200, 100)).unwrap()),
        (100, 200)
    );
    // A large JPEG goes through the reduced decoder and keeps its shape and orientation.
    assert_eq!(
        dimensions(&covers::jpeg(&sideways_jpeg(2600, 1300)).unwrap()),
        (320, 640)
    );
    let detail = |e: ApiError| (e.0.as_u16(), e.2.map(|d| d.into_owned()));
    // A header announcing 6000×5000 is refused before any pixel is decoded.
    let mut huge = png(1, 1);
    huge[16..24].copy_from_slice(&[0, 0, 0x17, 0x70, 0, 0, 0x13, 0x88]);
    let mut crc = flate2::Crc::new();
    crc.update(&huge[12..29]);
    huge[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    assert_eq!(
        detail(covers::jpeg(&huge).unwrap_err()),
        (413, Some("image exceeds 24 megapixels".into()))
    );
    for bad in [
        b"not an image".to_vec(),
        b"GIF89a\x01\0\x01\0\0\0\0;".to_vec(),
    ] {
        assert_eq!(
            detail(covers::jpeg(&bad).unwrap_err()),
            (422, Some("choose a JPEG, PNG or WebP image".into()))
        );
    }
}

#[tokio::test]
async fn two_editors_one_saves_and_the_other_reloads() {
    let lab = Lab::new(None).await;
    let (phone, web) = (lab.login("ana").await, lab.login("ana").await);
    let remote = track("youtube", "yt-ref-0001", "Remoto", "Ola Lenta");
    let (status, created) = lab
        .json(
            Method::POST,
            "/api/mixed-playlists",
            &phone,
            Some(json!({"name": "Mezcla", "revision": 0, "items": [entry(1, remote.clone()),
                entry(2, track("navidrome", "s-a1", "Brisa", "Faro Sur")), entry(3, remote.clone())]})),
        )
        .await;
    assert_eq!((status, created["revision"].clone()), (201, json!(1)));
    let key = created["id"].as_str().unwrap().to_owned();
    // The same recording twice keeps two entries with their own ids and positions.
    let ids: Vec<&str> = created["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(created["items"][0]["track"], created["items"][2]["track"]);

    let path = format!("/api/mixed-playlists/{key}");
    let reversed = json!({"name": "Del revés", "revision": 1, "items": [entry(3, remote.clone()),
        entry(2, track("navidrome", "s-a1", "Brisa", "Faro Sur")), entry(1, remote.clone())]});
    let shorter = json!({"name": "Corta", "revision": 1, "items": [entry(2, track("navidrome", "s-a1", "Brisa", "Faro Sur"))]});
    let (a, b) = tokio::join!(
        lab.json(Method::PUT, &path, &phone, Some(reversed)),
        lab.json(Method::PUT, &path, &web, Some(shorter))
    );
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [200, 409],
        "one edit wins, the other is told to reload"
    );
    let loser = if a.0 == 409 { &a.1 } else { &b.1 };
    assert_eq!(loser["detail"], "playlist changed; reload before saving");
    let now = lab.json(Method::GET, &path, &phone, None).await.1;
    let winner = if a.0 == 200 { &a.1 } else { &b.1 };
    assert_eq!(
        &now, winner,
        "the stored playlist is exactly the winning edit"
    );
    assert_eq!(now["revision"], 2);
    // The loser reloads and saves on top of the winner.
    let again = json!({"name": "Final", "revision": 2, "items": []});
    assert_eq!(lab.json(Method::PUT, &path, &web, Some(again)).await.0, 200);
}

#[tokio::test]
async fn each_entry_keeps_its_report_and_stays_private() {
    let lab = Lab::new(None).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    // Two performers with the same name, told apart by their MusicBrainz ids, and a track from an
    // authorised source that is no longer in the catalogue (revoked): all are kept as reported.
    let mut first = track("youtube", "yt-homo-0001", "Luz", "Lúa");
    first["artist_mbids"] = json!(["6b1f0d5e-0000-4000-8000-000000000001"]);
    let mut second = track("youtube", "yt-homo-0002", "Luz", "Lúa");
    second["artist_mbids"] = json!(["6b1f0d5e-0000-4000-8000-000000000002"]);
    let revoked = track("authorized_http", "gone-track-1", "Retirada", "Fuente");
    let body = json!({"name": "Homónimos", "revision": 0,
        "items": [entry(1, first.clone()), entry(2, second.clone()), entry(3, revoked.clone())]});
    let created = lab
        .json(Method::POST, "/api/mixed-playlists", &ana, Some(body))
        .await
        .1;
    let key = created["id"].as_str().unwrap().to_owned();
    let read = lab
        .json(
            Method::GET,
            &format!("/api/mixed-playlists/{key}"),
            &ana,
            None,
        )
        .await
        .1;
    let mbids: Vec<Value> = read["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["artist_mbids"].clone())
        .collect();
    assert_eq!(
        mbids,
        [
            first["artist_mbids"].clone(),
            second["artist_mbids"].clone(),
            json!([])
        ]
    );
    assert_eq!(read["items"][2]["track"]["source"], "authorized_http");

    for (method, path) in [
        (Method::GET, format!("/api/mixed-playlists/{key}")),
        (Method::PUT, format!("/api/mixed-playlists/{key}")),
        (
            Method::DELETE,
            format!("/api/mixed-playlists/{key}?revision=1"),
        ),
    ] {
        let body =
            (method == Method::PUT).then(|| json!({"name": "x", "revision": 1, "items": []}));
        assert_eq!(lab.json(method, &path, &bruno, body).await.0, 404, "{path}");
    }
    assert_eq!(
        lab.json(Method::GET, "/api/mixed-playlists", &bruno, None)
            .await
            .1,
        json!({"playlists": []})
    );
}

#[tokio::test]
async fn limits_follow_0x() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let post = |body: Value| lab.json(Method::POST, "/api/mixed-playlists", &ana, Some(body));
    let many: Vec<Value> = (0..501)
        .map(|n| json!({"id": format!("0e5d7c11-0000-4000-8000-{n:012x}"), "track": track("youtube", "yt-ref-0001", "R", "A")}))
        .collect();
    assert_eq!(
        post(json!({"name": "x", "revision": 0, "items": many}))
            .await
            .0,
        422
    );
    assert_eq!(
        post(json!({"name": "x".repeat(151), "revision": 0}))
            .await
            .0,
        422
    );
    assert_eq!(post(json!({"name": "", "revision": 0})).await.0, 422);
    let twice = json!({"name": "x", "revision": 0, "items": [entry(1, track("youtube", "a", "T", "A")),
        entry(1, track("youtube", "b", "T", "A"))]});
    assert_eq!(post(twice).await.1["detail"], "duplicate playlist entry id");
    assert_eq!(
        post(json!({"name": "x", "revision": 4})).await.1["detail"],
        "new playlists start at revision zero"
    );
    for n in 0..MAX_PLAYLISTS {
        assert_eq!(
            post(json!({"name": format!("{n}"), "revision": 0})).await.0,
            201
        );
    }
    assert_eq!(
        post(json!({"name": "one more", "revision": 0})).await,
        (
            409,
            json!({"code": "invalidCommand", "retryable": false, "detail": "playlist limit reached"})
        )
    );
    let key = "6b1f0d5e-0000-4000-8000-00000000ffff";
    assert_eq!(
        lab.json(
            Method::DELETE,
            &format!("/api/mixed-playlists/{key}"),
            &ana,
            None
        )
        .await
        .0,
        422
    );
}

#[tokio::test]
async fn a_private_cover_is_served_to_its_owner_and_goes_with_its_playlist() {
    let lab = Lab::new(None).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let created = lab
        .json(
            Method::POST,
            "/api/mixed-playlists",
            &ana,
            Some(json!({"name": "Con portada", "revision": 0})),
        )
        .await
        .1;
    let key = created["id"].as_str().unwrap().to_owned();
    let path = format!("/api/playlist-covers/mixed/{key}");
    assert_eq!(upload(&lab, &bruno, &path, png(64, 64)).await.0, 404);
    let too_big = vec![0u8; 8 * 1024 * 1024 + 1];
    assert_eq!(
        upload(&lab, &ana, &path, too_big).await.1["detail"],
        "image exceeds 8 MiB"
    );
    let (status, answer) = upload(&lab, &ana, &path, png(800, 400)).await;
    assert_eq!(status, 200);
    let cover = answer["coverArt"].as_str().unwrap().to_owned();
    assert!(cover.starts_with("requiem-art-") && cover.len() == 12 + 64);
    let listed = lab
        .json(Method::GET, "/api/mixed-playlists", &ana, None)
        .await
        .1;
    assert_eq!(listed["playlists"][0]["coverArt"], cover);

    let (status, headers, bytes) = read_cover(&lab, &ana, &cover).await;
    assert_eq!(
        (status, &headers[header::CONTENT_TYPE]),
        (
            200,
            &"image/jpeg".parse::<axum::http::HeaderValue>().unwrap()
        )
    );
    assert_eq!(dimensions(&bytes), (640, 320));
    assert_eq!(
        read_cover(&lab, &bruno, &cover).await.0,
        404,
        "another person never reads it"
    );

    // Deleting the playlist takes its cover: the old id answers 404 even to its owner.
    assert_eq!(
        lab.json(
            Method::DELETE,
            &format!("/api/mixed-playlists/{key}?revision=1"),
            &ana,
            None
        )
        .await
        .0,
        200
    );
    assert_eq!(read_cover(&lab, &ana, &cover).await.0, 404);
    let left: i64 = lab
        .s
        .store
        .facts
        .read(|c| Ok(c.query_row("SELECT count(*) FROM playlist_covers", [], |r| r.get(0))?))
        .unwrap()
        .await
        .unwrap();
    assert_eq!(left, 0);
}

async fn read_cover(
    lab: &Lab,
    token: &str,
    cover: &str,
) -> (u16, axum::http::HeaderMap, axum::body::Bytes) {
    let path = format!("/api/library/getCoverArt?id={cover}");
    lab.call(Method::GET, &path, token, None, &[]).await
}

#[test]
fn the_membership_index_is_bounded_and_drops_stale_copies() {
    let membership = membership::Membership::default();
    for account in 1..=10 {
        membership.take(account);
    }
    assert_eq!(
        membership.indexed(),
        (3..=10).collect::<Vec<_>>(),
        "the eight most recent accounts"
    );
    // A lookup that read before a song was removed must not store what it read.
    let (generation, mut copy) = membership.take(5);
    copy.songs.insert("pl-1".into(), ["s-a1".to_owned()].into());
    membership.forget(5);
    membership.store(5, generation, copy.clone());
    assert!(membership.take(5).1.songs.is_empty());
    let (generation, _) = membership.take(5);
    membership.store(5, generation, copy);
    assert_eq!(membership.take(5).1.songs.len(), 1);
}

/// Ana with two songs of her own: one saved by Requiem and one put in her folder by hand.
async fn with_music() -> (Lab, String, String) {
    use crate::library::tests::mp3;
    let lab = Lab::new(None).await;
    let music = lab.music();
    std::fs::create_dir_all(music.join(".store")).unwrap();
    std::fs::create_dir_all(music.join("u-ana/Faro Sur")).unwrap();
    let stored = music.join(".store/http-brisa.mp3");
    mp3(&stored, "Brisa", "Faro Sur");
    std::fs::hard_link(&stored, music.join("u-ana/Faro Sur/Brisa.mp3")).unwrap();
    mp3(&music.join("u-ana/Faro Sur/Marea.mp3"), "Marea", "Faro Sur");
    lab.nd.scan().await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    (lab, ana, bruno)
}
async fn song_id(lab: &Lab, library: i64, title: &str) -> Option<String> {
    let songs = lab.nd.songs.lock().await;
    let mut found = songs
        .iter()
        .filter(|s| s["_lib"] == json!(library) && s["title"] == json!(title));
    let id = found.next().map(|s| s["id"].as_str().unwrap().to_owned());
    assert!(found.next().is_none(), "{title} is twice in {library}");
    id
}
async fn settled(lab: &Lab) {
    for _ in 0..600 {
        if lab.s.library.sharing.idle() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the songs were not linked");
}
fn ids(list: &Value) -> Vec<&str> {
    let items = list["items"].as_array().unwrap();
    items
        .iter()
        .map(|i| i["track"]["source_id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_shared_playlist_is_one_playlist_with_everyones_own_songs() {
    let (lab, ana, bruno) = with_music().await;
    let brisa = song_id(&lab, 1, "Brisa").await.unwrap();
    let marea = song_id(&lab, 1, "Marea").await.unwrap();
    let created = lab
        .json(
            Method::POST,
            "/api/mixed-playlists",
            &ana,
            Some(json!({"name": "Viaje", "revision": 0, "items": [
                entry(1, track("navidrome", &brisa, "Brisa", "Faro Sur")),
                entry(2, track("youtube", "yt-ref-0001", "Remoto", "Ola Lenta")),
                entry(3, track("navidrome", &marea, "Marea", "Faro Sur"))]})),
        )
        .await
        .1;
    assert_eq!(
        created.get("members"),
        None,
        "a private one looks as before"
    );
    let path = format!("/api/mixed-playlists/{}", created["id"].as_str().unwrap());
    let people = lab.json(Method::GET, "/api/people", &ana, None).await.1;
    assert_eq!(people, json!({"people": ["bruno"]}));

    let members = format!("{path}/members");
    let with = |name: &str| Some(json!({ "name": name }));
    assert_eq!(
        lab.json(Method::POST, &members, &bruno, with("bruno"))
            .await
            .0,
        404,
        "nobody adds themselves to a playlist they do not have"
    );
    assert_eq!(
        lab.json(Method::POST, &members, &ana, with("nadie"))
            .await
            .0,
        404
    );
    let (status, shared) = lab.json(Method::POST, &members, &ana, with("bruno")).await;
    assert_eq!((status, &shared["members"]), (200, &json!(["bruno"])));
    settled(&lab).await;

    // Bruno has the audio in his library, once on disk, with ids of his own.
    let (his_brisa, his_marea) = (
        song_id(&lab, 2, "Brisa").await.unwrap(),
        song_id(&lab, 2, "Marea").await.unwrap(),
    );
    let seen = lab.json(Method::GET, &path, &bruno, None).await.1;
    assert_eq!(ids(&seen), [&his_brisa, "yt-ref-0001", &his_marea]);
    assert_eq!(seen["members"], json!(["ana"]));
    assert!(!seen.to_string().contains("pending"), "{seen}");
    use std::os::unix::fs::MetadataExt;
    for file in ["Brisa.mp3", "Marea.mp3"] {
        let hers = lab.music().join("u-ana/Faro Sur").join(file);
        assert_eq!(
            hers.metadata().unwrap().nlink(),
            3,
            "hers, his and the store's"
        );
    }
    let row = &lab
        .json(Method::GET, "/api/mixed-playlists", &bruno, None)
        .await
        .1["playlists"][0];
    assert_eq!(row["members"], json!(["ana"]));
    assert_eq!(row["covers"][0]["source_id"], json!(his_brisa));

    // Bruno reorders, renames and takes one out: Ana sees it, still with her ids.
    let mut edit = seen.clone();
    let items = edit["items"].as_array_mut().unwrap();
    items.remove(1);
    items.swap(0, 1);
    let edit = json!({"name": "Viaje largo", "revision": seen["revision"], "items": edit["items"]});
    let (status, saved) = lab.json(Method::PUT, &path, &bruno, Some(edit)).await;
    assert_eq!((status, ids(&saved)), (200, vec![&*his_marea, &*his_brisa]));
    settled(&lab).await;
    let hers = lab.json(Method::GET, &path, &ana, None).await.1;
    assert_eq!(ids(&hers), [&marea, &brisa]);
    assert_eq!(hers["name"], "Viaje largo");

    // «Delete» only takes it away from Ana, whatever revision she saw; it goes with the last one.
    let gone = format!("{path}?revision=1");
    assert_eq!(lab.json(Method::DELETE, &gone, &ana, None).await.0, 200);
    assert_eq!(lab.json(Method::GET, &path, &ana, None).await.0, 404);
    let his = lab.json(Method::GET, &path, &bruno, None).await.1;
    assert_eq!(ids(&his), [&his_marea, &his_brisa]);
    assert_eq!(his.get("members"), None);
    let last = format!("{path}?revision={}", his["revision"]);
    assert_eq!(lab.json(Method::DELETE, &last, &bruno, None).await.0, 200);
    assert_eq!(lab.json(Method::GET, &path, &bruno, None).await.0, 404);
}

#[tokio::test]
async fn songs_added_later_arrive_and_only_ones_own_can_be_shared() {
    use crate::library::tests::mp3;
    let (lab, ana, bruno) = with_music().await;
    let marea = song_id(&lab, 1, "Marea").await.unwrap();
    let created = lab
        .json(
            Method::POST,
            "/api/mixed-playlists",
            &ana,
            Some(json!({"name": "Viaje", "revision": 0, "items": []})),
        )
        .await
        .1;
    let path = format!("/api/mixed-playlists/{}", created["id"].as_str().unwrap());
    let with = Some(json!({"name": "bruno"}));
    lab.json(Method::POST, &format!("{path}/members"), &ana, with)
        .await;
    settled(&lab).await;

    // Bruno names a song of Ana's private library as if it were his: he gets nothing.
    let items = json!([entry(1, track("navidrome", &marea, "Marea", "Faro Sur"))]);
    let edit = json!({"name": "Viaje", "revision": 1, "items": items});
    assert_eq!(
        lab.json(Method::PUT, &path, &bruno, Some(edit)).await.0,
        200
    );
    settled(&lab).await;
    assert_eq!(song_id(&lab, 2, "Marea").await, None);

    // One of his own reaches her.
    let folder = lab.music().join("u-bruno/Niebla");
    std::fs::create_dir_all(&folder).unwrap();
    mp3(&folder.join("Garza.mp3"), "Garza", "Niebla");
    lab.nd.scan().await;
    let garza = song_id(&lab, 2, "Garza").await.unwrap();
    let edit = json!({"name": "Viaje", "revision": 2,
        "items": [entry(2, track("navidrome", &garza, "Garza", "Niebla"))]});
    assert_eq!(
        lab.json(Method::PUT, &path, &bruno, Some(edit)).await.0,
        200
    );
    settled(&lab).await;
    let hers = song_id(&lab, 1, "Garza").await.unwrap();
    let seen = lab.json(Method::GET, &path, &ana, None).await.1;
    assert_eq!(ids(&seen), [&hers]);
}

#[tokio::test]
async fn a_song_on_its_way_says_so_and_opening_the_playlist_keeps_it() {
    let (lab, ana, bruno) = with_music().await;
    let marea = song_id(&lab, 1, "Marea").await.unwrap();
    std::fs::remove_file(lab.music().join("u-ana/Faro Sur/Marea.mp3")).unwrap();
    let created = lab
        .json(
            Method::POST,
            "/api/mixed-playlists",
            &ana,
            Some(json!({"name": "Viaje", "revision": 0,
                "items": [entry(1, track("navidrome", &marea, "Marea", "Faro Sur"))]})),
        )
        .await
        .1;
    let path = format!("/api/mixed-playlists/{}", created["id"].as_str().unwrap());
    let with = Some(json!({"name": "bruno"}));
    lab.json(Method::POST, &format!("{path}/members"), &ana, with)
        .await;
    settled(&lab).await;
    let seen = lab.json(Method::GET, &path, &bruno, None).await.1;
    assert_eq!(seen["items"][0]["pending"], true);
    // He saves the playlist as he got it, `pending` included: the song is still Ana's.
    let edit = json!({"name": "Otro", "revision": 1, "items": seen["items"]});
    assert_eq!(
        lab.json(Method::PUT, &path, &bruno, Some(edit)).await.0,
        200
    );
    settled(&lab).await;
    let seen = lab.json(Method::GET, &path, &bruno, None).await.1;
    assert_eq!(seen["items"][0]["pending"], true);
    let hers = lab.json(Method::GET, &path, &ana, None).await.1;
    assert_eq!(hers["items"][0].get("pending"), None);
}

#[tokio::test]
async fn a_navidrome_playlist_becomes_a_shared_one() {
    let (lab, ana, bruno) = with_music().await;
    let brisa = song_id(&lab, 1, "Brisa").await.unwrap();
    let made = format!("/api/library/createPlaylist?name=Coche&songId={brisa}");
    let made = lab.json(Method::GET, &made, &ana, None).await.1;
    let old = made["subsonic-response"]["playlist"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cover = format!("/api/playlist-covers/local/{old}");
    let cover = upload(&lab, &ana, &cover, png(20, 20)).await.1["coverArt"].clone();
    let share = format!("/api/playlists/{old}/share");
    let played = json!({"kind": "local", "id": old});
    let recents = "/api/recent-playlists";
    assert_eq!(
        lab.json(Method::POST, recents, &ana, Some(played)).await.0,
        200
    );
    let with = |name: &str| Some(json!({ "name": name }));
    assert_eq!(
        lab.json(Method::POST, &share, &ana, with("nadie")).await.0,
        404
    );
    assert_eq!(lab.nd.playlists.lock().await.len(), 1);
    let (status, shared) = lab.json(Method::POST, &share, &ana, with("bruno")).await;
    assert_eq!((status, &shared["name"]), (200, &json!("Coche")));
    assert_eq!(shared["coverArt"], cover);
    assert_eq!(lab.nd.playlists.lock().await.len(), 0);
    settled(&lab).await;
    let path = format!("/api/mixed-playlists/{}", shared["id"].as_str().unwrap());
    let seen = lab.json(Method::GET, &path, &bruno, None).await.1;
    let his = song_id(&lab, 2, "Brisa").await.unwrap();
    assert_eq!(ids(&seen), [&his]);
    // It is still among the last ones Ana played, and says which songs it has to each of them.
    let recent = lab.json(Method::GET, recents, &ana, None).await.1["playlists"].clone();
    assert_eq!(recent.as_array().unwrap().len(), 1);
    assert_eq!(
        (&recent[0]["kind"], &recent[0]["id"]),
        (&json!("mixed"), &shared["id"])
    );
    for (who, song) in [(&ana, &brisa), (&bruno, &his)] {
        let asked = format!("/api/playlists/membership?song={song}&mixed=true");
        let answer = lab.json(Method::GET, &asked, who, None).await.1;
        assert_eq!(answer["mixed"], json!([shared["id"]]));
        let plain = format!("/api/playlists/membership?song={song}");
        let plain = lab.json(Method::GET, &plain, who, None).await.1;
        assert_eq!(plain, json!({"favorite": false, "playlists": []}));
        let short = lab
            .json(Method::GET, &format!("{asked}&summary=true"), who, None)
            .await
            .1;
        assert_eq!(short, json!({"saved": true}));
    }
    let image = format!("/api/library/getCoverArt?id={}", cover.as_str().unwrap());
    assert_eq!(
        lab.call(Method::GET, &image, &bruno, None, &[]).await.0,
        200
    );
}

/// Half a library may answer to «Intro»: the song is looked for among all of them.
#[tokio::test]
async fn a_song_with_a_very_common_title_arrives() {
    let (lab, ana, bruno) = with_music().await;
    for n in 0..1100 {
        // Named by its artist too: Navidrome's search does not say which field it matched.
        let artist = if n % 2 == 0 { "Marea" } else { "Faro Sur" };
        lab.song(&format!("nd-{n}"), 2, "Marea", artist).await;
    }
    let marea = song_id(&lab, 1, "Marea").await.unwrap();
    let created = lab
        .json(
            Method::POST,
            "/api/mixed-playlists",
            &ana,
            Some(json!({"name": "Viaje", "revision": 0,
                "items": [entry(1, track("navidrome", &marea, "Marea", "Faro Sur"))]})),
        )
        .await
        .1;
    let path = format!("/api/mixed-playlists/{}", created["id"].as_str().unwrap());
    let with = Some(json!({"name": "bruno"}));
    lab.json(Method::POST, &format!("{path}/members"), &ana, with)
        .await;
    settled(&lab).await;
    let seen = lab.json(Method::GET, &path, &bruno, None).await.1;
    assert_eq!(seen["items"][0].get("pending"), None, "{seen}");
    let songs = lab.nd.songs.lock().await;
    let his = songs.iter().find(|s| s["id"] == json!(ids(&seen)[0]));
    assert_eq!(his.unwrap()["_file"], true, "the link, not a namesake");
}

/// A song its owner shares in one playlist is not for whoever names its id in another.
#[tokio::test]
async fn a_song_shared_in_another_playlist_is_not_given_by_its_id() {
    let (lab, ana, bruno) = with_music().await;
    let marea = song_id(&lab, 1, "Marea").await.unwrap();
    let new = async |token: &str, name: &str| {
        let body = Some(json!({"name": name, "revision": 0, "items": []}));
        let made = lab
            .json(Method::POST, "/api/mixed-playlists", token, body)
            .await
            .1;
        format!("/api/mixed-playlists/{}", made["id"].as_str().unwrap())
    };
    let put = async |token: &str, path: &str, revision: i64, n: u8| {
        let items = json!([entry(n, track("navidrome", &marea, "Marea", "Faro Sur"))]);
        let body = json!({"name": "Viaje", "revision": revision, "items": items});
        let status = lab.json(Method::PUT, path, token, Some(body)).await.0;
        assert_eq!(status, 200);
        settled(&lab).await;
    };
    // Ana already shares it with somebody else.
    let known = marea.clone();
    lab.s
        .store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO shared_songs(source_id,account_id,own_id) VALUES(?1,1,?1)",
                [known],
            )?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    let path = new(&bruno, "Viaje").await;
    let with = Some(json!({"name": "ana"}));
    lab.json(Method::POST, &format!("{path}/members"), &bruno, with)
        .await;
    put(&bruno, &path, 1, 1).await;
    assert_eq!(song_id(&lab, 2, "Marea").await, None);

    // Nor when he names it before sharing the playlist, or opens it again later.
    let early = new(&bruno, "Antes").await;
    put(&bruno, &early, 1, 1).await;
    let with = Some(json!({"name": "ana"}));
    lab.json(Method::POST, &format!("{early}/members"), &bruno, with)
        .await;
    settled(&lab).await;
    for path in [&path, &early] {
        lab.json(Method::GET, path, &bruno, None).await;
        settled(&lab).await;
    }
    assert_eq!(song_id(&lab, 2, "Marea").await, None);

    // Ana adds it herself to a playlist they share: now it is for him.
    put(&ana, &path, 2, 2).await;
    let his = song_id(&lab, 2, "Marea").await.expect("Ana gave it");
    let seen = lab.json(Method::GET, &path, &bruno, None).await.1;
    assert_eq!(ids(&seen), [&his]);
}
