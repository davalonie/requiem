//! External audio over a local media server standing in for the provider's (#83).
use crate::library::tests::Lab;
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Media {
    pub(super) files: Mutex<HashMap<String, Vec<u8>>>,
    /// Every request: path with its query, and the range asked.
    log: Mutex<Vec<(String, String)>>,
    /// Refused with 403 (a stale location).
    refused: Mutex<HashSet<String>>,
    /// Of each file, the first resolutions refused past their first bytes, and the ones that send a
    /// range to another server.
    short: Mutex<HashMap<String, usize>>,
    /// The sessions whose locations are refused past their first bytes, all of them.
    bad_sessions: Mutex<HashSet<String>>,
    sent_on: Mutex<HashMap<String, usize>>,
    /// Ranges starting here fail once with 500 (a dropped connection).
    fail_once: Mutex<HashSet<u64>>,
    /// Ranges starting here wait until let go (a slow provider).
    pub(super) held: Mutex<HashSet<u64>>,
    pub(super) hits: AtomicUsize,
    /// Songs answered with this status, whatever is asked.
    failing: Mutex<HashMap<String, u16>>,
}

pub(super) fn file(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed))
        .collect()
}

async fn serve(
    State(m): State<Arc<Media>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    m.hits.fetch_add(1, Ordering::SeqCst);
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let query = uri.query().unwrap_or("").to_owned();
    m.log
        .lock()
        .unwrap()
        .push((format!("{}?{query}", uri.path()), range.clone()));
    if id.starts_with('r') && !query.contains("moved=1") {
        // The provider sends a fresh location to another of its servers.
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let location = format!("http://{host}/{id}?moved=1&{query}");
        return (StatusCode::FOUND, [(header::LOCATION, location)]).into_response();
    }
    if m.refused.lock().unwrap().contains(&id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(code) = m.failing.lock().unwrap().get(&id) {
        return StatusCode::from_u16(*code).unwrap().into_response();
    }
    let Some(data) = m.files.lock().unwrap().get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let total = data.len();
    let Some((a, b)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else {
        return ([(header::CONTENT_TYPE, "audio/mp4")], data).into_response();
    };
    let first: usize = a.parse().unwrap();
    if m.fail_once.lock().unwrap().remove(&(first as u64)) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    // What YouTube does to some locations: one byte is answered, a real range is not.
    let real = range != "bytes=0-0" && !query.contains("moved=2");
    let first_ones = |of: &Mutex<HashMap<String, usize>>| {
        real && of.lock().unwrap().get(&id).is_some_and(|n| {
            let mut asked: Vec<String> =
                m.log.lock().unwrap().iter().map(|l| l.0.clone()).collect();
            asked.retain(|l| l.starts_with(&format!("/{id}?")));
            asked.dedup();
            asked.len() <= *n
        })
    };
    let session = query.split('&').find_map(|q| q.strip_prefix("session="));
    let bad = session.is_some_and(|n| m.bad_sessions.lock().unwrap().contains(n));
    if first_ones(&m.short) || real && bad {
        return StatusCode::FORBIDDEN.into_response();
    }
    if first_ones(&m.sent_on) {
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
        let location = format!("http://{}/{id}?moved=2&{query}", host.unwrap_or(""));
        return (StatusCode::FOUND, [(header::LOCATION, location)]).into_response();
    }
    while m.held.lock().unwrap().contains(&(first as u64)) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    if id.starts_with('n') {
        // A source that ignores ranges.
        return ([(header::CONTENT_TYPE, "audio/mp4")], data).into_response();
    }
    let last = b.parse().map_or(total - 1, |l: usize| l.min(total - 1));
    (
        StatusCode::PARTIAL_CONTENT,
        [
            (header::CONTENT_TYPE, "audio/mp4".to_owned()),
            (
                header::CONTENT_RANGE,
                format!("bytes {first}-{last}/{total}"),
            ),
        ],
        data[first..=last].to_vec(),
    )
        .into_response()
}

pub(super) async fn media() -> (Arc<Media>, String) {
    let m = Arc::new(Media::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/{id}", axum::routing::get(serve))
        .with_state(m.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (m, origin)
}

pub(super) async fn lab_with(origin: &str, sources: Option<Value>) -> Lab {
    lab_set(origin, sources, |_| ()).await
}

/// As `lab_with`, with other settings.
pub(super) async fn lab_set(
    origin: &str,
    sources: Option<Value>,
    adjust: impl FnOnce(&mut crate::Config),
) -> Lab {
    let origin = origin.to_owned();
    Lab::new_with(sources, move |cfg| {
        adjust(cfg);
        cfg.media_origin = Some(origin.clone());
        cfg.helper
            .env
            .push(("REQUIEM_HELPER_FAKE_MEDIA".into(), origin));
    })
    .await
}

pub(super) async fn get(
    lab: &Lab,
    token: &str,
    path: &str,
    range: Option<&str>,
) -> (u16, HeaderMap, Vec<u8>) {
    let extra: Vec<(&str, &str)> = range.map(|r| vec![("range", r)]).unwrap_or_default();
    let (status, headers, body) = lab.call(Method::GET, path, token, None, &extra).await;
    (status, headers, body.to_vec())
}

pub(super) fn timing(headers: &HeaderMap) -> &str {
    headers
        .get("server-timing")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

fn detail(body: &[u8]) -> Value {
    serde_json::from_slice::<Value>(body).unwrap_or(Value::Null)["detail"].clone()
}

#[tokio::test]
async fn preview_relays_buffers_and_outlives_python() {
    let (m, origin) = media().await;
    let song = file(3_000_000, 1);
    m.files
        .lock()
        .unwrap()
        .insert("aaaaaaaaaaa".into(), song.clone());
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;

    let (status, h, body) = get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
    assert_eq!(status, 200);
    assert_eq!(body, song, "whole song, fetched in ranges of 2 MiB");
    assert!(
        timing(&h).contains("url_cache;desc=\"miss\""),
        "{}",
        timing(&h)
    );
    let ranges: Vec<String> = m
        .log
        .lock()
        .unwrap()
        .iter()
        .map(|(_, r)| r.clone())
        .collect();
    assert_eq!(
        ranges,
        ["bytes=0-0", "bytes=0-2097151", "bytes=2097152-2999999"]
    );

    // A seek is answered from this account's memory: no provider request.
    let hits = m.hits.load(Ordering::SeqCst);
    let (status, h, body) = get(
        &lab,
        &ana,
        "/api/preview/aaaaaaaaaaa",
        Some("bytes=100-199"),
    )
    .await;
    assert_eq!((status, &body[..]), (206, &song[100..200]));
    assert_eq!(h["content-range"], "bytes 100-199/3000000");
    assert!(timing(&h).contains("buffer;desc=\"hit\""));
    let (status, h, _) = get(
        &lab,
        &ana,
        "/api/preview/aaaaaaaaaaa",
        Some("bytes=3000000-"),
    )
    .await;
    assert_eq!(
        (status, &h["content-range"]),
        (416, &"bytes */3000000".parse().unwrap())
    );
    assert_eq!(m.hits.load(Ordering::SeqCst), hits);

    // Python stopped: the kept location still plays, and no helper starts for it.
    lab.s.helper.stop().await;
    let starts = lab.s.helper.status().await.starts;
    lab.s.audio.copies.forget("u-ana");
    let (status, h, body) = get(&lab, &ana, "/api/preview/aaaaaaaaaaa", Some("bytes=10-19")).await;
    assert_eq!((status, &body[..]), (206, &song[10..20]));
    assert!(timing(&h).contains("url_cache;desc=\"hit\""));
    assert_eq!(
        lab.s.helper.status().await.starts,
        starts,
        "no extraction for a kept location"
    );
    assert!(!lab.s.helper.status().await.running);

    // Signing out forgets the account's buffered songs.
    assert_eq!(lab.s.audio.copies.status()["memory"]["songs"], 1);
    let (status, _) = lab.json(Method::POST, "/api/logout", &ana, None).await;
    assert_eq!(status, 200);
    assert_eq!(lab.s.audio.copies.status()["memory"]["songs"], 0);
}

#[tokio::test]
async fn provider_locations_are_checked_and_renewed() {
    let (m, origin) = media().await;
    for id in ["rrrrrrrrrrr", "fffffffffff", "nnnnnnnnnnn"] {
        m.files.lock().unwrap().insert(id.into(), file(500_000, 2));
    }
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;

    let (status, _, body) = get(&lab, &ana, "/api/preview/evilevilevi", None).await;
    assert_eq!(
        (status, detail(&body)),
        (502, json!("unsupported audio origin"))
    );

    // The provider's own redirect is followed, and the location it gave is kept.
    let (status, _, body) = get(&lab, &ana, "/api/preview/rrrrrrrrrrr", None).await;
    assert_eq!((status, body.len()), (200, 500_000));
    assert!(
        m.log
            .lock()
            .unwrap()
            .iter()
            .skip(1)
            .all(|(path, _)| path.contains("moved=1"))
    );

    // A stale location (403) is forgotten: another is asked for at once, and again by the next
    // request. It is a bad moment: the song may have a good one later.
    m.refused.lock().unwrap().insert("fffffffffff".into());
    let (status, _, body) = get(&lab, &ana, "/api/preview/fffffffffff", None).await;
    assert_eq!(
        (status, detail(&body)),
        (503, json!("the source cannot be reached now"))
    );
    m.refused.lock().unwrap().clear();
    let (status, _, _) = get(&lab, &ana, "/api/preview/fffffffffff", None).await;
    assert_eq!(status, 200);
    let resolutions: HashSet<String> = m
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p.starts_with("/fffffffffff"))
        .filter_map(|(p, _)| p.split("&n=").nth(1).map(str::to_owned))
        .collect();
    assert_eq!(resolutions.len(), 3, "resolved again after each refusal");

    // A source that ignores ranges is relayed whole, as 0.X did: the client's range is not
    // honoured, and the answer says so with 200.
    let (status, _, body) = get(&lab, &ana, "/api/preview/nnnnnnnnnnn", Some("bytes=10-19")).await;
    assert_eq!(status, 200);
    assert_eq!(body, file(500_000, 2));

    let (status, _, body) = get(&lab, &ana, "/api/preview/short", None).await;
    assert_eq!((status, detail(&body)), (400, json!("invalid video id")));
    let (status, _, _) = get(&lab, &ana, "/api/preview/rrrrrrrrrrr?purpose=bogus", None).await;
    assert_eq!(status, 422);
    let (status, _, body) = get(&lab, &ana, "/api/preview/rrrrrrrrrrr?purpose=offline", None).await;
    assert_eq!(
        (status, detail(&body)),
        (403, json!("source has no configured offline permission"))
    );
}

#[tokio::test]
async fn a_song_goes_on_from_another_location() {
    let (m, origin) = media().await;
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;
    let whole = file(3 * 1024 * 1024, 5);
    let ids = ["cortada0001", "enviada0001", "perdida0001"];
    for id in ids {
        m.files.lock().unwrap().insert(id.into(), whole.clone());
    }
    let hits = |id: &str| {
        let log = m.log.lock().unwrap();
        log.iter().filter(|l| l.0.contains(id)).count()
    };
    // Two locations refused past the first bytes: the third one is read, and nobody notices.
    m.short.lock().unwrap().insert(ids[0].into(), 2);
    let (status, _, body) = get(&lab, &ana, "/api/preview/cortada0001", None).await;
    assert_eq!((status, body.len()), (200, whole.len()));
    assert!(body == whole);
    // Sent to another server for the real ranges.
    m.sent_on.lock().unwrap().insert(ids[1].into(), 1);
    let (status, _, body) = get(&lab, &ana, "/api/preview/enviada0001", None).await;
    assert_eq!((status, body == whole), (200, true));
    // Refused every time: it is given up after a bounded number, and tried afresh when asked again.
    m.short.lock().unwrap().insert(ids[2].into(), usize::MAX);
    let request = axum::http::Request::get("/api/preview/perdida0001")
        .header("x-session-id", &ana)
        .body(axum::body::Body::empty());
    let response = tower::ServiceExt::oneshot(lab.s.router(), request.unwrap()).await;
    let body = http_body_util::BodyExt::collect(response.unwrap().into_body()).await;
    assert!(body.is_err(), "cut short");
    assert_eq!(hits("perdida0001"), 1 + 1 + super::external::RENEWALS);
    m.short.lock().unwrap().clear();
    let (_, _, body) = get(&lab, &ana, "/api/preview/perdida0001", None).await;
    assert!(body == whole);
}

/// YouTube refuses every location of some sessions, whatever the song: the next one is asked for in
/// another session, also when the song was given up before.
#[tokio::test]
async fn a_refused_location_is_not_asked_for_again_in_the_same_session() {
    let (m, origin) = media().await;
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;
    let whole = file(1_500_000, 5);
    for id in ["sesion00001", "sesion00002"] {
        m.files.lock().unwrap().insert(id.into(), whole.clone());
    }
    let bad = |sessions: &[usize]| {
        *m.bad_sessions.lock().unwrap() = sessions.iter().map(usize::to_string).collect();
    };
    bad(&[1]);
    let (status, _, body) = get(&lab, &ana, "/api/preview/sesion00001", None).await;
    assert_eq!((status, body == whole), (200, true));
    // So many bad ones in a row that it is given up. The next time starts with another.
    bad(&[2, 3, 4, 5]);
    let request = axum::http::Request::get("/api/preview/sesion00002")
        .header("x-session-id", &ana)
        .body(axum::body::Body::empty());
    let response = tower::ServiceExt::oneshot(lab.s.router(), request.unwrap()).await;
    let body = http_body_util::BodyExt::collect(response.unwrap().into_body()).await;
    assert!(body.is_err(), "cut short");
    let asked = m.log.lock().unwrap().len();
    let (status, _, body) = get(&lab, &ana, "/api/preview/sesion00002", None).await;
    assert_eq!((status, body == whole), (200, true));
    let log = m.log.lock().unwrap();
    assert!(log[asked..].iter().all(|l| l.0.contains("session=6")));
}

#[tokio::test]
async fn a_dropped_range_is_asked_again() {
    let (m, origin) = media().await;
    let song = file(5_000_000, 3);
    m.files
        .lock()
        .unwrap()
        .insert("ddddddddddd".into(), song.clone());
    m.fail_once.lock().unwrap().insert(2_097_152);
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;
    let (status, _, body) = get(&lab, &ana, "/api/preview/ddddddddddd", None).await;
    assert_eq!(status, 200);
    assert_eq!(
        body, song,
        "the second range failed once and was fetched again"
    );
}

#[tokio::test]
async fn the_next_song_is_prepared_in_memory() {
    let (m, origin) = media().await;
    m.files
        .lock()
        .unwrap()
        .insert("ppppppppppp".into(), file(1_000_000, 4));
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;
    let (status, answer) = lab
        .json(Method::POST, "/api/preview/ppppppppppp/prepare", &ana, None)
        .await;
    assert_eq!((status, answer), (202, json!({"state": "preparing"})));
    let mut state = json!(null);
    for _ in 0..100 {
        state = lab
            .json(Method::POST, "/api/preview/ppppppppppp/prepare", &ana, None)
            .await
            .1;
        if state["state"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(state, json!({"state": "ready"}));
    let hits = m.hits.load(Ordering::SeqCst);
    let (status, h, body) = get(&lab, &ana, "/api/preview/ppppppppppp", None).await;
    assert_eq!((status, body.len()), (200, 1_000_000));
    assert!(timing(&h).contains("buffer;desc=\"hit\""));
    assert_eq!(
        m.hits.load(Ordering::SeqCst),
        hits,
        "pressing play needed no provider request"
    );
    let (status, _, _) = get(&lab, &ana, "/api/preview/ppppppppppp/prepare", None).await;
    assert_eq!(status, 405);
}

#[tokio::test]
async fn authorised_sources_are_relayed_and_kept_when_allowed() {
    let (m, origin) = media().await;
    m.files
        .lock()
        .unwrap()
        .insert("cc".into(), file(300_000, 5));
    let sources = json!({
        "authorized_http:kept": {"authorization": "CC BY 4.0 (fixture)", "stream": true, "cache": true,
            "url": format!("{origin}/cc"), "metadata": {"artist": "A", "title": "T"}},
        "authorized_http:plain": {"authorization": "CC BY 4.0 (fixture)", "stream": true,
            "url": format!("{origin}/cc"), "metadata": {"artist": "A", "title": "T"}},
    });
    let lab = lab_with(&origin, Some(sources)).await;
    let ana = lab.login("ana").await;
    for id in ["plain", "kept"] {
        let (status, _, body) = get(
            &lab,
            &ana,
            &format!("/api/external/{id}"),
            Some("bytes=0-9"),
        )
        .await;
        assert_eq!((status, &body[..]), (206, &file(300_000, 5)[..10]), "{id}");
    }
    let hits = m.hits.load(Ordering::SeqCst);
    let (status, _, _) = get(&lab, &ana, "/api/external/kept", Some("bytes=5-9")).await;
    assert_eq!(status, 206);
    assert_eq!(
        m.hits.load(Ordering::SeqCst),
        hits,
        "kept in this account's memory"
    );
    let (status, _, _) = get(&lab, &ana, "/api/external/plain", Some("bytes=5-9")).await;
    assert_eq!(status, 206);
    assert!(
        m.hits.load(Ordering::SeqCst) > hits,
        "not kept: asked again"
    );
    let (status, _, _) = get(&lab, &ana, "/api/external/missing", None).await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn each_failure_has_its_own_answer() {
    let (m, origin) = media().await;
    for (id, code) in [
        ("error500abc", 500),
        ("refused403a", 403),
        ("teapot418ab", 418),
        ("missing", 404),
        ("down", 503),
        ("private", 403),
    ] {
        m.failing.lock().unwrap().insert(id.into(), code);
    }
    let sources: serde_json::Map<String, Value> = ["missing", "down", "private"]
        .into_iter()
        .map(|id| {
            (
                format!("authorized_http:{id}"),
                json!({"authorization": "fixture", "stream": true, "url": format!("{origin}/{id}"),
                    "metadata": {"artist": "Faro Sur", "title": id}}),
            )
        })
        .collect();
    let lab = lab_with(&origin, Some(Value::Object(sources))).await;
    let ana = lab.login("ana").await;
    for (path, expected) in [
        // What the helper says.
        ("preview/gonegonegon", 410),
        ("preview/badbadbadba", 503),
        ("preview/oddoddoddod", 502),
        // What YouTube's media servers say, which refuse one location and not another.
        ("preview/error500abc", 503),
        ("preview/refused403a", 503),
        ("preview/teapot418ab", 502),
        // An administrator's source has one address only.
        ("external/missing", 410),
        ("external/down", 503),
        ("external/private", 502),
        ("external/nowhere", 403),
    ] {
        let (status, h, body) = get(&lab, &ana, &format!("/api/{path}"), None).await;
        assert_eq!(status, expected, "{path}: {}", detail(&body));
        let id = h.get("x-requiem-id").and_then(|v| v.to_str().ok());
        assert!(id.is_some_and(|id| id.len() == 8), "{path}: {id:?}");
        assert_eq!(h.contains_key(header::RETRY_AFTER), expected == 503);
    }
    // A song that plays has it too, the one of its Server-Timing.
    m.files
        .lock()
        .unwrap()
        .insert("aaaaaaaaaaa".into(), file(1000, 1));
    let (_, h, _) = get(&lab, &ana, "/api/preview/aaaaaaaaaaa", None).await;
    let id = h["x-requiem-id"].to_str().unwrap();
    assert!(timing(&h).contains(&format!("id;desc=\"{id}\"")));
}

#[tokio::test]
async fn a_limit_of_the_media_servers_stops_the_extractions_too() {
    let (m, origin) = media().await;
    m.files
        .lock()
        .unwrap()
        .insert("aaaaaaaaaaa".into(), file(1000, 1));
    m.failing.lock().unwrap().insert("toomany429a".into(), 429);
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;
    let ask = async |video: &str| get(&lab, &ana, &format!("/api/preview/{video}"), None).await;
    assert_eq!(ask("aaaaaaaaaaa").await.0, 200);
    for video in ["toomany429a", "bbbbbbbbbbb"] {
        let (status, h, body) = ask(video).await;
        assert_eq!(
            (status, detail(&body)),
            (503, json!("the source is limiting requests"))
        );
        let wait: u64 = h[header::RETRY_AFTER].to_str().unwrap().parse().unwrap();
        assert!((50..=60).contains(&wait), "{wait}");
    }
    // What is here goes on playing, and nothing is got ready meanwhile.
    assert_eq!(ask("aaaaaaaaaaa").await.0, 200);
    let prepare = async |video: &str| {
        let path = format!("/api/preview/{video}/prepare");
        lab.json(Method::POST, &path, &ana, None).await.1["state"].clone()
    };
    assert_eq!(prepare("bbbbbbbbbbb").await, json!("skipped"));
}

#[tokio::test]
async fn a_song_known_to_be_gone_is_not_prepared() {
    let (_, origin) = media().await;
    let lab = lab_with(&origin, None).await;
    let ana = lab.login("ana").await;
    let path = "/api/preview/gonegonegon/prepare";
    let state = async || lab.json(Method::POST, path, &ana, None).await.1["state"].clone();
    assert_eq!(state().await, json!("preparing"));
    for _ in 0..200 {
        if state().await == json!("unavailable") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never told");
}
