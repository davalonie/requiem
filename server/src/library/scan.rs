//! Navidrome scans (#78): the scan asked for in Ajustes, and targeted scans after a save or a
//! removal, waiting for the change to be visible instead of sleeping and hoping.
use super::*;
use std::{
    future::Future,
    path::Path,
    time::{Duration, Instant},
};

/// Who asks Navidrome to scan. Only Navidrome administrators may; on a managed installation people
/// are ordinary users, so the technical administrator starts it. Callers have checked the person.
pub(crate) async fn scanner(s: &Server, grant: &Credential) -> Result<Credential> {
    if s.access.managed {
        crate::access::admin::technical_grant(s).await
    } else {
        Ok(grant.clone())
    }
}

async fn scan_call(
    s: &Server,
    who: &Credential,
    verb: &str,
    pairs: &[(&str, &str)],
) -> Result<Value> {
    match subsonic_answer(s, who, verb, pairs).await {
        Ok(Ok(body)) => Ok(body["scanStatus"].clone()),
        Ok(Err(_)) => Err(upstream("Navidrome rechazó el escaneo.")),
        Err(_) => Err(upstream("No se pudo conectar con Navidrome.")),
    }
}

/// `{"status": "done"}` once Navidrome confirms the scan finished (no longer scanning and a new
/// `lastScan`), `{"status": "requested"}` while it still runs after 8 s. 502 when Navidrome is
/// unreachable or refuses, with the reason the person sees.
pub(super) async fn rescan(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let (p, grant) = session::grant(&s, &headers).await?;
    let who = scanner(&s, &grant).await?;
    let started = scan_call(&s, &who, "startScan", &[]).await?;
    let before = started["lastScan"].clone();
    let begin = Instant::now();
    let mut status = "requested";
    while begin.elapsed() < Duration::from_secs(8) {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let Ok(now) = scan_call(&s, &who, "getScanStatus", &[]).await else {
            break; // accepted: only the confirmation is missing
        };
        if now["scanning"] != json!(true) && now["lastScan"] != before {
            status = "done";
            break;
        }
    }
    still_valid(&s, &p).await?;
    Ok(Json(json!({ "status": status })))
}

/// Whether Navidrome is idle, waiting up to `timeout`. A song is removed only while no scan runs,
/// so its own targeted scan is the one that sees it go (#18).
pub(crate) async fn wait_until_idle(s: &Server, who: &Credential, timeout: Duration) -> bool {
    let begin = Instant::now();
    loop {
        let Ok(status) = scan_call(s, who, "getScanStatus", &[]).await else {
            return false;
        };
        if status["scanning"] != json!(true) {
            return true;
        }
        if begin.elapsed() >= timeout {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Start a scan (targeted when `targets` says where) and wait until Navidrome is idle again, at
/// most `timeout`: what a playlist import does before looking its new songs up (0.X
/// `trigger_scan_and_wait`, which slept instead). Errors are swallowed: the lookups that follow
/// tell whether the songs arrived.
pub(crate) async fn scan_and_settle(
    s: &Server,
    grant: &Credential,
    targets: &[String],
    timeout: Duration,
) {
    let Ok(who) = scanner(s, grant).await else {
        return;
    };
    settle_as(s, &who, targets, timeout).await;
}

/// [`scan_and_settle`] for a caller that already is who scans.
pub(crate) async fn settle_as(s: &Server, who: &Credential, targets: &[String], timeout: Duration) {
    let pairs: Vec<(&str, &str)> = targets.iter().map(|t| ("target", t.as_str())).collect();
    if scan_call(s, who, "startScan", &pairs).await.is_err() {
        return;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    wait_until_idle(s, who, timeout).await;
}

/// `<libraryId>:<folder relative to the library>` for a targeted scan (Navidrome 0.59+), or None
/// when it cannot be said (outside the library, or the library itself). A folder that no longer
/// exists becomes its nearest existing ancestor: Navidrome skips a missing target without dropping
/// the songs that were in it.
pub(crate) fn scan_target(library: i64, root: &Path, folder: &Path) -> Option<String> {
    let mut target = folder.to_path_buf();
    while target != root && !target.exists() {
        target = target.parent()?.to_path_buf();
    }
    let rel = target.strip_prefix(root).ok()?;
    let text = rel.to_str()?;
    (!text.is_empty() && text != ".").then(|| format!("{library}:{text}"))
}

pub(crate) struct Wait {
    pub(crate) targets: Vec<String>,
    /// A removal never falls back to a full scan: one that finds it first lets Navidrome take
    /// another library's copy of the song for the removed one (#18).
    pub(crate) fallback: bool,
    /// How long to wait: 20 s for a save or removal, 8 s for an owner's upload (0.X's).
    pub(crate) limit: Duration,
}

/// Scan (targeted when possible) and wait until `done` sees the change: at most `limit`, polling
/// every 400 ms, with one full scan after 6 s if a targeted one is not enough. Scan errors are
/// swallowed: a slow refresh never fails the save or removal that asked for it.
pub(crate) async fn scan_until<F, Fut>(
    s: &Server,
    who: &Credential,
    wait: Wait,
    mut done: F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool>>,
{
    let begin = Instant::now();
    let targets: Vec<(&str, &str)> = wait
        .targets
        .iter()
        .map(|t| ("target", t.as_str()))
        .collect();
    let _ = scan_call(s, who, "startScan", &targets).await;
    let mut fell_back = wait.targets.is_empty() || !wait.fallback;
    while begin.elapsed() < wait.limit {
        if matches!(done().await, Ok(true)) {
            return true;
        }
        if !fell_back && begin.elapsed() >= Duration::from_secs(6) {
            fell_back = true;
            let _ = scan_call(s, who, "startScan", &[]).await;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    false
}

/// Library songs whose loose artist and title match: tags, not paths.
pub(crate) async fn matching_songs(
    s: &Server,
    grant: &Credential,
    artist: &str,
    title: &str,
) -> Result<std::collections::HashSet<String>> {
    let found = subsonic(
        s,
        grant,
        "search3",
        &[
            ("query", title),
            ("songCount", "50"),
            ("artistCount", "0"),
            ("albumCount", "0"),
        ],
    )
    .await?;
    let (artist, title) = (loose(artist), loose(title));
    Ok(found["searchResult3"]["song"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|song| {
            loose(song["title"].as_str().unwrap_or("")) == title
                && loose(song["artist"].as_str().unwrap_or("")) == artist
        })
        .filter_map(|song| song["id"].as_str().map(str::to_owned))
        .collect())
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn targets_climb_to_an_existing_folder_inside_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("u-ana");
        std::fs::create_dir_all(root.join("Faro Sur")).unwrap();
        assert_eq!(
            scan_target(3, &root, &root.join("Faro Sur")).as_deref(),
            Some("3:Faro Sur")
        );
        assert_eq!(
            scan_target(3, &root, &root.join("Faro Sur/gone/deeper")).as_deref(),
            Some("3:Faro Sur")
        );
        assert_eq!(scan_target(3, &root, &root.join("gone")), None);
        assert_eq!(scan_target(3, &root, dir.path()), None);
    }
}
