use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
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
        .route(
            "/healthz",
            get(|| async { (StatusCode::OK, Json(json!({ "status": "ok" }))) }),
        )
        .route("/mcp", post(handle_mcp_post))
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .with_state(state))
}

async fn handle_mcp_post(
    State(state): State<Arc<HttpState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !verify_bearer(&headers, &state.bearer_token) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let client_name = headers
        .get("x-mcp-client")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("External HTTP MCP")
        .to_owned();
    let server = state.server.clone();
    match tokio::task::spawn_blocking(move || server.handle_jsonrpc(&client_name, &body)).await {
        Ok(Some(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(e) => {
            eprintln!("mcp worker join error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
        }
    }
}

fn verify_bearer(headers: &HeaderMap, expected: &str) -> bool {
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
