//! Playlist imports (#85) end to end against the library fixture: the helper's fake search (a
//! catalogue by query) and fake download, and the fixture Navidrome's scanner and playlists. The
//! answers and refusals on the paths without audio are compared with 0.X in tests/reference
//! (`imports`); these cover downloads, indexing, choices, pauses and recovery.
use super::*;
use crate::library::tests::Lab;
use axum::http::Method;
use std::time::{Duration, Instant};

const HEADER: &str = "Track Name,Artist Name(s),Album Name,Duration (ms)\n";

struct Fixture {
    lab: Lab,
    log: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

async fn fixture(catalogue: Value) -> Fixture {
    fixture_with(catalogue, |_| ()).await
}

async fn fixture_with(catalogue: Value, adjust: impl FnOnce(&mut crate::Config)) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("fetched.log");
    let search = dir.path().join("search.json");
    std::fs::write(&search, catalogue.to_string()).unwrap();
    let (fetched, answers) = (log.clone(), search.clone());
    let lab = Lab::new_with(None, move |cfg| {
        adjust(cfg);
        cfg.sources.youtube = vec!["stream".into(), "persist".into()];
        let env = &mut cfg.helper.env;
        env.push(("REQUIEM_HELPER_FAKE_DOWNLOAD".into(), "1".into()));
        env.push((
            "REQUIEM_HELPER_FAKE_DOWNLOAD_LOG".into(),
            fetched.to_string_lossy().into_owned(),
        ));
        env.push((
            "REQUIEM_HELPER_FAKE_SEARCH".into(),
            answers.to_string_lossy().into_owned(),
        ));
    })
    .await;
    Fixture {
        lab,
        log,
        _dir: dir,
    }
}

fn found(video: &str, title: &str, artist: &str) -> Value {
    json!({"videoId": video, "title": title, "channel": artist, "duration": 1,
           "album": "Costa", "thumbnail": null})
}

/// A song already in ana's library, with the duration Navidrome reports.
async fn library_song(lab: &Lab, id: &str, title: &str, artist: &str) {
    lab.nd
        .songs
        .lock()
        .await
        .push(json!({"id": id, "title": title, "artist": artist,
        "album": "Costa", "duration": 1, "_lib": 1, "_path": format!("{artist}/{title}.m4a")}));
}

async fn start(lab: &Lab, token: &str, content: &str, target: Option<&str>) -> String {
    let mut body = json!({"name": "Viaje", "content": content});
    if let Some(target) = target {
        body["playlistId"] = json!(target);
    }
    let (status, v) = lab
        .json(Method::POST, "/api/import/file", token, Some(body))
        .await;
    assert_eq!(status, 200, "{v}");
    v["importId"].as_str().unwrap().to_owned()
}

/// The import once its worker has stopped and left its reservation.
async fn stopped(lab: &Lab, token: &str, id: &str) -> Value {
    let begin = Instant::now();
    loop {
        let (status, v) = lab
            .json(Method::GET, &format!("/api/import/{id}"), token, None)
            .await;
        assert_eq!(status, 200, "{v}");
        if v["status"] != "running" && lab.s.library.imports.lock().is_empty() {
            return v;
        }
        assert!(
            begin.elapsed() < Duration::from_secs(60),
            "still running: {v}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn decide(lab: &Lab, token: &str, id: &str, body: Value) -> (u16, Value) {
    lab.json(
        Method::POST,
        &format!("/api/import/{id}/decision"),
        token,
        Some(body),
    )
    .await
}

async fn playlist_songs(lab: &Lab, id: &str) -> Vec<Value> {
    lab.nd
        .playlists
        .lock()
        .await
        .iter()
        .find(|p| p["id"] == json!(id))
        .map(|p| p["_songs"].as_array().unwrap().clone())
        .unwrap_or_default()
}

fn fetched(log: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn an_import_downloads_indexes_and_writes_its_playlist() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("vidlluvia01", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    library_song(lab, "s-brisa", "Brisa", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Brisa,Faro Sur,Costa,1000\nLluvia,Faro Sur,Costa,1000\n");
    let id = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(v["status"], "done", "{v}");
    assert_eq!(v["phase"], "complete");
    assert_eq!(
        (v["existing"].clone(), v["downloaded"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(v["ready"], 2);
    assert_eq!(v["error"], Value::Null);
    assert_eq!(v["hasPendingWork"], false);
    // One save per step, as 0.X counted: start, each position, the chosen recording, its index,
    // the creation intent, the created playlist and the end.
    assert_eq!(v["revision"], 8);
    let downloaded = &v["items"][1];
    assert_eq!(downloaded["outcome"], "downloaded");
    assert_eq!(downloaded["selected"]["source_id"], "vidlluvia01");
    assert_eq!(fetched(&f.log), ["vidlluvia01"]);
    let playlist = v["playlistId"].as_str().unwrap().to_owned();
    assert_eq!(
        playlist_songs(lab, &playlist).await,
        [json!("s-brisa"), downloaded["song_id"].clone()]
    );
    assert_eq!(lab.calls("createPlaylist").await.len(), 1);

    // A longer version of the same list completes that playlist: the songs it holds are kept in
    // place, only the new one is downloaded, and the playlist is rewritten once.
    let longer = format!("{content}Marea,Ola Lenta,Costa,1000\n");
    let again = start(lab, &ana, &longer, Some(&playlist)).await;
    let v = stopped(lab, &ana, &again).await;
    assert_eq!(v["status"], "done", "{v}");
    assert_eq!(
        (v["existing"].clone(), v["downloaded"].clone()),
        (json!(2), json!(1))
    );
    assert_eq!(fetched(&f.log), ["vidlluvia01", "vidmarea001"]);
    let songs = playlist_songs(lab, &playlist).await;
    assert_eq!(songs.len(), 3);
    assert_eq!(songs[2], v["items"][2]["song_id"]);
    let writes = lab.calls("createPlaylist").await;
    assert_eq!(writes.len(), 2);
    assert!(
        writes[1]
            .1
            .contains(&("playlistId".into(), playlist.clone()))
    );
}

/// The ISRC of the files (#93): the same one tells which of two is the song, or that a title written
/// in another way is it; a different one says nothing, because a recording often has several.
/// Another version stays another song, whatever its ISRC.
#[tokio::test]
async fn the_isrc_of_a_library_file_identifies_the_song() {
    let f = fixture(json!({})).await;
    let lab = &f.lab;
    for (id, title, isrc) in [
        ("s-brisa-1", "Brisa", json!([])),
        ("s-brisa-2", "Brisa", json!(["not-an-isrc", "ESA012600001"])),
        ("s-marea", "Marea", json!(["ESA012600002"])),
        ("s-calma", "Calma", json!(["ESA012600099"])),
        ("s-lluvia", "Lluvia", json!(["ESA012600004"])),
    ] {
        library_song(lab, id, title, "Faro Sur").await;
        lab.nd.songs.lock().await.last_mut().unwrap()["isrc"] = isrc;
    }
    let ana = lab.login("ana").await;
    let content = "Track Name,Artist Name(s),Album Name,Duration (ms),ISRC\n\
        Brisa,Faro Sur,Costa,1000,ES-A01-26-00001\n\
        Marea (Del espectáculo Costa),Faro Sur,Costa,1000,ESA012600002\n\
        Calma,Faro Sur,Costa,1000,ESA012600003\n\
        Lluvia (En directo),Faro Sur,Costa,1000,ESA012600004\n";
    let id = start(lab, &ana, content, None).await;
    let v = stopped(lab, &ana, &id).await;
    let songs: Vec<&Value> = (0..3).map(|i| &v["items"][i]["song_id"]).collect();
    assert_eq!(songs, ["s-brisa-2", "s-marea", "s-calma"], "{v}");
    assert_eq!(v["existing"], 3);
    assert_eq!(v["items"][3]["state"], "review");
    assert!(fetched(&f.log).is_empty());
}

/// With no provider to ask, an import still recognises the songs of the library and ends; the rest
/// wait for the person.
#[tokio::test]
async fn an_import_without_a_provider_keeps_what_the_library_has() {
    let lab = Lab::new_with(None, |cfg| cfg.sources.youtube.clear()).await;
    library_song(&lab, "s-brisa", "Brisa", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Brisa,Faro Sur,Costa,1000\nMarea,Ola Lenta,Costa,1000\n");
    let id = start(&lab, &ana, &content, None).await;
    let v = stopped(&lab, &ana, &id).await;
    assert_eq!((&v["status"], &v["existing"]), (&json!("done"), &json!(1)));
    assert_eq!(v["items"][0]["song_id"], "s-brisa");
    assert_eq!(v["items"][1]["song_id"], Value::Null, "{v}");
    let playlist = v["playlistId"].as_str().unwrap().to_owned();
    assert_eq!(playlist_songs(&lab, &playlist).await, [json!("s-brisa")]);
}

#[tokio::test]
async fn a_question_is_answered_by_a_choice_and_an_omission_waits_in_the_manual_inbox() {
    let f = fixture(json!({
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta"),
                            found("vidmarea002", "Marea", "Ola Lenta")],
        // Nothing found: the next queries are tried too.
        "Ola Lenta Nada": [],
        "\"Nada\" Ola Lenta": [],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Marea,Ola Lenta,Costa,1000\nNada,Ola Lenta,,1000\n");
    let id = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (v["status"].clone(), v["phase"].clone()),
        (json!("done"), json!("review"))
    );
    assert_eq!(
        (v["needsReview"].clone(), v["errors"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(v["playlistId"], Value::Null, "no song yet, no playlist");
    let question = &v["items"][0];
    assert_eq!(
        (question["state"].clone(), question["reason"].clone()),
        (json!("review"), json!("ambiguous"))
    );
    assert_eq!(question["comparison_reason"], "multiple_compatible_sources");
    assert_eq!(question["candidates"].as_array().unwrap().len(), 2);
    assert_eq!(
        question["search_attempts"].as_array().unwrap().len(),
        1,
        "two recordings that both qualify end the search: more queries only add to them"
    );
    assert_eq!(v["items"][1]["state"], "not_found");
    assert!(
        fetched(&f.log).is_empty(),
        "nothing is downloaded without a choice"
    );

    let revision = question["choiceRevision"].as_i64().unwrap();
    let stale = decide(
        lab,
        &ana,
        &id,
        json!({"revision": 0, "action": "confirm", "index": 0,
        "source_id": "vidmarea002", "itemRevision": revision + 1}),
    )
    .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    let (status, chosen) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": 0, "action": "confirm",
        "index": 0, "source_id": "vidmarea002", "itemRevision": revision}),
    )
    .await;
    assert_eq!(status, 200, "{chosen}");
    assert_eq!(chosen["status"], "running");
    let v = stopped(lab, &ana, &id).await;
    let item = &v["items"][0];
    assert_eq!(
        (item["state"].clone(), item["decision"].clone()),
        (json!("ready"), json!("confirmed"))
    );
    assert_eq!(fetched(&f.log), ["vidmarea002"]);
    let playlist = v["playlistId"].as_str().unwrap();
    assert_eq!(
        playlist_songs(lab, playlist).await,
        [item["song_id"].clone()]
    );

    let omitted = v["items"][1]["choiceRevision"].as_i64().unwrap();
    let (status, skipped) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": 0, "action": "skip",
        "index": 1, "itemRevision": omitted}),
    )
    .await;
    assert_eq!(status, 200, "{skipped}");
    assert_eq!(skipped["items"][1]["manualPending"], true);
    assert_eq!(skipped["status"], "done", "an omission starts no work");
    let (_, inbox) = lab.json(Method::GET, "/api/manual-inbox", &ana, None).await;
    let entry = &inbox["items"][0];
    assert_eq!(entry["track"]["title"], "Nada");
    assert_eq!(
        (
            entry["originImportId"].clone(),
            entry["originIndex"].clone()
        ),
        (json!(id), json!(1))
    );
    assert_eq!(
        (entry["status"].clone(), entry["revision"].clone()),
        (json!("pending"), json!(0))
    );
    let bruno = lab.login("bruno").await;
    let (_, theirs) = lab
        .json(Method::GET, "/api/manual-inbox", &bruno, None)
        .await;
    assert_eq!(theirs, json!({"items": []}), "the inbox is private");
    let path = format!("/api/manual-inbox/{}", entry["id"].as_str().unwrap());
    let (status, _) = lab
        .json(Method::DELETE, &path, &ana, Some(json!({"revision": 1})))
        .await;
    assert_eq!(status, 409);
    let (status, _) = lab
        .json(Method::DELETE, &path, &bruno, Some(json!({"revision": 0})))
        .await;
    assert_eq!(status, 404);
    let (status, v) = lab
        .json(Method::DELETE, &path, &ana, Some(json!({"revision": 0})))
        .await;
    assert_eq!((status, v), (200, json!({"deleted": true})));
    let (_, inbox) = lab.json(Method::GET, "/api/manual-inbox", &ana, None).await;
    assert_eq!(inbox, json!({"items": []}));
}

#[tokio::test]
async fn one_import_runs_per_person_and_a_paused_one_continues() {
    let f = fixture(json!({
        "Faro Sur Lento": {"sleep": 2, "results": [found("vidlento001", "Lento", "Faro Sur")]},
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let id = start(
        lab,
        &ana,
        &format!("{HEADER}Lento,Faro Sur,Costa,1000\n"),
        None,
    )
    .await;
    let body = json!({"name": "Otra", "content": format!("{HEADER}Marea,Ola Lenta,Costa,1000\n")});
    let (status, refused) = lab
        .json(Method::POST, "/api/import/file", &ana, Some(body.clone()))
        .await;
    assert_eq!(status, 429, "{refused}");
    assert_eq!(
        refused["detail"],
        "an import is already running for this user"
    );
    let (status, theirs) = lab
        .json(Method::POST, "/api/import/file", &bruno, Some(body))
        .await;
    assert_eq!(
        status, 200,
        "another person's import runs meanwhile: {theirs}"
    );

    let (status, paused) = lab
        .json(
            Method::POST,
            &format!("/api/import/{id}/cancel"),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 200, "{paused}");
    assert_eq!(paused["acceptingDecisions"], false);
    let begin = Instant::now();
    let v = loop {
        let (_, v) = lab
            .json(Method::GET, &format!("/api/import/{id}"), &ana, None)
            .await;
        if v["status"] != "running" {
            break v;
        }
        assert!(begin.elapsed() < Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        (v["status"].clone(), v["resumeAvailable"].clone()),
        (json!("error"), json!(true))
    );
    assert_eq!(v["phase"], "paused");
    assert!(
        fetched(&f.log).iter().all(|v| v != "vidlento001"),
        "nothing downloaded after the pause"
    );
    stopped(lab, &bruno, theirs["importId"].as_str().unwrap()).await;

    let (status, resumed) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": v["revision"], "action": "resume"}),
    )
    .await;
    assert_eq!(status, 200, "{resumed}");
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (v["status"].clone(), v["ready"].clone()),
        (json!("done"), json!(1)),
        "{v}"
    );
    assert!(fetched(&f.log).contains(&"vidlento001".to_owned()));
}

#[tokio::test]
async fn an_unanswered_creation_is_recovered_by_attaching_the_playlist() {
    let f = fixture(json!({})).await;
    let lab = &f.lab;
    library_song(lab, "s-brisa", "Brisa", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let id = start(
        lab,
        &ana,
        &format!("{HEADER}Brisa,Faro Sur,Costa,1000\n"),
        None,
    )
    .await;
    let v = stopped(lab, &ana, &id).await;
    let created = v["playlistId"].as_str().unwrap().to_owned();
    // The creation's answer was lost: the import paused knowing only that it asked.
    let public = downloads::parse_public(&id).unwrap();
    lab.s
        .store
        .facts
        .write(move |c| {
            c.execute(
                "UPDATE jobs SET state='paused',error='playlist creation uncertain; attach the \
                 existing playlist to recover' WHERE public_id=?",
                [public.as_slice()],
            )?;
            c.execute(
                "UPDATE imports SET playlist_ref=NULL,create_intent=1,phase='recovery' \
                 WHERE job_id=(SELECT id FROM jobs WHERE public_id=?)",
                [public.as_slice()],
            )?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    let (_, v) = lab
        .json(Method::GET, &format!("/api/import/{id}"), &ana, None)
        .await;
    let revision = v["revision"].as_i64().unwrap();
    let path = format!("/api/import/{id}/attach");
    let attach = |revision: i64, playlist: &str| {
        let body = json!({"revision": revision, "playlistId": playlist});
        lab.json(Method::POST, &path, &ana, Some(body))
    };
    let (status, stale) = attach(revision + 1, &created).await;
    assert_eq!(
        (status, stale["detail"].clone()),
        (409, json!("import changed; reload before attaching"))
    );
    lab.nd
        .playlists
        .lock()
        .await
        .push(json!({"id": "pl-other", "name": "Otra", "owner": "ana",
        "_owner": "u-ana", "_songs": []}));
    let (status, differs) = attach(revision, "pl-other").await;
    assert_eq!(
        (status, differs["detail"].clone()),
        (409, json!("existing playlist differs from imported songs"))
    );
    let (_, v) = lab
        .json(Method::GET, &format!("/api/import/{id}"), &ana, None)
        .await;
    assert_eq!(v["status"], "error", "still paused");
    assert_eq!(v["revision"], revision + 2, "reserved, then released");
    let (status, v) = attach(revision + 2, &created).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (v["status"].clone(), v["error"].clone()),
        (json!("done"), Value::Null)
    );
    assert_eq!(v["playlistId"], json!(created));
    assert_eq!(
        lab.calls("createPlaylist").await.len(),
        1,
        "never created twice"
    );
}

#[tokio::test]
async fn the_owners_export_completes_a_partial_import() {
    let f = fixture(json!({"Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")]})).await;
    let lab = &f.lab;
    library_song(lab, "s-brisa", "Brisa", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let first = format!("{HEADER}Brisa,Faro Sur,Costa,1000\n");
    let id = start(lab, &ana, &first, None).await;
    let v = stopped(lab, &ana, &id).await;
    let playlist = v["playlistId"].as_str().unwrap().to_owned();
    let different = format!("{HEADER}Otra,Faro Sur,Costa,1000\nMarea,Ola Lenta,Costa,1000\n");
    let (status, refused) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": v["revision"],
        "action": "refresh_source", "content": different}),
    )
    .await;
    assert_eq!(status, 409, "{refused}");
    let (_, v) = lab
        .json(Method::GET, &format!("/api/import/{id}"), &ana, None)
        .await;
    assert_eq!(v["total"], 1, "the original positions are kept");
    let complete = format!("{first}Marea,Ola Lenta,Costa,1000\n");
    let (status, v) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": v["revision"],
        "action": "refresh_source", "content": complete}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (v["total"].clone(), v["ready"].clone()),
        (json!(2), json!(2)),
        "{v}"
    );
    assert_eq!(playlist_songs(lab, &playlist).await.len(), 2);
}

#[test]
fn three_imports_run_at_once_and_one_per_person() {
    let imports = Imports::default();
    assert!(imports.reserve(1, 10).is_ok());
    let same = imports.reserve(1, 11).err().unwrap();
    assert_eq!(same.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(imports.reserve(2, 12).is_ok() && imports.reserve(3, 13).is_ok());
    let full = imports.reserve(4, 14).err().unwrap();
    assert_eq!(full.2.as_deref(), Some("import queue is full"));
    imports.release(10);
    assert!(imports.reserve(4, 14).is_ok());
}

/// The state of the import when its playlist appears, and the songs in it.
async fn first_batch(lab: &Lab, token: &str, id: &str) -> (Value, Vec<Value>) {
    let begin = Instant::now();
    loop {
        let (_, v) = lab
            .json(Method::GET, &format!("/api/import/{id}"), token, None)
            .await;
        if let Some(playlist) = v["playlistId"].as_str() {
            return (v["status"].clone(), playlist_songs(lab, playlist).await);
        }
        assert!(
            begin.elapsed() < Duration::from_secs(30),
            "no playlist: {v}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn songs_the_library_has_do_not_wait_for_the_downloads() {
    let f = fixture(json!({
        "Ola Lenta Marea": [found("slowmarea01", "Marea", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    library_song(lab, "nd-lluvia", "Lluvia", "Faro Sur").await;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Lluvia,Faro Sur,Costa,1000\nMarea,Ola Lenta,Costa,1000\n");
    let id = start(lab, &ana, &content, None).await;
    let early = first_batch(lab, &ana, &id).await;
    assert_eq!(early, (json!("running"), vec![json!("nd-lluvia")]));
    assert_eq!(stopped(lab, &ana, &id).await["ready"], 2);
}

/// Each position asked the database at once. Past its queue, a choice made before was asked again,
/// some songs failed and other requests got 503.
#[tokio::test]
async fn a_large_import_does_not_flood_the_database() {
    let two = [
        found("vidmarea001", "Marea", "Ola Lenta"),
        found("vidmarea002", "Marea", "Ola Lenta"),
    ];
    let catalogue = json!({"Ola Lenta Marea": two});
    let f = fixture_with(catalogue, |cfg| cfg.storage.queue_capacity = 24).await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let marea = "Marea,Ola Lenta,Costa,1000\n";
    let first = start(lab, &ana, &format!("{HEADER}{marea}"), None).await;
    let v = stopped(lab, &ana, &first).await;
    let choice = json!({"revision": v["revision"], "action": "confirm", "index": 0,
        "source_id": "vidmarea002", "itemRevision": v["items"][0]["choiceRevision"]});
    assert_eq!(decide(lab, &ana, &first, choice).await.0, 200);
    stopped(lab, &ana, &first).await;
    lab.nd.songs.lock().await.clear();
    remove_files(&lab.music());

    let songs = 300;
    let mut content = HEADER.to_owned();
    for n in 0..songs {
        let title = format!("Lluvia {n:04}");
        library_song(lab, &format!("nd-{n:04}"), &title, "Faro Sur").await;
        content.push_str(&format!("{title},Faro Sur,Costa,1000\n"));
    }
    content.push_str(marea);
    let id = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &id).await;
    let unlike = |i: &&Value| i["state"] != "ready" || !i["reason"].is_null();
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.iter().find(unlike), None);
    assert_eq!(items[songs]["remembered"], true, "not asked again");
    let playlist = playlist_songs(lab, v["playlistId"].as_str().unwrap()).await;
    assert_eq!(playlist.len(), songs + 1);
    assert_eq!(playlist[songs - 1], json!(format!("nd-{:04}", songs - 1)));
}

#[tokio::test]
async fn the_playlist_grows_while_the_import_goes_on() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("vidlluvia01", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("slowmarea01", "Marea", "Ola Lenta")],
        "Ola Lenta Brisa": [found("slowbrisa01", "Brisa", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let content = format!(
        "{HEADER}Lluvia,Faro Sur,Costa,1000\nMarea,Ola Lenta,Costa,1000\nBrisa,Ola Lenta,Costa,1000\n"
    );
    let id = start(lab, &ana, &content, None).await;
    // The first song is in the playlist while the two slow ones still download (five seconds).
    let early = first_batch(lab, &ana, &id).await;
    assert_eq!(early.0, "running");
    assert_eq!(early.1.len(), 1);
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (v["status"].clone(), v["ready"].clone()),
        (json!("done"), json!(3))
    );
    let playlist = v["playlistId"].as_str().unwrap();
    let ids: Vec<Value> = (0..3).map(|i| v["items"][i]["song_id"].clone()).collect();
    assert_eq!(
        playlist_songs(lab, playlist).await,
        ids,
        "source order at the end"
    );
    assert_eq!(
        lab.calls("createPlaylist").await.len(),
        2,
        "created with the first song, rewritten once with the other two"
    );
}

#[tokio::test]
async fn a_failed_download_is_tried_again_after_the_others() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("bliplluvia1", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Lluvia,Faro Sur,Costa,1000\nMarea,Ola Lenta,Costa,1000\n");
    let id = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (v["status"].clone(), v["phase"].clone(), v["ready"].clone()),
        (json!("done"), json!("complete"), json!(2)),
        "{v}"
    );
    let log = fetched(&f.log);
    assert_eq!(
        log.iter().filter(|v| *v == "bliplluvia1").count(),
        3,
        "two tries in its turn, one more at the end: {log:?}"
    );
    assert_eq!(v["items"][0]["retried_later"], true);
    let playlist = v["playlistId"].as_str().unwrap();
    assert_eq!(playlist_songs(lab, playlist).await.len(), 2);
}

#[tokio::test]
async fn a_repeated_song_is_downloaded_once_and_a_withdrawn_one_is_not_asked_for_again() {
    let f = fixture(json!({
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")],
        "Faro Sur Lluvia": [found("gonelluvia1", "Lluvia", "Faro Sur")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let marea = "Marea,Ola Lenta,Costa,1000\n";
    let content = format!("{HEADER}{marea}{marea}Lluvia,Faro Sur,Costa,1000\n{marea}");
    let id = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(v["ready"], 3, "{v}");
    let songs: Vec<&Value> = [0, 1, 3].map(|n| &v["items"][n]["song_id"]).to_vec();
    assert!(songs.iter().all(|s| *s == songs[0]), "{songs:?}");
    let withdrawn = &v["items"][2];
    assert_eq!(
        (&withdrawn["state"], &withdrawn["reason"]),
        (&json!("download_failed"), &json!("provider_unavailable"))
    );
    assert!(withdrawn["retried_later"].is_null(), "{withdrawn}");
    let mut log = fetched(&f.log);
    log.sort();
    assert_eq!(log, ["gonelluvia1", "vidmarea001"]);
}

#[tokio::test]
async fn a_choice_made_once_is_not_asked_again() {
    let f = fixture(json!({
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta"),
                            found("vidmarea002", "Marea", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Marea,Ola Lenta,Costa,1000\n");
    let first = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &first).await;
    assert_eq!(v["items"][0]["reason"], "ambiguous");
    let revision = v["items"][0]["choiceRevision"].clone();
    let (status, _) = decide(
        lab,
        &ana,
        &first,
        json!({"revision": 0, "action": "confirm", "index": 0,
        "source_id": "vidmarea002", "itemRevision": revision}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        stopped(lab, &ana, &first).await["items"][0]["state"],
        "ready"
    );
    // The song leaves the library (another library, a deleted file): a new import of the same
    // list does not ask again, it fetches the recording chosen before without searching.
    lab.nd.songs.lock().await.clear();
    remove_files(&lab.music());
    let again = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &again).await;
    let item = &v["items"][0];
    assert_eq!(
        (
            item["state"].clone(),
            item["decision"].clone(),
            item["remembered"].clone()
        ),
        (json!("ready"), json!("confirmed"), json!(true)),
        "{v}"
    );
    assert_eq!(item["search_attempts"], Value::Null, "no search");
    assert_eq!(fetched(&f.log), ["vidmarea002", "vidmarea002"]);
    // Another person is asked: a choice is personal.
    let bruno = lab.login("bruno").await;
    let theirs = start(lab, &bruno, &content, None).await;
    assert_eq!(
        stopped(lab, &bruno, &theirs).await["items"][0]["reason"],
        "ambiguous"
    );
}

fn remove_files(dir: &std::path::Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            remove_files(&path);
        } else {
            std::fs::remove_file(path).unwrap();
        }
    }
}

#[tokio::test]
async fn a_choice_made_during_the_import_is_downloaded_at_once() {
    let f = fixture(json!({
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta"),
                            found("vidmarea002", "Marea", "Ola Lenta")],
        "Faro Sur Lluvia": [found("slowlluvia1", "Lluvia", "Faro Sur")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let content = format!("{HEADER}Marea,Ola Lenta,Costa,1000\nLluvia,Faro Sur,Costa,1000\n");
    let id = start(lab, &ana, &content, None).await;
    // The question is there while the other song still downloads (five seconds).
    let begin = Instant::now();
    let question = loop {
        let (_, v) = lab
            .json(Method::GET, &format!("/api/import/{id}"), &ana, None)
            .await;
        if v["items"][0]["state"] == "review" {
            break v;
        }
        assert!(
            begin.elapsed() < Duration::from_secs(30),
            "no question: {v}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(question["status"], "running");
    let (status, v) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": 0, "action": "confirm", "index": 0, "source_id": "vidmarea002",
               "itemRevision": question["items"][0]["choiceRevision"]}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    // Fetched while the slow song is still downloading, not after the round.
    let answered = Instant::now();
    while !fetched(&f.log).contains(&"vidmarea002".to_owned()) {
        assert!(
            answered.elapsed() < Duration::from_secs(30),
            "never fetched: {:?}",
            fetched(&f.log)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (_, during) = lab
        .json(Method::GET, &format!("/api/import/{id}"), &ana, None)
        .await;
    assert_eq!(
        (
            during["status"].clone(),
            during["items"][1]["state"].clone()
        ),
        (json!("running"), json!("downloading")),
        "the choice waited for the other download: {during}"
    );
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (v["status"].clone(), v["phase"].clone(), v["ready"].clone()),
        (json!("done"), json!("complete"), json!(2)),
        "{v}"
    );
    let playlist = v["playlistId"].as_str().unwrap();
    assert_eq!(
        playlist_songs(lab, playlist).await,
        [
            v["items"][0]["song_id"].clone(),
            v["items"][1]["song_id"].clone()
        ]
    );
}

// Batches (#85). ---------------------------------------------------------------------------------

fn spotify_track(title: &str, artist: &str) -> Value {
    json!({"title": title, "artist": artist, "album": "Costa", "duration": 1})
}

/// The batch once its queue stopped moving: no import running and the batch not running.
async fn batch_settled(lab: &Lab, token: &str, id: &str) -> Value {
    let begin = Instant::now();
    loop {
        // Nothing running first, then the batch: read the other way round, the batch could be
        // from just before its import's end.
        let idle = lab.s.library.imports.lock().is_empty();
        let (status, v) = lab
            .json(Method::GET, &format!("/api/import-batch/{id}"), token, None)
            .await;
        assert_eq!(status, 200, "{v}");
        if idle && v["status"] != "running" {
            return v;
        }
        assert!(
            begin.elapsed() < Duration::from_secs(60),
            "still running: {v}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn batch_post(lab: &Lab, token: &str, id: &str, verb: &str, body: Value) -> (u16, Value) {
    lab.json(
        Method::POST,
        &format!("/api/import-batch/{id}/{verb}"),
        token,
        Some(body),
    )
    .await
}

#[tokio::test]
async fn a_batch_imports_its_playlists_one_after_another() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("vidlluvia01", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    // An earlier import named like one of the playlists marks it as existing.
    let earlier = start(
        lab,
        &ana,
        &format!("{HEADER}Lluvia,Faro Sur,Costa,1000\n"),
        None,
    )
    .await;
    stopped(lab, &ana, &earlier).await;
    let body = json!({"playlists": [
        {"name": " viaje ", "tracks": [spotify_track("Lluvia", "Faro Sur")]},
        {"name": "Vacía", "tracks": []},
        {"name": "Otra", "tracks": [spotify_track("Marea", "Ola Lenta")]},
    ]});
    let (status, proposal) = lab
        .json(
            Method::POST,
            "/api/import-batch/spotify",
            &ana,
            Some(body.clone()),
        )
        .await;
    assert_eq!(status, 200, "{proposal}");
    assert_eq!(
        (proposal["status"].clone(), proposal["source"].clone()),
        (json!("preview"), json!("spotify"))
    );
    let summary: Vec<Value> = proposal["playlists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| json!([p["name"], p["total"], p["note"], p["existing"], p["state"]]))
        .collect();
    assert_eq!(
        summary,
        [
            json!(["viaje", 1, null, true, "idle"]),
            json!(["Vacía", 0, "empty", false, "idle"]),
            json!(["Otra", 1, null, false, "idle"])
        ]
    );
    // A new proposal replaces one never started.
    let (_, replaced) = lab
        .json(Method::POST, "/api/import-batch/spotify", &ana, Some(body))
        .await;
    let id = replaced["id"].as_str().unwrap().to_owned();
    let (status, _) = lab
        .json(
            Method::GET,
            &format!("/api/import-batch/{}", proposal["id"].as_str().unwrap()),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 404);
    let (_, latest) = lab.json(Method::GET, "/api/import-batch", &ana, None).await;
    assert_eq!(latest["batch"]["id"], json!(id));
    let bruno = lab.login("bruno").await;
    let (status, _) = lab
        .json(
            Method::GET,
            &format!("/api/import-batch/{id}"),
            &bruno,
            None,
        )
        .await;
    assert_eq!(status, 404, "a batch is private");

    let (status, refused) = batch_post(lab, &ana, &id, "start", json!({"selected": [3]})).await;
    assert_eq!(
        (status, refused["detail"].clone()),
        (400, json!("invalid playlist position"))
    );
    let (status, _) = batch_post(lab, &ana, &id, "start", json!({"selected": [1]})).await;
    assert_eq!(status, 422, "the empty playlist cannot be imported");
    let (status, started) = batch_post(
        lab,
        &ana,
        &id,
        "start",
        json!({"selected": [0, 1, 2], "names": {"2": "  Otra lista  "}}),
    )
    .await;
    assert_eq!(status, 200, "{started}");
    assert_eq!(started["status"], "running");
    assert_eq!(started["playlists"][0]["state"], "running");
    assert_eq!(started["playlists"][1]["state"], "skipped");
    assert_eq!(started["playlists"][2]["state"], "waiting");
    let (status, _) = batch_post(lab, &ana, &id, "start", json!({"selected": [0]})).await;
    assert_eq!(status, 409, "already started");

    let v = batch_settled(lab, &ana, &id).await;
    assert_eq!(v["status"], "done", "{v}");
    for (index, name) in [(0, "viaje"), (2, "Otra lista")] {
        let entry = &v["playlists"][index];
        assert_eq!(entry["state"], "started", "{v}");
        assert_eq!(entry["name"], name);
        assert_eq!(entry["import"]["status"], "done");
        assert_eq!(
            (
                entry["import"]["total"].clone(),
                entry["import"]["current"].clone()
            ),
            (json!(1), json!(1))
        );
        let import = entry["importId"].as_str().unwrap();
        let (_, view) = lab
            .json(Method::GET, &format!("/api/import/{import}"), &ana, None)
            .await;
        assert_eq!(view["sourceInfo"]["batch_id"], json!(id));
        assert_eq!(view["sourceInfo"]["metadata_source"], "spotify_login");
        assert_eq!(view["name"], name);
    }
    let (status, _) = batch_post(lab, &ana, &id, "remove", json!({"index": 0})).await;
    assert_eq!(status, 409, "only a waiting playlist leaves the queue");

    // Forgetting the batch keeps the imports.
    let (status, v) = lab
        .json(
            Method::DELETE,
            &format!("/api/import-batch/{id}"),
            &ana,
            None,
        )
        .await;
    assert_eq!((status, v), (200, json!({"deleted": true})));
    let (_, latest) = lab.json(Method::GET, "/api/import-batch", &ana, None).await;
    assert_eq!(latest, json!({"batch": null}));
    let (_, imports) = lab.json(Method::GET, "/api/imports", &ana, None).await;
    assert_eq!(imports["imports"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn a_paused_batch_finishes_its_import_and_waits_for_continuar() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("slowlluvia1", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta")],
        "Ola Lenta Brisa": [found("vidbrisa001", "Brisa", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let body = json!({"playlists": [
        {"name": "Una", "tracks": [spotify_track("Lluvia", "Faro Sur")]},
        {"name": "Dos", "tracks": [spotify_track("Marea", "Ola Lenta")]},
        {"name": "Tres", "tracks": [spotify_track("Brisa", "Ola Lenta")]},
    ]});
    let (_, proposal) = lab
        .json(Method::POST, "/api/import-batch/spotify", &ana, Some(body))
        .await;
    let id = proposal["id"].as_str().unwrap().to_owned();
    let (status, _) = batch_post(lab, &ana, &id, "start", json!({"selected": [0, 1, 2]})).await;
    assert_eq!(status, 200);
    // Paused while the first (slow) one runs: it finishes, the next does not start.
    let (_, paused) = batch_post(lab, &ana, &id, "pause", json!({})).await;
    assert_eq!(
        (paused["status"].clone(), paused["reason"].clone()),
        (json!("paused"), json!("user"))
    );
    let (status, _) = batch_post(lab, &ana, &id, "remove", json!({"index": 2})).await;
    assert_eq!(status, 200, "a waiting playlist leaves the queue");
    let v = batch_settled(lab, &ana, &id).await;
    assert_eq!(v["status"], "paused");
    assert_eq!(v["playlists"][0]["state"], "started");
    assert_eq!(v["playlists"][0]["import"]["status"], "done");
    assert_eq!(v["playlists"][1]["state"], "waiting");
    assert_eq!(v["playlists"][2]["state"], "skipped");

    let (status, resumed) = batch_post(lab, &ana, &id, "resume", json!({})).await;
    assert_eq!(status, 200, "{resumed}");
    assert_eq!(resumed["playlists"][1]["state"], "running");
    let v = batch_settled(lab, &ana, &id).await;
    assert_eq!(v["status"], "done", "{v}");
    assert_eq!(v["playlists"][1]["import"]["status"], "done");
    let (status, _) = batch_post(lab, &ana, &id, "resume", json!({})).await;
    assert_eq!(status, 409, "a finished batch cannot be continued");
}

#[tokio::test]
async fn a_batch_waits_for_another_import_and_stops_when_its_import_is_paused() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("slowlluvia1", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("slowmarea01", "Marea", "Ola Lenta")],
        "Ola Lenta Brisa": [found("vidbrisa001", "Brisa", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    // Another import of hers runs: the queue cannot start and waits as `busy`.
    let other = start(
        lab,
        &ana,
        &format!("{HEADER}Lluvia,Faro Sur,Costa,1000\n"),
        None,
    )
    .await;
    let body = json!({"playlists": [
        {"name": "Dos", "tracks": [spotify_track("Marea", "Ola Lenta")]},
        {"name": "Tres", "tracks": [spotify_track("Brisa", "Ola Lenta")]},
    ]});
    let (_, proposal) = lab
        .json(Method::POST, "/api/import-batch/spotify", &ana, Some(body))
        .await;
    let id = proposal["id"].as_str().unwrap().to_owned();
    let (_, busy) = batch_post(lab, &ana, &id, "start", json!({"selected": [0, 1]})).await;
    assert_eq!(
        (
            busy["status"].clone(),
            busy["reason"].clone(),
            busy["playlists"][0]["state"].clone()
        ),
        (json!("paused"), json!("busy"), json!("waiting"))
    );
    stopped(lab, &ana, &other).await;
    let (_, resumed) = batch_post(lab, &ana, &id, "resume", json!({})).await;
    assert_eq!(resumed["playlists"][0]["state"], "running", "{resumed}");
    // Pausing that import (its «Pausar») pauses the queue as the person's choice.
    let import = resumed["playlists"][0]["importId"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _) = lab
        .json(
            Method::POST,
            &format!("/api/import/{import}/cancel"),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 200);
    let v = batch_settled(lab, &ana, &id).await;
    assert_eq!(
        (v["status"].clone(), v["reason"].clone()),
        (json!("paused"), json!("user")),
        "{v}"
    );
    assert_eq!(v["playlists"][0]["state"], "started");
    assert_eq!(v["playlists"][0]["import"]["status"], "paused");
    // «Continuar» on the batch leaves the import the person paused as it is and goes on.
    let (_, resumed) = batch_post(lab, &ana, &id, "resume", json!({})).await;
    assert_eq!(resumed["playlists"][1]["state"], "running", "{resumed}");
    let v = batch_settled(lab, &ana, &id).await;
    assert_eq!(v["status"], "done", "{v}");
    assert_eq!(v["playlists"][0]["import"]["status"], "paused");
}

#[tokio::test]
async fn an_exportify_archive_becomes_a_proposal() {
    use std::io::Write;
    let f = fixture(json!({})).await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let mut raw = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut raw);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("road_trip.csv", options).unwrap();
        zip.write_all(format!("{HEADER}Lluvia,Faro Sur,Costa,1000\n").as_bytes())
            .unwrap();
        zip.start_file("notes.txt", options).unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
    }
    let upload = |bytes: Vec<u8>| {
        let req = axum::http::Request::post("/api/import-batch/zip")
            .header("x-session-id", ana.as_str())
            .header("content-type", "application/zip")
            .body(axum::body::Body::from(bytes))
            .unwrap();
        async {
            let response = tower::ServiceExt::oneshot(lab.s.router(), req)
                .await
                .unwrap();
            let status = response.status().as_u16();
            let body = http_body_util::BodyExt::collect(response.into_body())
                .await
                .unwrap()
                .to_bytes();
            (
                status,
                serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
            )
        }
    };
    let (status, v) = upload(raw.into_inner()).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (v["source"].clone(), v["status"].clone()),
        (json!("zip"), json!("preview"))
    );
    assert_eq!(v["playlists"][0]["name"], "Road trip");
    assert_eq!(v["playlists"][0]["total"], 1);
    let (status, v) = upload(vec![0; MAX_ZIP_FOR_TESTS + 1]).await;
    assert_eq!(
        (status, v["detail"].clone()),
        (413, json!("the archive exceeds the 8 MiB limit"))
    );
    let (status, v) = upload(b"not a zip".to_vec()).await;
    assert_eq!(
        (status, v["detail"].clone()),
        (422, json!("the file is not a ZIP archive"))
    );
    // An owner's export past the server's 1 MiB request limit still reaches the import.
    let long = format!(
        "{HEADER}Lluvia,Faro Sur,Costa,1000\n{}",
        "\n".repeat(2 << 20)
    );
    let id = start(lab, &ana, &long, None).await;
    stopped(lab, &ana, &id).await;
}

const MAX_ZIP_FOR_TESTS: usize = 8 << 20;

/// One second of tone as an MP3, written by ffmpeg.
fn mp3(dir: &std::path::Path) -> Vec<u8> {
    let out = dir.join("tone.mp3");
    let made = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:duration=1")
        .args(["-c:a", "libmp3lame", "-b:a", "64k"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read(out).unwrap()
}

async fn upload_mp3(
    lab: &Lab,
    token: &str,
    path: &str,
    bytes: Vec<u8>,
    headers: &[(&str, &str)],
) -> (u16, axum::http::HeaderMap, Value) {
    let mut req = axum::http::Request::post(path).header("x-session-id", token);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let response = tower::ServiceExt::oneshot(
        lab.s.router(),
        req.body(axum::body::Body::from(bytes)).unwrap(),
    )
    .await
    .unwrap();
    let (parts, body) = response.into_parts();
    let body = http_body_util::BodyExt::collect(body)
        .await
        .unwrap()
        .to_bytes();
    (
        parts.status.as_u16(),
        parts.headers,
        serde_json::from_slice(&body).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn an_owners_mp3_is_saved_and_found_again_by_its_marker() {
    let f = fixture(json!({"Ola Lenta Nada": [], "\"Nada\" Ola Lenta": []})).await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let id = start(
        lab,
        &ana,
        &format!("{HEADER}Nada,Ola Lenta,Costa,1000\n"),
        None,
    )
    .await;
    let v = stopped(lab, &ana, &id).await;
    let omitted = v["items"][0]["choiceRevision"].as_i64().unwrap();
    let (status, _) = decide(
        lab,
        &ana,
        &id,
        json!({"revision": 0, "action": "skip", "index": 0, "itemRevision": omitted}),
    )
    .await;
    assert_eq!(status, 200);
    let (_, inbox) = lab.json(Method::GET, "/api/manual-inbox", &ana, None).await;
    let ident = inbox["items"][0]["id"].as_str().unwrap().to_owned();
    let upload = format!("/api/manual-inbox/{ident}/upload");
    let refresh = format!("/api/manual-inbox/{ident}/refresh");
    let tone = mp3(f._dir.path());
    let mpeg = ("content-type", "audio/mpeg");

    // Refusals before anything is written.
    let (status, _) = lab
        .json(Method::POST, &refresh, &ana, Some(json!({"revision": 0})))
        .await;
    assert_eq!(status, 409, "nothing uploaded yet");
    let (status, _, _) = upload_mp3(lab, &ana, &upload, tone.clone(), &[mpeg]).await;
    assert_eq!(status, 422, "the revision header is required");
    let (status, _, v) = upload_mp3(
        lab,
        &ana,
        &upload,
        tone.clone(),
        &[("x-item-revision", "0"), ("content-type", "audio/wav")],
    )
    .await;
    assert_eq!(
        (status, v["detail"].clone()),
        (415, json!("provide an MP3 using audio/mpeg"))
    );
    let (status, _, _) = upload_mp3(
        lab,
        &ana,
        &upload,
        tone.clone(),
        &[("x-item-revision", "1"), mpeg],
    )
    .await;
    assert_eq!(status, 409, "a stale revision");
    let bruno = lab.login("bruno").await;
    let (status, _, _) = upload_mp3(
        lab,
        &bruno,
        &upload,
        tone.clone(),
        &[("x-item-revision", "0"), mpeg],
    )
    .await;
    assert_eq!(status, 404, "another person's reference");
    let (status, _, v) = upload_mp3(
        lab,
        &ana,
        &upload,
        b"not an mp3".to_vec(),
        &[("x-item-revision", "0"), mpeg],
    )
    .await;
    assert_eq!(
        (status, v["detail"].clone()),
        (422, json!("the file could not be decoded as MP3"))
    );
    let (status, _, v) = upload_mp3(
        lab,
        &ana,
        &upload,
        Vec::new(),
        &[("x-item-revision", "0"), mpeg],
    )
    .await;
    assert_eq!(
        (status, v["detail"].clone()),
        (422, json!("an MP3 file is required"))
    );

    // The upload: converted, tagged with the marker, linked into ana's library and indexed.
    let (status, _, v) = upload_mp3(
        lab,
        &ana,
        &upload,
        tone.clone(),
        &[("x-item-revision", " 0 "), mpeg],
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (
            v["status"].clone(),
            v["error"].clone(),
            v["revision"].clone()
        ),
        (json!("saved"), Value::Null, json!(3))
    );
    let song = v["songId"].as_str().unwrap().to_owned();
    let folder = lab.s.config.music.join("u-ana").join("Ola Lenta");
    let files: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().into_string().unwrap();
    assert!(
        name.starts_with("Nada [") && name.ends_with(".mp3"),
        "{name}"
    );
    {
        use lofty::prelude::*;
        let tagged = lofty::read_from_path(files[0].path()).unwrap();
        let tag = tagged.primary_tag().unwrap();
        assert_eq!(tag.title().as_deref(), Some("Nada"));
        assert_eq!(tag.album().as_deref(), Some("Costa"));
        assert!(tag.comment().unwrap().starts_with("requiem-manual:"));
    }
    let (_, inbox) = lab.json(Method::GET, "/api/manual-inbox", &ana, None).await;
    assert_eq!(inbox["items"][0], v, "the inbox lists the same");

    // Again: the saved file is found, not received again.
    let (status, _, v) = upload_mp3(
        lab,
        &ana,
        &upload,
        b"ignored".to_vec(),
        &[("x-item-revision", "3"), mpeg],
    )
    .await;
    assert_eq!(
        (status, v["revision"].clone(), v["songId"].clone()),
        (200, json!(4), json!(song))
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    let (status, v) = lab
        .json(Method::POST, &refresh, &ana, Some(json!({"revision": 4})))
        .await;
    assert_eq!(
        (status, v["revision"].clone(), v["songId"].clone()),
        (200, json!(5), json!(song))
    );
    let (status, _) = lab
        .json(Method::POST, &refresh, &ana, Some(json!({"revision": -1})))
        .await;
    assert_eq!(status, 422);

    // The file removed from the library by hand: never received again without review.
    remove_files(&folder);
    let (status, _, v) =
        upload_mp3(lab, &ana, &upload, tone, &[("x-item-revision", "5"), mpeg]).await;
    assert_eq!(
        (status, v["detail"].clone()),
        (
            409,
            json!("previously uploaded file is missing; review your library")
        )
    );
    let (status, v) = lab
        .json(Method::POST, &refresh, &ana, Some(json!({"revision": 5})))
        .await;
    assert_eq!(
        (status, v["detail"].clone()),
        (409, json!("no verified uploaded file is available"))
    );
}

/// An import of `person` that stops asking which of two recordings is «title».
async fn asking(lab: &Lab, token: &str, title: &str) -> Value {
    let id = start(
        lab,
        token,
        &format!("{HEADER}{title},Faro Sur,Costa,1000\n"),
        None,
    )
    .await;
    let begin = Instant::now();
    loop {
        let (_, v) = lab
            .json(Method::GET, &format!("/api/import/{id}"), token, None)
            .await;
        if v["status"] == "done" {
            assert_eq!(v["needsReview"], 1, "{v}");
            return v;
        }
        assert!(begin.elapsed() < Duration::from_secs(30), "{v}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}
fn two(title: &str, stem: &str) -> Value {
    json!([
        found(&format!("{stem}000001"), title, "Faro Sur"),
        found(&format!("{stem}000002"), title, "Faro Sur")
    ])
}
fn chosen(v: &Value, n: usize) -> Value {
    json!({
        "revision": v["revision"], "itemRevision": v["items"][0]["choiceRevision"],
        "action": "confirm", "index": 0,
        "source_id": v["items"][0]["candidates"][n]["track"]["source_id"],
    })
}
async fn import(lab: &Lab, token: &str, id: &Value) -> Value {
    let id = id.as_str().unwrap();
    lab.json(Method::GET, &format!("/api/import/{id}"), token, None)
        .await
        .1
}
async fn cancelled(lab: &Lab, token: &str, id: &str) {
    let path = format!("/api/import/{id}/cancel");
    assert_eq!(lab.json(Method::POST, &path, token, None).await.0, 200);
}

#[tokio::test]
async fn a_choice_with_another_import_running_is_saved_and_takes_its_turn() {
    let f = fixture(json!({
        "Faro Sur Duda": two("Duda", "vidda"),
        "Faro Sur Lento": {"sleep": 2, "results": [found("vidlento001", "Lento", "Faro Sur")]},
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let v = asking(lab, &ana, "Duda").await;
    let id = v["importId"].as_str().unwrap().to_owned();
    let slow = format!("{HEADER}Lento,Faro Sur,Costa,1000\n");
    let other = start(lab, &ana, &slow, None).await;

    let choice = chosen(&v, 1);
    let (status, saved) = decide(lab, &ana, &id, choice.clone()).await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(
        (saved["status"].clone(), saved["waitingFor"].clone()),
        (json!("queued"), json!("account")),
        "{saved}"
    );
    assert_eq!(saved["items"][0]["decision"], "confirmed");
    // Read again, as after a reload.
    let read = import(lab, &ana, &v["importId"]).await;
    assert_eq!(
        (read["waitingFor"].clone(), read["revision"].clone()),
        (json!("account"), saved["revision"].clone())
    );
    // The answer was lost and the same choice comes again; another one, made on the old data, does
    // not replace it.
    let (status, again) = decide(lab, &ana, &id, choice).await;
    assert_eq!(
        (status, again["revision"].clone()),
        (200, saved["revision"].clone()),
        "{again}"
    );
    let (status, _) = decide(lab, &ana, &id, chosen(&v, 0)).await;
    assert_eq!(status, 409);

    let done = stopped(lab, &ana, &id).await;
    assert_eq!(
        (done["status"].clone(), done["ready"].clone()),
        (json!("done"), json!(1)),
        "{done}"
    );
    assert_eq!(import(lab, &ana, &json!(other)).await["ready"], 1);
    let songs = fetched(&f.log);
    assert_eq!(
        songs.iter().filter(|v| v.starts_with("vidda")).count(),
        1,
        "{songs:?}"
    );
    assert_eq!(songs.last().map(String::as_str), Some("vidda000002"));
}

#[tokio::test]
async fn a_choice_waits_for_a_busy_server_and_a_pause_or_a_lost_session_keeps_it() {
    let f = fixture(json!({
        "Faro Sur Duda": two("Duda", "vidda"),
        "Faro Sur Otra": two("Otra", "vidot"),
        "Faro Sur Tercera": two("Tercera", "vidte"),
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let first = asking(lab, &ana, "Duda").await;
    let second = asking(lab, &ana, "Otra").await;
    let third = asking(lab, &ana, "Tercera").await;
    let imports = &lab.s.library.imports;
    for (account, job) in [(901, 9_001), (902, 9_002), (903, 9_003)] {
        imports.reserve(account, job).unwrap();
    }
    for v in [&first, &second, &third] {
        let id = v["importId"].as_str().unwrap();
        let (status, saved) = decide(lab, &ana, id, chosen(v, 0)).await;
        assert_eq!(
            (status, saved["waitingFor"].clone()),
            (200, json!("server")),
            "{saved}"
        );
    }
    // Paused while it waits: it does not start, and its choice stays.
    cancelled(lab, &ana, first["importId"].as_str().unwrap()).await;
    // Deleted while it waits.
    let v = import(lab, &ana, &third["importId"]).await;
    let (status, _) = lab
        .json(
            Method::DELETE,
            &format!("/api/import/{}", third["importId"].as_str().unwrap()),
            &ana,
            Some(json!({"revision": v["revision"]})),
        )
        .await;
    assert_eq!(status, 200);
    // Signed out before its turn.
    let (status, _) = lab.json(Method::POST, "/api/logout", &ana, None).await;
    assert!(status < 300, "{status}");
    for job in [9_001, 9_002, 9_003] {
        imports.release(job);
    }
    let ana = lab.login("ana").await;
    let begin = Instant::now();
    let v = loop {
        let v = import(lab, &ana, &second["importId"]).await;
        if v["resumeAvailable"] == true {
            break v;
        }
        assert!(begin.elapsed() < Duration::from_secs(20), "{v}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    };
    assert_eq!(v["error"], "session_expired", "{v}");
    let paused = import(lab, &ana, &first["importId"]).await;
    assert_eq!(
        (paused["resumeAvailable"].clone(), paused["error"].clone()),
        (json!(true), json!(null)),
        "{paused}"
    );
    for v in [&v, &paused] {
        assert_eq!(v["items"][0]["decision"], "confirmed");
    }
    assert!(
        fetched(&f.log).is_empty(),
        "nothing ran without room or session"
    );
    // «Continuar» on both: one runs, the other takes its turn.
    for v in [&v, &paused] {
        let id = v["importId"].as_str().unwrap();
        let resume = json!({"revision": v["revision"], "action": "resume"});
        let (status, v) = decide(lab, &ana, id, resume).await;
        assert_eq!(status, 200, "{v}");
    }
    stopped(lab, &ana, second["importId"].as_str().unwrap()).await;
    for v in [&first, &second] {
        let v = stopped(lab, &ana, v["importId"].as_str().unwrap()).await;
        assert_eq!(v["ready"], 1, "{v}");
    }
}

#[tokio::test]
async fn a_batch_lets_a_waiting_choice_go_first_and_then_goes_on() {
    let f = fixture(json!({
        "Faro Sur Duda": two("Duda", "vidda"),
        "Ola Lenta Marea": {"sleep": 1, "results": [found("vidmarea001", "Marea", "Ola Lenta")]},
        "Ola Lenta Brisa": [found("vidbrisa001", "Brisa", "Ola Lenta")],
    }))
    .await;
    let lab = &f.lab;
    let ana = lab.login("ana").await;
    let v = asking(lab, &ana, "Duda").await;
    let body = json!({"playlists": [
        {"name": "Dos", "tracks": [spotify_track("Marea", "Ola Lenta")]},
        {"name": "Tres", "tracks": [spotify_track("Brisa", "Ola Lenta")]},
    ]});
    let (_, proposal) = lab
        .json(Method::POST, "/api/import-batch/spotify", &ana, Some(body))
        .await;
    let batch = proposal["id"].as_str().unwrap().to_owned();
    batch_post(lab, &ana, &batch, "start", json!({"selected": [0, 1]})).await;
    let id = v["importId"].as_str().unwrap();
    let (status, saved) = decide(lab, &ana, id, chosen(&v, 0)).await;
    assert_eq!((status, saved["status"].clone()), (200, json!("queued")));
    let b = batch_settled(lab, &ana, &batch).await;
    assert_eq!(b["status"], "done", "{b}");
    assert_eq!(stopped(lab, &ana, id).await["ready"], 1);
    assert_eq!(
        fetched(&f.log),
        ["vidmarea001", "vidda000001", "vidbrisa001"]
    );
}

/// The playlist of an import is shared with questions still open: what is answered later goes to
/// the shared one, in its place, and what people changed there stays.
#[tokio::test]
async fn answers_after_sharing_reach_the_shared_playlist() {
    let f = fixture(json!({
        "Faro Sur Lluvia": [found("vidlluvia01", "Lluvia", "Faro Sur")],
        "Ola Lenta Marea": [found("vidmarea001", "Marea", "Ola Lenta"),
                            found("vidmarea002", "Marea", "Ola Lenta")],
        "Faro Sur Brisa": [found("vidbrisa001", "Brisa", "Faro Sur")],
    }))
    .await;
    let lab = &f.lab;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let content = format!(
        "{HEADER}Lluvia,Faro Sur,Costa,1000\nMarea,Ola Lenta,Costa,1000\nBrisa,Faro Sur,Costa,1000\n"
    );
    let id = start(lab, &ana, &content, None).await;
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(v["items"][1]["state"], "review", "{v}");
    let old = v["playlistId"].as_str().unwrap().to_owned();
    assert_eq!(playlist_songs(lab, &old).await.len(), 2);

    let share = format!("/api/playlists/{old}/share");
    let with = Some(json!({"name": "bruno"}));
    let (status, shared) = lab.json(Method::POST, &share, &ana, with).await;
    assert_eq!(status, 200, "{shared}");
    let path = format!("/api/mixed-playlists/{}", shared["id"].as_str().unwrap());
    let settled = async || {
        let begin = Instant::now();
        while !lab.s.library.sharing.idle() {
            assert!(begin.elapsed() < Duration::from_secs(60));
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    settled().await;
    // Bruno takes the last song out.
    let mut his = lab.json(Method::GET, &path, &bruno, None).await.1;
    his["items"].as_array_mut().unwrap().pop();
    let edit = json!({"name": "Viaje", "revision": his["revision"], "items": his["items"]});
    let (status, _) = lab.json(Method::PUT, &path, &bruno, Some(edit)).await;
    assert_eq!(status, 200);

    let choice = json!({"revision": v["revision"], "action": "confirm", "index": 1,
        "source_id": "vidmarea002", "itemRevision": v["items"][1]["choiceRevision"]});
    let (status, answered) = decide(lab, &ana, &id, choice).await;
    assert_eq!(status, 200, "{answered}");
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(
        (&v["status"], &v["error"]),
        (&json!("done"), &Value::Null),
        "{v}"
    );
    settled().await;
    for who in [&ana, &bruno] {
        let seen = lab.json(Method::GET, &path, who, None).await.1;
        let items = seen["items"].as_array().unwrap();
        let titles: Vec<&Value> = items.iter().map(|i| &i["track"]["title"]).collect();
        assert_eq!(titles, ["Lluvia", "Marea"], "{seen}");
        assert!(!seen.to_string().contains("pending"), "{seen}");
    }
    assert!(lab.nd.playlists.lock().await.is_empty(), "no other list");

    // Going on with it again adds nothing twice.
    let again = json!({"revision": v["revision"], "action": "resume"});
    assert_eq!(decide(lab, &ana, &id, again).await.0, 200);
    let v = stopped(lab, &ana, &id).await;
    assert_eq!(v["status"], "done", "{v}");
    let seen = lab.json(Method::GET, &path, &ana, None).await.1;
    assert_eq!(seen["items"].as_array().unwrap().len(), 2, "{seen}");
}
