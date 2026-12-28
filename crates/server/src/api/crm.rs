#![forbid(unsafe_code)]

use std::sync::Arc;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use chrono::Utc;
use rustmail_core::io_port::{export_contacts_csv_for_user, import_contacts_csv_for_user};
use rustmail_core::model::{Contact, ContactGroup};
use rustmail_core::rules::{
    MailRule, list_rules_for_user, run_rules_on_folder_for_user, save_rule_for_user,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::{AuthContext, json_error};
use crate::state::AppState;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/contact-groups", get(list_groups).post(upsert_group))
        .route("/api/contacts", get(list_contacts).post(upsert_contact))
        .route(
            "/api/contacts/{id}",
            put(update_contact).delete(delete_contact),
        )
        .route("/api/contacts/{id}/notes", get(list_notes).post(add_note))
        .route(
            "/api/contacts/import-csv",
            post(import_csv).layer(axum::extract::DefaultBodyLimit::max(22 * 1024 * 1024)),
        )
        .route("/api/contacts/export-csv", get(export_csv))
        .route("/api/rules", get(get_rules).post(create_rule))
        .route("/api/rules/{id}", put(update_rule).delete(delete_rule))
        .route("/api/rules/{id}/enabled", patch(toggle_rule))
        .route("/api/rules/run", post(run_rules))
}

async fn list_groups(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_contact_groups_for_user(&uid)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(groups)) => (StatusCode::OK, Json(json!({ "groups": groups }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取联系人分组失败"),
    }
}

async fn upsert_group(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut g): Json<ContactGroup>,
) -> Response {
    if g.name.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "分组名称不能为空");
    }
    let is_update = !g.id.trim().is_empty();
    if !is_update {
        g.id = format!("grp-{}", Uuid::new_v4().simple());
    }
    let id = g.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.contact_group_belongs_to(&g.id, &uid).unwrap_or(false) {
            return Err("分组不存在".into());
        }
        db.upsert_contact_group_for_user(&uid, &g)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e == "分组不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存分组失败"),
    }
}

#[derive(Debug, Deserialize)]
struct ContactsQuery {
    group_id: Option<String>,
    q: Option<String>,
}

async fn list_contacts(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Query(q): Query<ContactsQuery>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        state
            .open_db()?
            .list_contacts_for_user(&uid, q.group_id.as_deref(), q.q.as_deref())
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(contacts)) => (StatusCode::OK, Json(json!({ "contacts": contacts }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取联系人失败"),
    }
}

async fn upsert_contact(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut c): Json<Contact>,
) -> Response {
    if !c.email.contains('@') {
        return json_error(StatusCode::BAD_REQUEST, "请输入有效的联系人邮箱");
    }
    let is_update = !c.id.trim().is_empty();
    if !is_update {
        c.id = format!("ct-{}", Uuid::new_v4().simple());
    }
    let id = c.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.contact_belongs_to(&c.id, &uid).unwrap_or(false) {
            return Err("联系人不存在".into());
        }
        if let Some(ref gid) = c.group_id
            && !db.contact_group_belongs_to(gid, &uid).unwrap_or(false)
        {
            return Err("分组不存在".into());
        }
        db.upsert_contact_for_user(&uid, &c)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存联系人失败"),
    }
}

async fn update_contact(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Json(mut c): Json<Contact>,
) -> Response {
    c.id = id.clone();
    if !c.email.contains('@') {
        return json_error(StatusCode::BAD_REQUEST, "请输入有效的联系人邮箱");
    }
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.contact_belongs_to(&c.id, &uid).unwrap_or(false) {
            return Err("联系人不存在".into());
        }
        if let Some(ref gid) = c.group_id
            && !db.contact_group_belongs_to(gid, &uid).unwrap_or(false)
        {
            return Err("分组不存在".into());
        }
        db.upsert_contact_for_user(&uid, &c)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新联系人失败"),
    }
}

async fn delete_contact(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.contact_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("联系人不存在".into());
        }
        db.delete_contact(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e == "联系人不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除联系人失败"),
    }
}

async fn list_notes(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.contact_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let notes = db.list_contact_notes(&id).map_err(|e| e.to_string())?;
        let contact = db
            .list_contacts_for_user(&uid, None, None)
            .ok()
            .and_then(|all| all.into_iter().find(|c| c.id == id));
        let correspondence = contact
            .map(|c| {
                db.list_correspondence_for_user(&uid, &c.email, 20)
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        Ok(Some(json!({
            "notes": notes,
            "correspondence": correspondence,
        })))
    })
    .await;
    match res {
        Ok(Ok(Some(payload))) => (StatusCode::OK, Json(payload)).into_response(),
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "联系人不存在"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取联系人备注失败"),
    }
}

#[derive(Debug, Deserialize)]
struct AddNoteRequest {
    content: String,
}

async fn add_note(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(contact_id): Path<String>,
    Json(req): Json<AddNoteRequest>,
) -> Response {
    let content = req.content.trim().to_owned();
    if content.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "备注内容不能为空");
    }
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.contact_belongs_to(&contact_id, &uid).unwrap_or(false) {
            return Err("联系人不存在".into());
        }
        db.add_contact_note(&contact_id, &content, Utc::now().timestamp())
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(id)) => (StatusCode::CREATED, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e == "联系人不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "添加备注失败"),
    }
}

async fn import_csv(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    mut multipart: Multipart,
) -> Response {
    let mut bytes = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            match field.bytes().await {
                Ok(data) if data.len() <= 20 * 1024 * 1024 => bytes = Some(data.to_vec()),
                _ => return json_error(StatusCode::BAD_REQUEST, "CSV 文件无效或超过 20 MiB"),
            }
        }
    }
    let Some(bytes) = bytes else {
        return json_error(StatusCode::BAD_REQUEST, "缺少 CSV 文件");
    };
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let tmp = rustmail_core::storage::write_restricted_temp_file(
            &std::env::temp_dir(),
            "rustmail-ct",
            "csv",
            &bytes,
        )
        .map_err(|e| e.to_string())?;
        let r = import_contacts_csv_for_user(&db, &uid, &tmp).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&tmp);
        r
    })
    .await;
    match res {
        Ok(Ok(imported)) => (StatusCode::OK, Json(json!({ "imported": imported }))).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导入联系人失败"),
    }
}

async fn export_csv(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        let tmp = rustmail_core::storage::write_restricted_temp_file(
            &std::env::temp_dir(),
            "rustmail-ct-exp",
            "csv",
            &[],
        )
        .map_err(|e| e.to_string())?;
        let res = export_contacts_csv_for_user(&db, &uid, &tmp)
            .map_err(|e| e.to_string())
            .and_then(|_| std::fs::read(&tmp).map_err(|e| e.to_string()));
        let _ = std::fs::remove_file(&tmp);
        res
    })
    .await;
    match res {
        Ok(Ok(bytes)) => (
            StatusCode::OK,
            [
                (
                    CONTENT_TYPE,
                    HeaderValue::from_static("text/csv; charset=utf-8"),
                ),
                (
                    CONTENT_DISPOSITION,
                    HeaderValue::from_static("attachment; filename=\"contacts.csv\""),
                ),
            ],
            bytes,
        )
            .into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "导出联系人失败"),
    }
}

async fn get_rules(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        list_rules_for_user(&db, &uid).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(rules)) => (StatusCode::OK, Json(json!({ "rules": rules }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取规则失败"),
    }
}

fn validate_rule_actions(
    db: &rustmail_core::db::MailDb,
    uid: &str,
    rule: &MailRule,
) -> Result<(), String> {
    for action in &rule.actions {
        match action {
            rustmail_core::rules::RuleAction::MoveToFolder(folder_id) => {
                if !db.folder_belongs_to(folder_id, uid).unwrap_or(false) {
                    return Err("规则目标文件夹不存在".into());
                }
                if let Some(ref rule_acc) = rule.account_id
                    && db
                        .get_folder_account_id(folder_id)
                        .ok()
                        .flatten()
                        .as_deref()
                        != Some(rule_acc.as_str())
                {
                    return Err("规则目标文件夹必须与关联账号一致".into());
                }
            }
            rustmail_core::rules::RuleAction::AddTag(tag_id)
                if !db.tag_belongs_to(tag_id, uid).unwrap_or(false) =>
            {
                return Err("规则目标标签不存在".into());
            }
            _ => {}
        }
    }
    Ok(())
}

async fn create_rule(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut rule): Json<MailRule>,
) -> Response {
    let is_update = !rule.id.trim().is_empty();
    if !is_update {
        rule.id = format!("rule-{}", Uuid::new_v4().simple());
    }
    let id = rule.id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if is_update && !db.rule_belongs_to(&rule.id, &uid).unwrap_or(false) {
            return Err("规则不存在".into());
        }
        if let Some(ref acc_id) = rule.account_id
            && !db.account_belongs_to(acc_id, &uid).unwrap_or(false)
        {
            return Err("关联账号不存在".into());
        }
        validate_rule_actions(&db, &uid, &rule)?;
        save_rule_for_user(&db, &uid, &rule).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存规则失败"),
    }
}

async fn update_rule(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Json(mut rule): Json<MailRule>,
) -> Response {
    rule.id = id.clone();
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.rule_belongs_to(&rule.id, &uid).unwrap_or(false) {
            return Err("规则不存在".into());
        }
        if let Some(ref acc_id) = rule.account_id
            && !db.account_belongs_to(acc_id, &uid).unwrap_or(false)
        {
            return Err("账号不存在".into());
        }
        validate_rule_actions(&db, &uid, &rule)?;
        save_rule_for_user(&db, &uid, &rule).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "id": id }))).into_response(),
        Ok(Err(e)) if e.contains("不存在") => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新规则失败"),
    }
}

#[derive(Debug, Deserialize)]
struct ToggleRuleRequest {
    enabled: bool,
}

async fn toggle_rule(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Json(req): Json<ToggleRuleRequest>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.rule_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("规则不存在".into());
        }
        db.set_rule_enabled(&id, req.enabled)
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e == "规则不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新规则状态失败"),
    }
}

async fn delete_rule(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.rule_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("规则不存在".into());
        }
        db.delete_rule(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e == "规则不存在" => json_error(StatusCode::NOT_FOUND, e),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除规则失败"),
    }
}

#[derive(Debug, Deserialize)]
struct RunRulesRequest {
    folder_id: String,
}

async fn run_rules(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<RunRulesRequest>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.folder_belongs_to(&req.folder_id, &uid).unwrap_or(false) {
            return Err("文件夹不存在".into());
        }
        run_rules_on_folder_for_user(&db, &uid, &req.folder_id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(report)) => (
            StatusCode::OK,
            Json(json!({
                "evaluated_messages": report.evaluated_messages,
                "matched_rules": report.matched_rules,
                "executed_actions": report.executed_actions,
            })),
        )
            .into_response(),
        Ok(Err(e)) if e == "文件夹不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "执行规则失败"),
    }
}
