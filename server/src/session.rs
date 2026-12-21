//! Resolve the live account for each client and recheck after deferred work.
use crate::{ApiError, Server, stats};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use requiem_contract::ErrorCode;
use requiem_store::now_ms;
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// `media`: an audio or image read the browser makes by itself (`<audio>`, `<img>`), which cannot
/// carry `X-Music-Client`. As in 0.X, only GET and HEAD of audio and covers are read that way;
/// every other route, Subsonic's mutations behind GET included, keeps the check.
fn read_token<'a>(
    headers: &'a HeaderMap,
    origin: Option<&str>,
    media: bool,
) -> Result<&'a str, ApiError> {
    let get = |key: &str| headers.get(key).and_then(|v| v.to_str().ok());
    if let Some(id) = get("x-session-id").filter(|s| !s.is_empty()) {
        return Ok(id);
    }
    let cookie = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(';'))
        .find_map(|s| s.trim().strip_prefix("music_session="))
        .filter(|s| !s.is_empty())
        .ok_or(ApiError::expired())?;
    if !media {
        check_web(headers, origin)?;
    }
    Ok(cookie)
}

pub(crate) fn check_web(headers: &HeaderMap, origin: Option<&str>) -> Result<(), ApiError> {
    let get = |key: &str| headers.get(key).and_then(|v| v.to_str().ok());
    let forbidden = ApiError::new(StatusCode::FORBIDDEN, ErrorCode::WrongSession);
    if get("x-music-client") != Some("web") {
        return Err(forbidden);
    }
    if let Some(raw) = headers.get(header::ORIGIN) {
        let expected = origin
            .map(str::to_owned)
            .or_else(|| get("host").map(|host| format!("http://{host}")));
        if raw.to_str().ok().map(|s| s.trim_end_matches('/'))
            != expected.as_deref().map(|s| s.trim_end_matches('/'))
            || expected.is_none()
        {
            return Err(forbidden);
        }
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Principal {
    pub key: [u8; 32],
    pub id: i64,
    pub uid: String,
    pub name: String,
    pub admin: bool,
    managed: bool,
}
impl Principal {
    pub fn valid(&self, c: &rusqlite::Connection, admin: bool) -> requiem_store::Result<bool> {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN accounts a ON a.id=s.account_id
             WHERE s.id=? AND s.account_id=? AND a.navidrome_user_id=? AND a.state='active'
             AND s.expires_at_ms>? AND (?=0 OR a.role='admin')
             AND (?=0 OR EXISTS(SELECT 1 FROM account_libraries p
                 WHERE p.account_id=a.id AND p.access='owner')))",
            (
                &self.key[..],
                self.id,
                &self.uid,
                now_ms(),
                admin,
                self.managed,
            ),
            |r| r.get(0),
        )?)
    }
}

pub(crate) async fn current(server: &Server, headers: &HeaderMap) -> Result<Principal, ApiError> {
    Ok(resolve(server, headers, false).await?.0)
}

/// The account of a media read (GET or HEAD of audio or a cover): see [`read_token`].
pub(crate) async fn media(server: &Server, headers: &HeaderMap) -> Result<Principal, ApiError> {
    Ok(resolve(server, headers, true).await?.0)
}

/// [`grant`] for a media read.
pub(crate) async fn media_grant(
    server: &Server,
    headers: &HeaderMap,
) -> Result<(Principal, crate::access::Credential), ApiError> {
    let (p, sealed) = resolve(server, headers, true).await?;
    Ok((p, crate::access::Credential::open(server, &sealed)?))
}

/// The live account and the Subsonic grant of this session, for calls made on the person's behalf.
pub(crate) async fn grant(
    server: &Server,
    headers: &HeaderMap,
) -> Result<(Principal, crate::access::Credential), ApiError> {
    let (p, sealed) = resolve(server, headers, false).await?;
    Ok((p, crate::access::Credential::open(server, &sealed)?))
}

async fn resolve(
    server: &Server,
    headers: &HeaderMap,
    media: bool,
) -> Result<(Principal, Vec<u8>), ApiError> {
    use rusqlite::OptionalExtension;
    let key: [u8; 32] = Sha256::digest(
        read_token(headers, server.config.public_origin.as_deref(), media)?.as_bytes(),
    )
    .into();
    let managed = server.access.managed;
    let (p, expires, sealed) = server
        .store
        .facts
        .read(move |c| {
            let user = c
                .query_row(
                    "SELECT a.id,a.navidrome_user_id,a.username,a.role='admin',s.expires_at_ms,
                     s.credential FROM accounts a JOIN sessions s ON s.account_id=a.id
                     WHERE s.id=? AND s.expires_at_ms>? AND a.state='active'
                     AND (?=0 OR EXISTS(SELECT 1 FROM account_libraries p
                         WHERE p.account_id=a.id AND p.access='owner'))",
                    (&key[..], now_ms(), managed),
                    |r| {
                        let principal = Principal {
                            key,
                            managed,
                            id: r.get(0)?,
                            uid: r.get(1)?,
                            name: r.get(2)?,
                            admin: managed && r.get(3)?,
                        };
                        Ok((principal, r.get::<_, i64>(4)?, r.get::<_, Vec<u8>>(5)?))
                    },
                )
                .optional()?;
            Ok(user)
        })?
        .await?
        .ok_or(ApiError::expired())?;
    if headers
        .get("x-music-owner")
        .is_some_and(|v| v.as_bytes() != p.uid.as_bytes())
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            ErrorCode::AccountChanged,
        ));
    }
    let now = now_ms();
    if expires <= now + crate::access::TTL - 86_400_000 {
        let changed = server
            .store
            .facts
            .write(move |c| {
                Ok(c.execute(
            "UPDATE sessions SET expires_at_ms=max(expires_at_ms,?) WHERE id=? AND expires_at_ms>?
             AND EXISTS(SELECT 1 FROM accounts WHERE id=sessions.account_id AND state='active')",
            (now+crate::access::TTL,&key[..],now_ms()))?)
            })?
            .await?;
        if changed == 0 {
            return Err(ApiError::expired());
        }
    }
    Ok((p, sealed))
}

pub async fn stats(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
) -> Result<Json<stats::Stats>, ApiError> {
    let p = current(&server, &headers).await?;
    let permit = server
        .blocking
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::busy())?;
    let path = server.config.music.clone();
    let sample = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        stats::sample(&path)
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::StorageFailed))?;
    if !server.store.facts.read(move |c| p.valid(c, false))?.await? {
        return Err(ApiError::expired());
    }
    Ok(Json(sample))
}
