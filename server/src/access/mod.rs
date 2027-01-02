//! Authentication and provisioning. All mutable state belongs to this server.
pub(crate) mod admin;
pub(crate) mod navidrome;
mod oidc;
#[cfg(test)]
mod tests;

use crate::{ApiError, Config, Server, session};
use axum::{
    Json, Router,
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fernet::Fernet;
use requiem_contract::ErrorCode;
use requiem_store::now_ms;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};
use tokio::sync::{Mutex, RwLock};

type Result<T> = std::result::Result<T, ApiError>;
type App = Arc<Server>;
fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, ErrorCode::WrongSession)
}
fn invalid() -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::InvalidCommand)
}
fn conflict() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, ErrorCode::AccountChanged)
}
fn missing() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, ErrorCode::UnknownEntry)
}
fn limited() -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, ErrorCode::InvalidCommand)
}
fn upstream() -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, ErrorCode::NetworkUnavailable)
}
fn random() -> Result<String> {
    let mut buf = [0; 32];
    getrandom::fill(&mut buf).map_err(|_| ApiError::busy())?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

#[derive(Clone)]
pub struct AccessConfig {
    pub keys_dir: Option<PathBuf>,
    pub secret_key_file: Option<PathBuf>,
    pub technical_admin: String,
    pub secure_cookie: bool,
    pub oidc_issuer: Option<String>,
    pub client_id: String,
    pub client_secret_file: Option<PathBuf>,
    pub group: String,
    pub android_package: String,
}
impl Default for AccessConfig {
    fn default() -> Self {
        Self {
            keys_dir: None,
            secret_key_file: None,
            technical_admin: "requiem-admin".into(),
            secure_cookie: true,
            oidc_issuer: None,
            client_id: String::new(),
            client_secret_file: None,
            group: String::new(),
            android_package: "io.github.davalonie.requiem".into(),
        }
    }
}
impl AccessConfig {
    pub(crate) fn from_env() -> io::Result<Self> {
        use crate::env::{invalid, path, text};
        let default = Self::default();
        Ok(Self {
            keys_dir: path("MUSIC_KEYS_DIR").map(Into::into),
            secret_key_file: path("MUSIC_SECRET_KEY_FILE").map(Into::into),
            technical_admin: text("MUSIC_NAVIDROME_ADMIN").unwrap_or(default.technical_admin),
            secure_cookie: match text("MUSIC_COOKIE_SECURE")
                .unwrap_or_else(|| "true".into())
                .to_lowercase()
                .as_str()
            {
                "true" => true,
                "false" => false,
                _ => return Err(invalid("MUSIC_COOKIE_SECURE")),
            },
            oidc_issuer: text("MUSIC_OIDC_ISSUER"),
            client_id: text("MUSIC_OIDC_CLIENT_ID").unwrap_or_default(),
            client_secret_file: path("MUSIC_OIDC_SECRET_FILE").map(Into::into),
            group: text("MUSIC_OIDC_GROUP").unwrap_or_default(),
            android_package: text("MUSIC_ANDROID_APPLICATION_ID")
                .unwrap_or(default.android_package),
        })
    }
}

pub(crate) struct Access {
    cipher: Fernet,
    pub(crate) managed: bool,
    // Serialise account changes with authentication, never with ordinary playback.
    changes: RwLock<()>,
    technical: Mutex<Option<(Instant, String)>>,
    failures: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
    oidc: Option<oidc::Provider>,
}
impl Access {
    pub(crate) fn open(config: &Config) -> io::Result<Self> {
        let cfg = &config.access;
        let key = cfg
            .secret_key_file
            .clone()
            .unwrap_or_else(|| config.data.join("credential.key"));
        let managed = match &cfg.keys_dir {
            Some(d) => d.join("managed").try_exists()?,
            None => false,
        };
        if config.web.try_exists()? {
            let web = config.web.canonicalize()?;
            for path in [&cfg.keys_dir, &cfg.secret_key_file, &cfg.client_secret_file]
                .into_iter()
                .flatten()
            {
                if path.canonicalize()?.starts_with(&web) {
                    return Err(io::Error::other("credentials inside web root"));
                }
            }
        }
        let unavailable = |_| io::Error::other("cannot check credential storage");
        let db = rusqlite::Connection::open_with_flags(
            config.data.join("requiem.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(unavailable)?;
        let has_private: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM libraries WHERE managed=1)",
                [],
                |r| r.get(0),
            )
            .map_err(unavailable)?;
        if !managed && has_private {
            return Err(io::Error::other(
                "managed libraries require MUSIC_KEYS_DIR and its managed marker",
            ));
        }
        let sample: Option<Vec<u8>> = db.query_row(
            "SELECT credential FROM oidc_links UNION ALL SELECT credential FROM sessions LIMIT 1",
            [], |r|r.get(0)
        ).optional().map_err(unavailable)?;
        if !key.try_exists()? && cfg.secret_key_file.is_none() {
            if sample.is_some() {
                return Err(io::Error::other("restore credential.key before starting"));
            }
            let mut opts = fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.create_new(true).write(true).open(&key)?;
            file.write_all(Fernet::generate_key().as_bytes())?;
            file.sync_all()?;
        }
        if !key.symlink_metadata()?.is_file() {
            return Err(io::Error::other("invalid key file"));
        }
        let cipher = Fernet::new(fs::read_to_string(key)?.trim())
            .ok_or_else(|| io::Error::other("invalid credential key"))?;
        if let Some(bytes) = sample {
            let mismatch =
                || io::Error::other("unable to open saved credential with the configured key");
            let value = std::str::from_utf8(&bytes).map_err(|_| mismatch())?;
            cipher.decrypt(value).map_err(|_| mismatch())?;
        }
        Ok(Self {
            cipher,
            managed,
            changes: RwLock::new(()),
            technical: Mutex::new(None),
            failures: Mutex::default(),
            oidc: oidc::Provider::open(config)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture_credential(&self) -> Vec<u8> {
        self.cipher.encrypt(b"fixture").into_bytes()
    }

    async fn check_limit(&self, ip: IpAddr) -> Result<()> {
        let mut map = self.failures.lock().await;
        map.retain(|_, q| {
            while q.front().is_some_and(|t| t.elapsed().as_secs() >= 300) {
                q.pop_front();
            }
            !q.is_empty()
        });
        if map.get(&ip).is_some_and(|q| q.len() >= 8)
            || (!map.contains_key(&ip) && map.len() >= 2048)
        {
            return Err(limited());
        }
        Ok(())
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me))
        .merge(admin::routes())
        .merge(oidc::routes())
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
}

/// Axum's extractor errors may quote a submitted value. Keep only the status.
pub(crate) async fn redact_rejection(response: Response) -> Response {
    if response.status().is_client_error()
        && response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| v.as_bytes().starts_with(b"text/plain"))
    {
        return ApiError::new(response.status(), ErrorCode::InvalidCommand).into_response();
    }
    response
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}
impl Login {
    fn validate(&self) -> Result<()> {
        if self.username.is_empty()
            || self.username.chars().count() > 128
            || self.password.is_empty()
            || self.password.chars().count() > 1024
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// A Subsonic grant: the legacy salted digest, never the password.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Credential {
    pub(crate) username: String,
    salt: String,
    token: String,
}
impl Credential {
    fn derive(login: &Login) -> Result<Self> {
        // Only the Subsonic protocol uses this legacy digest. Session IDs use SHA-256.
        let salt = random()?;
        let mut hash = md5::Md5::new();
        hash.update(login.password.as_bytes());
        hash.update(salt.as_bytes());
        let token = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            username: login.username.clone(),
            salt,
            token,
        })
    }
    fn seal(&self, s: &Server) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|_| invalid())?;
        Ok(s.access.cipher.encrypt(&bytes).into_bytes())
    }
    /// Subsonic authentication parameters. Requiem's own values always replace a client's.
    pub(crate) fn params(&self) -> [(&'static str, &str); 6] {
        [
            ("u", self.username.as_str()),
            ("t", self.token.as_str()),
            ("s", self.salt.as_str()),
            ("v", "1.16.1"),
            ("c", "requiem"),
            ("f", "json"),
        ]
    }
    pub(crate) fn from_password(username: &str, password: &str) -> Result<Self> {
        Self::derive(&Login {
            username: username.to_owned(),
            password: password.to_owned(),
        })
    }
    pub(crate) fn open(s: &Server, bytes: &[u8]) -> Result<Self> {
        let value = std::str::from_utf8(bytes).map_err(|_| forbidden())?;
        let json = s.access.cipher.decrypt(value).map_err(|_| forbidden())?;
        serde_json::from_slice(&json).map_err(|_| forbidden())
    }
}

fn web(server: &Server, headers: &HeaderMap) -> Result<bool> {
    let web = headers.get("x-music-client").is_some_and(|s| s == "web");
    if web {
        session::check_web(headers, server.config.public_origin.as_deref())?;
    }
    Ok(web)
}

const DAY: i64 = 86_400_000;
pub(super) const TTL: i64 = 30 * DAY;
fn cookie(server: &Server, token: &str) -> Result<HeaderValue> {
    let secure = if server.config.access.secure_cookie {
        "; Secure"
    } else {
        ""
    };
    let ttl = if token.is_empty() { 0 } else { TTL / 1000 };
    HeaderValue::from_str(&format!(
        "music_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={ttl}{secure}"
    ))
    .map_err(|_| invalid())
}

struct Issued {
    token: String,
    username: String,
    uid: String,
}
impl Issued {
    fn response(self, server: &Server, web: bool) -> Result<Response> {
        let mut body = json!({"username":self.username,"userId":self.uid});
        if !web {
            body["sessionId"] = json!(self.token);
        }
        let mut response = Json(body).into_response();
        if web {
            response
                .headers_mut()
                .insert(header::SET_COOKIE, cookie(server, &self.token)?);
        }
        Ok(response)
    }
}

/// Inside the session write transaction. Perform all identity checks before
/// changing rows so even an application-level refusal cannot commit a partial grant.
fn authorize_identity(
    c: &rusqlite::Connection,
    user: navidrome::User,
    managed: bool,
    now: i64,
) -> requiem_store::Result<Result<i64>> {
    let old: Option<(i64, String, String)> = c
        .query_row(
            "SELECT id, username, state FROM accounts WHERE navidrome_user_id=?",
            [&user.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let reused: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE username=? AND navidrome_user_id<>?)",
        (&user.name, &user.id),
        |r| r.get(0),
    )?;
    if reused {
        return Ok(Err(conflict()));
    }
    let id = match old {
        Some((_, _, state)) if state != "active" => return Ok(Err(forbidden())),
        Some((id, old_name, _)) => {
            if managed {
                let allowed: Option<i64> = c
                    .query_row(
                        "SELECT l.navidrome_library_id FROM libraries l
                     JOIN account_libraries p ON p.library_id=l.id
                     WHERE p.account_id=? AND p.access='owner' AND l.managed=1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if user.admin || user.libraries.len() != 1 || allowed != Some(user.libraries[0].id)
                {
                    return Ok(Err(forbidden()));
                }
            }
            if old_name != user.name {
                c.execute(
                    "UPDATE accounts SET username=?,updated_at_ms=? WHERE id=?",
                    (&user.name, now, id),
                )?;
                c.execute("DELETE FROM sessions WHERE account_id=?", [id])?;
            }
            id
        }
        None if managed => return Ok(Err(forbidden())),
        None => {
            c.execute("INSERT INTO accounts(navidrome_user_id,username,role,state,created_at_ms,updated_at_ms)
                       VALUES(?,?,'user','active',?,?)", (&user.id,&user.name,now,now))?;
            c.last_insert_rowid()
        }
    };
    if !managed {
        c.execute("DELETE FROM account_libraries WHERE account_id=?", [id])?;
        for lib in user.libraries {
            c.execute(
                "INSERT INTO libraries(navidrome_library_id,name,managed) VALUES(?,?,0)
                       ON CONFLICT(navidrome_library_id) DO UPDATE SET name=excluded.name",
                (lib.id, lib.name),
            )?;
            c.execute(
                "INSERT INTO account_libraries
                       SELECT ?,id,'read' FROM libraries WHERE navidrome_library_id=?",
                (id, lib.id),
            )?;
        }
    }
    Ok(Ok(id))
}

async fn issue(s: &Server, user: navidrome::User, credential: Credential) -> Result<Issued> {
    if s.access.managed {
        let [library] = &user.libraries[..] else {
            return Err(forbidden());
        };
        let folder = navidrome::folder(s, library).await?;
        if std::path::Path::new(&folder) != s.config.music.join(&user.id) {
            return Err(forbidden());
        }
    }
    let token = random()?;
    let key: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    let sealed = credential.seal(s)?;
    let issued = Issued {
        token,
        username: user.name.clone(),
        uid: user.id.clone(),
    };
    let managed = s.access.managed;
    s.store
        .facts
        .write(move |c| {
            let now = now_ms();
            let id = match authorize_identity(c, user, managed, now)? {
                Ok(id) => id,
                Err(refusal) => return Ok(Err(refusal)),
            };
            c.execute(
                "INSERT INTO sessions VALUES(?,?,?,1,?,?)",
                (&key[..], id, sealed, now, now + TTL),
            )?;
            Ok(Ok(()))
        })?
        .await??;
    Ok(issued)
}

async fn login(
    State(s): State<App>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Json(login): Json<Login>,
) -> Result<Response> {
    let browser = web(&s, &headers)?;
    login.validate()?;
    let ip = peer.map_or(IpAddr::from([127, 0, 0, 1]), |p| p.0.0.ip());
    s.access.check_limit(ip).await?;
    let _guard = s.access.changes.read().await;
    let verified = navidrome::authenticate(&s, &login).await;
    let (user, credential) = match verified {
        Err(e) if e.0 == StatusCode::UNAUTHORIZED => {
            let mut map = s.access.failures.lock().await;
            if map.len() < 2048 || map.contains_key(&ip) {
                let q = map.entry(ip).or_default();
                if q.len() < 8 {
                    q.push_back(Instant::now());
                }
            }
            return Err(e);
        }
        other => other?,
    };
    s.access.failures.lock().await.remove(&ip);
    issue(&s, user, credential).await?.response(&s, browser)
}

async fn me(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let user = session::current(&s, &headers).await?;
    Ok(Json(
        json!({"username":user.name,"userId":user.uid,"admin":user.admin}),
    ))
}

async fn logout(State(s): State<App>, headers: HeaderMap) -> Result<Response> {
    let user = session::current(&s, &headers).await?;
    let last = s
        .store
        .facts
        .write(move |c| {
            c.execute("DELETE FROM sessions WHERE id=?", [&user.key[..]])?;
            Ok(c.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sessions WHERE account_id=? AND expires_at_ms>?)",
                (user.id, now_ms()),
                |r| r.get(0),
            )?)
        })?
        .await?;
    // Another device of the same person may be listening.
    if last {
        s.audio.copies.forget(&user.uid);
    }
    let mut response = Json(json!({"ok":true})).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie(&s, "")?);
    Ok(response)
}

impl Server {
    /// Operator-only, offline. The server lock prevents a second writer.
    pub async fn account_command(&self, args: &[String]) -> io::Result<()> {
        let result = match args {
            [command, name] if command == "reset-password" => {
                let password = rpassword::prompt_password("New password: ")?;
                if password != rpassword::prompt_password("Repeat password: ")? {
                    return Err(io::Error::other("the two passwords are different"));
                }
                admin::set_password(self, name.clone(), password, None).await
            }
            [command, username, uid, subject] if command == "bind-oidc" => {
                let password = rpassword::prompt_password("Navidrome password: ")?;
                oidc::bind(
                    self,
                    Login {
                        username: username.clone(),
                        password,
                    },
                    uid.clone(),
                    subject.clone(),
                )
                .await
            }
            _ => {
                return Err(io::Error::other(
                    "usage: requiem-server reset-password USER | bind-oidc USER NAVIDROME_ID SUBJECT",
                ));
            }
        };
        result.map_err(|e| {
            io::Error::other(match e.status() {
                StatusCode::NOT_FOUND => "there is no such account here",
                StatusCode::UNPROCESSABLE_ENTITY => "a password has 8 to 256 characters",
                StatusCode::TOO_MANY_REQUESTS => {
                    "Navidrome refuses more sign-ins for now: wait half a minute and try again"
                }
                StatusCode::UNAUTHORIZED => "Navidrome refused that password",
                StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE => {
                    "Navidrome does not answer: it must be running"
                }
                _ => "account operation refused; check the identity, credentials and configuration",
            })
        })
    }
}
