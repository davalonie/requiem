//! Requiem 1.0 server (#75). This first slice serves the routes that need no account or library:
//! `/health` and `/api/version`, with the security headers of 0.X. Accounts (#77), library (#78),
//! audio (#83) and providers (#86) join as their reference scenarios pass.

use axum::{
    Json, Router,
    extract::Request,
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use serde::Serialize;

/// Response shapes clients rely on. Same values as 0.X until a route changes shape.
pub const API_VERSION: u32 = 1;
pub const MIN_CLIENT_API: u32 = 1;

/// The Content-Security-Policy of 0.X (middleware/main.py), byte for byte. The WASM Core will need
/// `'wasm-unsafe-eval'` in script-src (#68): record that as a deliberate difference when it lands.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline' ; font-src 'self' ; \
img-src 'self' data: https:; media-src 'self' blob:; connect-src 'self' https://accounts.spotify.com \
https://api.spotify.com; frame-ancestors 'none'; base-uri 'self'; object-src 'none'";

pub fn app() -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/version", get(version))
        .layer(middleware::from_fn(security_headers))
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

/// Liveness only: never touches Navidrome, providers or the Python helper (#75).
async fn health() -> Json<Health> {
    Json(Health { status: "ok" })
}

#[derive(Serialize)]
struct Version {
    api: u32,
    min_client_api: u32,
}

/// Without a session: the app asks before signing in.
async fn version() -> Json<Version> {
    Json(Version {
        api: API_VERSION,
        min_client_api: MIN_CLIENT_API,
    })
}

async fn security_headers(request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(CSP));
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(header::X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("DENY"));
    // no-referrer keeps a ?session= token out of the Referer header.
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("no-referrer"));
    if api {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
    }
    response
}
