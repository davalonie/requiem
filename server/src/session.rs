//! Read existing 1.0 sessions for stats. Issuance, renewal and OIDC belong to #77.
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

fn token<'a>(headers: &'a HeaderMap, origin: Option<&str>) -> Result<&'a str, ApiError> {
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
    let forbidden = ApiError(StatusCode::FORBIDDEN, ErrorCode::WrongSession);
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
    Ok(cookie)
}

async fn authorize(server: &Server, key: [u8; 32], headers: &HeaderMap) -> Result<(), ApiError> {
    let owner:Option<String>=server.store.facts.read(move|c|{
        Ok(c.query_row("SELECT (SELECT a.navidrome_user_id FROM accounts a JOIN sessions s ON s.account_id=a.id
            WHERE s.id=? AND s.expires_at_ms>? AND a.state='active')",(&key[..],now_ms()),|r|r.get(0))?)
    })?.await?;
    let id = owner.ok_or(ApiError::expired())?;
    if headers
        .get("x-music-owner")
        .is_some_and(|v| v.as_bytes() != id.as_bytes())
    {
        return Err(ApiError(StatusCode::CONFLICT, ErrorCode::AccountChanged));
    }
    Ok(())
}

pub async fn stats(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
) -> Result<Json<stats::Stats>, ApiError> {
    let key =
        Sha256::digest(token(&headers, server.config.public_origin.as_deref())?.as_bytes()).into();
    authorize(&server, key, &headers).await?;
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
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::StorageFailed))?;
    authorize(&server, key, &headers).await?;
    Ok(Json(sample))
}
