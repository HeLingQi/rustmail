#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, LOCATION};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use chrono::Utc;
use rustmail_core::model::{PublicUser, UserRole};
use rustmail_core::vault::{VaultEnvelope, decrypt_secret_with_aad, encrypt_secret_with_aad};
use serde::Deserialize;
use serde_json::json;

use crate::auth::{
    AdminContext, AuthContext, OAUTH_NONCE_COOKIE_NAME, SESSION_COOKIE_NAME, build_clear_cookie,
    build_clear_oauth_nonce_cookie, build_oauth_nonce_cookie, build_session_cookie,
    check_same_origin, constant_time_eq, extract_cookie, generate_random_token, hash_session_token,
    issue_session, json_error, set_cookie_header,
};
use crate::oauth_connect::{build_authorize_url, generate_pkce_s256};
use crate::rate_limit::extract_client_ip;
use crate::state::{AppState, PendingConnectFlow, PendingLoginTicket};

const MAX_PENDING_FLOWS: usize = 1024;
const MAX_PENDING_TICKETS: usize = 1024;
const FLOW_TTL: Duration = Duration::from_secs(600);
const TICKET_TTL: Duration = Duration::from_secs(60);

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/auth/me", get(me))
        .route("/api/auth/logout", post(logout))
        .route("/api/v1/auth/oauth/start", post(oauth_start))
        .route("/api/v1/auth/oauth/callback", get(oauth_callback))
        .route("/api/v1/auth/oauth/exchange", post(oauth_exchange))
        .route("/api/users", get(list_users))
        .route("/api/users/{id}", patch(update_user).delete(delete_user))
}

fn no_store(resp: &mut Response) {
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

fn redirect_login_error(code: &str, secure: bool) -> Response {
    let loc = format!("/login?error={code}");
    let mut resp = (
        StatusCode::FOUND,
        [(
            LOCATION,
            HeaderValue::from_str(&loc).unwrap_or_else(|_| HeaderValue::from_static("/login")),
        )],
    )
        .into_response();
    set_cookie_header(&mut resp, build_clear_oauth_nonce_cookie(secure));
    no_store(&mut resp);
    resp
}

async fn me(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let raw_token = extract_cookie(&headers, SESSION_COOKIE_NAME);
    let st = state.clone();
    let now = Utc::now().timestamp();
    let res = tokio::task::spawn_blocking(move || {
        let Some(tok) = raw_token else {
            return Ok::<_, String>(None);
        };
        let db = st.open_db()?;
        let hash = hash_session_token(&tok);
        db.get_valid_web_session(&hash, now)
            .map_err(|e| e.to_string())
    })
    .await;

    let mut resp = match res {
        Ok(Ok(Some((session, user)))) => (
            StatusCode::OK,
            Json(json!({
                "authenticated": true,
                "user": user,
                "csrf_token": session.csrf_token,
            })),
        )
            .into_response(),
        Ok(Ok(None)) => (
            StatusCode::OK,
            Json(json!({
                "authenticated": false,
                "user": serde_json::Value::Null,
                "csrf_token": serde_json::Value::Null,
            })),
        )
            .into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "无法读取认证状态"),
    };
    no_store(&mut resp);
    resp
}

async fn oauth_start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    connect_info: Option<Extension<axum::extract::ConnectInfo<SocketAddr>>>,
) -> Response {
    if !check_same_origin(&headers, &state.config.public_origin()) {
        return json_error(StatusCode::FORBIDDEN, "跨站请求被拒绝");
    }
    let ip = extract_client_ip(
        &headers,
        connect_info.as_ref().map(|e| &e.0),
        state.config.server.trust_proxy,
    );
    if !state.login_limiter.allow(&ip) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "请求过于频繁，请稍后重试");
    }
    let Ok(oauth_state) = generate_random_token() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "随机数生成失败");
    };
    let Ok(cookie_nonce) = generate_random_token() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "随机数生成失败");
    };
    let Ok(pkce) = generate_pkce_s256() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "PKCE 生成失败");
    };

    {
        let Ok(mut guard) = state.connect_flows.lock() else {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "认证状态异常");
        };
        guard.retain(|_, f| f.created_at.elapsed() < FLOW_TTL);
        if guard.len() >= MAX_PENDING_FLOWS {
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "当前登录请求过多，请稍后再试",
            );
        }
        guard.insert(
            oauth_state.clone(),
            PendingConnectFlow {
                cookie_nonce: cookie_nonce.clone(),
                code_verifier: pkce.verifier,
                created_at: Instant::now(),
            },
        );
    }

    let authorize_url =
        build_authorize_url(&state.config.auth.oauth, &oauth_state, &pkce.challenge);
    let mut resp = (
        StatusCode::OK,
        Json(json!({ "authorize_url": authorize_url })),
    )
        .into_response();
    set_cookie_header(
        &mut resp,
        build_oauth_nonce_cookie(&cookie_nonce, state.cookie_secure),
    );
    no_store(&mut resp);
    resp
}

#[derive(Debug, Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn oauth_callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let secure = state.cookie_secure;
    let bad = |msg: &str| {
        let mut resp = json_error(StatusCode::BAD_REQUEST, msg);
        set_cookie_header(&mut resp, build_clear_oauth_nonce_cookie(secure));
        no_store(&mut resp);
        resp
    };

    if q.error.is_some() {
        return redirect_login_error("access_denied", secure);
    }
    let Some(provided_state) = q.state.as_deref().filter(|s| !s.is_empty()) else {
        return bad("缺少 state 参数");
    };
    let Some(cookie_nonce) = extract_cookie(&headers, OAUTH_NONCE_COOKIE_NAME) else {
        return bad("缺少登录防伪 Cookie，请重新发起登录");
    };
    let flow = {
        let Ok(mut guard) = state.connect_flows.lock() else {
            return bad("认证状态异常");
        };
        guard.retain(|_, f| f.created_at.elapsed() < FLOW_TTL);
        let matched = guard
            .keys()
            .find(|k| constant_time_eq(k.as_bytes(), provided_state.as_bytes()))
            .cloned();
        matched.and_then(|k| guard.remove(&k))
    };
    let Some(flow) = flow else {
        return bad("登录请求已过期或 state 无效");
    };
    if flow.created_at.elapsed() >= FLOW_TTL
        || !constant_time_eq(flow.cookie_nonce.as_bytes(), cookie_nonce.as_bytes())
    {
        return bad("登录校验失败，请重新发起登录");
    }
    let Some(code) = q.code.as_deref().filter(|s| !s.is_empty()) else {
        return bad("缺少授权码");
    };

    let oa_cfg = &state.config.auth.oauth;
    let tok = match state
        .connect_client
        .exchange_code(oa_cfg, code, &flow.code_verifier)
        .await
    {
        Ok(t) => t,
        Err(_) => return redirect_login_error("token_exchange_failed", secure),
    };
    let (sub, uid) = match state
        .connect_client
        .introspect_token(oa_cfg, &tok.access_token)
        .await
    {
        Ok(v) => v,
        Err(_) => return redirect_login_error("introspect_failed", secure),
    };
    if !oa_cfg.allowed_uids.is_empty() && !oa_cfg.allowed_uids.contains(&uid) {
        let mut resp = json_error(StatusCode::FORBIDDEN, "当前账号未在允许登录范围内");
        set_cookie_header(&mut resp, build_clear_oauth_nonce_cookie(secure));
        no_store(&mut resp);
        return resp;
    }
    let profile = match state.connect_client.fetch_user_profile(oa_cfg, uid).await {
        Ok(p) => p,
        Err(_) => return redirect_login_error("profile_fetch_failed", secure),
    };

    let is_connect_admin = oa_cfg.admin_uids.contains(&uid)
        || (oa_cfg.admin_uids.is_empty()
            && profile.role.as_deref().is_some_and(|r| {
                matches!(r.to_ascii_lowercase().as_str(), "admin" | "administrator")
            }));
    let preferred_username = if !profile.name.trim().is_empty() {
        profile.name.clone()
    } else {
        format!("user_{uid}")
    };
    let display_name = if !profile.screen_name.trim().is_empty() {
        profile.screen_name.clone()
    } else {
        preferred_username.clone()
    };
    let email = profile
        .mail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let allow_bootstrap_admin = oa_cfg.admin_uids.is_empty();
    let demo_mode = state.demo_mode;
    let st = state.clone();
    let user_res = tokio::task::spawn_blocking(move || {
        let mut db = st.open_db()?;
        let (user, migrated) = db
            .upsert_oauth_user(
                &sub,
                uid,
                &preferred_username,
                &display_name,
                email.as_deref(),
                is_connect_admin,
                allow_bootstrap_admin,
                Utc::now().timestamp(),
            )
            .map_err(|e| e.to_string())?;
        if !user.disabled && user.role == UserRole::Admin && (migrated || demo_mode) {
            let _ = db.claim_unowned_data_for_user(&user.id);
        }
        Ok::<_, String>(user)
    })
    .await;

    let user = match user_res {
        Ok(Ok(u)) => u,
        _ => return redirect_login_error("user_persist_failed", secure),
    };
    if user.disabled {
        let mut resp = json_error(StatusCode::FORBIDDEN, "账号已被禁用");
        set_cookie_header(&mut resp, build_clear_oauth_nonce_cookie(secure));
        no_store(&mut resp);
        return resp;
    }

    let mk = state.master_key();
    let sess_aad = format!("session_oauth:{}", user.id);
    let oauth_token_enc =
        encrypt_secret_with_aad(&mk, tok.access_token.as_bytes(), sess_aad.as_bytes())
            .ok()
            .and_then(|env| serde_json::to_string(&env).ok());
    let Ok(ticket) = generate_random_token() else {
        return redirect_login_error("ticket_failed", secure);
    };
    let Ok(ticket_nonce) = generate_random_token() else {
        return redirect_login_error("ticket_failed", secure);
    };
    {
        let Ok(mut guard) = state.connect_tickets.lock() else {
            return redirect_login_error("ticket_failed", secure);
        };
        guard.retain(|_, t| t.created_at.elapsed() < TICKET_TTL);
        if guard.len() >= MAX_PENDING_TICKETS {
            return redirect_login_error("server_busy", secure);
        }
        guard.insert(
            ticket.clone(),
            PendingLoginTicket {
                user_id: user.id,
                cookie_nonce: ticket_nonce.clone(),
                oauth_token_enc,
                created_at: Instant::now(),
            },
        );
    }

    let loc = format!("/#oauth_ticket={ticket}");
    let mut resp = (
        StatusCode::FOUND,
        [(
            LOCATION,
            HeaderValue::from_str(&loc).unwrap_or_else(|_| HeaderValue::from_static("/")),
        )],
    )
        .into_response();
    set_cookie_header(&mut resp, build_oauth_nonce_cookie(&ticket_nonce, secure));
    no_store(&mut resp);
    resp
}

#[derive(Debug, Deserialize)]
struct ExchangeRequest {
    ticket: String,
}

async fn oauth_exchange(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    connect_info: Option<Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    Json(req): Json<ExchangeRequest>,
) -> Response {
    if !check_same_origin(&headers, &state.config.public_origin()) {
        return json_error(StatusCode::FORBIDDEN, "跨站请求被拒绝");
    }
    let ip = extract_client_ip(
        &headers,
        connect_info.as_ref().map(|e| &e.0),
        state.config.server.trust_proxy,
    );
    if !state.login_limiter.allow(&ip) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "请求过于频繁，请稍后再试");
    }
    let provided = req.ticket.trim();
    if provided.is_empty() {
        return json_error(StatusCode::UNAUTHORIZED, "无效登录票据");
    }
    let ticket = {
        let Ok(mut guard) = state.connect_tickets.lock() else {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "认证状态异常");
        };
        guard.retain(|_, t| t.created_at.elapsed() < TICKET_TTL);
        let matched = guard
            .keys()
            .find(|k| constant_time_eq(k.as_bytes(), provided.as_bytes()))
            .cloned();
        matched.and_then(|k| guard.remove(&k))
    };
    let Some(ticket) = ticket else {
        return json_error(StatusCode::UNAUTHORIZED, "登录票据已失效或已使用");
    };
    if ticket.created_at.elapsed() >= TICKET_TTL {
        return json_error(StatusCode::UNAUTHORIZED, "登录票据已过期，请重新登录");
    }
    let Some(cookie_nonce) = extract_cookie(&headers, OAUTH_NONCE_COOKIE_NAME) else {
        return json_error(StatusCode::FORBIDDEN, "缺少登录票据绑定 Cookie");
    };
    if !constant_time_eq(ticket.cookie_nonce.as_bytes(), cookie_nonce.as_bytes()) {
        return json_error(StatusCode::FORBIDDEN, "登录票据与浏览器会话不匹配");
    }

    let st = state.clone();
    let uid = ticket.user_id.clone();
    let user_res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        db.get_user_by_id(&uid).map_err(|e| e.to_string())
    })
    .await;
    let Some(user) = (match user_res {
        Ok(Ok(v)) => v,
        _ => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取用户失败"),
    }) else {
        return json_error(StatusCode::UNAUTHORIZED, "用户不存在");
    };
    if user.disabled {
        return json_error(StatusCode::FORBIDDEN, "账号已被禁用");
    }

    match issue_session(&state, &user.id, ticket.oauth_token_enc, &headers, ip).await {
        Ok((raw_token, session)) => {
            let max_age = (state.config.auth.session_ttl_hours as i64).saturating_mul(3600);
            let mut resp = (
                StatusCode::OK,
                Json(json!({
                    "user": PublicUser::from(user),
                    "csrf_token": session.csrf_token,
                })),
            )
                .into_response();
            set_cookie_header(
                &mut resp,
                build_session_cookie(&raw_token, max_age, state.cookie_secure),
            );
            set_cookie_header(
                &mut resp,
                build_clear_oauth_nonce_cookie(state.cookie_secure),
            );
            no_store(&mut resp);
            resp
        }
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn logout(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let token_hash = auth.session.token_hash;
    let mk = state.master_key();
    let sess_aad = format!("session_oauth:{}", auth.user.id);
    let oauth_tok = auth.session.oauth_token_enc.and_then(|raw| {
        let env: VaultEnvelope = serde_json::from_str(&raw).ok()?;
        let plain = decrypt_secret_with_aad(&mk, &env, sess_aad.as_bytes()).ok()?;
        String::from_utf8(plain.to_vec()).ok()
    });
    let st = state.clone();
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(db) = st.open_db() {
            let _ = db.delete_web_session(&token_hash);
        }
    })
    .await;
    if let Some(tok) = oauth_tok {
        let client = state.connect_client.clone();
        let cfg = state.config.auth.oauth.clone();
        tokio::spawn(async move {
            client.revoke_token(&cfg, &tok).await;
        });
    }
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    set_cookie_header(&mut resp, build_clear_cookie(state.cookie_secure));
    no_store(&mut resp);
    resp
}

async fn list_users(State(state): State<Arc<AppState>>, _admin: AdminContext) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        db.list_users().map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(users)) => (StatusCode::OK, Json(json!({ "users": users }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取用户列表失败"),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateUserRequest {
    disabled: Option<bool>,
    role: Option<UserRole>,
}

async fn update_user(
    State(state): State<Arc<AppState>>,
    admin: AdminContext,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserRequest>,
) -> Response {
    let admin_id = admin.0.user.id;
    let disabled_user_id = req.disabled.filter(|&d| d).map(|_| id.clone());
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let db = st
            .open_db()
            .map_err(|e| (e, StatusCode::INTERNAL_SERVER_ERROR))?;
        let Some(target) = db
            .get_user_by_id(&id)
            .map_err(|e| (e.to_string(), StatusCode::INTERNAL_SERVER_ERROR))?
        else {
            return Err(("用户不存在".to_owned(), StatusCode::NOT_FOUND));
        };
        if let Some(disabled) = req.disabled {
            if disabled && target.id == admin_id {
                return Err(("不能禁用当前登录的管理员".into(), StatusCode::BAD_REQUEST));
            }
            if disabled
                && target.role == UserRole::Admin
                && !target.disabled
                && db.count_active_admins().unwrap_or(0) <= 1
            {
                return Err(("不能禁用最后一个管理员".into(), StatusCode::BAD_REQUEST));
            }
            db.set_user_disabled(&id, disabled)
                .map_err(|e| (e.to_string(), StatusCode::INTERNAL_SERVER_ERROR))?;
            if disabled {
                let _ = db.delete_user_web_sessions(&id);
            }
        }
        if let Some(role) = req.role {
            if role != UserRole::Admin
                && target.role == UserRole::Admin
                && !target.disabled
                && db.count_active_admins().unwrap_or(0) <= 1
            {
                return Err(("不能降级最后一个管理员".into(), StatusCode::BAD_REQUEST));
            }
            db.update_user_role(&id, role)
                .map_err(|e| (e.to_string(), StatusCode::INTERNAL_SERVER_ERROR))?;
        }
        let updated = db
            .get_user_by_id(&id)
            .map_err(|e| (e.to_string(), StatusCode::INTERNAL_SERVER_ERROR))?
            .map(PublicUser::from);
        Ok(updated)
    })
    .await;
    match res {
        Ok(Ok(user)) => {
            if let Some(uid) = disabled_user_id {
                state.cancel_user_campaigns(&uid);
            }
            (StatusCode::OK, Json(json!({ "user": user }))).into_response()
        }
        Ok(Err((msg, code))) => json_error(code, msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新用户失败"),
    }
}

async fn delete_user(
    State(state): State<Arc<AppState>>,
    admin: AdminContext,
    Path(id): Path<String>,
) -> Response {
    let admin_id = admin.0.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let mut db = state
            .open_db()
            .map_err(|e| (e, StatusCode::INTERNAL_SERVER_ERROR))?;
        if id == admin_id {
            return Err(("不能删除当前登录的管理员".into(), StatusCode::BAD_REQUEST));
        }
        let Some(target) = db
            .get_user_by_id(&id)
            .map_err(|e| (e.to_string(), StatusCode::INTERNAL_SERVER_ERROR))?
        else {
            return Err(("用户不存在".into(), StatusCode::NOT_FOUND));
        };
        if target.role == UserRole::Admin
            && !target.disabled
            && db.count_active_admins().unwrap_or(0) <= 1
        {
            return Err(("不能删除最后一个管理员".into(), StatusCode::BAD_REQUEST));
        }
        db.delete_user(&id)
            .map_err(|e| (e.to_string(), StatusCode::INTERNAL_SERVER_ERROR))?;
        Ok::<_, (String, StatusCode)>(())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err((msg, code))) => json_error(code, msg),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除用户失败"),
    }
}
