use super::*;
use requiem_store::schema::REQUIEM;
use rusqlite::Connection;
use std::collections::HashSet;

fn listen(body: Value) -> Listen {
    serde_json::from_value(body).unwrap()
}
fn song(duration: Option<f64>) -> Value {
    json!({"source":"youtube","source_id":"yt-ref-0001","title":"Remoto","artist":"Ola Lenta","duration":duration})
}
const NOW: i64 = 1_796_126_400; // 2026-12-01T12:00:00Z, the reference clock.

#[test]
fn thresholds_and_times_follow_0x() {
    let check = |duration, listened: f64, started| {
        listen(
            json!({"id":"5f0c3a52-0000-4000-8000-000000000001","track":song(duration),
            "started_at":started,"listened_seconds":listened}),
        )
        .validate(NOW)
        .err()
        .map(|e| e.2.map(|d| d.into_owned()))
    };
    assert_eq!(check(Some(200.0), 100.0, NOW - 600), None, "half a song");
    assert!(check(Some(200.0), 99.9, NOW - 600).is_some());
    assert_eq!(
        check(Some(900.0), 240.0, NOW - 600),
        None,
        "four minutes of a long song"
    );
    assert_eq!(check(None, 240.0, NOW - 600), None);
    assert_eq!(
        check(None, 239.0, NOW - 600),
        Some(Some("listening threshold not reached".into()))
    );
    assert_eq!(
        check(Some(29.0), 29.0, NOW - 600),
        Some(Some("track is too short to count".into()))
    );
    let times = Some(Some("invalid listening times".to_owned()));
    assert_eq!(check(Some(200.0), 200.0, NOW + 1), times, "future start");
    assert_eq!(
        check(Some(200.0), 200.0, NOW - 90 * DAY - 1),
        times,
        "older than 90 days"
    );
    assert_eq!(
        check(Some(200.0), 200.0, NOW - 90 * DAY),
        None,
        "late offline delivery"
    );
    assert_eq!(
        check(Some(200.0), 206.0, NOW - 200),
        times,
        "longer than elapsed"
    );
    assert_eq!(
        check(Some(200.0), 205.0, NOW - 200),
        None,
        "five seconds of slack"
    );
}

#[test]
fn content_hash_reads_the_json_0x_compared() {
    // Printed by 0.X: homelab.listening.Listen.model_validate(...).model_dump_json().
    let event = listen(
        json!({"id":"5F0C3A52-0000-4000-8000-000000000001","started_at":1796125800,
        "listened_seconds":200,"track":{"source":"navidrome","source_id":"s-a1","title":"Brisa ñ \"x\"",
        "artist":"Faro Sur","album":"Costa","duration":200,"recording_mbid":"{6B1F0D5E-0000-4000-8000-00000000A001}",
        "artist_mbids":["6b1f0d5e00004000800000000000a002"],"isrc":"ESA012600001"}}),
    );
    let expected = r#"{"id":"5f0c3a52-0000-4000-8000-000000000001","track":{"source":"navidrome","source_id":"s-a1","title":"Brisa ñ \"x\"","artist":"Faro Sur","album":"Costa","duration":200.0,"recording_mbid":"6b1f0d5e-0000-4000-8000-00000000a001","artist_mbids":["6b1f0d5e-0000-4000-8000-00000000a002"],"isrc":"ESA012600001"},"started_at":1796125800,"listened_seconds":200.0}"#;
    assert_eq!(serde_json::to_string(&event).unwrap(), expected);
    let plain = listen(
        json!({"id":"5f0c3a52-0000-4000-8000-000000000002","started_at":1796125800,
        "listened_seconds":123.4567,"track":{"source":"youtube","source_id":"v","title":"T","artist":"A"}}),
    );
    assert_eq!(
        serde_json::to_string(&plain).unwrap(),
        r#"{"id":"5f0c3a52-0000-4000-8000-000000000002","track":{"source":"youtube","source_id":"v","title":"T","artist":"A","album":"","duration":null,"recording_mbid":null,"artist_mbids":[],"isrc":null},"started_at":1796125800,"listened_seconds":123.4567}"#
    );
    assert_eq!(
        event.content_hash(),
        Sha256::digest(expected.as_bytes())[..16]
    );
    assert!(
        serde_json::from_value::<Listen>(
            json!({"id":"x","track":song(None),"started_at":1,"listened_seconds":1})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<Listen>(
            json!({"id":"5f0c3a52-0000-4000-8000-000000000002","track":song(None),"started_at":1,"listened_seconds":1,"extra":1})
        )
        .is_err()
    );
}

#[test]
fn the_first_performer_is_the_ranked_artist() {
    for (credit, first) in [
        ("Lúa Norte, Vera Solano", "Lúa Norte"),
        ("Lúa Norte feat. Vera Solano", "Lúa Norte"),
        ("Lúa Norte FT Vera", "Lúa Norte"),
        ("Lúa Norte featuring Vera", "Lúa Norte"),
        ("Simon & Garfunkel", "Simon & Garfunkel"),
        ("Leftfeat Group", "Leftfeat Group"),
        ("İzmir Ft. Ankara", "İzmir"),
        ("  Solo  ", "Solo"),
    ] {
        assert_eq!(primary(credit), first, "{credit}");
    }
}

fn performers(list: &[(&str, &str)]) -> Vec<Performer> {
    let one = |(name, channel): &(&str, &str)| Performer {
        name: name.to_string(),
        channel: Some(channel.to_string()).filter(|c| !c.is_empty()),
    };
    list.iter().map(one).collect()
}

#[test]
fn everybody_credited_performs_and_a_comma_is_not_a_credit() {
    let names =
        |list: Vec<Performer>| -> Vec<String> { list.into_iter().map(|p| p.name).collect() };
    let trio = [("Lúa Norte", "UC1"), ("Vera Solano", "UC2"), ("Eco", "")];
    for (credit, credited, expected) in [
        // The text of the client may name fewer than the video, and in another case.
        (
            "Lúa Norte, Vera Solano, Eco",
            &trio[..],
            vec!["Lúa Norte", "Vera Solano", "Eco"],
        ),
        (
            "LÚA NORTE",
            &trio[..],
            vec!["Lúa Norte", "Vera Solano", "Eco"],
        ),
        (
            "Mar, El Faro",
            &[("Mar, El Faro", "UC3")][..],
            vec!["Mar, El Faro"],
        ),
        ("Eco", &[("Eco", "UC4"), ("eco", "UC4")][..], vec!["Eco"]),
        // The channel of whoever uploaded it is not the artist.
        (
            "Lúa Norte, Eco",
            &[("Letras de canciones", "UC5")][..],
            vec!["Lúa Norte"],
        ),
        ("Lúa Norte, Eco", &[][..], vec!["Lúa Norte"]),
        // Known by another song to be one name.
        ("Mar, El Faro", &[][..], vec!["Mar, El Faro"]),
        ("mar, el faro feat. Eco", &[][..], vec!["mar, el faro"]),
        ("Mar, El Farolero", &[][..], vec!["Mar"]),
    ] {
        let whole = ["Mar, El Faro".to_owned()];
        let found = cast(credit, performers(credited), None, &whole);
        assert_eq!(names(found), expected, "{credit}");
    }
    let library = |list: &[&str]| -> Vec<String> { list.iter().map(|n| n.to_string()).collect() };
    for (credit, listed, expected) in [
        (
            "Lúa Norte, Eco",
            library(&["Eco", "Lúa Norte", "Sello"]),
            vec!["Lúa Norte", "Eco"],
        ),
        // The whole credit is also an artist of the library, or only a guest is.
        (
            "Lúa Norte, Eco",
            library(&["Lúa Norte, Eco"]),
            vec!["Lúa Norte"],
        ),
        (
            "Lúa Norte, Eco, Mar",
            library(&["Eco", "Mar"]),
            vec!["Lúa Norte"],
        ),
    ] {
        assert_eq!(
            names(cast(credit, vec![], Some(&listed), &[])),
            expected,
            "{credit}"
        );
    }
}

/// A song by three: a whole play for each one, once in the totals, and its main artist first.
#[test]
fn a_play_counts_whole_for_each_performer_and_once_in_total() {
    let plays = [
        (NOW - 500, "Tres", "Zoe, Ada, Lía", "Juntos", 100),
        (NOW - 400, "Tres", "Zoe, Ada, Lía", "Juntos", 100),
        (NOW - 300, "Sola", "Lía", "", 50),
        (NOW - 200, "Otra", "Bea, Cris", "", 30),
    ];
    let before = sum(&history(&plays), 1, Period::Week, NOW * 1000, "");
    assert_eq!(before["artists"][0]["name"], "Zoe");
    assert_eq!(before["distinct"], 3);
    let trio = performers(&[("Zoe", "UC-zoe"), ("Ada", "UC-ada"), ("Lía", "UC-lia")]);
    let c = credited_history(&plays, &[("Tres", trio)]);
    let v = sum(&c, 1, Period::Week, NOW * 1000, "");
    let ranking = |v: &Value, kind: &str| -> Vec<(String, f64, i64)> {
        let rows = v[kind].as_array().unwrap().iter();
        rows.map(|r| {
            let name = r["name"].as_str().unwrap().to_owned();
            (
                name,
                r["seconds"].as_f64().unwrap(),
                r["count"].as_i64().unwrap(),
            )
        })
        .collect()
    };
    let row = |name: &str, seconds: f64, count: i64| (name.to_owned(), seconds, count);
    assert_eq!(
        ranking(&v, "artists"),
        // «Ada» goes before «Zoe» by name, but the song is Zoe's.
        [
            row("Lía", 250.0, 3),
            row("Zoe", 200.0, 2),
            row("Ada", 200.0, 2),
            row("Bea", 30.0, 1)
        ]
    );
    assert_eq!((&v["seconds"], &v["count"]), (&json!(280.0), &json!(4)));
    assert_eq!(v["distinct"], 4);
    assert_eq!(v["artists"][0]["track"]["title"], "Tres");
    for kind in ["songs", "albums", "series", "recent"] {
        assert_eq!(v[kind], before[kind], "{kind}");
    }
    let built = build(
        &c,
        1,
        Period::Week,
        NOW * 1000,
        &zone(""),
        &Performers::new(),
    )
    .unwrap();
    let pages: Vec<(String, String)> = built
        .faces()
        .into_iter()
        .map(|f| (f.name, f.channel))
        .collect();
    let page = |name: &str, channel: &str| (name.to_owned(), channel.to_owned());
    assert_eq!(
        pages,
        [
            page("Lía", "UC-lia"),
            page("Zoe", "UC-zoe"),
            page("Ada", "UC-ada")
        ]
    );
    assert_eq!(built.unknown, [video("Sola"), video("Otra")]);
}

fn sum(c: &Connection, account: i64, period: Period, now_ms: i64, tz: &str) -> Value {
    let built = build(c, account, period, now_ms, &zone(tz), &Performers::new()).unwrap();
    serde_json::from_slice(&built.json(&HashMap::new(), false)).unwrap()
}

type Play<'a> = (i64, &'a str, &'a str, &'a str, i64);

/// The video of a song of the history.
fn video(title: &str) -> String {
    title.bytes().map(|b| format!("{b:02x}")).collect()
}

fn history(plays: &[Play]) -> Connection {
    credited_history(plays, &[])
}

/// With who YouTube Music credits on some of the songs.
fn credited_history(plays: &[Play], credits: &[(&str, Vec<Performer>)]) -> Connection {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut c = Connection::open(file.path()).unwrap();
    requiem_store::migrate::migrate(&mut c, &REQUIEM, file.path()).unwrap();
    c.execute_batch("INSERT INTO accounts VALUES(1,'u-ana','ana','user','active',0,0),(2,'u-bruno','bruno','user','active',0,0)")
        .unwrap();
    for (n, (at, title, artist, album, seconds)) in plays.iter().enumerate() {
        let track: Track =
            serde_json::from_value(json!({"source":"youtube","source_id":video(title),
            "title":title,"artist":artist,"album":album,"duration":300}))
            .unwrap();
        let (track, report) = catalog::intern(&c, &track, 0).unwrap();
        c.execute(
            "INSERT INTO listens(account_id,event_id,track_id,report_id,played_at_ms,received_at_ms,listened_ms,content_hash)
             VALUES(1,?,?,?,?,0,?,zeroblob(16))",
            rusqlite::params![(n as u128).to_be_bytes().to_vec(), track, report, at * 1000, seconds * 1000],
        )
        .unwrap();
    }
    for (title, list) in credits {
        for (position, p) in list.iter().enumerate() {
            c.execute(
                "INSERT INTO video_artists VALUES(?,?,?,?)",
                rusqlite::params![video(title), position as i64, p.name, p.channel],
            )
            .unwrap();
        }
    }
    c
}

#[test]
fn days_start_at_the_listeners_midnight() {
    // 2026-11-30 22:30 UTC is 23:30 in Madrid: the same day in both.
    let late = 1_796_077_800;
    let c = history(&[(late, "Bajamar", "Lúa Norte", "Mareas", 200)]);
    let madrid = sum(&c, 1, Period::Week, NOW * 1000, "Europe/Madrid");
    let utc = sum(&c, 1, Period::Week, NOW * 1000, "");
    let day = |v: &Value| {
        v["series"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["seconds"] != json!(0))
            .unwrap()["date"]
            .clone()
    };
    assert_eq!(day(&madrid), "2026-11-30");
    assert_eq!(day(&utc), "2026-11-30");
    let just_after = 1_796_079_660; // 2026-11-30 23:01 UTC, 00:01 in Madrid on 1 December.
    let c = history(&[(just_after, "Bajamar", "Lúa Norte", "Mareas", 200)]);
    assert_eq!(
        day(&sum(&c, 1, Period::Week, NOW * 1000, "Europe/Madrid")),
        "2026-12-01"
    );
    assert_eq!(
        day(&sum(&c, 1, Period::Week, NOW * 1000, "UTC")),
        "2026-11-30"
    );
    let series = sum(&c, 1, Period::Week, NOW * 1000, "Nowhere/Unknown")["series"].clone();
    assert_eq!(
        series.as_array().unwrap().len(),
        7,
        "an unknown zone is UTC and the week has seven days"
    );
}

#[test]
fn a_month_across_the_clock_change_keeps_every_day_once() {
    // Spain left summer time on 2026-10-25: the 30-day window reaching back from 2026-11-10
    // crosses the change and still has thirty days, each once.
    let now = 1_794_312_000; // 2026-11-10T12:00:00Z
    let c = history(&[
        (1_792_281_600, "Pleamar", "Otro Grupo", "", 300), // 2026-10-18 00:00 UTC
        (1_792_890_000, "Espuma", "Otro Grupo", "", 300), // 2026-10-25 01:00 UTC, the change itself
    ]);
    let month = sum(&c, 1, Period::Month, now * 1000, "Europe/Madrid");
    let dates: Vec<&str> = month["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["date"].as_str().unwrap())
        .collect();
    assert_eq!(dates.len(), 30);
    assert_eq!((dates[0], dates[29]), ("2026-10-12", "2026-11-10"));
    assert_eq!(month["count"], 2);
    let year = sum(&c, 1, Period::Year, now * 1000, "Europe/Madrid");
    let weeks = year["series"].as_array().unwrap();
    assert!(weeks.iter().all(|w| {
        let d: Date = w["date"].as_str().unwrap().parse().unwrap();
        d.weekday() == jiff::civil::Weekday::Monday
    }));
}

#[test]
fn rankings_follow_time_then_name_and_recent_is_bounded() {
    let mut plays = vec![
        (
            NOW - 3000,
            "Volver despacio",
            "Lúa Norte, Vera Solano",
            "Mareas",
            200,
        ),
        (NOW - 2000, "Bajamar", "lúa norte", "Mareas", 200),
        (NOW - 1000, "Lisboa", "Vera Solano", "Singles", 400),
    ];
    for n in 0..100 {
        plays.push((NOW - 10_000 - n, "Pleamar", "Otro Grupo", "", 10));
    }
    let c = history(&plays);
    let v = sum(&c, 1, Period::Week, NOW * 1000, "UTC");
    let names = |kind: &str| -> Vec<String> {
        v[kind]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names("artists"), ["Otro Grupo", "Lúa Norte", "Vera Solano"]);
    assert_eq!(
        names("albums"),
        ["Mareas"],
        "the album of singles and empty albums are not ranked"
    );
    assert_eq!(
        v["artists"][1]["count"], 2,
        "a credit counts for its first performer"
    );
    assert_eq!(
        v["artists"][1]["track"]["title"], "Volver despacio",
        "the artist's most played song, first on ties"
    );
    assert_eq!(v["recent"].as_array().unwrap().len(), 40);
    assert_eq!(v["recent"][0]["track"]["title"], "Lisboa");
    assert_eq!(v["count"], 103);
    let other = sum(&c, 2, Period::Always, NOW * 1000, "UTC");
    assert_eq!(
        (
            other["count"].clone(),
            other["series"].as_array().unwrap().len()
        ),
        (json!(0), 1)
    );
}

// ── Through HTTP, against the library fixture ──

use crate::library::tests::Lab;
use axum::http::Method;
use std::sync::atomic::Ordering;

fn play(id: &str, source: &str, source_id: &str, title: &str, seconds: f64) -> Value {
    json!({"id":id,"started_at":now_ms() / 1000 - 600,"listened_seconds":seconds,
        "track":{"source":source,"source_id":source_id,"title":title,"artist":"Faro Sur","duration":200}})
}
const A: &str = "7a2e1c40-0000-4000-8000-000000000001";
const B: &str = "7a2e1c40-0000-4000-8000-000000000002";

async fn post(lab: &Lab, token: &str, body: Value) -> (u16, Value) {
    lab.json(Method::POST, "/api/listening/events", token, Some(body))
        .await
}
async fn week(lab: &Lab, token: &str) -> Value {
    lab.json(
        Method::GET,
        "/api/listening/summary?period=week&tz=Europe/Madrid",
        token,
        None,
    )
    .await
    .1
}

#[tokio::test]
async fn library_plays_are_described_by_the_library_and_kept_once() {
    let lab = Lab::new(None).await;
    lab.nd
        .songs
        .lock()
        .await
        .push(json!({"id":"s-a1","title":"Brisa","artist":"Faro Sur",
        "album":"Costa","duration":200,"isrc":["not-an-isrc","ESA012600001"],
        "artists":[{"id":"ar-mb-1"},{"id":"ar-plain"},{"id":"ar-mb-1"}],"_lib":1,"_path":"x.mp3"}));
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let event = play(A, "navidrome", "s-a1", "Otro título", 100.0);
    assert_eq!(
        post(&lab, &ana, event.clone()).await,
        (202, json!({"accepted":true,"duplicate":false}))
    );
    assert_eq!(lab.calls("getSong").await.len(), 1);
    assert_eq!(lab.calls("getArtist").await.len(), 2, "each artist once");
    // A lost confirmation: the client sends it again and it counts once, without asking again.
    assert_eq!(
        post(&lab, &ana, event.clone()).await,
        (202, json!({"accepted":true,"duplicate":true}))
    );
    assert_eq!(lab.calls("getSong").await.len(), 1);
    let mut changed = event.clone();
    changed["listened_seconds"] = json!(150);
    assert_eq!(
        post(&lab, &ana, changed).await,
        (
            409,
            json!({"code":"invalidCommand","retryable":false,"detail":"event id already used with different content"})
        )
    );
    // The same event id is another play in another account; a song outside bruno's library
    // (code 70) still counts with the client's description.
    let gone = play(A, "navidrome", "s-a1", "Lo que bruno oyó", 100.0);
    assert_eq!(post(&lab, &bruno, gone).await.0, 202);

    let mine = week(&lab, &ana).await;
    assert_eq!(mine["count"], 1);
    let track = &mine["songs"][0]["track"];
    assert_eq!(mine["songs"][0]["name"], "Brisa");
    assert_eq!(track["isrc"], "ESA012600001");
    assert_eq!(
        track["artist_mbids"],
        json!(["6b1f0d5e-0000-4000-8000-000000000001"])
    );
    assert_eq!(
        week(&lab, &bruno).await["songs"][0]["name"],
        "Lo que bruno oyó"
    );

    // A phone signed in as bruno still holding ana's queue: refused before anything is kept.
    let (status, _, body) = lab
        .call(
            Method::POST,
            "/api/listening/events",
            &bruno,
            Some(play(B, "youtube", "yt-ref-0001", "Remoto", 100.0)),
            &[("x-music-owner", "u-ana")],
        )
        .await;
    assert_eq!(
        (
            status,
            serde_json::from_slice::<Value>(&body).unwrap()["code"].clone()
        ),
        (409, json!("accountChanged"))
    );
    assert_eq!(week(&lab, &bruno).await["count"], 1);

    // Navidrome down: a new library play is not kept (502) and stays in the client queue, which
    // retries anything but 422 and the content conflict. A known one is still a duplicate.
    lab.nd.down.store(true, Ordering::SeqCst);
    let new = play(B, "navidrome", "s-a1", "Brisa", 100.0);
    assert_eq!(
        post(&lab, &ana, new).await,
        (
            502,
            json!({"code":"networkUnavailable","retryable":false,"detail":"local recording metadata unavailable"})
        )
    );
    assert_eq!(post(&lab, &ana, event).await.1["duplicate"], true);
    lab.nd.down.store(false, Ordering::SeqCst);
    assert_eq!(week(&lab, &ana).await["count"], 1);

    // Only the person's own library was asked, and only to describe songs.
    let verbs: HashSet<String> = lab
        .nd
        .calls
        .lock()
        .await
        .iter()
        .map(|c| c.0.clone())
        .collect();
    assert!(
        verbs
            .iter()
            .all(|v| ["ping", "getSong", "getArtist"].contains(&v.as_str())),
        "{verbs:?}"
    );
}

#[tokio::test]
async fn summaries_need_a_session_a_known_period_and_compress_when_asked() {
    let lab = Lab::new(None).await;
    let ana = lab.login("ana").await;
    assert_eq!(
        lab.json(Method::GET, "/api/listening/summary", "", None)
            .await
            .0,
        401
    );
    assert_eq!(
        lab.json(
            Method::GET,
            "/api/listening/summary?period=quarter",
            &ana,
            None
        )
        .await
        .0,
        422
    );
    let plain = lab
        .call(
            Method::GET,
            "/api/listening/summary?period=year",
            &ana,
            None,
            &[],
        )
        .await;
    assert!(plain.1.get(header::CONTENT_ENCODING).is_none());
    let (status, headers, body) = lab
        .call(
            Method::GET,
            "/api/listening/summary?period=year",
            &ana,
            None,
            &[("accept-encoding", "br, gzip")],
        )
        .await;
    assert_eq!(
        (
            status,
            &headers[header::CONTENT_ENCODING],
            &headers[header::VARY]
        ),
        (
            200,
            &"gzip".parse::<HeaderValue>().unwrap(),
            &"Accept-Encoding".parse::<HeaderValue>().unwrap()
        )
    );
    let mut text = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&body[..]), &mut text).unwrap();
    assert!(plain.2.len() > 1024 && text == plain.2);
}

/// Summaries over a large history, run by `tools/lab/listening_bench.py`, which builds the
/// database, runs 0.X's summary on the same plays and compares the results before any time.
#[test]
#[ignore = "run by tools/lab/listening_bench.py"]
fn summary_at_scale() {
    let (Ok(db), Ok(out)) = (
        std::env::var("REQUIEM_LISTEN_BENCH_DB"),
        std::env::var("REQUIEM_LISTEN_BENCH_OUT"),
    ) else {
        return;
    };
    let now: i64 = std::env::var("REQUIEM_LISTEN_BENCH_NOW_MS")
        .unwrap()
        .parse()
        .unwrap();
    let c = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let hwm = || {
        std::fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find_map(|l| {
                l.strip_prefix("VmHWM:").map(|v| {
                    v.trim()
                        .trim_end_matches(" kB")
                        .trim()
                        .parse::<i64>()
                        .unwrap()
                })
            })
            .unwrap()
    };
    let tz = zone("Europe/Madrid");
    let only = std::env::var("REQUIEM_LISTEN_BENCH_PERIOD").unwrap_or_default();
    let mut report = serde_json::Map::new();
    for (name, period) in [
        ("week", Period::Week),
        ("month", Period::Month),
        ("year", Period::Year),
        ("always", Period::Always),
    ] {
        if !only.is_empty() && only != name {
            continue;
        }
        let before = hwm();
        let whole = || {
            let built = build(&c, 1, period, now, &tz, &Performers::new()).unwrap();
            built.json(&HashMap::new(), false)
        };
        let bytes = whole();
        let peak = hwm() - before;
        let result: Value = serde_json::from_slice(&bytes).unwrap();
        let mut times: Vec<f64> = (0..7)
            .map(|_| {
                let start = std::time::Instant::now();
                std::hint::black_box(whole());
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        report.insert(
            name.into(),
            json!({"median_ms": times[3], "peak_growth_kb": peak,
            "bytes": bytes.len(), "result": result}),
        );
    }
    std::fs::write(out, serde_json::to_vec(&report).unwrap()).unwrap();
}

#[test]
fn seconds_with_every_digit_keep_their_hash() {
    // Browsers send times with up to 17 digits. A best-effort parse can land one unit away, and
    // the retry of a play converted from 0.X would then look like different content (409).
    // Pairs printed by 0.X: Listen.model_validate(json.loads(body)).model_dump_json().
    for (sent, kept) in [
        ("13156.904258627797", "13156.904258627797"),
        ("383.56452436797133", "383.56452436797133"),
        ("86399.59999999999", "86399.59999999999"),
        ("213.91346938775512", "213.91346938775513"),
        ("240.00000000000003", "240.00000000000003"),
        ("30.300000000000004", "30.300000000000004"),
        ("1e2", "100.0"),
        ("123.456789012345678", "123.45678901234568"),
        ("4.5e1", "45.0"),
    ] {
        let body = |seconds: &str| {
            format!(
                r#"{{"id":"5f0c3a52-0000-4000-8000-000000000002","track":{{"source":"youtube","source_id":"v","title":"T","artist":"A","album":"","duration":null,"recording_mbid":null,"artist_mbids":[],"isrc":null}},"started_at":1796125800,"listened_seconds":{seconds}}}"#
            )
        };
        let event: Listen = serde_json::from_str(&body(sent)).unwrap();
        assert_eq!(serde_json::to_string(&event).unwrap(), body(kept), "{sent}");
    }
}

/// #69: a client that decides with Requiem Core and keeps its plays in Core's outbox, against this server.
/// Answers get lost, the app restarts and the account changes; each play is kept once, for who heard it.
#[tokio::test]
async fn plays_decided_by_core_arrive_once_whatever_is_lost() {
    use requiem_contract::{
        AccountKey, Action, CONTRACT_VERSION, Command, CommandEnvelope, CommandId, Input, Origin,
        SessionId, Source, Track,
    };
    use requiem_core::listens::{Delivery, Outbox};
    use requiem_core::{Config, Rules, Session, sim::SimPlayer};

    let lab = Lab::new(None).await;
    let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
    let hear = |account: &str, seed: u64, songs: usize| -> Vec<(AccountKey, String, Value)> {
        // Hours ago, delivered now: the time it was heard is the one that stays.
        let mut player = SimPlayer::new(SessionId::new("s1"), now_ms() as u64 - 7_200_000);
        let mut core = Session::new(Config {
            session_id: SessionId::new("s1"),
            account: AccountKey::new(account),
            seed,
            capabilities: Default::default(),
            rules: Rules::default(),
        });
        let tracks = (0..songs)
            .map(|i| Track {
                source: Source::Youtube,
                id: format!("yt-ref-000{i}"),
                title: format!("Remoto {i}"),
                artist: "Ola Lenta".into(),
                album: None,
                duration_ms: Some(200_001),
            })
            .collect();
        let command = |n: u32, at_ms, command| Input::Command {
            envelope: CommandEnvelope {
                version: CONTRACT_VERSION,
                session_id: SessionId::new("s1"),
                command_id: CommandId(format!("c{n}")),
                origin: Origin::Ui,
                base_revision: None,
                at_ms,
                command,
            },
        };
        let mut inputs = std::collections::VecDeque::from([
            command(
                1,
                player.now_ms,
                Command::SetContinuation { enabled: false },
            ),
            command(
                2,
                player.now_ms,
                Command::ReplaceQueue {
                    tracks,
                    start_index: 0,
                    position_ms: 0,
                    context: None,
                    play: true,
                },
            ),
        ]);
        let mut heard = Vec::new();
        for _ in 0..songs * 202 {
            while let Some(input) = inputs.pop_front() {
                let out = core.handle(input);
                for action in &out.actions {
                    if let Action::ReportListen { listen: l } = action {
                        let body = json!({"id":l.id,"started_at":l.started_at_ms / 1000,
                            "listened_seconds":l.listened_ms as f64 / 1000.0,
                            "track":{"source":"youtube","source_id":l.track.id,"title":l.track.title,
                                "artist":l.track.artist,"duration":l.duration_ms.unwrap() as f64 / 1000.0}});
                        heard.push((l.account.clone(), l.id.clone(), body));
                    }
                }
                inputs.extend(
                    player
                        .apply(&out.actions)
                        .into_iter()
                        .map(|envelope| Input::Player { envelope }),
                );
            }
            inputs.extend(
                player
                    .advance(1_000)
                    .into_iter()
                    .map(|envelope| Input::Player { envelope }),
            );
        }
        heard
    };

    let mut outbox: Outbox<Value> = Outbox::default();
    let mine = hear("s1/ana", 7, 3);
    assert_eq!(mine.len(), 3);
    let started = mine[0].2["started_at"].clone();
    for (account, id, body) in mine.into_iter().chain(hear("s1/bruno", 8, 1)) {
        outbox.keep(account, id, body).unwrap();
    }
    let (a, b) = (AccountKey::new("s1/ana"), AccountKey::new("s1/bruno"));
    let send = async |token: &str, body: Value| {
        let (status, answer) = post(&lab, token, body).await;
        let detail = answer["detail"].as_str().unwrap_or_default();
        Delivery::of(
            Some(status),
            detail == "event id already used with different content",
        )
    };

    // The server keeps the first play and its answer never arrives; then the app restarts.
    let first = outbox.next(&a).unwrap().clone();
    assert_eq!(send(&ana, first.event).await, Delivery::Confirmed);
    assert!(!outbox.settle(&a, &first.id, Delivery::of(None, false)));
    let saved = serde_json::to_string(&outbox).unwrap();
    let mut outbox: Outbox<Value> = serde_json::from_str(&saved).unwrap();

    // Bruno signs in on the device: only his play leaves.
    while let Some(w) = outbox.next(&b).cloned() {
        let answer = send(&bruno, w.event).await;
        assert!(outbox.settle(&b, &w.id, answer));
    }
    assert_eq!((outbox.waiting(&a), outbox.waiting(&b)), (3, 0));
    assert_eq!(week(&lab, &bruno).await["count"], 1);
    // An expired session keeps everything.
    let w = outbox.next(&a).unwrap().clone();
    let answer = send("no-session", w.event).await;
    assert!(!outbox.settle(&a, &w.id, answer));

    // Ana comes back: the repeated one is recognised and nobody's count is off.
    let mut sent = 0;
    while let Some(w) = outbox.next(&a).cloned() {
        let answer = send(&ana, w.event).await;
        assert!(outbox.settle(&a, &w.id, answer));
        sent += 1;
    }
    assert_eq!((sent, outbox.refused(&a)), (3, 0));
    let summary = week(&lab, &ana).await;
    assert_eq!(summary["count"], 3);
    assert_eq!(summary["seconds"], 303.0, "101 s of each: half of 200.001");
    assert_eq!(summary["recent"][2]["at"], started, "when it was heard");
    assert_eq!(week(&lab, &bruno).await["count"], 1);
}

/// A joint song of the library counts for the artists whose pages list it.
#[tokio::test]
async fn a_joint_song_of_the_library_counts_for_each_of_its_artists() {
    let lab = Lab::new(None).await;
    lab.song("s-1", 1, "Dos", "Faro Sur, Mar Roto").await;
    lab.song("s-2", 1, "Solo", "Mar Roto").await;
    let ana = lab.login("ana").await;
    let mut event = play(A, "navidrome", "s-1", "Dos", 100.0);
    event["track"]["artist"] = json!("Faro Sur, Mar Roto");
    assert_eq!(post(&lab, &ana, event).await.0, 202);
    let v = week(&lab, &ana).await;
    let names: Vec<&str> = v["artists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Faro Sur", "Mar Roto"], "{v}");
    assert_eq!((&v["count"], &v["distinct"]), (&json!(1), &json!(2)));
    assert_eq!(v["pending"], Value::Null);
}
