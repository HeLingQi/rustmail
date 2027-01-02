#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Utc;
use rustmail_core::campaign::{
    Campaign, CampaignConfig, CampaignMode, CampaignStats, CampaignStatus, TabularDataset,
    auto_detect_email_column, build_campaign_recipients, dataset_from_contacts, load_tabular_file,
    parse_recipient_lines, render_recipient_preview,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::{AuthContext, json_error};
use crate::state::AppState;
use crate::worker::{pause_campaign_task, start_campaign_task};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/campaigns", get(list_campaigns).post(create_campaign))
        .route(
            "/api/campaigns/parse-dataset",
            post(parse_dataset).layer(axum::extract::DefaultBodyLimit::max(22 * 1024 * 1024)),
        )
        .route("/api/campaigns/preview", post(preview_campaign))
        .route("/api/campaigns/{id}", delete(delete_campaign))
        .route("/api/campaigns/{id}/recipients", get(list_recipients))
        .route("/api/campaigns/{id}/start", post(start_campaign))
        .route("/api/campaigns/{id}/pause", post(pause_campaign))
        .route("/api/campaigns/{id}/retry-failed", post(retry_failed))
        .route(
            "/api/campaigns/{id}/recipients/{rid}/retry",
            post(retry_single_recipient),
        )
}

async fn list_campaigns(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_campaigns_for_user(&uid)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(items)) => (StatusCode::OK, Json(json!({ "campaigns": items }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取群发任务失败"),
    }
}

#[derive(Debug, Deserialize)]
struct CreateCampaignRequest {
    account_id: String,
    name: String,
    mode: CampaignMode,
    config: CampaignConfig,
    headers: Vec<String>,
    rows: Vec<BTreeMap<String, String>>,
    email_column: String,
}

async fn create_campaign(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<CreateCampaignRequest>,
) -> Response {
    if req.name.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "任务名称不能为空");
    }
    if req
        .config
        .attachment_column
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "Web 端禁止通过 attachment_column 引用服务端本地文件路径",
        );
    }
    if req.rows.len() > rustmail_core::campaign::MAX_DATASET_ROWS {
        return json_error(StatusCode::BAD_REQUEST, "单次群发收件人数量超过上限");
    }
    let cid = format!("camp-{}", Uuid::new_v4().simple());
    let dataset = TabularDataset {
        headers: req.headers,
        rows: req.rows,
    };
    let (recipients, report) = build_campaign_recipients(&cid, &dataset, &req.email_column);
    if recipients.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "没有有效的收件人邮箱");
    }
    let cid_ret = cid.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let mut db = state.open_db()?;
        if !db
            .account_belongs_to(&req.account_id, &uid)
            .unwrap_or(false)
        {
            return Err("发件账号不存在".into());
        }
        for sender_id in &req.config.sender_account_ids {
            if !db.account_belongs_to(sender_id, &uid).unwrap_or(false) {
                return Err("发件账号不存在".into());
            }
        }
        let camp = Campaign {
            id: cid,
            account_id: req.account_id,
            name: req.name.trim().to_owned(),
            mode: req.mode,
            status: CampaignStatus::Draft,
            config: req.config,
            created_at: Utc::now().timestamp(),
            stats: CampaignStats::default(),
        };
        db.create_campaign(&camp, &recipients)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (
            StatusCode::CREATED,
            Json(json!({
                "id": cid_ret,
                "valid": report.valid,
                "invalid": report.invalid,
                "duplicate": report.duplicate,
            })),
        )
            .into_response(),
        Ok(Err(e)) if e == "发件账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "创建群发任务失败"),
    }
}

async fn delete_campaign(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let owned = state
        .open_db()
        .ok()
        .and_then(|db| db.campaign_belongs_to(&id, &uid).ok())
        .unwrap_or(false);
    if !owned {
        return json_error(StatusCode::NOT_FOUND, "群发任务不存在");
    }
    pause_campaign_task(&state, &id);
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .delete_campaign(&id)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除群发任务失败"),
    }
}

#[derive(Debug, Deserialize)]
struct RecipientsQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn list_recipients(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Query(q): Query<RecipientsQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let offset = q.offset.unwrap_or(0);
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.campaign_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let items = db
            .list_campaign_recipients(&id, limit, offset)
            .map_err(|e| e.to_string())?;
        Ok(Some(items))
    })
    .await;
    match res {
        Ok(Ok(Some(items))) => {
            (StatusCode::OK, Json(json!({ "recipients": items }))).into_response()
        }
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "群发任务不存在"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取收件人失败"),
    }
}

static DATASET_PARSE_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

async fn parse_dataset(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    mut multipart: Multipart,
) -> Response {
    let Ok(_permit) = DATASET_PARSE_SEM.acquire().await else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "表格解析队列繁忙");
    };
    let mut file_info: Option<(String, Vec<u8>)> = None;
    let mut raw_text: Option<String> = None;
    let mut from_crm = false;
    let mut group_id: Option<String> = None;

    while let Ok(Some(field)) = multipart.next_field().await {
        match field.name() {
            Some("file") => {
                let fname = field.file_name().unwrap_or("data.csv").to_owned();
                if let Ok(data) = field.bytes().await
                    && data.len() <= 20 * 1024 * 1024
                {
                    file_info = Some((fname, data.to_vec()));
                }
            }
            Some("text") => {
                if let Ok(t) = field.text().await {
                    if t.len() > 2 * 1024 * 1024 {
                        return json_error(StatusCode::BAD_REQUEST, "粘贴文本超过 2 MiB 上限");
                    }
                    raw_text = Some(t);
                }
            }
            Some("from_crm") => {
                from_crm = field
                    .text()
                    .await
                    .is_ok_and(|s| matches!(s.as_str(), "true" | "1"));
            }
            Some("group_id") => group_id = field.text().await.ok().filter(|s| !s.trim().is_empty()),
            _ => {}
        }
    }

    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let dataset = if from_crm {
            let db = state.open_db()?;
            let contacts = db
                .list_contacts_for_user(&uid, group_id.as_deref(), None)
                .map_err(|e| e.to_string())?;
            dataset_from_contacts(&contacts)
        } else if let Some((fname, bytes)) = file_info {
            let ext = fname
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .filter(|e| matches!(e.as_str(), "csv" | "tsv" | "xlsx" | "xls" | "xlsb" | "ods"))
                .ok_or_else(|| "仅支持 csv/tsv/xlsx/xls/xlsb/ods 格式".to_owned())?;
            let tmp = rustmail_core::storage::write_restricted_temp_file(
                &std::env::temp_dir(),
                "rustmail-camp",
                &ext,
                &bytes,
            )
            .map_err(|e| e.to_string())?;
            let parsed = load_tabular_file(&tmp).map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&tmp);
            parsed?
        } else if let Some(txt) = raw_text {
            parse_recipient_lines(&txt)
        } else {
            return Err("请上传表格文件、粘贴收件人列表或选择从 CRM 导入".into());
        };
        let detected_email = auto_detect_email_column(&dataset.headers);
        Ok::<_, String>(json!({
            "headers": dataset.headers,
            "rows": dataset.rows,
            "detected_email_column": detected_email,
        }))
    })
    .await;

    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "解析收件人数据失败"),
    }
}

#[derive(Debug, Deserialize)]
struct PreviewRequest {
    config: CampaignConfig,
    email: String,
    #[serde(default)]
    vars: BTreeMap<String, String>,
    #[serde(default)]
    index: usize,
}

async fn preview_campaign(_auth: AuthContext, Json(req): Json<PreviewRequest>) -> Response {
    let rendered =
        render_recipient_preview("preview", &req.config, req.index, &req.email, &req.vars);
    (
        StatusCode::OK,
        Json(json!({
            "to_email": rendered.to_email,
            "to_name": rendered.to_name,
            "subject": rendered.subject,
            "html_body": rendered.html_body,
            "text_body": rendered.text_body,
            "missing_vars": rendered.missing_vars,
        })),
    )
        .into_response()
}

async fn start_campaign(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let owned = state
        .open_db()
        .ok()
        .and_then(|db| db.campaign_belongs_to(&id, &auth.user.id).ok())
        .unwrap_or(false);
    if !owned {
        return json_error(StatusCode::NOT_FOUND, "群发任务不存在");
    }
    match start_campaign_task(state, id) {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response(),
        Err(e) => json_error(StatusCode::CONFLICT, e),
    }
}

async fn pause_campaign(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let owned = state
        .open_db()
        .ok()
        .and_then(|db| db.campaign_belongs_to(&id, &auth.user.id).ok())
        .unwrap_or(false);
    if !owned {
        return json_error(StatusCode::NOT_FOUND, "群发任务不存在");
    }
    pause_campaign_task(&state, &id);
    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

async fn retry_failed(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.campaign_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("群发任务不存在".into());
        }
        db.retry_failed_recipients(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(count)) => (StatusCode::OK, Json(json!({ "retried": count }))).into_response(),
        Ok(Err(e)) if e == "群发任务不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "重试失败收件人出错"),
    }
}

async fn retry_single_recipient(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path((_cid, rid)): Path<(String, String)>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db
            .campaign_recipient_belongs_to(&rid, &uid)
            .unwrap_or(false)
        {
            return Err("收件人不存在".into());
        }
        db.retry_single_recipient(&rid).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e == "收件人不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "重试收件人失败"),
    }
}
