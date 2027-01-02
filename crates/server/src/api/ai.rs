#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rustmail_ai::assistant::{AiAssistKind, run_ai_assist_with_policy};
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
    let mk = state.master_key();
    let ai_cfg = match state.open_db().and_then(|db| {
        db.load_ai_settings_secure(Some(&mk))
            .map_err(|e| e.to_string())
    }) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("load ai settings failed: {e}");
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取 AI 配置失败");
        }
    };
    match run_ai_assist_with_policy(
        &ai_cfg,
        AiAssistKind::from_slug(&req.kind),
        &req.subject,
        &req.body,
        state.config.server.allow_private_mail_hosts,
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
        Err(e) => {
            tracing::warn!("ai assist failed: {e}");
            json_error(StatusCode::BAD_GATEWAY, "AI 服务请求失败，请稍后重试")
        }
    }
}

#[derive(Debug, Deserialize)]
struct ApprovalsQuery {
    status: Option<String>,
}

#[derive(serde::Serialize)]
struct ApprovalResponseItem {
    #[serde(flatten)]
    approval: rustmail_core::model::PendingAiApproval,
    sanitized_html_body: Option<String>,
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
            .map(|items| {
                items
                    .into_iter()
                    .map(|approval| {
                        let sanitized_html_body = approval
                            .draft
                            .html_body
                            .as_deref()
                            .filter(|h| !h.trim().is_empty())
                            .map(|h| {
                                rustmail_core::html::sanitize_email_html(h, false)
                                    .sandbox_document
                            });
                        ApprovalResponseItem {
                            approval,
                            sanitized_html_body,
                        }
                    })
                    .collect::<Vec<_>>()
            })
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
    let account_id = match appr.account_id {
        Some(aid) => {
            if !db.account_belongs_to(&aid, &auth.user.id).unwrap_or(false) {
                let _ =
                    db.resolve_ai_approval(&id, AiApprovalStatus::Failed, Utc::now().timestamp());
                return json_error(
                    StatusCode::FORBIDDEN,
                    "审批单指定的发件账号不可用或无权访问",
                );
            }
            aid
        }
        None => {
            let Some(aid) = db
                .list_accounts_for_user(&auth.user.id)
                .ok()
                .and_then(|v| v.into_iter().next().map(|a| a.id))
            else {
                let _ =
                    db.resolve_ai_approval(&id, AiApprovalStatus::Failed, Utc::now().timestamp());
                return json_error(StatusCode::BAD_REQUEST, "无可用发信账号");
            };
            aid
        }
    };
    let Ok(blobs) = BlobStore::new(&state.paths.blobs_dir) else {
        let _ = db.resolve_ai_approval(&id, AiApprovalStatus::Failed, Utc::now().timestamp());
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "初始化 Blob 存储失败");
    };

    let mk = state.master_key();
    match send_draft_for_account(&mut db, &blobs, &account_id, &mk, &appr.draft, true).await {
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
        let mk = state.master_key();
        let ai = db
            .load_ai_settings_secure(Some(&mk))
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
    let next_base = req.llm_base_url.trim().trim_end_matches('/').to_owned();
    if !next_base.is_empty() {
        if let Err(e) = rustmail_proto::tls::validate_outbound_http_url(
            &next_base,
            state.config.server.allow_private_mail_hosts,
        )
        .await
        {
            return json_error(StatusCode::BAD_REQUEST, format!("LLM Base URL 无效：{e}"));
        }
        if next_base.contains(['?', '#']) {
            return json_error(
                StatusCode::BAD_REQUEST,
                "LLM Base URL 不允许包含查询参数或锚点",
            );
        }
    }
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let mk = state.master_key();
        let mut ai: AiSettings = db.load_ai_settings_secure(Some(&mk)).unwrap_or_default();
        let base_changed = ai.llm_base_url.trim().trim_end_matches('/') != next_base;
        ai.llm_base_url = next_base;
        ai.llm_model = if req.llm_model.trim().is_empty() {
            "gpt-4o-mini".into()
        } else {
            req.llm_model.trim().to_owned()
        };
        if let Some(k) = req.llm_api_key.filter(|s| !s.trim().is_empty()) {
            ai.llm_api_key = k.trim().to_owned();
        } else if base_changed {
            // Clear stored API key when switching endpoint so old secrets are never sent to a new host.
            ai.llm_api_key.clear();
        }
        db.save_ai_settings_secure(&ai, Some(&mk))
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
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    if state.config.mcp.loopback_only {
        let is_loopback_peer = connect_info.is_some_and(|ci| ci.0.0.ip().is_loopback());
        let has_proxy_header = headers.contains_key("x-forwarded-for")
            || headers.contains_key("x-real-ip")
            || headers.contains_key("forwarded");
        let host_raw = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .or_else(|| uri.authority().map(|a| a.as_str()));
        let host_ok = host_raw.is_some_and(|h| {
            let low = h.trim().to_ascii_lowercase();
            let name = if let Some(rest) = low.strip_prefix('[') {
                rest.split_once(']')
                    .filter(|(_, after)| after.is_empty() || after.starts_with(':'))
                    .map(|(ip, _)| format!("[{ip}]"))
                    .unwrap_or_default()
            } else {
                low.split_once(':')
                    .map(|(a, _)| a.to_owned())
                    .unwrap_or(low)
            };
            matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]")
        });
        if !is_loopback_peer || has_proxy_header || !host_ok {
            return json_error(StatusCode::FORBIDDEN, "MCP 仅允许直连环回访问");
        }
    }
    let expected = state.config.mcp.bearer_token.as_bytes();
    let owner_uid = state.config.mcp.owner_user_id.trim().to_owned();
    if expected.is_empty() || owner_uid.is_empty() {
        return json_error(StatusCode::FORBIDDEN, "MCP 服务未正确绑定令牌或用户");
    }
    let provided = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.strip_prefix("Bearer "));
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
        let active = rustmail_core::db::MailDb::open_fast(&db_path)
            .ok()
            .and_then(|db| db.is_user_active(&owner_uid).ok())
            .unwrap_or(false);
        if !active {
            return Err(());
        }
        let server = McpServer::new_for_user(db_path, owner_uid);
        Ok(server.handle_jsonrpc(&client_name, &body))
    })
    .await
    {
        Ok(Ok(Some(resp))) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Ok(None)) => StatusCode::ACCEPTED.into_response(),
        Ok(Err(())) => json_error(StatusCode::FORBIDDEN, "用户已被禁用"),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "MCP 调用失败"),
    }
}
