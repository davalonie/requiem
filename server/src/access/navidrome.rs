//! Strictly server-configured Navidrome. No caller-supplied headers or upstream error bodies.
use super::*;
use axum::http::Method;
use serde::de::DeserializeOwned;

#[derive(Deserialize)]
pub(super) struct Library {
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
}
#[derive(Deserialize)]
pub(super) struct User {
    pub id: String,
    #[serde(rename = "userName")]
    pub name: String,
    #[serde(rename = "isAdmin")]
    pub admin: bool,
    #[serde(default)]
    pub libraries: Vec<Library>,
}
pub(super) fn check_id(uid: &str) -> Result<()> {
    if uid.is_empty()
        || uid.len() > 128
        || !uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(upstream());
    }
    Ok(())
}

pub(crate) enum Auth<'a> {
    None,
    Bearer(&'a str),
    Proxy(&'a str),
}
pub(crate) async fn call<T: DeserializeOwned>(
    s: &Server,
    method: Method,
    path: &str,
    auth: Auth<'_>,
    body: Option<Value>,
) -> Result<T> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    match auth {
        Auth::Bearer(t) => {
            headers.insert(
                "x-nd-authorization",
                HeaderValue::from_str(&format!("Bearer {t}")).map_err(|_| upstream())?,
            );
        }
        Auth::Proxy(name) => {
            headers.insert(
                "x-requiem-user",
                HeaderValue::from_str(name).map_err(|_| upstream())?,
            );
        }
        Auth::None => {}
    }
    let request = body
        .map(|b| serde_json::to_vec(&b))
        .transpose()
        .map_err(|_| invalid())?;
    let r = s
        .clients
        .library_request(method, path, headers, request)
        .await
        .map_err(|_| upstream())?;
    match r.status {
        200..=299 => serde_json::from_slice(if r.body.is_empty() { b"null" } else { &r.body })
            .map_err(|_| upstream()),
        401 if path == "auth/login" => Err(ApiError::expired()),
        401 | 403 | 404 if matches!(auth, Auth::Proxy(_)) => Err(forbidden()),
        429 => Err(limited()),
        _ => Err(upstream()),
    }
}
#[derive(Deserialize)]
pub(super) struct Identity {
    pub id: String,
    pub token: String,
    #[serde(rename = "isAdmin", default)]
    pub admin: bool,
}
pub(super) async fn sign_in(s: &Server, login: &Login) -> Result<Identity> {
    let identity: Identity = call(
        s,
        Method::POST,
        "auth/login",
        Auth::None,
        Some(json!({"username":login.username,"password":login.password})),
    )
    .await?;
    check_id(&identity.id)?;
    if identity.token.is_empty() {
        return Err(upstream());
    }
    Ok(identity)
}

/// Where a person's library is. Since 0.66.0 Navidrome only tells it to its administrators, so what a person's own
/// account leaves out is asked with the technical one. Nothing when it is not there.
pub(super) async fn folder(s: &Server, library: &Library) -> Result<String> {
    if !library.path.is_empty() {
        return Ok(library.path.clone());
    }
    let token = admin::technical(s).await?;
    let all: Vec<Library> = call(s, Method::GET, "api/library", Auth::Bearer(&token), None).await?;
    let found = all.into_iter().find(|l| l.id == library.id);
    Ok(found.map(|l| l.path).unwrap_or_default())
}

pub(super) async fn ping(s: &Server, grant: &Credential) -> Result<()> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    let body = serde_urlencoded::to_string([
        ("u", grant.username.as_str()),
        ("s", &grant.salt),
        ("t", &grant.token),
        ("v", "1.16.1"),
        ("c", "requiem"),
        ("f", "json"),
    ])
    .map_err(|_| invalid())?;
    let r = s
        .clients
        .library_request(Method::POST, "rest/ping", headers, Some(body.into_bytes()))
        .await
        .map_err(|_| upstream())?;
    if r.status != 200 {
        return Err(upstream());
    }
    let body: Value = serde_json::from_slice(&r.body).map_err(|_| upstream())?;
    match body["subsonic-response"]["status"].as_str() {
        Some("ok") => Ok(()),
        Some("failed") => Err(forbidden()),
        _ => Err(upstream()),
    }
}
pub(super) async fn authenticate(s: &Server, login: &Login) -> Result<(User, Credential)> {
    let identity = sign_in(s, login).await?;
    let user: User = call(
        s,
        Method::GET,
        &format!("api/user/{}", identity.id),
        Auth::Bearer(&identity.token),
        None,
    )
    .await?;
    if user.id != identity.id || user.name.to_lowercase() != login.username.to_lowercase() {
        return Err(conflict());
    }
    let mut grant = Credential::derive(login)?;
    grant.username.clone_from(&user.name);
    ping(s, &grant).await?;
    Ok((user, grant))
}
