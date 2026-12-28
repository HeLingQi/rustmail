#![forbid(unsafe_code)]

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::{Multipart, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use futures_util::Stream;
use rustmail_core::backup::{create_backup_zip, restore_backup_zip};
use serde::Deserialize;
use serde_json::json;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::auth::{AdminContext, AuthContext, json_error};
use crate::state::AppState;

const MAX_BACKUP_UPLOAD_BYTES: usize = 100 * 1024 * 1024;
const ALLOWED_MOBILE_TABS: &[&str] = &[
    "mail",
    "todo",
    "contacts",
    "campaigns",
    "tracking",
    "ai",
    "attachments",
    "settings",
];

fn validate_mobile_tabs(raw: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let key = item.trim();
        if !ALLOWED_MOBILE_TABS.contains(&key) {
            return Err(format!("不支持的导航标签：{key}"));
        }
        if !out.iter().any(|existing: &String| existing == key) {
            out.push(key.to_owned());
        }
    }
    if !(2..=8).contains(&out.len()) {
        return Err("导航栏需保留 2 至 8 个模块".into());
    }
    if !out.iter().any(|k| k == "mail") || !out.iter().any(|k| k == "settings") {
        return Err("邮箱和设置标签不可移除".into());
    }
    Ok(out)
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/events", get(events_sse))
        .route("/api/settings", get(get_settings).put(update_settings))
        .route("/api/backup/export", get(export_backup))
        .route("/api/backup/restore", post(restore_backup))
}

pub async fn healthz() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
        })),
    )
}

async fn events_sse(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.events_tx.subscribe();
    let uid = auth.user.id;
    let stream = BroadcastStream::new(rx).filter_map(move |msg| match msg {
        Ok(targeted) if targeted.owner_user_id == uid => {
            let data = serde_json::to_string(&targeted.event).ok()?;
            Some(Ok(Event::default().data(data)))
        }
        _ => None,
    });
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(20))
            .text("ping"),
    )
}

async fn get_settings(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let auto_sync_interval_mins = db.get_auto_sync_interval_mins().unwrap_or(5);
        let dark_key = format!("user:{uid}:dark_theme");
        let dark_theme = db
            .get_setting(&dark_key)
            .ok()
            .flatten()
            .is_some_and(|v| v == "1" || v == "true");
        let tabs_key = format!("user:{uid}:mobile_tabs");
        let mobile_tabs: Option<Vec<String>> = db
            .get_setting(&tabs_key)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .and_then(|v| validate_mobile_tabs(&v).ok());
        Ok::<_, String>(json!({
            "auto_sync_interval_mins": auto_sync_interval_mins,
            "dark_theme": dark_theme,
            "mobile_tabs": mobile_tabs,
            "public_base_url": state.config.server.public_base_url,
            "imap_idle_enabled": state.config.sync.imap_idle_enabled,
        }))
    })
    .await;
    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取设置失败"),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateSettingsRequest {
    auto_sync_interval_mins: Option<u32>,
    dark_theme: Option<bool>,
    mobile_tabs: Option<Vec<String>>,
}

async fn update_settings(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<UpdateSettingsRequest>,
) -> Response {
    let st = state.clone();
    let uid = auth.user.id;
    let is_admin = auth.user.role == rustmail_core::model::UserRole::Admin;
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if let Some(mins) = req.auto_sync_interval_mins
            && is_admin
        {
            let clamped = mins.min(1440);
            db.set_auto_sync_interval_mins(clamped)
                .map_err(|e| e.to_string())?;
            st.sync_interval_secs
                .store((clamped as u64) * 60, Ordering::Relaxed);
        }
        if let Some(dark) = req.dark_theme {
            let dark_key = format!("user:{uid}:dark_theme");
            db.set_setting(&dark_key, if dark { "1" } else { "0" })
                .map_err(|e| e.to_string())?;
        }
        if let Some(tabs) = req.mobile_tabs {
            let clean = validate_mobile_tabs(&tabs)?;
            let tabs_key = format!("user:{uid}:mobile_tabs");
            let json_val = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
            db.set_setting(&tabs_key, &json_val)
                .map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存设置失败"),
    }
}

async fn export_backup(State(state): State<Arc<AppState>>, _admin: AdminContext) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let tmp = std::env::temp_dir().join(format!("rustmail-bk-exp-{}.zip", Uuid::new_v4()));
        create_backup_zip(&db, &state.paths.blobs_dir, &tmp, Utc::now().timestamp())
            .map_err(|e| e.to_string())?;
        let bytes = std::fs::read(&tmp).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&tmp);
        Ok::<_, String>(bytes)
    })
    .await;
    match res {
        Ok(Ok(bytes)) => {
            let filename = format!("rustmail-backup-{}.zip", Utc::now().format("%Y%m%d-%H%M%S"));
            let cd = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
                .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
            (
                StatusCode::OK,
                [
                    (CONTENT_TYPE, HeaderValue::from_static("application/zip")),
                    (CONTENT_DISPOSITION, cd),
                ],
                bytes,
            )
                .into_response()
        }
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导出备份失败"),
    }
}

async fn restore_backup(
    State(state): State<Arc<AppState>>,
    _admin: AdminContext,
    mut multipart: Multipart,
) -> Response {
    let mut bytes = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            match field.bytes().await {
                Ok(data) if data.len() <= MAX_BACKUP_UPLOAD_BYTES => bytes = Some(data.to_vec()),
                _ => return json_error(StatusCode::BAD_REQUEST, "备份文件无效或超过 100 MiB"),
            }
        }
    }
    let Some(bytes) = bytes else {
        return json_error(StatusCode::BAD_REQUEST, "缺少备份 ZIP 文件");
    };
    let res = tokio::task::spawn_blocking(move || {
        let tmp = std::env::temp_dir().join(format!("rustmail-bk-imp-{}.zip", Uuid::new_v4()));
        std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
        let out = restore_backup_zip(&tmp, &state.paths).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&tmp);
        out
    })
    .await;
    match res {
        Ok(Ok(manifest)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "manifest": manifest,
                "message": "备份还原完成，请刷新页面查看最新数据",
            })),
        )
            .into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, format!("备份校验或还原失败：{e}")),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "还原备份失败"),
    }
}
