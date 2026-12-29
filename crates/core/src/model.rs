use rustmail_tracking::TrackEvent;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderRole {
    Inbox,
    Outbox,
    Sent,
    Drafts,
    Trash,
    Spam,
    Custom,
}

impl FolderRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Outbox => "outbox",
            Self::Sent => "sent",
            Self::Drafts => "drafts",
            Self::Trash => "trash",
            Self::Spam => "spam",
            Self::Custom => "custom",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "inbox" => Self::Inbox,
            "outbox" => Self::Outbox,
            "sent" => Self::Sent,
            "drafts" => Self::Drafts,
            "trash" => Self::Trash,
            "spam" => Self::Spam,
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSearchKind {
    TodayUnread,
    UnrepliedThreeDays,
    Custom(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub email: String,
    pub protocol: String,
    pub unread_count: i64,
    pub total_count: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub role: FolderRole,
    pub remote_name: Option<String>,
    pub sort_order: i64,
    pub unread_count: i64,
    pub total_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackStatusBadge {
    None,
    Sent,
    Opened,
    Clicked,
    Replied,
    Bounced,
}

impl TrackStatusBadge {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Sent => "已发",
            Self::Opened => "已读",
            Self::Clicked => "已点击",
            Self::Replied => "已回复",
            Self::Bounced => "退信",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSummary {
    pub id: String,
    pub account_id: String,
    pub folder_id: String,
    pub message_id: String,
    pub thread_id: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_addrs: Vec<String>,
    pub subject: String,
    pub snippet: String,
    pub sent_at: i64,
    pub size_bytes: i64,
    pub is_read: bool,
    pub is_flagged: bool,
    pub has_attachments: bool,
    pub tags: Vec<Tag>,
    pub track_status: TrackStatusBadge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub id: String,
    pub message_id: String,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub blob_hash: String,
    pub content_id: Option<String>,
    pub is_inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDetail {
    pub summary: MessageSummary,
    pub cc_addrs: Vec<String>,
    pub text_body: String,
    pub html_body: Option<String>,
    pub raw_blob_hash: Option<String>,
    pub attachments: Vec<AttachmentMeta>,
    pub track_events: Vec<TrackEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactGroup {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub id: String,
    pub name: String,
    pub email: String,
    pub company: Option<String>,
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactNote {
    pub id: String,
    pub contact_id: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub id: String,
    pub name: String,
    pub kind: SavedSearchKind,
    pub query: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentListItem {
    pub meta: AttachmentMeta,
    pub subject: String,
    pub from_name: String,
    pub sent_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftAttachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountProtocol {
    Imap,
    Pop3,
}

impl AccountProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imap => "imap",
            Self::Pop3 => "pop3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TlsSecurity {
    ImplicitTls,
    StartTls,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountAuthMode {
    Password,
    #[serde(rename = "oauth2", alias = "o_auth2")]
    OAuth2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountConfig {
    pub protocol: AccountProtocol,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: TlsSecurity,
    pub pop3_host: String,
    pub pop3_port: u16,
    pub pop3_tls: TlsSecurity,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: TlsSecurity,
    pub username: String,
    pub auth_mode: AccountAuthMode,
    pub keep_on_server: bool,
    pub oauth_provider: Option<String>,
    #[serde(default)]
    pub oauth_client_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSecret {
    pub password: Option<String>,
    pub oauth_access_token: Option<String>,
    pub oauth_refresh_token: Option<String>,
    pub oauth_expires_at: Option<i64>,
    #[serde(default)]
    pub oauth_client_secret: Option<String>,
}

impl Drop for AccountSecret {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Some(s) = &mut self.password {
            s.zeroize();
        }
        if let Some(s) = &mut self.oauth_access_token {
            s.zeroize();
        }
        if let Some(s) = &mut self.oauth_refresh_token {
            s.zeroize();
        }
        if let Some(s) = &mut self.oauth_client_secret {
            s.zeroize();
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedOAuthClient {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
}

impl Drop for SharedOAuthClient {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.client_secret.zeroize();
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxOAuthSettings {
    #[serde(default)]
    pub outlook: SharedOAuthClient,
    #[serde(default)]
    pub gmail: SharedOAuthClient,
}

impl MailboxOAuthSettings {
    pub fn configured_for(&self, provider: &str) -> Option<&SharedOAuthClient> {
        let client = match provider.trim().to_ascii_lowercase().as_str() {
            "outlook" => &self.outlook,
            "gmail" => &self.gmail,
            _ => return None,
        };
        (!client.client_id.trim().is_empty()).then_some(client)
    }

    pub fn with_env_fallback(mut self) -> Self {
        if self.outlook.client_id.trim().is_empty()
            && let Some(cid) =
                first_non_empty_env(&["MICROSOFT_OAUTH_CLIENT_ID", "OUTLOOK_OAUTH_CLIENT_ID"])
        {
            self.outlook.client_id = cid;
            if let Some(sec) = first_non_empty_env(&[
                "MICROSOFT_OAUTH_CLIENT_SECRET",
                "OUTLOOK_OAUTH_CLIENT_SECRET",
            ]) {
                self.outlook.client_secret = sec;
            }
        }
        if self.gmail.client_id.trim().is_empty()
            && let Some(cid) = first_non_empty_env(&["GOOGLE_OAUTH_CLIENT_ID"])
        {
            self.gmail.client_id = cid;
            if let Some(sec) = first_non_empty_env(&["GOOGLE_OAUTH_CLIENT_SECRET"]) {
                self.gmail.client_secret = sec;
            }
        }
        self
    }
}

fn first_non_empty_env(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        std::env::var(name)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub id: String,
    pub account_id: Option<String>,
    pub name: String,
    pub html_body: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeDraft {
    pub from_name: String,
    pub from_addr: String,
    pub to_addrs: Vec<(String, String)>,
    pub cc_addrs: Vec<(String, String)>,
    #[serde(default)]
    pub bcc_addrs: Vec<(String, String)>,
    pub subject: String,
    pub text_body: String,
    pub html_body: Option<String>,
    pub in_reply_to: Option<String>,
    pub attachments: Vec<DraftAttachment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledSendStatus {
    Pending,
    Sending,
    Sent,
    Cancelled,
    Failed,
}

impl ScheduledSendStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "sending" => Self::Sending,
            "sent" => Self::Sent,
            "cancelled" => Self::Cancelled,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Pending => "待定时发送",
            Self::Sending => "发送中",
            Self::Sent => "已发送",
            Self::Cancelled => "已取消",
            Self::Failed => "发送失败",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledSend {
    pub id: String,
    pub account_id: String,
    pub outbox_msg_id: String,
    pub draft: ComposeDraft,
    pub enable_tracking: bool,
    pub send_at: i64,
    pub status: ScheduledSendStatus,
    pub last_error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Sent,
    Failed,
}

impl AiApprovalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Sent => "sent",
            Self::Failed => "failed",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "approved" => Self::Approved,
            "rejected" => Self::Rejected,
            "sent" => Self::Sent,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Pending => "待审批",
            Self::Approved => "已批准",
            Self::Rejected => "已拒绝",
            Self::Sent => "已发送",
            Self::Failed => "发送失败",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAiApproval {
    pub id: String,
    pub client_name: String,
    pub account_id: Option<String>,
    pub draft: ComposeDraft,
    pub reason: Option<String>,
    pub status: AiApprovalStatus,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiAuditLog {
    pub id: String,
    pub client_name: String,
    pub tool_name: String,
    pub payload_json: String,
    pub result_summary: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSettings {
    pub mcp_http_enabled: bool,
    pub mcp_bind_addr: String,
    pub mcp_bearer_token: String,
    pub llm_base_url: String,
    pub llm_model: String,
    pub llm_api_key: String,
}

impl Drop for AiSettings {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.mcp_bearer_token.zeroize();
        self.llm_api_key.zeroize();
    }
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            mcp_http_enabled: false,
            mcp_bind_addr: "127.0.0.1:8787".into(),
            mcp_bearer_token: String::new(),
            llm_base_url: String::new(),
            llm_model: "gpt-4o-mini".into(),
            llm_api_key: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailTemplate {
    pub id: String,
    pub name: String,
    pub subject: String,
    pub html_body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Admin,
    Member,
}

impl UserRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw {
            "admin" => Self::Admin,
            _ => Self::Member,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRecord {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub password_hash: String,
    pub oauth_subject: Option<String>,
    pub auth_provider: String,
    pub role: UserRole,
    pub disabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicUser {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub oauth_subject: Option<String>,
    pub role: UserRole,
    pub disabled: bool,
    pub created_at: i64,
}

impl From<UserRecord> for PublicUser {
    fn from(u: UserRecord) -> Self {
        Self {
            id: u.id,
            username: u.username,
            display_name: u.display_name,
            email: u.email,
            oauth_subject: u.oauth_subject,
            role: u.role,
            disabled: u.disabled,
            created_at: u.created_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSession {
    pub token_hash: String,
    pub user_id: String,
    pub csrf_token: String,
    pub oauth_token_enc: Option<String>,
    pub user_agent: Option<String>,
    pub ip_addr: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
}
