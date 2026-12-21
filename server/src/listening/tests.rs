use super::*;
use requiem_store::schema::REQUIEM;
use rusqlite::Connection;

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

fn history(plays: &[(i64, &str, &str, &str, i64)]) -> Connection {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut c = Connection::open(file.path()).unwrap();
    requiem_store::migrate::migrate(&mut c, &REQUIEM, file.path()).unwrap();
    c.execute_batch("INSERT INTO accounts VALUES(1,'u-ana','ana','user','active',0,0),(2,'u-bruno','bruno','user','active',0,0)")
        .unwrap();
    for (n, (at, title, artist, album, seconds)) in plays.iter().enumerate() {
        let track: Track =
            serde_json::from_value(json!({"source":"youtube","source_id":title.bytes().map(|b| format!("{b:02x}")).collect::<String>(),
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
    c
}

#[test]
fn days_start_at_the_listeners_midnight() {
    // 2026-11-30 22:30 UTC is 23:30 in Madrid: the same day in both.
    let late = 1_796_077_800;
    let c = history(&[(late, "Bajamar", "Lúa Norte", "Mareas", 200)]);
    let madrid = build(&c, 1, Period::Week, NOW * 1000, &zone("Europe/Madrid")).unwrap();
    let utc = build(&c, 1, Period::Week, NOW * 1000, &zone("")).unwrap();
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
        day(&build(&c, 1, Period::Week, NOW * 1000, &zone("Europe/Madrid")).unwrap()),
        "2026-12-01"
    );
    assert_eq!(
        day(&build(&c, 1, Period::Week, NOW * 1000, &zone("UTC")).unwrap()),
        "2026-11-30"
    );
    let series =
        build(&c, 1, Period::Week, NOW * 1000, &zone("Nowhere/Unknown")).unwrap()["series"].clone();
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
    let month = build(&c, 1, Period::Month, now * 1000, &zone("Europe/Madrid")).unwrap();
    let dates: Vec<&str> = month["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["date"].as_str().unwrap())
        .collect();
    assert_eq!(dates.len(), 30);
    assert_eq!((dates[0], dates[29]), ("2026-10-12", "2026-11-10"));
    assert_eq!(month["count"], 2);
    let year = build(&c, 1, Period::Year, now * 1000, &zone("Europe/Madrid")).unwrap();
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
    let v = build(&c, 1, Period::Week, NOW * 1000, &zone("UTC")).unwrap();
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
    let other = build(&c, 2, Period::Always, NOW * 1000, &zone("UTC")).unwrap();
    assert_eq!(
        (
            other["count"].clone(),
            other["series"].as_array().unwrap().len()
        ),
        (json!(0), 1)
    );
}
