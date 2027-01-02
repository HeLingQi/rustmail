use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use rustmail_core::campaign::{CampaignConfig, render_recipient_preview};
use rustmail_core::db::MailDb;
use rustmail_core::model::{AiApprovalStatus, AiAuditLog, ComposeDraft, PendingAiApproval};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

use crate::AiError;

const MAX_AUDIT_PAYLOAD_CHARS: usize = 2048;

pub struct McpServer {
    db_path: PathBuf,
    owner_user_id: Option<String>,
}

impl McpServer {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            owner_user_id: None,
        }
    }

    /// Creates a tenant-scoped MCP server whose tools, approvals, and audit logs
    /// are strictly bound to `owner_user_id`.
    pub fn new_for_user(db_path: PathBuf, owner_user_id: String) -> Self {
        Self {
            db_path,
            owner_user_id: Some(owner_user_id),
        }
    }

    pub fn is_owner_active(&self) -> bool {
        let Some(ref uid) = self.owner_user_id else {
            return true;
        };
        MailDb::open_fast(&self.db_path)
            .ok()
            .and_then(|db| db.is_user_active(uid).ok())
            .unwrap_or(false)
    }

    pub fn handle_jsonrpc(&self, client_name: &str, raw_json: &str) -> Option<Value> {
        let req: Value = match serde_json::from_str(raw_json) {
            Ok(v) => v,
            Err(e) => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                }));
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
            "notifications/initialized" => None,
            "initialize" => id.map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": { "tools": {} },
                        "serverInfo": {
                            "name": "rustmail-mcp",
                            "version": "0.6.0"
                        }
                    }
                })
            }),
            "ping" => id.map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
            "tools/list" => id.map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": tool_definitions() }
                })
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let (content_text, is_error) = match MailDb::open(&self.db_path) {
                    Ok(mut db) => {
                        let res = self.execute_tool(&mut db, client_name, tool_name, &args);
                        let (content_text, is_error, summary) = match res {
                            Ok((val, sum)) => (
                                serde_json::to_string_pretty(&val).unwrap_or_default(),
                                false,
                                sum,
                            ),
                            Err(msg) => (msg.clone(), true, format!("错误：{msg}")),
                        };
                        record_audit_on(
                            &db,
                            self.owner_user_id.as_deref(),
                            client_name,
                            tool_name,
                            &args,
                            &summary,
                        );
                        (content_text, is_error)
                    }
                    Err(e) => (e.to_string(), true),
                };
                id.map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": content_text }],
                            "isError": is_error
                        }
                    })
                })
            }
            other => id.map(|id| {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("method not found: {other}") }
                })
            }),
        }
    }

    pub async fn serve_stdio_io<R, W>(
        &self,
        client_name: &str,
        mut reader: R,
        mut writer: W,
    ) -> Result<(), AiError>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(resp) = self.handle_jsonrpc(client_name, trimmed) {
                let mut out = serde_json::to_string(&resp)?;
                out.push('\n');
                writer.write_all(out.as_bytes()).await?;
                writer.flush().await?;
            }
        }
        Ok(())
    }

    fn execute_tool(
        &self,
        db: &mut MailDb,
        client_name: &str,
        tool_name: &str,
        args: &Value,
    ) -> Result<(Value, String), String> {
        match tool_name {
            "list_accounts" => {
                let accounts = match self.owner_user_id.as_deref() {
                    Some(uid) => db.list_accounts_for_user(uid),
                    None => db.list_accounts(),
                }
                .map_err(|e| e.to_string())?;
                // Explicitly exclude credentials/config JSON from MCP responses.
                let items: Vec<Value> = accounts
                    .into_iter()
                    .map(|a| {
                        json!({
                            "id": a.id,
                            "name": a.name,
                            "email": a.email,
                            "protocol": a.protocol,
                            "unread_count": a.unread_count,
                            "total_count": a.total_count,
                        })
                    })
                    .collect();
                let sum = format!("返回 {} 个邮箱账号（已脱敏）", items.len());
                Ok((json!({ "accounts": items }), sum))
            }
            "search_emails" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or("");
                let folder_id = args.get("folder_id").and_then(Value::as_str);
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(20)
                    .clamp(1, 50) as usize;
                let mut hits = match self.owner_user_id.as_deref() {
                    Some(uid) => {
                        if let Some(fid) = folder_id
                            && !db.folder_belongs_to(fid, uid).unwrap_or(false)
                        {
                            return Err("未找到目标文件夹".into());
                        }
                        db.search_messages_for_user(uid, query, folder_id)
                    }
                    None => db.search_messages(query, folder_id),
                }
                .map_err(|e| e.to_string())?;
                hits.truncate(limit);
                let sum = format!("检索「{query}」返回 {} 封邮件", hits.len());
                Ok((json!({ "messages": hits }), sum))
            }
            "read_email" => {
                let msg_id = required_str(args, "message_id")?;
                if let Some(uid) = self.owner_user_id.as_deref()
                    && !db.message_belongs_to(msg_id, uid).unwrap_or(false)
                {
                    return Err(format!("未找到邮件：{msg_id}"));
                }
                let detail = db
                    .get_message_detail(msg_id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("未找到邮件：{msg_id}"))?;
                let sum = format!("读取邮件 {}", detail.summary.subject);
                Ok((json!(detail), sum))
            }
            "list_contacts" => {
                let query = args.get("query").and_then(Value::as_str);
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(50)
                    .clamp(1, 100) as usize;
                let mut contacts = match self.owner_user_id.as_deref() {
                    Some(uid) => db.list_contacts_for_user(uid, None, query),
                    None => db.list_contacts(None, query),
                }
                .map_err(|e| e.to_string())?;
                contacts.truncate(limit);
                let sum = format!("返回 {} 位客户联系人", contacts.len());
                Ok((json!({ "contacts": contacts }), sum))
            }
            "create_draft" => {
                let account_id = required_str(args, "account_id")?;
                let draft = parse_draft_args(db, self.owner_user_id.as_deref(), account_id, args)?;
                let msg_id = db
                    .save_draft(account_id, &draft, Utc::now().timestamp())
                    .map_err(|e| e.to_string())?;
                let sum = format!("已保存本地草稿 {msg_id}");
                Ok((
                    json!({ "draft_message_id": msg_id, "status": "draft_saved" }),
                    sum,
                ))
            }
            "preview_campaign" => {
                if let Some(cid) = args.get("campaign_id").and_then(Value::as_str) {
                    if let Some(uid) = self.owner_user_id.as_deref()
                        && !db.campaign_belongs_to(cid, uid).unwrap_or(false)
                    {
                        return Err(format!("未找到群发任务：{cid}"));
                    }
                    let camp = db
                        .get_campaign(cid)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("未找到群发任务：{cid}"))?;
                    let first = db
                        .list_campaign_recipients(cid, 1, 0)
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .next()
                        .ok_or_else(|| "该群发任务暂无收件人".to_owned())?;
                    let rendered =
                        render_recipient_preview(cid, &camp.config, 0, &first.email, &first.vars);
                    let sum = format!("预览群发任务 {}", camp.name);
                    Ok((
                        json!({
                            "to_email": rendered.to_email,
                            "subject": rendered.subject,
                            "text_body": rendered.text_body,
                            "missing_vars": rendered.missing_vars,
                        }),
                        sum,
                    ))
                } else {
                    let subject_template = required_str(args, "subject_template")?;
                    let text_template = required_str(args, "text_template")?;
                    let email = required_str(args, "email")?;
                    let vars: BTreeMap<String, String> = args
                        .get("vars")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    let cfg = CampaignConfig {
                        subject_template: subject_template.to_owned(),
                        text_template: text_template.to_owned(),
                        ..CampaignConfig::default()
                    };
                    let rendered = render_recipient_preview("mcp-preview", &cfg, 0, email, &vars);
                    let sum = format!("生成内联群发预览 -> {email}");
                    Ok((
                        json!({
                            "to_email": rendered.to_email,
                            "subject": rendered.subject,
                            "text_body": rendered.text_body,
                            "missing_vars": rendered.missing_vars,
                        }),
                        sum,
                    ))
                }
            }
            "submit_send_approval" => {
                // Hard safety boundary: external AI can never dispatch SMTP directly.
                let account_id = required_str(args, "account_id")?;
                let draft = parse_draft_args(db, self.owner_user_id.as_deref(), account_id, args)?;
                if draft.to_addrs.is_empty() {
                    return Err("to_addrs 不能为空".into());
                }
                let reason = args
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let appr_id = format!("appr-{}", Uuid::new_v4().simple());
                let owner_uid = self
                    .owner_user_id
                    .clone()
                    .or_else(|| db.lookup_account_owner(account_id).ok().flatten())
                    .unwrap_or_default();
                db.create_ai_approval_for_user(
                    &owner_uid,
                    &PendingAiApproval {
                        id: appr_id.clone(),
                        client_name: client_name.to_owned(),
                        account_id: Some(account_id.to_owned()),
                        draft,
                        reason,
                        status: AiApprovalStatus::Pending,
                        created_at: Utc::now().timestamp(),
                        resolved_at: None,
                    },
                )
                .map_err(|e| e.to_string())?;
                let sum = format!("已写入待人工审批队列 {appr_id}");
                Ok((
                    json!({
                        "approval_id": appr_id,
                        "status": "pending_human_approval",
                        "message": "已提交至 RustMail 人工审批队列，需用户在客户端确认后才会通过 SMTP 发送。"
                    }),
                    sum,
                ))
            }
            other => Err(format!("未知工具：{other}")),
        }
    }
}

fn record_audit_on(
    db: &MailDb,
    owner_user_id: Option<&str>,
    client_name: &str,
    tool_name: &str,
    args: &Value,
    summary: &str,
) {
    let raw = serde_json::to_string(args).unwrap_or_else(|_| "{}".into());
    let payload_json = truncate_utf8(&raw, MAX_AUDIT_PAYLOAD_CHARS);
    let uid = owner_user_id
        .map(str::to_owned)
        .or_else(|| {
            args.get("account_id")
                .and_then(Value::as_str)
                .and_then(|aid| db.lookup_account_owner(aid).ok().flatten())
        })
        .unwrap_or_default();
    let _ = db.insert_ai_audit_log_for_user(
        &uid,
        &AiAuditLog {
            id: format!("audit-{}", Uuid::new_v4().simple()),
            client_name: client_name.to_owned(),
            tool_name: tool_name.to_owned(),
            payload_json,
            result_summary: summary.to_owned(),
            created_at: Utc::now().timestamp(),
        },
    );
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少必填参数：{key}"))
}

fn parse_draft_args(
    db: &MailDb,
    owner_user_id: Option<&str>,
    account_id: &str,
    args: &Value,
) -> Result<ComposeDraft, String> {
    let accounts = match owner_user_id {
        Some(uid) => db.list_accounts_for_user(uid),
        None => db.list_accounts(),
    }
    .map_err(|e| e.to_string())?;
    let (from_name, from_addr) = accounts
        .into_iter()
        .find(|a| a.id == account_id)
        .map(|a| (a.name, a.email))
        .ok_or_else(|| format!("未找到账号：{account_id}"))?;
    let to_addrs = parse_addr_array(args.get("to_addrs"));
    let cc_addrs = parse_addr_array(args.get("cc_addrs"));
    let subject = args
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let text_body = args
        .get("text_body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let html_body = args
        .get("html_body")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let in_reply_to = args
        .get("in_reply_to")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|s| !s.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')));
    Ok(ComposeDraft {
        from_name,
        from_addr,
        to_addrs,
        cc_addrs,
        bcc_addrs: Vec::new(),
        subject,
        text_body,
        html_body,
        in_reply_to,
        attachments: Vec::new(),
    })
}

fn parse_addr_array(val: Option<&Value>) -> Vec<(String, String)> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let s = item.as_str()?.trim();
            if s.is_empty() || s.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
                return None;
            }
            if let Some((n, rest)) = s.split_once('<')
                && let Some(addr) = rest.strip_suffix('>')
            {
                Some((
                    n.trim().trim_matches('"').to_owned(),
                    addr.trim().to_owned(),
                ))
            } else {
                Some((String::new(), s.to_owned()))
            }
        })
        .collect()
}

fn truncate_utf8(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_accounts",
            "description": "列出本地已绑定的邮箱账号摘要（不含密码或 OAuth 令牌）。",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "search_emails",
            "description": "使用 CJK 2-gram FTS5 检索本地邮件。",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "folder_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                }
            }
        },
        {
            "name": "read_email",
            "description": "读取指定邮件正文、附件列表与追踪事件。",
            "inputSchema": {
                "type": "object",
                "required": ["message_id"],
                "properties": { "message_id": { "type": "string" } }
            }
        },
        {
            "name": "list_contacts",
            "description": "查询轻量 CRM 客户联系人。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }
        },
        {
            "name": "create_draft",
            "description": "在指定邮箱的本地草稿箱保存草稿，不触发发信。",
            "inputSchema": {
                "type": "object",
                "required": ["account_id", "subject", "text_body"],
                "properties": {
                    "account_id": { "type": "string" },
                    "to_addrs": { "type": "array", "items": { "type": "string" } },
                    "cc_addrs": { "type": "array", "items": { "type": "string" } },
                    "subject": { "type": "string" },
                    "text_body": { "type": "string" },
                    "html_body": { "type": "string" },
                    "in_reply_to": { "type": "string" }
                }
            }
        },
        {
            "name": "preview_campaign",
            "description": "预览已有群发任务或内联变量/随机文案渲染效果。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "campaign_id": { "type": "string" },
                    "subject_template": { "type": "string" },
                    "text_template": { "type": "string" },
                    "email": { "type": "string" },
                    "vars": { "type": "object" }
                }
            }
        },
        {
            "name": "submit_send_approval",
            "description": "提交发信申请至人工审批队列（硬门禁：未经客户端用户确认禁止直接通过 SMTP 发送）。",
            "inputSchema": {
                "type": "object",
                "required": ["account_id", "to_addrs", "subject", "text_body"],
                "properties": {
                    "account_id": { "type": "string" },
                    "to_addrs": { "type": "array", "items": { "type": "string" } },
                    "cc_addrs": { "type": "array", "items": { "type": "string" } },
                    "subject": { "type": "string" },
                    "text_body": { "type": "string" },
                    "html_body": { "type": "string" },
                    "in_reply_to": { "type": "string" },
                    "reason": { "type": "string" }
                }
            }
        }
    ])
}
