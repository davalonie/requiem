use super::*;
use crate::catalog::{self, Track};
use requiem_engine::{
    Artist, Blocks, Candidate, Kind, Profile, Related, Request, TrackRef, Via, select,
};
use requiem_store::schema::REQUIEM;
use serde_json::json;

const NOW: i64 = 1_796_126_400_000;
const DAY: i64 = 86_400_000;

fn store() -> (tempfile::NamedTempFile, Connection) {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut c = Connection::open(file.path()).unwrap();
    requiem_store::migrate::migrate(&mut c, &REQUIEM, file.path()).unwrap();
    c.execute_batch(
        "INSERT INTO accounts VALUES(1,'u-ana','ana','user','active',0,0),(2,'u-bruno','bruno','user','active',0,0)",
    )
    .unwrap();
    (file, c)
}

fn intern(c: &Connection, source: &str, id: &str, title: &str, artist: &str) -> (i64, i64) {
    let track: Track = serde_json::from_value(
        json!({"source":source,"source_id":id,"title":title,"artist":artist,"duration":200}),
    )
    .unwrap();
    catalog::intern(c, &track, 0).unwrap()
}

fn listen(c: &Connection, account: i64, n: u64, ids: (i64, i64), resolved: Option<i64>, at: i64) {
    c.execute(
        "INSERT INTO listens(account_id,event_id,track_id,report_id,played_at_ms,received_at_ms,
         listened_ms,content_hash,resolved_report_id) VALUES(?,?,?,?,?,0,200000,zeroblob(16),?)",
        rusqlite::params![
            account,
            u128::from(n).to_be_bytes().to_vec(),
            ids.0,
            ids.1,
            at,
            resolved
        ],
    )
    .unwrap();
}

fn candidate(source: &str, id: &str, title: &str, artist: &str) -> Candidate {
    Candidate {
        track: TrackRef {
            source: source.into(),
            id: id.into(),
        },
        title: title.into(),
        credit: artist.into(),
        artists: Vec::new(),
        recording: None,
        isrc: None,
        duration_ms: Some(200_000),
    }
}

#[test]
fn each_account_reads_only_its_own_history_and_marks() {
    let (_file, c) = store();
    // Ana heard a Navidrome song that the client reported loosely; Navidrome's description
    // (the resolved report) is what she knows.
    let loose = intern(&c, "navidrome", "s-a1", "brisa", "faro sur");
    let (_, resolved) = intern(&c, "navidrome", "s-a1", "Brisa", "Faro Sur");
    listen(&c, 1, 1, loose, Some(resolved), NOW - 3 * DAY);
    let remote = intern(&c, "youtube", "yt-ref-0001", "Remoto", "Ola Lenta");
    listen(&c, 2, 2, remote, None, NOW - DAY);
    c.execute(
        "INSERT INTO track_preferences VALUES(2,?,?,1,0,0)",
        rusqlite::params![remote.0, remote.1],
    )
    .unwrap();

    let ana = taste(&c, 1, NOW, &[]).unwrap();
    let bruno = taste(&c, 2, NOW, &[]).unwrap();
    assert_eq!((ana.listens, bruno.listens), (1, 1));
    assert!(ana.affinity(&Artist::named("Faro Sur")) > 0.0);
    assert_eq!(ana.affinity(&Artist::named("Ola Lenta")), 0.0);
    assert_eq!(bruno.affinity(&Artist::named("Faro Sur")), 0.0);

    // The same candidates: Bruno's favourite is known to him and new to Ana.
    let request = Request {
        seeds: vec![Artist::named("Ola Lenta"), Artist::named("Faro Sur")],
        seed_track: None,
        related: Vec::new(),
        candidates: vec![
            candidate("youtube", "yt-ref-0001", "Remoto", "Ola Lenta"),
            candidate("navidrome", "s-a1", "Brisa", "Faro Sur"),
        ],
        profile: Profile::Balanced,
        size: 2,
        exclude: Vec::new(),
        sources: vec!["navidrome".into(), "youtube".into()],
        blocks: Blocks::default(),
        session: Vec::new(),
        now_ms: NOW,
        seed: 1,
    };
    let kinds = |t: &Taste| -> Vec<(String, Kind)> {
        let mut picks: Vec<_> = select(&request, t)
            .picks
            .into_iter()
            .map(|p| (p.track.id, p.kind))
            .collect();
        picks.sort_by(|a, b| a.0.cmp(&b.0));
        picks
    };
    assert_eq!(
        kinds(&ana),
        [
            ("s-a1".into(), Kind::Known),
            ("yt-ref-0001".into(), Kind::New)
        ]
    );
    assert_eq!(
        kinds(&bruno),
        [
            ("s-a1".into(), Kind::New),
            ("yt-ref-0001".into(), Kind::Known)
        ]
    );
}

/// The history read and one selection over 100,000 listens:
/// `cargo test -p requiem-server --release recommend::tests::taste_at_scale -- --ignored --nocapture`
#[test]
#[ignore = "measurement; prints time and peak memory growth"]
fn taste_at_scale() {
    let (_file, mut c) = store();
    let tx = c.transaction().unwrap();
    let tracks: Vec<(i64, i64)> = (0..5_000)
        .map(|n| {
            intern(
                &tx,
                "youtube",
                &format!("v{n:05}"),
                &format!("Canción {n}"),
                &format!("Artista {}", n % 800),
            )
        })
        .collect();
    for n in 0..100_000u64 {
        let ids = tracks[(n * 7919 % 5_000) as usize];
        listen(
            &tx,
            1,
            n,
            ids,
            None,
            NOW - (n as i64) * 5 * 60_000 % (720 * DAY),
        );
    }
    tx.commit().unwrap();
    // As the server's connections (requiem-store `Config::page_cache_kib`).
    c.pragma_update(None, "cache_size", -8192).unwrap();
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
    let before = hwm();
    let mut times = Vec::new();
    let mut picks = 0;
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let t = taste(&c, 1, NOW, &[]).unwrap();
        let read = start.elapsed().as_secs_f64() * 1000.0;
        let request = Request {
            seeds: vec![Artist::named("Artista 7")],
            seed_track: None,
            related: (0..800)
                .map(|n| Related {
                    artist: Artist::named(&format!("Artista {n}")),
                    seed: 0,
                    via: Via::Similar,
                    score: 0.6,
                })
                .collect(),
            candidates: (0..500)
                .map(|n| {
                    candidate(
                        "youtube",
                        &format!("c{n}"),
                        &format!("Nueva {n}"),
                        &format!("Artista {}", n % 800),
                    )
                })
                .chain((0..500).map(|n| {
                    candidate(
                        "youtube",
                        &format!("v{n:05}"),
                        &format!("Canción {n}"),
                        &format!("Artista {}", n % 800),
                    )
                }))
                .collect(),
            profile: Profile::Balanced,
            size: 50,
            exclude: Vec::new(),
            sources: vec!["youtube".into()],
            blocks: Blocks::default(),
            session: Vec::new(),
            now_ms: NOW,
            seed: 7,
        };
        let start = std::time::Instant::now();
        picks = select(&request, &t).picks.len();
        times.push((read, start.elapsed().as_secs_f64() * 1000.0));
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!(
        "taste_at_scale: listens=100000 read_median_ms={:.1} select_ms={:.1} picks={picks} peak_growth_kb={}",
        times[2].0,
        times[2].1,
        hwm() - before
    );
}
