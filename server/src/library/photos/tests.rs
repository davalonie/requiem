//! Artist photos (#51) against the library fixture, with invented artists in place of YouTube Music,
//! MusicBrainz, Wikidata and Wikimedia Commons.
use super::super::tests::Lab;
use super::*;
use axum::http::Method;
use requiem_providers::{HttpRequest, HttpResponse, TransportError};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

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
        // YouTube Music's are asked for as a square; the shade tells one from another.
        let youtube = url.strip_prefix("https://yt3.googleusercontent.com/");
        let shade = match youtube.map(|rest| rest.split_once('=').unwrap()) {
            Some((name, cut)) => {
                assert_eq!(cut, "w500-h500-p-l90-rj");
                name.bytes().fold(0, u8::wrapping_add) % 80
            }
            None => {
                assert!(url.starts_with("https://thumb.wikimedia.org/"), "{url}");
                url.as_bytes()[url.len() - 5]
            }
        };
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
        // Twenty photos of a debug build take a while on a busy machine.
        assert!(begin.elapsed() < Duration::from_secs(60));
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
    lab.song("s-2", 1, "Trueno (feat. Mar)", "Nube Gris").await;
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
        json!({"source": "Wikimedia Commons", "author": "Ada Luz", "license": "CC BY-SA 4.0",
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
    let switch = async |on: bool| {
        let body = Some(json!({ "external": on }));
        let (status, _) = lab.json(Method::PUT, "/api/home/welcome", &ana, body).await;
        assert_eq!(status, 200);
    };
    switch(false).await;
    let (_, v) = lab.json(Method::GET, index, &ana, None).await;
    switch(true).await;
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

// YouTube Music ------------------------------------------------------------------------------------

const ROTO: &str = "UCroto0000000000000000aa";
const FARO: &str = "UCfaro0000000000000000aa";
const NUBE: &str = "UCnube0000000000000000aa";
const OTRO: &str = "UCotro0000000000000000aa";

/// The library with a YouTube Music that knows `catalogue`, which a test may change later.
struct Tube {
    lab: Lab,
    asked: Asked,
    dir: tempfile::TempDir,
}
impl Tube {
    async fn new(catalogue: Value) -> Self {
        Self::with(catalogue, true).await
    }
    /// `commons`: whether Wikimedia Commons is on too.
    async fn with(catalogue: Value, commons: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(path("catalogue"), catalogue.to_string()).unwrap();
        std::fs::write(path("log"), "").unwrap();
        let env = [
            ("REQUIEM_HELPER_FAKE_SEARCH".into(), path("catalogue")),
            ("REQUIEM_HELPER_FAKE_MUSIC_LOG".into(), path("log")),
        ];
        let lab = Lab::new_with(None, |cfg| cfg.helper.env.extend(env)).await;
        let off = &lab.s.providers.no_photos;
        off.store(!commons, std::sync::atomic::Ordering::Relaxed);
        let asked = connect(&lab);
        Self { lab, asked, dir }
    }
    fn knows(&self, catalogue: Value) {
        std::fs::write(self.dir.path().join("catalogue"), catalogue.to_string()).unwrap();
    }
    /// What the helper was asked, one line for each call.
    fn log(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.dir.path().join("log")).unwrap();
        log.lines().map(str::to_owned).collect()
    }
    /// A song of the first library, that came from `video`.
    async fn saved(&self, title: &str, artist: &str, video: &str) {
        self.lab.song(&format!("s-{video}"), 1, title, artist).await;
        let [title, artist, video] = [title, artist, video].map(str::to_owned);
        let write = self.lab.s.store.facts.write(move |c| {
            youtube::keep_video(c, 1, &video, &title, &artist)?;
            Ok(())
        });
        write.unwrap().await.unwrap();
    }
    /// Where the photo of each artist comes from.
    async fn sources(&self, token: &str) -> HashMap<String, Option<String>> {
        let mut out = HashMap::new();
        for (name, (id, cover)) in artists(&self.lab, token).await {
            let of = page(&self.lab, token, &id).await;
            assert_eq!(of["coverArt"], json!(cover), "{name}");
            let from = of["photoCredit"]["page"].as_str().map(str::to_owned);
            assert_eq!(from.is_some(), cover.is_some(), "{name}");
            out.insert(name, from);
        }
        idle(&self.lab).await;
        out
    }
    fn commons(&self) -> usize {
        let asked = self.asked.lock().unwrap();
        let theirs = asked
            .iter()
            .filter(|url| !url.contains("googleusercontent"));
        theirs.count()
    }
}

fn person(name: &str, titles: &[&str]) -> Value {
    json!({"artist": true, "name": name, "titles": titles,
           "image": format!("https://yt3.googleusercontent.com/{}=w2880-h1200-p-l90-rj", name.replace(' ', "-"))})
}
fn credit(name: &str, channel: Option<&str>) -> Value {
    json!({"name": name, "channelId": channel})
}
fn channel_page(id: &str) -> Option<String> {
    Some(format!("https://music.youtube.com/channel/{id}"))
}

/// Three performers of one song: each gets the photo of their own channel, from one question for
/// all of them, and nobody else is asked.
#[tokio::test]
async fn each_performer_of_a_song_gets_the_photo_of_their_own_channel() {
    let tube = Tube::new(json!({
        "credits:trio0000001": [credit("Hijos del Faro", Some(FARO)), credit("NUBE GRIS", Some(NUBE)), credit("Roto", Some(ROTO))],
        format!("page:{FARO}"): person("Hijos del Faro", &[]),
        format!("page:{NUBE}"): person("Nube Gris", &[]),
        format!("page:{ROTO}"): person("Roto", &[]),
    }))
    .await;
    tube.saved("Tres", "Hijos del Faro, Nube Gris, Roto", "trio0000001")
        .await;
    // As Navidrome reads the performers a download is tagged with.
    tube.lab.nd.songs.lock().await[0]["artists"] = json!([
        {"id": "ar-hijosdelfaro", "name": "Hijos del Faro"}, {"id": "ar-nubegris", "name": "Nube Gris"},
        {"id": "ar-roto", "name": "Roto"}]);
    // On an album of the first one, as every download is.
    tube.lab.nd.songs.lock().await[0]["albumArtists"] =
        json!([{"id": "ar-hijosdelfaro", "name": "Hijos del Faro"}]);
    // The library's own picture goes first.
    tube.saved("Propia", "Eco Alto", "propia00001").await;
    tube.lab.nd.songs.lock().await[1]["_portrait"] = json!("ar-eco_00");
    let ana = tube.lab.login("ana").await;
    let found = artists(&tube.lab, &ana).await;
    assert_eq!(found["Eco Alto"].1.as_deref(), Some("ar-eco_00"));
    let covers: HashSet<&String> = found.values().filter_map(|(_, c)| c.as_ref()).collect();
    assert_eq!(covers.len(), 4, "{found:?}");
    for (name, channel) in [
        ("Hijos del Faro", FARO),
        ("Nube Gris", NUBE),
        ("Roto", ROTO),
    ] {
        let of = page(&tube.lab, &ana, &found[name].0).await;
        assert_eq!(
            of["photoCredit"],
            json!({"source": "YouTube Music", "author": null, "license": null, "licenseUrl": null,
                   "page": channel_page(channel)}),
            "{name}"
        );
    }
    let faro = found["Hijos del Faro"].1.as_deref().unwrap();
    assert_eq!(picture(&tube.lab, &ana, faro, 160).await, (200, 192, 256));
    let log = tube.log();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0], "credits trio0000001");
    assert_eq!(tube.commons(), 0);
    // Who the video credits stays, and so does the photo: with a new song of theirs nothing is asked.
    tube.lab.song("s-new", 1, "Otra", "Roto").await;
    tube.lab.s.library.artists.forget_for_tests();
    artists(&tube.lab, &ana).await;
    assert_eq!(tube.log().len(), 2, "{:?}", tube.log());
}

/// A page credited under an artist's name on one of the person's songs is theirs, whatever it is
/// called; of two, the one with the name. Found only by searching, it has to have that name.
#[tokio::test]
async fn a_credited_page_may_have_another_name() {
    let tube = Tube::new(json!({
        "credits:spaced00001": [credit("ToteFaro", Some(FARO))],
        format!("page:{FARO}"): person("TOTE FARO", &[]),
        format!("page:{OTRO}"): person("Otra Gente", &["Salitre"]),
        format!("page:{NUBE}"): person("Nube Gris", &[]),
        "named:Isla": [credit("Isla", Some(OTRO))],
        "songs of:Isla salitre": [{"title": "Salitre", "artists": [credit("Isla", Some(OTRO))]}],
    }))
    .await;
    tube.saved("Uno", "ToteFaro", "spaced00001").await;
    for n in 1..4 {
        let video = format!("both000000{n}");
        tube.saved(&format!("Dos {n}"), "Nube Gris", &video).await;
        // Known since they were downloaded.
        let credits = [youtube::Credited {
            name: "Nube Gris".into(),
            channel_id: Some(if n == 3 { NUBE } else { OTRO }.into()),
        }];
        youtube::keep_credits(&tube.lab.s, &video, &credits).await;
    }
    tube.lab.song("s-isla", 1, "Salitre", "Isla").await;
    let ana = tube.lab.login("ana").await;
    let found = tube.sources(&ana).await;
    assert_eq!(found["ToteFaro"], channel_page(FARO));
    assert_eq!(found["Nube Gris"], channel_page(NUBE));
    assert_eq!(found["Isla"], None);
}

/// The channel of a label, of a person, of somebody else, or of nobody, gives no face; and the name
/// that stands for many is not even asked about.
#[tokio::test]
async fn a_channel_that_is_not_the_artists_gives_no_photo() {
    let tube = Tube::new(json!({
        "credits:label000001": [credit("Voz Perdida", Some(ROTO))],
        "credits:other000001": [credit("Sello Norte", Some(FARO)), credit("Isla", None)],
        "credits:many0000001": [credit("Varios Artistas", Some(NUBE))],
        format!("page:{ROTO}"): json!({"artist": false}),
        format!("page:{FARO}"): person("Sello Norte", &[]),
        format!("page:{NUBE}"): person("Varios Artistas", &["Muchos"]),
    }))
    .await;
    tube.saved("Uno", "Voz Perdida", "label000001").await;
    tube.saved("Dos", "Isla", "other000001").await;
    tube.saved("Muchos", "Varios Artistas", "many0000001").await;
    let ana = tube.lab.login("ana").await;
    let found = tube.sources(&ana).await;
    assert_eq!(found.len(), 3);
    assert!(found.values().all(Option::is_none), "{found:?}");
    let log = tube.log().join("\n");
    assert!(
        !log.contains("many0000001") && !log.contains("Varios"),
        "{log}"
    );
    assert!(
        !tube
            .asked
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.contains("Varios"))
    );
}

/// Without a channel, a name is confirmed with the person's titles. Two that fit are none, and
/// then Wikimedia is asked; when that is not clear either, the default picture stays.
#[tokio::test]
async fn a_name_needs_one_of_the_persons_titles() {
    let tube = Tube::new(json!({
        // A song with that name and title.
        "songs of:Roto trueno lejano": [
            {"title": "Trueno lejano (feat. Mar)", "artists": [credit("Roto", Some(ROTO)), credit("Mar", None)]},
            {"title": "Otra", "artists": [credit("Roto", Some(OTRO))]}],
        format!("page:{ROTO}"): person("Roto", &[]),
        // Two homonyms, and only one of them sings it.
        "named:Eco Alto": [credit("Eco Alto", Some(FARO)), credit("Eco Alto", Some(OTRO)), credit("Eco Alto Trío", Some(NUBE))],
        format!("page:{FARO}"): person("Eco Alto", &["Otra cosa"]),
        format!("page:{OTRO}"): person("Eco Alto", &["Salitre (feat. Mar)"]),
        // Nobody can tell: Wikimedia knows who sings Mar abierto.
        "named:Faro Sur": [credit("Faro Sur", Some(NUBE))],
        format!("page:{NUBE}"): person("Faro Sur", &["Distinta"]),
        // The same song by two of them.
        "songs of:Isla marea": [
            {"title": "Marea", "artists": [credit("Isla", Some("UCisla0000000000000000aa"))]},
            {"title": "Marea", "artists": [credit("Isla", Some("UCisla0000000000000000bb"))]}],
        "page:UCisla0000000000000000aa": person("Isla", &[]),
        "page:UCisla0000000000000000bb": person("Isla", &[]),
    }))
    .await;
    for (n, (title, artist)) in [
        ("Trueno lejano", "Roto"),
        ("Salitre", "Eco Alto"),
        ("Mar abierto", "Faro Sur"),
        ("Marea", "Isla"),
    ]
    .iter()
    .enumerate()
    {
        tube.lab.song(&format!("s-{n}"), 1, title, artist).await;
    }
    let ana = tube.lab.login("ana").await;
    let found = tube.sources(&ana).await;
    assert_eq!(found["Roto"], channel_page(ROTO));
    assert_eq!(found["Eco Alto"], channel_page(OTRO));
    assert_eq!(
        found["Faro Sur"].as_deref(),
        Some("https://commons.wikimedia.org/wiki/File:Foto_3.jpg")
    );
    assert_eq!(found["Isla"], None);
}

/// YouTube Music down: Wikimedia gives what it has for now, nothing is learned about the rest, and
/// the list does not insist. Once it answers, its photos take their place.
#[tokio::test]
async fn youtube_that_does_not_answer_is_not_an_artist_without_photo() {
    let up = json!({
        "credits:faro0000001": [credit("Faro Sur", Some(FARO))],
        "credits:roto0000001": [credit("Roto", Some(ROTO))],
        "credits:isla0000001": null,
        format!("page:{FARO}"): person("Faro Sur", &[]),
        format!("page:{ROTO}"): person("Roto", &[]),
    });
    let mut down = up.clone();
    down["down"] = json!(true);
    let tube = Tube::new(down).await;
    tube.saved("Mar abierto", "Faro Sur", "faro0000001").await;
    tube.saved("Solo", "Roto", "roto0000001").await;
    tube.saved("Marea", "Isla", "isla0000001").await;
    let ana = tube.lab.login("ana").await;
    let found = tube.sources(&ana).await;
    assert!(found["Faro Sur"].as_ref().unwrap().contains("commons"));
    assert_eq!((&found["Roto"], &found["Isla"]), (&None, &None));
    let kept = |tube: &Tube| {
        let read = tube.lab.s.store.cache.read(|c| {
            let mut q =
                c.prepare("SELECT subject,expires_at_ms-? FROM artist_portraits ORDER BY subject")?;
            let rows = q.query_map([now_ms()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<(Option<String>, i64)>>>()?)
        });
        read.unwrap()
    };
    let known = kept(&tube).await.unwrap();
    assert_eq!(known.len(), 1, "only a photo: {known:?}");
    assert!(known[0].1 <= MEANWHILE_MS, "and not for long");
    let count = tube.log().len();
    assert_eq!(count, 1, "{:?}", tube.log());
    artists(&tube.lab, &ana).await;
    assert_eq!(tube.log().len(), count, "it rests");

    // It answers again, but for one video that always fails: the rest is not held by it.
    tube.knows(up);
    tube.lab.s.library.photos.pause_for_tests(false);
    let write = tube.lab.s.store.cache.write(|c| {
        c.execute("UPDATE artist_portraits SET expires_at_ms=0", [])?;
        Ok(())
    });
    write.unwrap().await.unwrap();
    let found = tube.sources(&ana).await;
    assert_eq!(found["Faro Sur"], channel_page(FARO));
    assert_eq!(found["Roto"], channel_page(ROTO));
    assert_eq!(found["Isla"], None);
    let known = kept(&tube).await.unwrap();
    assert!(
        known.iter().all(|(subject, _)| subject.is_some()),
        "{known:?}"
    );
}

/// Switched off by the person, or by the installation: YouTube Music is not asked either.
#[tokio::test]
async fn switched_off_youtube_is_not_asked() {
    let catalogue = json!({
        "credits:faro0000001": [credit("Faro Sur", Some(FARO))],
        format!("page:{FARO}"): person("Faro Sur", &[]),
    });
    let tube = Tube::new(catalogue).await;
    tube.saved("Mar abierto", "Faro Sur", "faro0000001").await;
    let ana = tube.lab.login("ana").await;
    let off = Some(json!({"external": false}));
    let welcome = "/api/home/welcome";
    tube.lab.json(Method::PUT, welcome, &ana, off).await;
    assert_eq!(artists(&tube.lab, &ana).await["Faro Sur"].1, None);
    assert!(tube.log().is_empty() && tube.asked.lock().unwrap().is_empty());
    let on = Some(json!({"external": true}));
    tube.lab.json(Method::PUT, welcome, &ana, on).await;
    let cover = artists(&tube.lab, &ana).await["Faro Sur"].1.clone();
    assert!(cover.is_some());
    assert_eq!(tube.commons(), 0);
}

impl Tube {
    async fn hears(&self, token: &str, n: u32, video: &str, artist: &str) {
        let body = json!({"id": id(n), "started_at": now_ms() / 1000 - 600, "listened_seconds": 100 + n % 100,
            "track": {"source": "youtube", "source_id": video, "title": format!("Canción {n}"),
                      "artist": artist, "duration": 200}});
        let path = "/api/listening/events";
        let (status, v) = self.lab.json(Method::POST, path, token, Some(body)).await;
        assert_eq!(status, 202, "{v}");
    }
    async fn statistics(&self, token: &str) -> Value {
        let path = "/api/listening/summary?period=week";
        let (status, v) = self.lab.json(Method::GET, path, token, None).await;
        assert_eq!(status, 200, "{v}");
        v
    }
    /// The artists of the statistics with their page, once nothing is being looked for.
    async fn heard(&self, token: &str) -> Vec<(String, Option<String>)> {
        for _ in 0..5 {
            if self.statistics(token).await["pending"] != json!(true) {
                break;
            }
            idle(&self.lab).await;
        }
        let v = self.statistics(token).await;
        assert_eq!(v["pending"], Value::Null, "{v}");
        let all = v["artists"].as_array().unwrap().iter();
        all.map(|a| {
            let channel = a["channelId"].as_str().map(str::to_owned);
            assert_eq!(channel.is_some(), a["coverArt"].is_string(), "{a}");
            (a["name"].as_str().unwrap().to_owned(), channel)
        })
        .collect()
    }
}

/// Artists somebody only listened to: each one counts, with the photo of the page their song
/// credits. Everything is asked once, and nobody is looked for by name.
#[tokio::test]
async fn who_somebody_listened_to_gets_the_photo_of_their_own_page() {
    let tube = Tube::new(json!({
        "credits:trio0000001": [credit("Faro Sur", Some(FARO)), credit("NUBE GRIS", Some(NUBE)), credit("Eco", None)],
        "credits:gone0000001": [],
        "credits:label000001": [credit("Voz Perdida", Some(ROTO))],
        "credits:other000001": [credit("Isla", Some(OTRO))],
        format!("page:{FARO}"): person("Faro Sur", &[]),
        format!("page:{NUBE}"): person("Nube Gris", &[]),
        format!("page:{ROTO}"): json!({"artist": false}),
        format!("page:{OTRO}"): person("Otra gente", &[]),
        "named:Eco": [credit("Eco", Some(NUBE))],
    }))
    .await;
    let ana = tube.lab.login("ana").await;
    tube.hears(&ana, 5, "trio0000001", "Faro Sur, NUBE GRIS, Eco")
        .await;
    tube.hears(&ana, 4, "gone0000001", "Sal Fina, Mar").await;
    tube.hears(&ana, 3, "label000001", "Voz Perdida").await;
    tube.hears(&ana, 2, "other000001", "Isla").await;
    let first = tube.statistics(&ana).await;
    assert_eq!(first["pending"], json!(true), "nothing waits: {first}");
    assert_eq!(first["artists"][0]["name"], "Faro Sur");
    assert_eq!(first["distinct"], 4);
    let found = tube.heard(&ana).await;
    let one = |name: &str, page: Option<&str>| (name.to_owned(), page.map(str::to_owned));
    assert_eq!(
        found,
        [
            one("Faro Sur", Some(FARO)),
            one("Eco", None),
            one("NUBE GRIS", Some(NUBE)),
            one("Sal Fina", None),
            one("Voz Perdida", None),
            one("Isla", Some(OTRO)),
        ]
    );
    let v = tube.statistics(&ana).await;
    let cover = v["artists"][0]["coverArt"].as_str().unwrap();
    assert_eq!(picture(&tube.lab, &ana, cover, 160).await, (200, 192, 256));
    assert_ne!(v["artists"][2]["coverArt"], json!(cover));
    // Not Wikimedia, nor a name, nor anything twice: also what was not there.
    let log = tube.log();
    assert_eq!(tube.commons(), 0);
    assert!(
        log.iter()
            .all(|line| line.starts_with("credits ") || line.starts_with("page")),
        "{log:?}"
    );
    assert_eq!(
        log.iter()
            .filter(|line| line.starts_with("credits "))
            .count(),
        1,
        "{log:?}"
    );
    let bruno = tube.lab.login("bruno").await;
    tube.hears(&bruno, 1, "trio0000001", "Faro Sur").await;
    assert_eq!(tube.heard(&bruno).await.len(), 3);
    assert_eq!(tube.log().len(), log.len(), "{:?}", tube.log());
}

/// Switched off, or down: the statistics are the ones of the texts, and nobody insists.
#[tokio::test]
async fn statistics_without_youtube_are_the_ones_of_the_texts() {
    let up = json!({
        "credits:trio0000001": [credit("Faro Sur", Some(FARO)), credit("Mar", None)],
        format!("page:{FARO}"): person("Faro Sur", &[]),
    });
    let mut down = up.clone();
    down["down"] = json!(true);
    let tube = Tube::new(down).await;
    let ana = tube.lab.login("ana").await;
    tube.hears(&ana, 5, "trio0000001", "Faro Sur, Mar").await;
    let switch = async |on: bool| {
        let body = Some(json!({ "external": on }));
        tube.lab
            .json(Method::PUT, "/api/home/welcome", &ana, body)
            .await;
    };
    let alone = |page: Option<&str>| [("Faro Sur".to_owned(), page.map(str::to_owned))];
    switch(false).await;
    assert_eq!(tube.heard(&ana).await, alone(None));
    assert!(tube.log().is_empty());
    switch(true).await;
    assert_eq!(tube.heard(&ana).await, alone(None));
    let asked = tube.log().len();
    assert!(asked > 0);
    assert_eq!(tube.heard(&ana).await, alone(None));
    assert_eq!(tube.log().len(), asked, "it rests");
    tube.knows(up);
    tube.lab.s.library.photos.pause_for_tests(false);
    let found = tube.heard(&ana).await;
    assert_eq!(found.len(), 2);
    assert_eq!(found[0], alone(Some(FARO))[0]);
    // What is known of the song stays; the photo is not shown while it is off.
    switch(false).await;
    let found = tube.heard(&ana).await;
    assert_eq!((found.len(), &found[0].1), (2, &None));
}

/// Videos that never answer, more than one visit asks about, do not hold the ones after them.
#[tokio::test]
async fn videos_that_say_nothing_leave_their_place_to_the_rest() {
    let mut catalogue = json!({
        "credits:last0000001": [credit("Faro Sur", Some(FARO)), credit("Mar", None)],
        format!("page:{FARO}"): person("Faro Sur", &[]),
    });
    let videos: Vec<String> = (10..70).map(|n| format!("gone00000{n}")).collect();
    for (n, video) in videos.iter().enumerate() {
        // One of each batch answers: the source is not down.
        catalogue[format!("credits:{video}")] = if n % 10 == 0 { json!([]) } else { Value::Null };
    }
    let tube = Tube::new(catalogue).await;
    let ana = tube.lab.login("ana").await;
    tube.hears(&ana, 1, "last0000001", "Faro Sur").await;
    for (n, video) in videos.iter().enumerate() {
        for again in [100, 200] {
            tube.hears(&ana, again + n as u32, video, "Alguien").await;
        }
    }
    let names: Vec<String> = tube
        .heard(&ana)
        .await
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["Alguien", "Faro Sur", "Mar"]);
    let asked = tube.log().join(" ");
    assert!(
        videos.iter().all(|video| asked.matches(video).count() == 1),
        "{asked}"
    );
}

// A whole library ----------------------------------------------------------------------------------

/// One visit to the list looks for everybody it lacks, the ones with more songs first, and the
/// next visits ask nothing again.
#[tokio::test]
async fn one_visit_looks_for_the_whole_library() {
    const ARTISTS: usize = 1010;
    let tube = Tube::with(json!({}), false).await;
    for n in 0..ARTISTS + 9 {
        // The last one of the library has ten songs.
        let artist = format!("Isla {}", n.min(ARTISTS - 1));
        let (id, title) = (format!("s-{n:05}"), format!("Canto {n}"));
        tube.lab.song(&id, 1, &title, &artist).await;
    }
    let ana = tube.lab.login("ana").await;
    let list = "/api/library/requiemArtists";
    let (_, v) = tube.lab.json(Method::GET, list, &ana, None).await;
    let sent = &v["subsonic-response"]["artists"];
    assert_eq!(
        sent["index"][0]["artist"].as_array().unwrap().len(),
        ARTISTS
    );
    assert!(sent["photosSince"].is_i64(), "more are on their way");
    idle(&tube.lab).await;
    let log = tube.log();
    let named: Vec<&str> = log
        .iter()
        .filter_map(|line| line.strip_prefix("named "))
        .flat_map(|line| line.split(" | "))
        .collect();
    assert_eq!(named.iter().collect::<HashSet<_>>().len(), ARTISTS);
    assert_eq!(named.len(), ARTISTS, "nobody twice");
    let most = format!("Isla {}", ARTISTS - 1);
    assert!(
        named[..BATCH].contains(&most.as_str()),
        "{:?}",
        &named[..BATCH]
    );
    let (_, v) = tube.lab.json(Method::GET, list, &ana, None).await;
    idle(&tube.lab).await;
    assert_eq!(
        v["subsonic-response"]["artists"]["photosSince"],
        Value::Null
    );
    assert_eq!(tube.log().len(), log.len());
}

/// YouTube Music fails while a library is being looked for: everybody waits for it to rest, and goes
/// on without another visit.
#[tokio::test]
async fn a_rest_does_not_need_another_visit() {
    const ARTISTS: usize = 20;
    let mut up = json!({});
    for n in 10..10 + ARTISTS {
        let id = format!("UCisla{n}0000000000000000");
        up[format!("credits:isla00000{n}")] = json!([credit(&format!("Isla {n}"), Some(&id))]);
        up[format!("page:{id}")] = person(&format!("Isla {n}"), &[]);
    }
    let mut down = up.clone();
    down["down"] = json!(true);
    let tube = Tube::with(down, false).await;
    for n in 10..10 + ARTISTS {
        let video = format!("isla00000{n}");
        tube.saved(&format!("Canto {n}"), &format!("Isla {n}"), &video)
            .await;
    }
    let ana = tube.lab.login("ana").await;
    assert!(
        artists(&tube.lab, &ana)
            .await
            .values()
            .all(|a| a.1.is_none())
    );
    let asked = tube.log().len();
    let news = async || {
        let path = "/api/library/requiemArtistPhotos?since=0";
        let (_, v) = tube.lab.json(Method::GET, path, &ana, None).await;
        let v = &v["subsonic-response"]["photos"];
        (v["found"].as_object().unwrap().len(), v["pending"].clone())
    };
    assert_eq!(news().await, (0, json!(true)), "they wait");
    assert_eq!(tube.log().len(), asked, "and nobody insists");
    tube.knows(up);
    tube.lab.s.library.photos.pause_for_tests(false);
    idle(&tube.lab).await;
    assert_eq!(news().await, (ARTISTS, json!(false)));
}

/// A source that fails again and again is left alone until somebody comes back.
#[tokio::test]
async fn nobody_waits_for_ever() {
    let tube = Tube::with(json!({"down": true}), false).await;
    for n in 0..20 {
        let (id, artist) = (format!("s-{n}"), format!("Isla {n}"));
        tube.lab.song(&id, 1, "Canto", &artist).await;
    }
    let ana = tube.lab.login("ana").await;
    artists(&tube.lab, &ana).await;
    for _ in 0..RESTS + 2 {
        tube.lab.s.library.photos.pause_for_tests(false);
        idle(&tube.lab).await;
    }
    let photos = &tube.lab.s.library.photos;
    let state = |waiting: &Waiting| (waiting.running, waiting.len());
    assert_eq!(state(&photos.lock()), (false, 0));
    let asked = tube.log().len();
    assert!(asked <= 2 * RESTS, "{asked}");
    photos.pause_for_tests(false);
    artists(&tube.lab, &ana).await;
    assert!(tube.log().len() > asked, "a visit asks again");
}

/// What somebody is looking at goes before the lists, whichever source it waits for.
#[tokio::test]
async fn what_somebody_looks_at_goes_first() {
    let tube = Tube::new(json!({})).await;
    let one = |n: u8, open: bool| Wanted {
        account: 1,
        evidence: [n; 16],
        who: Heard::new(format!("Isla {n}"), Vec::new(), Vec::new()),
        titles: Vec::new(),
        videos: Vec::new(),
        channel: None,
        open,
        failed: 0,
    };
    let order = || {
        let turn = next(&tube.lab.s);
        let now = tube.lab.s.library.photos.lock().now.clone();
        (turn.is_some(), now.iter().map(|e| e[0]).collect::<Vec<_>>())
    };
    {
        let mut waiting = tube.lab.s.library.photos.lock();
        waiting.first.extend((1..=16).map(|n| one(n, false)));
        waiting.second.push_back((one(20, true), true));
        waiting.second.push_back((one(21, false), true));
    }
    assert_eq!(order(), (true, vec![20]));
    let first: Vec<u8> = (1..=15).collect();
    assert_eq!(order(), (true, first));
    tube.lab
        .s
        .library
        .photos
        .lock()
        .first
        .push_front(one(30, true));
    assert_eq!(order(), (true, vec![30, 16]));
    assert_eq!(order(), (true, vec![21]));
    assert_eq!(order(), (false, vec![]));
}

/// What YouTube Music said is not asked again after a restart, though Wikimedia was still to come.
#[tokio::test]
async fn a_restart_goes_on_where_it_was() {
    let tube = Tube::new(json!({})).await;
    tube.lab.song("s-1", 1, "Mar abierto", "Faro Sur").await;
    let well = tube.lab.s.providers.fake.lock().unwrap().clone();
    *tube.lab.s.providers.fake.lock().unwrap() =
        Some(Arc::new(|_: &HttpRequest| Err(TransportError::TimedOut)));
    let ana = tube.lab.login("ana").await;
    assert_eq!(artists(&tube.lab, &ana).await["Faro Sur"].1, None);
    let asked = tube.log().len();
    assert!(asked > 0);
    *tube.lab.s.providers.fake.lock().unwrap() = well;
    *tube.lab.s.library.photos.lock() = Waiting::default();
    assert!(artists(&tube.lab, &ana).await["Faro Sur"].1.is_some());
    assert_eq!(tube.log().len(), asked, "{:?}", tube.log());
}

/// A list that is open gets the photos as they are found, without reading the library again, and
/// only its own.
#[tokio::test]
async fn an_open_list_completes_itself() {
    let tube = Tube::new(json!({
        "credits:faro0000001": [credit("Faro Sur", Some(FARO))],
        format!("page:{FARO}"): person("Faro Sur", &[]),
    }))
    .await;
    tube.saved("Uno", "Faro Sur", "faro0000001").await;
    let (ana, bruno) = (tube.lab.login("ana").await, tube.lab.login("bruno").await);
    let list = "/api/library/requiemArtists";
    let (_, v) = tube.lab.json(Method::GET, list, &ana, None).await;
    let sent = v["subsonic-response"]["artists"].clone();
    let artist = &sent["index"][0]["artist"][0];
    assert_eq!(artist["coverArt"], Value::Null);
    let since = sent["photosSince"].as_i64().expect("one is on its way");
    idle(&tube.lab).await;
    let walks = tube.lab.calls("search3").await.len();
    tube.lab.s.library.artists.forget_for_tests();
    let news = async |token: &str, since: i64| {
        let path = format!("/api/library/requiemArtistPhotos?since={since}");
        let (status, v) = tube.lab.json(Method::GET, &path, token, None).await;
        assert_eq!(status, 200, "{v}");
        v["subsonic-response"]["photos"].clone()
    };
    let told = news(&ana, since).await;
    assert_eq!(told["pending"], json!(false));
    let cover = told["found"][artist["id"].as_str().unwrap()].as_str();
    assert_eq!(picture(&tube.lab, &ana, cover.unwrap(), 160).await.0, 200);
    let mark = told["mark"].as_i64().unwrap();
    assert!(mark >= since);
    assert_eq!(news(&ana, mark + 2 * OVERLAP_MS).await["found"], json!({}));
    assert_eq!(news(&bruno, 0).await["found"], json!({}));
    assert_eq!(tube.lab.calls("search3").await.len(), walks);
    let bad = "/api/library/requiemArtistPhotos";
    assert_eq!(tube.lab.json(Method::GET, bad, &ana, None).await.0, 422);
}

/// Accounts take turns, and an open page goes first.
#[test]
fn a_big_library_does_not_make_the_rest_wait() {
    let of = |one: &(i64, bool, u32)| (one.0, one.1);
    let mut queue: VecDeque<(i64, bool, u32)> = (0..5).map(|n| (1, false, n)).collect();
    queue.extend([(2, false, 5), (2, false, 6)]);
    let mut order = Vec::new();
    let mut last = 0;
    while !queue.is_empty() {
        if order.len() == 2 {
            queue.push_front((1, true, 9));
        }
        let batch = one_account(&mut queue, 2, last, of);
        last = batch[0].0;
        order.push(batch.iter().map(|one| one.2).collect::<Vec<_>>());
    }
    assert_eq!(order, [vec![0, 1], vec![5, 6], vec![9, 2], vec![3, 4]]);
}

// Chosen by hand -----------------------------------------------------------------------------------

/// Sends a photo for an artist, an address or an image, and gives the answer.
async fn choose(lab: &Lab, token: &str, id: &str, kind: &str, body: Vec<u8>) -> (u16, Value) {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/artist-photos/{id}"))
        .header("x-session-id", token)
        .header(header::CONTENT_TYPE, kind)
        .body(axum::body::Body::from(body))
        .unwrap();
    let response = lab.s.router().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    let body = serde_json::from_slice(&body.unwrap()).unwrap_or(Value::Null);
    (status, body)
}
fn link(to: &str) -> Vec<u8> {
    json!({ "link": to }).to_string().into_bytes()
}
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([9, 90, 200]));
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// The photo a person chooses goes before any other, for them alone, and stays without a cache or
/// a provider until they take it back.
#[tokio::test]
async fn a_chosen_photo_goes_first_and_stays() {
    let tube = Tube::new(json!({
        "credits:faro0000001": [credit("Faro Sur", Some(FARO))],
        format!("page:{FARO}"): person("Faro Sur", &[]),
        format!("page:{NUBE}"): person("Otro nombre", &[]),
    }))
    .await;
    let lab = &tube.lab;
    tube.saved("Uno", "Faro Sur", "faro0000001").await;
    tube.saved("Propia", "Eco Alto", "propia00001").await;
    lab.nd.songs.lock().await[1]["_portrait"] = json!("ar-eco_00");
    lab.song("s-b", 2, "Uno", "Faro Sur").await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let before = artists(lab, &ana).await;
    let (faro, eco) = (&before["Faro Sur"], &before["Eco Alto"]);
    // The page has another name, and that is the person's to say.
    let page_of = format!("https://music.youtube.com/channel/{NUBE}?si=abc");
    let (status, v) = choose(lab, &ana, &faro.0, "application/json", link(&page_of)).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = choose(lab, &ana, &eco.0, "image/png", png(1200, 800)).await;
    assert_eq!(status, 200, "{v}");
    let now = artists(lab, &ana).await;
    let chosen = now["Eco Alto"].1.clone().unwrap();
    assert_eq!(json!(chosen), v["coverArt"], "before the library's own");
    assert_ne!(now["Faro Sur"].1, faro.1);
    assert_eq!(picture(lab, &ana, &chosen, 500).await, (200, 500, 333));
    assert_eq!(picture(lab, &ana, &chosen, 160).await, (200, 256, 170));
    let of = page(lab, &ana, &faro.0).await;
    assert_eq!(of["photoChosen"], json!(true));
    assert_eq!(of["photoCredit"]["page"], json!(channel_page(NUBE)));
    assert_eq!(page(lab, &ana, &eco.0).await["photoCredit"], Value::Null);
    // Nobody else's.
    assert_eq!(picture(lab, &bruno, &chosen, 160).await.0, 404);
    let theirs = artists(lab, &bruno).await["Faro Sur"].1.clone();
    assert_eq!(theirs, faro.1);
    // Without the cache, and with the providers off.
    let empty = lab.s.store.cache.write(|c| {
        c.execute("DELETE FROM artist_photos", [])?;
        Ok(())
    });
    empty.unwrap().await.unwrap();
    let off = Some(json!({"external": false}));
    lab.json(Method::PUT, "/api/home/welcome", &ana, off).await;
    let cover = now["Faro Sur"].1.clone().unwrap();
    assert_eq!(
        artists(lab, &ana).await["Faro Sur"].1.as_ref(),
        Some(&cover)
    );
    assert_eq!(picture(lab, &ana, &cover, 500).await.0, 200);
    let (status, _) = choose(lab, &ana, &faro.0, "application/json", link(&page_of)).await;
    assert_eq!(status, 409, "no provider is asked");
    let gone = format!("/api/artist-photos/{}", eco.0);
    assert_eq!(lab.json(Method::DELETE, &gone, &ana, None).await.0, 200);
    let after = artists(lab, &ana).await;
    assert_eq!(after["Eco Alto"].1, eco.1);
    assert_eq!(picture(lab, &ana, &chosen, 160).await.0, 404);
}

/// What cannot be a photo is refused with its reason, and changes nothing.
#[tokio::test]
async fn a_choice_that_is_no_photo_is_refused() {
    let tube = Tube::new(json!({ format!("page:{ROTO}"): json!({"artist": false}) })).await;
    let lab = &tube.lab;
    lab.song("s-1", 1, "Uno", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let id = artists(lab, &ana).await["Faro Sur"].0.clone();
    let not_an_artist = format!("https://music.youtube.com/channel/{ROTO}");
    let other_site = format!("https://example.org/channel/{FARO}");
    let wide = png(6000, 4001);
    for (kind, body, status, why) in [
        ("application/json", link("hola"), 422, "not the address"),
        (
            "application/json",
            link("https://youtu.be/abcdefghijk"),
            422,
            "not the address",
        ),
        (
            "application/json",
            link(&other_site),
            422,
            "not the address",
        ),
        (
            "application/json",
            link(&not_an_artist),
            422,
            "not of an artist",
        ),
        ("application/json", b"{}".to_vec(), 422, ""),
        ("application/json", link(&"x".repeat(5000)), 422, ""),
        ("image/png", b"hola".to_vec(), 422, "choose a JPEG"),
        ("image/png", vec![0; (8 << 20) + 1], 413, "8 MiB"),
        ("image/png", wide, 413, "24 megapixels"),
    ] {
        let (got, v) = choose(lab, &ana, &id, kind, body).await;
        assert_eq!(got, status, "{why}: {v}");
        assert!(v["detail"].as_str().unwrap_or("").contains(why), "{v}");
    }
    let (status, _) = choose(lab, &ana, "credit-none", "image/png", png(9, 9)).await;
    assert_eq!(status, 404);
    tube.knows(json!({"down": true}));
    let address = format!("https://music.youtube.com/channel/{FARO}");
    let (status, _) = choose(lab, &ana, &id, "application/json", link(&address)).await;
    assert_eq!(status, 503);
    let of = page(lab, &ana, &id).await;
    assert_eq!(
        (&of["coverArt"], &of["photoChosen"]),
        (&Value::Null, &Value::Null)
    );
}
