#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD};
use chrono::Utc;
use rustmail_core::blob::BlobStore;
use rustmail_core::html::{inline_cid_images, sanitize_email_html_with_proxy};
use rustmail_core::io_port::{
    export_folder_to_mbox, export_message_to_eml, import_eml_file, import_mbox_file,
};
use rustmail_core::ipc::{MessageFilter, MessageSort};
use rustmail_core::model::{
    ComposeDraft, DraftAttachment, FolderRole, MailTemplate, MessageSummary, SavedSearch,
    SavedSearchKind, Signature, Tag,
};
use rustmail_proto::service::{
    create_remote_folder, expunge_remote_trash, send_draft_for_account, sync_flag_to_remote,
    sync_move_to_remote,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::{AuthContext, constant_time_eq, json_error};
use crate::state::AppState;

const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
const MAX_IMPORT_BYTES: usize = 120 * 1024 * 1024;
const IMAGE_PROXY_TTL_SECS: i64 = 3600;
const IMAGE_PROXY_WINDOW_SECS: i64 = 1800;
const MAX_IMAGE_PROXY_URL_LEN: usize = 2048;
const MAX_IMAGE_PROXY_BYTES: usize = 10 * 1024 * 1024;
const MAX_IMAGE_PROXY_REDIRECTS: usize = 3;
const MAX_CONCURRENT_IMAGE_PROXIES: usize = 16;
static IMAGE_PROXY_SEM: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(MAX_CONCURRENT_IMAGE_PROXIES);
static REMOTE_MAIL_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
static IMPORT_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn spawn_remote_mail_op(f: impl FnOnce() + Send + 'static) {
    let Ok(permit) = REMOTE_MAIL_SEM.try_acquire() else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("rustmail-remote-op".into())
        .spawn(move || {
            let _permit = permit;
            f();
        });
}

fn is_active_content_type(ct: &str) -> bool {
    let base = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "text/html"
            | "application/xhtml+xml"
            | "image/svg+xml"
            | "text/xml"
            | "application/xml"
            | "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
    ) || base.ends_with("+xml")
        || base.contains("javascript")
        || base.contains("ecmascript")
}

fn build_attachment_disposition(filename: &str) -> HeaderValue {
    let cleaned: String = filename
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '"' | '\\' | '/' | '\0'))
        .take(200)
        .collect();
    let base = if cleaned.is_empty() {
        "attachment"
    } else {
        cleaned.as_str()
    };
    let ascii: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, ';' | '%') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::with_capacity(base.len() * 2);
    for b in base.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut encoded, "%{b:02X}");
        }
    }
    let val = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    HeaderValue::from_str(&val).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/accounts/{id}/folders",
            get(list_folders).post(create_folder),
        )
        .route("/api/accounts/{id}/empty-trash", post(empty_trash))
        .route("/api/folders/{id}", delete(delete_folder))
        .route(
            "/api/folders/{id}/mark-all-read",
            post(mark_folder_all_read),
        )
        .route("/api/folders/{id}/export-mbox", get(export_mbox))
        .route("/api/messages", get(list_messages))
        .route("/api/messages/batch", post(batch_messages))
        .route(
            "/api/messages/send",
            post(send_message).layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route(
            "/api/messages/draft",
            post(save_draft).layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route(
            "/api/messages/{id}",
            get(get_message).delete(delete_message),
        )
        .route("/api/messages/{id}/raw", get(get_message_raw))
        .route("/api/messages/{id}/export-eml", get(export_eml))
        .route("/api/messages/{id}/read", patch(set_message_read))
        .route("/api/messages/{id}/flag", post(toggle_message_flag))
        .route("/api/messages/{id}/move", post(move_message))
        .route(
            "/api/messages/{id}/tags/{tag_id}",
            post(add_message_tag).delete(remove_message_tag),
        )
        .route(
            "/api/scheduled-sends",
            get(list_scheduled)
                .post(create_scheduled)
                .layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route("/api/scheduled-sends/{id}", delete(cancel_scheduled))
        .route("/api/attachments", get(list_attachments))
        .route("/api/attachments/{id}/download", get(download_attachment))
        .route("/api/tags", get(list_tags).post(upsert_tag))
        .route("/api/tags/{id}", delete(delete_tag))
        .route(
            "/api/saved-searches",
            get(list_saved_searches).post(upsert_saved_search),
        )
        .route("/api/saved-searches/{id}", delete(delete_saved_search))
        .route(
            "/api/signatures",
            get(list_signatures).post(upsert_signature),
        )
        .route("/api/signatures/{id}", delete(delete_signature))
        .route("/api/signatures/{id}/default", post(set_default_signature))
        .route("/api/templates", get(list_templates).post(upsert_template))
        .route("/api/templates/{id}", delete(delete_template))
        .route(
            "/api/io/import-eml",
            post(import_eml).layer(axum::extract::DefaultBodyLimit::max(55 * 1024 * 1024)),
        )
        .route("/api/image-proxy", get(image_proxy))
        .route(
            "/api/io/import-mbox",
            post(import_mbox).layer(axum::extract::DefaultBodyLimit::max(128 * 1024 * 1024)),
        )
}

async fn list_folders(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(account_id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.account_belongs_to(&account_id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let folders = db
            .list_folders_with_counts(&account_id)
            .map_err(|e| e.to_string())?;
        Ok(Some(folders))
    })
    .await;
    match res {
        Ok(Ok(Some(folders))) => {
            (StatusCode::OK, Json(json!({ "folders": folders }))).into_response()
        }
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "账号不存在"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取文件夹失败"),
    }
}

#[derive(Debug, Deserialize)]
struct CreateFolderRequest {
    name: String,
}

async fn create_folder(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(account_id): Path<String>,
    Json(req): Json<CreateFolderRequest>,
) -> Response {
    let name = req.name.trim().to_owned();
    if name.is_empty() || name.len() > 64 {
        return json_error(
            StatusCode::BAD_REQUEST,
            "文件夹名称长度需在 1~64 个字符之间",
        );
    }
    let folder_id = format!("fld-{}", Uuid::new_v4().simple());
    let fid_clone = folder_id.clone();
    let acc_clone = account_id.clone();
    let name_clone = name.clone();
    let uid = auth.user.id;
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if !db.account_belongs_to(&acc_clone, &uid).unwrap_or(false) {
            return Err("账号不存在".into());
        }
        db.upsert_folder(
            &fid_clone,
            &acc_clone,
            &name_clone,
            FolderRole::Custom,
            None,
            99,
        )
        .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => {
            let st_r = state.clone();
            let fid_r = folder_id.clone();
            spawn_remote_mail_op(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    && let Ok(db) = st_r.open_db()
                {
                    let _ = rt.block_on(create_remote_folder(
                        &db,
                        &st_r.master_key(),
                        &account_id,
                        &fid_r,
                        &name,
                    ));
                }
            });
            (StatusCode::CREATED, Json(json!({ "id": folder_id }))).into_response()
        }
        Ok(Err(e)) if e == "账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "创建文件夹失败"),
    }
}

async fn delete_folder(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.folder_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("文件夹不存在".into());
        }
        db.delete_custom_folder(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(true)) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Ok(false)) => json_error(StatusCode::BAD_REQUEST, "系统默认文件夹不可删除"),
        Ok(Err(e)) if e == "文件夹不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除文件夹失败"),
    }
}

async fn mark_folder_all_read(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.folder_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("文件夹不存在".into());
        }
        db.mark_folder_all_read(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(updated)) => (StatusCode::OK, Json(json!({ "updated": updated }))).into_response(),
        Ok(Err(e)) if e == "文件夹不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "标记已读失败"),
    }
}

async fn empty_trash(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(account_id): Path<String>,
) -> Response {
    let st = state.clone();
    let acc = account_id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if !db.account_belongs_to(&acc, &uid).unwrap_or(false) {
            return Err("账号不存在".into());
        }
        db.empty_trash(&acc).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(removed)) => {
            if removed > 0 {
                spawn_remote_mail_op(move || {
                    if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        && let Ok(db) = state.open_db()
                    {
                        let _ = rt.block_on(expunge_remote_trash(
                            &db,
                            &state.master_key(),
                            &account_id,
                        ));
                    }
                });
            }
            (StatusCode::OK, Json(json!({ "removed": removed }))).into_response()
        }
        Ok(Err(e)) if e == "账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "清空废纸篓失败"),
    }
}

#[derive(Debug, Deserialize)]
struct MessagesQuery {
    folder_id: Option<String>,
    saved_search_id: Option<String>,
    tag_id: Option<String>,
    flagged: Option<bool>,
    q: Option<String>,
    filter: Option<String>,
    sort: Option<String>,
    threaded: Option<bool>,
    page: Option<usize>,
    page_size: Option<usize>,
}

async fn list_messages(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Query(q): Query<MessagesQuery>,
) -> Response {
    let filter = match q.filter.as_deref() {
        Some("unread") => MessageFilter::Unread,
        Some("flagged") => MessageFilter::Flagged,
        _ => MessageFilter::All,
    };
    let sort = match q.sort.as_deref() {
        Some("date_asc") => MessageSort::DateAsc,
        Some("size_desc") => MessageSort::SizeDesc,
        _ => MessageSort::DateDesc,
    };
    let threaded = q.threaded.unwrap_or(false);
    let page = q.page.unwrap_or(1).clamp(1, 10_000);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1).saturating_mul(page_size);
    let uid = auth.user.id;

    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let mut thread_counts: HashMap<String, usize> = HashMap::new();
        let (items, total): (Vec<MessageSummary>, usize) =
            if let Some(keyword) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let fid = q.folder_id.as_deref().filter(|s| !s.is_empty());
                if let Some(f) = fid
                    && !db.folder_belongs_to(f, &uid).unwrap_or(false)
                {
                    return Ok::<_, String>(json!({
                        "items": [], "total": 0, "page": page, "page_size": page_size, "thread_counts": {}
                    }));
                }
                let all = db
                    .search_messages_for_user(&uid, keyword, fid)
                    .map_err(|e| e.to_string())?;
                let total = all.len();
                let sliced = all.into_iter().skip(offset).take(page_size).collect();
                (sliced, total)
            } else if q.flagged == Some(true) {
                let all = db
                    .list_flagged_messages_for_user(&uid)
                    .map_err(|e| e.to_string())?;
                let total = all.len();
                let sliced = all.into_iter().skip(offset).take(page_size).collect();
                (sliced, total)
            } else if let Some(tid) = q.tag_id.as_deref().filter(|s| !s.is_empty()) {
                if !db.tag_belongs_to(tid, &uid).unwrap_or(false) {
                    return Ok(json!({
                        "items": [], "total": 0, "page": page, "page_size": page_size, "thread_counts": {}
                    }));
                }
                let all = db
                    .list_messages_by_tag_for_user(&uid, tid)
                    .map_err(|e| e.to_string())?;
                let total = all.len();
                let sliced = all.into_iter().skip(offset).take(page_size).collect();
                (sliced, total)
            } else if let Some(ssid) = q.saved_search_id.as_deref().filter(|s| !s.is_empty()) {
                let kind = match ssid {
                    "today_unread" => SavedSearchKind::TodayUnread,
                    "unreplied_3d" => SavedSearchKind::UnrepliedThreeDays,
                    other => {
                        let list = db
                            .list_saved_searches_for_user(&uid)
                            .map_err(|e| e.to_string())?;
                        let Some(found) = list.into_iter().find(|s| s.id == other) else {
                            return Ok(json!({
                                "items": [], "total": 0, "page": page, "page_size": page_size, "thread_counts": {}
                            }));
                        };
                        found.kind
                    }
                };
                let all = db
                    .list_saved_search_for_user(&uid, &kind, Utc::now().timestamp())
                    .map_err(|e| e.to_string())?;
                let total = all.len();
                let sliced = all.into_iter().skip(offset).take(page_size).collect();
                (sliced, total)
            } else if let Some(fid) = q.folder_id.as_deref().filter(|s| !s.is_empty()) {
                if !db.folder_belongs_to(fid, &uid).unwrap_or(false) {
                    return Ok(json!({
                        "items": [], "total": 0, "page": page, "page_size": page_size, "thread_counts": {}
                    }));
                }
                if threaded {
                    let total = db
                        .count_threads_in_folder(fid, filter)
                        .map_err(|e| e.to_string())?;
                    let rows = db
                        .list_threads_in_folder_page(fid, filter, sort, page_size, offset)
                        .map_err(|e| e.to_string())?;
                    let mut items = Vec::with_capacity(rows.len());
                    for (m, cnt) in rows {
                        thread_counts.insert(m.thread_id.clone(), cnt);
                        items.push(m);
                    }
                    (items, total)
                } else {
                    let total = db
                        .count_messages_in_folder(fid, filter)
                        .map_err(|e| e.to_string())?;
                    let items = db
                        .list_messages_in_folder_page(fid, filter, sort, page_size, offset)
                        .map_err(|e| e.to_string())?;
                    (items, total)
                }
            } else {
                (Vec::new(), 0)
            };
        Ok::<_, String>(json!({
            "items": items,
            "total": total,
            "page": page,
            "page_size": page_size,
            "thread_counts": thread_counts,
        }))
    })
    .await;
    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "查询邮件失败"),
    }
}

#[derive(Debug, Deserialize)]
struct MessageDetailQuery {
    allow_remote_images: Option<bool>,
    dark: Option<bool>,
}

async fn get_message(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(q): Query<MessageDetailQuery>,
) -> Response {
    let allow_remote = q.allow_remote_images.unwrap_or(true);
    let dark = q.dark.unwrap_or(false);
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.message_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let Some(detail) = db.get_message_detail(&id).map_err(|e| e.to_string())? else {
            return Ok::<_, String>(None);
        };
        let correspondence = db
            .list_correspondence_for_user(&uid, &detail.summary.from_addr, 30)
            .unwrap_or_default();
        let thread_messages = db
            .list_thread_messages_for_user(&uid, &detail.summary.thread_id)
            .unwrap_or_default();

        let (sanitized_html, blocked_remote_images, is_complex_edm) =
            if let Some(raw_html) = detail.html_body.as_deref() {
                let proxy_key = derive_image_proxy_key(state.master_key().as_bytes());
                let public_base = state.config.server.public_base_url.trim_end_matches('/');
                let public_origin = state.config.public_origin();
                // Align signing timestamp to 30m windows so repeated opens reuse the same browser-cached URL.
                let bucket_ts =
                    (Utc::now().timestamp() / IMAGE_PROXY_WINDOW_SECS) * IMAGE_PROXY_WINDOW_SECS;
                let mut san = sanitize_email_html_with_proxy(
                    raw_html,
                    allow_remote,
                    dark,
                    Some(&public_origin),
                    |url| {
                        let tok = sign_image_proxy_token(&proxy_key, url, bucket_ts)?;
                        Some(format!("{public_base}/api/image-proxy?t={tok}"))
                    },
                );
                let mut cid_map: HashMap<String, (String, Vec<u8>)> = HashMap::new();
                if let Ok(blobs) = BlobStore::new(&state.paths.blobs_dir) {
                    for att in &detail.attachments {
                        if let Some(cid) = att.content_id.as_deref()
                            && let Ok(bytes) = blobs.get(&att.blob_hash)
                        {
                            cid_map.insert(cid.to_owned(), (att.content_type.clone(), bytes));
                        }
                    }
                }
                san.sandbox_document = inline_cid_images(&san.sandbox_document, &cid_map);
                (
                    Some(san.sandbox_document),
                    san.blocked_remote_images,
                    san.is_complex_edm,
                )
            } else {
                (None, 0, false)
            };

        Ok(Some(json!({
            "detail": detail,
            "sanitized_html": sanitized_html,
            "blocked_remote_images": blocked_remote_images,
            "is_complex_edm": is_complex_edm,
            "correspondence": correspondence,
            "thread_messages": thread_messages,
        })))
    })
    .await;
    match res {
        Ok(Ok(Some(payload))) => (StatusCode::OK, Json(payload)).into_response(),
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "邮件不存在"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取邮件详情失败"),
    }
}

async fn get_message_raw(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.message_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let Some(detail) = db.get_message_detail(&id).map_err(|e| e.to_string())? else {
            return Ok::<_, String>(None);
        };
        let raw = if let Some(hash) = detail.raw_blob_hash.as_deref() {
            BlobStore::new(&state.paths.blobs_dir)
                .ok()
                .and_then(|b| b.get(hash).ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        } else {
            format!(
                "From: {} <{}>\nTo: {}\nSubject: {}\n\n{}",
                detail.summary.from_name,
                detail.summary.from_addr,
                detail.summary.to_addrs.join(", "),
                detail.summary.subject,
                detail.text_body
            )
        };
        Ok(Some(raw))
    })
    .await;
    match res {
        Ok(Ok(Some(raw))) => (StatusCode::OK, Json(json!({ "raw": raw }))).into_response(),
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "邮件不存在"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取邮件源码失败"),
    }
}

#[derive(Debug, Deserialize)]
struct ReadRequest {
    is_read: bool,
}

async fn set_message_read(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Json(req): Json<ReadRequest>,
) -> Response {
    let st = state.clone();
    let mid = id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if !db.message_belongs_to(&mid, &uid).unwrap_or(false) {
            return Err("邮件不存在".into());
        }
        db.set_message_read(&mid, req.is_read)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => {
            spawn_remote_mail_op(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    && let Ok(db) = state.open_db()
                {
                    let _ = rt.block_on(sync_flag_to_remote(
                        &db,
                        &state.master_key(),
                        &id,
                        Some(req.is_read),
                        None,
                        false,
                    ));
                }
            });
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) if e == "邮件不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新已读状态失败"),
    }
}

async fn toggle_message_flag(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let st = state.clone();
    let mid = id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if !db.message_belongs_to(&mid, &uid).unwrap_or(false) {
            return Err("邮件不存在".into());
        }
        db.toggle_message_flag(&mid).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(flagged)) => {
            spawn_remote_mail_op(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    && let Ok(db) = state.open_db()
                {
                    let _ = rt.block_on(sync_flag_to_remote(
                        &db,
                        &state.master_key(),
                        &id,
                        None,
                        Some(flagged),
                        false,
                    ));
                }
            });
            (StatusCode::OK, Json(json!({ "is_flagged": flagged }))).into_response()
        }
        Ok(Err(e)) if e == "邮件不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新旗标状态失败"),
    }
}

#[derive(Debug, Deserialize)]
struct MoveRequest {
    target_folder_id: String,
}

async fn move_message(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Json(req): Json<MoveRequest>,
) -> Response {
    let st = state.clone();
    let mid = id.clone();
    let target = req.target_folder_id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if !db.message_belongs_to(&mid, &uid).unwrap_or(false)
            || !db.folder_belongs_to(&target, &uid).unwrap_or(false)
        {
            return Err("邮件或目标文件夹不存在".into());
        }
        let rref = db.get_message_remote_ref(&mid).ok().flatten();
        db.move_message_to_folder(&mid, &target)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(rref)
    })
    .await;
    match res {
        Ok(Ok(rref)) => {
            if let Some((acc_id, Some(from_remote), Some(uid_s))) = rref
                && let Ok(remote_uid) = uid_s.parse::<u32>()
            {
                let target_clone = req.target_folder_id;
                spawn_remote_mail_op(move || {
                    if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        && let Ok(db) = state.open_db()
                    {
                        let _ = rt.block_on(sync_move_to_remote(
                            &db,
                            &state.master_key(),
                            &acc_id,
                            &from_remote,
                            remote_uid,
                            &target_clone,
                        ));
                    }
                });
            }
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "移动邮件失败"),
    }
}

async fn delete_message(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let st = state.clone();
    let mid = id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if !db.message_belongs_to(&mid, &uid).unwrap_or(false) {
            return Err("邮件不存在".into());
        }
        db.move_message_to_trash(&mid).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => {
            spawn_remote_mail_op(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    && let Ok(db) = state.open_db()
                {
                    let _ = rt.block_on(sync_flag_to_remote(
                        &db,
                        &state.master_key(),
                        &id,
                        None,
                        None,
                        true,
                    ));
                }
            });
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Ok(Err(e)) if e == "邮件不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除邮件失败"),
    }
}

#[derive(Debug, Deserialize)]
struct BatchMessagesRequest {
    ids: Vec<String>,
    action: String,
    target_folder_id: Option<String>,
}

async fn batch_messages(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<BatchMessagesRequest>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if let Some(ref fid) = req.target_folder_id
            && req.action == "move"
            && !db.folder_belongs_to(fid, &uid).unwrap_or(false)
        {
            return Err("目标文件夹不存在".into());
        }
        let mut affected = 0usize;
        for id in req.ids.iter().take(500) {
            if !db.message_belongs_to(id, &uid).unwrap_or(false) {
                continue;
            }
            let ok = match req.action.as_str() {
                "mark_read" => db.set_message_read(id, true).is_ok(),
                "mark_unread" => db.set_message_read(id, false).is_ok(),
                "flag" => db.toggle_message_flag(id).is_ok(),
                "trash" => db.move_message_to_trash(id).is_ok(),
                "move" => req
                    .target_folder_id
                    .as_deref()
                    .is_some_and(|fid| db.move_message_to_folder(id, fid).is_ok()),
                _ => false,
            };
            if ok {
                affected += 1;
            }
        }
        Ok::<_, String>(affected)
    })
    .await;
    match res {
        Ok(Ok(affected)) => (StatusCode::OK, Json(json!({ "affected": affected }))).into_response(),
        Ok(Err(e)) => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::BAD_REQUEST, "批量操作失败"),
    }
}

#[derive(Debug, Deserialize)]
struct DraftAttachmentPayload {
    filename: String,
    #[serde(default = "default_octet_stream")]
    content_type: String,
    data_b64: String,
}

fn default_octet_stream() -> String {
    "application/octet-stream".into()
}

#[derive(Debug, Deserialize)]
struct SendOrDraftRequest {
    account_id: String,
    #[serde(default)]
    from_name: String,
    #[serde(default)]
    from_addr: String,
    #[serde(default)]
    to: Vec<String>,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    bcc: Vec<String>,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    text_body: String,
    #[serde(default)]
    html_body: Option<String>,
    #[serde(default)]
    in_reply_to: Option<String>,
    #[serde(default)]
    enable_tracking: bool,
    #[serde(default)]
    attachments: Vec<DraftAttachmentPayload>,
}

fn parse_addr_list(items: &[String]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some((n, rest)) = s.split_once('<')
                && let Some(addr) = rest.strip_suffix('>')
            {
                (
                    n.trim().trim_matches('"').to_owned(),
                    addr.trim().to_owned(),
                )
            } else {
                (String::new(), s.to_owned())
            }
        })
        .collect()
}

fn build_compose_draft(
    state: &AppState,
    owner_user_id: &str,
    req: &SendOrDraftRequest,
) -> Result<ComposeDraft, (StatusCode, String)> {
    let db = state
        .open_db()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if !db
        .account_belongs_to(&req.account_id, owner_user_id)
        .unwrap_or(false)
    {
        return Err((StatusCode::NOT_FOUND, "发件账号不存在".into()));
    }
    let (from_name, from_addr) = if req.from_addr.trim().is_empty() {
        let Some(acc) = db
            .list_accounts_for_user(owner_user_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .into_iter()
            .find(|a| a.id == req.account_id)
        else {
            return Err((StatusCode::NOT_FOUND, "发件账号不存在".into()));
        };
        (
            if req.from_name.trim().is_empty() {
                acc.name
            } else {
                req.from_name.trim().to_owned()
            },
            acc.email,
        )
    } else {
        (
            req.from_name.trim().to_owned(),
            req.from_addr.trim().to_owned(),
        )
    };

    let mut atts = Vec::with_capacity(req.attachments.len());
    let mut total = 0usize;
    for a in &req.attachments {
        let bytes = BASE64.decode(a.data_b64.trim()).map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                format!("附件 {} Base64 无效：{e}", a.filename),
            )
        })?;
        total = total.saturating_add(bytes.len());
        if total > MAX_UPLOAD_BYTES {
            return Err((StatusCode::BAD_REQUEST, "附件总大小超过 25 MiB 限制".into()));
        }
        atts.push(DraftAttachment {
            filename: a.filename.trim().to_owned(),
            content_type: a.content_type.trim().to_owned(),
            data: bytes,
        });
    }

    Ok(ComposeDraft {
        from_name,
        from_addr,
        to_addrs: parse_addr_list(&req.to),
        cc_addrs: parse_addr_list(&req.cc),
        bcc_addrs: parse_addr_list(&req.bcc),
        subject: req.subject.clone(),
        text_body: req.text_body.clone(),
        html_body: req.html_body.clone(),
        in_reply_to: req.in_reply_to.clone(),
        attachments: atts,
    })
}

async fn send_message(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<SendOrDraftRequest>,
) -> Response {
    let draft = match build_compose_draft(&state, &auth.user.id, &req) {
        Ok(d) => d,
        Err((code, e)) => return json_error(code, e),
    };
    let mut db = match state.open_db() {
        Ok(d) => d,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let blobs = match BlobStore::new(&state.paths.blobs_dir) {
        Ok(b) => b,
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    match send_draft_for_account(
        &mut db,
        &blobs,
        &req.account_id,
        &state.master_key(),
        &draft,
        req.enable_tracking,
    )
    .await
    {
        Ok(id) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "message_id": id })),
        )
            .into_response(),
        Err(e) => json_error(StatusCode::BAD_GATEWAY, format!("发信失败：{e}")),
    }
}

async fn save_draft(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<SendOrDraftRequest>,
) -> Response {
    let draft = match build_compose_draft(&state, &auth.user.id, &req) {
        Ok(d) => d,
        Err((code, e)) => return json_error(code, e),
    };
    let res = tokio::task::spawn_blocking(move || {
        let mut db = state.open_db()?;
        db.save_draft(&req.account_id, &draft, Utc::now().timestamp())
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(id)) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "message_id": id })),
        )
            .into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存草稿失败"),
    }
}

async fn list_scheduled(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        db.list_pending_scheduled_sends_for_user(&uid)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "items": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取定时发送失败"),
    }
}

#[derive(Debug, Deserialize)]
struct CreateScheduledRequest {
    send_at: i64,
    #[serde(flatten)]
    mail: SendOrDraftRequest,
}

async fn create_scheduled(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<CreateScheduledRequest>,
) -> Response {
    let draft = match build_compose_draft(&state, &auth.user.id, &req.mail) {
        Ok(d) => d,
        Err((code, e)) => return json_error(code, e),
    };
    let now = Utc::now().timestamp();
    if req.send_at <= now {
        return json_error(StatusCode::BAD_REQUEST, "定时发送时间必须晚于当前时间");
    }
    let res = tokio::task::spawn_blocking(move || {
        let mut db = state.open_db()?;
        db.enqueue_scheduled_send(
            &req.mail.account_id,
            &draft,
            req.mail.enable_tracking,
            req.send_at,
            now,
        )
        .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok((sched_id, outbox_msg_id))) => (
            StatusCode::CREATED,
            Json(json!({ "id": sched_id, "outbox_msg_id": outbox_msg_id })),
        )
            .into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "创建定时发送失败"),
    }
}

async fn cancel_scheduled(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.scheduled_send_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(false);
        }
        db.cancel_scheduled_send(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(true)) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Ok(false)) => json_error(StatusCode::NOT_FOUND, "定时任务不存在或已执行"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "取消定时发送失败"),
    }
}

#[derive(Debug, Deserialize)]
struct AttachmentQuery {
    q: Option<String>,
}

async fn list_attachments(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Query(q): Query<AttachmentQuery>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        db.list_attachment_items_for_user(&uid, q.q.as_deref())
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "items": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取附件列表失败"),
    }
}

async fn download_attachment(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.attachment_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let Some(meta) = db.get_attachment(&id).map_err(|e| e.to_string())? else {
            return Ok::<_, String>(None);
        };
        let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
        let bytes = blobs.get(&meta.blob_hash).map_err(|e| e.to_string())?;
        Ok(Some((meta, bytes)))
    })
    .await;
    match res {
        Ok(Ok(Some((meta, bytes)))) => {
            let cd_val = build_attachment_disposition(&meta.filename);
            let ct_val = if is_active_content_type(&meta.content_type) {
                HeaderValue::from_static("application/octet-stream")
            } else {
                HeaderValue::from_str(&meta.content_type)
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
            };
            (
                StatusCode::OK,
                [
                    (CONTENT_TYPE, ct_val),
                    (CONTENT_DISPOSITION, cd_val),
                    (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
                    (
                        CONTENT_SECURITY_POLICY,
                        HeaderValue::from_static("default-src 'none'; sandbox"),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "附件不存在"),
        Ok(Err(e)) => json_error(StatusCode::NOT_FOUND, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "下载附件失败"),
    }
}

async fn list_tags(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_tags_for_user(&uid)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(tags)) => (StatusCode::OK, Json(json!({ "tags": tags }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取标签失败"),
    }
}

async fn upsert_tag(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut tag): Json<Tag>,
) -> Response {
    let is_update = !tag.id.trim().is_empty();
    if !is_update {
        tag.id = format!("tag-{}", Uuid::new_v4().simple());
    }
    let id = tag.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.tag_belongs_to(&tag.id, &uid).unwrap_or(false) {
            return Err("标签不存在".into());
        }
        db.upsert_tag_for_user(&uid, &tag)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e == "标签不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存标签失败"),
    }
}

async fn delete_tag(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.tag_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("标签不存在".into());
        }
        db.delete_tag(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e == "标签不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除标签失败"),
    }
}

async fn add_message_tag(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path((msg_id, tag_id)): Path<(String, String)>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.message_belongs_to(&msg_id, &uid).unwrap_or(false)
            || !db.tag_belongs_to(&tag_id, &uid).unwrap_or(false)
        {
            return Err("邮件或标签不存在".into());
        }
        db.add_tag_to_message(&msg_id, &tag_id)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::BAD_REQUEST, "添加标签失败"),
    }
}

async fn remove_message_tag(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path((msg_id, tag_id)): Path<(String, String)>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.message_belongs_to(&msg_id, &uid).unwrap_or(false)
            || !db.tag_belongs_to(&tag_id, &uid).unwrap_or(false)
        {
            return Err("邮件或标签不存在".into());
        }
        db.remove_tag_from_message(&msg_id, &tag_id)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::BAD_REQUEST, "移除标签失败"),
    }
}

async fn list_saved_searches(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let items = db
            .list_saved_searches_for_user(&uid)
            .map_err(|e| e.to_string())?;
        let now = Utc::now().timestamp();
        let today_unread = db
            .list_saved_search_for_user(&uid, &SavedSearchKind::TodayUnread, now)
            .map(|v| v.len())
            .unwrap_or(0);
        let unreplied_3d = db
            .list_saved_search_for_user(&uid, &SavedSearchKind::UnrepliedThreeDays, now)
            .map(|v| v.len())
            .unwrap_or(0);
        Ok::<_, String>(json!({
            "items": items,
            "today_unread_count": today_unread,
            "unreplied_3d_count": unreplied_3d,
        }))
    })
    .await;
    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取搜索文件夹失败"),
    }
}

async fn upsert_saved_search(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut ss): Json<SavedSearch>,
) -> Response {
    let is_update = !ss.id.trim().is_empty();
    if !is_update {
        ss.id = format!("ss-{}", Uuid::new_v4().simple());
    }
    let id = ss.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.saved_search_belongs_to(&ss.id, &uid).unwrap_or(false) {
            return Err("搜索文件夹不存在".into());
        }
        db.upsert_saved_search_for_user(&uid, &ss)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存搜索文件夹失败"),
    }
}

async fn delete_saved_search(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.saved_search_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("搜索文件夹不存在".into());
        }
        db.delete_saved_search(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除搜索文件夹失败"),
    }
}

async fn list_signatures(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_signatures_for_user(&uid)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "items": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取签名失败"),
    }
}

async fn upsert_signature(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut sig): Json<Signature>,
) -> Response {
    let is_update = !sig.id.trim().is_empty();
    if !is_update {
        sig.id = format!("sig-{}", Uuid::new_v4().simple());
    }
    let id = sig.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.signature_belongs_to(&sig.id, &uid).unwrap_or(false) {
            return Err("签名不存在".into());
        }
        if let Some(ref aid) = sig.account_id
            && !db.account_belongs_to(aid, &uid).unwrap_or(false)
        {
            return Err("关联账号不存在".into());
        }
        db.upsert_signature_for_user(&uid, &sig)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存签名失败"),
    }
}

async fn delete_signature(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.signature_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("签名不存在".into());
        }
        db.delete_signature(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除签名失败"),
    }
}

async fn set_default_signature(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.signature_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("签名不存在".into());
        }
        db.set_default_signature_for_user(&uid, &id)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "设置默认签名失败"),
    }
}

async fn list_templates(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_templates_for_user(&uid)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "items": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取模板失败"),
    }
}

async fn upsert_template(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut tpl): Json<MailTemplate>,
) -> Response {
    let is_update = !tpl.id.trim().is_empty();
    if !is_update {
        tpl.id = format!("tpl-{}", Uuid::new_v4().simple());
    }
    let id = tpl.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.template_belongs_to(&tpl.id, &uid).unwrap_or(false) {
            return Err("模板不存在".into());
        }
        db.upsert_template_for_user(&uid, &tpl)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存模板失败"),
    }
}

async fn delete_template(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.template_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("模板不存在".into());
        }
        db.delete_template(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除模板失败"),
    }
}

async fn read_multipart_file_and_field(
    mut multipart: Multipart,
    target_field: &str,
) -> Result<(Vec<u8>, Option<String>), String> {
    let mut file_bytes = None;
    let mut extra = None;
    while let Some(field) = multipart.next_field().await.map_err(|e| e.to_string())? {
        let name = field.name().unwrap_or("").to_owned();
        if name == "file" {
            let data = field.bytes().await.map_err(|e| e.to_string())?;
            if data.len() > MAX_IMPORT_BYTES {
                return Err("上传文件超过大小限制".into());
            }
            file_bytes = Some(data.to_vec());
        } else if name == target_field {
            extra = Some(field.text().await.map_err(|e| e.to_string())?);
        }
    }
    let bytes = file_bytes.ok_or_else(|| "缺少上传文件 file 字段".to_owned())?;
    Ok((bytes, extra))
}

async fn import_eml(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    multipart: Multipart,
) -> Response {
    let (bytes, account_id) = match read_multipart_file_and_field(multipart, "account_id").await {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let mut db = state.open_db()?;
        let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
        let acc_id = match account_id.filter(|s| !s.trim().is_empty()) {
            Some(id) => {
                if !db.account_belongs_to(&id, &uid).unwrap_or(false) {
                    return Err("账号不存在".into());
                }
                id
            }
            None => db
                .list_accounts_for_user(&uid)
                .map_err(|e| e.to_string())?
                .into_iter()
                .next()
                .map(|a| a.id)
                .ok_or_else(|| "请先添加邮箱账号".to_owned())?,
        };
        let folder_id = db
            .find_folder_by_role(&acc_id, FolderRole::Inbox)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "找不到收件箱".to_owned())?;
        let tmp = rustmail_core::storage::write_restricted_temp_file(
            &std::env::temp_dir(),
            "rustmail-import",
            "eml",
            &bytes,
        )
        .map_err(|e| e.to_string())?;
        let res =
            import_eml_file(&mut db, &blobs, &acc_id, &folder_id, &tmp).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&tmp);
        res
    })
    .await;
    match res {
        Ok(Ok(id)) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e == "账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导入 EML 失败"),
    }
}

async fn import_mbox(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    multipart: Multipart,
) -> Response {
    let Ok(_permit) = IMPORT_SEM.acquire().await else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "导入队列不可用");
    };
    let (bytes, account_id) = match read_multipart_file_and_field(multipart, "account_id").await {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
    };
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let mut db = state.open_db()?;
        let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
        let acc_id = match account_id.filter(|s| !s.trim().is_empty()) {
            Some(id) => {
                if !db.account_belongs_to(&id, &uid).unwrap_or(false) {
                    return Err("账号不存在".into());
                }
                id
            }
            None => db
                .list_accounts_for_user(&uid)
                .map_err(|e| e.to_string())?
                .into_iter()
                .next()
                .map(|a| a.id)
                .ok_or_else(|| "请先添加邮箱账号".to_owned())?,
        };
        let folder_id = db
            .find_folder_by_role(&acc_id, FolderRole::Inbox)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "找不到收件箱".to_owned())?;
        let tmp = rustmail_core::storage::write_restricted_temp_file(
            &std::env::temp_dir(),
            "rustmail-import",
            "mbox",
            &bytes,
        )
        .map_err(|e| e.to_string())?;
        drop(bytes);
        let res =
            import_mbox_file(&mut db, &blobs, &acc_id, &folder_id, &tmp).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&tmp);
        res
    })
    .await;
    match res {
        Ok(Ok(count)) => (StatusCode::OK, Json(json!({ "imported": count }))).into_response(),
        Ok(Err(e)) if e == "账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导入 MBOX 失败"),
    }
}

async fn export_eml(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.message_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("邮件不存在".into());
        }
        let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
        let tmp = rustmail_core::storage::write_restricted_temp_file(
            &std::env::temp_dir(),
            "rustmail-export",
            "eml",
            &[],
        )
        .map_err(|e| e.to_string())?;
        let res = export_message_to_eml(&db, &blobs, &id, &tmp)
            .map_err(|e| e.to_string())
            .and_then(|_| std::fs::read(&tmp).map_err(|e| e.to_string()));
        let _ = std::fs::remove_file(&tmp);
        res
    })
    .await;
    match res {
        Ok(Ok(data)) => (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static("message/rfc822")),
                (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
                (
                    CONTENT_DISPOSITION,
                    HeaderValue::from_static("attachment; filename=\"message.eml\""),
                ),
            ],
            data,
        )
            .into_response(),
        Ok(Err(e)) if e == "邮件不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导出 EML 失败"),
    }
}

async fn export_mbox(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(folder_id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.folder_belongs_to(&folder_id, &uid).unwrap_or(false) {
            return Err("文件夹不存在".into());
        }
        let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
        let tmp = rustmail_core::storage::write_restricted_temp_file(
            &std::env::temp_dir(),
            "rustmail-export",
            "mbox",
            &[],
        )
        .map_err(|e| e.to_string())?;
        let res = export_folder_to_mbox(&db, &blobs, &folder_id, &tmp)
            .map_err(|e| e.to_string())
            .and_then(|_| std::fs::read(&tmp).map_err(|e| e.to_string()));
        let _ = std::fs::remove_file(&tmp);
        res
    })
    .await;
    match res {
        Ok(Ok(data)) => (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static("application/mbox")),
                (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
                (
                    CONTENT_DISPOSITION,
                    HeaderValue::from_static("attachment; filename=\"folder.mbox\""),
                ),
            ],
            data,
        )
            .into_response(),
        Ok(Err(e)) if e == "文件夹不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导出 MBOX 失败"),
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ImageProxyClaims {
    u: String,
    e: i64,
}

#[derive(Debug, Deserialize)]
struct ImageProxyQuery {
    t: String,
}

fn derive_image_proxy_key(master_key: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rustmail-image-proxy-v1:");
    h.update(master_key);
    h.finalize().into()
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let digest: [u8; 32] = Sha256::digest(key).into();
        block[..32].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block[i];
        opad[i] ^= block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn sign_image_proxy_token(key: &[u8; 32], url: &str, now_ts: i64) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_IMAGE_PROXY_URL_LEN {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let payload = serde_json::to_vec(&ImageProxyClaims {
        u: trimmed.to_owned(),
        e: now_ts.saturating_add(IMAGE_PROXY_TTL_SECS),
    })
    .ok()?;
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload);
    let sig_b64 = URL_SAFE_NO_PAD.encode(hmac_sha256(key, payload_b64.as_bytes()));
    Some(format!("{payload_b64}.{sig_b64}"))
}

fn verify_image_proxy_token(key: &[u8; 32], token: &str, now_ts: i64) -> Option<String> {
    if token.len() > 4096 {
        return None;
    }
    let (payload_b64, sig_b64) = token.split_once('.')?;
    if payload_b64.is_empty() || sig_b64.is_empty() || sig_b64.contains('.') {
        return None;
    }
    let expected = URL_SAFE_NO_PAD.encode(hmac_sha256(key, payload_b64.as_bytes()));
    if !constant_time_eq(sig_b64.as_bytes(), expected.as_bytes()) {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let claims: ImageProxyClaims = serde_json::from_slice(&raw).ok()?;
    if claims.e < now_ts || claims.u.is_empty() || claims.u.len() > MAX_IMAGE_PROXY_URL_LEN {
        return None;
    }
    let parsed = reqwest::Url::parse(&claims.u).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    Some(claims.u)
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && matches!(&bytes[8..12], b"avif" | b"avis")
    {
        Some("image/avif")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        Some("image/x-icon")
    } else {
        None
    }
}

fn detect_safe_image_mime(header_ct: Option<&str>, bytes: &[u8]) -> Option<&'static str> {
    let ct = header_ct
        .and_then(|s| s.split(';').next())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if ct.is_empty() || ct == "application/octet-stream" {
        return sniff_image_mime(bytes);
    }
    let header_ok = matches!(
        ct.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/jpg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "image/bmp"
            | "image/x-icon"
            | "image/vnd.microsoft.icon"
    );
    if !header_ok {
        return None;
    }
    // Verify magic bytes so spoofed Content-Type headers cannot smuggle SVG/HTML/JS.
    sniff_image_mime(bytes)
}

async fn image_proxy(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ImageProxyQuery>,
) -> Response {
    let key = derive_image_proxy_key(state.master_key().as_bytes());
    let Some(mut current_url) = verify_image_proxy_token(&key, &q.t, Utc::now().timestamp()) else {
        return json_error(StatusCode::FORBIDDEN, "图片代理凭证无效或已过期");
    };
    // Cap concurrent downloads so parallel requests cannot multiply 10 MiB buffers into an OOM.
    let Ok(Ok(_permit)) =
        tokio::time::timeout(std::time::Duration::from_secs(5), IMAGE_PROXY_SEM.acquire()).await
    else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "图片代理繁忙，请稍后重试");
    };

    // Always block private/loopback/metadata targets on every redirect hop to prevent SSRF/DNS rebinding.
    for hop in 0..=MAX_IMAGE_PROXY_REDIRECTS {
        let Ok((host, pinned_addrs)) =
            rustmail_proto::tls::validate_outbound_http_url(&current_url, false).await
        else {
            return json_error(StatusCode::FORBIDDEN, "禁止代理访问该地址");
        };

        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(10))
            .user_agent("RustMail-ImageProxy/1.0");
        if !pinned_addrs.is_empty() {
            builder = builder.resolve_to_addrs(&host, &pinned_addrs);
        }
        let Ok(client) = builder.build() else {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "初始化图片代理失败");
        };

        let Ok(mut resp) = client.get(&current_url).send().await else {
            return json_error(StatusCode::BAD_GATEWAY, "拉取远程图片失败");
        };

        let status = resp.status();
        if status.is_redirection() {
            if hop >= MAX_IMAGE_PROXY_REDIRECTS {
                return json_error(StatusCode::BAD_GATEWAY, "图片重定向次数过多");
            }
            let Some(loc) = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()) else {
                return json_error(StatusCode::BAD_GATEWAY, "图片重定向缺少目标地址");
            };
            let Ok(next_url) = reqwest::Url::parse(&current_url).and_then(|b| b.join(loc)) else {
                return json_error(StatusCode::BAD_GATEWAY, "图片重定向地址无效");
            };
            let next_str = next_url.to_string();
            if !matches!(next_url.scheme(), "http" | "https")
                || next_str.len() > MAX_IMAGE_PROXY_URL_LEN
            {
                return json_error(StatusCode::FORBIDDEN, "禁止代理访问该跳转地址");
            }
            current_url = next_str;
            continue;
        }

        if !status.is_success() {
            return json_error(StatusCode::BAD_GATEWAY, "远程图片服务返回异常");
        }

        if resp
            .content_length()
            .is_some_and(|len| len > MAX_IMAGE_PROXY_BYTES as u64)
        {
            return json_error(StatusCode::PAYLOAD_TOO_LARGE, "远程图片超过大小限制");
        }

        let header_ct = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        let mut buf = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if buf.len().saturating_add(chunk.len()) > MAX_IMAGE_PROXY_BYTES {
                        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "远程图片超过大小限制");
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => return json_error(StatusCode::BAD_GATEWAY, "读取远程图片中断"),
            }
        }

        if buf.is_empty() {
            return json_error(StatusCode::BAD_GATEWAY, "远程图片内容为空");
        }
        let Some(safe_mime) = detect_safe_image_mime(header_ct.as_deref(), &buf) else {
            return json_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "不支持的图片格式");
        };

        return (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static(safe_mime)),
                (
                    CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=3600"),
                ),
                (
                    CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static("default-src 'none'; sandbox"),
                ),
                (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            ],
            buf,
        )
            .into_response();
    }

    json_error(StatusCode::BAD_GATEWAY, "拉取远程图片失败")
}

#[cfg(test)]
mod image_proxy_tests {
    use super::*;

    #[test]
    fn signs_verifies_and_rejects_tampered_or_expired_tokens() {
        let key = derive_image_proxy_key(&[7u8; 32]);
        let url = "https://cdn.example.com/banner.png";
        let tok = sign_image_proxy_token(&key, url, 1_000).unwrap();
        assert_eq!(
            verify_image_proxy_token(&key, &tok, 1_000).as_deref(),
            Some(url)
        );
        assert_eq!(
            verify_image_proxy_token(&key, &tok, 1_000 + IMAGE_PROXY_TTL_SECS).as_deref(),
            Some(url)
        );
        assert!(verify_image_proxy_token(&key, &tok, 1_001 + IMAGE_PROXY_TTL_SECS).is_none());

        let (p, s) = tok.split_once('.').unwrap();
        let flip = if s.ends_with('a') { 'b' } else { 'a' };
        let bad_sig = format!("{p}.{}{flip}", &s[..s.len() - 1]);
        assert!(verify_image_proxy_token(&key, &bad_sig, 1_000).is_none());
        assert!(verify_image_proxy_token(&key, "invalid", 1_000).is_none());
        assert!(sign_image_proxy_token(&key, "javascript:alert(1)", 1_000).is_none());
        assert!(
            sign_image_proxy_token(&key, &format!("https://a.test/{}", "x".repeat(2050)), 1_000)
                .is_none()
        );
    }

    #[test]
    fn detects_safe_raster_mime_and_rejects_svg_or_spoofed_types() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        let jpg = [0xFF, 0xD8, 0xFF, 0xE0];
        let gif = b"GIF89a\x01\x00";
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";

        assert_eq!(
            detect_safe_image_mime(Some("image/png; charset=utf-8"), &png),
            Some("image/png")
        );
        assert_eq!(
            detect_safe_image_mime(Some("application/octet-stream"), &jpg),
            Some("image/jpeg")
        );
        assert_eq!(detect_safe_image_mime(None, gif), Some("image/gif"));
        assert_eq!(detect_safe_image_mime(Some("image/svg+xml"), svg), None);
        assert_eq!(detect_safe_image_mime(Some("image/png"), svg), None);
        assert_eq!(detect_safe_image_mime(Some("text/html"), &png), None);
    }
}
