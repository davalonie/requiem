//! The person's server: the session, kept on this computer, and every request of the page.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use tauri::http::{Request, Response};
use tauri::{AppHandle, Emitter, Manager, State};

use super::answers::{Answers, worth};
use super::downloads::Downloads;

const KEYRING: (&str, &str) = ("io.github.davalonie.requiem", "session");
/// Covers already seen: the page does not keep what comes from its own scheme.
const COVERS_MAX: usize = 48 * 1024 * 1024;
/// What the page may tell the server, and the server the page. Neither the session nor cookies are here.
const ASKED: [HeaderName; 4] = [
    header::ACCEPT,
    header::CONTENT_TYPE,
    header::IF_NONE_MATCH,
    header::RANGE,
];
const ANSWERED: [HeaderName; 6] = [
    header::CONTENT_TYPE,
    header::CACHE_CONTROL,
    header::ETAG,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
    header::RETRY_AFTER,
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    server: String,
    session_id: String,
    user_id: String,
    username: String,
}

/// What the sign-in page offers next time. No secret.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Defaults {
    server: String,
    username: String,
}

/// Who signed in, for the page.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    username: String,
    user_id: String,
}

type Kept = (Option<HeaderValue>, Vec<u8>);

#[derive(Default)]
struct Covers {
    kept: HashMap<String, Kept>,
    order: VecDeque<String>,
    size: usize,
}

impl Covers {
    fn keep(&mut self, key: String, cover: Kept) {
        if self.kept.contains_key(&key) || cover.1.len() > COVERS_MAX / 8 {
            return;
        }
        self.size += cover.1.len();
        self.order.push_back(key.clone());
        self.kept.insert(key, cover);
        while self.size > COVERS_MAX {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            self.size -= self.kept.remove(&old).map_or(0, |c| c.1.len());
        }
    }
}

pub struct Server {
    app: AppHandle,
    client: Client,
    answers: Answers,
    /// The server does not answer. Meanwhile the page has what was kept of it.
    away: AtomicBool,
    looking: AtomicBool,
    account: RwLock<Option<Account>>,
    covers: Mutex<Covers>,
    folder: PathBuf,
}

impl Server {
    pub fn open(app: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let folder = app.path().app_config_dir()?;
        std::fs::create_dir_all(&folder)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120))
            // A redirect to another place would carry the session with it.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Requiem/", env!("CARGO_PKG_VERSION"), " (desktop)"))
            .build()?;
        let account = remembered(&folder);
        Ok(Self {
            app: app.clone(),
            client,
            answers: Answers::open(app.path().app_cache_dir()?.join("answers")),
            away: AtomicBool::new(false),
            looking: AtomicBool::new(false),
            account: RwLock::new(account),
            covers: Mutex::default(),
            folder,
        })
    }

    fn account(&self) -> Option<Account> {
        self.account
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_account(&self, account: Option<Account>) {
        *self.account.write().unwrap_or_else(|e| e.into_inner()) = account;
        *self.covers.lock().unwrap_or_else(|e| e.into_inner()) = Covers::default();
    }

    /// The name of the folder of whoever is signed in: another person or another server has another.
    pub fn home(&self) -> Option<String> {
        let account = self.account()?;
        let name = format!("{} {}", account.server, account.user_id);
        let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
        Some(name.chars().map(plain).take(200).collect())
    }

    /// Something of the server as it is stored, to keep it. `None` when it does not answer.
    pub async fn whole(&self, path: &str) -> Option<reqwest::Response> {
        let (address, session) = self.media(path)?;
        let request = self
            .client
            .get(address)
            .header("X-Session-Id", session)
            .header("X-Requiem-Transfer", "download");
        let answer = request.send().await.ok();
        if answer.is_none() {
            self.missed();
        }
        answer
    }

    async fn answers(&self) -> bool {
        let Some(account) = self.account() else {
            return true;
        };
        let request = self.client.get(format!("{}/api/setup", account.server));
        let answer = request.timeout(Duration::from_secs(5)).send().await;
        answer.is_ok_and(|a| !a.status().is_server_error())
    }

    /// A request found nobody. If the server really is away, the page is told, and told again when it is back.
    fn missed(&self) {
        if self.looking.swap(true, Ordering::Relaxed) {
            return;
        }
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            let server = app.state::<Self>();
            while !server.answers().await {
                if !server.away.swap(true, Ordering::Relaxed) {
                    let _ = app.emit("server", false);
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            server.looking.store(false, Ordering::Relaxed);
            if server.away.swap(false, Ordering::Relaxed) {
                let _ = app.emit("server", true);
                app.state::<Downloads>().go_on();
            }
        });
    }

    /// What is kept on this computer of something the server cannot give now.
    fn kept(&self, path: &str, is_cover: bool) -> Option<Response<Vec<u8>>> {
        if is_cover {
            let url = Url::parse("http://x").ok()?.join(path).ok()?;
            let id = url.query_pairs().find(|(name, _)| name == "id")?.1;
            return Some(Response::new(self.app.state::<Downloads>().cover(&id)?));
        }
        let bytes = self.answers.find(&self.home()?, path)?;
        Response::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .body(bytes)
            .ok()
    }

    /// The address and the session of something of the server, for the player.
    pub fn media(&self, path: &str) -> Option<(String, String)> {
        let account = self.account()?;
        Some((format!("{}{path}", account.server), account.session_id))
    }

    /// Why a song could not be opened, which libmpv does not say.
    pub async fn status_of(&self, path: &str) -> Option<StatusCode> {
        let (address, session) = self.media(path)?;
        let request = self
            .client
            .get(address)
            .header("X-Session-Id", session)
            .header(header::RANGE, "bytes=0-0")
            .timeout(Duration::from_secs(15));
        request.send().await.ok().map(|r| r.status())
    }

    /// The bytes of a cover, from what was seen or from the server.
    pub async fn cover(&self, path: &str) -> Option<Vec<u8>> {
        let request = Request::get(path).body(Vec::new()).ok()?;
        let answer = self.pass(request).await;
        answer.status().is_success().then(|| answer.into_body())
    }

    async fn pass(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let path = request
            .uri()
            .path_and_query()
            .map_or("/", |p| p.as_str())
            .to_owned();
        let Some(account) = self.account() else {
            return plain(StatusCode::UNAUTHORIZED);
        };
        let is_cover = request.method() == "GET" && path.starts_with("/api/library/getCoverArt");
        if is_cover {
            let covers = self.covers.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((kind, bytes)) = covers.kept.get(&path) {
                let mut answer = Response::new(bytes.clone());
                if let Some(kind) = kind {
                    answer
                        .headers_mut()
                        .insert(header::CONTENT_TYPE, kind.clone());
                }
                return answer;
            }
        }
        let worth = request.method() == "GET" && worth(&path);
        let away = self.away.load(Ordering::Relaxed);
        if away && (worth || is_cover) {
            return self
                .kept(&path, is_cover)
                .unwrap_or_else(|| plain(StatusCode::BAD_GATEWAY));
        }
        let (parts, body) = request.into_parts();
        let mut outgoing = self
            .client
            .request(parts.method.clone(), format!("{}{path}", account.server))
            .headers(asked(&parts.headers))
            .header("X-Session-Id", &account.session_id);
        if !body.is_empty() {
            outgoing = outgoing.body(body);
        }
        let sent = outgoing.send().await;
        if sent.is_err() {
            self.missed();
        }
        // A proxy in front of the server answers these when there is nobody behind.
        let incoming = sent.ok().filter(|a| {
            !(worth || is_cover)
                || !matches!(
                    a.status(),
                    StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT
                )
        });
        let Some(incoming) = incoming else {
            return (worth || is_cover)
                .then(|| self.kept(&path, is_cover))
                .flatten()
                .unwrap_or_else(|| plain(StatusCode::BAD_GATEWAY));
        };
        let mut answer = Response::builder().status(incoming.status());
        for name in &ANSWERED {
            if let Some(value) = incoming.headers().get(name) {
                answer = answer.header(name, value);
            }
        }
        let success = incoming.status().is_success();
        let kind = incoming.headers().get(header::CONTENT_TYPE).cloned();
        let Ok(bytes) = incoming.bytes().await else {
            return plain(StatusCode::BAD_GATEWAY);
        };
        if success && is_cover {
            let mut covers = self.covers.lock().unwrap_or_else(|e| e.into_inner());
            covers.keep(path.clone(), (kind, bytes.to_vec()));
        }
        if success
            && worth
            && let Some(home) = self.home()
        {
            self.answers.keep(&home, &path, &bytes);
        }
        if success && path == "/api/logout" {
            // The downloads stay for when the same person comes back.
            if let Some(home) = self.home() {
                self.answers.forget(&home);
            }
            self.set_account(None);
            forget(&self.folder).await;
        }
        answer
            .body(bytes.to_vec())
            .unwrap_or_else(|_| plain(StatusCode::BAD_GATEWAY))
    }
}

fn asked(headers: &HeaderMap) -> HeaderMap {
    headers
        .iter()
        .filter(|(name, _)| {
            ASKED.contains(name)
                || *name == "x-music-owner"
                || name.as_str().starts_with("x-requiem-")
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn plain(status: StatusCode) -> Response<Vec<u8>> {
    let mut answer = Response::new(Vec::new());
    *answer.status_mut() = status;
    answer
}

/// Everything the page loads: the interface, which is inside the app, and the person's server under `/api/`.
pub async fn answer(app: &AppHandle, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let path = request.uri().path().to_owned();
    if path.starts_with("/api/") {
        return app.state::<Server>().pass(request).await;
    }
    let Some(asset) = app.asset_resolver().get(path) else {
        return plain(StatusCode::NOT_FOUND);
    };
    let mut answer = Response::builder().header(header::CONTENT_TYPE, &asset.mime_type);
    if let Some(policy) = &asset.csp_header {
        answer = answer.header(header::CONTENT_SECURITY_POLICY, policy);
    }
    answer
        .body(asset.bytes)
        .unwrap_or_else(|_| plain(StatusCode::INTERNAL_SERVER_ERROR))
}

/// The address the person typed, without what they may have copied after it.
fn base(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim();
    let url = Url::parse(typed).map_err(|_| "address")?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || !url.has_host() {
        return Err("address");
    }
    let path = url.path().trim_end_matches('/');
    Ok(format!("{}{path}", url.origin().ascii_serialization()))
}

#[tauri::command]
pub fn login_defaults(server: State<'_, Server>) -> Defaults {
    std::fs::read(server.folder.join("last.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

/// Whether the server answers, for a page that opens when it was already known.
#[tauri::command]
pub fn server_answers(server: State<'_, Server>) -> bool {
    !server.away.load(Ordering::Relaxed)
}

/// Whether that server still has no administrator.
#[tauri::command]
pub async fn needs_admin(state: State<'_, Server>, server: String) -> Result<bool, String> {
    let request = state.client.get(format!("{}/api/setup", base(&server)?));
    let answer = request
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|_| "unreachable")?;
    let body: serde_json::Value =
        serde_json::from_slice(&answer.bytes().await.map_err(|_| "unreachable")?)
            .map_err(|_| "notRequiem")?;
    Ok(body["needsAdmin"] == true)
}

/// Fails with a word that the page translates.
#[tauri::command]
pub async fn sign_in(
    state: State<'_, Server>,
    server: String,
    username: String,
    password: String,
    setup: bool,
) -> Result<Person, String> {
    let server = base(&server)?;
    let path = if setup {
        "/api/setup/admin"
    } else {
        "/api/login"
    };
    let body = serde_json::json!({"username": username, "password": password}).to_string();
    let answer = state
        .client
        .post(format!("{server}{path}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .timeout(Duration::from_secs(40))
        .send()
        .await
        .map_err(|e| {
            if untrusted(&e) {
                "certificate"
            } else {
                "unreachable"
            }
        })?;
    match answer.status().as_u16() {
        200..=299 => {}
        300..=399 => return Err("redirect".into()),
        401 => return Err("wrong".into()),
        403 => return Err("disabled".into()),
        404 | 405 => return Err("notRequiem".into()),
        409 if setup => return Err("adminExists".into()),
        429 => return Err("tooMany".into()),
        _ => return Err("failed".into()),
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Signed {
        session_id: String,
        user_id: String,
        username: String,
    }
    let bytes = answer.bytes().await.map_err(|_| "unreachable")?;
    let signed: Signed = serde_json::from_slice(&bytes).map_err(|_| "notRequiem")?;
    let account = Account {
        server: server.clone(),
        session_id: signed.session_id,
        user_id: signed.user_id.clone(),
        username: signed.username.clone(),
    };
    remember(&state.folder, &account).await;
    let last = Defaults { server, username };
    if let Ok(raw) = serde_json::to_vec(&last) {
        let _ = std::fs::write(state.folder.join("last.json"), raw);
    }
    state.set_account(Some(account));
    Ok(Person {
        username: signed.username,
        user_id: signed.user_id,
    })
}

fn untrusted(error: &reqwest::Error) -> bool {
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        if inner.to_string().contains("certificate") {
            return true;
        }
        cause = inner.source();
    }
    false
}

/// Leaves the whole song in the person's downloads folder and answers its path.
#[tauri::command]
pub async fn save_song(
    app: AppHandle,
    state: State<'_, Server>,
    id: String,
    title: String,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("failed".into());
    }
    let mut answer = state
        .whole(&format!("/api/stream/{id}"))
        .await
        .ok_or("unreachable")?;
    if !answer.status().is_success() {
        return Err("failed".into());
    }
    let kind = answer
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    // A system without a desktop environment may not say where its downloads are.
    let folder = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|home| home.join("Downloads")))
        .map_err(|e| e.to_string())?;
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|_| "disk")?;
    let (path, mut file) = new_file(&folder, &file_name(&title), extension(kind)).await?;
    let written = async {
        while let Some(piece) = answer.chunk().await.map_err(|_| "unreachable")? {
            file.write_all(&piece).await.map_err(|_| "disk")?;
        }
        file.flush().await.map_err(|_| "disk")
    }
    .await;
    if let Err(why) = written {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(why.into());
    }
    Ok(path.display().to_string())
}

pub fn extension(kind: &str) -> &'static str {
    match kind.split(';').next().unwrap_or_default().trim() {
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/wav" | "audio/x-wav" => "wav",
        _ => "audio",
    }
}

fn file_name(title: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
        .take(80)
        .collect();
    let clean = clean.trim_start_matches(['.', ' ']).trim_end();
    if clean.is_empty() { "Requiem" } else { clean }.to_owned()
}

/// Never over a file that is there already.
async fn new_file(
    folder: &Path,
    name: &str,
    extension: &str,
) -> Result<(PathBuf, tokio::fs::File), String> {
    for n in 1..1_000 {
        let number = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let path = folder.join(format!("{name}{number}.{extension}"));
        match tokio::fs::File::create_new(&path).await {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("disk".into()),
        }
    }
    Err("disk".into())
}

// The session is kept in the system's keyring. A computer without one keeps it in a file that only this person reads.

fn file(folder: &Path) -> PathBuf {
    folder.join("session.json")
}

fn keyring() -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(KEYRING.0, KEYRING.1)
}

/// A keyring may wait for its password: not for ever.
fn on_keyring<T: Send + 'static>(run: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    let (tell, hear) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(run()));
    hear.recv_timeout(Duration::from_secs(20)).ok().flatten()
}

fn remembered(folder: &Path) -> Option<Account> {
    let raw = std::fs::read_to_string(file(folder))
        .ok()
        .or_else(|| on_keyring(|| keyring().ok()?.get_password().ok()))?;
    serde_json::from_str(&raw).ok()
}

async fn remember(folder: &Path, account: &Account) {
    let Ok(raw) = serde_json::to_string(account) else {
        return;
    };
    let path = file(folder);
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let copy = raw.clone();
        if on_keyring(move || keyring().ok()?.set_password(&copy).ok()).is_some() {
            let _ = std::fs::remove_file(&path);
        } else if let Err(e) = private(&path, &raw) {
            eprintln!("the session will not be remembered: {e}");
        }
    })
    .await;
}

pub fn private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

async fn forget(folder: &Path) {
    let path = file(folder);
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let _ = std::fs::remove_file(path);
        on_keyring(|| keyring().ok()?.delete_credential().ok())
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_only_where_the_server_is() {
        let cases = [
            ("http://192.168.1.50:8000/", Ok("http://192.168.1.50:8000")),
            (" https://music.example/#/x ", Ok("https://music.example")),
            (
                "https://example.org/requiem/",
                Ok("https://example.org/requiem"),
            ),
            ("music.example", Err("address")),
            ("https://ana:clave@music.example", Err("address")),
            ("file:///etc/passwd", Err("address")),
        ];
        for (typed, wanted) in cases {
            assert_eq!(base(typed).as_deref(), wanted.as_ref().copied(), "{typed}");
        }
    }

    #[test]
    fn the_page_cannot_send_a_session_or_cookies() {
        let mut headers = HeaderMap::new();
        for name in [
            "cookie",
            "x-session-id",
            "origin",
            "x-music-client",
            "range",
            "x-music-owner",
        ] {
            headers.insert(name, HeaderValue::from_static("x"));
        }
        let passed = asked(&headers);
        assert_eq!(passed.len(), 2);
        assert!(passed.contains_key("range") && passed.contains_key("x-music-owner"));
    }

    #[test]
    fn a_title_stays_inside_the_folder() {
        assert_eq!(file_name("../../.bashrc"), "bashrc");
        assert_eq!(file_name("AC/DC"), "AC DC");
        assert_eq!(file_name(".."), "Requiem");
    }

    #[test]
    fn the_file_of_the_session_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("requiem-session-{}", std::process::id()));
        private(&path, "{}").unwrap();
        private(&path, "{\"a\":1}").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn the_oldest_covers_make_room() {
        let mut covers = Covers::default();
        for n in 0..20 {
            covers.keep(n.to_string(), (None, vec![0; COVERS_MAX / 10]));
        }
        assert!(covers.size <= COVERS_MAX && covers.kept.len() == covers.order.len());
        assert!(!covers.kept.contains_key("0") && covers.kept.contains_key("19"));
    }
}
