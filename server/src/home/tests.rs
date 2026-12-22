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
                             song("vid00000003", "Resaca")]})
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
        ["weekly", mix.as_str(), "repeat", "rediscover"],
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
    // The history list does not need any provider.
    assert_eq!(keys, ["repeat"], "{v}");
    let (_, artists) = lab.json(Method::GET, "/api/home/artists", &ana, None).await;
    assert_eq!(artists, json!({"artists": []}));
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
    assert!(asked.lock().unwrap().is_empty());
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

#[tokio::test]
async fn a_finished_queue_continues_with_the_lists_about_its_artists() {
    let (lab, _dir) = fixture().await;
    let ana = lab.login("ana").await;
    stored(
        &lab,
        &format!("similar:{SEED}"),
        "Mix Faro Sur",
        (1..=4)
            .map(|n| {
                entry(
                    "youtube",
                    &format!("vid0000000{n}"),
                    &format!("Ola {n}"),
                    "Ola Lenta",
                )
            })
            .collect(),
    )
    .await;
    stored(
        &lab,
        "repeat",
        "En bucle",
        (1..=4)
            .map(|n| {
                entry(
                    "navidrome",
                    &format!("nd-{n}"),
                    &format!("Nube {n}"),
                    "Nube Gris",
                )
            })
            .collect(),
    )
    .await;
    let (status, v) = next(
        &lab,
        &ana,
        json!({"artists": ["Faro Sur"], "exclude": ["youtube:vid00000001"]}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["enabled"], true);
    let artists: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["artist"].as_str().unwrap())
        .collect();
    // The mix about Faro Sur comes first; two songs at most by one artist.
    assert_eq!(
        artists,
        ["Ola Lenta", "Ola Lenta", "Nube Gris", "Nube Gris"],
        "{v}"
    );
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["track"]["source_id"] != "vid00000001")
    );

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

#[tokio::test]
async fn without_lists_it_follows_the_radio_or_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let search = dir.path().join("search.json");
    let row = |id: &str, title: Value| json!({"videoId": id, "title": title, "artist": "Mar", "album": null});
    std::fs::write(
        &search,
        json!({"radio:vid00000001": [row("vid00000001", json!("Ella misma")),
                                      row("vid00000002", json!("Excluida")),
                                      row("corto", json!("Corto")),
                                      row("vid00000003", Value::Null),
                                      row("vid00000004", json!("Ola"))]})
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
    let ana = lab.login("ana").await;
    let (status, v) = next(
        &lab,
        &ana,
        json!({"videoId": "vid00000001", "exclude": ["youtube:vid00000002"]}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let songs: Vec<(&str, &str)> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["track"]["source_id"].as_str().unwrap(),
                i["track"]["title"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(songs, [("vid00000004", "Ola")], "{v}");
    assert_eq!(v["items"][0]["cover"], Value::Null);

    lab.song("nd-1", 1, "Brisa", "Ola Lenta").await;
    lab.song("nd-2", 1, "Marea", "Ola Lenta feat. Mar").await;
    lab.song("nd-3", 1, "Otra", "Nube Gris").await;
    let (_, v) = next(
        &lab,
        &ana,
        json!({"artists": ["Ola Lenta"], "exclude": ["navidrome:nd-1"]}),
    )
    .await;
    let ids: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["track"]["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["nd-2"], "{v}");
    // Without a library song in the queue, nothing is asked of the library.
    let (_, v) = next(&lab, &ana, json!({"artists": ["Ola Lenta"]})).await;
    assert_eq!(v, json!({"enabled": true, "items": []}));

    for body in [
        json!({"videoId": "corto"}),
        json!({"artists": [1]}),
        json!({"queue": []}),
    ] {
        let (status, _) = next(&lab, &ana, body).await;
        assert_eq!(status, 422);
    }
}
