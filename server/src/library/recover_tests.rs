//! Songs that come back after their files were lost (#101), against the library fixture, which
//! remembers a missing song as Navidrome does, and the helper's fake download.
use super::downloads_tests::{fetched, lab, order, settled, start};
use super::tests::Lab;
use super::*;
use axum::http::Method;
use std::time::{Duration, Instant};

async fn save(lab: &Lab, token: &str, songs: &[(&str, &str)]) {
    for (video, title) in songs {
        let job = start(lab, token, order(video, title)).await;
        let done = settled(lab, token, &job).await;
        assert_eq!(done["status"], "done", "{done}");
    }
}

/// Everything in the music folder, as a server restored without its music finds it.
async fn lose(lab: &Lab) {
    for name in ["u-ana", "u-bruno", files::STORE] {
        let _ = std::fs::remove_dir_all(lab.music().join(name));
        if name != files::STORE {
            std::fs::create_dir(lab.music().join(name)).unwrap();
        }
    }
    lab.nd.scan().await;
}

async fn get(lab: &Lab, token: &str, path: &str) -> Value {
    let (status, v) = lab.json(Method::GET, path, token, None).await;
    assert_eq!(status, 200, "{v}");
    v
}

async fn until(lab: &Lab, token: &str, what: impl Fn(&Value) -> bool) -> Value {
    let begin = Instant::now();
    loop {
        let v = get(lab, token, "/api/recover").await;
        if what(&v) {
            return v;
        }
        assert!(begin.elapsed() < Duration::from_secs(40), "still {v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn recover(lab: &Lab, token: &str, leave: &[&str]) -> Value {
    let body = json!({"leave": leave, "empty": true});
    let (status, v) = lab
        .json(Method::POST, "/api/recover", token, Some(body))
        .await;
    assert_eq!(status, 200, "{v}");
    until(lab, token, |v| v["state"] != "running").await
}

/// Id and path of each of a person's songs.
async fn there(lab: &Lab, library: i64) -> Vec<(String, String)> {
    let songs = lab.nd.songs.lock().await;
    let mut all: Vec<(String, String)> = songs
        .iter()
        .filter(|s| s["_lib"] == json!(library))
        .map(|s| {
            let text = |k: &str| s[k].as_str().unwrap().to_owned();
            (text("id"), text("_path"))
        })
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn lost_songs_come_back_as_the_same_ones() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("fetched.log");
    let lab = lab(&log).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let mine = [
        ("dlRemoto001", "Remoto"),
        ("dlBrisa0001", "Brisa"),
        ("dlMarea0001", "Marea"),
    ];
    save(&lab, &ana, &mine).await;
    save(&lab, &bruno, &mine[..1]).await;
    let (before, his) = (there(&lab, 1).await, there(&lab, 2).await);
    assert_eq!((before.len(), his.len()), (3, 1));
    let v = get(&lab, &ana, "/api/recover").await;
    assert_eq!(
        (&v["state"], &v["missing"], &v["total"], &v["allowed"]),
        (&json!("idle"), &json!(0), &json!(3), &json!(true))
    );

    lose(&lab).await;
    std::fs::remove_file(&log).unwrap();
    assert_eq!(get(&lab, &ana, "/api/recover").await["missing"], 3);
    let v = get(&lab, &ana, "/api/recover/songs").await;
    assert_eq!((&v["empty"], &v["without"]), (&json!(true), &json!([])));
    let list = v["songs"].as_array().unwrap();
    let titles: Vec<&str> = list.iter().map(|s| s["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Brisa", "Marea", "Remoto"]);
    assert_eq!(list[0]["id"], "dlBrisa0001");
    assert_eq!(list[0]["album"], "Álbum del proveedor");
    assert_eq!(list[0]["earlier"], json!(false));

    // An empty folder may be a disk that is not there: nothing starts without saying so.
    let (status, v) = lab
        .json(Method::POST, "/api/recover", &ana, Some(json!({})))
        .await;
    assert_eq!(
        (status, &v["detail"]),
        (409, &json!("the music folder is empty"))
    );
    assert!(fetched(&log).is_empty());

    let v = recover(&lab, &ana, &["dlMarea0001"]).await;
    assert_eq!(
        (&v["state"], &v["done"]),
        (&json!("idle"), &json!(2)),
        "{v}"
    );
    assert_eq!((&v["missing"], &v["stopped"]), (&json!(0), &Value::Null));
    let kept: Vec<_> = before
        .iter()
        .filter(|(_, path)| !path.contains("Marea"))
        .cloned()
        .collect();
    assert_eq!(there(&lab, 1).await, kept, "same ids, same places");
    {
        use lofty::prelude::*;
        let tagged = lofty::read_from_path(lab.music().join("u-ana").join(&kept[0].1)).unwrap();
        let tag = tagged.primary_tag().unwrap();
        assert_eq!(tag.album().as_deref(), Some("Álbum del proveedor"));
        assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("Ola Lenta"));
        assert_eq!(tag.track(), Some(3), "as Navidrome had it");
        assert_eq!(tag.pictures().len(), 1);
    }

    // What she did not want is not offered as missing again, but she may change her mind.
    let v = get(&lab, &ana, "/api/recover/songs").await;
    assert_eq!(v["songs"].as_array().unwrap().len(), 1);
    assert_eq!(v["songs"][0]["left"], json!(true));

    // The other person had one of them: it came back to both at once, and is not asked for twice.
    assert_eq!(there(&lab, 2).await, his);
    assert_eq!(get(&lab, &bruno, "/api/recover").await["missing"], 0);
    let mut asked = fetched(&log);
    asked.sort();
    assert_eq!(asked, ["dlBrisa0001", "dlRemoto001"]);

    let v = recover(&lab, &ana, &[]).await;
    assert_eq!(v["done"], 1, "{v}");
    assert_eq!(there(&lab, 1).await, before);
    assert_eq!(
        get(&lab, &ana, "/api/recover/songs").await["songs"],
        json!([])
    );
}

#[tokio::test]
async fn what_cannot_be_had_is_listed_and_the_person_chooses() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("fetched.log");
    let lab = lab(&log).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    save(
        &lab,
        &ana,
        &[("dlRemoto001", "Remoto"), ("dlBrisa0001", "Brisa")],
    )
    .await;
    let before = there(&lab, 1).await;
    // Their videos are no longer what they were.
    lab.s
        .store
        .facts
        .write(|c| {
            c.execute_batch(
                "UPDATE publication_intents SET source='youtube:goneRemoto1' WHERE source='youtube:dlRemoto001';
                 UPDATE publication_intents SET source='youtube:bigBrisa001' WHERE source='youtube:dlBrisa0001';",
            )?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    lose(&lab).await;
    let v = recover(&lab, &ana, &[]).await;
    assert_eq!(
        (&v["state"], &v["done"], &v["waiting"]),
        (&json!("idle"), &json!(0), &json!(0))
    );
    let failed = v["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 2, "{v}");
    assert_eq!(
        (&failed[0]["id"], &failed[0]["gone"]),
        (&json!("bigBrisa001"), &json!(false))
    );
    assert_eq!(
        (&failed[1]["id"], &failed[1]["gone"]),
        (&json!("goneRemoto1"), &json!(true))
    );
    assert_eq!(failed[1]["title"], "Remoto");

    // Nobody else decides for her.
    let other = json!({"with": "dlEnVivo001"});
    let path = "/api/recover/goneRemoto1";
    let (status, _) = lab
        .json(Method::POST, path, &bruno, Some(other.clone()))
        .await;
    assert_eq!(status, 404);
    let (status, _) = lab.json(Method::DELETE, path, &bruno, None).await;
    assert_eq!(status, 404);

    // Another video for the one that is gone: the same song in her playlists.
    let (status, v) = lab.json(Method::POST, path, &ana, Some(other)).await;
    assert_eq!(status, 200, "{v}");
    let v = until(&lab, &ana, |v| v["state"] == "idle").await;
    assert_eq!(
        (&v["done"], v["failed"].as_array().unwrap().len()),
        (&json!(1), 1),
        "{v}"
    );
    let back: Vec<_> = before
        .iter()
        .filter(|(_, p)| p.contains("Remoto"))
        .cloned()
        .collect();
    assert_eq!(there(&lab, 1).await, back);

    let (status, v) = lab
        .json(Method::DELETE, "/api/recover/bigBrisa001", &ana, None)
        .await;
    assert_eq!((status, &v["failed"]), (200, &json!([])));
    // The place belongs to the new video from now on: nothing is missing.
    assert_eq!(get(&lab, &ana, "/api/recover").await["missing"], 0);
}

#[tokio::test]
async fn it_waits_when_youtube_asks_for_it_and_goes_on_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("fetched.log");
    let lab = lab(&log).await;
    let ana = lab.login("ana").await;
    save(
        &lab,
        &ana,
        &[("dlAlba00001", "Alba"), ("dlRemoto001", "Remoto")],
    )
    .await;
    let before = there(&lab, 1).await;
    lab.s
        .store
        .facts
        .write(|c| {
            c.execute(
                "UPDATE publication_intents SET source='youtube:blockAlba01' WHERE source='youtube:dlAlba00001'",
                [],
            )?;
            Ok(())
        })
        .unwrap()
        .await
        .unwrap();
    lose(&lab).await;
    std::fs::remove_file(&log).unwrap();
    let body = json!({"empty": true});
    let (status, _) = lab
        .json(Method::POST, "/api/recover", &ana, Some(body.clone()))
        .await;
    assert_eq!(status, 200);
    let v = until(&lab, &ana, |v| !v["wait"].is_null()).await;
    assert_eq!(
        (&v["state"], &v["wait"]["reason"]),
        (&json!("running"), &json!("limited"))
    );
    assert!(v["wait"]["until"].as_i64().unwrap() * 1000 >= now_ms() - 1000);
    let (status, _) = lab
        .json(Method::POST, "/api/recover", &ana, Some(body))
        .await;
    assert_eq!(status, 409, "one at a time");
    assert_eq!(
        fetched(&log),
        ["blockAlba01"],
        "nothing else is asked for meanwhile"
    );

    let (status, v) = lab
        .json(
            Method::PUT,
            "/api/recover",
            &ana,
            Some(json!({"on": false})),
        )
        .await;
    assert_eq!((status, &v["state"]), (200, &json!("paused")), "{v}");
    assert_eq!((&v["waiting"], &v["stopped"]), (&json!(2), &Value::Null));
    // A restart leaves it like this too: the rows wait, and the person goes on.
    lab.s.streams.forget_pause();
    let (status, v) = lab
        .json(Method::PUT, "/api/recover", &ana, Some(json!({"on": true})))
        .await;
    assert_eq!((status, &v["state"]), (200, &json!("running")), "{v}");
    let v = until(&lab, &ana, |v| v["state"] != "running").await;
    assert_eq!(
        (&v["state"], &v["done"]),
        (&json!("idle"), &json!(2)),
        "{v}"
    );
    assert_eq!(there(&lab, 1).await, before);
}

#[tokio::test]
async fn what_was_removed_on_purpose_is_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("fetched.log");
    let lab = lab(&log).await;
    let ana = lab.login("ana").await;
    let songs = [
        ("dlRemoto001", "Remoto"),
        ("dlBrisa0001", "Brisa"),
        ("dlMarea0001", "Marea"),
        ("dlOrilla001", "Orilla"),
    ];
    save(&lab, &ana, &songs).await;
    let all = there(&lab, 1).await;
    let id = |title: &str| {
        let found = all.iter().find(|(_, p)| p.contains(title)).unwrap();
        found.clone()
    };
    let (status, v) = lab
        .json(
            Method::DELETE,
            &format!("/api/track/{}", id("Marea").0),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(get(&lab, &ana, "/api/recover").await["missing"], 0);

    // Removed with a version that did not write it down: missed long before the rest.
    std::fs::remove_file(lab.music().join("u-ana").join(id("Orilla").1)).unwrap();
    lab.nd.scan().await;
    for s in lab.nd.missing.lock().await.iter_mut() {
        s["_missed"] = json!("2026-10-02T09:00:00.5Z");
    }
    // And a file that was hers, from nowhere Requiem knows.
    let own = lab.music().join("u-ana/Mía");
    std::fs::create_dir(&own).unwrap();
    std::fs::copy(
        lab.music().join("u-ana").join(id("Brisa").1),
        own.join("Mía - Maqueta.m4a"),
    )
    .unwrap();
    lab.nd.scan().await;
    lose(&lab).await;
    let v = get(&lab, &ana, "/api/recover/songs").await;
    let list: Vec<(&str, bool)> = v["songs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["title"].as_str().unwrap(),
                s["earlier"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        list,
        [("Brisa", false), ("Orilla", true), ("Remoto", false)]
    );
    assert_eq!(v["without"].as_array().unwrap().len(), 1, "{v}");
}
