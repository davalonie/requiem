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
