//! The supervisor against the real helper script with test operations (`fake_ops.py`): a fake
//! clock for the idle time, slow and crashing operations, a stop racing a new request and two
//! accounts. Needs `python3` (or REQUIEM_TEST_PYTHON).

use super::streams::{From, PAUSE, Refusal, Streams};
use super::*;
use std::path::Path;

struct FakeClock {
    base: Instant,
    offset: Mutex<Duration>,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            offset: Mutex::default(),
        })
    }
    fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap() += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.base + *self.offset.lock().unwrap()
    }
}

pub(crate) fn config(mode: Mode, temp: &Path) -> Config {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("helper");
    Config {
        python: std::env::var("REQUIEM_TEST_PYTHON")
            .unwrap_or_else(|_| "python3".into())
            .into(),
        script: dir.join("requiem_helper.py"),
        env: vec![
            ("REQUIEM_HELPER_EXTRA".into(), "fake_ops".into()),
            ("REQUIEM_HELPER_FAKE_RESOLVE".into(), "1".into()),
        ],
        mode,
        idle: Duration::from_secs(60),
        workers: 3,
        per_account: 2,
        downloads: 3,
        downloads_per_account: 2,
        queue: 16,
        temp_root: temp.to_owned(),
        start_timeout: Duration::from_secs(20),
        stop_grace: Duration::from_secs(5),
    }
}

const LONG: Duration = Duration::from_secs(20);

async fn echo(helper: &Arc<Helper>, account: i64) -> Result<Value, Failure> {
    helper
        .call(
            account,
            Priority::Playback,
            "echo",
            json!({"n": account}),
            LONG,
            None,
        )
        .await
}

fn sleep_args(ms: u64, tag: &str) -> Value {
    json!({"ms": ms, "tag": tag})
}

/// Whether a process still exists (and is not a zombie waiting for its parent).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|s| !s.split(") ").nth(1).unwrap_or("").starts_with('Z'))
        .unwrap_or(false)
}

fn folders(temp: &Path) -> usize {
    std::fs::read_dir(temp).map(|d| d.count()).unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_first_requests_start_one_helper() {
    let temp = tempfile::tempdir().unwrap();
    let helper = Helper::new(config(Mode::Idle, temp.path()), Arc::new(RealClock));
    let calls = (0..8).map(|n| {
        let helper = helper.clone();
        tokio::spawn(async move { echo(&helper, n % 3).await })
    });
    for call in calls {
        assert!(call.await.unwrap().is_ok());
    }
    assert_eq!(helper.status().await.starts, 1);
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_stops_after_the_idle_time_and_leaves_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Idle, temp.path()), clock.clone());
    let file = helper
        .call(1, Priority::Import, "tempfile", json!({}), LONG, None)
        .await
        .unwrap();
    let pid = helper.status().await.pid.unwrap();
    assert!(Path::new(file["path"].as_str().unwrap()).exists());
    clock.advance(Duration::from_secs(59));
    helper.check_idle().await;
    assert!(helper.status().await.running, "59 s is not idle yet");
    clock.advance(Duration::from_secs(2));
    helper.check_idle().await;
    let status = helper.status().await;
    assert!(!status.running);
    assert!(!alive(pid), "no Python left");
    assert_eq!(folders(temp.path()), 0, "its temporary folder is gone");
    // Results stay with Rust; the next request starts a new helper.
    assert!(echo(&helper, 1).await.is_ok());
    assert_eq!(helper.status().await.starts, 2);
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_download_is_not_stopped_by_the_timer() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Idle, temp.path()), clock.clone());
    let slow = {
        let helper = helper.clone();
        tokio::spawn(async move {
            helper
                .call(
                    1,
                    Priority::Import,
                    "sleep",
                    sleep_args(600, "download"),
                    LONG,
                    None,
                )
                .await
        })
    };
    while helper.status().await.active == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    clock.advance(Duration::from_secs(600));
    helper.check_idle().await;
    assert!(helper.status().await.running);
    assert_eq!(slow.await.unwrap().unwrap()["tag"], "download");
    // The idle time counts from the end of that download.
    clock.advance(Duration::from_secs(30));
    helper.check_idle().await;
    assert!(helper.status().await.running);
    clock.advance(Duration::from_secs(31));
    helper.check_idle().await;
    assert!(!helper.status().await.running);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ondemand_stops_when_nothing_runs_and_persistent_never() {
    let temp = tempfile::tempdir().unwrap();
    let helper = Helper::new(config(Mode::OnDemand, temp.path()), Arc::new(RealClock));
    echo(&helper, 1).await.unwrap();
    for _ in 0..200 {
        if !helper.status().await.running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!helper.status().await.running);

    let clock = FakeClock::new();
    let persistent = Helper::new(config(Mode::Persistent, temp.path()), clock.clone());
    persistent.keep_running().await;
    assert!(persistent.status().await.running);
    clock.advance(Duration::from_secs(3600));
    persistent.check_idle().await;
    assert!(persistent.status().await.running);
    persistent.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_fails_pending_work_and_reaps_children_and_files() {
    let temp = tempfile::tempdir().unwrap();
    let helper = Helper::new(config(Mode::Idle, temp.path()), Arc::new(RealClock));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let child = {
        let helper = helper.clone();
        tokio::spawn(async move {
            helper
                .call(1, Priority::Import, "child", json!({}), LONG, Some(tx))
                .await
        })
    };
    let grandchild = rx.recv().await.unwrap()["child"].as_u64().unwrap() as u32;
    assert!(alive(grandchild));
    helper
        .call(2, Priority::Playback, "tempfile", json!({}), LONG, None)
        .await
        .unwrap();
    let crash = helper
        .call(2, Priority::Playback, "crash", json!({}), LONG, None)
        .await;
    assert_eq!(crash, Err(Failure::Crashed));
    assert_eq!(child.await.unwrap(), Err(Failure::Crashed));
    for _ in 0..200 {
        if !helper.status().await.running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // SIGKILL is delivered asynchronously: give the kernel a moment.
    for _ in 0..200 {
        if !alive(grandchild) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !alive(grandchild),
        "ffmpeg-like children go with the helper"
    );
    assert_eq!(folders(temp.path()), 0);
    assert!(Failure::Crashed.retryable());
    assert!(
        echo(&helper, 1).await.is_ok(),
        "the next request starts again"
    );
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeated_crashes_pause_new_starts() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Idle, temp.path()), clock.clone());
    for _ in 0..3 {
        let crash = helper
            .call(1, Priority::Playback, "crash", json!({}), LONG, None)
            .await;
        assert_eq!(crash, Err(Failure::Crashed));
        while helper.status().await.running {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    assert!(matches!(
        echo(&helper, 1).await,
        Err(Failure::Unavailable(_))
    ));
    clock.advance(CRASH_PAUSE + Duration::from_secs(1));
    assert!(echo(&helper, 1).await.is_ok());
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_during_a_stop_starts_a_new_helper() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Idle, temp.path()), clock.clone());
    echo(&helper, 1).await.unwrap();
    let first = helper.status().await.pid.unwrap();
    clock.advance(Duration::from_secs(61));
    let (_, answer) = tokio::join!(helper.check_idle(), echo(&helper, 2));
    assert_eq!(answer.unwrap()["n"], 2);
    let status = helper.status().await;
    assert!(status.running && status.pid != Some(first));
    assert_eq!(status.starts, 2);
    assert!(!alive(first));
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playback_goes_first_and_accounts_share_the_workers() {
    let temp = tempfile::tempdir().unwrap();
    let mut cfg = config(Mode::Idle, temp.path());
    cfg.workers = 1;
    cfg.per_account = 1;
    cfg.queue = 3;
    let helper = Helper::new(cfg, Arc::new(RealClock));
    echo(&helper, 9).await.unwrap(); // started: later timings are the queue's alone
    let order = Arc::new(Mutex::new(Vec::new()));
    let run = |account: i64, priority: Priority, ms: u64, tag: &'static str| {
        let (helper, order) = (helper.clone(), order.clone());
        tokio::spawn(async move {
            let r = helper
                .call(account, priority, "sleep", sleep_args(ms, tag), LONG, None)
                .await;
            order.lock().unwrap().push(tag);
            r
        })
    };
    let busy = run(1, Priority::Import, 300, "first");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let import = run(2, Priority::Import, 10, "import");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let prefetch = run(3, Priority::Prefetch, 10, "prefetch");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let playback = run(4, Priority::Playback, 10, "playback");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        helper
            .call(5, Priority::Playback, "echo", json!({}), LONG, None)
            .await,
        Err(Failure::Busy),
        "the queue holds three"
    );
    for task in [busy, import, prefetch, playback] {
        task.await.unwrap().unwrap();
    }
    assert_eq!(
        *order.lock().unwrap(),
        ["first", "playback", "prefetch", "import"]
    );

    // Two accounts and two workers, one running per account: Bruno does not wait behind Ana.
    let mut cfg = config(Mode::Idle, temp.path());
    cfg.workers = 2;
    cfg.per_account = 1;
    let shared = Helper::new(cfg, Arc::new(RealClock));
    echo(&shared, 9).await.unwrap();
    let order = Arc::new(Mutex::new(Vec::new()));
    let run = |account: i64, ms: u64, tag: &'static str| {
        let (helper, order) = (shared.clone(), order.clone());
        tokio::spawn(async move {
            helper
                .call(
                    account,
                    Priority::Import,
                    "sleep",
                    sleep_args(ms, tag),
                    LONG,
                    None,
                )
                .await
                .unwrap();
            order.lock().unwrap().push(tag);
        })
    };
    let a1 = run(1, 200, "ana-1");
    tokio::time::sleep(Duration::from_millis(30)).await;
    let a2 = run(1, 200, "ana-2");
    tokio::time::sleep(Duration::from_millis(30)).await;
    let b1 = run(2, 50, "bruno-1");
    for t in [a1, a2, b1] {
        t.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), ["bruno-1", "ana-1", "ana-2"]);
    helper.stop().await;
    shared.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deadlines_and_dropped_callers_cancel_the_operation() {
    let temp = tempfile::tempdir().unwrap();
    let helper = Helper::new(config(Mode::Idle, temp.path()), Arc::new(RealClock));
    let late = helper
        .call(
            1,
            Priority::Playback,
            "sleep",
            sleep_args(5_000, "late"),
            Duration::from_millis(200),
            None,
        )
        .await;
    assert_eq!(late, Err(Failure::TimedOut));
    let dropped = {
        let helper = helper.clone();
        tokio::spawn(async move {
            helper
                .call(
                    1,
                    Priority::Playback,
                    "sleep",
                    sleep_args(5_000, "gone"),
                    LONG,
                    None,
                )
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    dropped.abort();
    let _ = dropped.await;
    assert_eq!(helper.status().await.active, 0);
    // Both were cancelled in the helper: its three workers are free at once.
    let start = std::time::Instant::now();
    let answers = futures_util::future::join_all((0..3).map(|n| echo(&helper, n))).await;
    assert!(answers.iter().all(Result::is_ok));
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    let remote = helper
        .call(1, Priority::Playback, "fail", json!({}), LONG, None)
        .await;
    assert!(
        matches!(
            &remote,
            Err(Failure::Remote {
                retryable: true,
                ..
            })
        ),
        "{remote:?}"
    );
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resolved_urls_outlive_the_helper_and_are_resolved_once() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Idle, temp.path()), clock.clone());
    let streams = Arc::new(Streams::new(2, clock.clone()));
    let resolves = (0..6).map(|n| {
        let (helper, streams) = (helper.clone(), streams.clone());
        tokio::spawn(async move {
            streams
                .resolve(&helper, n % 2, Priority::Playback, "abcdefghijk")
                .await
        })
    });
    let mut urls = Vec::new();
    for r in resolves {
        urls.push(r.await.unwrap().unwrap().url.clone());
    }
    assert!(urls.iter().all(|u| u == &urls[0]));
    assert!(
        urls[0].ends_with("&n=1"),
        "one resolution for six requests: {}",
        urls[0]
    );
    clock.advance(Duration::from_secs(61));
    helper.check_idle().await;
    assert!(!helper.status().await.running);
    let again = streams
        .resolve(&helper, 1, Priority::Playback, "abcdefghijk")
        .await
        .unwrap();
    assert_eq!(again.url, urls[0]);
    assert!(
        !helper.status().await.running,
        "served by Rust without a helper"
    );
    for video in ["bbbbbbbbbbb", "ccccccccccc"] {
        streams
            .resolve(&helper, 1, Priority::Prefetch, video)
            .await
            .unwrap();
    }
    assert_eq!(streams.len(), 2, "bounded");
    streams.forget("ccccccccccc");
    assert_eq!(streams.len(), 1);
    helper.stop().await;
}

/// Cold start, memory and release of the real helper, with yt-dlp loaded:
/// `REQUIEM_TEST_PYTHON=.venv/bin/python cargo test -p requiem-server helper::tests::measure -- --ignored --nocapture`
/// With REQUIEM_HELPER_LAB_VIDEO set it also resolves that video once (network).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "measurement; prints times and memory"]
async fn measure() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let mut cfg = config(Mode::Idle, temp.path());
    cfg.env.retain(|(k, _)| k != "REQUIEM_HELPER_FAKE_RESOLVE"); // the real yt-dlp
    let helper = Helper::new(cfg, clock.clone());
    let start = std::time::Instant::now();
    let version = helper
        .call(1, Priority::Playback, "version", json!({}), LONG, None)
        .await
        .unwrap();
    let cold = start.elapsed();
    let start = std::time::Instant::now();
    helper
        .call(1, Priority::Playback, "echo", json!({}), LONG, None)
        .await
        .unwrap();
    let warm = start.elapsed();
    let idle_peak = helper
        .call(1, Priority::Playback, "peak", json!({}), LONG, None)
        .await
        .unwrap();
    let mut resolved = Value::Null;
    if let Ok(video) = std::env::var("REQUIEM_HELPER_LAB_VIDEO") {
        let streams = Streams::new(4, clock.clone());
        let start = std::time::Instant::now();
        let r = streams
            .resolve(&helper, 1, Priority::Playback, &video)
            .await;
        let first = start.elapsed();
        let start = std::time::Instant::now();
        let r2 = streams
            .resolve(&helper, 1, Priority::Playback, &video)
            .await;
        resolved = json!({"ok": r.is_ok(), "firstMs": first.as_millis(), "cachedUs": start.elapsed().as_micros(),
            "same": r.ok().map(|a| a.url.len()) == r2.ok().map(|b| b.url.len())});
    }
    let peak = helper
        .call(1, Priority::Playback, "peak", json!({}), LONG, None)
        .await
        .unwrap();
    let pid = helper.status().await.pid.unwrap();
    clock.advance(Duration::from_secs(61));
    let start = std::time::Instant::now();
    helper.check_idle().await;
    println!(
        "{}",
        json!({"version": version, "coldStartMs": cold.as_millis(), "warmCallMs": warm.as_secs_f64() * 1000.0,
            "peakKbBeforeResolve": idle_peak["kb"], "peakKb": peak["kb"], "resolve": resolved,
            "stopMs": start.elapsed().as_millis(), "pythonLeft": alive(pid), "foldersLeft": folders(temp.path())})
    );
}

/// #82 on the real provider: the first search with the helper stopped (Python start included),
/// warm searches, a search dropped by its caller, and the helper's memory afterwards.
/// `REQUIEM_TEST_PYTHON=.venv/bin/python cargo test -p requiem-server --lib
/// helper::tests::measure_search -- --ignored --nocapture`. Reads YouTube Music.
#[tokio::test]
#[ignore = "network and the backend's Python"]
async fn measure_search() {
    let temp = tempfile::tempdir().unwrap();
    let mut cfg = config(Mode::Idle, temp.path());
    cfg.env.retain(|(k, _)| k != "REQUIEM_HELPER_FAKE_RESOLVE");
    let helper = Helper::new(cfg, FakeClock::new());
    let search = |query: &str| {
        let helper = helper.clone();
        let args = json!({"query": query, "limit": 10, "source": "youtube_music"});
        async move {
            helper
                .call(1, Priority::Browse, "search", args, LONG, None)
                .await
        }
    };
    let start = std::time::Instant::now();
    let first = search("Nach Urbanologia").await.unwrap();
    let cold = start.elapsed();
    let mut warm = Vec::new();
    for query in [
        "Rosalía Malamente",
        "Kase.O",
        "Nirvana",
        "Stromae",
        "Delaossa",
    ] {
        let start = std::time::Instant::now();
        search(query).await.unwrap();
        warm.push(start.elapsed().as_millis());
    }
    warm.sort();
    // A person typing on: the caller goes away 50 ms in; the next search still answers.
    let dropped = tokio::time::timeout(Duration::from_millis(50), search("Hard GZ")).await;
    let start = std::time::Instant::now();
    let after = search("C. Tangana").await;
    let after_ms = start.elapsed().as_millis();
    let peak = helper
        .call(1, Priority::Playback, "peak", json!({}), LONG, None)
        .await
        .unwrap();
    println!(
        "{}",
        json!({"coldFirstResultMs": cold.as_millis(), "firstCount": first.as_array().map(Vec::len),
            "warmMs": warm, "droppedFinished": dropped.is_ok(), "afterDropOk": after.is_ok(),
            "afterDropMs": after_ms, "peakKb": peak["kb"], "starts": helper.status().await.starts})
    );
    helper.stop().await;
}

/// #83 on the real provider: batches of 1, 3, 5 and 10 locations, the first at playback
/// priority and the rest behind it, with the helper already started. Each batch uses videos no
/// earlier batch resolved. `REQUIEM_HELPER_LAB_VIDEOS` holds at least 19 ids, comma-separated.
/// Prints when the first location and the whole batch were ready. Reads YouTube.
#[tokio::test]
#[ignore = "network and the backend's Python"]
async fn measure_batches() {
    let videos: Vec<String> = std::env::var("REQUIEM_HELPER_LAB_VIDEOS")
        .unwrap()
        .split(',')
        .map(str::to_owned)
        .collect();
    assert!(videos.len() >= 19);
    let temp = tempfile::tempdir().unwrap();
    let mut cfg = config(Mode::Idle, temp.path());
    cfg.env.retain(|(k, _)| k != "REQUIEM_HELPER_FAKE_RESOLVE");
    let workers = std::env::var("REQUIEM_HELPER_LAB_WORKERS")
        .ok()
        .and_then(|w| w.parse().ok())
        .unwrap_or(3);
    cfg.workers = workers;
    cfg.per_account = 16;
    let helper = Helper::new(cfg, FakeClock::new());
    let warm = std::time::Instant::now();
    helper
        .call(1, Priority::Playback, "version", json!({}), LONG, None)
        .await
        .unwrap();
    let start_ms = warm.elapsed().as_millis();
    let mut rows = Vec::new();
    let mut next = 0;
    for size in [1usize, 3, 5, 10] {
        let batch = &videos[next..next + size];
        next += size;
        let streams = Arc::new(Streams::new(64, Arc::new(RealClock)));
        let started = std::time::Instant::now();
        let calls = batch.iter().enumerate().map(|(i, video)| {
            let (helper, streams, video) = (helper.clone(), streams.clone(), video.clone());
            let priority = if i == 0 {
                Priority::Playback
            } else {
                Priority::Prefetch
            };
            tokio::spawn(async move {
                let ok = streams.resolve(&helper, 1, priority, &video).await.is_ok();
                (i, ok, started.elapsed().as_millis())
            })
        });
        let done: Vec<(usize, bool, u128)> = futures_util::future::join_all(calls)
            .await
            .into_iter()
            .map(Result::unwrap)
            .collect();
        let first = done.iter().find(|d| d.0 == 0).unwrap().2;
        let all = done.iter().map(|d| d.2).max().unwrap();
        let ok = done.iter().filter(|d| d.1).count();
        rows.push(json!({"size": size, "firstMs": first, "allMs": all, "ok": ok}));
    }
    let peak = helper
        .call(1, Priority::Playback, "peak", json!({}), LONG, None)
        .await
        .unwrap();
    println!(
        "{}",
        json!({"workers": workers, "startMs": start_ms, "batches": rows, "peakKb": peak["kb"]})
    );
    helper.stop().await;
}

/// How many resolutions the helper has made.
async fn resolved(helper: &Arc<Helper>) -> u64 {
    let answer = helper
        .call(9, Priority::Playback, "resolves", json!({}), LONG, None)
        .await
        .unwrap();
    answer["n"].as_u64().unwrap()
}

#[tokio::test]
async fn how_long_each_refusal_is_believed() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Persistent, temp.path()), FakeClock::new());
    let streams = Streams::new(8, clock.clone());
    let ask = async |video: &str| {
        let refusal = streams
            .resolve(&helper, 1, Priority::Playback, video)
            .await
            .unwrap_err();
        (refusal.failure.cause(), refusal.from)
    };
    // Gone: ten minutes. Something nobody has a name for: one. A bad moment: not at all.
    for (video, cause, seconds) in [
        ("gonegonegon", Cause::Unavailable, 600),
        ("oddoddoddod", Cause::Unknown, 60),
    ] {
        let before = resolved(&helper).await;
        assert_eq!(ask(video).await, (cause, From::Extraction));
        for _ in 0..4 {
            assert_eq!(ask(video).await, (cause, From::Remembered));
        }
        assert!(streams.gone(video));
        clock.advance(Duration::from_secs(seconds - 1));
        assert_eq!(ask(video).await, (cause, From::Remembered));
        assert_eq!(resolved(&helper).await, before + 1);
        clock.advance(Duration::from_secs(1));
        assert!(!streams.gone(video));
        assert_eq!(ask(video).await, (cause, From::Extraction));
        assert_eq!(resolved(&helper).await, before + 2);
    }
    let before = resolved(&helper).await;
    for _ in 0..2 {
        assert_eq!(
            ask("badbadbadba").await,
            (Cause::Temporary, From::Extraction)
        );
        assert!(!streams.gone("badbadbadba"));
    }
    assert_eq!(resolved(&helper).await, before + 2);
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_is_shared_with_those_already_waiting() {
    let temp = tempfile::tempdir().unwrap();
    let helper = Helper::new(config(Mode::Persistent, temp.path()), FakeClock::new());
    let streams = Arc::new(Streams::new(8, FakeClock::new()));
    let before = resolved(&helper).await;
    let calls = (0..10).map(|n| {
        let (helper, streams) = (helper.clone(), streams.clone());
        tokio::spawn(async move {
            streams
                .resolve(&helper, n % 3, Priority::Playback, "badslowbads")
                .await
                .unwrap_err()
        })
    });
    let answers: Vec<Refusal> = futures_util::future::join_all(calls)
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(resolved(&helper).await, before + 1);
    assert!(
        answers
            .iter()
            .all(|a| a.failure.cause() == Cause::Temporary)
    );
    let by = |from| answers.iter().filter(|a| a.from == from).count();
    assert_eq!((by(From::Extraction), by(From::Shared)), (1, 9));
    helper.stop().await;
}

#[tokio::test]
async fn a_limit_stops_every_extraction_for_a_minute() {
    let temp = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let helper = Helper::new(config(Mode::Persistent, temp.path()), FakeClock::new());
    let streams = Streams::new(8, clock.clone());
    let ask = async |video: &str| streams.resolve(&helper, 1, Priority::Playback, video).await;
    let known = ask("aaaaaaaaaaa").await.unwrap();
    ask("gonegonegon").await.unwrap_err();
    let limit = ask("limitlimitl").await.unwrap_err();
    assert_eq!(limit.failure.cause(), Cause::Limited);
    assert_eq!(limit.wait, Some(PAUSE));
    let before = resolved(&helper).await;
    clock.advance(Duration::from_secs(20));
    let paused = ask("bbbbbbbbbbb").await.unwrap_err();
    assert_eq!(
        (paused.failure.cause(), paused.from),
        (Cause::Limited, From::Paused)
    );
    assert_eq!(paused.wait, Some(Duration::from_secs(40)));
    // What was already known does not change: what plays goes on, what is gone stays so.
    assert_eq!(ask("aaaaaaaaaaa").await.unwrap().url, known.url);
    let gone = ask("gonegonegon").await.unwrap_err();
    assert_eq!(gone.failure.cause(), Cause::Unavailable);
    assert_eq!(resolved(&helper).await, before);
    clock.advance(Duration::from_secs(40));
    assert!(ask("bbbbbbbbbbb").await.is_ok());
    assert_eq!(resolved(&helper).await, before + 1);
    helper.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persons_downloads_never_hold_up_their_searches() {
    // Measured before the lanes (#85): an import's two downloads held both of the person's
    // places, so its searches, and their playback, waited for a download to end.
    let temp = tempfile::tempdir().unwrap();
    let mut cfg = config(Mode::Idle, temp.path());
    cfg.env
        .push(("REQUIEM_HELPER_FAKE_DOWNLOAD".into(), "1".into()));
    let helper = Helper::new(cfg, Arc::new(RealClock));
    echo(&helper, 1).await.unwrap();
    let download = |name: &'static str| {
        let helper = helper.clone();
        let dir = temp.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        tokio::spawn(async move {
            let begin = Instant::now();
            let args = json!({"videoId": format!("slow-{name}"), "dir": dir});
            let r = helper
                .call(1, Priority::Import, "download", args, LONG, None)
                .await;
            (r.map(|_| ()), begin.elapsed())
        })
    };
    let (first, second) = (download("a"), download("b"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let third = download("c");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let begin = Instant::now();
    echo(&helper, 1).await.unwrap();
    assert!(
        begin.elapsed() < Duration::from_secs(2),
        "a short operation waited {:?} behind downloads",
        begin.elapsed()
    );
    let (one, two, three) = (
        first.await.unwrap(),
        second.await.unwrap(),
        third.await.unwrap(),
    );
    assert!(
        one.0.is_ok() && two.0.is_ok() && three.0.is_ok(),
        "{one:?} {two:?} {three:?}"
    );
    assert!(
        three.1 > Duration::from_secs(8),
        "two downloads per person: the third waits for one ({:?})",
        three.1
    );
    helper.stop().await;
}
