use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::AiError;
use crate::mcp::McpServer;

struct HttpState {
    server: Arc<McpServer>,
    bearer_token: String,
}

/// Enforces loopback-only binding so external AI MCP never exposes mail tools on LAN/WAN.
pub fn validate_loopback_bind(addr: &str) -> Result<SocketAddr, AiError> {
    let sock: SocketAddr = addr
        .trim()
        .parse()
        .map_err(|e| AiError::InvalidConfig(format!("无效监听地址 {addr}: {e}")))?;
    if !sock.ip().is_loopback() {
        return Err(AiError::NonLoopbackBindForbidden(addr.to_owned()));
    }
    Ok(sock)
}

pub async fn serve_mcp_http_with_shutdown(
    listener: tokio::net::TcpListener,
    router: Router,
    shutdown: tokio::sync::oneshot::Receiver<()>,
) -> std::io::Result<()> {
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = shutdown.await;
        })
        .await
}

pub fn build_mcp_router(server: Arc<McpServer>, bearer_token: String) -> Result<Router, AiError> {
    if bearer_token.trim().is_empty() {
        return Err(AiError::InvalidConfig(
            "MCP HTTP Bearer Token 不能为空".into(),
        ));
    }
    let state = Arc::new(HttpState {
        server,
        bearer_token: bearer_token.trim().to_owned(),
    });
    Ok(Router::new()
        .route("/healthz", get(handle_healthz))
        .route("/mcp", post(handle_mcp_post))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(state))
}

fn with_security_headers(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn is_loopback_host_header(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host = raw.trim().to_ascii_lowercase();
    let hostname = if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']')
            .filter(|(_, after)| after.is_empty() || after.starts_with(':'))
            .map(|(ip, _)| format!("[{ip}]"))
            .unwrap_or_default()
    } else {
        host.split_once(':')
            .map(|(h, _)| h.to_owned())
            .unwrap_or(host)
    };
    matches!(hostname.as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

async fn handle_healthz(headers: HeaderMap) -> Response {
    if !is_loopback_host_header(&headers) {
        return with_security_headers((StatusCode::FORBIDDEN, "forbidden host").into_response());
    }
    with_security_headers((StatusCode::OK, Json(json!({ "status": "ok" }))).into_response())
}

async fn handle_mcp_post(
    State(state): State<Arc<HttpState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let has_proxy_header = headers.contains_key("x-forwarded-for")
        || headers.contains_key("x-real-ip")
        || headers.contains_key("forwarded");
    if has_proxy_header || !is_loopback_host_header(&headers) {
        return with_security_headers((StatusCode::FORBIDDEN, "forbidden host").into_response());
    }
    if !verify_bearer(&headers, &state.bearer_token) {
        return with_security_headers((StatusCode::UNAUTHORIZED, "unauthorized").into_response());
    }
    if !state.server.is_owner_active() {
        return with_security_headers((StatusCode::FORBIDDEN, "user disabled").into_response());
    }
    let client_name = headers
        .get("x-mcp-client")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("External HTTP MCP")
        .to_owned();
    let server = state.server.clone();
    let resp = match tokio::task::spawn_blocking(move || server.handle_jsonrpc(&client_name, &body))
        .await
    {
        Ok(Some(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(e) => {
            eprintln!("mcp worker join error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
        }
    };
    with_security_headers(resp)
}

fn verify_bearer(headers: &HeaderMap, expected: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}
