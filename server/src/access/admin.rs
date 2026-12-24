//! Provision a normal Navidrome identity and one private library. No recommendation service.
use super::navidrome::{self as nd, Auth, Identity, Library, User, call};
use super::*;
use axum::{extract::Path, http::Method};
use session::Principal;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/setup", get(setup))
        .route("/api/setup/admin", post(first))
        .route("/api/admin/accounts", get(list).post(create))
        .route("/api/admin/accounts/{name}/retry", post(retry))
        .route("/api/admin/accounts/{name}/password", post(reset))
        .route("/api/admin/accounts/{name}/{action}", post(change))
}

#[derive(Serialize)]
struct Account {
    username: String,
    user_id: String,
    role: String,
    state: String,
    library_id: Option<i64>,
    created: i64,
}
const SELECT:&str="SELECT a.username,a.navidrome_user_id,a.role,a.state,l.navidrome_library_id,a.created_at_ms/1000
 FROM accounts a LEFT JOIN account_libraries p ON p.account_id=a.id AND p.access='owner'
 LEFT JOIN libraries l ON l.id=p.library_id";
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        username: r.get(0)?,
        user_id: r.get(1)?,
        role: r.get(2)?,
        state: r.get(3)?,
        library_id: r.get(4)?,
        created: r.get(5)?,
    })
}
async fn find(s: &Server, name: String) -> Result<Option<Account>> {
    Ok(s.store
        .facts
        .read(move |c| {
            Ok(
                c.query_row(&format!("{SELECT} WHERE a.username=?"), [name], row)
                    .optional()?,
            )
        })?
        .await?)
}
async fn existing(s: &Server, name: String) -> Result<Account> {
    find(s, name).await?.ok_or_else(missing)
}
pub(crate) async fn admin(s: &Server, h: &HeaderMap) -> Result<Principal> {
    let p = session::current(s, h).await?;
    if !p.admin {
        return Err(forbidden());
    }
    Ok(p)
}
async fn list(State(s): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = admin(&s, &headers).await?;
    let accounts = s
        .store
        .facts
        .read(move |c| {
            if !p.valid(c, true)? {
                return Ok(None);
            }
            let mut stmt = c.prepare(&format!("{SELECT} ORDER BY a.created_at_ms,a.id"))?;
            Ok(Some(
                stmt.query_map([], row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            ))
        })?
        .await?
        .ok_or_else(forbidden)?;
    Ok(Json(json!({"accounts":accounts})))
}
async fn setup(State(s): State<App>) -> Result<Json<Value>> {
    let needed = s.access.managed
        && s.store
            .facts
            .read(|c| {
                Ok(c.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM accounts WHERE role='admin')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })?
            .await?;
    Ok(Json(json!({"needsAdmin":needed})))
}
fn validate(login: &Login) -> Result<()> {
    if !(1..=64).contains(&login.username.chars().count())
        || !login
            .username
            .chars()
            .all(|c| c.is_alphanumeric() || "._-".contains(c))
        || matches!(login.username.as_str(), "." | "..")
        || !(8..=256).contains(&login.password.chars().count())
    {
        return Err(invalid());
    }
    Ok(())
}
async fn first(
    State(s): State<App>,
    headers: HeaderMap,
    Json(mut login): Json<Login>,
) -> Result<Response> {
    let browser = web(&s, &headers)?;
    if !s.access.managed {
        return Err(forbidden());
    }
    login.username = login.username.trim().to_owned();
    validate(&login)?;
    if s.config
        .access
        .technical_admin
        .eq_ignore_ascii_case(&login.username)
    {
        return Err(invalid());
    }
    let _guard = s.access.changes.write().await;
    let name = login.username.clone();
    let allowed = s
        .store
        .facts
        .write(move |c| {
            if c.query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE role='admin')",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(false);
            }
            c.execute(
                "INSERT OR IGNORE INTO setup_claim VALUES(1,?,?)",
                (&name, now_ms()),
            )?;
            Ok(c.query_row(
                "SELECT username=? FROM setup_claim WHERE id=1",
                [name],
                |r| r.get::<_, bool>(0),
            )?)
        })?
        .await?;
    if !allowed {
        return Err(conflict());
    }
    provision(&s, &login, None).await?;
    let (user, credential) = nd::authenticate(&s, &login).await?;
    issue(&s, user, credential).await?.response(&s, browser)
}
async fn create(
    State(s): State<App>,
    headers: HeaderMap,
    Json(login): Json<Login>,
) -> Result<Json<Account>> {
    validate(&login)?;
    let _guard = s.access.changes.write().await;
    let actor = admin(&s, &headers).await?;
    Ok(Json(provision(&s, &login, Some(actor)).await?))
}
/// The technical administrator's Subsonic grant. Only Navidrome administrators may scan, and
/// people on a managed installation are ordinary users. The caller has checked the person first.
pub(crate) async fn technical_grant(s: &Server) -> Result<Credential> {
    if !s.access.managed {
        return Err(forbidden());
    }
    let cfg = &s.config.access;
    let path = cfg
        .keys_dir
        .as_ref()
        .ok_or_else(forbidden)?
        .join("navidrome-admin.password");
    let password = tokio::fs::read_to_string(path)
        .await
        .map_err(|_| ApiError::busy())?;
    if password.trim().is_empty() {
        return Err(ApiError::busy());
    }
    Credential::from_password(&cfg.technical_admin, password.trim())
}

pub(crate) async fn technical(s: &Server) -> Result<String> {
    if !s.access.managed {
        return Err(forbidden());
    }
    let mut cached = s.access.technical.lock().await;
    if let Some((at, token)) = &*cached
        && at.elapsed().as_secs() < 3600
    {
        return Ok(token.clone());
    }
    let cfg = &s.config.access;
    let path = cfg
        .keys_dir
        .as_ref()
        .ok_or_else(forbidden)?
        .join("navidrome-admin.password");
    let password = tokio::fs::read_to_string(path)
        .await
        .map_err(|_| ApiError::busy())?;
    if password.trim().is_empty() {
        return Err(ApiError::busy());
    }
    let login = Login {
        username: cfg.technical_admin.clone(),
        password: password.trim().to_owned(),
    };
    let id: Identity = match nd::sign_in(s, &login).await {
        Err(e) if e.0 == StatusCode::UNAUTHORIZED => {
            call(
                s,
                Method::POST,
                "auth/createAdmin",
                Auth::None,
                Some(json!({"username":login.username,"password":login.password})),
            )
            .await?
        }
        other => other?,
    };
    if !id.admin || id.token.is_empty() {
        return Err(upstream());
    }
    *cached = Some((Instant::now(), id.token.clone()));
    Ok(id.token)
}

async fn provision(s: &Server, login: &Login, actor: Option<Principal>) -> Result<Account> {
    let old = find(s, login.username.clone()).await?;
    if old.as_ref().is_some_and(|a| a.library_id.is_some())
        || s.config
            .access
            .technical_admin
            .eq_ignore_ascii_case(&login.username)
    {
        return Err(conflict());
    }
    let t = technical(s).await?;
    let users: Vec<User> = call(s, Method::GET, "api/user", Auth::Bearer(&t), None).await?;
    let user = match users
        .into_iter()
        .find(|u| u.name.to_lowercase() == login.username.to_lowercase())
    {
        Some(user) => {
            if user.admin {
                return Err(conflict());
            }
            let verified = nd::sign_in(s, login).await.map_err(|e| {
                if e.0 == StatusCode::UNAUTHORIZED {
                    conflict()
                } else {
                    e
                }
            })?;
            if verified.id != user.id {
                return Err(conflict());
            }
            user
        }
        None if old.is_some() => return Err(conflict()),
        None => {
            let body = json!({"userName":login.username,"name":login.username,
                "password":login.password,"isAdmin":false});
            let created: Value =
                call(s, Method::POST, "api/user", Auth::Bearer(&t), Some(body)).await?;
            let id = created["id"].as_str().ok_or_else(upstream)?;
            nd::check_id(id)?;
            let created: User = call(
                s,
                Method::GET,
                &format!("api/user/{id}"),
                Auth::Bearer(&t),
                None,
            )
            .await?;
            if created.id != id {
                return Err(conflict());
            }
            created
        }
    };
    nd::check_id(&user.id)?;
    if user.admin
        || user.name.to_lowercase() != login.username.to_lowercase()
        || old.is_some_and(|a| a.user_id != user.id)
    {
        return Err(conflict());
    }
    let uid = user.id.clone();
    let name = user.name.clone();
    // A partial account is deliberately disabled until the library grant commits.
    let known = s
        .store
        .facts
        .write(move |c| {
            let now = now_ms();
            c.execute(
                "INSERT OR IGNORE INTO accounts
             (navidrome_user_id,username,role,state,created_at_ms,updated_at_ms)
             VALUES(?,?,'user','disabled',?,?)",
                (&uid, &name, now, now),
            )?;
            let same: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts
             WHERE navidrome_user_id=? AND username=? AND state='disabled')",
                (uid, name),
                |r| r.get(0),
            )?;
            Ok(same)
        })?
        .await?;
    if !known {
        return Err(conflict());
    }
    finish(s, &t, user, actor).await
}

async fn finish(s: &Server, t: &str, user: User, actor: Option<Principal>) -> Result<Account> {
    nd::check_id(&user.id)?;
    if user.admin {
        return Err(conflict());
    }
    let dir = s.config.music.join(&user.id);
    match tokio::fs::create_dir(&dir).await {
        Ok(()) => {}
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && tokio::fs::symlink_metadata(&dir)
                    .await
                    .is_ok_and(|m| m.is_dir()) => {}
        Err(_) => return Err(ApiError::busy()),
    }
    let path = dir.to_str().ok_or_else(invalid)?;
    let libraries: Vec<Library> =
        call(s, Method::GET, "api/library", Auth::Bearer(t), None).await?;
    let library = match libraries
        .into_iter()
        .find(|l| l.path.trim_end_matches('/') == path)
    {
        Some(lib) => lib,
        None => {
            let _: Value = call(
                s,
                Method::POST,
                "api/library",
                Auth::Bearer(t),
                Some(json!({
                    "name":format!("{} (privada)",user.name),"path":path,"defaultNewUsers":false
                })),
            )
            .await?;
            let all: Vec<Library> =
                call(s, Method::GET, "api/library", Auth::Bearer(t), None).await?;
            all.into_iter()
                .find(|l| l.path.trim_end_matches('/') == path)
                .ok_or_else(upstream)?
        }
    };
    if library.path.trim_end_matches('/') != path {
        return Err(upstream());
    }
    let _: Value = call(
        s,
        Method::PUT,
        &format!("api/user/{}/library", user.id),
        Auth::Bearer(t),
        Some(json!({"libraryIds":[library.id]})),
    )
    .await?;
    let uid = user.id;
    let accepted = s
        .store
        .facts
        .write(move |c| {
            if let Some(p) = &actor
                && !p.valid(c, true)?
            {
                return Ok(false);
            }
            let id: i64 = c.query_row(
                "SELECT id FROM accounts WHERE navidrome_user_id=? AND state='disabled'",
                [uid],
                |r| r.get(0),
            )?;
            let already_assigned: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM account_libraries p JOIN libraries l ON p.library_id=l.id
             WHERE l.navidrome_library_id=? AND p.account_id<>?)",
            (library.id, id), |r| r.get(0),
        )?;
            if already_assigned {
                return Ok(false);
            }
            c.execute(
                "INSERT INTO libraries(navidrome_library_id,name,managed) VALUES(?,?,1)
             ON CONFLICT(navidrome_library_id) DO UPDATE SET managed=1,name=excluded.name",
                (library.id, library.name),
            )?;
            c.execute(
                "INSERT INTO account_libraries
             SELECT ?,id,'owner' FROM libraries WHERE navidrome_library_id=?",
                (id, library.id),
            )?;
            let role = if actor.is_some() { "user" } else { "admin" };
            c.execute(
                "UPDATE accounts SET role=?,state='active',updated_at_ms=? WHERE id=?",
                (role, now_ms(), id),
            )?;
            if actor.is_none() {
                c.execute("DELETE FROM setup_claim", [])?;
            }
            Ok(true)
        })?
        .await?;
    if !accepted {
        return Err(forbidden());
    }
    existing(s, user.name).await
}
async fn retry(
    State(s): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Json<Account>> {
    let _guard = s.access.changes.write().await;
    let actor = admin(&s, &headers).await?;
    let a = existing(&s, name).await?;
    if a.library_id.is_some() {
        return Ok(Json(a));
    }
    let t = technical(&s).await?;
    nd::check_id(&a.user_id)?;
    let user: User = call(
        &s,
        Method::GET,
        &format!("api/user/{}", a.user_id),
        Auth::Bearer(&t),
        None,
    )
    .await?;
    if user.id != a.user_id || user.name != a.username {
        return Err(conflict());
    }
    Ok(Json(finish(&s, &t, user, Some(actor)).await?))
}

async fn change(
    State(s): State<App>,
    headers: HeaderMap,
    Path((name, action)): Path<(String, String)>,
) -> Result<Json<Account>> {
    let state = match action.as_str() {
        "enable" => "active",
        "disable" => "disabled",
        _ => return Err(missing()),
    };
    let _guard = s.access.changes.write().await;
    let actor = admin(&s, &headers).await?;
    let a = existing(&s, name.clone()).await?;
    if a.user_id == actor.uid || a.library_id.is_none() {
        return Err(conflict());
    }
    let uid = a.user_id.clone();
    let ok = s
        .store
        .facts
        .write(move |c| {
            if !actor.valid(c, true)? {
                return Ok(false);
            }
            c.execute(
                "UPDATE accounts SET state=?,updated_at_ms=? WHERE navidrome_user_id=?",
                (state, now_ms(), &a.user_id),
            )?;
            if state == "disabled" {
                c.execute(
                    "DELETE FROM sessions WHERE account_id=(
                SELECT id FROM accounts WHERE navidrome_user_id=?)",
                    [a.user_id],
                )?;
            }
            Ok(true)
        })?
        .await?;
    if !ok {
        return Err(forbidden());
    }
    if state == "disabled" {
        s.audio.copies.purge(&uid);
    }
    Ok(Json(existing(&s, name).await?))
}
#[derive(Deserialize)]
struct Password {
    password: String,
}
async fn reset(
    State(s): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<Password>,
) -> Result<Json<Value>> {
    let _guard = s.access.changes.write().await;
    let actor = admin(&s, &headers).await?;
    set_password(&s, name, body.password, Some(actor)).await?;
    Ok(Json(json!({"ok":true})))
}
pub(super) async fn set_password(
    s: &Server,
    name: String,
    password: String,
    actor: Option<Principal>,
) -> Result<()> {
    if !(8..=256).contains(&password.chars().count()) {
        return Err(invalid());
    }
    let account = existing(s, name).await?;
    let t = technical(s).await?;
    nd::check_id(&account.user_id)?;
    let path = format!("api/user/{}", account.user_id);
    let mut user: Value = call(s, Method::GET, &path, Auth::Bearer(&t), None).await?;
    if user["id"] != account.user_id
        || user["userName"] != account.username
        || user["isAdmin"] != false
    {
        return Err(conflict());
    }
    let uid = account.user_id.clone();
    // Revoke first. A timeout after the remote write must not leave the old sessions usable.
    let allowed = s.store.facts.write(move |c| {
        if let Some(p) = actor && !p.valid(c,true)? {return Ok(false);}
        c.execute("DELETE FROM sessions WHERE account_id=(SELECT id FROM accounts WHERE navidrome_user_id=?)",[account.user_id])?;
        Ok(true)
    })?.await?;
    if !allowed {
        return Err(forbidden());
    }
    s.audio.copies.forget(&uid);
    user["password"] = json!(password);
    let _: Value = call(s, Method::PUT, &path, Auth::Bearer(&t), Some(user)).await?;
    Ok(())
}
