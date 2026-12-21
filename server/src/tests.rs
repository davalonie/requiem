use crate::{Config, Server, http::Clients};
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use requiem_providers::{HttpRequest, ProviderId, TransportError};
use requiem_store::{Store, now_ms};
use sha2::{Digest, Sha256};
use std::{fs, sync::Arc, time::Duration};
use tempfile::{TempDir, tempdir};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn config(dir: &TempDir) -> Config {
    Config {
        data: dir.path().join("db"),
        music: dir.path().to_owned(),
        web: dir.path().join("web"),
        public_origin: Some("https://music.example".into()),
        ..Config::default()
    }
}

async fn session(server: &Server) -> TestResult {
    let credential = server.access.fixture_credential();
    server
        .store
        .facts
        .write(move |c| {
            c.execute(
                "INSERT INTO accounts VALUES(1,'id-a','alice','user','active',0,0)",
                [],
            )?;
            for (token, expires) in [("valid", now_ms() + 60000), ("expired", 1)] {
                c.execute(
                    "INSERT INTO sessions VALUES(?1,1,?3,1,0,?2)",
                    (&Sha256::digest(token)[..], expires, &credential),
                )?;
            }
            Ok(())
        })?
        .await?;
    Ok(())
}

#[tokio::test]
async fn static_assets_and_request_limits() -> TestResult {
    let dir = tempdir()?;
    let cfg = config(&dir);
    fs::create_dir(&cfg.web)?;
    fs::write(cfg.web.join("index.html"), "<html></html>")?;
    fs::write(cfg.web.join("app.js"), "export {};")?;
    fs::write(cfg.web.join("core.wasm"), b"\0asm\x01\0\0\0")?;
    let server = Server::open(cfg.clone()).await?;
    for path in ["/", "/app.js", "/core.wasm"] {
        let r = server
            .router()
            .oneshot(Request::get(path).body(Body::empty())?)
            .await?;
        assert_eq!(r.status(), 200);
        assert_eq!(
            r.headers()[header::CACHE_CONTROL],
            "no-cache, no-store, must-revalidate"
        );
        assert_eq!(r.headers()[header::REFERRER_POLICY], "no-referrer");
        if path == "/" {
            assert!(
                r.headers()[header::CONTENT_SECURITY_POLICY]
                    .to_str()?
                    .contains("'wasm-unsafe-eval'")
            );
        }
        if path.ends_with("wasm") {
            assert_eq!(r.headers()[header::CONTENT_TYPE], "application/wasm");
        }
    }
    let r = server
        .router()
        .oneshot(
            Request::get("/api/stats")
                .header(header::CONTENT_LENGTH, "2000000")
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(r.status(), 413);
    assert_eq!(r.headers()[header::CACHE_CONTROL], "private, no-store");
    let r = server
        .router()
        .oneshot(Request::get("/../db/requiem.db").body(Body::empty())?)
        .await?;
    assert_eq!(r.status(), 404);
    drop(server);
    let mut invalid = cfg;
    invalid.web = dir.path().to_owned();
    assert!(Server::open(invalid).await.is_err());
    Ok(())
}

#[tokio::test]
async fn private_stats_check_session_origin_owner_and_capacity() -> TestResult {
    let dir = tempdir()?;
    let server = Server::open(config(&dir)).await?;
    session(&server).await?;
    let stats = || Request::get("/api/stats?session=ignored");
    let cookie = || stats().header(header::COOKIE, "music_session=valid");
    let authenticated = || stats().header("x-session-id", "valid");
    for (req, status, code) in [
        (stats(), 401, "sessionExpired"),
        (
            stats().header("x-session-id", "expired"),
            401,
            "sessionExpired",
        ),
        (cookie(), 403, "wrongSession"),
        (
            cookie()
                .header("x-music-client", "web")
                .header("origin", "https://other.example"),
            403,
            "wrongSession",
        ),
        (
            authenticated().header("x-music-owner", "different"),
            409,
            "accountChanged",
        ),
    ] {
        let r = server.router().oneshot(req.body(Body::empty())?).await?;
        assert_eq!(r.status(), status);
        let bytes = r.into_body().collect().await?.to_bytes();
        let data: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert_eq!(data, serde_json::json!({"code":code,"retryable":false}));
    }
    let permit = server.blocking.acquire_many(2).await?;
    let r = server
        .router()
        .oneshot(authenticated().body(Body::empty())?)
        .await?;
    assert_eq!(r.status(), 503);
    assert_eq!(r.headers()[header::RETRY_AFTER], "1");
    drop(permit);
    let req = cookie()
        .header("x-music-client", "web")
        .header("origin", "https://music.example");
    let r = server.router().oneshot(req.body(Body::empty())?).await?;
    assert_eq!(r.status(), 200);
    let data: serde_json::Value =
        serde_json::from_slice(&r.into_body().collect().await?.to_bytes())?;
    for k in ["ram", "disk", "cpu_percent", "cgroup"] {
        assert!(data.get(k).is_some());
    }
    let running = tokio::spawn(
        server
            .router()
            .oneshot(authenticated().body(Body::empty())?),
    );
    wait_for_sample(&server).await?;
    server
        .store
        .facts
        .write(|c| Ok(c.execute("delete from sessions", [])?))?
        .await?;
    assert_eq!(running.await??.status(), 401);
    Ok(())
}

async fn wait_for_sample(server: &Server) -> TestResult {
    timeout(Duration::from_secs(3), async {
        while server.blocking.available_permits() == 2 {
            sleep(Duration::from_millis(2)).await
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn recovery_waits_for_activation() -> TestResult {
    let dir = tempdir()?;
    let cfg = config(&dir);
    let store = Store::open(&cfg.data, cfg.storage.clone())?;
    store.facts.write(|c|Ok(c.execute_batch("
        INSERT INTO accounts VALUES(1,'a','alice','user','active',0,0);
        INSERT INTO jobs VALUES(1,zeroblob(16),1,'download','running',1,1,NULL,NULL,0);
        INSERT INTO migration_issues(source_file,source_table,owner_form,row,reason) VALUES ('old','tracks','unknown','{}','owner');")?))?.await?;
    drop(store);
    assert!(Server::open(cfg.clone()).await.is_err());
    let store = Store::open(&cfg.data, cfg.storage.clone())?;
    store
        .facts
        .write(|c| {
            assert_eq!(
                c.query_row("SELECT state FROM jobs", [], |row| row.get::<_, String>(0))?,
                "running"
            );
            Ok(c.execute(
                "update migration_issues set resolved_at_ms=1,resolution='attached'",
                [],
            )?)
        })?
        .await?;
    drop(store);
    let server = Server::open(cfg.clone()).await?;
    #[cfg(unix)]
    assert!(Server::open(cfg).await.is_err());
    let state = server
        .store
        .facts
        .read(|c| Ok(c.query_row("SELECT state FROM jobs", [], |row| row.get::<_, String>(0))?))?
        .await?;
    assert_eq!(state, "error");
    Ok(())
}

#[tokio::test]
async fn two_lifecycles_disconnect_then_stop_with_inflight_request() -> TestResult {
    let dir = tempdir()?;
    let cfg = config(&dir);
    for pass in 0..2 {
        let server = Server::open(cfg.clone()).await?;
        if pass == 0 {
            session(&server).await?;
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let stop = CancellationToken::new();
        let worker = tokio::spawn(server.clone().run(listener, stop.clone().cancelled_owned()));
        let mut connection = TcpStream::connect(addr).await?;
        connection.write_all(b"GET /api/stats HTTP/1.1\r\nHost: localhost\r\nX-Session-Id: valid\r\nConnection: close\r\n\r\n").await?;
        wait_for_sample(&server).await?;
        if pass == 0 {
            drop(connection);
            let r = reqwest::Client::builder()
                .no_proxy()
                .build()?
                .get(format!("http://{addr}/health"))
                .send()
                .await?;
            assert_eq!(r.status(), StatusCode::OK);
            assert_eq!(r.text().await?, r#"{"status":"ok"}"#);
            stop.cancel();
        } else {
            stop.cancel();
            let mut answer = String::new();
            timeout(
                Duration::from_secs(2),
                connection.read_to_string(&mut answer),
            )
            .await??;
            assert!(answer.starts_with("HTTP/1.1 503"));
            assert!(!answer.contains("valid"));
        }
        timeout(Duration::from_secs(3), worker).await???;
        assert_eq!(server.blocking.available_permits(), 2);
        assert_eq!(Arc::strong_count(&server), 1);
    }
    Ok(())
}

#[tokio::test]
async fn outbound_boundaries_timeout_cancel_redirect_and_size() -> TestResult {
    let l = TcpListener::bind("127.0.0.1:0").await?;
    let stop = CancellationToken::new();
    let clients = Clients::new(&format!("http://{}", l.local_addr()?), stop.clone())?;
    let wait = Duration::from_secs(2);
    let denied = Err(TransportError::Unreachable);
    assert_eq!(
        clients.library_get("https://other.example/", wait).await,
        denied
    );
    let r = HttpRequest {
        provider: ProviderId::MusicBrainz,
        url: "https://musicbrainz.org/".into(),
        headers: vec![("Authorization".into(), "ignored".into())],
    };
    assert_eq!(clients.catalogue_get(&r, wait).await, denied);
    for reply in [
        "302 Found\r\nLocation: https://other.example/",
        "200 OK\r\nContent-Length: 5000000",
    ] {
        let send = async {
            let (mut socket, _) = l.accept().await.unwrap();
            let mut data = [0u8; 1024];
            assert!(socket.read(&mut data).await.unwrap() > 0);
            socket
                .write_all(format!("HTTP/1.1 {reply}\r\nConnection: close\r\n\r\n").as_bytes())
                .await
                .unwrap();
        };
        let (res, ()) = timeout(wait, async {
            tokio::join!(clients.library_get("/stats", wait), send)
        })
        .await?;
        assert_eq!(res, denied);
    }
    assert_eq!(
        clients
            .library_get("/slow", Duration::from_millis(50))
            .await,
        Err(TransportError::TimedOut)
    );
    let _expired = timeout(wait, l.accept()).await??;
    let cancel = async {
        let _active = l.accept().await.unwrap();
        stop.cancel();
    };
    let (res, ()) = timeout(wait, async {
        tokio::join!(clients.library_get("/slow", wait), cancel)
    })
    .await?;
    assert_eq!(res, Err(TransportError::Cancelled));
    Ok(())
}
