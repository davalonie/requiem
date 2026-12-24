//! The release calendar (#89) end to end: listens in the store, the library fixture's Navidrome, the
//! helper's fake YouTube Music and a fake transport in place of MusicBrainz, the store and the
//! cover archive. The rules have their own tests in [`super::rules`].
use super::*;
use crate::home::tests::{DAY, answer, listen};
use crate::library::tests::Lab;
use axum::http::Method;
use requiem_providers::{HttpRequest, TransportError};

const FARO: &str = "11111111-1111-4111-8111-111111111111";
const OLA: &str = "22222222-2222-4222-8222-222222222222";
const TRIO: &str = "Trío (feat. Mar, Ana & Bea)";
const COSTA: &str = "44444444-4444-4444-8444-444444444444";

fn on(days: i64) -> String {
    today()
        .checked_add(jiff::Span::new().days(days))
        .unwrap()
        .to_string()
}

fn profile(id: u64, name: &str) -> Value {
    json!({"wrapperType": "artist", "artistId": id, "artistName": name})
}

fn collection(id: u64, name: &str, credit: &str, days: i64, holder: &str, songs: u32) -> Value {
    json!({"wrapperType": "collection", "collectionId": id, "collectionName": name,
           "artistName": credit, "artistId": 200, "trackCount": songs,
           "releaseDate": format!("{}T07:00:00Z", on(days)), "copyright": format!("℗ 2026 {holder}"),
           "artworkUrl100": "https://is1.mzstatic.example/a.jpg"})
}

fn track(id: u64, name: &str, credit: &str, title: &str, n: u32, of: u32, days: i64) -> Value {
    json!({"wrapperType": "track", "kind": "song", "collectionId": id, "collectionName": name,
           "artistName": credit, "trackName": title, "discNumber": 1, "trackNumber": n,
           "trackCount": of, "trackTimeMillis": 200_000, "releaseDate": format!("{}T12:00:00Z", on(days)),
           "previewUrl": "https://audio.example/p.m4a"})
}

/// Faro Sur is listened to and Ola Lenta is similar to it. The store files a homonym's single in
/// Faro Sur's profile, sells an old record again and dates «Costa» a day early.
fn world(url: &str) -> Option<Value> {
    let found = if url.contains("/ws/2/artist/?query=") {
        let (id, name) = if url.contains("Faro") {
            (FARO, "Faro Sur")
        } else {
            (OLA, "Ola Lenta")
        };
        json!({"artists": [{"id": id, "name": name, "score": 100}]})
    } else if url.contains("/ws/2/artist/") {
        json!({"id": if url.contains(FARO) { FARO } else { OLA }, "name": "x", "genres": []})
    } else if url.contains("/ws/2/recording?artist=") {
        let title = if url.contains(FARO) {
            "Mar abierto"
        } else {
            "Brisa"
        };
        json!({"recordings": [{"title": title}], "recording-count": 1})
    } else if url.contains("/similar-artists/") {
        if url.contains(FARO) {
            json!([{"artist_mbid": OLA, "name": "Ola Lenta", "score": 500}])
        } else {
            json!([])
        }
    } else if url.contains("/ws/2/release-group?artist=") {
        let groups = if url.contains(FARO) {
            json!([
                {"id": COSTA, "title": "Costa", "primary-type": "Album", "first-release-date": on(-10),
                 "artist-credit": [{"name": "Faro Sur"}]},
                {"id": "55555555-5555-4555-8555-555555555555", "title": "Tierra vieja",
                 "primary-type": "Album", "first-release-date": "2019"}])
        } else {
            json!([])
        };
        json!({"release-groups": groups, "release-group-count": 2})
    } else if url.contains("coverartarchive.org/release-group/") {
        json!({"images": [{"front": true,
                           "thumbnails": {"500": "https://coverartarchive.org/release/x/1-500.jpg"}}]})
    } else if url.contains("/search?") {
        if url.contains("Faro") {
            json!({"results": [profile(100, "FARO SUR"), profile(200, "Faro Sur"),
                               profile(900, "Faro Sur Tributo")]})
        } else {
            json!({"results": [profile(300, "Ola Lenta")]})
        }
    } else if url.contains("/lookup?id=100&entity=album") {
        json!({"results": [collection(90, "Otra cosa", "FARO SUR", -2, "Nadie", 9)]})
    } else if url.contains("/lookup?id=200&entity=album") {
        json!({"results": [
            collection(1, "Costa", "Faro Sur", -11, "Faro Discos", 2),
            collection(2, "Marea - Single", "Faro Sur", -12, "Faro Discos", 1),
            collection(3, "Tierra vieja", "Faro Sur", -5, "Faro Discos", 1),
            collection(4, "Falso - Single", "Faro Sur", -3, "Nadie", 1),
            collection(5, "Encuentro - Single", "Faro Sur & Ola Lenta", -4, "Otro Sello", 1),
            collection(10, "Trío (feat. Mar, Ana & Bea) - Single", "Faro Sur", -8, "Faro Discos", 1),
            collection(6, "Pronto - Single", "Faro Sur", 7, "Faro Discos", 1),
            collection(7, "Mía - Single", "Faro Sur", -6, "Faro Discos", 1),
            collection(8, "Mar abierto - Single", "Faro Sur", -900, "Faro Discos", 1)]})
    } else if url.contains("/lookup?id=300&entity=album") {
        json!({"results": [
            collection(5, "Encuentro - Single", "Faro Sur & Ola Lenta", -4, "Otro Sello", 1),
            collection(30, "Brisa - Single", "Ola Lenta", -700, "Ola", 1)]})
    } else if url.contains("&entity=song&sort=recent") {
        json!({"results": [
            track(1, "Costa", "Faro Sur", "Orilla", 2, 2, -10),
            track(1, "Costa", "Faro Sur", "Marea", 1, 2, -12),
            track(5, "Encuentro - Single", "Faro Sur & Ola Lenta", "Encuentro", 1, 1, -4),
            track(10, "Trío (feat. Mar, Ana & Bea) - Single", "Faro Sur", "Trío (feat. Mar, Ana & Bea)", 1, 1, -8),
            track(9, "Verano", "Varios Artistas", "Marea", 1, 30, -1)]})
    } else if url.contains("/lookup?id=") && url.contains("&entity=song") {
        json!({"results": []})
    } else {
        return None;
    };
    Some(found)
}

fn connect(lab: &Lab) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
        log.lock().unwrap().push(r.url.clone());
        world(&r.url).map_or(Err(TransportError::Unreachable), answer)
    }));
    *lab.s.home.calendar.images.lock().unwrap() = Some(Arc::new(|url: &str| {
        assert!(image_host(url), "{url}");
        let mut png = Vec::new();
        image::RgbImage::from_pixel(8, 8, image::Rgb([10, 80, 160]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        Some(png)
    }));
    asked
}

fn disconnect(lab: &Lab) {
    *lab.s.providers.fake.lock().unwrap() =
        Some(Arc::new(|_: &HttpRequest| Err(TransportError::Unreachable)));
}

async fn fixture() -> (Lab, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let pages = dir.path().join("pages.json");
    let thumbnail = "https://lh3.googleusercontent.com/encuentro=w544";
    let release = |id: &str, title: &str, year: &str, kind: &str| json!({"browseId": id, "title": title, "year": year, "type": kind, "thumbnail": thumbnail});
    let year = on(-4)[..4].to_owned();
    std::fs::write(
        &pages,
        json!({
            "artist:UC0": {"channelId": "UC0", "albums": [release("MPcosta", "Costa", &year, "Album")],
                           "singles": [release("MPenc", "Encuentro", &year, "Single"),
                                       release("MPmar", "Mar abierto", "2020", "Single")],
                           "topSongs": [{"title": "Brisa"}]},
            "album:MPcosta": {"browseId": "MPcosta", "tracks": [
                {"videoId": "vid00000010", "title": "Orilla", "artist": "Faro Sur", "duration": 201}]},
            "Faro Sur & Ola Lenta Encuentro": [
                {"videoId": "vid00000012", "title": "Encuentro", "channel": "Faro Sur, Ola Lenta",
                 "duration": 200, "album": "Encuentro"}],
            "Faro Sur Trío (feat. Mar, Ana & Bea)": [
                {"videoId": "vid00000011", "title": "Trío (feat. Bea, Mar & Ana)", "channel": "Faro Sur",
                 "duration": 200, "album": "Trío"}],
        })
        .to_string(),
    )
    .unwrap();
    let catalogue = pages.to_string_lossy().into_owned();
    let lab = Lab::new_with(None, move |cfg| {
        cfg.helper
            .env
            .push(("REQUIEM_HELPER_FAKE_SEARCH".into(), catalogue));
    })
    .await;
    (lab, dir)
}

async fn settled(lab: &Lab, token: &str) -> Vec<Value> {
    let begin = Instant::now();
    loop {
        let (status, v) = lab
            .json(Method::GET, "/api/home/releases", token, None)
            .await;
        assert_eq!(status, 200, "{v}");
        if v["preparing"] == json!(false) {
            return v["items"].as_array().unwrap().clone();
        }
        assert!(begin.elapsed() < Duration::from_secs(60), "{v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn titles(items: &[Value]) -> Vec<&str> {
    items.iter().map(|i| i["title"].as_str().unwrap()).collect()
}

fn id(items: &[Value], title: &str) -> String {
    let found = items.iter().find(|i| i["title"] == title);
    found.unwrap()["id"].as_str().unwrap().to_owned()
}

/// The ids of a release's songs, once they are found.
async fn songs(lab: &Lab, token: &str, path: &str) -> Vec<String> {
    let begin = Instant::now();
    loop {
        let (status, v) = lab.json(Method::GET, path, token, None).await;
        assert_eq!(status, 200, "{v}");
        if v["preparing"] == json!(false) {
            let items = v["items"].as_array().unwrap().iter();
            return items
                .map(|i| i["track"]["source_id"].as_str().unwrap().to_owned())
                .collect();
        }
        assert!(begin.elapsed() < Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The next day: everything is due again and no provider answer is fresh.
async fn tomorrow(lab: &Lab) {
    let calendar = lab.s.store.cache.write(|c| {
        c.execute("UPDATE calendar_refresh SET next_at_ms=0", [])?;
        c.execute("UPDATE provider_answers SET expires_at_ms=0", [])?;
        Ok(())
    });
    calendar.unwrap().await.unwrap();
    let state = lab.s.store.facts.write(|c| {
        c.execute("UPDATE calendar_state SET checked_at_ms=0", [])?;
        Ok(())
    });
    state.unwrap().await.unwrap();
    lab.s.providers.restart();
}

#[tokio::test]
async fn an_account_sees_what_its_artists_release() {
    let (lab, _dir) = fixture().await;
    let asked = connect(&lab);
    for (n, title, album) in [("mia", "Mía", "Mía"), ("marea", "Marea", "Costa")] {
        lab.nd
            .songs
            .lock()
            .await
            .push(json!({"id": format!("nd-{n}"), "title": title,
            "artist": "Faro Sur", "album": album, "duration": 200, "_lib": 1,
            "_path": format!("Faro Sur/{title}.mp3")}));
    }
    let ana = lab.login("ana").await;
    listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 40, 3).await;
    listen(&lab, 1, "nd-1", "Mar abierto", "Faro Sur", 1, 3).await;

    let items = settled(&lab, &ana).await;
    // Out: the single already on «Costa», the record from 2019, the homonym's single, the one ana
    // has, the other profile's album and the compilation. The collaboration comes once.
    assert_eq!(
        titles(&items),
        ["Encuentro", TRIO, "Costa", "Pronto"],
        "{items:?}"
    );
    assert_eq!(
        items[0],
        json!({"id": id(&items, "Encuentro"), "title": "Encuentro", "artist": "Faro Sur & Ola Lenta",
               "type": "Single", "date": on(-4), "upcoming": false, "hasCover": true})
    );
    assert_eq!(items[2]["type"], "Album");
    assert_eq!(
        items[2]["date"],
        on(-10),
        "its songs and MusicBrainz give the right day"
    );
    assert_eq!(
        (&items[3]["upcoming"], &items[3]["hasCover"]),
        (&json!(true), &json!(false))
    );
    for item in &items {
        let id = item["id"].as_str().unwrap();
        assert_eq!(
            catalog::normalize_uuid(id).as_deref(),
            Some(id),
            "clients expect a UUID"
        );
    }
    let statuses = lab.s.store.cache.read(|c| {
        let mut q = c.prepare(
            "SELECT title,status,date FROM releases WHERE status<>'confirmed' ORDER BY title",
        )?;
        let rows = q.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    let statuses = statuses.unwrap().await.unwrap();
    let hidden = |t: &str, s: &str, d: &str| (t.to_owned(), s.to_owned(), d.to_owned());
    assert_eq!(
        statuses,
        [
            hidden("Falso", "unconfirmed", &on(-3)),
            hidden("Tierra vieja", "reissue", "2019")
        ]
    );
    // Only catalogue names and identifiers left, and nothing of the store's media was kept.
    let log = asked.lock().unwrap().clone();
    assert!(
        log.iter()
            .all(|url| !url.contains("ana") && !url.contains("nd-")),
        "{log:?}"
    );
    let kept = lab.s.store.cache.read(|c| {
        Ok(c.query_row(
            "SELECT count(*) FROM releases WHERE cover LIKE '%mzstatic%' OR tracks LIKE '%example%'",
            [],
            |r| r.get::<_, i64>(0),
        )?)
    });
    assert_eq!(kept.unwrap().await.unwrap(), 0);

    // The radar: a song of each single and the first ones of a record, once they are out.
    let radar = |token: String| {
        let lab = &lab;
        async move {
            let (status, v) = lab
                .json(Method::GET, "/api/home/playlists/radar", &token, None)
                .await;
            assert_eq!(status, 200, "{v}");
            v
        }
    };
    let first = radar(ana.clone()).await;
    assert_eq!(first["kind"], "radar");
    let found: Vec<&str> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        found,
        ["vid00000012", "vid00000011", "nd-marea", "vid00000010"]
    );

    // Read again the same day, or by another account with the same artists, nothing is asked.
    assert_eq!(settled(&lab, &ana).await, items);
    let bruno = lab.login("bruno").await;
    assert!(
        settled(&lab, &bruno).await.is_empty(),
        "bruno has not listened to anything"
    );
    let costa = id(&items, "Costa");
    for path in [costa.clone(), format!("{costa}/cover")] {
        let (status, _) = lab
            .json(
                Method::GET,
                &format!("/api/home/releases/{path}"),
                &bruno,
                None,
            )
            .await;
        assert_eq!(status, 404, "{path}");
    }
    let before = asked.lock().unwrap().len();
    listen(&lab, 2, "nd-2", "Mar abierto", "Faro Sur", 1, 3).await;
    // Bruno's library has no «Mía»; an empty calendar is prepared again after the first listen.
    assert_eq!(
        titles(&settled(&lab, &bruno).await),
        ["Encuentro", "Mía", TRIO, "Costa", "Pronto"]
    );
    assert_eq!(
        asked.lock().unwrap().len(),
        before,
        "shared between accounts"
    );
}

#[tokio::test]
async fn a_release_opens_with_its_songs_and_its_cover() {
    let (lab, _dir) = fixture().await;
    connect(&lab);
    lab.nd.songs.lock().await.push(
        json!({"id": "nd-marea", "title": "Marea", "artist": "Faro Sur",
        "album": "Costa", "duration": 200, "_lib": 1, "_path": "Faro Sur/Marea.mp3"}),
    );
    let ana = lab.login("ana").await;
    listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
    let items = settled(&lab, &ana).await;

    let costa = format!("/api/home/releases/{}", id(&items, "Costa"));
    let (status, v) = lab.json(Method::GET, &costa, &ana, None).await;
    assert_eq!(
        (status, &v["preparing"], &v["items"]),
        (200, &json!(true), &json!([]))
    );
    let found = songs(&lab, &ana, &costa).await;
    assert_eq!(
        found,
        ["nd-marea", "vid00000010"],
        "in the record's order: the library first, then the release's own page"
    );
    // Its page is not known: it is searched, and there its guests are in another order.
    let trio = format!("/api/home/releases/{}", id(&items, TRIO));
    assert_eq!(songs(&lab, &ana, &trio).await, ["vid00000011"]);

    let pronto = format!("/api/home/releases/{}", id(&items, "Pronto"));
    let (status, v) = lab.json(Method::GET, &pronto, &ana, None).await;
    assert_eq!(
        (status, &v["detail"]),
        (409, &json!("Todavia no se ha publicado"))
    );
    let (status, v) = lab
        .json(
            Method::GET,
            &format!("/api/home/releases/{OLA}"),
            &ana,
            None,
        )
        .await;
    assert_eq!(
        (status, &v["detail"]),
        (404, &json!("Novedad no disponible"))
    );

    let (status, headers, _) = lab
        .call(Method::GET, &format!("{costa}/cover"), &ana, None, &[])
        .await;
    assert_eq!(status, 200);
    let header = |name: &str| headers[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "image/jpeg");
    assert_eq!(header("cache-control"), "private, max-age=86400");
    let (status, _) = lab
        .json(Method::GET, &format!("{pronto}/cover"), &ana, None)
        .await;
    assert_eq!(status, 404, "no cover is known");
}

#[tokio::test]
async fn a_provider_that_fails_keeps_what_was_known() {
    let (lab, _dir) = fixture().await;
    connect(&lab);
    let ana = lab.login("ana").await;
    listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
    let items = settled(&lab, &ana).await;
    assert_eq!(items.len(), 5, "{items:?}");
    let retry = || async {
        let state = lab.s.store.facts.read(|c| {
            Ok(
                c.query_row("SELECT checked_at_ms FROM calendar_state", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        });
        let checked = state.unwrap().await.unwrap();
        (checked + DAY - now_ms()) / 60_000
    };
    assert!(retry().await > 23 * 60, "prepared for a day");

    disconnect(&lab);
    tomorrow(&lab).await;
    assert_eq!(settled(&lab, &ana).await, items, "older answers");
    assert!(
        (55..=60).contains(&retry().await),
        "asked again within the hour"
    );
    // Not even older answers are left.
    tomorrow(&lab).await;
    let forget = lab.s.store.cache.write(|c| {
        c.execute("DELETE FROM provider_answers", [])?;
        Ok(())
    });
    forget.unwrap().await.unwrap();
    assert_eq!(settled(&lab, &ana).await, items, "the releases themselves");

    // Back, with one release withdrawn: it leaves the calendar.
    connect(&lab);
    let inner = lab.s.providers.fake.lock().unwrap().clone().unwrap();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
        let mut reply = inner(r)?;
        if r.url.contains("entity=album") {
            let mut body: Value = serde_json::from_slice(&reply.body).unwrap();
            let results = body["results"].as_array_mut().unwrap();
            results.retain(|c| c["collectionId"] != 6);
            reply.body = body.to_string().into_bytes();
        }
        Ok(reply)
    }));
    tomorrow(&lab).await;
    let left = settled(&lab, &ana).await;
    assert_eq!(titles(&left), ["Encuentro", "Mía", TRIO, "Costa"]);
}

#[tokio::test]
async fn switched_off_nothing_is_asked_or_shown() {
    let (lab, _dir) = fixture().await;
    let asked = connect(&lab);
    let ana = lab.login("ana").await;
    listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
    let switch = |on: bool| {
        let write = lab.s.store.facts.write(move |c| {
            set_setting(c, 1, providers::PERSONAL_SWITCH, &json!(on))?;
            Ok(())
        });
        async { write.unwrap().await.unwrap() }
    };
    switch(false).await;
    let (_, v) = lab
        .json(Method::GET, "/api/home/releases", &ana, None)
        .await;
    assert_eq!(v, json!({"preparing": false, "items": []}));
    assert!(asked.lock().unwrap().is_empty());
    switch(true).await;
    let items = settled(&lab, &ana).await;
    assert!(!items.is_empty());
    switch(false).await;
    let (_, v) = lab
        .json(Method::GET, "/api/home/releases", &ana, None)
        .await;
    assert_eq!(v, json!({"preparing": false, "items": []}));
    let costa = format!("/api/home/releases/{}", id(&items, "Costa"));
    assert_eq!(lab.json(Method::GET, &costa, &ana, None).await.0, 404);
}

#[test]
fn a_cover_never_comes_from_a_store_or_an_odd_address() {
    for good in [
        "https://coverartarchive.org/release/x/1-500.jpg",
        "https://ia800.us.archive.org/1/items/x/1.jpg",
        "https://lh3.googleusercontent.com/x=w544",
        "https://i.ytimg.com/vi/x/hq720.jpg",
    ] {
        assert!(image_host(good), "{good}");
    }
    for bad in [
        "https://is1-ssl.mzstatic.com/image/a.jpg",
        "http://i.ytimg.com/vi/x/hq720.jpg",
        "https://i.ytimg.com:8443/x.jpg",
        "https://user@i.ytimg.com/x.jpg",
        "https://evilytimg.com/x.jpg",
        "https://127.0.0.1/x.jpg",
        "nada",
    ] {
        assert!(!image_host(bad), "{bad}");
    }
}

/// The calendar against the real providers and the real helper, for the artists named in
/// `REQUIEM_LIVE_PROVIDERS` as `Artist=A title of theirs;…`:
/// `REQUIEM_LIVE_PROVIDERS='Nach=Efectos vocales' REQUIEM_TEST_PYTHON=$PWD/.venv/bin/python cargo
/// test -p requiem-server --lib live_calendar -- --ignored --nocapture`
#[tokio::test]
#[ignore = "network and the backend's Python"]
async fn live_calendar() {
    let lab = Lab::new_with(None, |cfg| cfg.helper.env.clear()).await;
    *lab.s.providers.fake.lock().unwrap() = None;
    let ana = lab.login("ana").await;
    let wanted = std::env::var("REQUIEM_LIVE_PROVIDERS").unwrap();
    for (n, pair) in wanted.split(';').enumerate() {
        let (artist, title) = pair.split_once('=').unwrap();
        listen(&lab, 1, &format!("nd-{n}"), title, artist, 1, 9 - n as u8).await;
    }
    let begin = Instant::now();
    let mut shown = 0;
    let items = loop {
        let (_, v) = lab
            .json(Method::GET, "/api/home/releases", &ana, None)
            .await;
        let items = v["items"].as_array().unwrap().clone();
        if items.len() != shown {
            shown = items.len();
            println!("{:>4} s  {shown} releases", begin.elapsed().as_secs());
        }
        if v["preparing"] == json!(false) {
            break items;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    println!("{:>4} s  prepared", begin.elapsed().as_secs());
    for i in &items {
        println!(
            "{} {:<6} cover={} {} — {}",
            i["date"],
            i["type"].as_str().unwrap(),
            i["hasCover"],
            i["title"],
            i["artist"]
        );
    }
    let rows = lab.s.store.cache.read(|c| {
        let mut all = Vec::new();
        for sql in [
            "SELECT 'link '||provider||' '||external_id||' '||verdict||' '||shared_titles||' '||artist_mbid FROM artist_links",
            "SELECT status||' '||coalesce(date,'')||' '||title||' — '||credit||' '||json_array_length(tracks)||' songs, '||
             (SELECT group_concat(provider||':'||coalesce(date,'')||':'||coalesce(copyright_holder,''),' ') FROM release_sources WHERE release_id=r.id)
             FROM releases r ORDER BY status,date",
            "SELECT 'refresh '||artist_mbid||' failures '||failures FROM calendar_refresh",
        ] {
            all.extend(c.prepare(sql)?.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        Ok(all)
    });
    for row in rows.unwrap().await.unwrap() {
        println!("{row}");
    }
    for i in items
        .iter()
        .filter(|i| i["upcoming"] == json!(false))
        .take(3)
    {
        let path = format!("/api/home/releases/{}", i["id"].as_str().unwrap());
        let begin = Instant::now();
        let songs = loop {
            let (status, v) = lab.json(Method::GET, &path, &ana, None).await;
            if status != 200 || v["preparing"] == json!(false) {
                break v["items"].clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let (status, _, picture) = lab
            .call(Method::GET, &format!("{path}/cover"), &ana, None, &[])
            .await;
        println!(
            "{} songs in {:?}, cover {status} {} bytes: {}",
            i["title"],
            begin.elapsed(),
            picture.len(),
            songs
        );
    }
}
