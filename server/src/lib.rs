//! Rust server foundation (#75). Account issuance and playback are separate integrations.
mod access;
pub use access::AccessConfig;
mod catalog;
pub mod convert;
pub mod env;
mod helper;
mod home;
mod library;
mod listening;
mod playlists;
mod providers;
mod recommend;
mod search;
mod stream;
mod updates;
pub use library::SourcesConfig;
pub mod http;
mod runtime;
mod session;
pub mod setup;
mod stats;
use axum::{http::StatusCode, response::IntoResponse};
use requiem_contract::{ContractError, ErrorCode};
use requiem_store::StoreError;
pub use runtime::{Config, Server};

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
    public_routes().layer(middleware::from_fn(security_headers))
}

fn public_routes() -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/version", get(version))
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
    let path = request.uri().path();
    let api = path.starts_with("/api/");
    let asset = path == "/"
        || [".html", ".css", ".js", ".wasm"]
            .iter()
            .any(|suffix| path.ends_with(suffix));
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let html = headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    let policy = if !api && html {
        static WEB: std::sync::LazyLock<HeaderValue> = std::sync::LazyLock::new(|| {
            HeaderValue::from_str(
                &CSP.replace("script-src 'self'", "script-src 'self' 'wasm-unsafe-eval'"),
            )
            .expect("static web policy")
        });
        WEB.clone()
    } else {
        HeaderValue::from_static(CSP)
    };
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(policy);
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
        // Only a library cover chooses its own caching (#78); everything else under /api is private.
        if response
            .extensions()
            .get::<library::KeepCacheControl>()
            .is_none()
        {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
        }
    } else if asset || html {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-store, must-revalidate"),
        );
    }
    response
}

/// An error answer: the contract code and, for the routes whose clients show it, the 0.X `detail`
/// text. Details are fixed strings, never a submitted value or an upstream body. Last, how many
/// seconds to wait before asking again, when it is known.
#[derive(Debug)]
struct ApiError(
    StatusCode,
    ErrorCode,
    Option<std::borrow::Cow<'static, str>>,
    Option<u64>,
);
impl ApiError {
    fn new(status: StatusCode, code: ErrorCode) -> Self {
        Self(status, code, None, None)
    }
    fn retry_after(mut self, seconds: u64) -> Self {
        self.3 = Some(seconds);
        self
    }
    fn detail(mut self, text: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.2 = Some(text.into());
        self
    }
    fn status(&self) -> StatusCode {
        self.0
    }
    fn expired() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, ErrorCode::SessionExpired)
    }
    fn busy() -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, ErrorCode::StorageFailed)
    }
}
impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        if err.is_busy() {
            Self::busy()
        } else {
            Self::new(StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::StorageFailed)
        }
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut error = ContractError::new(self.1);
        error.retryable = matches!(
            self.0,
            StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
        );
        let mut body = serde_json::to_value(error).unwrap_or_default();
        if let (Some(text), Some(map)) = (self.2, body.as_object_mut()) {
            map.insert("detail".into(), text.into_owned().into());
        }
        let mut response = (self.0, Json(body)).into_response();
        let unnamed = (self.0 == StatusCode::SERVICE_UNAVAILABLE).then_some(1);
        if let Some(seconds) = self.3.or(unnamed) {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

#[cfg(test)]
mod tests;
