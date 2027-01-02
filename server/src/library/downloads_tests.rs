//! Single downloads (#85) against the library fixture and the helper's fake download, which makes
//! a real AAC file and thumbnail with ffmpeg instead of fetching from YouTube.
use super::tests::Lab;
use super::*;
use axum::http::Method;
use std::time::{Duration, Instant};

pub(super) async fn lab(log: &std::path::Path) -> Lab {
    let log = log.to_owned();
    Lab::new_with(None, move |cfg| {
        cfg.sources.youtube = vec!["stream".into(), "persist".into()];
        cfg.helper
            .env
            .push(("REQUIEM_HELPER_FAKE_DOWNLOAD".into(), "1".into()));
        cfg.helper.env.push((
            "REQUIEM_HELPER_FAKE_DOWNLOAD_LOG".into(),
            log.to_string_lossy().into_owned(),
        ));
    })
    .await
}

pub(super) fn order(video: &str, title: &str) -> Value {
    json!({"videoId": video, "artist": "Ola Lenta", "title": title})
}

pub(super) async fn start(lab: &Lab, token: &str, body: Value) -> String {
    let (status, v) = lab
        .json(Method::POST, "/api/download", token, Some(body))
        .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["status"], "pending");
    v["jobId"].as_str().unwrap().to_owned()
}

/// The job's status once it is no longer pending or running.
pub(super) async fn settled(lab: &Lab, token: &str, job: &str) -> Value {
    let begin = Instant::now();
    loop {
        let (status, v) = lab
            .json(Method::GET, &format!("/api/status/{job}"), token, None)
            .await;
        assert_eq!(status, 200, "{v}");
        if ["done", "error", "cancelled"].contains(&v["status"].as_str().unwrap()) {
            return v;
        }
        assert!(begin.elapsed() < Duration::from_secs(40), "still {v}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn running(lab: &Lab, token: &str, job: &str) {
    let begin = Instant::now();
    loop {
        let (_, v) = lab
            .json(Method::GET, &format!("/api/status/{job}"), token, None)
            .await;
        if v["status"] == "downloading" {
            return;
        }
        assert!(begin.elapsed() < Duration::from_secs(20), "never ran: {v}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(super) fn fetched(log: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn a_download_is_tagged_kept_once_and_private_to_its_owner() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("fetched.log");
    let lab = lab(&log).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);

    let job = start(&lab, &ana, order("dlRemoto001", "Remoto")).await;
    let done = settled(&lab, &ana, &job).await;
    assert_eq!(done["status"], "done", "{done}");
    assert_eq!(done["error"], Value::Null);
    let shown = done["file"].as_str().unwrap();
    assert!(shown.starts_with("Ola Lenta/"), "{shown}");
    let file = lab.music().join("u-ana").join(shown);
    assert!(file.is_file(), "{file:?}");
    assert!(
        file.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("Ola Lenta - Remoto [")
    );

    // Tagged as 0.X did: the album the provider stated, the first performer as album artist, the
    // performers one by one, and the cover.
    {
        use lofty::prelude::*;
        let tagged = lofty::read_from_path(&file).unwrap();
        let tag = tagged.primary_tag().unwrap();
        assert_eq!(tag.title().as_deref(), Some("Remoto"));
        assert_eq!(tag.artist().as_deref(), Some("Ola Lenta"));
        assert_eq!(tag.album().as_deref(), Some("Álbum del proveedor"));
        assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("Ola Lenta"));
        let artists: Vec<&str> = tag.get_strings(ItemKey::TrackArtists).collect();
        assert_eq!(artists, ["Ola Lenta", "Faro Sur"]);
        assert_eq!(tag.pictures().len(), 1);
    }

    let (status, v) = lab.json(Method::GET, "/api/downloads", &ana, None).await;
    assert_eq!(status, 200);
    let entry = &v["downloads"][0];
    assert_eq!(v["downloads"].as_array().unwrap().len(), 1);
    assert_eq!(entry["id"], json!(job));
    assert_eq!(entry["video_id"], "dlRemoto001");
    assert_eq!(
        (&entry["artist"], &entry["title"], &entry["album"]),
        (&json!("Ola Lenta"), &json!("Remoto"), &json!(""))
    );
    assert_eq!(entry["source"], "youtube_music");
    assert_eq!(entry["status"], "done");
    assert_eq!(entry["username"], "nd:u-ana");
    assert_eq!(entry["file_path"], done["file"]);
    assert!(entry["file_size_bytes"].as_i64().unwrap() > 0);
    assert!(entry["completed_at"].as_i64().unwrap() >= entry["started_at"].as_i64().unwrap());

    // Nobody else sees, cancels, removes or retries it; an administrator would not either.
    for (method, path, detail) in [
        (Method::GET, format!("/api/status/{job}"), "job not found"),
        (
            Method::POST,
            format!("/api/jobs/{job}/cancel"),
            "job not found or already finished",
        ),
        (
            Method::DELETE,
            format!("/api/downloads/{job}"),
            "download not found",
        ),
        (
            Method::POST,
            format!("/api/downloads/{job}/retry"),
            "download not found",
        ),
    ] {
        let (status, v) = lab.json(method, &path, &bruno, None).await;
        assert_eq!((status, &v["detail"]), (404, &json!(detail)), "{path}");
    }
    let (_, v) = lab.json(Method::GET, "/api/downloads", &bruno, None).await;
    assert_eq!(v["downloads"], json!([]));

    // Navidrome has it now: asking again is refused, as in 0.X.
    let (status, v) = lab
        .json(
            Method::POST,
            "/api/download",
            &ana,
            Some(order("dlRemoto001", "Remoto")),
        )
        .await;
    assert_eq!((status, &v["detail"]), (409, &json!("already in library")));

    // Another library saving the same video links the stored copy: fetched once (#18).
    let other = start(&lab, &bruno, order("dlRemoto001", "Remoto")).await;
    assert_eq!(settled(&lab, &bruno, &other).await["status"], "done");
    assert_eq!(fetched(&log), ["dlRemoto001"]);
    let stored: Vec<_> = std::fs::read_dir(lab.music().join(".store"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(stored.len(), 1);
    use std::os::unix::fs::MetadataExt;
    assert_eq!(stored[0].metadata().unwrap().nlink(), 3);

    // The record goes; the song stays.
    let (status, _) = lab
        .json(Method::DELETE, &format!("/api/downloads/{job}"), &ana, None)
        .await;
    assert_eq!(status, 200);
    let (_, v) = lab.json(Method::GET, "/api/downloads", &ana, None).await;
    assert_eq!(v["downloads"], json!([]));
    assert!(file.exists());
}

#[tokio::test]
async fn failures_retries_cancellations_and_limits() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab(&dir.path().join("fetched.log")).await;
    let ana = lab.login("ana").await;

    // The helper's reason reaches the person.
    let gone = start(&lab, &ana, order("goneVideo01", "Perdida")).await;
    let failed = settled(&lab, &ana, &gone).await;
    assert_eq!(
        (&failed["status"], &failed["error"], &failed["file"]),
        (&json!("error"), &json!("video unavailable"), &Value::Null)
    );
    let big = start(&lab, &ana, order("bigVideo001", "Enorme")).await;
    assert_eq!(
        settled(&lab, &ana, &big).await["error"],
        "download size or time limit reached"
    );

    // A retry replaces the record with a fresh job.
    let (status, v) = lab
        .json(
            Method::POST,
            &format!("/api/downloads/{gone}/retry"),
            &ana,
            None,
        )
        .await;
    assert_eq!((status, &v["status"]), (200, &json!("pending")), "{v}");
    let again = v["jobId"].as_str().unwrap().to_owned();
    assert_ne!(again, gone);
    assert_eq!(
        settled(&lab, &ana, &again).await["error"],
        "video unavailable"
    );
    let (_, v) = lab.json(Method::GET, "/api/downloads", &ana, None).await;
    let ids: Vec<&str> = v["downloads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&again.as_str()) && !ids.contains(&gone.as_str()));

    // One download per video at a time; cancelling stops it and publishes nothing.
    let slow = start(&lab, &ana, order("slowVideo01", "Lenta")).await;
    running(&lab, &ana, &slow).await;
    let (status, v) = lab
        .json(
            Method::POST,
            "/api/download",
            &ana,
            Some(order("slowVideo01", "Lenta")),
        )
        .await;
    assert_eq!(
        (status, &v["detail"]),
        (409, &json!("download already in progress for this video"))
    );
    let (status, v) = lab
        .json(
            Method::POST,
            &format!("/api/jobs/{slow}/cancel"),
            &ana,
            None,
        )
        .await;
    assert_eq!((status, &v), (200, &json!({"ok": true})));
    let cancelled = settled(&lab, &ana, &slow).await;
    assert_eq!(
        (&cancelled["status"], &cancelled["error"]),
        (&json!("cancelled"), &json!("Cancelled by user"))
    );
    let (status, _) = lab
        .json(
            Method::POST,
            &format!("/api/jobs/{slow}/cancel"),
            &ana,
            None,
        )
        .await;
    assert_eq!(status, 404);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!lab.music().join("u-ana/Ola Lenta").exists());

    // Five in flight per account; the sixth waits for none of them.
    let mut queued = Vec::new();
    for n in 0..5 {
        queued.push(start(&lab, &ana, order(&format!("slowQueue0{n}"), "Cola")).await);
    }
    let (status, v) = lab
        .json(
            Method::POST,
            "/api/download",
            &ana,
            Some(order("slowQueue05", "Cola")),
        )
        .await;
    assert_eq!(
        (status, &v["detail"]),
        (429, &json!("download queue is full"))
    );
    for job in &queued {
        lab.json(Method::POST, &format!("/api/jobs/{job}/cancel"), &ana, None)
            .await;
    }
    for job in &queued {
        assert_eq!(settled(&lab, &ana, job).await["status"], "cancelled");
    }
}

/// Which video a song came from stays, as its file is tagged, and who YouTube Music credits on it
/// with their channels (#51). A song whose credits did not come is saved just the same.
#[tokio::test]
async fn a_download_keeps_its_video_and_the_channel_of_each_performer() {
    let dir = tempfile::tempdir().unwrap();
    let catalogue = dir.path().join("catalogue");
    let channel = "UCfaro0000000000000000aa";
    let credits = json!({"credits:dlCanal0001": [{"name": "Ola Lenta", "channelId": channel},
                                                {"name": "Mar", "channelId": null}]});
    std::fs::write(&catalogue, credits.to_string()).unwrap();
    let lab = Lab::new_with(None, |cfg| {
        cfg.sources.youtube = vec!["stream".into(), "persist".into()];
        for (name, value) in [
            ("REQUIEM_HELPER_FAKE_DOWNLOAD", "1".to_owned()),
            (
                "REQUIEM_HELPER_FAKE_SEARCH",
                catalogue.to_string_lossy().into_owned(),
            ),
        ] {
            cfg.helper.env.push((name.into(), value));
        }
    })
    .await;
    let ana = lab.login("ana").await;
    for (video, title) in [("dlCanal0001", "Costa"), ("dlCanal0002", "Otra")] {
        let job = start(&lab, &ana, order(video, title)).await;
        assert_eq!(settled(&lab, &ana, &job).await["status"], "done");
    }
    let read = lab.s.store.facts.read(|c| {
        let mut q = c.prepare(
            "SELECT s.video_id,s.title,s.artist,a.name,a.channel_id FROM song_videos s
             LEFT JOIN video_artists a ON a.video_id=s.video_id ORDER BY s.video_id,a.position",
        )?;
        let rows = q.query_map([], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?
            ]))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    assert_eq!(
        read.unwrap().await.unwrap(),
        [
            json!(["dlCanal0001", "Costa", "Ola Lenta", "Ola Lenta", channel]),
            json!(["dlCanal0001", "Costa", "Ola Lenta", "Mar", null]),
            json!(["dlCanal0002", "Otra", "Ola Lenta", null, null]),
        ]
    );
}

#[tokio::test]
async fn requests_are_validated_and_need_the_persist_permission() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab(&dir.path().join("fetched.log")).await;
    let ana = lab.login("ana").await;
    for body in [
        order("short", "Corta"),
        order("dlRemoto001", ""),
        json!({"videoId": "dlRemoto001", "artist": "Ola Lenta", "title": "T", "source": "vimeo"}),
        json!({"videoId": "dlRemoto001", "artist": "x".repeat(257), "title": "T"}),
    ] {
        let (status, _) = lab
            .json(Method::POST, "/api/download", &ana, Some(body.clone()))
            .await;
        assert_eq!(status, 422, "{body}");
    }
    for path in ["/api/status/dl-half", "/api/status/not-a-uuid-at-all"] {
        assert_eq!(lab.json(Method::GET, path, &ana, None).await.0, 404);
    }

    let plain = Lab::new_with(None, |cfg| {
        cfg.sources.youtube = vec!["stream".into()];
    })
    .await;
    let ana = plain.login("ana").await;
    let (status, v) = plain
        .json(
            Method::POST,
            "/api/download",
            &ana,
            Some(order("dlRemoto001", "Remoto")),
        )
        .await;
    assert_eq!(
        (status, &v["detail"]),
        (403, &json!("source has no configured persist permission"))
    );
}

#[tokio::test]
async fn a_single_is_filed_under_the_only_album_that_carries_it() {
    use lofty::prelude::*;
    let dir = tempfile::tempdir().unwrap();
    let lab = lab(&dir.path().join("log")).await;
    let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    *lab.s.providers.fake.lock().unwrap() = Some(Arc::new(move |r| {
        log.lock().unwrap().push(r.url.clone());
        let song = |id: u64, album: &str, count: u32| {
            json!({"wrapperType": "track", "kind": "song", "trackName": "Marea",
                   "artistName": "Ola Lenta", "collectionId": id, "collectionName": album,
                   "collectionArtistName": "Ola Lenta & Faro Sur", "trackCount": count,
                   "trackNumber": 7, "discNumber": 1, "trackTimeMillis": 1500,
                   "releaseDate": "2022-03-24T07:00:00Z"})
        };
        let results = json!([song(1, "Marea - Single", 1), song(2, "Costa Norte", 12)]);
        Ok(requiem_providers::HttpResponse {
            status: 200,
            headers: Default::default(),
            body: json!({"resultCount": 2, "results": results})
                .to_string()
                .into_bytes(),
        })
    }));
    let ana = lab.login("ana").await;
    let download = async |video: &str, title: &str, album: Value| {
        let mut body = order(video, title);
        body["source"] = json!("youtube_music");
        if !album.is_null() {
            body["album"] = album;
        }
        let job = start(&lab, &ana, body).await;
        let v = settled(&lab, &ana, &job).await;
        assert_eq!(v["status"], "done", "{v}");
        let file = lab.music().join("u-ana").join(v["file"].as_str().unwrap());
        let tagged = lofty::read_from_path(&file).unwrap();
        let tag = tagged.primary_tag().unwrap();
        let artist = tag.get_string(lofty::tag::ItemKey::AlbumArtist);
        let artist = artist.map(str::to_owned);
        (
            tag.album().unwrap().into_owned(),
            artist,
            tag.track(),
            tag.disk(),
        )
    };
    let tags = download("singlevid01", "Marea", Value::Null).await;
    // iTunes says «Ola Lenta & Faro Sur»: written as YouTube Music, the album is not two (#97).
    let artist = Some("Ola Lenta, Faro Sur".to_owned());
    assert_eq!(tags, ("Costa Norte".to_owned(), artist, Some(7), Some(1)));
    assert_eq!(asked.lock().unwrap().len(), 1);
    // An album its source states is never looked up.
    let tags = download("singlevid02", "Brisa", json!("Otro disco")).await;
    assert_eq!(tags.0, "Otro disco");
    assert_eq!(asked.lock().unwrap().len(), 1);
}
