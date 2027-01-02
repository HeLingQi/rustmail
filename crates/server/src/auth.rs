#![forbid(unsafe_code)]

use std::sync::Arc;

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::header::{COOKIE, ORIGIN, SET_COOKIE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use rustmail_core::model::{PublicUser, UserRole, WebSession};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::state::AppState;

pub const SESSION_COOKIE_NAME: &str = "rustmail_sid";
pub const OAUTH_NONCE_COOKIE_NAME: &str = "rustmail_oauth_nonce";
pub const MAILBOX_OAUTH_COOKIE_NAME: &str = "rustmail_mailbox_oauth_nonce";
pub const CSRF_HEADER_NAME: &str = "x-csrf-token";

pub fn generate_random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("rng failed: {e}"))?;
    Ok(hex::encode(bytes))
}

pub fn hash_session_token(raw_token: &str) -> String {
    hex::encode(Sha256::digest(raw_token.as_bytes()))
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=')
                && k == name
                && !v.is_empty()
            {
                return Some(v.to_owned());
            }
        }
    }
    None
}

pub fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> HeaderValue {
    let sec = if secure { "; Secure" } else { "" };
    let val = format!(
        "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age_secs}{sec}"
    );
    HeaderValue::from_str(&val).expect("valid session cookie header")
}

pub fn build_clear_cookie(secure: bool) -> HeaderValue {
    let sec = if secure { "; Secure" } else { "" };
    let val = format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0{sec}");
    HeaderValue::from_str(&val).expect("valid clear cookie header")
}

pub fn build_oauth_nonce_cookie(nonce: &str, secure: bool) -> HeaderValue {
    let sec = if secure { "; Secure" } else { "" };
    let val = format!(
        "{OAUTH_NONCE_COOKIE_NAME}={nonce}; HttpOnly; SameSite=Lax; Path=/api/v1/auth/oauth; Max-Age=600{sec}"
    );
    HeaderValue::from_str(&val).expect("valid oauth nonce cookie")
}

pub fn build_mailbox_oauth_cookie(nonce: &str, secure: bool) -> HeaderValue {
    let sec = if secure { "; Secure" } else { "" };
    let val = format!(
        "{MAILBOX_OAUTH_COOKIE_NAME}={nonce}; HttpOnly; SameSite=Lax; Path=/api/oauth; Max-Age=600{sec}"
    );
    HeaderValue::from_str(&val).expect("valid mailbox oauth cookie header")
}

pub fn build_clear_mailbox_oauth_cookie(secure: bool) -> HeaderValue {
    let sec = if secure { "; Secure" } else { "" };
    let val = format!(
        "{MAILBOX_OAUTH_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/api/oauth; Max-Age=0{sec}"
    );
    HeaderValue::from_str(&val).expect("valid clear mailbox oauth cookie header")
}

pub fn build_clear_oauth_nonce_cookie(secure: bool) -> HeaderValue {
    let sec = if secure { "; Secure" } else { "" };
    let val = format!(
        "{OAUTH_NONCE_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/api/v1/auth/oauth; Max-Age=0{sec}"
    );
    HeaderValue::from_str(&val).expect("valid clear oauth nonce cookie")
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    let name = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split_once(']')
            .filter(|(_, after)| after.is_empty() || after.starts_with(':'))
            .map(|(ip, _)| ip)
            .unwrap_or("")
    } else {
        trimmed
            .split_once(':')
            .map(|(h, _)| h)
            .unwrap_or(trimmed)
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1"
    )
}

pub fn check_same_origin(headers: &HeaderMap, expected_origin: &str) -> bool {
    let Some(origin) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) else {
        return match headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("same-origin" | "none") => true,
            Some(_) => false,
        };
    };
    let origin = origin.trim().trim_end_matches('/');
    let expected = expected_origin.trim().trim_end_matches('/');
    if origin.eq_ignore_ascii_case(expected) {
        return true;
    }
    if let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        && let Some((orig_scheme, orig_host)) = origin.split_once("://")
        && let Some((exp_scheme, exp_host)) = expected.split_once("://")
        && orig_scheme.eq_ignore_ascii_case(exp_scheme)
        && is_loopback_host(exp_host)
        && is_loopback_host(orig_host)
        && orig_host.eq_ignore_ascii_case(host.trim())
    {
        return true;
    }
    false
}

pub fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

pub fn set_cookie_header(resp: &mut Response, cookie: HeaderValue) {
    resp.headers_mut().append(SET_COOKIE, cookie);
}

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user: PublicUser,
    pub session: WebSession,
}

impl FromRequestParts<Arc<AppState>> for AuthContext {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let Some(raw_token) = extract_cookie(&parts.headers, SESSION_COOKIE_NAME) else {
            return Err(json_error(StatusCode::UNAUTHORIZED, "请先登录"));
        };
        let token_hash = hash_session_token(&raw_token);
        let now = Utc::now().timestamp();
        let st = state.clone();
        let lookup = tokio::task::spawn_blocking(move || {
            let db = st.open_db()?;
            db.get_valid_web_session(&token_hash, now)
                .map_err(|e| e.to_string())
        })
        .await;

        let Some((session, user)) = (match lookup {
            Ok(Ok(v)) => v,
            _ => {
                return Err(json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "会话校验失败",
                ));
            }
        }) else {
            return Err(json_error(
                StatusCode::UNAUTHORIZED,
                "登录已过期，请重新登录",
            ));
        };

        let is_safe_method = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
        if !is_safe_method {
            if !check_same_origin(&parts.headers, &state.config.public_origin()) {
                return Err(json_error(StatusCode::FORBIDDEN, "跨站请求被拒绝"));
            }
            let Some(csrf) = parts
                .headers
                .get(CSRF_HEADER_NAME)
                .and_then(|v| v.to_str().ok())
            else {
                return Err(json_error(StatusCode::FORBIDDEN, "缺少 CSRF 校验令牌"));
            };
            if !constant_time_eq(csrf.as_bytes(), session.csrf_token.as_bytes()) {
                return Err(json_error(StatusCode::FORBIDDEN, "CSRF 校验失败"));
            }
        }

        Ok(AuthContext { user, session })
    }
}

#[derive(Debug, Clone)]
pub struct AdminContext(pub AuthContext);

impl FromRequestParts<Arc<AppState>> for AdminContext {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let auth = AuthContext::from_request_parts(parts, state).await?;
        if auth.user.role != UserRole::Admin {
            return Err(json_error(StatusCode::FORBIDDEN, "需要管理员权限"));
        }
        Ok(AdminContext(auth))
    }
}

pub async fn issue_session(
    state: &Arc<AppState>,
    user_id: &str,
    oauth_token_enc: Option<String>,
    headers: &HeaderMap,
    ip_addr: String,
) -> Result<(String, WebSession), String> {
    let raw_token = generate_random_token()?;
    let csrf_token = generate_random_token()?;
    let token_hash = hash_session_token(&raw_token);
    let now = Utc::now().timestamp();
    let ttl_secs = (state.config.auth.session_ttl_hours as i64).saturating_mul(3600);
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(256).collect());
    let session = WebSession {
        token_hash,
        user_id: user_id.to_owned(),
        csrf_token,
        oauth_token_enc,
        user_agent,
        ip_addr: Some(ip_addr),
        created_at: now,
        expires_at: now.saturating_add(ttl_secs),
    };
    let st = state.clone();
    let s_clone = session.clone();
    tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        db.create_web_session(&s_clone).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok((raw_token, session))
}
