//! Artist photos (#51) against the library fixture, with invented artists in place of MusicBrainz,
//! Wikidata and Wikimedia Commons.
use super::tests::Lab;
use super::*;
use axum::http::Method;
use requiem_providers::{HttpRequest, HttpResponse, TransportError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn id(n: u32) -> String {
    format!("{n:08}-0000-4000-8000-000000000000")
}

/// Who exists: two artists called Nube Gris, each with their own songs; Faro Sur; Mar Roto, whose
/// photo is not free; Sal Fina, who has no photo; and Dos Faros, with the same photo as Faro Sur.
fn world(url: &str) -> Value {
    let who = |name: &str| url.contains(&name.replace(' ', "%20"));
    let of = |n: u32| url.contains(&id(n));
    if url.contains("/ws/2/artist/?query=") {
        let named = |list: &[(u32, &str)]| {
            let all = list.iter();
            all.map(|(n, name)| json!({"id": id(*n), "name": name, "score": 100}))
                .collect::<Vec<_>>()
        };
        let artists = if who("Nube Gris") {
            named(&[(1, "Nube Gris"), (2, "Nube Gris")])
        } else if who("Faro Sur") {
            named(&[(3, "Faro Sur")])
        } else if who("Mar Roto") {
            named(&[(4, "Mar Roto")])
        } else if who("Sal Fina") {
            named(&[(5, "Sal Fina")])
        } else if who("Dos Faros") {
            named(&[(6, "Dos Faros")])
        } else {
            named(&[])
        };
        return json!({ "artists": artists });
    }
    if url.contains("/ws/2/recording?artist=") {
        let title = ["Lluvia", "Trueno", "Mar abierto", "Red", "Salina", "A dos"]
            [(1..7).position(of).expect("a known artist")];
        return json!({"recordings": [{"title": title}], "recording-count": 1});
    }
    if url.contains("/ws/2/artist/") {
        let n = (1..7).find(|n| of(*n)).expect("a known artist");
        let link = json!({"type": "wikidata", "url": {"resource": format!("https://www.wikidata.org/wiki/Q{n}")}});
        return json!({"id": id(n), "name": "x", "relations": [link]});
    }
    if url.contains("www.wikidata.org") {
        let n = (1..7).find(|n| url.contains(&format!("entity=Q{n}&")));
        let photo = n.map(|n| if n == 6 { 3 } else { n });
        let file =
            json!([{"mainsnak": {"datavalue": {"value": format!("Foto {}.jpg", photo.unwrap())}}}]);
        return json!({"claims": if n == Some(5) { json!({}) } else { json!({"P18": file}) }});
    }
    let n = (1..6)
        .find(|n| url.contains(&format!("Foto%20{n}")))
        .unwrap_or_else(|| panic!("nobody asks this: {url}"));
    let license = if n == 4 {
        "CC BY-NC 2.0"
    } else {
        "CC BY-SA 4.0"
    };
    json!({"query": {"pages": {"1": {"imageinfo": [{
        "thumburl": format!("https://thumb.wikimedia.org/thumb/{n}.jpg?utm_source=x"),
        "descriptionurl": format!("https://commons.wikimedia.org/wiki/File:Foto_{n}.jpg"),
        "extmetadata": {"LicenseShortName": {"value": license}, "Artist": {"value": "<b>Ada</b> Luz"},
                        "LicenseUrl": {"value": "https://creativecommons.org/licenses/by-sa/4.0"}},
    }]}}}})
}

type Asked = Arc<Mutex<Vec<String>>>;

fn connect(lab: &Lab) -> Asked {
    let asked = Asked::default();
    let log = asked.clone();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
        log.lock().unwrap().push(r.url.clone());
        Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: world(&r.url).to_string().into_bytes(),
        })
    }));
    let log = asked.clone();
    *lab.s.home.calendar.images.lock().unwrap() = Some(Arc::new(move |url: &str| {
        log.lock().unwrap().push(url.to_owned());
        assert!(url.starts_with("https://thumb.wikimedia.org/"), "{url}");
        let shade = url.as_bytes()[url.len() - 5];
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(900, 1200, image::Rgb([shade * 3, 80, 160]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        Some(jpeg)
    }));
    asked
}

async fn idle(lab: &Lab) {
    let begin = Instant::now();
    while !lab.s.library.photos.idle() {
        assert!(begin.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The list of artists with the cover each one has, once nothing is being looked for.
async fn artists(lab: &Lab, token: &str) -> HashMap<String, (String, Option<String>)> {
    let list = "/api/library/requiemArtists";
    lab.json(Method::GET, list, token, None).await;
    idle(lab).await;
    let (status, v) = lab.json(Method::GET, list, token, None).await;
    assert_eq!(status, 200, "{v}");
    let all = v["subsonic-response"]["artists"]["index"][0]["artist"].clone();
    let text = |v: &Value| v.as_str().map(str::to_owned);
    let all = all.as_array().unwrap().iter();
    all.map(|a| {
        let cover = text(&a["coverArt"]);
        (text(&a["name"]).unwrap(), (text(&a["id"]).unwrap(), cover))
    })
    .collect()
}

async fn page(lab: &Lab, token: &str, id: &str) -> Value {
    let path = format!("/api/library/requiemArtist?id={id}");
    let (status, v) = lab.json(Method::GET, &path, token, None).await;
    assert_eq!(status, 200, "{v}");
    v["subsonic-response"]["artist"].clone()
}

async fn picture(lab: &Lab, token: &str, cover: &str, size: u32) -> (u16, u32, u32) {
    let path = format!("/api/library/getCoverArt?id={cover}&size={size}");
    let (status, _, body) = lab.call(Method::GET, &path, token, None, &[]).await;
    let sides = image::load_from_memory(&body).map_or((0, 0), |i| (i.width(), i.height()));
    (status, sides.0, sides.1)
}

#[tokio::test]
async fn an_artist_without_a_picture_gets_a_free_one_when_it_is_known_who_it_is() {
    let lab = Lab::new(None).await;
    let asked = connect(&lab);
    lab.song("s-1", 1, "Mar abierto", "Faro Sur").await;
    lab.song("s-2", 1, "Trueno", "Nube Gris").await;
    lab.song("s-3", 1, "Red", "Mar Roto").await;
    lab.song("s-4", 1, "Salina", "Sal Fina").await;
    lab.song("s-5", 1, "Nadie", "Voz Perdida").await;
    lab.song("s-6", 1, "Propia", "Eco Alto").await;
    lab.song("s-8", 1, "A dos", "Dos Faros").await;
    lab.nd.songs.lock().await[5]["_portrait"] = json!("ar-eco_00");
    let ana = lab.login("ana").await;
    let found = artists(&lab, &ana).await;
    let cover = |name: &str| found[name].1.clone();
    let faro = cover("Faro Sur").expect("a photo");
    let nube = cover("Nube Gris").expect("the one who sings Trueno");
    assert!(faro.starts_with("requiem-photo-") && nube != faro);
    let both = cover("Dos Faros").expect("the same photo as Faro Sur");
    assert_eq!(picture(&lab, &ana, &both, 160).await, (200, 192, 256));
    assert_eq!(cover("Eco Alto").as_deref(), Some("ar-eco_00"), "its own");
    for name in ["Mar Roto", "Sal Fina", "Voz Perdida"] {
        assert_eq!(cover(name), None, "{name}");
    }
    // The page says whose photo it is.
    let of = page(&lab, &ana, &found["Nube Gris"].0).await;
    assert_eq!(of["coverArt"], json!(nube));
    assert_eq!(
        of["photoCredit"],
        json!({"author": "Ada Luz", "license": "CC BY-SA 4.0",
               "licenseUrl": "https://creativecommons.org/licenses/by-sa/4.0",
               "page": "https://commons.wikimedia.org/wiki/File:Foto_2.jpg"})
    );
    assert_eq!(picture(&lab, &ana, &faro, 160).await, (200, 192, 256));
    assert_eq!(picture(&lab, &ana, &faro, 500).await, (200, 375, 500));
    // The file came once, and nothing is asked again, for this person or for another with the same
    // songs.
    let urls = asked.lock().unwrap().clone();
    assert_eq!(urls.iter().filter(|u| u.ends_with("/2.jpg")).count(), 1);
    assert!(
        !urls.iter().any(|u| u.contains("Eco")),
        "the library had it"
    );
    artists(&lab, &ana).await;
    lab.song("s-7", 2, "Mar abierto", "Faro Sur").await;
    let bruno = lab.login("bruno").await;
    let theirs = artists(&lab, &bruno).await;
    assert_eq!(theirs["Faro Sur"].1.as_deref(), Some(faro.as_str()));
    assert_eq!(asked.lock().unwrap().len(), urls.len());
    let (status, ..) = picture(&lab, &ana, "requiem-photo-00", 160).await;
    assert_eq!(status, 404);
}

/// Two artists with one name and no song that tells them apart: the default picture, not a guess.
#[tokio::test]
async fn a_homonym_nobody_can_tell_apart_has_no_photo() {
    let lab = Lab::new(None).await;
    let asked = connect(&lab);
    lab.song("s-1", 1, "Otra cosa", "Nube Gris").await;
    let ana = lab.login("ana").await;
    assert_eq!(artists(&lab, &ana).await["Nube Gris"].1, None);
    let all = asked.lock().unwrap();
    assert!(!all.iter().any(|u| u.contains("wiki")), "{all:?}");
}

/// The page of an artist nobody has looked for shows at once, and gets its photo as soon as it is
/// found, also when it is only known from a joint credit.
#[tokio::test]
async fn an_open_page_gets_its_photo_when_it_is_found() {
    let lab = Lab::new(None).await;
    connect(&lab);
    lab.song("s-1", 1, "Mar abierto", "Faro Sur, Voz Perdida")
        .await;
    lab.song("s-2", 1, "Nadie", "Voz Perdida").await;
    let ana = lab.login("ana").await;
    // Without opening the list first: the index is built, and no photo looked for.
    let index = "/api/library/requiemArtists";
    lab.s.library.photos.pause_for_tests(true);
    let (_, v) = lab.json(Method::GET, index, &ana, None).await;
    lab.s.library.photos.pause_for_tests(false);
    let all = v["subsonic-response"]["artists"]["index"][0]["artist"].clone();
    let faro = all.as_array().unwrap().iter();
    let faro = faro.clone().find(|a| a["name"] == "Faro Sur").unwrap();
    let faro = faro["id"].as_str().unwrap().to_owned();
    assert!(faro.starts_with("credit-"));
    let of = page(&lab, &ana, &faro).await;
    assert_eq!(of["coverArt"], Value::Null);
    let again = format!(
        "/api/library/requiemArtistPhoto?key={}",
        of["photoKey"].as_str().expect("it is being looked for")
    );
    idle(&lab).await;
    let (status, v) = lab.json(Method::GET, &again, &ana, None).await;
    let photo = &v["subsonic-response"]["photo"];
    assert_eq!((status, &photo["pending"]), (200, &json!(false)), "{v}");
    assert_eq!(photo["credit"]["author"], "Ada Luz");
    let cover = photo["coverArt"].as_str().unwrap();
    assert_eq!(picture(&lab, &ana, cover, 160).await.0, 200);
    assert_eq!(page(&lab, &ana, &faro).await["coverArt"], json!(cover));
    let bad = "/api/library/requiemArtistPhoto?key=x";
    assert_eq!(lab.json(Method::GET, bad, &ana, None).await.0, 422);
}

/// A provider that does not answer leaves the library as it was, is not asked for each artist, and
/// teaches nothing: the photos come once it answers.
#[tokio::test]
async fn a_provider_that_is_down_teaches_nothing() {
    let lab = Lab::new(None).await;
    let asked = connect(&lab);
    let well = lab.s.providers.fake.lock().unwrap().clone();
    let log = asked.clone();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
        log.lock().unwrap().push(r.url.clone());
        Err(TransportError::TimedOut)
    }));
    for n in 0..20 {
        lab.song(&format!("s-{n}"), 1, "Canto", &format!("Isla {n}"))
            .await;
    }
    lab.song("s-x", 1, "Mar abierto", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let found = artists(&lab, &ana).await;
    assert_eq!(found.len(), 21);
    assert!(found.values().all(|(_, cover)| cover.is_none()));
    let count = asked.lock().unwrap().len();
    assert!(count <= 2, "{count} requests");
    artists(&lab, &ana).await;
    assert_eq!(asked.lock().unwrap().len(), count, "it rests");

    // Known who it is, but Commons does not give the file: that is not «no photo» either.
    *lab.s.providers.fake.lock().unwrap() = well;
    let images = lab.s.home.calendar.images.lock().unwrap().take();
    *lab.s.home.calendar.images.lock().unwrap() = Some(Arc::new(|_: &str| None));
    lab.s.library.photos.pause_for_tests(false);
    assert_eq!(artists(&lab, &ana).await["Faro Sur"].1, None);
    *lab.s.home.calendar.images.lock().unwrap() = images;
    lab.s.library.photos.pause_for_tests(false);
    assert!(artists(&lab, &ana).await["Faro Sur"].1.is_some());
}

/// Switched off, by the person or by the installation: no request leaves, and what another person
/// brought is not shown either.
#[tokio::test]
async fn switched_off_no_photo_is_asked_for_or_shown() {
    let lab = Lab::new(None).await;
    let asked = connect(&lab);
    for lib in [1, 2] {
        lab.song(&format!("s-{lib}"), lib, "Mar abierto", "Faro Sur")
            .await;
    }
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let off = Some(json!({"external": false}));
    lab.json(Method::PUT, "/api/home/welcome", &ana, off).await;
    let found = artists(&lab, &ana).await;
    assert_eq!(found["Faro Sur"].1, None);
    assert!(asked.lock().unwrap().is_empty());
    let theirs = artists(&lab, &bruno).await["Faro Sur"].1.clone().unwrap();
    assert_eq!(picture(&lab, &bruno, &theirs, 160).await.0, 200);
    assert_eq!(artists(&lab, &ana).await["Faro Sur"].1, None);
    assert_eq!(picture(&lab, &ana, &theirs, 160).await.0, 404);
    let of = page(&lab, &ana, &found["Faro Sur"].0).await;
    assert_eq!(
        (&of["coverArt"], &of["photoKey"]),
        (&Value::Null, &Value::Null)
    );
}
