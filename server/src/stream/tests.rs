//! Library audio: ranges, variants, pacing and revocation (#83). Answers to plain requests are
//! compared with 0.X in tests/reference (`stream`); pacing with 0.X's own numbers
//! (`fixtures/pacing-0x.json`).
use super::light::{self, Light};
use super::pacing::{Pacer, Pacing, Plan, mp4_header_end};
use super::*;
use crate::library::tests::Lab;
use axum::http::{Method, Request};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    for (k, v) in pairs {
        h.insert(
            HeaderName::from_bytes(k.as_bytes()).unwrap(),
            v.parse().unwrap(),
        );
    }
    h
}

#[test]
fn one_bounded_range_as_0x() {
    let range = |r: &str| single_range(&headers(&[("range", r)])).map_err(|e| e.2.unwrap());
    assert_eq!(range("bytes=0-99").unwrap().as_deref(), Some("bytes=0-99"));
    assert!(range("bytes=47000-").is_ok());
    assert!(range("bytes=-500").is_ok());
    for bad in [
        "bytes=abc",
        "bytes=0-9,20-29",
        "bytes=-",
        "items=0-1",
        "bytes= 0-1",
    ] {
        assert_eq!(
            range(bad).unwrap_err(),
            "one valid byte range is required",
            "{bad}"
        );
    }
    assert_eq!(range("bytes=9-1").unwrap_err(), "invalid byte range");
    assert_eq!(range("bytes=-0").unwrap_err(), "invalid byte range");
    assert_eq!(
        range("bytes=9999999999999999999-").unwrap_err(),
        "byte range exceeds limit"
    );
    assert_eq!(single_range(&HeaderMap::new()).unwrap(), None);
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/pacing-0x.json")).unwrap()
}

#[test]
fn rates_as_0x() {
    let pacing = Pacing::default();
    for case in fixture()["rates"].as_array().unwrap() {
        let (hint, bitrate, preload) = (
            case[0].as_u64(),
            case[1].as_u64(),
            case[2].as_bool().unwrap(),
        );
        let got = pacing.rates(hint, bitrate, preload);
        assert_eq!(
            [got.0, got.1],
            [case[3][0].as_u64().unwrap(), case[3][1].as_u64().unwrap()],
            "{case}"
        );
    }
}

/// Seconds after the start at which each piece goes, with a clock that only moves when waiting.
fn schedule(plan: Plan, blocks: &[Vec<u8>]) -> Vec<(usize, f64)> {
    let mut pacer = Pacer::new(&Pacing::default(), &plan);
    let base = tokio::time::Instant::now();
    let mut now = base;
    let mut out = Vec::new();
    for block in blocks {
        pacer.saw(block);
        for piece in block.chunks(pacing::PIECE_BYTES) {
            if let Some(due) = pacer.due(piece.len(), now) {
                now = due;
            }
            out.push((piece.len(), (now - base).as_secs_f64()));
        }
    }
    out
}

fn same_schedule(got: &[(usize, f64)], expected: &Value) {
    let expected = expected.as_array().unwrap();
    assert_eq!(got.len(), expected.len());
    for (i, ((len, at), e)) in got.iter().zip(expected).enumerate() {
        assert_eq!(*len as u64, e[0].as_u64().unwrap(), "piece {i}");
        assert!(
            (at - e[1].as_f64().unwrap()).abs() < 2e-6,
            "piece {i}: {at} against {}",
            e[1]
        );
    }
}

fn paced_blocks() -> Vec<Vec<u8>> {
    let mut head = Vec::new();
    head.extend_from_slice(&24u32.to_be_bytes());
    head.extend_from_slice(b"ftypM4A \0\0\0\0isomM4A ");
    head.extend_from_slice(&300008u32.to_be_bytes());
    head.extend_from_slice(b"moov");
    head.resize(64, 0);
    head.resize(100000, 1);
    vec![head, vec![2; 400000], vec![3; 300000]]
}

#[test]
fn pacing_schedule_as_0x() {
    let f = fixture();
    let plan = |fast, steady, audio| Plan {
        fast_kbps: fast,
        steady_kbps: steady,
        from_start: true,
        header_end: None,
        offset: 0,
        audio_bytes_per_s: audio,
    };
    same_schedule(
        &schedule(plan(16000, 768, None), &paced_blocks()),
        &f["plain"]["pieces"],
    );
    same_schedule(
        &schedule(plan(1000, 384, Some(16000.0)), &paced_blocks()),
        &f["mobile"]["pieces"],
    );
    let resume = Plan {
        fast_kbps: 2000,
        steady_kbps: 500,
        from_start: false,
        header_end: Some(300008),
        offset: 150000,
        audio_bytes_per_s: None,
    };
    same_schedule(
        &schedule(resume, &[vec![5; 200000]]),
        &f["resume"]["pieces"],
    );
}

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// An M4A with a 50 KB embedded cover, its index before the audio, and two chunk offsets.
pub(crate) fn m4a_with_cover(audio: usize) -> Vec<u8> {
    let ftyp = mp4_box(b"ftyp", b"M4A \0\0\0\0isomM4A ");
    let build = |offsets: [u32; 2]| {
        let mut stco = vec![0, 0, 0, 0, 0, 0, 0, 2];
        for o in offsets {
            stco.extend_from_slice(&o.to_be_bytes());
        }
        let stbl = mp4_box(b"stbl", &mp4_box(b"stco", &stco));
        let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mp4_box(b"minf", &stbl)));
        let ilst = [mp4_box(b"covr", &[7u8; 50000]), mp4_box(b"\xa9nam", b"Ola")].concat();
        let mut meta = vec![0, 0, 0, 0];
        meta.extend(mp4_box(b"hdlr", &[0u8; 25]));
        meta.extend(mp4_box(b"ilst", &ilst));
        let udta = mp4_box(b"udta", &mp4_box(b"meta", &meta));
        mp4_box(b"moov", &[trak, udta].concat())
    };
    let moov_len = build([0, 0]).len();
    let audio_start = (ftyp.len() + moov_len + 8) as u32;
    let moov = build([audio_start, audio_start + (audio / 2) as u32]);
    let data: Vec<u8> = (0..audio).map(|i| (i % 251) as u8).collect();
    [ftyp, moov, mp4_box(b"mdat", &data)].concat()
}

#[test]
fn light_copy_drops_the_cover_and_shifts_offsets() {
    let file = m4a_with_cover(200_000);
    let end = mp4_header_end(&file[..64]).unwrap() as usize;
    let light = light::lighten(&file[..end]).unwrap();
    assert_eq!(light.cut(), 50_008, "the covr box, header included");
    assert_eq!(light.size(file.len() as u64), file.len() as u64 - 50_008);
    let mut copy = light.header.to_vec();
    copy.extend_from_slice(&file[end..]);
    // The rebuilt file's offsets point at the same audio bytes as before.
    let stco = copy.windows(4).position(|w| w == b"stco").unwrap() + 4 + 8;
    let first = u32::from_be_bytes(copy[stco..stco + 4].try_into().unwrap()) as usize;
    let original = file.windows(4).position(|w| w == b"stco").unwrap() + 4 + 8;
    let before = u32::from_be_bytes(file[original..original + 4].try_into().unwrap()) as usize;
    assert_eq!(copy[first..first + 64], file[before..before + 64]);
    assert!(!copy.windows(4).any(|w| w == b"covr"));
    assert!(copy.windows(4).any(|w| w == b"\xa9nam"), "other tags stay");

    // Nothing to remove, audio first, or offsets inside the header: the light copy is the original.
    let plain = [
        mp4_box(b"ftyp", b"M4A "),
        mp4_box(b"moov", &mp4_box(b"trak", b"")),
    ]
    .concat();
    assert_eq!(
        light::lighten(&plain),
        Err(light::NotLightened("no embedded cover"))
    );
    let audio_first = [
        mp4_box(b"ftyp", b"M4A "),
        mp4_box(b"mdat", b"x"),
        mp4_box(b"moov", b""),
    ]
    .concat();
    assert_eq!(
        light::lighten(&audio_first),
        Err(light::NotLightened("audio before header"))
    );
}

#[test]
fn light_cache_is_bounded() {
    let cache = light::LightCache::new(1000);
    let light = |n: usize| {
        Some(Light {
            header: vec![0; n].into(),
            original_header_end: n as u64 + 10,
        })
    };
    cache.put(("a".into(), 1), light(600));
    cache.put(("b".into(), 1), None);
    assert!(cache.get(&("a".into(), 1)).is_some(), "used: kept");
    cache.put(("c".into(), 1), light(500));
    assert_eq!(
        cache.get(&("b".into(), 1)),
        None,
        "least recently used went"
    );
    assert_eq!(
        cache.get(&("a".into(), 1)),
        None,
        "still over: the next went too"
    );
    assert_eq!(cache.get(&("c".into(), 1)), Some(light(500)));
}

async fn song(lab: &Lab, id: &str, lib: i64, file: Vec<u8>, suffix: &str, duration: f64) {
    lab.nd.songs.lock().await.push(json!({
        "id": id, "title": id, "artist": "Ola Lenta", "album": "Costa", "_lib": lib,
        "_path": format!("Ola Lenta/{id}.{suffix}"), "size": file.len(), "suffix": suffix,
        "contentType": "audio/mp4", "bitRate": 128, "duration": duration,
    }));
    lab.nd.audio.lock().await.insert(id.to_owned(), file);
}

async fn get(
    lab: &Lab,
    token: &str,
    path: &str,
    extra: &[(&str, &str)],
) -> (u16, HeaderMap, Vec<u8>) {
    let (status, headers, body) = lab.call(Method::GET, path, token, None, extra).await;
    (status, headers, body.to_vec())
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

async fn stream_calls(lab: &Lab) -> usize {
    lab.nd
        .calls
        .lock()
        .await
        .iter()
        .filter(|c| c.0 == "stream")
        .count()
}

#[tokio::test]
async fn light_copy_is_one_file_under_its_name() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let file = m4a_with_cover(200_000);
    song(&lab, "s-light", 1, file.clone(), "m4a", 12.0).await;
    let end = mp4_header_end(&file[..64]).unwrap() as usize;
    let expected = [
        light::lighten(&file[..end]).unwrap().header.to_vec(),
        file[end..].to_vec(),
    ]
    .concat();
    let ligera = [
        ("x-requiem-variante", "ligera"),
        ("x-requiem-ritmo", "100000"),
    ];

    let (status, h, body) = get(&lab, &ana, "/api/stream/s-light", &ligera).await;
    assert_eq!((status, text(&h, "x-requiem-variante")), (200, "ligera"));
    assert_eq!(text(&h, "content-length"), expected.len().to_string());
    assert_eq!(body, expected);
    let built = stream_calls(&lab).await;

    // Ranges inside the header, across its end and in the audio: slices of the same file, and
    // the header is not rebuilt again.
    let total = expected.len();
    for (range, first, last) in [
        ("bytes=0-99", 0, 99),
        (
            &*format!("bytes={}-{}", end - 50_100, end - 50_000),
            end - 50_100,
            end - 50_000,
        ),
        (
            &*format!("bytes={}-", total - 1000),
            total - 1000,
            total - 1,
        ),
        ("bytes=-10", total - 10, total - 1),
    ] {
        let mut extra = ligera.to_vec();
        extra.push(("range", range));
        let (status, h, body) = get(&lab, &ana, "/api/stream/s-light", &extra).await;
        assert_eq!(status, 206, "{range}");
        assert_eq!(
            text(&h, "content-range"),
            format!("bytes {first}-{last}/{total}")
        );
        assert_eq!(body, expected[first..=last], "{range}");
    }
    let mut extra = ligera.to_vec();
    let beyond = format!("bytes={total}-");
    extra.push(("range", &beyond));
    let (status, _, _) = get(&lab, &ana, "/api/stream/s-light", &extra).await;
    assert_eq!(status, 416);
    assert_eq!(
        stream_calls(&lab).await - built,
        3,
        "one call per range reaching the audio"
    );

    // A song without an embedded cover: its light copy is the original, named so.
    song(&lab, "s-mp3", 1, vec![9; 5000], "mp3", 1.0).await;
    let (status, h, body) = get(&lab, &ana, "/api/stream/s-mp3", &ligera).await;
    assert_eq!(
        (status, text(&h, "x-requiem-variante"), body.len()),
        (200, "original", 5000)
    );
}

fn ffmpeg() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Three seconds of AAC in an M4A, made by ffmpeg.
fn aac(dir: &std::path::Path) -> Vec<u8> {
    let out = dir.join("tone.m4a");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
        ])
        .args(["-c:a", "aac", "-b:a", "128k", "-y"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::read(out).unwrap()
}

#[tokio::test]
async fn data_saving_copy_is_made_once_and_repeatable() {
    if !ffmpeg() {
        eprintln!("ffmpeg not found: data-saving copies not tested");
        return;
    }
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    let work = tempfile::tempdir().unwrap();
    song(&lab, "s-low", 1, aac(work.path()), "m4a", 3.0).await;
    let ahorro = [("x-requiem-variante", "ahorro")];

    let (status, h, first) = get(&lab, &ana, "/api/stream/s-low", &ahorro).await;
    assert_eq!((status, text(&h, "x-requiem-variante")), (200, "ahorro"));
    assert_eq!(text(&h, "content-type"), "audio/mp4");
    assert_eq!(&first[4..8], b"ftyp");
    assert!(
        mp4_header_end(&first[..64]).is_some(),
        "index first: seekable at once"
    );
    // A browser asks in the address, and the header still wins when there are both.
    let (status, h, web) = get(&lab, &ana, "/api/stream/s-low?variante=ahorro", &[]).await;
    assert_eq!((status, text(&h, "x-requiem-variante")), (200, "ahorro"));
    assert_eq!(web, first);
    let both = [("x-requiem-variante", "original")];
    let (_, h, _) = get(&lab, &ana, "/api/stream/s-low?variante=ahorro", &both).await;
    assert_eq!(text(&h, "x-requiem-variante"), "original");
    let made = stream_calls(&lab).await;

    let (_, h, again) = get(
        &lab,
        &ana,
        "/api/stream/s-low",
        &[("x-requiem-variante", "ahorro"), ("range", "bytes=10-19")],
    )
    .await;
    assert_eq!(again, first[10..20]);
    assert_eq!(
        text(&h, "content-range"),
        format!("bytes 10-19/{}", first.len())
    );
    assert_eq!(
        stream_calls(&lab).await,
        made,
        "kept on disk: the original is not read again"
    );

    // Removed from disk and made again: the same bytes the phone may keep a piece of.
    let path = lab
        .s
        .audio
        .low
        .path_for("s-low", lab.nd.audio.lock().await["s-low"].len() as u64);
    std::fs::remove_file(&path).unwrap();
    let (_, _, remade) = get(&lab, &ana, "/api/stream/s-low", &ahorro).await;
    assert_eq!(remade, first);

    // The next songs of a queue are prepared ahead, only those this account can play.
    song(&lab, "s-next", 1, aac(work.path()), "m4a", 3.0).await;
    song(&lab, "s-theirs", 2, aac(work.path()), "m4a", 3.0).await;
    let (status, h, _) = lab
        .call(
            Method::POST,
            "/api/stream/preparar",
            &ana,
            Some(json!({"ids": ["s-next", "s-next", "s-theirs"]})),
            &[],
        )
        .await;
    assert_eq!((status, text(&h, "x-requiem-preparadas")), (202, "1"));
    let size = lab.nd.audio.lock().await["s-next"].len() as u64;
    let next = lab.s.audio.low.path_for("s-next", size);
    for _ in 0..100 {
        if next.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(next.exists(), "prepared in the background");
    let (status, _, _) = lab
        .call(
            Method::POST,
            "/api/stream/preparar",
            &ana,
            Some(json!({"ids": ["a", "b", "c", "d"]})),
            &[],
        )
        .await;
    assert_eq!(status, 422, "at most three");

    // A song too long to convert, or without a length, has no data-saving copy.
    song(&lab, "s-unknown", 1, vec![1; 100], "m4a", 0.0).await;
    let (status, _, _) = get(&lab, &ana, "/api/stream/s-unknown", &ahorro).await;
    assert_eq!(status, 503);
}

/// The body of a slow response, read until it ends; Err when it ended with an error.
async fn open(lab: &Lab, token: &str, path: &str) -> axum::body::Body {
    let request = Request::get(path)
        .header("x-session-id", token)
        .header("x-requiem-ritmo", "500")
        .body(Body::empty())
        .unwrap();
    let response = lab.s.router().oneshot(request).await.unwrap();
    assert_eq!(response.status(), 200);
    response.into_body()
}

async fn ends_within(
    body: &mut axum::body::Body,
    limit: Duration,
) -> std::result::Result<Duration, &'static str> {
    let start = std::time::Instant::now();
    loop {
        match tokio::time::timeout(limit.saturating_sub(start.elapsed()), body.frame()).await {
            Err(_) => return Err("still sending"),
            Ok(None) => return Err("ended cleanly"),
            Ok(Some(Err(_))) => return Ok(start.elapsed()),
            Ok(Some(Ok(_))) => {}
        }
    }
}

#[tokio::test]
async fn revocation_ends_an_open_response() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    // 3 MB at 1.5× a 128 kbit/s song (192 kbit/s): over two minutes if nothing stops it.
    song(&lab, "s-long", 1, vec![4; 3_000_000], "mp3", 180.0).await;
    let mut body = open(&lab, &ana, "/api/stream/s-long").await;
    assert!(body.frame().await.unwrap().is_ok());
    let (status, _) = lab.json(Method::POST, "/api/logout", &ana, None).await;
    assert_eq!(status, 200);
    let took = ends_within(&mut body, Duration::from_secs(3))
        .await
        .unwrap();
    assert!(
        took < Duration::from_millis(1500),
        "signed out: ended in {took:?}"
    );

    // The library withdraws the song: the next check, within five seconds, ends it.
    let bruno = lab.login("bruno").await;
    song(&lab, "s-withdrawn", 2, vec![4; 3_000_000], "mp3", 180.0).await;
    let mut body = open(&lab, &bruno, "/api/stream/s-withdrawn").await;
    assert!(body.frame().await.unwrap().is_ok());
    lab.nd
        .songs
        .lock()
        .await
        .retain(|s| s["id"] != "s-withdrawn");
    let took = ends_within(&mut body, Duration::from_secs(8))
        .await
        .unwrap();
    assert!(
        took < Duration::from_secs(6),
        "withdrawn: ended in {took:?}"
    );
}

/// The light copy of real files, to compare with 0.X's `lighten` on the same files:
/// `REQUIEM_LIGHT_FILES=a.m4a:b.m4a cargo test -p requiem-server --lib light_of_files -- --ignored --nocapture`.
#[test]
#[ignore = "needs files"]
fn light_of_files() {
    use sha2::{Digest, Sha256};
    let files = std::env::var("REQUIEM_LIGHT_FILES").unwrap();
    for path in files.split(':') {
        let data = std::fs::read(path).unwrap();
        let name = path.rsplit('/').next().unwrap();
        let Some(end) = mp4_header_end(&data[..64.min(data.len())]) else {
            println!("{name} no header end");
            continue;
        };
        match light::lighten(&data[..end as usize]) {
            Ok(l) => {
                let digest: String = Sha256::digest(&l.header)[..8]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                println!(
                    "{name} {digest} {} {}",
                    l.original_header_end,
                    l.header.len()
                );
            }
            Err(e) => println!("{name} NotLightened: {}", e.0),
        }
    }
}

/// `<audio>` and `<img>` send the session cookie but cannot add `X-Music-Client` (#68). As in
/// 0.X, GET of audio and covers is read with the cookie alone; every other route still refuses it.
#[tokio::test]
async fn the_browser_reads_audio_and_covers_with_its_cookie_alone() {
    let lab = Lab::new(None).await;
    song(&lab, "s-web", 1, vec![7; 4000], "mp3", 1.0).await;
    let login = Request::post("/api/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-music-client", "web")
        .body(axum::body::Body::from(
            json!({"username": "ana", "password": crate::library::tests::PASSWORD}).to_string(),
        ))
        .unwrap();
    let answer = lab.s.router().oneshot(login).await.unwrap();
    assert_eq!(answer.status(), 200);
    let cookie = answer.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let send = |method: Method, path: &str| {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &cookie)
            .body(axum::body::Body::empty())
            .unwrap();
        let router = lab.s.router();
        async move { router.oneshot(request).await.unwrap().status().as_u16() }
    };
    assert_eq!(send(Method::GET, "/api/stream/s-web").await, 200);
    assert_eq!(send(Method::HEAD, "/api/stream/s-web").await, 200);
    assert_ne!(
        send(Method::GET, "/api/library/getCoverArt?id=al-1_ab12&size=64").await,
        403
    );
    for (method, path) in [
        (Method::GET, "/api/library/getAlbum?id=al-1"),
        (Method::GET, "/api/library/star?id=s-web"),
        (Method::POST, "/api/stream/preparar"),
        (Method::GET, "/api/me"),
    ] {
        assert_eq!(send(method, path).await, 403, "{path}");
    }
}
