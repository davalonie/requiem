//! Search routes over a helper with fake YouTube Music answers (`fake_ops.music`). The helper's
//! own answers are compared with 0.X in server/helper/test_helper_parity.py.
use crate::library::tests::Lab;
use axum::http::Method;
use serde_json::{Value, json};

async fn search(lab: &Lab, token: &str, body: Value) -> (u16, Value) {
    lab.json(Method::POST, "/api/search", token, Some(body))
        .await
}

fn calls(found: &Value) -> Vec<i64> {
    found
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["call"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn search_answers_as_0x_and_keeps_repeated_queries() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;

    let (status, first) = search(&lab, &ana, json!({"query": "  ola  ", "limit": 2})).await;
    assert_eq!(status, 200, "{first}");
    assert_eq!(first["songs"][0]["videoId"], "vid00000000");
    assert_eq!(
        first["songs"][0]["title"], "youtube_music:ola 0",
        "query trimmed"
    );
    assert_eq!(first["songs"].as_array().unwrap().len(), 2);
    assert_eq!(
        first["artists"].as_array().unwrap().len(),
        3,
        "0.X asks for 3 artists"
    );

    // Within two minutes the same session gets the kept answer: no new provider call.
    let (_, again) = search(&lab, &ana, json!({"query": "ola", "limit": 2})).await;
    assert_eq!(again, first);
    // Another limit, scope or source is another search.
    let (_, songs) = search(
        &lab,
        &ana,
        json!({"query": "ola", "limit": 3, "scope": "songs"}),
    )
    .await;
    assert_eq!(songs["artists"], json!([]));
    assert!(calls(&songs["songs"]).iter().all(|&n| n == 3));
    let (_, youtube) = search(
        &lab,
        &ana,
        json!({"query": "ola", "limit": 2, "source": "youtube"}),
    )
    .await;
    assert_eq!(youtube["songs"][0]["title"], "youtube:ola 0");
    assert_eq!(
        youtube["artists"],
        json!([]),
        "artists only on YouTube Music"
    );

    // Another person never reads ana's kept answers.
    let bruno = lab.login("bruno").await;
    let (_, theirs) = search(&lab, &bruno, json!({"query": "ola", "limit": 2})).await;
    assert!(calls(&theirs["songs"]).iter().all(|&n| n > 4));

    // Empty answers are not kept.
    let (_, none) = search(&lab, &ana, json!({"query": "nada", "scope": "songs"})).await;
    assert_eq!(none["songs"], json!([]));
}

#[tokio::test]
async fn identical_searches_in_flight_share_one_provider_call() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let body = json!({"query": "juntos", "limit": 1, "scope": "songs"});
    let (a, b) = tokio::join!(
        search(&lab, &ana, body.clone()),
        search(&lab, &ana, body.clone())
    );
    assert_eq!(a, b);
    assert_eq!(calls(&a.1["songs"]), [1]);
}

#[tokio::test]
async fn sessions_validation_and_failures() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    for (method, path, body) in [
        (Method::POST, "/api/search", Some(json!({"query": "ola"}))),
        (
            Method::POST,
            "/api/search/artists",
            Some(json!({"query": "ola"})),
        ),
        (Method::GET, "/api/artist/UC1", None),
        (Method::GET, "/api/artist/UC1/songs", None),
        (Method::GET, "/api/album/MPRE1", None),
    ] {
        let (status, _) = lab.json(method, path, "wrong", body).await;
        assert_eq!(status, 401, "{path}");
    }
    for body in [
        json!({"query": ""}),
        json!({"query": "x".repeat(501)}),
        json!({"query": "ola", "limit": 0}),
        json!({"query": "ola", "limit": 51}),
        json!({"query": "ola", "scope": "albums"}),
        json!({"query": "ola", "source": "spotify"}),
        json!({"limit": 3}),
    ] {
        let (status, answer) = search(&lab, &ana, body.clone()).await;
        assert_eq!(status, 422, "{body} {answer}");
    }
    let (status, _) = lab
        .json(
            Method::POST,
            "/api/search/artists",
            &ana,
            Some(json!({"query": "ola", "limit": 0})),
        )
        .await;
    assert_eq!(status, 422);
    let (status, _) = lab.json(Method::GET, "/api/album/a%2Fb", &ana, None).await;
    assert_eq!(status, 404, "only plain ids reach the provider");

    // A provider failure says what kind it was, and is retryable when the provider said so.
    let (status, answer) = search(&lab, &ana, json!({"query": "falla", "scope": "songs"})).await;
    assert_eq!(status, 503);
    assert_eq!(answer["code"], "networkUnavailable", "{answer}");
}

#[tokio::test]
async fn artist_and_album_pages() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let (status, artist) = lab
        .json(Method::GET, "/api/artist/UC-x_1", &ana, None)
        .await;
    assert_eq!((status, &artist["channelId"]), (200, &json!("UC-x_1")));
    let (_, songs) = lab
        .json(Method::GET, "/api/artist/UC-x_1/songs", &ana, None)
        .await;
    assert_eq!(songs[0]["channel"], "UC-x_1");
    let (_, album) = lab.json(Method::GET, "/api/album/MPRE1", &ana, None).await;
    assert_eq!(album["browseId"], "MPRE1");
    let (status, artists) = lab
        .json(
            Method::POST,
            "/api/search/artists",
            &ana,
            Some(json!({"query": "Mar", "limit": 2})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(artists.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn local_mode_never_reaches_the_provider() {
    let lab = Lab::new_with(None, |cfg| cfg.sources.youtube.clear()).await;
    let ana = lab.login("ana").await;
    let (status, found) = search(&lab, &ana, json!({"query": "ola"})).await;
    assert_eq!((status, found), (200, json!({"songs": [], "artists": []})));
    let (status, found) = lab
        .json(
            Method::POST,
            "/api/search/artists",
            &ana,
            Some(json!({"query": "ola"})),
        )
        .await;
    assert_eq!((status, found), (200, json!([])));
    let (status, answer) = lab.json(Method::GET, "/api/album/MPRE1", &ana, None).await;
    assert_eq!(
        (status, &answer["code"]),
        (403, &json!("sourceUnavailable"))
    );
    // Validation still comes first, as with YouTube on.
    let (status, _) = search(&lab, &ana, json!({"query": ""})).await;
    assert_eq!(status, 422);
    assert_eq!(
        lab.s.helper.status().await.starts,
        0,
        "Python never started"
    );
}
