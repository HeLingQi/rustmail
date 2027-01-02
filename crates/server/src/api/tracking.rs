#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION, PRAGMA};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rustmail_tracking::filter::{OpenClassification, classify_open_hit};
use rustmail_tracking::{TokenSigner, TrackEvent, TrackEventKind, TrackerConfig};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::{AdminContext, AuthContext, json_error};
use crate::rate_limit::extract_client_ip;
use crate::state::{AppState, ServerEvent};
use crate::worker::pull_external_tracking;

// Minimal valid 1x1 transparent GIF89a (43 bytes).
const PIXEL_GIF: &[u8; 43] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
const NO_STORE: &str = "no-store, no-cache, must-revalidate, max-age=0";

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/o/{token}", get(open_pixel))
        .route("/c/{token}", get(click_redirect))
        .route("/api/tracking/messages", get(tracked_messages))
        .route("/api/tracking/events", get(recent_events))
        .route("/api/tracking/config", get(get_config).put(update_config))
        .route("/api/tracking/sync", post(sync_external))
}

async fn open_pixel(
    State(state): State<Arc<AppState>>,
    Path(raw_token): Path<String>,
    headers: HeaderMap,
    connect_info: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    if !state
        .tracking_enabled
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return (StatusCode::NOT_FOUND, "tracking disabled").into_response();
    }
    let token = raw_token.strip_suffix(".gif").unwrap_or(&raw_token);
    let secret = state.tracking_signing_secret();
    if secret.trim().is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "tracking secret unavailable",
        )
            .into_response();
    }
    let signer = TokenSigner::new(secret.as_bytes());
    let Ok(track_id) = signer.verify_open_token(token) else {
        return (StatusCode::BAD_REQUEST, "invalid tracking token").into_response();
    };
    let now = Utc::now().timestamp();
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(512).collect::<String>());
    let ip = Some(extract_client_ip(
        &headers,
        connect_info.as_ref().map(|e| &e.0),
        state.config.server.trust_proxy,
    ));

    let st = state.clone();
    let tid = track_id.clone();
    let recorded = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        let sent_at = db.lookup_track_sent_at(&tid).ok().flatten();
        let ev = match classify_open_hit(
            user_agent.as_deref(),
            sent_at,
            now,
            st.config.tracking.self_open_grace_secs,
        ) {
            OpenClassification::IgnoreSelfOpen | OpenClassification::IgnoreSecurityScanner(_) => {
                return Ok::<_, String>(None);
            }
            OpenClassification::PrivacyProxy(label) => TrackEvent {
                id: format!("ev-{}", Uuid::new_v4().simple()),
                track_id: tid,
                kind: TrackEventKind::Opened,
                occurred_at: now,
                ip,
                location: None,
                user_agent,
                detail: Some(format!("通过 {label} 预加载")),
                is_privacy_proxy: true,
            },
            OpenClassification::Genuine => TrackEvent {
                id: format!("ev-{}", Uuid::new_v4().simple()),
                track_id: tid,
                kind: TrackEventKind::Opened,
                occurred_at: now,
                ip,
                location: None,
                user_agent,
                detail: None,
                is_privacy_proxy: false,
            },
        };
        let inserted = db.upsert_track_event(&ev).unwrap_or(false);
        let owner = db
            .lookup_track_owner(&ev.track_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        Ok(inserted.then_some((owner, ev)))
    })
    .await;

    if let Ok(Ok(Some((owner, ev)))) = recorded {
        state.emit_to(
            owner,
            ServerEvent::TrackingEvent {
                track_id: ev.track_id,
                kind: ev.kind.as_str().to_owned(),
                occurred_at: ev.occurred_at,
            },
        );
    }

    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, HeaderValue::from_static("image/gif")),
            (CACHE_CONTROL, HeaderValue::from_static(NO_STORE)),
            (PRAGMA, HeaderValue::from_static("no-cache")),
        ],
        PIXEL_GIF.as_slice(),
    )
        .into_response()
}

async fn click_redirect(
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
    headers: HeaderMap,
    connect_info: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    if !state
        .tracking_enabled
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return (StatusCode::NOT_FOUND, "tracking disabled").into_response();
    }
    let secret = state.tracking_signing_secret();
    if secret.trim().is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "tracking secret unavailable",
        )
            .into_response();
    }
    let signer = TokenSigner::new(secret.as_bytes());
    let Ok((track_id, target_url)) = signer.verify_click_token(&token) else {
        return (StatusCode::BAD_REQUEST, "invalid click token").into_response();
    };
    let Ok(location) = HeaderValue::from_str(&target_url) else {
        return (StatusCode::BAD_REQUEST, "invalid redirect location").into_response();
    };
    let now = Utc::now().timestamp();
    let user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(512).collect::<String>());
    let ip = Some(extract_client_ip(
        &headers,
        connect_info.as_ref().map(|e| &e.0),
        state.config.server.trust_proxy,
    ));

    let st = state.clone();
    let tid = track_id.clone();
    let detail_url: String = target_url.chars().take(2048).collect();
    let owner = tokio::task::spawn_blocking(move || {
        let db = st.open_db().ok()?;
        let inserted = db
            .upsert_track_event(&TrackEvent {
                id: format!("ev-{}", Uuid::new_v4().simple()),
                track_id: tid.clone(),
                kind: TrackEventKind::Clicked,
                occurred_at: now,
                ip,
                location: None,
                user_agent,
                detail: Some(detail_url),
                is_privacy_proxy: false,
            })
            .unwrap_or(false);
        if !inserted {
            return None;
        }
        db.lookup_track_owner(&tid).ok().flatten()
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();

    if !owner.is_empty() {
        state.emit_to(
            owner,
            ServerEvent::TrackingEvent {
                track_id,
                kind: "clicked".into(),
                occurred_at: now,
            },
        );
    }

    (
        StatusCode::FOUND,
        [
            (LOCATION, location),
            (CACHE_CONTROL, HeaderValue::from_static(NO_STORE)),
        ],
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct LimitQuery {
    limit: Option<usize>,
}

async fn tracked_messages(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Query(q): Query<LimitQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_tracked_messages_for_user(&uid, limit)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "items": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取追踪邮件失败"),
    }
}

async fn recent_events(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Query(q): Query<LimitQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_recent_track_events_for_user(&uid, limit)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(events)) => (StatusCode::OK, Json(json!({ "events": events }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取追踪事件失败"),
    }
}

async fn get_config(State(state): State<Arc<AppState>>, _admin: AdminContext) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let mk = state.master_key();
        let cfg = db
            .load_tracker_config_secure(Some(&mk))
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(json!({
            "enabled": cfg.enabled,
            "base_url": cfg.base_url,
            "self_open_grace_secs": cfg.self_open_grace_secs,
            "has_api_token": !cfg.api_token.is_empty(),
            "has_signing_secret": !cfg.signing_secret.is_empty(),
        }))
    })
    .await;
    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取追踪配置失败"),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateTrackerConfigRequest {
    enabled: bool,
    base_url: String,
    #[serde(default)]
    api_token: Option<String>,
    #[serde(default)]
    signing_secret: Option<String>,
    self_open_grace_secs: i64,
}

async fn update_config(
    State(state): State<Arc<AppState>>,
    _admin: AdminContext,
    Json(req): Json<UpdateTrackerConfigRequest>,
) -> Response {
    let base = req.base_url.trim().trim_end_matches('/').to_owned();
    if !base.is_empty()
        && (!rustmail_tracking::rewrite::is_safe_tracking_base_url(&base)
            || rustmail_proto::tls::validate_outbound_http_url(
                &base,
                state.config.server.allow_private_mail_hosts,
            )
            .await
            .is_err())
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "追踪 Base URL 无效或指向禁止的内网地址",
        );
    }
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        let mk = st.master_key();
        let mut cfg: TrackerConfig = db.load_tracker_config_secure(Some(&mk)).unwrap_or_default();
        let base_changed = cfg.base_url.trim().trim_end_matches('/') != base;
        cfg.enabled = req.enabled;
        cfg.base_url = base;
        cfg.self_open_grace_secs = req.self_open_grace_secs.max(0);
        if let Some(tok) = req.api_token.filter(|s| !s.trim().is_empty()) {
            cfg.api_token = tok.trim().to_owned();
        } else if base_changed {
            cfg.api_token.clear();
        }
        if let Some(sec) = req.signing_secret.filter(|s| !s.trim().is_empty()) {
            cfg.signing_secret = sec.trim().to_owned();
        }
        db.save_tracker_config_secure(&cfg, Some(&mk))
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((cfg.enabled, cfg.signing_secret))
    })
    .await;
    match res {
        Ok(Ok((enabled, sec))) => {
            state
                .tracking_enabled
                .store(enabled, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut g) = state.tracking_secret.lock() {
                *g = sec;
            }
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存追踪配置失败"),
    }
}

async fn sync_external(State(state): State<Arc<AppState>>, _admin: AdminContext) -> Response {
    match pull_external_tracking(&state).await {
        Ok(new_events) => {
            (StatusCode::OK, Json(json!({ "new_events": new_events }))).into_response()
        }
        Err(e) => json_error(StatusCode::BAD_GATEWAY, e),
    }
}
