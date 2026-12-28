#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rustmail_ai::assistant::{AiAssistKind, run_ai_assist};
use rustmail_ai::mcp::McpServer;
use rustmail_core::blob::BlobStore;
use rustmail_core::model::{AiApprovalStatus, AiAuditLog, AiSettings};
use rustmail_proto::service::send_draft_for_account;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::{AdminContext, AuthContext, constant_time_eq, json_error};
use crate::state::AppState;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/ai/assist", post(assist))
        .route("/api/ai/approvals", get(list_approvals))
        .route("/api/ai/approvals/{id}/approve", post(approve))
        .route("/api/ai/approvals/{id}/reject", post(reject))
        .route("/api/ai/audit-logs", get(list_audit_logs))
        .route("/api/ai/settings", get(get_settings).put(update_settings))
}

#[derive(Debug, Deserialize)]
struct AssistRequest {
    kind: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    body: String,
}

async fn assist(
    State(state): State<Arc<AppState>>,
    _auth: AuthContext,
    Json(req): Json<AssistRequest>,
) -> Response {
    let ai_cfg = match state.open_db().and_then(|db| {
        db.load_ai_settings_secure(Some(&state.master_key))
            .map_err(|e| e.to_string())
    }) {
        Ok(c) => c,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    match run_ai_assist(
        &ai_cfg,
        AiAssistKind::from_slug(&req.kind),
        &req.subject,
        &req.body,
    )
    .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(json!({
                "output": out.output,
                "model_label": out.model_label,
            })),
        )
            .into_response(),
        Err(e) => json_error(StatusCode::BAD_GATEWAY, format!("AI 处理失败：{e}")),
    }
}

#[derive(Debug, Deserialize)]
struct ApprovalsQuery {
    status: Option<String>,
}

async fn list_approvals(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Query(q): Query<ApprovalsQuery>,
) -> Response {
    let status_filter = q.status.as_deref().and_then(|s| match s {
        "pending" => Some(AiApprovalStatus::Pending),
        "approved" => Some(AiApprovalStatus::Approved),
        "rejected" => Some(AiApprovalStatus::Rejected),
        "sent" => Some(AiApprovalStatus::Sent),
        "failed" => Some(AiApprovalStatus::Failed),
        _ => None,
    });
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_ai_approvals_for_user(&uid, status_filter, 100)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "approvals": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取审批队列失败"),
    }
}

async fn approve(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let mut db = match state.open_db() {
        Ok(d) => d,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if !db
        .ai_approval_belongs_to(&id, &auth.user.id)
        .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "审批单不存在");
    }
    let Some(appr) = db.get_ai_approval(&id).ok().flatten() else {
        return json_error(StatusCode::NOT_FOUND, "审批单不存在");
    };
    let now = Utc::now().timestamp();
    if !db
        .resolve_ai_approval(&id, AiApprovalStatus::Approved, now)
        .unwrap_or(false)
    {
        return json_error(StatusCode::CONFLICT, "审批单已处理，禁止重复发送");
    }
    let Some(account_id) = appr
        .account_id
        .filter(|aid| db.account_belongs_to(aid, &auth.user.id).unwrap_or(false))
        .or_else(|| {
            db.list_accounts_for_user(&auth.user.id)
                .ok()
                .and_then(|v| v.into_iter().next().map(|a| a.id))
        })
    else {
        let _ = db.resolve_ai_approval(&id, AiApprovalStatus::Failed, Utc::now().timestamp());
        return json_error(StatusCode::BAD_REQUEST, "无可用发信账号");
    };
    let Ok(blobs) = BlobStore::new(&state.paths.blobs_dir) else {
        let _ = db.resolve_ai_approval(&id, AiApprovalStatus::Failed, Utc::now().timestamp());
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "初始化 Blob 存储失败");
    };

    match send_draft_for_account(
        &mut db,
        &blobs,
        &account_id,
        &state.master_key,
        &appr.draft,
        true,
    )
    .await
    {
        Ok(msg_id) => {
            let _ = db.resolve_ai_approval(&id, AiApprovalStatus::Sent, Utc::now().timestamp());
            let _ = db.insert_ai_audit_log_for_user(
                &auth.user.id,
                &AiAuditLog {
                    id: format!("audit-{}", Uuid::new_v4().simple()),
                    client_name: auth.user.username,
                    tool_name: "approve_send".into(),
                    payload_json: json!({ "approval_id": id }).to_string(),
                    result_summary: format!("人工批准并已发送 {msg_id}"),
                    created_at: Utc::now().timestamp(),
                },
            );
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "message_id": msg_id })),
            )
                .into_response()
        }
        Err(e) => {
            let _ = db.resolve_ai_approval(&id, AiApprovalStatus::Failed, Utc::now().timestamp());
            json_error(StatusCode::BAD_GATEWAY, format!("审批发送失败：{e}"))
        }
    }
}

async fn reject(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.ai_approval_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("审批单不存在".into());
        }
        let ok = db
            .resolve_ai_approval(&id, AiApprovalStatus::Rejected, Utc::now().timestamp())
            .map_err(|e| e.to_string())?;
        if ok {
            let _ = db.insert_ai_audit_log_for_user(
                &uid,
                &AiAuditLog {
                    id: format!("audit-{}", Uuid::new_v4().simple()),
                    client_name: auth.user.username,
                    tool_name: "reject_send".into(),
                    payload_json: json!({ "approval_id": id }).to_string(),
                    result_summary: "人工拒绝发送".into(),
                    created_at: Utc::now().timestamp(),
                },
            );
        }
        Ok::<_, String>(ok)
    })
    .await;
    match res {
        Ok(Ok(true)) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Ok(false)) => json_error(StatusCode::CONFLICT, "审批单已处理或不存在"),
        Ok(Err(e)) if e == "审批单不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "拒绝审批单失败"),
    }
}

async fn list_audit_logs(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_ai_audit_logs_for_user(&uid, 100)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(logs)) => (StatusCode::OK, Json(json!({ "logs": logs }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取审计日志失败"),
    }
}

async fn get_settings(State(state): State<Arc<AppState>>, _admin: AdminContext) -> Response {
    let mcp_enabled = state.config.mcp.enabled;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let ai = db
            .load_ai_settings_secure(Some(&state.master_key))
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(json!({
            "mcp_enabled": mcp_enabled,
            "llm_base_url": ai.llm_base_url,
            "llm_model": ai.llm_model,
            "has_llm_api_key": !ai.llm_api_key.is_empty(),
        }))
    })
    .await;
    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取 AI 配置失败"),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateAiSettingsRequest {
    llm_base_url: String,
    llm_model: String,
    #[serde(default)]
    llm_api_key: Option<String>,
}

async fn update_settings(
    State(state): State<Arc<AppState>>,
    _admin: AdminContext,
    Json(req): Json<UpdateAiSettingsRequest>,
) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let mut ai: AiSettings = db
            .load_ai_settings_secure(Some(&state.master_key))
            .unwrap_or_default();
        ai.llm_base_url = req.llm_base_url.trim().to_owned();
        ai.llm_model = if req.llm_model.trim().is_empty() {
            "gpt-4o-mini".into()
        } else {
            req.llm_model.trim().to_owned()
        };
        if let Some(k) = req.llm_api_key.filter(|s| !s.trim().is_empty()) {
            ai.llm_api_key = k.trim().to_owned();
        }
        db.save_ai_settings_secure(&ai, Some(&state.master_key))
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存 AI 配置失败"),
    }
}

pub async fn mcp_http_handler(
    State(state): State<Arc<AppState>>,
    connect_info: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if state.config.mcp.loopback_only {
        let is_loopback_peer = connect_info.is_none_or(|ci| ci.0.0.ip().is_loopback());
        let host_ok = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|h| {
                let low = h.trim().to_ascii_lowercase();
                let name = if let Some(rest) = low.strip_prefix('[') {
                    rest.split_once(']')
                        .map(|(ip, _)| format!("[{ip}]"))
                        .unwrap_or_default()
                } else {
                    low.split_once(':')
                        .map(|(a, _)| a.to_owned())
                        .unwrap_or(low)
                };
                matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]")
            });
        if !is_loopback_peer || !host_ok {
            return json_error(StatusCode::FORBIDDEN, "MCP 仅允许环回访问");
        }
    }
    let provided = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.strip_prefix("Bearer "));
    let expected = state.config.mcp.bearer_token.as_bytes();
    if !provided.is_some_and(|tok| constant_time_eq(tok.as_bytes(), expected)) {
        return json_error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let client_name = headers
        .get("x-mcp-client")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("External HTTP MCP")
        .to_owned();
    let db_path = state.paths.db_path.clone();
    match tokio::task::spawn_blocking(move || {
        let server = McpServer::new(db_path);
        server.handle_jsonrpc(&client_name, &body)
    })
    .await
    {
        Ok(Some(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "MCP 调用失败"),
    }
}
