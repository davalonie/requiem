//! Which Requiem there is and which could be installed. The app on a phone or a computer and this server are updated
//! apart, and nobody was told.
//!
//! - **The app.** It says its version and hears this server's when that one is newer. It builds the address of the
//!   file by itself, from the project's releases: a server cannot send it to another place.
//! - **The server.** Whoever administers hears of a newer release. GitHub is asked at most once a day, only while
//!   somebody who administers opens Requiem with the notice on, and hears nothing but this server's address.
//!   `MUSIC_EXTERNAL_PROVIDERS=off` keeps that request inside too.
//! - **Which ones.** A stable version only hears of stable ones; a candidate also of candidates.
use crate::{ApiError, Server, home, session};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use requiem_contract::ErrorCode;
use requiem_store::now_ms;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
#[cfg(not(test))]
use std::time::Duration;
use tokio::sync::Mutex;

type App = State<Arc<Server>>;
type Result<T> = std::result::Result<T, ApiError>;
#[cfg(not(test))]
const RELEASES: &str = "https://api.github.com/repos/davalonie/requiem/releases?per_page=30";
/// The account setting of somebody who administers and does not want the notice.
const SETTING: &str = "setting:updates";
const HOUR_MS: i64 = 3600 * 1000;

/// `1.2.3`, or `1.2.3-rc.4`, which is before it. Nothing else is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version([u32; 3], u32);

impl Version {
    pub(crate) fn read(text: &str) -> Option<Self> {
        let number = |t: &str| {
            let plain = !t.is_empty() && t.len() < 7 && t.bytes().all(|b| b.is_ascii_digit());
            (plain && (t == "0" || !t.starts_with('0'))).then(|| t.parse().ok())?
        };
        let (version, candidate) = match text.split_once("-rc.") {
            Some((version, n)) => (version, number(n)?),
            None => (text, u32::MAX),
        };
        let mut parts = version.split('.');
        let three = [(); 3].map(|()| parts.next().and_then(number));
        match (three, parts.next()) {
            ([Some(a), Some(b), Some(c)], None) => Some(Self([a, b, c], candidate)),
            _ => None,
        }
    }

    fn stable(self) -> bool {
        self.1 == u32::MAX
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// The newest of GitHub's list that whoever has `own` may want, without its `v`.
fn newest(own: Version, releases: &[Release]) -> Option<String> {
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let name = r.tag_name.strip_prefix('v')?;
            let version = Version::read(name)?;
            let stable = version.stable() && !r.prerelease;
            (version > own && (stable || !own.stable())).then_some((version, name))
        })
        .max()
        .map(|(_, name)| name.to_owned())
}

/// What GitHub last said, and when to ask it again.
#[derive(Default)]
pub(crate) struct Updates {
    last: Mutex<(i64, Option<String>)>,
    /// Tests only: what GitHub will say, in place of the network.
    #[cfg(test)]
    github: std::sync::Mutex<Vec<Option<&'static str>>>,
}

impl Updates {
    async fn latest(&self, s: &Server) -> Option<String> {
        // Whoever comes meanwhile waits for the same answer.
        let mut last = self.last.lock().await;
        if now_ms() >= last.0 {
            let read = ask(s)
                .await
                .and_then(|body| serde_json::from_slice::<Vec<Release>>(&body).ok());
            let own = Version::read(env!("CARGO_PKG_VERSION"));
            match (read, own) {
                (Some(releases), Some(own)) => {
                    *last = (now_ms() + 24 * HOUR_MS, newest(own, &releases));
                }
                // What it said before still holds.
                _ => last.0 = now_ms() + HOUR_MS,
            }
        }
        last.1.clone()
    }
}

#[cfg(not(test))]
async fn ask(s: &Server) -> Option<Vec<u8>> {
    let answer = s.clients.releases(RELEASES, Duration::from_secs(10)).await;
    answer.ok().filter(|a| a.status == 200).map(|a| a.body)
}

#[cfg(test)]
async fn ask(s: &Server) -> Option<Vec<u8>> {
    let next = s.updates.github.lock().unwrap().pop();
    next.expect("a question to GitHub that nobody expected")
        .map(|body| body.as_bytes().to_vec())
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    Router::new().route("/api/updates", get(read).put(write))
}

#[derive(Deserialize)]
struct Asked {
    /// The version of the app that asks; a browser has none.
    app: Option<String>,
}

async fn read(
    State(s): App,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result<Json<Value>> {
    let p = session::current(&s, &headers).await?;
    let own = env!("CARGO_PKG_VERSION");
    let app = asked.app.as_deref().and_then(Version::read);
    let behind = matches!((app, Version::read(own)), (Some(app), Some(own)) if app < own);
    let mut answer = json!({"version": own, "app": behind.then_some(own)});
    if p.admin {
        let account = p.id;
        let on = s
            .store
            .facts
            .read(move |c| Ok(home::setting(c, account, SETTING)?))?
            .await?
            .is_none_or(|v| v != json!(false));
        let allowed = s.providers.external();
        let latest = if on && allowed {
            s.updates.latest(&s).await
        } else {
            None
        };
        answer["server"] = json!({"allowed": allowed, "on": on, "latest": latest});
    }
    Ok(Json(answer))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    on: bool,
}

async fn write(State(s): App, headers: HeaderMap, body: axum::body::Bytes) -> Result<Json<Value>> {
    let p = crate::access::admin::admin(&s, &headers).await?;
    let Choice { on } = serde_json::from_slice(&body)
        .map_err(|_| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand))?;
    s.store
        .facts
        .write(move |c| {
            if !p.valid(c, true)? {
                return Ok(Err(ApiError::expired()));
            }
            home::set_setting(c, p.id, SETTING, &json!(on))?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(Json(json!({"on": on})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::Lab;
    use axum::http::Method;

    fn releases(tags: &[(&str, bool)]) -> Vec<Release> {
        let rows: Vec<Value> = tags
            .iter()
            .map(|(tag, pre)| json!({"tag_name": tag, "draft": false, "prerelease": pre}))
            .collect();
        serde_json::from_value(json!(rows)).unwrap()
    }

    #[test]
    fn candidates_come_before_their_version() {
        let order = [
            "0.9.1",
            "1.0.0-rc.4",
            "1.0.0-rc.10",
            "1.0.0",
            "1.0.1",
            "1.10.0",
        ];
        let read = order.map(|t| Version::read(t).unwrap());
        assert!(
            read.is_sorted()
                && read
                    .iter()
                    .all(|v| read.iter().filter(|o| *o == v).count() == 1)
        );
        for odd in [
            "",
            "1.0",
            "1.0.0.0",
            "v1.0.0",
            "1.0.0-beta.1",
            "1.0.0-rc.",
            "1.0.0-rc.01",
            "+1.0.0",
            "1.0.0/../x",
        ] {
            assert_eq!(Version::read(odd), None, "{odd:?}");
        }
    }

    #[test]
    fn a_stable_version_hears_only_of_stable_ones() {
        let all = releases(&[
            ("v1.1.0-rc.1", true),
            ("v1.0.1", false),
            ("v1.0.0", false),
            ("other", false),
            ("v9.0.0", true),
        ]);
        let of = |own: &str, r: &[Release]| newest(Version::read(own).unwrap(), r);
        assert_eq!(of("1.0.0", &all).as_deref(), Some("1.0.1"));
        assert_eq!(of("1.0.1", &all), None);
        assert_eq!(of("1.0.0-rc.5", &all[..4]).as_deref(), Some("1.1.0-rc.1"));
        let mut draft = releases(&[("v2.0.0", false)]);
        draft[0].draft = true;
        assert_eq!(of("1.0.0", &draft), None);
    }

    #[tokio::test]
    async fn only_who_administers_hears_of_github_and_once_a_day() {
        let lab = Lab::new(None).await;
        lab.s
            .store
            .facts
            .write(|c| Ok(c.execute("UPDATE accounts SET role='admin' WHERE username='ana'", [])?))
            .unwrap()
            .await
            .unwrap();
        let (ana, bruno) = (lab.login("ana").await, lab.login("bruno").await);
        let own = env!("CARGO_PKG_VERSION");
        let get = async |who: &str, query: &str| {
            let path = format!("/api/updates{query}");
            lab.json(Method::GET, &path, who, None).await
        };
        let say = |answers: &[Option<&'static str>]| {
            *lab.s.updates.github.lock().unwrap() = answers.iter().rev().copied().collect();
        };
        // Nobody is told of GitHub but her, and asking without a session tells nothing.
        assert_eq!(get("", "").await.0, 401);
        assert_eq!(
            get(&bruno, "").await,
            (200, json!({"version": own, "app": null}))
        );
        // It fails, and what it says later is kept: a question that is not expected panics.
        say(&[None, Some(r#"[{"tag_name":"v99.0.0"}]"#)]);
        let heard = async |latest: Value| {
            let server = json!({"allowed": true, "on": true, "latest": latest});
            let (_, v) = get(&ana, "").await;
            assert_eq!(v["server"], server);
        };
        heard(Value::Null).await;
        heard(Value::Null).await;
        lab.s.updates.last.lock().await.0 = 0;
        heard(json!("99.0.0")).await;
        heard(json!("99.0.0")).await;
        // A failure a day later does not forget it.
        say(&[None]);
        lab.s.updates.last.lock().await.0 = 0;
        heard(json!("99.0.0")).await;

        // Turned off it does not ask either.
        let put = async |who: &str, body: Value| {
            let answer = lab.json(Method::PUT, "/api/updates", who, Some(body)).await;
            answer.0
        };
        assert_eq!(put(&bruno, json!({"on": false})).await, 403);
        assert_eq!(put(&ana, json!({"on": "no"})).await, 422);
        assert_eq!(put(&ana, json!({"on": false})).await, 200);
        lab.s.updates.last.lock().await.0 = 0;
        let (_, v) = get(&ana, "").await;
        assert_eq!(
            v["server"],
            json!({"allowed": true, "on": false, "latest": null})
        );
    }

    #[tokio::test]
    async fn an_app_hears_of_a_newer_server_and_never_of_an_older_one() {
        let lab = Lab::new(None).await;
        let bruno = lab.login("bruno").await;
        let own = env!("CARGO_PKG_VERSION");
        for (app, newer) in [
            ("0.9.1", true),
            ("1.0.0-rc.1", true),
            (own, false),
            ("99.0.0", false),
            ("odd", false),
        ] {
            let path = format!("/api/updates?app={app}");
            let (status, v) = lab.json(Method::GET, &path, &bruno, None).await;
            let expected = newer.then_some(own);
            assert_eq!((status, &v["app"]), (200, &json!(expected)), "{app}");
        }
    }
}
