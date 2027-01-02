use super::*;
use axum::{
    body::{Body, Bytes},
    http::{Method, Request, Uri},
};
use http_body_util::BodyExt;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::{TempDir, tempdir};
use tower::ServiceExt;

const PASSWORD: &str = "test-fixture-only";
const PATH: &str = "/api/admin/accounts";
const WEB: &[(&str, &str)] = &[
    ("x-music-client", "web"),
    ("origin", "https://music.example"),
];

#[derive(Default)]
struct Remote {
    users: Mutex<Vec<Value>>,
    libs: Mutex<Vec<Value>>,
    fail: AtomicBool,
    offline: AtomicBool,
    /// As Navidrome does since 0.66.0: only an administrator is told where a library is.
    hides_folders: AtomicBool,
}

// Local Navidrome fixture. Creation only acknowledges the remote ID.
async fn handle(
    State(remote): State<Arc<Remote>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    if remote.offline.load(Ordering::SeqCst) {
        return (StatusCode::BAD_GATEWAY, PASSWORD).into_response();
    }
    if uri.path() == "/rest/ping" {
        assert!(uri.query().is_none());
        let params: HashMap<String, String> = serde_urlencoded::from_bytes(&bytes).unwrap();
        assert!(params.contains_key("t") && params.contains_key("s"));
        return Json(json!({"subsonic-response":{"status":"ok"}})).into_response();
    }
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let mut users = remote.users.lock().await;
    let mut libs = remote.libs.lock().await;
    if uri.path() == "/auth/login" {
        if body["username"] == "requiem-admin" && body["password"] == "fixture-admin" {
            return Json(json!({"id":"technical","token":"privileged","isAdmin":true}))
                .into_response();
        }
        let Some(user) = users
            .iter()
            .find(|u| u["userName"] == body["username"] && body["password"] == u["password"])
        else {
            return (StatusCode::UNAUTHORIZED, PASSWORD).into_response();
        };
        return Json(json!({"token":"private","id":user["id"]})).into_response();
    }
    let technical = headers
        .get("x-nd-authorization")
        .is_some_and(|h| h == "Bearer privileged");
    let result = match (method, uri.path()) {
        (Method::GET, "/api/user") if technical => json!(*users),
        (Method::POST, "/api/user") if technical => {
            let id = format!("u-{}", body["userName"].as_str().unwrap());
            assert_eq!(body["isAdmin"], false);
            let mut u = body;
            u["id"] = json!(id);
            u["libraries"] = json!([]);
            users.push(u);
            json!({"id":id})
        }
        (Method::GET, "/api/library") if technical => json!(*libs),
        (Method::POST, "/api/library") if technical => {
            let id = libs.len() + 1;
            assert_eq!(body["defaultNewUsers"], false);
            let mut lib = body;
            lib["id"] = json!(id);
            libs.push(lib);
            json!({"id":id})
        }
        (method, path) if path.starts_with("/api/user/") => {
            let id = path
                .trim_start_matches("/api/user/")
                .trim_end_matches("/library");
            let Some(user) = users.iter_mut().find(|u| u["id"] == id) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if method == Method::PUT && technical {
                if path.ends_with("/library") {
                    if remote.fail.swap(false, Ordering::SeqCst) {
                        return StatusCode::BAD_GATEWAY.into_response();
                    }
                    let library = libs
                        .iter()
                        .find(|lib| lib["id"] == body["libraryIds"][0])
                        .unwrap();
                    user["libraries"] = json!([library]);
                } else {
                    user["password"] = body["password"].clone();
                }
            }
            let mut public = user.clone();
            public.as_object_mut().unwrap().remove("password");
            if !technical && remote.hides_folders.load(Ordering::SeqCst) {
                for library in public["libraries"].as_array_mut().unwrap() {
                    library.as_object_mut().unwrap().remove("path");
                }
            }
            public
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(result).into_response()
}

struct Lab {
    s: App,
    nd: Arc<Remote>,
    _dir: TempDir,
}
impl Lab {
    async fn new(managed: bool) -> Self {
        Self::on(tempdir().unwrap(), managed).await
    }
    /// A server on the folder `data` of `dir`, with whatever is there.
    async fn on(dir: TempDir, managed: bool) -> Self {
        let keys = dir.path().join("keys");
        fs::create_dir(&keys).unwrap();
        if managed {
            fs::write(keys.join("managed"), "").unwrap();
            fs::write(keys.join("navidrome-admin.password"), "fixture-admin").unwrap();
        }
        let nd = Arc::new(Remote::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().fallback(handle).with_state(nd.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let cfg = Config {
            data: dir.path().join("data"),
            music: dir.path().to_owned(),
            web: dir.path().join("web"),
            access: AccessConfig {
                keys_dir: Some(keys),
                ..Default::default()
            },
            public_origin: Some("https://music.example".into()),
            navidrome_url: url,
            ..Config::default()
        };
        Self {
            s: Server::open(cfg).await.unwrap(),
            nd,
            _dir: dir,
        }
    }
    async fn request(
        &self,
        path: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (u16, HeaderMap, Value) {
        let mut req = if body.is_some() {
            Request::post(path)
        } else {
            Request::get(path)
        };
        for &(name, val) in headers {
            req = req.header(name, val);
        }
        let req = req
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map(|v| Body::from(v.to_string())).unwrap_or_default())
            .unwrap();
        let response = self.s.router().oneshot(req).await.unwrap();
        let (parts, body) = response.into_parts();
        assert_eq!(parts.headers[header::CACHE_CONTROL], "private, no-store");
        let bytes = body.collect().await.unwrap().to_bytes();
        let raw = std::str::from_utf8(&bytes).unwrap();
        for secret in [PASSWORD, "fixture-admin", "privileged", "music_session="] {
            assert!(!raw.contains(secret));
        }
        (
            parts.status.as_u16(),
            parts.headers,
            serde_json::from_slice(raw.as_bytes()).unwrap(),
        )
    }
    async fn login(&self, name: &str) -> String {
        let (status, _, data) = self
            .request("/api/login", Some(credentials(name)), &[])
            .await;
        assert_eq!(status, 200);
        data["sessionId"].as_str().unwrap().to_owned()
    }
    async fn external(&self, name: &str, uid: &str) {
        self.nd.users.lock().await.push(json!({"id":uid,"userName":name,"password":PASSWORD,"isAdmin":true,"libraries":[{"id":42,"name":"shared"}]}));
    }
}
fn credentials(name: &str) -> Value {
    json!({"username":name,"password":PASSWORD})
}
fn bearer(token: &str) -> [(&'static str, &str); 1] {
    [("x-session-id", token)]
}

#[tokio::test]
async fn first_admin_is_unique_and_pending_library_can_be_retried_without_password() {
    accounts(false).await;
}

#[tokio::test]
async fn accounts_are_the_same_with_a_navidrome_that_hides_its_folders() {
    accounts(true).await;
}

async fn accounts(hides_folders: bool) {
    let lab = Lab::new(true).await;
    lab.nd.hides_folders.store(hides_folders, Ordering::SeqCst);
    let setup = "/api/setup/admin";
    let (a, b) = tokio::join!(
        lab.request(setup, Some(credentials("ana")), &[]),
        lab.request(setup, Some(credentials("bob")), &[])
    );
    let (winner, other) = if a.0 == 200 { (a, b) } else { (b, a) };
    assert_eq!((winner.0, other.0), (200, 409));
    assert_eq!(lab.nd.users.lock().await.len(), 1);
    assert_eq!(
        lab.request("/api/setup", None, &[]).await.2,
        json!({"needsAdmin":false})
    );
    let auth = bearer(winner.2["sessionId"].as_str().unwrap());
    lab.nd.fail.store(true, Ordering::SeqCst);
    assert_eq!(
        lab.request(PATH, Some(credentials("second")), &auth)
            .await
            .0,
        502
    );
    assert_eq!(
        lab.request("/api/login", Some(credentials("second")), &[])
            .await
            .0,
        403
    );
    let account = lab
        .request(&format!("{PATH}/second/retry"), Some(json!({})), &auth)
        .await;
    assert_eq!(account.0, 200);
    assert!(account.2.get("aurral").is_none());
    assert_eq!(account.2["library_id"], 2);
    assert_eq!(lab.nd.libs.lock().await.len(), 2);
    let second = lab.login("second").await;
    assert_eq!(lab.request(PATH, None, &bearer(&second)).await.0, 403);
    assert_eq!(
        lab.request(&format!("{PATH}/second/disable"), Some(json!({})), &auth)
            .await
            .0,
        200
    );
    assert_eq!(lab.request("/api/me", None, &bearer(&second)).await.0, 401);
    assert_eq!(
        lab.request(&format!("{PATH}/second/enable"), Some(json!({})), &auth)
            .await
            .0,
        200
    );
    assert_eq!(lab.request("/api/me", None, &bearer(&second)).await.0, 401);
    let second = lab.login("second").await;
    let new = json!({"password":"new-password","username":"second"});
    assert_eq!(
        lab.request(&format!("{PATH}/second/password"), Some(new.clone()), &auth)
            .await
            .0,
        200
    );
    assert_eq!(lab.request("/api/me", None, &bearer(&second)).await.0, 401);
    assert_eq!(
        lab.request("/api/login", Some(new), &[]).await.2["userId"],
        "u-second"
    );
    let again = async || {
        let login = json!({"username":"second","password":"new-password"});
        lab.request("/api/login", Some(login), &[]).await.0
    };
    // Their own library, in somebody else's folder.
    let place = |users: &mut Vec<Value>, libs: &mut Vec<Value>, path: Value| {
        let id = users[1]["libraries"][0]["id"].clone();
        users[1]["libraries"][0]["path"] = path.clone();
        libs.iter_mut().find(|l| l["id"] == id).unwrap()["path"] = path
    };
    let (theirs, own) = {
        let (mut users, mut libs) = (lab.nd.users.lock().await, lab.nd.libs.lock().await);
        let (theirs, own) = (
            users[0]["libraries"].clone(),
            users[1]["libraries"][0]["path"].clone(),
        );
        place(&mut users, &mut libs, theirs[0]["path"].clone());
        (theirs, own)
    };
    assert_eq!(again().await, 403);
    place(
        &mut *lab.nd.users.lock().await,
        &mut *lab.nd.libs.lock().await,
        own,
    );
    assert_eq!(again().await, 200);
    // And the library of another person.
    lab.nd.users.lock().await[1]["libraries"] = theirs;
    assert_eq!(again().await, 403);
}

#[tokio::test]
async fn external_web_and_native_tokens_are_separate_and_renew_without_plaintext() {
    let lab = Lab::new(false).await;
    lab.external("ana", "native").await;
    assert_eq!(
        lab.request("/api/setup/admin", Some(credentials("ana")), &[])
            .await
            .0,
        403
    );
    let native = lab.login("ana").await;
    let (status, headers, data) = lab
        .request("/api/login", Some(credentials("ana")), WEB)
        .await;
    assert_eq!(status, 200);
    assert_eq!(data, json!({"username":"ana","userId":"native"}));
    let cookie = headers[header::SET_COOKIE].to_str().unwrap();
    for flag in ["HttpOnly", "SameSite=Strict", "Secure", "Max-Age=2592000"] {
        assert!(cookie.contains(flag));
    }
    let cookie = cookie.split(';').next().unwrap();
    assert_eq!(
        lab.request("/api/me", None, &[("cookie", cookie)]).await.0,
        403
    );
    let mut web = WEB.to_vec();
    web.push(("cookie", cookie));
    let info = lab.request("/api/me", None, &web).await;
    assert_eq!(
        info.2,
        json!({"admin":false,"username":"ana","userId":"native"})
    );
    web.push(("x-music-owner", "different"));
    assert_eq!(lab.request("/api/me", None, &web).await.0, 409);
    web.pop();
    assert_eq!(
        lab.request("/api/logout", Some(json!({})), &web).await.0,
        200
    );
    assert_eq!(lab.request("/api/me", None, &web).await.0, 401);
    let (key, sealed) = lab
        .s
        .store
        .facts
        .write(|c| {
            c.execute("UPDATE sessions SET expires_at_ms=?", [now_ms() + 60_000])?;
            Ok(c.query_row("SELECT id,credential FROM sessions", [], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?)
        })
        .unwrap()
        .await
        .unwrap();
    assert_eq!(key, Sha256::digest(&native).as_slice());
    let credential = Credential::open(&lab.s, &sealed).unwrap();
    assert_eq!(credential.username, "ana");
    assert!(
        !String::from_utf8(sealed)
            .unwrap()
            .contains(&credential.token)
    );
    assert_eq!(lab.request("/api/me", None, &bearer(&native)).await.0, 200);
    let end = lab
        .s
        .store
        .facts
        .read(|c| {
            Ok(c.query_row("SELECT expires_at_ms FROM sessions", [], |r| {
                r.get::<_, i64>(0)
            })?)
        })
        .unwrap()
        .await
        .unwrap();
    assert!(end > now_ms() + 29 * DAY);
}

#[tokio::test]
async fn logout_during_work_does_not_affect_a_second_account_or_transfer_an_identity() {
    let lab = Lab::new(false).await;
    lab.external("ana", "u-ana").await;
    lab.external("bob", "u-bob").await;
    let (a, b) = tokio::join!(lab.login("ana"), lab.login("bob"));
    let left = bearer(&a);
    let right = bearer(&b);
    let work = lab.request("/api/stats", None, &left);
    let revoke = async {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while lab.s.blocking.available_permits() == 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            lab.request("/api/logout", Some(json!({})), &left).await.0,
            200
        );
    };
    let (result, _) = tokio::join!(work, revoke);
    assert_eq!(result.0, 401);
    assert_eq!(
        lab.request("/api/me", None, &right).await.2["userId"],
        "u-bob"
    );
    lab.nd.users.lock().await[0]["id"] = json!("new-id");
    assert_eq!(
        lab.request("/api/login", Some(credentials("ana")), &[])
            .await
            .0,
        409
    );
    lab.nd.users.lock().await[0]["id"] = json!("u-ana");
    lab.nd.users.lock().await[0]["userName"] = json!("renamed");
    let new = lab.login("renamed").await;
    assert_eq!(
        lab.request("/api/me", None, &bearer(&new)).await.2["userId"],
        "u-ana"
    );
}

#[tokio::test]
async fn upstream_failures_do_not_count_toward_login_limit_or_echo_secrets() {
    let lab = Lab::new(false).await;
    lab.nd.offline.store(true, Ordering::SeqCst);
    for _ in 0..9 {
        assert_eq!(
            lab.request("/api/login", Some(credentials("absent")), &[])
                .await
                .0,
            502
        );
    }
    lab.nd.offline.store(false, Ordering::SeqCst);
    let malformed = json!({"username":"absent","password":[PASSWORD]});
    assert_eq!(lab.request("/api/login", Some(malformed), &[]).await.0, 422);
    for _ in 0..8 {
        assert_eq!(
            lab.request("/api/login", Some(credentials("absent")), &[])
                .await
                .0,
            401
        );
    }
    assert_eq!(
        lab.request("/api/login", Some(credentials("absent")), &[])
            .await
            .0,
        429
    );
}

#[tokio::test]
async fn missing_key_cannot_be_replaced_over_encrypted_rows() {
    let lab = Lab::new(false).await;
    lab.external("ana", "u-ana").await;
    lab.login("ana").await;
    let cfg = lab.s.config.clone();
    drop(lab.s);
    let key = cfg.data.join("credential.key");
    fs::remove_file(&key).unwrap();
    assert!(Server::open(cfg.clone()).await.is_err());
    assert!(!key.exists());
    fs::write(&key, Fernet::generate_key()).unwrap();
    assert!(Server::open(cfg).await.is_err());
}

#[tokio::test]
async fn session_http_contract_matches_the_frozen_clients() {
    let lab = Lab::new(true).await;
    let capture: Value = serde_json::from_str(include_str!(
        "../../../tests/reference/captures/0.x/sessions.json"
    ))
    .unwrap();
    let setup = lab
        .request("/api/setup/admin", Some(credentials("ana")), &[])
        .await;
    let ana = bearer(setup.2["sessionId"].as_str().unwrap());
    assert_eq!(
        lab.request(PATH, Some(credentials("bruno")), &ana).await.0,
        200
    );
    assert_eq!(
        lab.request(PATH, Some(credentials("dora")), &ana).await.0,
        200
    );
    assert_eq!(
        lab.request("/api/admin/accounts/dora/disable", Some(json!({})), &ana)
            .await
            .0,
        200
    );

    let mut web_cookie = String::new();
    let mut bruno_token = String::new();
    for step in capture["steps"].as_array().unwrap() {
        let id = step["id"].as_str().unwrap();
        let mut headers = vec![];
        let mut body = None;
        match id {
            "health" | "version" => continue,
            "me-anonymous" => {}
            "login-wrong-password" => body = Some(json!({"username":"ana","password":"wrong"})),
            "login-disabled" => body = Some(credentials("dora")),
            "login-ana-app" | "login-while-navidrome-down" => body = Some(credentials("ana")),
            "me-ana-app" | "me-ana-expired" => headers.extend(ana),
            "me-ana-other-owner" => {
                headers.extend(ana);
                headers.push(("x-music-owner", "u-bruno"));
            }
            "login-bruno-web" => {
                headers.extend_from_slice(WEB);
                body = Some(credentials("bruno"));
            }
            "me-bruno-web" | "me-bruno-web-revoked" | "logout-bruno-web" => {
                headers.extend_from_slice(WEB);
                headers.push(("cookie", web_cookie.as_str()));
                if id == "logout-bruno-web" {
                    body = Some(json!({}));
                }
            }
            "me-bruno-cookie-without-web-header" => headers.push(("cookie", web_cookie.as_str())),
            "login-bruno-app" => body = Some(credentials("bruno")),
            "me-bruno-app-still-valid" => headers.extend(bearer(&bruno_token)),
            "navidrome-down" | "navidrome-up" => {
                lab.nd
                    .offline
                    .store(id == "navidrome-down", Ordering::SeqCst);
                continue;
            }
            "thirty-one-days" => {
                lab.s
                    .store
                    .facts
                    .write(|c| Ok(c.execute("UPDATE sessions SET expires_at_ms=0", [])?))
                    .unwrap()
                    .await
                    .unwrap();
                continue;
            }
            _ => panic!("unhandled step {id}"),
        }
        let (status, response, mut data) = lab
            .request(step["request"]["path"].as_str().unwrap(), body, &headers)
            .await;
        assert_eq!(json!(status), step["status"], "{id}");
        let expected = &step["body"]["json"];
        if status == 200 {
            if let Some(token) = data.get("sessionId").and_then(Value::as_str) {
                assert_eq!(token.len(), 43);
                if id == "login-bruno-app" {
                    bruno_token = token.to_owned();
                }
                data["sessionId"] = expected["sessionId"].clone();
            }
            assert_eq!(data, *expected, "{id}");
        } else {
            assert!(data["code"].is_string() && data["retryable"].is_boolean());
        }
        assert_eq!(
            response.contains_key(header::SET_COOKIE),
            step["headers"].get("set-cookie").is_some()
        );
        if id == "login-bruno-web" {
            web_cookie = response[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_owned();
        }
        for (name, value) in step["headers"].as_object().unwrap() {
            if name != "set-cookie" {
                assert_eq!(
                    response[name].to_str().unwrap(),
                    value.as_str().unwrap(),
                    "{id} {name}"
                );
            }
        }
    }
}

#[tokio::test]
async fn managed_login_requires_live_ownership_and_the_managed_marker() {
    let lab = Lab::new(true).await;
    let setup = "/api/setup/admin";
    assert_eq!(
        lab.request(setup, Some(credentials("requiem-admin")), &[])
            .await
            .0,
        422
    );
    let account = lab.request(setup, Some(credentials("ana")), &[]).await;
    let auth = bearer(account.2["sessionId"].as_str().unwrap());
    assert_eq!(lab.request("/api/me", None, &auth).await.0, 200);
    lab.s
        .store
        .facts
        .write(|c| Ok(c.execute("DELETE FROM account_libraries", [])?))
        .unwrap()
        .await
        .unwrap();
    assert_eq!(lab.request("/api/me", None, &auth).await.0, 401);
    let mut cfg = lab.s.config.clone();
    cfg.access.keys_dir = None;
    drop(lab.s);
    assert!(Server::open(cfg).await.is_err());
}

#[tokio::test]
async fn people_of_a_converted_installation_sign_in_as_before() {
    let dir = tempdir().unwrap();
    crate::convert::tests::converted(&dir.path().join("data"));
    let path = |uid: &str| dir.path().join(uid).to_string_lossy().into_owned();
    let users = [("Ana", "u-ana", 3), ("bruno", "u-bruno", 4)].map(|(name, uid, library)| {
        json!({"id": uid, "userName": name, "password": PASSWORD, "isAdmin": false,
               "libraries": [{"id": library, "name": name, "path": path(uid)}]})
    });
    let lab = Lab::on(dir, true).await;
    lab.nd.users.lock().await.extend(users);
    let ana = lab.login("Ana").await;
    let (_, _, me) = lab.request("/api/me", None, &bearer(&ana)).await;
    assert_eq!(
        me,
        json!({"username": "Ana", "userId": "u-ana", "admin": true})
    );
    let (_, _, lists) = lab
        .request("/api/mixed-playlists", None, &bearer(&ana))
        .await;
    assert_eq!(lists["playlists"][0]["name"], "Mezcla");
    // An administrator of 0.X disabled this account.
    let (status, ..) = lab
        .request("/api/login", Some(credentials("bruno")), &[])
        .await;
    assert_eq!(status, 403);
}
