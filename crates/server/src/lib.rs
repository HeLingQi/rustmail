#![forbid(unsafe_code)]

pub mod api;
pub mod assets;
pub mod auth;
pub mod config;
pub mod oauth_connect;
pub mod rate_limit;
pub mod state;
pub mod tls;
pub mod worker;

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, HeaderName, HeaderValue, REFERRER_POLICY,
    STRICT_TRANSPORT_SECURITY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use tower::ServiceBuilder;

use crate::state::AppState;

const SPA_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; font-src 'self' data:; connect-src 'self'; frame-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

pub fn build_app(state: Arc<AppState>) -> Router {
    let mut app = Router::new()
        .route("/api/healthz", get(api::system::healthz))
        .route("/privacy", get(assets::serve_privacy))
        .route("/terms", get(assets::serve_terms))
        .merge(api::auth::router())
        .merge(api::accounts::router())
        .merge(api::mail::router())
        .merge(api::crm::router())
        .merge(api::campaigns::router())
        .merge(api::tracking::router())
        .merge(api::ai::router())
        .merge(api::system::router())
        .fallback(assets::serve_spa);

    if state.config.mcp.enabled {
        app = app.route("/mcp", axum::routing::post(api::ai::mcp_http_handler));
    }

    let cookie_secure = state.cookie_secure;
    app.layer(
        ServiceBuilder::new()
            .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
            .layer(middleware::from_fn(move |req, next: Next| {
                security_headers_middleware(req, next, cookie_secure)
            })),
    )
    .with_state(state)
}

async fn security_headers_middleware(
    req: axum::extract::Request,
    next: Next,
    https_mode: bool,
) -> Response {
    let path = req.uri().path().to_owned();
    let is_api = path.starts_with("/api/");
    let is_public_tracker = path.starts_with("/o/") || path.starts_with("/c/");
    let is_asset = path.starts_with("/assets/");
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();

    headers
        .entry(X_CONTENT_TYPE_OPTIONS)
        .or_insert_with(|| HeaderValue::from_static("nosniff"));
    headers
        .entry(REFERRER_POLICY)
        .or_insert_with(|| HeaderValue::from_static("no-referrer"));
    headers
        .entry(HeaderName::from_static("permissions-policy"))
        .or_insert_with(|| HeaderValue::from_static("camera=(), microphone=(), geolocation=()"));

    if !is_public_tracker {
        headers
            .entry(X_FRAME_OPTIONS)
            .or_insert_with(|| HeaderValue::from_static("DENY"));
    }
    if is_api {
        headers
            .entry(CACHE_CONTROL)
            .or_insert_with(|| HeaderValue::from_static("no-store"));
    } else if !is_public_tracker && !is_asset {
        headers
            .entry(CONTENT_SECURITY_POLICY)
            .or_insert_with(|| HeaderValue::from_static(SPA_CSP));
    }
    if https_mode {
        headers
            .entry(STRICT_TRANSPORT_SECURITY)
            .or_insert_with(|| HeaderValue::from_static("max-age=31536000; includeSubDomains"));
    }
    resp
}
