//! Inicio's generated lists (#88) end to end: listens in the store, the library fixture's
//! Navidrome, the helper's fake YouTube Music and a fake provider transport in place of
//! MusicBrainz and ListenBrainz. The refusals and the empty account are compared with 0.X in
//! tests/reference (`home-lists`).
use super::*;
use crate::library::tests::Lab;
use axum::http::Method;
use requiem_providers::{HttpRequest, HttpResponse};

const SEED: &str = "11111111-1111-4111-8111-111111111111";
const SIMILAR: &str = "22222222-2222-4222-8222-222222222222";
const RADIO: &str = "33333333-3333-4333-8333-333333333333";
const POPULAR: &str = "66666666-6666-4666-8666-666666666666";
pub(super) const DAY: i64 = 24 * 3600 * 1000;

pub(super) fn answer(
    body: Value,
) -> std::result::Result<HttpResponse, requiem_providers::TransportError> {
    Ok(HttpResponse {
        status: 200,
        headers: vec![],
        body: body.to_string().into_bytes(),
    })
}

/// MusicBrainz knows Faro Sur and its songs, ListenBrainz relates Ola Lenta to it and its radio
/// proposes Ola Lenta's «Brisa». Every request is logged.
fn providers(lab: &Lab) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
        log.lock().unwrap().push(r.url.clone());
        let url = r.url.as_str();
        if url.contains("/ws/2/artist/?query=") {
            answer(json!({"artists": [{"id": SEED, "name": "Faro Sur", "score": 100}]}))
        } else if url.contains("/ws/2/recording?artist=") {
            answer(
                json!({"recordings": [{"title": "Mar abierto"}, {"title": "Mar cerrado"}],
                          "recording-count": 2}),
            )
        } else if url.contains("/similar-artists/") {
            answer(json!([{"artist_mbid": SIMILAR, "name": "Ola Lenta", "score": 500}]))
        } else if url.contains("/ws/2/artist/") {
            answer(json!({"id": SEED, "name": "x", "genres": [{"count": 3, "name": "hip hop"}]}))
        } else if url.contains("/1/lb-radio/tags?") {
            answer(json!([{"percent": 90, "recording_mbid": POPULAR}]))
        } else if url.contains(POPULAR) {
            answer(
                json!({POPULAR: {"recording": {"name": "Clásico", "length": 200000},
                                    "artist": {"name": "Nube Gris", "artists": []}}}),
            )
        } else if url.contains("/1/lb-radio/") {
            answer(
                json!({"Ola Lenta": [{"recording_mbid": RADIO, "similar_artist_mbid": SIMILAR,
                                          "similar_artist_name": "Ola Lenta",
                                          "total_listen_count": 10}]}),
            )
        } else if url.contains("/1/metadata/recording/") {
            answer(
                json!({RADIO: {"recording": {"name": "Brisa", "length": 200000},
                                  "artist": {"name": "Ola Lenta",
                                             "artists": [{"artist_mbid": SIMILAR,
                                                          "name": "Ola Lenta"}]},
                                  "release": {"name": "Costa"}}}),
            )
        } else {
            Err(requiem_providers::TransportError::Unreachable)
        }
    }));
    asked
}

/// `times` plays of a library song by `artist`, `days_ago` days ago.
pub(super) async fn listen(
    lab: &Lab,
    account: i64,
    id: &str,
    title: &str,
    artist: &str,
    days_ago: i64,
    times: u8,
) {
    lab.nd.heard.lock().await.insert(id.to_owned());
    let track: catalog::Track = serde_json::from_value(json!({
        "source": "navidrome", "source_id": id, "title": title, "artist": artist,
        "album": "Costa", "duration": 200.0,
    }))
    .unwrap();
    lab.s
        .store
        .facts
        .write(move |c| {
            let now = now_ms();
            let (track_id, report) = catalog::intern(c, &track, now)?;
            for n in 0..times {
                let mut event = [0u8; 16];
                event[..8].copy_from_slice(&(track_id as u64).to_be_bytes());
                event[8] = n;
                event[9] = days_ago as u8;
                c.execute(
                    "INSERT INTO listens(account_id,event_id,track_id,report_id,played_at_ms,
                     received_at_ms,listened_ms,content_hash) VALUES(?,?,?,?,?,?,200000,?)",
                    params![
                        account,
                        &event[..],
                        track_id,
                        report,
                        now - days_ago * DAY - i64::from(n) * 60_000,
                        now,
                        &[0u8; 16][..]
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
}

async fn settled(lab: &Lab, token: &str) -> Value {
    let begin = Instant::now();
    loop {
        let (status, v) = lab
            .json(Method::GET, "/api/home/playlists", token, None)
            .await;
        assert_eq!(status, 200, "{v}");
        if v["status"]["updating"] == json!(false) && !v["status"]["checked"].is_null() {
            return v;
        }
        assert!(begin.elapsed() < Duration::from_secs(60), "{v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn list<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v["playlists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == key)
}

async fn fixture() -> (Lab, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let search = dir.path().join("search.json");
    let song = |video: &str, title: &str| {
        json!({"videoId": video, "title": title, "channel": "Ola Lenta", "duration": 200,
               "album": "Costa", "thumbnail": format!("https://img.example/{video}.jpg")})
    };
    std::fs::write(
        &search,
        json!({"Ola Lenta": [song("vid00000001", "Brisa"), song("vid00000002", "Marea"),
                             song("vid00000003", "Resaca")],
               "Faro Sur": [
                   {"videoId": "vid00000004", "title": "Mar abierto", "channel": "Faro Sur", "duration": 200},
                   {"videoId": "vid00000005", "title": "Mar cerrado", "channel": "Faro Sur", "duration": 200}],
               "Nube Gris Clásico": [
                   {"videoId": "vid00000006", "title": "Clásico", "channel": "Nube Gris", "duration": 200}],
               "songs:UCfaro": [{"videoId": "vid00000004", "title": "Mar abierto"}]})
        .to_string(),
    )
    .unwrap();
    let catalogue = search.clone();
    let lab = Lab::new_with(None, move |cfg| {
        cfg.helper.env.push((
            "REQUIEM_HELPER_FAKE_SEARCH".into(),
            catalogue.to_string_lossy().into_owned(),
        ));
    })
    .await;
    (lab, dir)
}

#[tokio::test]
async fn an_account_gets_its_mix_artists_history_and_weekly_list() {
    let (lab, _dir) = fixture().await;
    let asked = providers(&lab);
    lab.nd.songs.lock().await.push(json!({
        "id": "nd-brisa", "title": "Brisa", "artist": "Ola Lenta", "album": "Costa",
        "duration": 200, "_lib": 1, "_path": "Ola Lenta/Brisa.mp3"}));
    let ana = lab.login("ana").await;
    for n in 0..5 {
        let title = if n == 0 {
            "Mar abierto".to_owned()
        } else {
            format!("Ola {n}")
        };
        listen(&lab, 1, &format!("nd-faro-{n}"), &title, "Faro Sur", 1, 3).await;
        listen(
            &lab,
            1,
            &format!("nd-old-{n}"),
            &format!("Vieja {n}"),
            "Nube Gris",
            90,
            3,
        )
        .await;
    }

    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "ready", "{v}");
    assert_eq!(v["status"]["error"], Value::Null, "{v}");
    let keys: Vec<&str> = v["playlists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    let mix = format!("similar:{SEED}");
    assert_eq!(
        keys,
        ["daily", "weekly", mix.as_str(), "repeat", "rediscover"],
        "{v}"
    );
    // Offered, not built: the person activates it.
    assert_eq!(list(&v, "weekly").unwrap()["state"], "inactive");
    assert_eq!(list(&v, "weekly").unwrap()["count"], 0);
    let mix_list = list(&v, &mix).unwrap();
    assert_eq!(mix_list["name"], "Mix Faro Sur");
    assert_eq!(mix_list["kind"], "similar");
    assert_eq!(
        mix_list["description"],
        "Artistas similares a Faro Sur: Ola Lenta."
    );
    // The library's «Brisa» first; YouTube fills up to three songs, without repeating a title.
    let (status, detail) = lab
        .json(
            Method::GET,
            &format!("/api/home/playlists/{mix}"),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 200, "{detail}");
    let songs: Vec<(&str, &str)> = detail["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["track"]["source"].as_str().unwrap(),
                i["track"]["title"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        songs,
        [
            ("navidrome", "Brisa"),
            ("youtube", "Marea"),
            ("youtube", "Resaca")
        ]
    );
    assert_eq!(
        detail["covers"][1]["cover"],
        "https://img.example/vid00000002.jpg"
    );
    assert_eq!(list(&v, "repeat").unwrap()["count"], 5);
    assert_eq!(list(&v, "repeat").unwrap()["kind"], "history");
    assert_eq!(list(&v, "rediscover").unwrap()["count"], 5);
    let (_, artists) = lab.json(Method::GET, "/api/home/artists", &ana, None).await;
    assert_eq!(
        artists,
        json!({"artists": [{"name": "Ola Lenta", "channelId": "UC0", "thumbnail": null,
                            "similarTo": "Faro Sur"}]})
    );
    // Only catalogue names and identifiers left the server.
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .all(|url| !url.contains("ana") && !url.contains("nd-"))
    );

    // Activating builds it at once; a manual update right after waits a minute.
    let (status, v) = lab.json(Method::POST, "/api/home/weekly", &ana, None).await;
    assert_eq!(status, 202, "{v}");
    let (status, v) = lab
        .json(Method::POST, "/api/home/playlists/refresh", &ana, None)
        .await;
    assert!(
        status == 429 || v["status"]["updating"] == json!(true),
        "{status} {v}"
    );
    let v = settled(&lab, &ana).await;
    let weekly = list(&v, "weekly").unwrap();
    assert_eq!(weekly["state"], "ready", "{v}");
    assert_eq!(weekly["count"], 1, "{v}");
    let report = &v["status"]["weekly"];
    assert_eq!(report["proposed"], 1, "{v}");
    assert_eq!(report["local"], 1, "{v}");
    assert_eq!(report["listed"], 1, "{v}");
    let (_, detail) = lab
        .json(Method::GET, "/api/home/playlists/weekly", &ana, None)
        .await;
    assert_eq!(detail["items"][0]["track"]["source_id"], "nd-brisa");
    assert_eq!(detail["items"][0]["wanted"], json!(["Ola Lenta", "Brisa"]));

    // Saving makes an independent mixed playlist named after the list and its day.
    let (status, saved) = lab
        .json(Method::POST, "/api/home/playlists/weekly/save", &ana, None)
        .await;
    assert_eq!(status, 201, "{saved}");
    assert_eq!(saved["count"], 1);
    assert!(
        saved["name"]
            .as_str()
            .unwrap()
            .starts_with("Requiem semanal · "),
        "{saved}"
    );
    let (status, _) = lab
        .json(
            Method::GET,
            &format!("/api/mixed-playlists/{}", saved["id"].as_str().unwrap()),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 200);

    // Another account sees none of it.
    let bruno = lab.login("bruno").await;
    let (status, _) = lab
        .json(Method::GET, "/api/home/playlists/weekly", &bruno, None)
        .await;
    assert_eq!(status, 404);
    let (_, artists) = lab
        .json(Method::GET, "/api/home/artists", &bruno, None)
        .await;
    assert_eq!(artists, json!({"artists": []}));
}

fn keys(v: &Value) -> Vec<&str> {
    let lists = v["playlists"].as_array().unwrap().iter();
    lists.map(|p| p["key"].as_str().unwrap()).collect()
}

async fn songs(lab: &Lab, token: &str, key: &str) -> Vec<String> {
    let path = format!("/api/home/playlists/{key}");
    let (status, v) = lab.json(Method::GET, &path, token, None).await;
    assert_eq!(status, 200, "{v}");
    let items = v["items"].as_array().unwrap().iter();
    items
        .map(|i| i["track"]["source_id"].as_str().unwrap().to_owned())
        .collect()
}

/// A new account without a single listen gets lists from what it says in the welcome.
#[tokio::test]
async fn the_welcome_gives_a_new_account_its_first_lists() {
    let (lab, _dir) = fixture().await;
    let asked = providers(&lab);
    let ana = lab.login("ana").await;
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "insufficient_profile");
    assert!(keys(&v).is_empty(), "{v}");
    let welcome = "/api/home/welcome";
    let (_, v) = lab.json(Method::GET, welcome, &ana, None).await;
    assert_eq!(
        (&v["pending"], &v["external"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(v["profile"], "balanced");
    let answers = json!({"artists": [{"name": "Faro Sur", "channelId": "UCfaro"}],
                         "genres": ["hip-hop"], "profile": "discovery"});
    let (status, v) = lab
        .json(Method::PUT, welcome, &ana, Some(answers.clone()))
        .await;
    assert_eq!((status, &v["pending"]), (200, &json!(false)), "{v}");
    for key in ["artists", "genres", "profile"] {
        assert_eq!(v[key], answers[key]);
    }

    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "ready", "{v}");
    let mix = format!("similar:{SEED}");
    assert_eq!(keys(&v), ["daily", "weekly", mix.as_str(), "genre:hip-hop"]);
    // Both artists make hip hop; a popular song completes a chosen genre with few artists.
    let genre = list(&v, "genre:hip-hop").unwrap();
    assert_eq!(
        (&genre["name"], &genre["kind"]),
        (&json!("Mix Hip hop"), &json!("genre"))
    );
    assert_eq!(genre["description"], "Canciones de Faro Sur y Ola Lenta.");
    let found = songs(&lab, &ana, "genre:hip-hop").await;
    assert_eq!(
        found,
        [
            "vid00000004",
            "vid00000001",
            "vid00000005",
            "vid00000002",
            "vid00000003",
            "vid00000006"
        ]
    );
    let mut daily = songs(&lab, &ana, "daily").await;
    daily.sort();
    assert_eq!(daily.len(), 6, "{daily:?}");
    // The channel says who the artist is; only names and genres were asked for.
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .all(|url| !url.contains("UCfaro"))
    );

    // The answers can change one by one, and skipping keeps them.
    let (_, v) = lab
        .json(Method::PUT, welcome, &ana, Some(json!({"external": false})))
        .await;
    assert_eq!(
        (&v["external"], &v["genres"]),
        (&json!(false), &json!(["hip-hop"]))
    );
    let before = asked.lock().unwrap().len();
    settled(&lab, &ana).await;
    assert_eq!(
        asked.lock().unwrap().len(),
        before,
        "nothing leaves any more"
    );
    for body in [
        json!({"genres": ["polka"]}),
        json!({"artists": [{"name": " ", "channelId": "UCfaro"}]}),
        json!({"artists": [{"name": "Mar", "channelId": "../x"}]}),
        json!({"profile": "wild"}),
        json!({"other": 1}),
    ] {
        let (status, _) = lab.json(Method::PUT, welcome, &ana, Some(body)).await;
        assert_eq!(status, 422);
    }

    // Skipped, or never opened by an account that already listens: it is not offered.
    let bruno = lab.login("bruno").await;
    let (_, v) = lab
        .json(Method::PUT, welcome, &bruno, Some(json!({})))
        .await;
    assert_eq!((&v["pending"], &v["artists"]), (&json!(false), &json!([])));
    let forget = lab.s.store.facts.write(|c| {
        c.execute("DELETE FROM account_settings WHERE account_id=2", [])?;
        Ok(())
    });
    forget.unwrap().await.unwrap();
    let (_, v) = lab.json(Method::GET, welcome, &bruno, None).await;
    assert_eq!(v["pending"], json!(true));
    listen(&lab, 2, "nd-0", "Mar abierto", "Faro Sur", 1, 1).await;
    let (_, v) = lab.json(Method::GET, welcome, &bruno, None).await;
    assert_eq!(v["pending"], json!(false));
}

/// Eight artists with ten songs each, without any provider.
async fn history(lab: &Lab) {
    for artist in 0..8 {
        for song in 0..10 {
            let (id, title) = (
                format!("nd-{artist}-{song}"),
                format!("Canto {artist}{song}"),
            );
            listen(lab, 1, &id, &title, &format!("Isla {artist}"), 2, 3).await;
        }
    }
}

async fn move_back(lab: &Lab, days: i64) {
    let moved = lab.s.store.facts.write(move |c| {
        for (table, column) in [
            ("generated_playlists", "updated_at_ms"),
            ("home_state", "checked_at_ms"),
        ] {
            c.execute(
                &format!("UPDATE {table} SET {column}={column}-?"),
                [days * DAY],
            )?;
        }
        Ok(())
    });
    moved.unwrap().await.unwrap();
}

#[tokio::test]
async fn the_daily_mix_changes_with_the_day_or_when_asked() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    history(&lab).await;
    settled(&lab, &ana).await;
    let first = songs(&lab, &ana, "daily").await;
    assert_eq!(first.len(), build::size());
    let artists = |list: &[String]| {
        let all: BTreeSet<_> = list.iter().map(|id| id[..4].to_owned()).collect();
        all.len()
    };
    assert!(artists(&first) >= 5, "{first:?}");
    let (status, saved) = lab
        .json(Method::POST, "/api/home/playlists/daily/save", &ana, None)
        .await;
    assert_eq!(status, 201, "{saved}");

    // An update on the same day leaves it as it is; the next day's shares no song with it.
    let same = lab.s.store.facts.write(|c| {
        c.execute(
            "UPDATE home_state SET error='x',checked_at_ms=checked_at_ms-600000",
            [],
        )?;
        Ok(())
    });
    same.unwrap().await.unwrap();
    settled(&lab, &ana).await;
    assert_eq!(songs(&lab, &ana, "daily").await, first);
    move_back(&lab, 1).await;
    settled(&lab, &ana).await;
    let second = songs(&lab, &ana, "daily").await;
    assert!(second.iter().all(|s| !first.contains(s)), "{second:?}");

    // Asked for again, it changes alone.
    let repeat = songs(&lab, &ana, "repeat").await;
    let (status, v) = lab
        .json(
            Method::POST,
            "/api/home/playlists/refresh?only=daily",
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 202, "{v}");
    settled(&lab, &ana).await;
    let third = songs(&lab, &ana, "daily").await;
    assert!(third.iter().all(|s| !second.contains(s)), "{third:?}");
    assert_eq!(songs(&lab, &ana, "repeat").await, repeat);
    let (status, _) = lab
        .json(
            Method::POST,
            "/api/home/playlists/refresh?only=genre:polka",
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 404);

    // The copy the person saved is theirs: no update touched it.
    let path = format!("/api/mixed-playlists/{}", saved["id"].as_str().unwrap());
    let (_, copy) = lab.json(Method::GET, &path, &ana, None).await;
    let kept: Vec<&str> = copy["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(kept, first);
}

#[tokio::test]
async fn the_person_chooses_which_lists_are_made() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    history(&lab).await;
    let lists = "/api/home/lists";
    let (_, v) = lab.json(Method::GET, lists, &ana, None).await;
    let shown = v["lists"].as_array().unwrap();
    assert!(shown.iter().all(|l| l["visible"] == json!(true)));
    let hide = |hidden: Value| Some(json!({ "hidden": hidden }));
    let (status, v) = lab
        .json(Method::PUT, lists, &ana, hide(json!(["daily"])))
        .await;
    assert_eq!(status, 200);
    assert_eq!(v["lists"][0], json!({"key": "daily", "visible": false}));
    assert_eq!(
        keys(&settled(&lab, &ana).await),
        ["repeat"],
        "it was not built"
    );
    let (_, v) = lab
        .json(Method::PUT, lists, &ana, hide(json!(["repeat"])))
        .await;
    assert_eq!(v["lists"][0]["visible"], json!(true));
    // Shown again, it is built at the next visit; the hidden one is kept out of sight.
    assert_eq!(keys(&settled(&lab, &ana).await), ["daily"]);
    let (status, _) = lab
        .json(Method::PUT, lists, &ana, hide(json!(["other"])))
        .await;
    assert_eq!(status, 422);
    let bruno = lab.login("bruno").await;
    let (_, v) = lab.json(Method::GET, lists, &bruno, None).await;
    assert_eq!(
        v["lists"][5]["visible"],
        json!(true),
        "each account its own"
    );
}

/// The day begins at the person's midnight, not the server's.
#[tokio::test]
async fn a_day_is_the_persons_own() {
    let (lab, _dir) = fixture().await;
    let at = |t: &str| t.parse::<jiff::Timestamp>().unwrap().as_millisecond();
    let (checked, now) = (at("2026-12-21T22:30:00Z"), at("2026-12-21T23:30:00Z"));
    let state = lab.s.store.facts.write(move |c| {
        c.execute(
            "INSERT INTO home_state(account_id,checked_at_ms,error,value) VALUES(1,?,NULL,'{}')",
            [checked],
        )?;
        let due = |tz| due(c, 1, now, Some(tz), true);
        Ok((
            due("Europe/Madrid")?,
            due("Etc/UTC")?,
            due("America/Bogota")?,
        ))
    });
    assert_eq!(state.unwrap().await.unwrap(), (true, false, false));
}

/// ListenBrainz takes long to answer for a genre: it is asked twice, and when both fail the chosen
/// genre comes minutes later instead of the next day.
#[tokio::test]
async fn a_chosen_genre_whose_provider_fails_comes_soon() {
    for (failures, at_once) in [(1, true), (2, false)] {
        let (lab, _dir) = fixture().await;
        providers(&lab);
        let usual = lab.s.providers.fake.lock().unwrap().clone().unwrap();
        let left = Mutex::new(failures);
        *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
            if r.url.contains("/1/lb-radio/tags?") {
                let mut left = left.lock().unwrap();
                if *left > 0 {
                    *left -= 1;
                    return Err(requiem_providers::TransportError::TimedOut);
                }
            }
            usual(r)
        }));
        let ana = lab.login("ana").await;
        let answers = json!({"artists": [{"name": "Faro Sur", "channelId": "UCfaro"}],
                             "genres": ["hip-hop"]});
        let welcome = "/api/home/welcome";
        lab.json(Method::PUT, welcome, &ana, Some(answers)).await;
        let popular = async || {
            settled(&lab, &ana).await;
            let found = songs(&lab, &ana, "genre:hip-hop").await;
            found.contains(&"vid00000006".to_owned())
        };
        assert_eq!(popular().await, at_once, "{failures} failures");
        let earlier = lab.s.store.facts.write(|c| {
            c.execute(
                "UPDATE home_state SET checked_at_ms=checked_at_ms-360000",
                [],
            )?;
            Ok(())
        });
        earlier.unwrap().await.unwrap();
        assert!(popular().await, "{failures} failures, six minutes later");
    }
}

/// YouTube only finds songs by name. When MusicBrainz knows the related artist's recordings and
/// none is there, they are a homonym's and stay out of the mix. Knowing a few says nothing.
#[tokio::test]
async fn a_homonyms_songs_stay_out_of_the_mix() {
    for (known, expected) in [(3, 3), (41, 0)] {
        let (lab, _dir) = fixture().await;
        providers(&lab);
        let usual = lab.s.providers.fake.lock().unwrap().clone().unwrap();
        *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
            if r.url.contains("/ws/2/recording?artist=") && r.url.contains(SIMILAR) {
                let titles: Vec<Value> = (0..known)
                    .map(|n| json!({"title": format!("Otra {n}")}))
                    .collect();
                return answer(json!({"recordings": titles, "recording-count": known}));
            }
            usual(r)
        }));
        let ana = lab.login("ana").await;
        listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
        let v = settled(&lab, &ana).await;
        assert_eq!(v["status"]["profile"], "ready", "{v}");
        let count =
            list(&v, &format!("similar:{SEED}")).map_or(0, |l| l["count"].as_i64().unwrap());
        assert_eq!(count, expected, "{known} recordings known: {v}");
    }
}

#[tokio::test]
async fn a_failing_provider_keeps_the_lists_and_says_so() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    for n in 0..5 {
        listen(
            &lab,
            1,
            &format!("nd-faro-{n}"),
            &format!("Ola {n}"),
            "Faro Sur",
            1,
            3,
        )
        .await;
    }
    // The default fake transport never answers.
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "unavailable", "{v}");
    let keys: Vec<&str> = v["playlists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    // These lists do not need any provider.
    assert_eq!(keys, ["daily", "repeat"], "{v}");
    let (_, artists) = lab.json(Method::GET, "/api/home/artists", &ana, None).await;
    assert_eq!(artists, json!({"artists": []}));
}

/// How the providers of [`moody`] answer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mood {
    Well,
    /// They know the artist and nobody like it.
    NobodyAlike,
    Refuse,
    AskToWait,
    Lost,
}

/// The usual providers in a mood that can change, and what they were asked.
fn moody(lab: &Lab, first: Mood) -> (Arc<Mutex<Mood>>, Arc<Mutex<Vec<String>>>) {
    providers(lab);
    let usual = lab.s.providers.fake.lock().unwrap().clone().unwrap();
    let mood = Arc::new(Mutex::new(first));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (now, log) = (mood.clone(), asked.clone());
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r: &HttpRequest| {
        log.lock().unwrap().push(r.url.clone());
        let refusal = |status, headers| {
            let body = Vec::new();
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        };
        match *now.lock().unwrap() {
            Mood::Well => usual(r),
            Mood::NobodyAlike if r.url.contains("/similar-artists/") => answer(json!([])),
            Mood::NobodyAlike => usual(r),
            Mood::Refuse => refusal(403, vec![]),
            Mood::AskToWait => refusal(429, vec![("retry-after".into(), "900".into())]),
            Mood::Lost => Err(requiem_providers::TransportError::Unreachable),
        }
    }));
    (mood, asked)
}

/// As if the last update of every account had been `minutes` earlier.
async fn minutes_pass(lab: &Lab, minutes: i64) {
    let moved = lab.s.store.facts.write(move |c| {
        c.execute(
            "UPDATE home_state SET checked_at_ms=checked_at_ms-?",
            [minutes * 60_000],
        )?;
        Ok(())
    });
    moved.unwrap().await.unwrap();
}

/// Whether opening Inicio starts an update.
async fn opens(lab: &Lab, token: &str) -> bool {
    let (_, v) = lab
        .json(Method::GET, "/api/home/playlists", token, None)
        .await;
    v["status"]["updating"] == json!(true)
}

/// The case of 0.X behind #52: a provider refused every request, and Inicio showed an empty profile
/// that never stopped updating. Each reason has its own end, and only what may pass is tried again,
/// later each time.
#[tokio::test]
async fn each_reason_for_a_missing_list_has_its_own_end() {
    // The mood, the profile, the reason and whether it is tried again the same day.
    for (mood, profile, reason, again) in [
        (Mood::Refuse, "unavailable", json!("denied"), false),
        (Mood::AskToWait, "unavailable", json!("limited"), true),
        (Mood::Lost, "unavailable", json!("failed"), true),
        (Mood::NobodyAlike, "no_similar_results", Value::Null, false),
    ] {
        let (lab, _dir) = fixture().await;
        let (_, asked) = moody(&lab, mood);
        let ana = lab.login("ana").await;
        listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
        let v = settled(&lab, &ana).await;
        assert_eq!(v["status"]["profile"], profile, "{mood:?}: {v}");
        assert_eq!(v["status"]["reason"], reason, "{mood:?}: {v}");
        assert_eq!(v["status"]["error"], Value::Null, "{mood:?}: {v}");
        let count = asked.lock().unwrap().len();
        for _ in 0..5 {
            assert!(!opens(&lab, &ana).await, "{mood:?}: opening asks nothing");
        }
        minutes_pass(&lab, 6).await;
        assert_eq!(opens(&lab, &ana).await, again, "{mood:?}, six minutes");
        settled(&lab, &ana).await;
        minutes_pass(&lab, 6).await;
        assert!(!opens(&lab, &ana).await, "{mood:?}: it waits longer");
        minutes_pass(&lab, 5).await;
        assert_eq!(opens(&lab, &ana).await, again, "{mood:?}, eleven minutes");
        settled(&lab, &ana).await;
        let more = asked.lock().unwrap().len() - count;
        if mood != Mood::Lost {
            assert_eq!(more, 0, "{mood:?}: it knows better than to ask");
        }
        assert!(more <= 2 * count, "{mood:?}: {more} after {count}");
    }
}

/// Nobody is told of a failure while there is nothing to miss, and new listens bring the lists.
#[tokio::test]
async fn a_new_profile_waits_for_listens_and_not_for_the_clock() {
    let (lab, _dir) = fixture().await;
    let (_, asked) = moody(&lab, Mood::Well);
    let ana = lab.login("ana").await;
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "insufficient_profile", "{v}");
    assert_eq!(v["status"].get("reason"), None, "{v}");
    minutes_pass(&lab, 60).await;
    assert!(!opens(&lab, &ana).await, "nothing changed");
    // An artist nobody knows keeps the profile empty: the clock alone does not ask again.
    listen(&lab, 1, "nd-1", "Otra cosa", "Faro Sur", 1, 1).await;
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "insufficient_profile", "{v}");
    let count = asked.lock().unwrap().len();
    minutes_pass(&lab, 60).await;
    let old = lab.s.store.facts.write(|c| {
        c.execute(
            "UPDATE listens SET received_at_ms=received_at_ms-7200000",
            [],
        )?;
        Ok(())
    });
    old.unwrap().await.unwrap();
    assert!(!opens(&lab, &ana).await, "no new listen");
    listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "ready", "{v}");
    assert!(asked.lock().unwrap().len() > count);
}

/// Two people, several visits and one request: the refusal is the server's, not each account's.
/// Asking by hand tries again, and its success serves both.
#[tokio::test]
async fn a_refusal_is_shared_and_ends_when_somebody_asks_by_hand() {
    let (lab, _dir) = fixture().await;
    let (mood, asked) = moody(&lab, Mood::Refuse);
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    for n in 0..5 {
        let (id, title) = (format!("nd-faro-{n}"), format!("Ola {n}"));
        for account in [1, 2] {
            listen(&lab, account, &id, &title, "Faro Sur", 1, 3).await;
        }
    }
    listen(&lab, 1, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
    listen(&lab, 2, "nd-0", "Mar abierto", "Faro Sur", 1, 3).await;
    for _ in 0..3 {
        for token in [&ana, &bruno] {
            let v = settled(&lab, token).await;
            assert_eq!(v["status"]["reason"], "denied", "{v}");
            assert_eq!(keys(&v), ["daily", "repeat"], "what needs no provider");
        }
    }
    assert_eq!(asked.lock().unwrap().len(), 1);

    let refresh = "/api/home/playlists/refresh";
    let (status, _) = lab.json(Method::POST, refresh, &ana, None).await;
    assert_eq!(status, 202);
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["reason"], "denied", "{v}");
    assert_eq!(asked.lock().unwrap().len(), 2, "one more, by hand");

    *mood.lock().unwrap() = Mood::Well;
    lab.s.home.manual.lock().unwrap().clear();
    let (status, _) = lab.json(Method::POST, refresh, &ana, None).await;
    assert_eq!(status, 202);
    let v = settled(&lab, &ana).await;
    let mix = format!("similar:{SEED}");
    assert_eq!(v["status"]["profile"], "ready", "{v}");
    assert_eq!(v["status"].get("reason"), None, "{v}");
    assert!(keys(&v).contains(&mix.as_str()), "{v}");
    // The other person's next day finds the provider answering.
    move_back(&lab, 1).await;
    let v = settled(&lab, &bruno).await;
    assert_eq!(v["status"].get("reason"), None, "{v}");
    assert!(keys(&v).contains(&mix.as_str()), "{v}");
}

/// A list survives a provider's failure, without the songs its owner can no longer play.
#[tokio::test]
async fn what_can_no_longer_play_leaves_the_lists() {
    let (lab, _dir) = fixture().await;
    let (mood, _) = moody(&lab, Mood::Well);
    lab.nd.songs.lock().await.push(json!({
        "id": "nd-brisa", "title": "Brisa", "artist": "Ola Lenta", "album": "Costa",
        "duration": 200, "_lib": 1, "_path": "Ola Lenta/Brisa.mp3"}));
    let ana = lab.login("ana").await;
    for n in 0..6 {
        let title = format!(
            "Mar {}",
            if n == 0 {
                "abierto".into()
            } else {
                n.to_string()
            }
        );
        listen(&lab, 1, &format!("nd-{n}"), &title, "Faro Sur", 1, 3).await;
    }
    lab.json(Method::POST, "/api/home/weekly", &ana, None).await;
    settled(&lab, &ana).await;
    let mix = format!("similar:{SEED}");
    assert_eq!(songs(&lab, &ana, "weekly").await, ["nd-brisa"]);
    let before = songs(&lab, &ana, &mix).await;
    assert_eq!(before, ["nd-brisa", "vid00000002", "vid00000003"]);

    // The library stops answering: nothing is known, so nothing is taken away.
    *mood.lock().unwrap() = Mood::Refuse;
    lab.nd.down.store(true, std::sync::atomic::Ordering::SeqCst);
    move_back(&lab, 1).await;
    opens(&lab, &ana).await;
    lab.nd
        .down
        .store(false, std::sync::atomic::Ordering::SeqCst);
    settled(&lab, &ana).await;
    assert_eq!(songs(&lab, &ana, &mix).await, before);

    lab.nd.songs.lock().await.retain(|s| s["id"] != "nd-brisa");
    lab.nd.heard.lock().await.remove("nd-3");
    move_back(&lab, 1).await;
    let v = settled(&lab, &ana).await;
    assert_eq!(songs(&lab, &ana, &mix).await, before[1..], "{v}");
    assert!(!songs(&lab, &ana, "weekly").await.contains(&before[0]));
    assert_eq!(songs(&lab, &ana, "repeat").await.len(), 5, "{v}");
    let daily = songs(&lab, &ana, "daily").await;
    assert!(!daily.contains(&"nd-3".to_owned()), "{daily:?}");
    assert!(!daily.contains(&before[0]), "{daily:?}");
}

#[test]
fn a_failure_is_tried_again_later_each_time() {
    let minutes: Vec<i64> = (0..10).map(|n| retry_after(n) / 60_000).collect();
    assert_eq!(minutes, [5, 5, 10, 20, 40, 80, 160, 320, 360, 360]);
}

#[tokio::test]
async fn the_personal_switch_keeps_every_request_at_home() {
    let (lab, _dir) = fixture().await;
    let asked = providers(&lab);
    let ana = lab.login("ana").await;
    lab.s
        .store
        .facts
        .write(|c| {
            set_setting(c, 1, providers::PERSONAL_SWITCH, &json!(false))?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    listen(&lab, 1, "nd-faro-0", "Mar abierto", "Faro Sur", 1, 3).await;
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "unavailable", "{v}");
    assert_eq!(v["status"]["reason"], "disabled", "{v}");
    assert!(!opens(&lab, &ana).await, "there is nothing to wait for");
    assert!(asked.lock().unwrap().is_empty());
    // Switched on again, the lists do not wait for the next day.
    let on = Some(json!({"external": true}));
    lab.json(Method::PUT, "/api/home/welcome", &ana, on).await;
    let v = settled(&lab, &ana).await;
    assert_eq!(v["status"]["profile"], "ready", "{v}");
    assert_eq!(v["status"].get("reason"), None, "{v}");
}

#[tokio::test]
async fn saving_and_settings_refuse_as_0x_did() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    let (status, _) = lab
        .json(Method::GET, "/api/home/playlists/@status", &ana, None)
        .await;
    assert_eq!(status, 404);
    let (status, _) = lab
        .json(Method::POST, "/api/home/playlists/weekly/save", &ana, None)
        .await;
    assert_eq!(status, 404);
    let (status, v) = lab
        .json(Method::GET, "/api/home/settings", &ana, None)
        .await;
    assert_eq!((status, v), (200, json!({"continue_similar": true})));
    let (status, v) = lab
        .json(
            Method::PUT,
            "/api/home/settings",
            &ana,
            Some(json!({"continue_similar": "no"})),
        )
        .await;
    assert_eq!((status, v), (200, json!({"continue_similar": false})));
    let (_, v) = lab
        .json(Method::GET, "/api/home/settings", &ana, None)
        .await;
    assert_eq!(v, json!({"continue_similar": false}));
    for body in [
        json!({"continue_similar": true, "other": 1}),
        json!({"continue_similar": 2}),
        json!({}),
    ] {
        let (status, _) = lab
            .json(Method::PUT, "/api/home/settings", &ana, Some(body))
            .await;
        assert_eq!(status, 422);
    }
}

#[tokio::test]
async fn a_cached_answer_is_reused_and_served_stale_when_the_provider_fails() {
    let (lab, _dir) = fixture().await;
    let asked = providers(&lab);
    let similar = || {
        providers::ask(
            &lab.s,
            1,
            requiem_providers::Capability::SimilarArtists,
            requiem_providers::Query::Artist(requiem_providers::Mbid::parse(SEED).unwrap()),
            Duration::from_secs(5),
        )
    };
    let found = |l: &Lookup| match l {
        Lookup::Found(requiem_providers::Answer::Similar(list)) => {
            list.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
        }
        _ => Vec::new(),
    };
    assert_eq!(found(&similar().await), ["Ola Lenta"]);
    assert_eq!(found(&similar().await), ["Ola Lenta"]);
    assert_eq!(
        asked.lock().unwrap().len(),
        1,
        "a fresh answer is not asked again"
    );
    // Past its freshness and with the provider down, the stored copy still answers.
    lab.s
        .store
        .cache
        .write(|c| {
            c.execute(
                "UPDATE provider_answers SET expires_at_ms=?",
                [now_ms() - 1],
            )?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(|_: &HttpRequest| {
        Err(requiem_providers::TransportError::Unreachable)
    }));
    assert_eq!(found(&similar().await), ["Ola Lenta"]);
}

/// The broker is held while a provider answers. Whatever else the server does meanwhile must not
/// wait for it: on this single-threaded runtime it would never end.
#[tokio::test]
async fn a_slow_provider_does_not_stop_the_server() {
    let (lab, _dir) = fixture().await;
    let (asked, was_asked) = std::sync::mpsc::channel();
    let (reply, wait) = std::sync::mpsc::channel::<()>();
    let (asked, wait) = (Mutex::new(asked), Mutex::new(wait));
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |_: &HttpRequest| {
        let _ = asked.lock().unwrap().send(());
        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
        answer(json!([{"artist_mbid": SIMILAR, "name": "Ola Lenta", "score": 500}]))
    }));
    let s = lab.s.clone();
    let slow = tokio::spawn(async move {
        let query = requiem_providers::Query::Artist(requiem_providers::Mbid::parse(SEED).unwrap());
        let similar = requiem_providers::Capability::SimilarArtists;
        providers::ask(&s, 1, similar, query, Duration::from_secs(5)).await
    });
    while was_asked.try_recv().is_err() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let begin = Instant::now();
    assert!(providers::allowed(&lab.s, 1).await);
    let itunes = requiem_providers::ProviderId::ItunesSearch;
    assert!(lab.s.providers.enabled(itunes));
    assert!(begin.elapsed() < Duration::from_secs(5));
    assert!(!slow.is_finished(), "the request was still in flight");
    reply.send(()).unwrap();
    assert!(matches!(slow.await.unwrap(), Lookup::Found(_)));
}

fn entry(source: &str, id: &str, title: &str, artist: &str) -> Entry {
    Entry {
        track: serde_json::from_value(json!({"source": source, "source_id": id, "title": title,
                                             "artist": artist, "album": "Costa"}))
        .unwrap(),
        cover: None,
        wanted: None,
    }
}

async fn stored(lab: &Lab, key: &str, name: &str, list: Vec<Entry>) {
    let (key, name) = (key.to_owned(), name.to_owned());
    lab.s
        .store
        .facts
        .write(move |c| {
            write(
                c,
                1,
                Write {
                    key,
                    name,
                    description: String::new(),
                    state: "ready",
                    error: None,
                    entries: Some(list),
                    touch: true,
                    shelf: 1,
                },
            )
        })
        .unwrap()
        .await
        .unwrap();
}

async fn next(lab: &Lab, token: &str, body: Value) -> (u16, Value) {
    lab.json(Method::POST, "/api/home/continue", token, Some(body))
        .await
}

fn artists_of(v: &Value) -> Vec<&str> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["artist"].as_str().unwrap())
        .collect()
}

fn ids_of(v: &Value) -> BTreeSet<&str> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["source_id"].as_str().unwrap())
        .collect()
}

/// «Mix Faro Sur» with four songs of Ola Lenta, and «En bucle» with four of Nube Gris.
async fn two_lists(lab: &Lab) {
    let four = |source: &str, id: &str, title: &str, artist: &str| {
        (1..=4)
            .map(|n| entry(source, &format!("{id}{n}"), &format!("{title} {n}"), artist))
            .collect::<Vec<_>>()
    };
    let songs = four("youtube", "vid0000000", "Ola", "Ola Lenta");
    stored(lab, &format!("similar:{SEED}"), "Mix Faro Sur", songs).await;
    let songs = four("navidrome", "nd-", "Nube", "Nube Gris");
    stored(lab, "repeat", "En bucle", songs).await;
}

#[tokio::test]
async fn a_finished_queue_goes_on_with_what_fits_its_artists() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    two_lists(&lab).await;
    let (status, v) = next(
        &lab,
        &ana,
        json!({"artists": ["Faro Sur"], "exclude": ["youtube:vid00000001"]}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["enabled"], true);
    // The mix about Faro Sur fits; «En bucle» is of another artist, and does not fill the batch.
    assert!(artists_of(&v).iter().all(|a| *a != "Nube Gris"), "{v}");
    let ids = ids_of(&v);
    for n in 2..=4 {
        assert!(ids.contains(format!("vid0000000{n}").as_str()), "{v}");
    }
    assert!(!ids.contains("vid00000001"), "{v}");

    let (_, _) = lab
        .json(
            Method::PUT,
            "/api/home/settings",
            &ana,
            Some(json!({"continue_similar": false})),
        )
        .await;
    let (status, v) = next(&lab, &ana, json!({})).await;
    assert_eq!((status, v), (200, json!({"enabled": false, "items": []})));
}

/// The helper's fake YouTube Music with these answers.
async fn catalogue(answers: Value) -> (Lab, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let search = dir.path().join("search.json");
    std::fs::write(&search, answers.to_string()).unwrap();
    let lab = Lab::new_with(None, move |cfg| {
        cfg.helper.env.push((
            "REQUIEM_HELPER_FAKE_SEARCH".into(),
            search.to_string_lossy().into_owned(),
        ));
    })
    .await;
    (lab, dir)
}

fn after(id: &str, title: Value, artist: &str) -> Value {
    json!({"videoId": id, "title": title, "artist": artist, "album": null})
}

#[tokio::test]
async fn a_queue_without_lists_follows_the_radio_or_the_library() {
    let (lab, _dir) = catalogue(json!({
        "radio:vid00000001": [after("vid00000001", json!("Ella misma"), "Mar"),
                              after("vid00000002", json!("Excluida"), "Mar"),
                              after("corto", json!("Corto"), "Mar"),
                              after("vid00000003", Value::Null, "Mar"),
                              after("vid00000004", json!("Ola"), "Mar")],
        "Ola Lenta": [], "Ola Lenta Brisa": [],
    }))
    .await;
    let ana = lab.login("ana").await;
    let (status, v) = next(
        &lab,
        &ana,
        json!({"videoId": "vid00000001", "exclude": ["youtube:vid00000002"]}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(ids_of(&v), ["vid00000004"].into(), "{v}");
    assert_eq!(v["items"][0]["cover"], Value::Null);

    lab.song("nd-1", 1, "Brisa", "Ola Lenta").await;
    lab.song("nd-2", 1, "Marea", "Ola Lenta feat. Mar").await;
    lab.song("nd-3", 1, "Otra", "Nube Gris").await;
    let ended = json!({"source": "navidrome", "source_id": "nd-1", "title": "Brisa", "artist": "Ola Lenta"});
    let (_, v) = next(
        &lab,
        &ana,
        json!({"artists": ["Ola Lenta"], "track": ended, "exclude": ["navidrome:nd-1"]}),
    )
    .await;
    assert_eq!(ids_of(&v), ["nd-2"].into(), "{v}");

    for body in [
        json!({"videoId": "corto"}),
        json!({"artists": [1]}),
        json!({"track": {"title": "Brisa"}}),
        json!({"queue": []}),
    ] {
        let (status, _) = next(&lab, &ana, body).await;
        assert_eq!(status, 422);
    }
}

async fn radio(lab: &Lab, token: &str, body: Value) -> (u16, Value) {
    lab.json(Method::POST, "/api/home/radio", token, Some(body))
        .await
}

#[tokio::test]
async fn a_radio_is_about_its_song_or_artist() {
    let found = |id: &str, title: &str| {
        json!({"videoId": id, "title": title, "channel": "Faro Sur", "duration": 200,
               "thumbnail": null, "album": ""})
    };
    let songs: Vec<Value> = ["Mar", "Ola Lenta", "Nube Gris", "Costa"]
        .iter()
        .enumerate()
        .flat_map(|(a, artist)| {
            (0..3).map(move |n| {
                after(
                    &format!("vidradio{a}{n}x"),
                    json!(format!("Tema {a}{n}")),
                    artist,
                )
            })
        })
        .collect();
    let mut around = songs.clone();
    // A copy of the song it starts from, and one the library has.
    around.push(after("vidcopiaxxx", json!("Marea"), "Faro Sur"));
    around.push(after("vidlocalxxx", json!("Brisa"), "Sal"));
    let (lab, _dir) = catalogue(json!({
        "Faro Sur": [found("vidfaro0001", "Marea"), found("vidfaro0002", "Puerto")],
        "Faro Sur Marea": [found("vidfaro0001", "Marea")],
        "radio:vidfaro0001": around, "radio:vidfaro0002": [],
    }))
    .await;
    let ana = lab.login("ana").await;
    lab.song("nd-1", 1, "Marea", "Faro Sur").await;
    lab.song("nd-2", 1, "Brisa", "Sal").await;
    lab.song("nd-3", 1, "Otra cosa", "Otro Grupo").await;

    let marea =
        json!({"source": "navidrome", "source_id": "nd-1", "title": "Marea", "artist": "Faro Sur"});
    let (status, v) = radio(&lab, &ana, json!({"track": marea})).await;
    assert_eq!(status, 200, "{v}");
    let ids = ids_of(&v);
    assert_eq!(
        ids.len(),
        13,
        "the twelve of the radio and the library's «Brisa»: {v}"
    );
    assert!(ids.contains("nd-2") && !ids.contains("vidlocalxxx"), "{v}");
    assert!(!ids.contains("nd-1") && !ids.contains("vidcopiaxxx"), "{v}");
    assert!(!ids.contains("nd-3"), "nothing says it fits: {v}");
    let artists = artists_of(&v);
    // The order is drawn, so the last ones may all be by one artist: only then does one follow itself.
    let spaced =
        |i: usize| artists[i] != artists[i - 1] || artists[i..].iter().all(|a| *a == artists[i]);
    assert!((1..artists.len()).all(spaced), "{artists:?}");

    let (_, v) = radio(&lab, &ana, json!({"artist": "Faro Sur"})).await;
    let artists: BTreeSet<&str> = artists_of(&v).into_iter().collect();
    assert_eq!(
        artists,
        ["Faro Sur", "Mar", "Ola Lenta", "Nube Gris", "Costa", "Sal"].into(),
        "{v}"
    );

    // Nor what the person does not want suggested.
    let (status, _) = block(&lab, &ana, json!({"artist": "Mar", "blocked": true})).await;
    assert_eq!(status, 200);
    let (_, v) = radio(&lab, &ana, json!({"artist": "Faro Sur"})).await;
    assert!(!artists_of(&v).contains(&"Mar"), "{v}");

    for body in [
        json!({}),
        json!({"artist": " "}),
        json!({"artist": "Mar", "track": marea}),
        json!({"track": {"title": "x"}}),
    ] {
        let (status, _) = radio(&lab, &ana, body).await;
        assert_eq!(status, 422);
    }
}

async fn block(lab: &Lab, token: &str, body: Value) -> (u16, Value) {
    lab.json(Method::PUT, "/api/home/blocks", token, Some(body))
        .await
}

#[tokio::test]
async fn what_a_person_blocks_leaves_their_lists_at_once_and_only_theirs() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    two_lists(&lab).await;
    let (_, v) = lab.json(Method::GET, "/api/home/blocks", &ana, None).await;
    assert_eq!(v, json!({"artists": [], "tracks": []}));

    // Another copy of the recording is the same song.
    let copy = json!({"source": "youtube", "source_id": "copiaenyout", "title": "Nube 2", "artist": "Nube Gris"});
    let (status, v) = block(&lab, &ana, json!({"track": copy, "blocked": true})).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["tracks"][0]["title"], "Nube 2");
    assert_eq!(songs(&lab, &ana, "repeat").await, ["nd-1", "nd-3", "nd-4"]);

    let (_, v) = block(&lab, &ana, json!({"artist": "nube  gris", "blocked": true})).await;
    assert_eq!(v["artists"], json!(["nube gris"]));
    let (status, _) = lab
        .json(Method::GET, "/api/home/playlists/repeat", &ana, None)
        .await;
    assert_eq!(status, 404, "nothing is left of it");
    // The mix about a blocked artist goes, whoever its songs are by.
    let similar = format!("similar:{SEED}");
    assert_eq!(songs(&lab, &ana, &similar).await.len(), 4);
    block(&lab, &ana, json!({"artist": "Faro Sur", "blocked": true})).await;
    let path = format!("/api/home/playlists/{similar}");
    let (status, _) = lab.json(Method::GET, &path, &ana, None).await;
    assert_eq!(status, 404);

    let (_, v) = block(&lab, &ana, json!({"artist": "Nube Gris", "blocked": false})).await;
    assert_eq!(v["artists"], json!(["Faro Sur"]));
    let (_, v) = block(&lab, &ana, json!({"track": copy, "blocked": false})).await;
    assert_eq!(v["tracks"], json!([]));

    let bruno = lab.login("bruno").await;
    let (_, v) = lab
        .json(Method::GET, "/api/home/blocks", &bruno, None)
        .await;
    assert_eq!(
        v,
        json!({"artists": [], "tracks": []}),
        "each account has its own"
    );
    for body in [
        json!({"blocked": true}),
        json!({"artist": "", "blocked": true}),
        json!({"artist": "Mar"}),
        json!({"artist": "Mar", "track": copy, "blocked": true}),
    ] {
        let (status, _) = block(&lab, &ana, body).await;
        assert_eq!(status, 422);
    }
}

/// A new account's lists with the real providers and the real helper, from what the welcome asks:
/// `REQUIEM_LIVE_PROVIDERS='Nach;Recycled J|hip-hop,flamenco' REQUIEM_TEST_PYTHON=$PWD/.venv/bin/python
/// cargo test -p requiem-server --lib live_welcome -- --ignored --nocapture`
#[tokio::test]
#[ignore = "network and the backend's Python"]
async fn live_welcome() {
    let lab = Lab::new_with(None, |cfg| cfg.helper.env.clear()).await;
    *lab.s.providers.fake.lock().unwrap() = None;
    let ana = lab.login("ana").await;
    let wanted = std::env::var("REQUIEM_LIVE_PROVIDERS").unwrap();
    let (names, genres) = wanted.split_once('|').unwrap();
    let mut artists = Vec::new();
    for name in names.split(';').filter(|n| !n.is_empty()) {
        let body = json!({"query": name, "limit": 3});
        let (_, v) = lab
            .json(Method::POST, "/api/search/artists", &ana, Some(body))
            .await;
        let found = v.as_array().or(v["artists"].as_array()).unwrap()[0].clone();
        println!("{name}: {} {}", found["name"], found["channelId"]);
        artists.push(json!({"name": found["name"], "channelId": found["channelId"]}));
    }
    let genres: Vec<&str> = genres.split(',').filter(|g| !g.is_empty()).collect();
    let answers = json!({"artists": artists, "genres": genres});
    let (status, v) = lab
        .json(Method::PUT, "/api/home/welcome", &ana, Some(answers))
        .await;
    assert_eq!(status, 200, "{v}");
    let begin = Instant::now();
    let mut seen = HashSet::new();
    loop {
        let (_, calendar) = lab
            .json(Method::GET, "/api/home/releases", &ana, None)
            .await;
        let (_, v) = lab
            .json(Method::GET, "/api/home/playlists", &ana, None)
            .await;
        for l in v["playlists"].as_array().unwrap() {
            let key = l["key"].as_str().unwrap().to_owned();
            if l["count"] == json!(0) || !seen.insert(key.clone()) {
                continue;
            }
            println!(
                "\n{:>4} s  {} ({}) {}",
                begin.elapsed().as_secs(),
                l["name"],
                l["count"],
                l["description"]
            );
            let path = format!("/api/home/playlists/{key}");
            let (_, d) = lab.json(Method::GET, &path, &ana, None).await;
            for i in d["items"].as_array().unwrap() {
                println!("       {} — {}", i["track"]["title"], i["track"]["artist"]);
            }
        }
        if v["status"]["updating"] == json!(false) && calendar["preparing"] == json!(false) {
            println!("\n{:>4} s  {}", begin.elapsed().as_secs(), v["status"]);
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let state = lab.s.store.facts.read(|c| Ok(stored_state(c, 1)?));
    let trouble = state.unwrap().await.unwrap().unwrap().value.trouble;
    println!("providers that did not answer: {trouble:?}");
    let seeds = profile::build(&lab.s, 1).await.unwrap().seeds;
    println!("{seeds:?}");
}

/// Radios with the real YouTube Music, of artists and of songs («Artist - Title»):
/// `REQUIEM_LIVE_RADIO='Nach;Natos y Waor - Cicatrices' REQUIEM_TEST_PYTHON=$PWD/.venv/bin/python
/// cargo test -p requiem-server --lib live_radio -- --ignored --nocapture`
#[tokio::test]
#[ignore = "network and the backend's Python"]
async fn live_radio() {
    let lab = Lab::new_with(None, |cfg| cfg.helper.env.clear()).await;
    let ana = lab.login("ana").await;
    for about in std::env::var("REQUIEM_LIVE_RADIO").unwrap().split(';') {
        let body = match about.split_once(" - ") {
            Some((artist, title)) => json!({"track": {"source": "navidrome", "source_id": "nd-1",
                                                      "title": title, "artist": artist}}),
            None => json!({"artist": about}),
        };
        let begin = Instant::now();
        let (status, v) = radio(&lab, &ana, body).await;
        assert_eq!(status, 200, "{v}");
        let items = v["items"].as_array().unwrap();
        let seconds = begin.elapsed().as_secs_f64();
        println!("\n{about}: {} songs in {seconds:.1} s", items.len());
        for i in items {
            println!("       {} — {}", i["track"]["artist"], i["track"]["title"]);
        }
    }
}
