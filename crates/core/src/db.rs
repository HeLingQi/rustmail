use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static INITIALIZED_DB_PATHS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn escape_like_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn canonical_db_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

use rusqlite::{Connection, OptionalExtension, params};
use rustmail_tracking::{TrackEvent, TrackEventKind, TrackerConfig};
use uuid::Uuid;

use crate::campaign::{
    Campaign, CampaignConfig, CampaignMode, CampaignRecipient, CampaignStats, CampaignStatus,
    NewCampaignRecipient, RecipientStatus,
};
use crate::error::CoreError;
use crate::ipc::{MessageFilter, MessageSort};
use crate::model::{
    Account, AccountConfig, AiApprovalStatus, AiAuditLog, AiSettings, AttachmentListItem,
    AttachmentMeta, ComposeDraft, Contact, ContactGroup, ContactNote, Folder, FolderRole,
    MailTemplate, MessageDetail, MessageSummary, PendingAiApproval, PublicUser, SavedSearch,
    SavedSearchKind, ScheduledSend, ScheduledSendStatus, Signature, Tag, TrackStatusBadge,
    UserRecord, UserRole, WebSession,
};
use crate::tokenizer::{build_fts_query, tokenize_for_fts};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    email TEXT NOT NULL,
    protocol TEXT NOT NULL,
    config_json TEXT NOT NULL DEFAULT '{}',
    credential_ref TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    UNIQUE(owner_user_id, email)
);

CREATE TABLE IF NOT EXISTS folders (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    role TEXT NOT NULL,
    remote_name TEXT,
    uid_validity INTEGER,
    highest_modseq INTEGER,
    sort_order INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    in_reply_to TEXT,
    from_name TEXT NOT NULL DEFAULT '',
    from_addr TEXT NOT NULL DEFAULT '',
    to_addrs_json TEXT NOT NULL DEFAULT '[]',
    cc_addrs_json TEXT NOT NULL DEFAULT '[]',
    subject TEXT NOT NULL DEFAULT '',
    snippet TEXT NOT NULL DEFAULT '',
    text_body TEXT NOT NULL DEFAULT '',
    html_body TEXT,
    raw_blob_hash TEXT,
    sent_at INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    is_read INTEGER NOT NULL DEFAULT 0,
    is_flagged INTEGER NOT NULL DEFAULT 0,
    has_attachments INTEGER NOT NULL DEFAULT 0,
    track_id TEXT
);

CREATE INDEX IF NOT EXISTS idx_messages_folder_sent ON messages(folder_id, sent_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_folder_read_sent ON messages(folder_id, is_read, sent_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_folder_flag_sent ON messages(folder_id, is_flagged, sent_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_folder_thread_sent ON messages(folder_id, thread_id, sent_at DESC);
CREATE INDEX IF NOT EXISTS idx_messages_message_id ON messages(message_id);
CREATE INDEX IF NOT EXISTS idx_messages_thread ON messages(thread_id);
CREATE INDEX IF NOT EXISTS idx_messages_from_addr ON messages(from_addr);
CREATE INDEX IF NOT EXISTS idx_messages_track_id ON messages(track_id);

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    msg_id UNINDEXED,
    folder_id UNINDEXED,
    tokens
);

CREATE TABLE IF NOT EXISTS attachments (
    id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    filename TEXT NOT NULL,
    content_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    blob_hash TEXT NOT NULL,
    content_id TEXT,
    is_inline INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS tags (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    color TEXT NOT NULL,
    UNIQUE(owner_user_id, name)
);

CREATE TABLE IF NOT EXISTS message_tags (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (message_id, tag_id)
);

CREATE TABLE IF NOT EXISTS rules (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    account_id TEXT,
    condition_json TEXT NOT NULL,
    action_json TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    priority INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS saved_searches (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    query TEXT NOT NULL DEFAULT '',
    sort_order INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS contact_groups (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    UNIQUE(owner_user_id, name)
);

CREATE TABLE IF NOT EXISTS contacts (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    email TEXT NOT NULL,
    company TEXT,
    group_id TEXT REFERENCES contact_groups(id) ON DELETE SET NULL,
    UNIQUE(owner_user_id, email)
);

CREATE TABLE IF NOT EXISTS contact_notes (
    id TEXT PRIMARY KEY,
    contact_id TEXT NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    content TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS signatures (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    account_id TEXT REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    html_body TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS templates (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL,
    subject TEXT NOT NULL DEFAULT '',
    html_body TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS campaigns (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    mode TEXT NOT NULL,
    status TEXT NOT NULL,
    mapping_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS campaign_recipients (
    id TEXT PRIMARY KEY,
    campaign_id TEXT NOT NULL REFERENCES campaigns(id) ON DELETE CASCADE,
    email TEXT NOT NULL,
    vars_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    sent_at INTEGER
);

CREATE TABLE IF NOT EXISTS track_records (
    track_id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    recipient_email TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS track_events (
    id TEXT PRIMARY KEY,
    track_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    occurred_at INTEGER NOT NULL,
    ip TEXT,
    location TEXT,
    user_agent TEXT,
    detail TEXT,
    is_privacy_proxy INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_track_events_track_time ON track_events(track_id, occurred_at DESC);

CREATE TABLE IF NOT EXISTS ai_audit_logs (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    client_name TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    result_summary TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pending_ai_approvals (
    id TEXT PRIMARY KEY,
    owner_user_id TEXT NOT NULL DEFAULT '',
    client_name TEXT NOT NULL,
    draft_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at INTEGER NOT NULL,
    resolved_at INTEGER
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS scheduled_sends (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    outbox_msg_id TEXT NOT NULL,
    draft_json TEXT NOT NULL,
    enable_tracking INTEGER NOT NULL DEFAULT 1,
    send_at INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    last_error TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_scheduled_sends_due ON scheduled_sends(status, send_at);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    email TEXT,
    password_hash TEXT NOT NULL,
    oauth_subject TEXT,
    auth_provider TEXT NOT NULL DEFAULT 'oauth',
    role TEXT NOT NULL DEFAULT 'member',
    disabled INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS web_sessions (
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf_token TEXT NOT NULL,
    oauth_token_enc TEXT,
    user_agent TEXT,
    ip_addr TEXT,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_web_sessions_user ON web_sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_web_sessions_expires ON web_sessions(expires_at);
"#;

pub type MessageRemoteRef = (String, Option<String>, Option<String>);
pub type RawRuleRow = (String, String, Option<String>, String, String, bool, i64);

pub struct NewMessage<'a> {
    pub id: &'a str,
    pub account_id: &'a str,
    pub folder_id: &'a str,
    pub message_id: &'a str,
    pub thread_id: &'a str,
    pub in_reply_to: Option<&'a str>,
    pub from_name: &'a str,
    pub from_addr: &'a str,
    pub to_addrs: &'a [String],
    pub cc_addrs: &'a [String],
    pub subject: &'a str,
    pub snippet: &'a str,
    pub text_body: &'a str,
    pub html_body: Option<&'a str>,
    pub raw_blob_hash: Option<&'a str>,
    pub sent_at: i64,
    pub size_bytes: i64,
    pub is_read: bool,
    pub is_flagged: bool,
    pub track_id: Option<&'a str>,
    pub attachments: &'a [AttachmentMeta],
}

pub enum QueueState {
    Ready,
    WaitingRetryAt(i64),
    Empty,
}

pub struct MailDb {
    conn: Connection,
}

impl MailDb {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let p = path.as_ref();
        let conn = Connection::open(p)?;
        let db = Self { conn };
        db.init(true)?;
        db.apply_fast_pragmas()?;
        if let Ok(mut set) = INITIALIZED_DB_PATHS
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
        {
            set.insert(canonical_db_key(p));
        }
        Ok(db)
    }

    pub fn invalidate_fast_path(path: impl AsRef<Path>) {
        if let Some(m) = INITIALIZED_DB_PATHS.get()
            && let Ok(mut set) = m.lock()
        {
            set.remove(&canonical_db_key(path.as_ref()));
        }
    }

    pub fn clear_all_sessions(&self) -> Result<(), CoreError> {
        self.conn.execute("DELETE FROM web_sessions", [])?;
        Ok(())
    }

    pub fn open_fast(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let p = path.as_ref();
        let key = canonical_db_key(p);
        let already_init = INITIALIZED_DB_PATHS
            .get()
            .and_then(|m| m.lock().ok())
            .is_some_and(|set| set.contains(&key));
        if !already_init {
            return Self::open(p);
        }
        let conn = Connection::open(p)?;
        let db = Self { conn };
        db.apply_fast_pragmas()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, CoreError> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init(false)?;
        db.apply_fast_pragmas()?;
        Ok(db)
    }

    fn apply_fast_pragmas(&self) -> Result<(), CoreError> {
        self.conn.pragma_update(None, "foreign_keys", "ON")?;
        self.conn.pragma_update(None, "busy_timeout", 5000)?;
        self.conn.pragma_update(None, "synchronous", "NORMAL")?;
        self.conn.pragma_update(None, "temp_store", "MEMORY")?;
        self.conn.pragma_update(None, "cache_size", -16000)?;
        Ok(())
    }

    fn init(&self, enable_wal: bool) -> Result<(), CoreError> {
        if enable_wal {
            self.conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        self.conn.pragma_update(None, "foreign_keys", "ON")?;
        self.conn.pragma_update(None, "busy_timeout", 5000)?;
        self.conn.execute_batch(SCHEMA_SQL)?;
        self.migrate_remote_uid()?;
        self.migrate_campaign_recipients()?;
        self.migrate_oauth_and_multi_user()?;
        Ok(())
    }

    fn table_columns(&self, table: &str) -> Result<HashSet<String>, CoreError> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
        names
            .collect::<Result<HashSet<_>, _>>()
            .map_err(CoreError::from)
    }

    fn table_needs_composite_unique(
        &self,
        table: &str,
        single_col: &str,
    ) -> Result<bool, CoreError> {
        let sql: Option<String> = self
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
                params![table],
                |r| r.get(0),
            )
            .optional()?;
        let Some(ddl) = sql else {
            return Ok(false);
        };
        let norm = ddl.to_ascii_lowercase();
        let needle = format!("{single_col} text not null unique");
        Ok(norm.contains(&needle) && !norm.contains("unique(owner_user_id"))
    }

    fn migrate_oauth_and_multi_user(&self) -> Result<(), CoreError> {
        let user_cols = self.table_columns("users")?;
        if !user_cols.contains("email") {
            self.conn
                .execute("ALTER TABLE users ADD COLUMN email TEXT", [])?;
        }
        if !user_cols.contains("oauth_subject") {
            self.conn
                .execute("ALTER TABLE users ADD COLUMN oauth_subject TEXT", [])?;
        }
        if !user_cols.contains("auth_provider") {
            self.conn.execute(
                "ALTER TABLE users ADD COLUMN auth_provider TEXT NOT NULL DEFAULT 'local'",
                [],
            )?;
        }
        self.conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_users_oauth_subject
             ON users(oauth_subject) WHERE oauth_subject IS NOT NULL",
            [],
        )?;
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_users_email_lower ON users(LOWER(email))",
            [],
        )?;

        let sess_cols = self.table_columns("web_sessions")?;
        if !sess_cols.contains("oauth_token_enc") {
            self.conn.execute(
                "ALTER TABLE web_sessions ADD COLUMN oauth_token_enc TEXT",
                [],
            )?;
        }

        // Rebuild legacy tables that had global UNIQUE constraints into per-owner composite UNIQUE.
        let need_accounts = self.table_needs_composite_unique("accounts", "email")?;
        let need_tags = self.table_needs_composite_unique("tags", "name")?;
        let need_groups = self.table_needs_composite_unique("contact_groups", "name")?;
        let need_contacts = self.table_needs_composite_unique("contacts", "email")?;
        if need_accounts || need_tags || need_groups || need_contacts {
            self.conn.pragma_update(None, "foreign_keys", "OFF")?;
            let rebuild_res = self.conn.execute_batch(&format!(
                "BEGIN IMMEDIATE;
                 {}
                 {}
                 {}
                 {}
                 COMMIT;",
                if need_accounts {
                    let cols = self.table_columns("accounts")?;
                    let owner_expr = if cols.contains("owner_user_id") {
                        "owner_user_id"
                    } else {
                        "''"
                    };
                    format!(
                        "CREATE TABLE accounts_new (
                            id TEXT PRIMARY KEY,
                            owner_user_id TEXT NOT NULL DEFAULT '',
                            name TEXT NOT NULL,
                            email TEXT NOT NULL,
                            protocol TEXT NOT NULL,
                            config_json TEXT NOT NULL DEFAULT '{{}}',
                            credential_ref TEXT,
                            enabled INTEGER NOT NULL DEFAULT 1,
                            created_at INTEGER NOT NULL,
                            UNIQUE(owner_user_id, email)
                         );
                         INSERT INTO accounts_new (id, owner_user_id, name, email, protocol, config_json, credential_ref, enabled, created_at)
                         SELECT id, {owner_expr}, name, email, protocol, config_json, credential_ref, enabled, created_at FROM accounts;
                         DROP TABLE accounts;
                         ALTER TABLE accounts_new RENAME TO accounts;"
                    )
                } else {
                    String::new()
                },
                if need_tags {
                    let cols = self.table_columns("tags")?;
                    let owner_expr = if cols.contains("owner_user_id") {
                        "owner_user_id"
                    } else {
                        "''"
                    };
                    format!(
                        "CREATE TABLE tags_new (
                            id TEXT PRIMARY KEY,
                            owner_user_id TEXT NOT NULL DEFAULT '',
                            name TEXT NOT NULL,
                            color TEXT NOT NULL,
                            UNIQUE(owner_user_id, name)
                         );
                         INSERT INTO tags_new (id, owner_user_id, name, color)
                         SELECT id, {owner_expr}, name, color FROM tags;
                         DROP TABLE tags;
                         ALTER TABLE tags_new RENAME TO tags;"
                    )
                } else {
                    String::new()
                },
                if need_groups {
                    let cols = self.table_columns("contact_groups")?;
                    let owner_expr = if cols.contains("owner_user_id") {
                        "owner_user_id"
                    } else {
                        "''"
                    };
                    format!(
                        "CREATE TABLE contact_groups_new (
                            id TEXT PRIMARY KEY,
                            owner_user_id TEXT NOT NULL DEFAULT '',
                            name TEXT NOT NULL,
                            UNIQUE(owner_user_id, name)
                         );
                         INSERT INTO contact_groups_new (id, owner_user_id, name)
                         SELECT id, {owner_expr}, name FROM contact_groups;
                         DROP TABLE contact_groups;
                         ALTER TABLE contact_groups_new RENAME TO contact_groups;"
                    )
                } else {
                    String::new()
                },
                if need_contacts {
                    let cols = self.table_columns("contacts")?;
                    let owner_expr = if cols.contains("owner_user_id") {
                        "owner_user_id"
                    } else {
                        "''"
                    };
                    format!(
                        "CREATE TABLE contacts_new (
                            id TEXT PRIMARY KEY,
                            owner_user_id TEXT NOT NULL DEFAULT '',
                            name TEXT NOT NULL,
                            email TEXT NOT NULL,
                            company TEXT,
                            group_id TEXT REFERENCES contact_groups(id) ON DELETE SET NULL,
                            UNIQUE(owner_user_id, email)
                         );
                         INSERT INTO contacts_new (id, owner_user_id, name, email, company, group_id)
                         SELECT id, {owner_expr}, name, email, company, group_id FROM contacts;
                         DROP TABLE contacts;
                         ALTER TABLE contacts_new RENAME TO contacts;"
                    )
                } else {
                    String::new()
                },
            ));
            let _ = self.conn.pragma_update(None, "foreign_keys", "ON");
            if let Err(e) = rebuild_res {
                let _ = self.conn.execute_batch("ROLLBACK;");
                return Err(e.into());
            }
        }

        for table in [
            "accounts",
            "tags",
            "contact_groups",
            "contacts",
            "rules",
            "saved_searches",
            "signatures",
            "templates",
            "pending_ai_approvals",
            "ai_audit_logs",
        ] {
            let cols = self.table_columns(table)?;
            if !cols.contains("owner_user_id") {
                self.conn.execute(
                    &format!(
                        "ALTER TABLE {table} ADD COLUMN owner_user_id TEXT NOT NULL DEFAULT ''"
                    ),
                    [],
                )?;
            }
            self.conn.execute(
                &format!("CREATE INDEX IF NOT EXISTS idx_{table}_owner ON {table}(owner_user_id)"),
                [],
            )?;
        }
        Ok(())
    }

    fn migrate_remote_uid(&self) -> Result<(), CoreError> {
        let has_col = {
            let mut stmt = self.conn.prepare("PRAGMA table_info(messages)")?;
            let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for name in names {
                if name? == "remote_uid" {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_col {
            self.conn
                .execute("ALTER TABLE messages ADD COLUMN remote_uid TEXT", [])?;
        }
        self.conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_messages_folder_remote_uid
             ON messages(folder_id, remote_uid) WHERE remote_uid IS NOT NULL",
            [],
        )?;
        Ok(())
    }

    fn migrate_campaign_recipients(&self) -> Result<(), CoreError> {
        let existing_cols: HashSet<String> = {
            let mut stmt = self
                .conn
                .prepare("PRAGMA table_info(campaign_recipients)")?;
            let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
            names.collect::<Result<HashSet<_>, _>>()?
        };
        if !existing_cols.contains("next_retry_at") {
            self.conn.execute(
                "ALTER TABLE campaign_recipients ADD COLUMN next_retry_at INTEGER",
                [],
            )?;
        }
        if !existing_cols.contains("assigned_account_id") {
            self.conn.execute(
                "ALTER TABLE campaign_recipients ADD COLUMN assigned_account_id TEXT",
                [],
            )?;
        }
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_campaign_rcpt_status
             ON campaign_recipients(campaign_id, status, next_retry_at)",
            [],
        )?;
        Ok(())
    }

    pub fn create_campaign(
        &mut self,
        campaign: &Campaign,
        recipients: &[NewCampaignRecipient],
    ) -> Result<(), CoreError> {
        let mapping_json = serde_json::to_string(&campaign.config)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO campaigns (id, account_id, name, mode, status, mapping_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                campaign.id,
                campaign.account_id,
                campaign.name,
                campaign.mode.as_str(),
                campaign.status.as_str(),
                mapping_json,
                campaign.created_at,
            ],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO campaign_recipients (id, campaign_id, email, vars_json, status, attempts)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            )?;
            for r in recipients {
                let vars_json = serde_json::to_string(&r.vars)
                    .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
                stmt.execute(params![
                    r.id,
                    r.campaign_id,
                    r.email,
                    vars_json,
                    r.status.as_str(),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_campaigns(&self) -> Result<Vec<Campaign>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, account_id, name, mode, status, mapping_json, created_at
             FROM campaigns ORDER BY created_at DESC, rowid DESC",
        )?;
        let raw_rows: Vec<(String, String, String, String, String, String, i64)> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(raw_rows.len());
        for (id, account_id, name, mode, status, mapping_json, created_at) in raw_rows {
            let config: CampaignConfig = serde_json::from_str(&mapping_json).unwrap_or_default();
            let stats = self.campaign_stats(&id)?;
            out.push(Campaign {
                id,
                account_id,
                name,
                mode: CampaignMode::from_str_lossy(&mode),
                status: CampaignStatus::from_str_lossy(&status),
                config,
                created_at,
                stats,
            });
        }
        Ok(out)
    }

    pub fn get_campaign(&self, id: &str) -> Result<Option<Campaign>, CoreError> {
        let row: Option<(String, String, String, String, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT id, account_id, name, mode, status, mapping_json, created_at
                 FROM campaigns WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, account_id, name, mode, status, mapping_json, created_at)) = row else {
            return Ok(None);
        };
        let config: CampaignConfig = serde_json::from_str(&mapping_json).unwrap_or_default();
        let stats = self.campaign_stats(&id)?;
        Ok(Some(Campaign {
            id,
            account_id,
            name,
            mode: CampaignMode::from_str_lossy(&mode),
            status: CampaignStatus::from_str_lossy(&status),
            config,
            created_at,
            stats,
        }))
    }

    pub fn campaign_stats(&self, campaign_id: &str) -> Result<CampaignStats, CoreError> {
        let mut stats = CampaignStats::default();
        let mut stmt = self.conn.prepare(
            "SELECT status, COUNT(*) FROM campaign_recipients
             WHERE campaign_id = ?1 GROUP BY status",
        )?;
        let rows = stmt.query_map(params![campaign_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (status, count) = row?;
            let n = count.max(0) as usize;
            stats.total += n;
            match RecipientStatus::from_str_lossy(&status) {
                RecipientStatus::Pending => stats.pending += n,
                RecipientStatus::Sending => stats.sending += n,
                RecipientStatus::Sent => stats.sent += n,
                RecipientStatus::RetryScheduled => stats.retry_scheduled += n,
                RecipientStatus::Failed => stats.failed += n,
                RecipientStatus::Skipped => stats.skipped += n,
            }
        }
        Ok(stats)
    }

    pub fn update_campaign_status(
        &self,
        id: &str,
        status: CampaignStatus,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE campaigns SET status = ?2 WHERE id = ?1",
            params![id, status.as_str()],
        )?;
        Ok(())
    }

    pub fn delete_campaign(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM campaigns WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_campaign_recipients(
        &self,
        campaign_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<CampaignRecipient>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, campaign_id, email, vars_json, status, attempts,
                    last_error, sent_at, next_retry_at, assigned_account_id
             FROM campaign_recipients
             WHERE campaign_id = ?1
             ORDER BY rowid ASC
             LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![campaign_id, limit as i64, offset as i64], |r| {
            Ok(map_campaign_recipient(r))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?.into_iter().collect()
    }

    pub fn peek_next_recipient_state(
        &self,
        campaign_id: &str,
        now_secs: i64,
    ) -> Result<QueueState, CoreError> {
        let due_exists: bool = self.conn.query_row(
            "SELECT EXISTS(
                    SELECT 1 FROM campaign_recipients
                    WHERE campaign_id = ?1
                      AND (status = 'pending'
                           OR (status = 'retry_scheduled' AND COALESCE(next_retry_at, 0) <= ?2))
                )",
            params![campaign_id, now_secs],
            |r| r.get(0),
        )?;
        if due_exists {
            return Ok(QueueState::Ready);
        }
        let next_retry: Option<i64> = self.conn.query_row(
            "SELECT MIN(next_retry_at) FROM campaign_recipients
             WHERE campaign_id = ?1 AND status = 'retry_scheduled'",
            params![campaign_id],
            |r| r.get(0),
        )?;
        Ok(match next_retry {
            Some(ts) => QueueState::WaitingRetryAt(ts),
            None => QueueState::Empty,
        })
    }

    pub fn claim_next_due_recipient(
        &self,
        campaign_id: &str,
        now_secs: i64,
    ) -> Result<Option<CampaignRecipient>, CoreError> {
        let candidate_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM campaign_recipients
                 WHERE campaign_id = ?1
                   AND (status = 'pending'
                        OR (status = 'retry_scheduled' AND COALESCE(next_retry_at, 0) <= ?2))
                 ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, rowid ASC
                 LIMIT 1",
                params![campaign_id, now_secs],
                |r| r.get(0),
            )
            .optional()?;
        let Some(rid) = candidate_id else {
            return Ok(None);
        };
        let changed = self.conn.execute(
            "UPDATE campaign_recipients
             SET status = 'sending', attempts = attempts + 1
             WHERE id = ?1 AND status IN ('pending', 'retry_scheduled')",
            params![rid],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id, campaign_id, email, vars_json, status, attempts,
                        last_error, sent_at, next_retry_at, assigned_account_id
                 FROM campaign_recipients WHERE id = ?1",
                params![rid],
                |r| Ok(map_campaign_recipient(r)),
            )?
            .map(Some)
    }

    pub fn recover_interrupted_recipients(&self, campaign_id: &str) -> Result<usize, CoreError> {
        Ok(self.conn.execute(
            "UPDATE campaign_recipients SET status = 'pending'
             WHERE campaign_id = ?1 AND status = 'sending'",
            params![campaign_id],
        )?)
    }

    pub fn mark_recipient_sent(
        &self,
        recipient_id: &str,
        account_id: &str,
        sent_at: i64,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE campaign_recipients
             SET status = 'sent', assigned_account_id = ?2, sent_at = ?3,
                 last_error = NULL, next_retry_at = NULL
             WHERE id = ?1",
            params![recipient_id, account_id, sent_at],
        )?;
        Ok(())
    }

    pub fn mark_recipient_retry(
        &self,
        recipient_id: &str,
        account_id: &str,
        err: &str,
        next_retry_at: i64,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE campaign_recipients
             SET status = 'retry_scheduled', assigned_account_id = ?2,
                 last_error = ?3, next_retry_at = ?4
             WHERE id = ?1",
            params![recipient_id, account_id, err, next_retry_at],
        )?;
        Ok(())
    }

    pub fn mark_recipient_failed(
        &self,
        recipient_id: &str,
        account_id: Option<&str>,
        err: &str,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE campaign_recipients
             SET status = 'failed', assigned_account_id = COALESCE(?2, assigned_account_id),
                 last_error = ?3, next_retry_at = NULL
             WHERE id = ?1",
            params![recipient_id, account_id, err],
        )?;
        Ok(())
    }

    pub fn retry_failed_recipients(&self, campaign_id: &str) -> Result<usize, CoreError> {
        Ok(self.conn.execute(
            "UPDATE campaign_recipients
             SET status = 'pending', attempts = 0, last_error = NULL, next_retry_at = NULL
             WHERE campaign_id = ?1 AND status = 'failed'",
            params![campaign_id],
        )?)
    }

    pub fn retry_single_recipient(&self, recipient_id: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE campaign_recipients
             SET status = 'pending', attempts = 0, last_error = NULL, next_retry_at = NULL
             WHERE id = ?1 AND status IN ('failed', 'retry_scheduled', 'skipped')",
            params![recipient_id],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_account_full_for_user(
        &self,
        owner_user_id: &str,
        id: &str,
        name: &str,
        email: &str,
        config: &AccountConfig,
        credential_ref: Option<&str>,
        enabled: bool,
        created_at: i64,
    ) -> Result<(), CoreError> {
        let config_json = serde_json::to_string(config)
            .map_err(|e| CoreError::InvalidInput(format!("serialize account config: {e}")))?;
        self.conn.execute(
            "INSERT INTO accounts (id, owner_user_id, name, email, protocol, config_json, credential_ref, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                email = excluded.email,
                protocol = excluded.protocol,
                config_json = excluded.config_json,
                credential_ref = COALESCE(excluded.credential_ref, accounts.credential_ref),
                enabled = excluded.enabled
             WHERE accounts.owner_user_id = excluded.owner_user_id",
            params![
                id,
                owner_user_id,
                name,
                email,
                config.protocol.as_str(),
                config_json,
                credential_ref,
                i64::from(enabled),
                created_at
            ],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_account_full(
        &self,
        id: &str,
        name: &str,
        email: &str,
        config: &AccountConfig,
        credential_ref: Option<&str>,
        enabled: bool,
        created_at: i64,
    ) -> Result<(), CoreError> {
        let config_json = serde_json::to_string(config)
            .map_err(|e| CoreError::InvalidInput(format!("serialize account config: {e}")))?;
        self.conn.execute(
            "INSERT INTO accounts (id, name, email, protocol, config_json, credential_ref, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                email = excluded.email,
                protocol = excluded.protocol,
                config_json = excluded.config_json,
                credential_ref = COALESCE(excluded.credential_ref, accounts.credential_ref),
                enabled = excluded.enabled",
            params![
                id,
                name,
                email,
                config.protocol.as_str(),
                config_json,
                credential_ref,
                i64::from(enabled),
                created_at
            ],
        )?;
        Ok(())
    }

    pub fn get_account_full(
        &self,
        account_id: &str,
    ) -> Result<Option<(Account, AccountConfig, Option<String>)>, CoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT a.id, a.name, a.email, a.protocol, a.config_json, a.credential_ref, a.enabled,
                        COALESCE(SUM(CASE WHEN f.role = 'inbox' AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN f.role = 'inbox' AND m.id IS NOT NULL THEN 1 ELSE 0 END), 0)
                 FROM accounts a
                 LEFT JOIN folders f ON f.account_id = a.id
                 LEFT JOIN messages m ON m.folder_id = f.id
                 WHERE a.id = ?1
                 GROUP BY a.id",
                params![account_id],
                |r| {
                    Ok((
                        Account {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            email: r.get(2)?,
                            protocol: r.get(3)?,
                            enabled: r.get::<_, i64>(6)? != 0,
                            unread_count: r.get(7)?,
                            total_count: r.get(8)?,
                        },
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((account, config_json, cred_ref)) = row else {
            return Ok(None);
        };
        let config: AccountConfig = serde_json::from_str(&config_json)
            .map_err(|e| CoreError::InvalidInput(format!("invalid account config json: {e}")))?;
        Ok(Some((account, config, cred_ref)))
    }

    pub fn update_account_credential_ref(
        &self,
        account_id: &str,
        credential_ref: &str,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE accounts SET credential_ref = ?1 WHERE id = ?2",
            params![credential_ref, account_id],
        )?;
        Ok(())
    }

    pub fn delete_account(&self, account_id: &str) -> Result<(), CoreError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM messages_fts WHERE msg_id IN (SELECT id FROM messages WHERE account_id = ?1)",
            params![account_id],
        )?;
        tx.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn ensure_default_folders(&self, account_id: &str) -> Result<(), CoreError> {
        let defaults = [
            ("inbox", "已收邮件", FolderRole::Inbox, Some("INBOX"), 1),
            ("outbox", "待发邮件", FolderRole::Outbox, None, 2),
            ("sent", "已发邮件", FolderRole::Sent, Some("Sent"), 3),
            ("drafts", "草稿", FolderRole::Drafts, Some("Drafts"), 4),
            ("trash", "废纸篓", FolderRole::Trash, Some("Trash"), 5),
            ("spam", "垃圾邮件", FolderRole::Spam, Some("Junk"), 6),
        ];
        for (slug, name, role, remote, sort_order) in defaults {
            if self.find_folder_by_role(account_id, role)?.is_none() {
                let fid = format!("{account_id}-{slug}");
                self.upsert_folder(&fid, account_id, name, role, remote, sort_order)?;
            }
        }
        Ok(())
    }

    pub fn find_folder_by_role(
        &self,
        account_id: &str,
        role: FolderRole,
    ) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM folders WHERE account_id = ?1 AND role = ?2 ORDER BY sort_order ASC LIMIT 1",
                params![account_id, role.as_str()],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn find_folder_by_remote_name(
        &self,
        account_id: &str,
        remote_name: &str,
    ) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM folders WHERE account_id = ?1 AND remote_name = ?2 LIMIT 1",
                params![account_id, remote_name],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn update_folder_sync_state(
        &self,
        folder_id: &str,
        uid_validity: Option<u32>,
        highest_modseq: Option<u64>,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE folders SET uid_validity = COALESCE(?1, uid_validity),
                                highest_modseq = COALESCE(?2, highest_modseq)
             WHERE id = ?3",
            params![
                uid_validity.map(i64::from),
                highest_modseq.map(|v| v as i64),
                folder_id
            ],
        )?;
        Ok(())
    }

    pub fn get_folder_max_remote_uid(&self, folder_id: &str) -> Result<Option<u32>, CoreError> {
        let max_uid: Option<i64> = self.conn.query_row(
            "SELECT MAX(CAST(remote_uid AS INTEGER))
             FROM messages
             WHERE folder_id = ?1
               AND remote_uid != ''
               AND remote_uid NOT GLOB '*[^0-9]*'",
            params![folder_id],
            |r| r.get(0),
        )?;
        Ok(max_uid.and_then(|v| u32::try_from(v).ok()))
    }

    pub fn list_folder_remote_uids(&self, folder_id: &str) -> Result<HashSet<String>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT remote_uid FROM messages WHERE folder_id = ?1 AND remote_uid IS NOT NULL",
        )?;
        let mut out = HashSet::new();
        for row in stmt.query_map(params![folder_id], |r| r.get::<_, String>(0))? {
            out.insert(row?);
        }
        Ok(out)
    }

    /// Inserts a synced message unless `(folder_id, remote_uid)` already exists.
    /// Returns `Ok(true)` when newly inserted, `Ok(false)` when deduplicated.
    pub fn upsert_synced_message(
        &mut self,
        msg: &NewMessage<'_>,
        remote_uid: Option<&str>,
    ) -> Result<bool, CoreError> {
        if let Some(uid) = remote_uid {
            let exists: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM messages WHERE folder_id = ?1 AND remote_uid = ?2 LIMIT 1",
                    params![msg.folder_id, uid],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_some() {
                return Ok(false);
            }
        }
        self.insert_message_with_remote_uid(msg, remote_uid)?;
        Ok(true)
    }

    pub fn get_message_remote_ref(
        &self,
        message_id: &str,
    ) -> Result<Option<MessageRemoteRef>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT m.account_id, f.remote_name, m.remote_uid
                 FROM messages m
                 JOIN folders f ON f.id = m.folder_id
                 WHERE m.id = ?1",
                params![message_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    pub fn upsert_signature(&self, sig: &Signature) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO signatures (id, account_id, name, html_body, is_default)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                account_id = excluded.account_id,
                name = excluded.name,
                html_body = excluded.html_body,
                is_default = excluded.is_default",
            params![
                sig.id,
                sig.account_id,
                sig.name,
                sig.html_body,
                i64::from(sig.is_default)
            ],
        )?;
        Ok(())
    }

    pub fn list_signatures(&self, account_id: Option<&str>) -> Result<Vec<Signature>, CoreError> {
        let mut out = if let Some(acc) = account_id {
            let mut stmt = self.conn.prepare(
                "SELECT id, account_id, name, html_body, is_default
                 FROM signatures
                 WHERE account_id IS NULL OR account_id = ?1
                 ORDER BY is_default DESC, name ASC",
            )?;
            let rows = stmt.query_map(params![acc], map_signature_row)?;
            rows.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, account_id, name, html_body, is_default
                 FROM signatures ORDER BY is_default DESC, name ASC",
            )?;
            let rows = stmt.query_map([], map_signature_row)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if out.is_empty() && account_id.is_some() {
            return Ok(Vec::new());
        }
        out.shrink_to_fit();
        Ok(out)
    }

    pub fn delete_signature(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM signatures WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn set_default_signature(&self, sig_id: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE signatures SET is_default = CASE WHEN id = ?1 THEN 1 ELSE 0 END",
            params![sig_id],
        )?;
        Ok(())
    }

    pub fn save_draft(
        &mut self,
        account_id: &str,
        draft: &ComposeDraft,
        now_ts: i64,
    ) -> Result<String, CoreError> {
        self.ensure_default_folders(account_id)?;
        let drafts_folder = self
            .find_folder_by_role(account_id, FolderRole::Drafts)?
            .ok_or_else(|| CoreError::NotFound("drafts folder".into()))?;
        let id = format!("draft-{}", Uuid::new_v4());
        let to_addrs: Vec<String> = draft.to_addrs.iter().map(|(_, a)| a.clone()).collect();
        let cc_addrs: Vec<String> = draft.cc_addrs.iter().map(|(_, a)| a.clone()).collect();
        let subject = if draft.subject.trim().is_empty() {
            "(无主题)".to_owned()
        } else {
            draft.subject.trim().to_owned()
        };
        let snippet: String = draft.text_body.trim().chars().take(48).collect();
        let size_bytes = (subject.len() + draft.text_body.len() + 256) as i64;
        self.insert_message(&NewMessage {
            id: &id,
            account_id,
            folder_id: &drafts_folder,
            message_id: &format!("<{id}@local>"),
            thread_id: &id,
            in_reply_to: draft.in_reply_to.as_deref(),
            from_name: &draft.from_name,
            from_addr: &draft.from_addr,
            to_addrs: &to_addrs,
            cc_addrs: &cc_addrs,
            subject: &subject,
            snippet: &snippet,
            text_body: &draft.text_body,
            html_body: draft.html_body.as_deref(),
            raw_blob_hash: None,
            sent_at: now_ts,
            size_bytes,
            is_read: true,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;
        Ok(id)
    }

    pub fn delete_message(&self, message_id: &str) -> Result<(), CoreError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM messages_fts WHERE msg_id = ?1",
            params![message_id],
        )?;
        tx.execute("DELETE FROM messages WHERE id = ?1", params![message_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_folder_account_id(&self, folder_id: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT account_id FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn move_message_to_folder(
        &self,
        message_id: &str,
        folder_id: &str,
    ) -> Result<(), CoreError> {
        let msg_acc: Option<String> = self
            .conn
            .query_row(
                "SELECT account_id FROM messages WHERE id = ?1",
                params![message_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(msg_acc) = msg_acc else {
            return Err(CoreError::NotFound(format!("message {message_id}")));
        };
        let folder_acc = self
            .get_folder_account_id(folder_id)?
            .ok_or_else(|| CoreError::NotFound(format!("folder {folder_id}")))?;
        if msg_acc != folder_acc {
            return Err(CoreError::InvalidInput("不能跨邮箱账号移动邮件".into()));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
            params![folder_id, message_id],
        )?;
        tx.execute(
            "UPDATE messages_fts SET folder_id = ?1 WHERE msg_id = ?2",
            params![folder_id, message_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_folder_remote_name(&self, folder_id: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT remote_name FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn update_folder_remote_name(
        &self,
        folder_id: &str,
        remote_name: &str,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE folders SET remote_name = ?1 WHERE id = ?2",
            params![remote_name, folder_id],
        )?;
        Ok(())
    }

    pub fn mark_folder_all_read(&self, folder_id: &str) -> Result<usize, CoreError> {
        Ok(self.conn.execute(
            "UPDATE messages SET is_read = 1 WHERE folder_id = ?1 AND is_read = 0",
            params![folder_id],
        )?)
    }

    pub fn empty_trash(&self, account_id: &str) -> Result<usize, CoreError> {
        let Some(trash_id) = self.find_folder_by_role(account_id, FolderRole::Trash)? else {
            return Ok(0);
        };
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM messages_fts WHERE folder_id = ?1",
            params![trash_id],
        )?;
        let deleted = tx.execute(
            "DELETE FROM messages WHERE folder_id = ?1",
            params![trash_id],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Safely deletes a custom folder after relocating its messages back to Inbox.
    pub fn delete_custom_folder(&self, folder_id: &str) -> Result<bool, CoreError> {
        let info: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT account_id, role FROM folders WHERE id = ?1",
                params![folder_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((account_id, role)) = info else {
            return Ok(false);
        };
        if role != "custom" {
            return Ok(false);
        }
        let inbox_id = self.find_folder_by_role(&account_id, FolderRole::Inbox)?;
        let tx = self.conn.unchecked_transaction()?;
        if let Some(inbox) = inbox_id {
            tx.execute(
                "UPDATE messages SET folder_id = ?1 WHERE folder_id = ?2",
                params![inbox, folder_id],
            )?;
            tx.execute(
                "UPDATE messages_fts SET folder_id = ?1 WHERE folder_id = ?2",
                params![inbox, folder_id],
            )?;
        }
        let changed = tx.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])?;
        tx.commit()?;
        Ok(changed > 0)
    }

    // --- Scheduled Sends (Outbox) ---
    pub fn enqueue_scheduled_send(
        &mut self,
        account_id: &str,
        draft: &ComposeDraft,
        enable_tracking: bool,
        send_at: i64,
        now: i64,
    ) -> Result<(String, String), CoreError> {
        self.ensure_default_folders(account_id)?;
        let outbox_id = self
            .find_folder_by_role(account_id, FolderRole::Outbox)?
            .ok_or_else(|| CoreError::InvalidInput("outbox folder missing".into()))?;
        let sched_id = format!("sched-{}", Uuid::new_v4().simple());
        let outbox_msg_id = format!("outbox-{}", Uuid::new_v4().simple());
        let to_addrs: Vec<String> = draft.to_addrs.iter().map(|(_, a)| a.clone()).collect();
        let cc_addrs: Vec<String> = draft.cc_addrs.iter().map(|(_, a)| a.clone()).collect();
        let snippet: String = draft.text_body.trim().chars().take(60).collect();
        let subj = if draft.subject.trim().is_empty() {
            "(无主题)"
        } else {
            draft.subject.as_str()
        };
        let draft_json = serde_json::to_string(draft)
            .map_err(|e| CoreError::InvalidInput(format!("serialize scheduled draft: {e}")))?;
        self.insert_message(&NewMessage {
            id: &outbox_msg_id,
            account_id,
            folder_id: &outbox_id,
            message_id: &format!("<{outbox_msg_id}@rustmail.local>"),
            thread_id: draft.in_reply_to.as_deref().unwrap_or(&outbox_msg_id),
            in_reply_to: draft.in_reply_to.as_deref(),
            from_name: &draft.from_name,
            from_addr: &draft.from_addr,
            to_addrs: &to_addrs,
            cc_addrs: &cc_addrs,
            subject: subj,
            snippet: &snippet,
            text_body: &draft.text_body,
            html_body: draft.html_body.as_deref(),
            raw_blob_hash: None,
            sent_at: send_at,
            size_bytes: (subj.len() + draft.text_body.len() + 128) as i64,
            is_read: true,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;
        self.conn.execute(
            "INSERT INTO scheduled_sends
                (id, account_id, outbox_msg_id, draft_json, enable_tracking, send_at, status, last_error, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', NULL, ?7)",
            params![
                sched_id,
                account_id,
                outbox_msg_id,
                draft_json,
                i64::from(enable_tracking),
                send_at,
                now
            ],
        )?;
        Ok((sched_id, outbox_msg_id))
    }

    pub fn find_scheduled_by_outbox_msg(
        &self,
        outbox_msg_id: &str,
    ) -> Result<Option<ScheduledSend>, CoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT id, account_id, outbox_msg_id, draft_json, enable_tracking, send_at, status, last_error, created_at
                 FROM scheduled_sends WHERE outbox_msg_id = ?1 LIMIT 1",
                params![outbox_msg_id],
                map_scheduled_send_row,
            )
            .optional()?;
        row.transpose()
    }

    pub fn list_pending_scheduled_sends(&self) -> Result<Vec<ScheduledSend>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, account_id, outbox_msg_id, draft_json, enable_tracking, send_at, status, last_error, created_at
             FROM scheduled_sends
             WHERE status = 'pending'
             ORDER BY send_at ASC",
        )?;
        let rows = stmt.query_map([], map_scheduled_send_row)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item??);
        }
        Ok(out)
    }

    pub fn list_thread_messages(&self, thread_id: &str) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE m.thread_id = ?1
             ORDER BY m.sent_at ASC",
        )?;
        let rows = stmt.query_map(params![thread_id], map_summary_with_track_id)?;
        let out = rows.collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(out)
    }

    pub fn list_flagged_messages(&self) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE m.is_flagged = 1
             ORDER BY m.sent_at DESC
             LIMIT 100",
        )?;
        let rows = stmt.query_map([], map_summary_with_track_id)?;
        let out = rows.collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(out)
    }

    pub fn claim_due_scheduled_sends(&self, now: i64) -> Result<Vec<ScheduledSend>, CoreError> {
        let tx =
            rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let mut due = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, account_id, outbox_msg_id, draft_json, enable_tracking, send_at, status, last_error, created_at
                 FROM scheduled_sends
                 WHERE status = 'pending' AND send_at <= ?1
                 ORDER BY send_at ASC",
            )?;
            let rows = stmt.query_map(params![now], map_scheduled_send_row)?;
            for item in rows {
                due.push(item??);
            }
        }
        for item in &mut due {
            let changed = tx.execute(
                "UPDATE scheduled_sends SET status = 'sending' WHERE id = ?1 AND status = 'pending'",
                params![item.id],
            )?;
            if changed == 1 {
                item.status = ScheduledSendStatus::Sending;
            }
        }
        tx.commit()?;
        Ok(due
            .into_iter()
            .filter(|i| i.status == ScheduledSendStatus::Sending)
            .collect())
    }

    pub fn complete_scheduled_send(
        &self,
        id: &str,
        outbox_msg_id: &str,
        ok: bool,
        error: Option<&str>,
    ) -> Result<(), CoreError> {
        if ok {
            self.conn.execute(
                "UPDATE scheduled_sends SET status = 'sent', last_error = NULL WHERE id = ?1",
                params![id],
            )?;
            let _ = self.delete_message(outbox_msg_id);
        } else {
            self.conn.execute(
                "UPDATE scheduled_sends SET status = 'failed', last_error = ?2 WHERE id = ?1",
                params![id, error],
            )?;
        }
        Ok(())
    }

    pub fn cancel_scheduled_send(&self, id: &str) -> Result<bool, CoreError> {
        let outbox_msg_id: Option<String> = self
            .conn
            .query_row(
                "SELECT outbox_msg_id FROM scheduled_sends WHERE id = ?1 AND status = 'pending'",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(msg_id) = outbox_msg_id else {
            return Ok(false);
        };
        let changed = self.conn.execute(
            "UPDATE scheduled_sends SET status = 'cancelled' WHERE id = ?1 AND status = 'pending'",
            params![id],
        )?;
        if changed == 1 {
            let _ = self.delete_message(&msg_id);
            return Ok(true);
        }
        Ok(false)
    }

    // --- Tags ---
    pub fn upsert_tag(&self, tag: &Tag) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO tags (id, name, color) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, color = excluded.color",
            params![tag.id, tag.name, tag.color],
        )?;
        Ok(())
    }

    pub fn list_tags(&self) -> Result<Vec<Tag>, CoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, color FROM tags ORDER BY name ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn delete_tag(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM tags WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn add_tag_to_message(&self, message_id: &str, tag_id: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO message_tags (message_id, tag_id) VALUES (?1, ?2)",
            params![message_id, tag_id],
        )?;
        Ok(())
    }

    pub fn remove_tag_from_message(&self, message_id: &str, tag_id: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "DELETE FROM message_tags WHERE message_id = ?1 AND tag_id = ?2",
            params![message_id, tag_id],
        )?;
        Ok(())
    }

    pub fn list_messages_by_tag(&self, tag_id: &str) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             JOIN message_tags mt ON mt.message_id = m.id
             WHERE mt.tag_id = ?1
             ORDER BY m.sent_at DESC",
        )?;
        let rows = stmt.query_map(params![tag_id], map_summary_with_track_id)?;
        let out = rows.collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(out)
    }

    // --- Saved searches ---
    pub fn upsert_saved_search(&self, ss: &SavedSearch) -> Result<(), CoreError> {
        let kind_str = match &ss.kind {
            SavedSearchKind::TodayUnread => "today_unread",
            SavedSearchKind::UnrepliedThreeDays => "unreplied_3d",
            SavedSearchKind::Custom(_) => "custom",
        };
        self.conn.execute(
            "INSERT INTO saved_searches (id, name, kind, query, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, kind = excluded.kind,
                 query = excluded.query, sort_order = excluded.sort_order",
            params![ss.id, ss.name, kind_str, ss.query, ss.sort_order],
        )?;
        Ok(())
    }

    pub fn list_saved_searches(&self) -> Result<Vec<SavedSearch>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, kind, query, sort_order
             FROM saved_searches ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let kind_str: String = r.get(2)?;
            let query: String = r.get(3)?;
            let kind = match kind_str.as_str() {
                "today_unread" => SavedSearchKind::TodayUnread,
                "unreplied_3d" => SavedSearchKind::UnrepliedThreeDays,
                _ => SavedSearchKind::Custom(query.clone()),
            };
            Ok(SavedSearch {
                id: r.get(0)?,
                name: r.get(1)?,
                kind,
                query,
                sort_order: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn delete_saved_search(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM saved_searches WHERE id = ?1", params![id])?;
        Ok(())
    }

    // --- Rules (raw JSON storage consumed by `rules.rs`) ---
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_rule_raw(
        &self,
        id: &str,
        name: &str,
        account_id: Option<&str>,
        condition_json: &str,
        action_json: &str,
        enabled: bool,
        priority: i64,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO rules (id, name, account_id, condition_json, action_json, enabled, priority)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, account_id = excluded.account_id,
                 condition_json = excluded.condition_json, action_json = excluded.action_json,
                 enabled = excluded.enabled, priority = excluded.priority",
            params![
                id,
                name,
                account_id,
                condition_json,
                action_json,
                i64::from(enabled),
                priority
            ],
        )?;
        Ok(())
    }

    pub fn list_rules_raw(&self) -> Result<Vec<RawRuleRow>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, account_id, condition_json, action_json, enabled, priority
             FROM rules ORDER BY priority DESC, name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get::<_, i64>(5)? != 0,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn set_rule_enabled(&self, id: &str, enabled: bool) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE rules SET enabled = ?1 WHERE id = ?2",
            params![i64::from(enabled), id],
        )?;
        Ok(())
    }

    pub fn delete_rule(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM rules WHERE id = ?1", params![id])?;
        Ok(())
    }

    // --- CRM contacts ---
    pub fn upsert_contact_group(&self, group: &ContactGroup) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO contact_groups (id, name) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name",
            params![group.id, group.name],
        )?;
        Ok(())
    }

    pub fn list_contact_groups(&self) -> Result<Vec<ContactGroup>, CoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name FROM contact_groups ORDER BY name ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok(ContactGroup {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn upsert_contact(&self, c: &Contact) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO contacts (id, name, email, company, group_id)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(owner_user_id, email) DO UPDATE SET name = excluded.name,
                 company = excluded.company, group_id = excluded.group_id",
            params![c.id, c.name, c.email, c.company, c.group_id],
        )?;
        Ok(())
    }

    pub fn find_contact_by_email(&self, email: &str) -> Result<Option<Contact>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, email, company, group_id FROM contacts WHERE LOWER(email) = LOWER(?1)",
                params![email.trim()],
                |r| {
                    Ok(Contact {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        email: r.get(2)?,
                        company: r.get(3)?,
                        group_id: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn list_contacts(
        &self,
        group_id: Option<&str>,
        search: Option<&str>,
    ) -> Result<Vec<Contact>, CoreError> {
        let q = search.unwrap_or("").trim().to_ascii_lowercase();
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, email, company, group_id FROM contacts ORDER BY name ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok(Contact {
                id: r.get(0)?,
                name: r.get(1)?,
                email: r.get(2)?,
                company: r.get(3)?,
                group_id: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let c = row?;
            if let Some(gid) = group_id
                && c.group_id.as_deref() != Some(gid)
            {
                continue;
            }
            if !q.is_empty() {
                let matches = c.name.to_ascii_lowercase().contains(&q)
                    || c.email.to_ascii_lowercase().contains(&q)
                    || c.company
                        .as_deref()
                        .is_some_and(|co| co.to_ascii_lowercase().contains(&q));
                if !matches {
                    continue;
                }
            }
            out.push(c);
        }
        Ok(out)
    }

    pub fn delete_contact(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM contacts WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn add_contact_note(
        &self,
        contact_id: &str,
        content: &str,
        created_at: i64,
    ) -> Result<String, CoreError> {
        let id = format!("note-{}", Uuid::new_v4().simple());
        self.conn.execute(
            "INSERT INTO contact_notes (id, contact_id, content, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, contact_id, content, created_at],
        )?;
        Ok(id)
    }

    pub fn list_contact_notes(&self, contact_id: &str) -> Result<Vec<ContactNote>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, contact_id, content, created_at
             FROM contact_notes WHERE contact_id = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![contact_id], |r| {
            Ok(ContactNote {
                id: r.get(0)?,
                contact_id: r.get(1)?,
                content: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn list_attachment_items(
        &self,
        search: Option<&str>,
    ) -> Result<Vec<AttachmentListItem>, CoreError> {
        let q = search.unwrap_or("").trim().to_ascii_lowercase();
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.message_id, a.filename, a.content_type, a.size_bytes,
                    a.blob_hash, a.content_id, a.is_inline, m.subject, m.from_name, m.sent_at
             FROM attachments a
             JOIN messages m ON m.id = a.message_id
             ORDER BY m.sent_at DESC, a.filename ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AttachmentListItem {
                meta: AttachmentMeta {
                    id: r.get(0)?,
                    message_id: r.get(1)?,
                    filename: r.get(2)?,
                    content_type: r.get(3)?,
                    size_bytes: r.get(4)?,
                    blob_hash: r.get(5)?,
                    content_id: r.get(6)?,
                    is_inline: r.get::<_, i64>(7)? != 0,
                },
                subject: r.get(8)?,
                from_name: r.get(9)?,
                sent_at: r.get(10)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let item = row?;
            if !q.is_empty()
                && !item.meta.filename.to_ascii_lowercase().contains(&q)
                && !item.subject.to_ascii_lowercase().contains(&q)
            {
                continue;
            }
            out.push(item);
        }
        Ok(out)
    }

    pub fn get_attachment(&self, id: &str) -> Result<Option<AttachmentMeta>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, message_id, filename, content_type, size_bytes, blob_hash, content_id, is_inline
                 FROM attachments WHERE id = ?1",
                params![id],
                |r| {
                    Ok(AttachmentMeta {
                        id: r.get(0)?,
                        message_id: r.get(1)?,
                        filename: r.get(2)?,
                        content_type: r.get(3)?,
                        size_bytes: r.get(4)?,
                        blob_hash: r.get(5)?,
                        content_id: r.get(6)?,
                        is_inline: r.get::<_, i64>(7)? != 0,
                    })
                },
            )
            .optional()?)
    }

    /// Exports a consistent single-file SQLite snapshot even under WAL mode.
    pub fn backup_to_path(&self, dest: &Path) -> Result<(), CoreError> {
        if dest.exists() {
            std::fs::remove_file(dest)?;
        }
        let path_str = dest
            .to_str()
            .ok_or_else(|| CoreError::InvalidInput("non-utf8 backup path".into()))?;
        if path_str.contains('\0') {
            return Err(CoreError::InvalidInput("invalid backup path".into()));
        }
        self.conn.execute("VACUUM INTO ?1", params![path_str])?;
        Ok(())
    }

    pub fn exec_in_transaction<T>(
        &self,
        f: impl FnOnce() -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let val = f()?;
        tx.commit()?;
        Ok(val)
    }

    pub fn upsert_account(
        &self,
        id: &str,
        name: &str,
        email: &str,
        protocol: &str,
        enabled: bool,
        created_at: i64,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO accounts (id, name, email, protocol, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name, email=excluded.email,
                 protocol=excluded.protocol, enabled=excluded.enabled",
            params![id, name, email, protocol, i64::from(enabled), created_at],
        )?;
        Ok(())
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.name, a.email, a.protocol, a.enabled,
                    COALESCE(SUM(CASE WHEN f.role = 'inbox' AND m.is_read = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN f.role = 'inbox' AND m.id IS NOT NULL THEN 1 ELSE 0 END), 0)
             FROM accounts a
             LEFT JOIN folders f ON f.account_id = a.id
             LEFT JOIN messages m ON m.folder_id = f.id
             GROUP BY a.id
             ORDER BY a.created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Account {
                id: row.get(0)?,
                name: row.get(1)?,
                email: row.get(2)?,
                protocol: row.get(3)?,
                enabled: row.get::<_, i64>(4)? != 0,
                unread_count: row.get(5)?,
                total_count: row.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn upsert_folder(
        &self,
        id: &str,
        account_id: &str,
        name: &str,
        role: FolderRole,
        remote_name: Option<&str>,
        sort_order: i64,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO folders (id, account_id, name, role, remote_name, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name, role=excluded.role,
                 remote_name=excluded.remote_name, sort_order=excluded.sort_order",
            params![id, account_id, name, role.as_str(), remote_name, sort_order],
        )?;
        Ok(())
    }

    pub fn list_folders_with_counts(&self, account_id: &str) -> Result<Vec<Folder>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.account_id, f.name, f.role, f.remote_name, f.sort_order,
                    COALESCE(SUM(CASE WHEN m.is_read = 0 AND m.id IS NOT NULL THEN 1 ELSE 0 END), 0),
                    COUNT(m.id)
             FROM folders f
             LEFT JOIN messages m ON m.folder_id = f.id
             WHERE f.account_id = ?1
             GROUP BY f.id
             ORDER BY f.sort_order ASC, f.name ASC",
        )?;
        let rows = stmt.query_map(params![account_id], |row| {
            let role_str: String = row.get(3)?;
            Ok(Folder {
                id: row.get(0)?,
                account_id: row.get(1)?,
                name: row.get(2)?,
                role: FolderRole::from_db_str(&role_str),
                remote_name: row.get(4)?,
                sort_order: row.get(5)?,
                unread_count: row.get(6)?,
                total_count: row.get(7)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn insert_message(&mut self, msg: &NewMessage<'_>) -> Result<(), CoreError> {
        self.insert_message_with_remote_uid(msg, None)
    }

    fn insert_message_with_remote_uid(
        &mut self,
        msg: &NewMessage<'_>,
        remote_uid: Option<&str>,
    ) -> Result<(), CoreError> {
        let to_json = serde_json::to_string(msg.to_addrs)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        let cc_json = serde_json::to_string(msg.cc_addrs)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        let has_attachments = !msg.attachments.is_empty();
        let fts_source = format!(
            "{} {} {} {} {} {}",
            msg.from_name,
            msg.from_addr,
            msg.to_addrs.join(" "),
            msg.subject,
            msg.snippet,
            msg.text_body
        );
        let tokens = tokenize_for_fts(&fts_source);

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO messages (
                id, account_id, folder_id, message_id, thread_id, in_reply_to,
                from_name, from_addr, to_addrs_json, cc_addrs_json, subject, snippet,
                text_body, html_body, raw_blob_hash, sent_at, size_bytes,
                is_read, is_flagged, has_attachments, track_id, remote_uid
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
            params![
                msg.id,
                msg.account_id,
                msg.folder_id,
                msg.message_id,
                msg.thread_id,
                msg.in_reply_to,
                msg.from_name,
                msg.from_addr,
                to_json,
                cc_json,
                msg.subject,
                msg.snippet,
                msg.text_body,
                msg.html_body,
                msg.raw_blob_hash,
                msg.sent_at,
                msg.size_bytes,
                i64::from(msg.is_read),
                i64::from(msg.is_flagged),
                i64::from(has_attachments),
                msg.track_id,
                remote_uid,
            ],
        )?;
        tx.execute(
            "DELETE FROM messages_fts WHERE msg_id = ?1",
            params![msg.id],
        )?;
        tx.execute(
            "INSERT INTO messages_fts (msg_id, folder_id, tokens) VALUES (?1, ?2, ?3)",
            params![msg.id, msg.folder_id, tokens],
        )?;
        for att in msg.attachments {
            tx.execute(
                "INSERT INTO attachments (id, message_id, filename, content_type, size_bytes, blob_hash, content_id, is_inline)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    att.id,
                    msg.id,
                    att.filename,
                    att.content_type,
                    att.size_bytes,
                    att.blob_hash,
                    att.content_id,
                    i64::from(att.is_inline),
                ],
            )?;
        }
        if let Some(tid) = msg.track_id {
            let recipient = msg.to_addrs.first().map(String::as_str).unwrap_or("");
            tx.execute(
                "INSERT OR IGNORE INTO track_records (track_id, message_id, recipient_email, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![tid, msg.id, recipient, msg.sent_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_messages_in_folder(
        &self,
        folder_id: &str,
        filter: MessageFilter,
        sort: MessageSort,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let filter_sql = match filter {
            MessageFilter::All => "",
            MessageFilter::Unread => " AND m.is_read = 0",
            MessageFilter::Flagged => " AND m.is_flagged = 1",
        };
        let order_sql = match sort {
            MessageSort::DateDesc => "m.sent_at DESC",
            MessageSort::DateAsc => "m.sent_at ASC",
            MessageSort::SizeDesc => "m.size_bytes DESC, m.sent_at DESC",
        };
        let sql = format!(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE m.folder_id = ?1{filter_sql}
             ORDER BY {order_sql}"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![folder_id], map_summary_with_track_id)?;
        let out = rows.collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(out)
    }

    pub fn list_messages_in_folder_page(
        &self,
        folder_id: &str,
        filter: MessageFilter,
        sort: MessageSort,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let filter_sql = match filter {
            MessageFilter::All => "",
            MessageFilter::Unread => " AND m.is_read = 0",
            MessageFilter::Flagged => " AND m.is_flagged = 1",
        };
        let order_sql = match sort {
            MessageSort::DateDesc => "m.sent_at DESC",
            MessageSort::DateAsc => "m.sent_at ASC",
            MessageSort::SizeDesc => "m.size_bytes DESC, m.sent_at DESC",
        };
        let sql = format!(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE m.folder_id = ?1{filter_sql}
             ORDER BY {order_sql}
             LIMIT ?2 OFFSET ?3"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![folder_id, limit as i64, offset as i64],
            map_summary_with_track_id,
        )?;
        let out = rows.collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(out)
    }

    pub fn count_messages_in_folder(
        &self,
        folder_id: &str,
        filter: MessageFilter,
    ) -> Result<usize, CoreError> {
        let filter_sql = match filter {
            MessageFilter::All => "",
            MessageFilter::Unread => " AND is_read = 0",
            MessageFilter::Flagged => " AND is_flagged = 1",
        };
        let sql = format!("SELECT COUNT(*) FROM messages WHERE folder_id = ?1{filter_sql}");
        let n: i64 = self
            .conn
            .query_row(&sql, params![folder_id], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    pub fn count_threads_in_folder(
        &self,
        folder_id: &str,
        filter: MessageFilter,
    ) -> Result<usize, CoreError> {
        let filter_sql = match filter {
            MessageFilter::All => "",
            MessageFilter::Unread => " AND is_read = 0",
            MessageFilter::Flagged => " AND is_flagged = 1",
        };
        let sql = format!(
            "SELECT COUNT(DISTINCT thread_id) FROM messages WHERE folder_id = ?1{filter_sql}"
        );
        let n: i64 = self
            .conn
            .query_row(&sql, params![folder_id], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    pub fn list_threads_in_folder_page(
        &self,
        folder_id: &str,
        filter: MessageFilter,
        sort: MessageSort,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<(MessageSummary, usize)>, CoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let filter_sql = match filter {
            MessageFilter::All => "",
            MessageFilter::Unread => " AND m.is_read = 0",
            MessageFilter::Flagged => " AND m.is_flagged = 1",
        };
        let order_sql = match sort {
            MessageSort::DateDesc => "m.sent_at DESC",
            MessageSort::DateAsc => "m.sent_at ASC",
            MessageSort::SizeDesc => "m.size_bytes DESC, m.sent_at DESC",
        };
        let scan_sql = format!(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE m.folder_id = ?1{filter_sql}
             ORDER BY {order_sql}"
        );
        // Stream ordered index scan so page 0 stops early without window-sorting the whole folder.
        let mut selected = Vec::with_capacity(limit.min(500));
        let mut seen = HashSet::with_capacity(offset.saturating_add(limit).min(4096));
        let mut distinct_seen = 0usize;
        {
            let mut stmt = self.conn.prepare(&scan_sql)?;
            let mut rows = stmt.query(params![folder_id])?;
            while let Some(row) = rows.next()? {
                let tid: String = row.get(4)?;
                if !seen.insert(tid) {
                    continue;
                }
                distinct_seen += 1;
                if distinct_seen <= offset {
                    continue;
                }
                selected.push(map_summary_with_track_id(row)?);
                if selected.len() >= limit {
                    break;
                }
            }
        }
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        let count_filter_sql = match filter {
            MessageFilter::All => "",
            MessageFilter::Unread => " AND is_read = 0",
            MessageFilter::Flagged => " AND is_flagged = 1",
        };
        let count_sql = format!(
            "SELECT COUNT(*) FROM messages WHERE folder_id = ?1{count_filter_sql} AND thread_id = ?2"
        );
        let mut count_stmt = self.conn.prepare(&count_sql)?;
        let mut counts = Vec::with_capacity(selected.len());
        for (msg, _) in &selected {
            let n: i64 = count_stmt.query_row(params![folder_id, msg.thread_id], |r| r.get(0))?;
            counts.push(n.max(1) as usize);
        }
        let selected = self.hydrate_summary_rows(selected)?;
        Ok(selected.into_iter().zip(counts).collect())
    }

    pub fn search_messages(
        &self,
        query: &str,
        folder_id: Option<&str>,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let fts_query = build_fts_query(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let out = if let Some(fid) = folder_id {
            let mut stmt = self.conn.prepare(
                "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                        m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                        m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                        m.track_id
                 FROM messages_fts f
                 JOIN messages m ON m.id = f.msg_id
                 WHERE messages_fts MATCH ?1 AND m.folder_id = ?2
                 ORDER BY m.sent_at DESC
                 LIMIT 200",
            )?;
            let rows = stmt.query_map(params![fts_query, fid], map_summary_with_track_id)?;
            rows.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                        m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                        m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                        m.track_id
                 FROM messages_fts f
                 JOIN messages m ON m.id = f.msg_id
                 WHERE messages_fts MATCH ?1
                 ORDER BY m.sent_at DESC
                 LIMIT 200",
            )?;
            let rows = stmt.query_map(params![fts_query], map_summary_with_track_id)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        self.hydrate_summary_rows(out)
    }

    pub fn list_saved_search(
        &self,
        kind: &SavedSearchKind,
        now_ts: i64,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let out = match kind {
            SavedSearchKind::TodayUnread => {
                // Start of the UTC day containing now_ts.
                let day_start = now_ts - now_ts.rem_euclid(86_400);
                let mut stmt = self.conn.prepare(
                    "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                            m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                            m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                            m.track_id
                     FROM messages m
                     JOIN folders f ON f.id = m.folder_id
                     WHERE f.role = 'inbox' AND m.is_read = 0 AND m.sent_at >= ?1
                     ORDER BY m.sent_at DESC",
                )?;
                let rows = stmt.query_map(params![day_start], map_summary_with_track_id)?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
            SavedSearchKind::UnrepliedThreeDays => {
                let cutoff = now_ts - 3 * 86_400;
                let mut stmt = self.conn.prepare(
                    "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                            m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                            m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                            m.track_id
                     FROM messages m
                     JOIN folders f ON f.id = m.folder_id
                     WHERE f.role = 'inbox'
                       AND m.sent_at >= ?1
                       AND NOT EXISTS (
                           SELECT 1 FROM messages s
                           JOIN folders sf ON sf.id = s.folder_id
                           WHERE sf.role = 'sent'
                             AND (s.thread_id = m.thread_id OR s.in_reply_to = m.message_id)
                       )
                     ORDER BY m.sent_at DESC",
                )?;
                let rows = stmt.query_map(params![cutoff], map_summary_with_track_id)?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
            SavedSearchKind::Custom(query) => return self.search_messages(query, None),
        };
        self.hydrate_summary_rows(out)
    }

    pub fn get_message_detail(&self, id: &str) -> Result<Option<MessageDetail>, CoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT id, account_id, folder_id, message_id, thread_id,
                        from_name, from_addr, to_addrs_json, cc_addrs_json,
                        subject, snippet, text_body, html_body, raw_blob_hash,
                        sent_at, size_bytes, is_read, is_flagged, has_attachments, track_id
                 FROM messages WHERE id = ?1",
                params![id],
                |r| {
                    let to_json: String = r.get(7)?;
                    let cc_json: String = r.get(8)?;
                    Ok((
                        MessageSummary {
                            id: r.get(0)?,
                            account_id: r.get(1)?,
                            folder_id: r.get(2)?,
                            message_id: r.get(3)?,
                            thread_id: r.get(4)?,
                            from_name: r.get(5)?,
                            from_addr: r.get(6)?,
                            to_addrs: serde_json::from_str(&to_json).unwrap_or_default(),
                            subject: r.get(9)?,
                            snippet: r.get(10)?,
                            sent_at: r.get(14)?,
                            size_bytes: r.get(15)?,
                            is_read: r.get::<_, i64>(16)? != 0,
                            is_flagged: r.get::<_, i64>(17)? != 0,
                            has_attachments: r.get::<_, i64>(18)? != 0,
                            tags: Vec::new(),
                            track_status: TrackStatusBadge::None,
                        },
                        serde_json::from_str::<Vec<String>>(&cc_json).unwrap_or_default(),
                        r.get::<_, String>(11)?,
                        r.get::<_, Option<String>>(12)?,
                        r.get::<_, Option<String>>(13)?,
                        r.get::<_, Option<String>>(19)?,
                    ))
                },
            )
            .optional()?;

        let Some((mut summary, cc_addrs, text_body, html_body, raw_blob_hash, track_id)) = row
        else {
            return Ok(None);
        };

        summary.tags = self.load_tags_for_message(&summary.id)?;
        let track_events = if let Some(tid) = track_id.as_deref() {
            self.load_track_events(tid)?
        } else {
            Vec::new()
        };
        summary.track_status = compute_track_badge(&track_events, track_id.is_some());

        let mut att_stmt = self.conn.prepare(
            "SELECT id, message_id, filename, content_type, size_bytes, blob_hash, content_id, is_inline
             FROM attachments WHERE message_id = ?1 ORDER BY is_inline ASC, filename ASC",
        )?;
        let attachments = att_stmt
            .query_map(params![summary.id], |r| {
                Ok(AttachmentMeta {
                    id: r.get(0)?,
                    message_id: r.get(1)?,
                    filename: r.get(2)?,
                    content_type: r.get(3)?,
                    size_bytes: r.get(4)?,
                    blob_hash: r.get(5)?,
                    content_id: r.get(6)?,
                    is_inline: r.get::<_, i64>(7)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(MessageDetail {
            summary,
            cc_addrs,
            text_body,
            html_body,
            raw_blob_hash,
            attachments,
            track_events,
        }))
    }

    pub fn list_correspondence(
        &self,
        peer_email: &str,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let needle = peer_email.trim().to_ascii_lowercase();
        let pattern = format!("%{}%", escape_like_pattern(&needle));
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE LOWER(m.from_addr) = ?1 OR LOWER(m.to_addrs_json) LIKE ?2 ESCAPE '\\'
             ORDER BY m.sent_at DESC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            params![needle, pattern, limit as i64],
            map_summary_with_track_id,
        )?;
        let out = rows.collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(out)
    }

    pub fn set_message_read(&self, message_id: &str, is_read: bool) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE messages SET is_read = ?1 WHERE id = ?2",
            params![i64::from(is_read), message_id],
        )?;
        Ok(())
    }

    pub fn toggle_message_flag(&self, message_id: &str) -> Result<bool, CoreError> {
        self.conn.execute(
            "UPDATE messages SET is_flagged = CASE WHEN is_flagged = 0 THEN 1 ELSE 0 END WHERE id = ?1",
            params![message_id],
        )?;
        let flagged: i64 = self.conn.query_row(
            "SELECT is_flagged FROM messages WHERE id = ?1",
            params![message_id],
            |r| r.get(0),
        )?;
        Ok(flagged != 0)
    }

    pub fn move_message_to_trash(&self, message_id: &str) -> Result<(), CoreError> {
        let trash_folder: Option<String> = self
            .conn
            .query_row(
                "SELECT tf.id
                 FROM messages m
                 JOIN folders tf ON tf.account_id = m.account_id AND tf.role = 'trash'
                 WHERE m.id = ?1
                 LIMIT 1",
                params![message_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(trash_id) = trash_folder else {
            return Err(CoreError::NotFound(
                "trash folder for message account".into(),
            ));
        };
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
            params![trash_id, message_id],
        )?;
        tx.execute(
            "UPDATE messages_fts SET folder_id = ?1 WHERE msg_id = ?2",
            params![trash_id, message_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn insert_track_event(&self, ev: &TrackEvent) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO track_events (id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                ev.id,
                ev.track_id,
                ev.kind.as_str(),
                ev.occurred_at,
                ev.ip,
                ev.location,
                ev.user_agent,
                ev.detail,
                i64::from(ev.is_privacy_proxy),
            ],
        )?;
        Ok(())
    }

    pub fn list_recent_track_events(&self, limit: usize) -> Result<Vec<TrackEvent>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy
             FROM track_events ORDER BY occurred_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], map_track_event_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_encrypted_setting(
        &self,
        key: &str,
        master_key: &crate::vault::MasterKey,
    ) -> Result<Option<String>, CoreError> {
        let Some(raw) = self.get_setting(key)? else {
            return Ok(None);
        };
        if let Some(envelope_json) = raw.strip_prefix("vault:v1:") {
            let env: crate::vault::VaultEnvelope = serde_json::from_str(envelope_json)
                .map_err(|e| CoreError::Crypto(format!("invalid setting envelope: {e}")))?;
            let aad = format!("setting:{key}");
            let plain = crate::vault::decrypt_secret_with_aad(master_key, &env, aad.as_bytes())?;
            let text = String::from_utf8(plain.to_vec())
                .map_err(|e| CoreError::Crypto(format!("invalid setting utf8: {e}")))?;
            Ok(Some(text))
        } else {
            // Backward-compatible read for pre-M7 plaintext JSON rows (upgraded by migrate_vault_v1_to_v2).
            Ok(Some(raw))
        }
    }

    pub fn set_encrypted_setting(
        &self,
        key: &str,
        plaintext: &str,
        master_key: &crate::vault::MasterKey,
    ) -> Result<(), CoreError> {
        let aad = format!("setting:{key}");
        let env = crate::vault::encrypt_secret_with_aad(
            master_key,
            plaintext.as_bytes(),
            aad.as_bytes(),
        )?;
        let json =
            serde_json::to_string(&env).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        self.set_setting(key, &format!("vault:v1:{json}"))
    }

    /// Re-encrypts legacy plaintext / version-1 vault blobs into version-2 AAD-bound envelopes.
    pub fn migrate_vault_v1_to_v2(
        &mut self,
        master_key: &crate::vault::MasterKey,
    ) -> Result<usize, CoreError> {
        let mut upgraded = 0usize;
        for key in ["tracker_config", "ai_settings", "mailbox_oauth_settings"] {
            let Some(raw) = self.get_setting(key)? else {
                continue;
            };
            let needs_upgrade = match raw.strip_prefix("vault:v1:") {
                Some(env_json) => serde_json::from_str::<crate::vault::VaultEnvelope>(env_json)
                    .is_ok_and(|env| env.version < 2),
                None => true,
            };
            if needs_upgrade
                && let Ok(Some(plain)) = self.get_encrypted_setting(key, master_key)
                && self.set_encrypted_setting(key, &plain, master_key).is_ok()
            {
                upgraded += 1;
            }
        }
        let acc_rows: Vec<(String, String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, owner_user_id, credential_ref FROM accounts WHERE credential_ref IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (acc_id, owner_uid, raw_cred) in acc_rows {
            if let Ok(env) = serde_json::from_str::<crate::vault::VaultEnvelope>(&raw_cred)
                && env.version < 2
            {
                let aad = format!("account:{acc_id}:{owner_uid}");
                if let Ok(plain) =
                    crate::vault::decrypt_secret_with_aad(master_key, &env, aad.as_bytes())
                {
                    let new_env =
                        crate::vault::encrypt_secret_with_aad(master_key, &plain, aad.as_bytes())?;
                    if let Ok(new_json) = serde_json::to_string(&new_env) {
                        self.conn.execute(
                            "UPDATE accounts SET credential_ref = ?2 WHERE id = ?1",
                            params![acc_id, new_json],
                        )?;
                        upgraded += 1;
                    }
                }
            }
        }
        let sess_rows: Vec<(String, String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT token_hash, user_id, oauth_token_enc FROM web_sessions WHERE oauth_token_enc IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (tok_hash, user_id, raw_tok) in sess_rows {
            if let Ok(env) = serde_json::from_str::<crate::vault::VaultEnvelope>(&raw_tok)
                && env.version < 2
            {
                let aad = format!("session_oauth:{user_id}");
                if let Ok(plain) =
                    crate::vault::decrypt_secret_with_aad(master_key, &env, aad.as_bytes())
                {
                    let new_env =
                        crate::vault::encrypt_secret_with_aad(master_key, &plain, aad.as_bytes())?;
                    if let Ok(new_json) = serde_json::to_string(&new_env) {
                        self.conn.execute(
                            "UPDATE web_sessions SET oauth_token_enc = ?2 WHERE token_hash = ?1",
                            params![tok_hash, new_json],
                        )?;
                        upgraded += 1;
                    }
                }
            }
        }
        Ok(upgraded)
    }

    pub fn load_tracker_config(&self) -> Result<TrackerConfig, CoreError> {
        self.load_tracker_config_secure(None)
    }

    pub fn load_tracker_config_secure(
        &self,
        master_key: Option<&crate::vault::MasterKey>,
    ) -> Result<TrackerConfig, CoreError> {
        let raw = match master_key {
            Some(k) => self.get_encrypted_setting("tracker_config", k)?,
            None => self.get_setting("tracker_config")?,
        };
        let Some(raw) = raw else {
            return Ok(TrackerConfig::default());
        };
        serde_json::from_str(&raw).map_err(|e| CoreError::InvalidInput(e.to_string()))
    }

    pub fn save_tracker_config(&self, cfg: &TrackerConfig) -> Result<(), CoreError> {
        self.save_tracker_config_secure(cfg, None)
    }

    pub fn save_tracker_config_secure(
        &self,
        cfg: &TrackerConfig,
        master_key: Option<&crate::vault::MasterKey>,
    ) -> Result<(), CoreError> {
        let json =
            serde_json::to_string(cfg).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        match master_key {
            Some(k) => self.set_encrypted_setting("tracker_config", &json, k),
            None => self.set_setting("tracker_config", &json),
        }
    }

    pub fn load_mailbox_oauth_settings_secure(
        &self,
        master_key: Option<&crate::vault::MasterKey>,
    ) -> Result<crate::model::MailboxOAuthSettings, CoreError> {
        let raw = match master_key {
            Some(k) => self.get_encrypted_setting("mailbox_oauth_settings", k)?,
            None => self.get_setting("mailbox_oauth_settings")?,
        };
        let Some(raw) = raw else {
            return Ok(crate::model::MailboxOAuthSettings::default());
        };
        serde_json::from_str(&raw).map_err(|e| CoreError::InvalidInput(e.to_string()))
    }

    pub fn save_mailbox_oauth_settings_secure(
        &self,
        cfg: &crate::model::MailboxOAuthSettings,
        master_key: Option<&crate::vault::MasterKey>,
    ) -> Result<(), CoreError> {
        let json =
            serde_json::to_string(cfg).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        match master_key {
            Some(k) => self.set_encrypted_setting("mailbox_oauth_settings", &json, k),
            None => self.set_setting("mailbox_oauth_settings", &json),
        }
    }

    pub fn get_tracker_cursor(&self) -> Result<i64, CoreError> {
        Ok(self
            .get_setting("tracker_cursor")?
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0))
    }

    pub fn set_tracker_cursor(&self, cursor: i64) -> Result<(), CoreError> {
        self.set_setting("tracker_cursor", &cursor.to_string())
    }

    pub fn get_auto_sync_interval_mins(&self) -> Result<u32, CoreError> {
        Ok(self
            .get_setting("auto_sync_interval_mins")?
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(5))
    }

    pub fn set_auto_sync_interval_mins(&self, mins: u32) -> Result<(), CoreError> {
        self.set_setting("auto_sync_interval_mins", &mins.to_string())
    }

    pub fn get_dark_theme(&self) -> Result<bool, CoreError> {
        Ok(self
            .get_setting("ui_dark_theme")?
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")))
    }

    pub fn set_dark_theme(&self, dark: bool) -> Result<(), CoreError> {
        self.set_setting("ui_dark_theme", if dark { "1" } else { "0" })
    }

    pub fn load_update_settings(&self) -> Result<crate::update::UpdateSettings, CoreError> {
        let Some(raw) = self.get_setting("update_settings")? else {
            return Ok(crate::update::UpdateSettings::default());
        };
        serde_json::from_str(&raw).map_err(|e| CoreError::InvalidInput(e.to_string()))
    }

    pub fn save_update_settings(
        &self,
        cfg: &crate::update::UpdateSettings,
    ) -> Result<(), CoreError> {
        let json =
            serde_json::to_string(cfg).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        self.set_setting("update_settings", &json)
    }

    pub fn list_templates(&self) -> Result<Vec<MailTemplate>, CoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, subject, html_body FROM templates ORDER BY name ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok(MailTemplate {
                id: r.get(0)?,
                name: r.get(1)?,
                subject: r.get(2)?,
                html_body: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn upsert_template(&self, tpl: &MailTemplate) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO templates (id, name, subject, html_body)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               subject = excluded.subject,
               html_body = excluded.html_body",
            params![tpl.id, tpl.name, tpl.subject, tpl.html_body],
        )?;
        Ok(())
    }

    pub fn delete_template(&self, id: &str) -> Result<(), CoreError> {
        self.conn
            .execute("DELETE FROM templates WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn upsert_track_event(&self, ev: &TrackEvent) -> Result<bool, CoreError> {
        // Bound per-track event rows so a leaked tracking token cannot grow SQLite unboundedly.
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM track_events WHERE track_id = ?1",
            params![ev.track_id],
            |r| r.get(0),
        )?;
        if count >= 1_000 {
            return Ok(false);
        }
        let changed = self.conn.execute(
            "INSERT OR IGNORE INTO track_events (id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                ev.id,
                ev.track_id,
                ev.kind.as_str(),
                ev.occurred_at,
                ev.ip,
                ev.location,
                ev.user_agent,
                ev.detail,
                i64::from(ev.is_privacy_proxy),
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn find_track_id_by_message_id(
        &self,
        message_id: &str,
    ) -> Result<Option<String>, CoreError> {
        let raw = message_id.trim();
        let bare = raw.trim_matches(['<', '>']);
        let bracketed = format!("<{bare}>");
        Ok(self
            .conn
            .query_row(
                "SELECT track_id FROM messages
                 WHERE track_id IS NOT NULL
                   AND (message_id = ?1 OR message_id = ?2 OR message_id = ?3)
                 LIMIT 1",
                params![raw, bare, bracketed],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn find_track_id_by_message_id_for_owner(
        &self,
        owner_user_id: &str,
        message_id: &str,
    ) -> Result<Option<String>, CoreError> {
        let raw = message_id.trim();
        let bare = raw.trim_matches(['<', '>']);
        let bracketed = format!("<{bare}>");
        Ok(self
            .conn
            .query_row(
                "SELECT m.track_id FROM messages m
                 JOIN accounts a ON a.id = m.account_id
                 WHERE a.owner_user_id = ?1
                   AND m.track_id IS NOT NULL
                   AND (m.message_id = ?2 OR m.message_id = ?3 OR m.message_id = ?4)
                 LIMIT 1",
                params![owner_user_id, raw, bare, bracketed],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn find_latest_track_id_for_recipient(
        &self,
        email: &str,
    ) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT track_id FROM track_records
                 WHERE LOWER(recipient_email) = LOWER(?1)
                 ORDER BY created_at DESC LIMIT 1",
                params![email.trim()],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn find_latest_track_id_for_recipient_and_owner(
        &self,
        owner_user_id: &str,
        email: &str,
    ) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT tr.track_id FROM track_records tr
                 JOIN messages m ON m.track_id = tr.track_id
                 JOIN accounts a ON a.id = m.account_id
                 WHERE a.owner_user_id = ?1
                   AND LOWER(tr.recipient_email) = LOWER(?2)
                 ORDER BY tr.created_at DESC LIMIT 1",
                params![owner_user_id, email.trim()],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn lookup_track_sent_at(&self, track_id: &str) -> Result<Option<i64>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT sent_at FROM messages WHERE track_id = ?1 ORDER BY sent_at DESC LIMIT 1",
                params![track_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn lookup_track_owner(&self, track_id: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT a.owner_user_id
                 FROM messages m
                 JOIN accounts a ON a.id = m.account_id
                 WHERE m.track_id = ?1
                 ORDER BY m.sent_at DESC LIMIT 1",
                params![track_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn count_users(&self) -> Result<i64, CoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?)
    }

    pub fn create_user(&self, user: &UserRecord) -> Result<(), CoreError> {
        let email = user
            .email
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        self.conn.execute(
            "INSERT INTO users (id, username, display_name, email, password_hash, oauth_subject, auth_provider, role, disabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                user.id,
                user.username.trim().to_ascii_lowercase(),
                user.display_name.trim(),
                email,
                user.password_hash,
                user.oauth_subject,
                user.auth_provider,
                user.role.as_str(),
                i64::from(user.disabled),
                user.created_at,
            ],
        )?;
        Ok(())
    }

    /// Atomically binds or creates a Connect OAuth user inside one transaction:
    /// 1) lookup by `oauth_subject`,
    /// 2) else bind legacy local row (`oauth_subject IS NULL`) matching lowercase `email`,
    /// 3) else create a new oauth-only user with username collision fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_oauth_user(
        &mut self,
        oauth_subject: &str,
        uid: u64,
        preferred_username: &str,
        display_name: &str,
        email: Option<&str>,
        force_admin: bool,
        allow_bootstrap_admin: bool,
        now: i64,
    ) -> Result<(UserRecord, bool), CoreError> {
        let email_norm = email
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let clean_display = {
            let d = display_name.trim();
            if d.is_empty() {
                preferred_username.trim().to_owned()
            } else {
                d.chars().take(64).collect()
            }
        };
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(mut existing) = tx
            .query_row(
                "SELECT id, username, display_name, email, password_hash, oauth_subject, auth_provider, role, disabled, created_at
                 FROM users WHERE oauth_subject = ?1",
                params![oauth_subject],
                map_user_record,
            )
            .optional()?
        {
            let next_role = if force_admin {
                UserRole::Admin
            } else {
                existing.role
            };
            let next_email = email_norm.clone().or(existing.email.clone());
            tx.execute(
                "UPDATE users SET display_name = ?2, email = ?3, role = ?4 WHERE id = ?1",
                params![existing.id, clean_display, next_email, next_role.as_str()],
            )?;
            tx.commit()?;
            existing.display_name = clean_display;
            existing.email = next_email;
            existing.role = next_role;
            return Ok((existing, false));
        }

        if let Some(ref em) = email_norm
            && let Some(mut legacy) = tx
                .query_row(
                    "SELECT id, username, display_name, email, password_hash, oauth_subject, auth_provider, role, disabled, created_at
                     FROM users
                     WHERE oauth_subject IS NULL AND disabled = 0 AND (LOWER(email) = ?1 OR (email IS NULL AND LOWER(username) = ?1))
                     LIMIT 1",
                    params![em],
                    map_user_record,
                )
                .optional()?
            && (force_admin || legacy.role != UserRole::Admin)
        {
            let next_role = if force_admin {
                UserRole::Admin
            } else {
                legacy.role
            };
            tx.execute(
                "UPDATE users
                 SET oauth_subject = ?2, auth_provider = 'oauth', password_hash = '!oauth-only!',
                     display_name = ?3, email = ?4, role = ?5
                 WHERE id = ?1",
                params![
                    legacy.id,
                    oauth_subject,
                    clean_display,
                    em,
                    next_role.as_str()
                ],
            )?;
            tx.commit()?;
            legacy.oauth_subject = Some(oauth_subject.to_owned());
            legacy.auth_provider = "oauth".into();
            legacy.password_hash = "!oauth-only!".into();
            legacy.display_name = clean_display;
            legacy.email = Some(em.clone());
            legacy.role = next_role;
            return Ok((legacy, true));
        }

        let user_count: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        let role = if force_admin || (allow_bootstrap_admin && user_count == 0) {
            UserRole::Admin
        } else {
            UserRole::Member
        };
        let base_raw = preferred_username
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .take(40)
            .collect::<String>();
        let base = if base_raw.len() >= 2 {
            base_raw
        } else {
            format!("user_{uid}")
        };
        let candidates = [
            base.clone(),
            format!("{base}_{uid}"),
            format!(
                "connect_{uid}_{}",
                &Uuid::new_v4().simple().to_string()[..6]
            ),
        ];
        let mut chosen_username = None;
        for cand in candidates {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM users WHERE username = ?1 LIMIT 1",
                    params![cand],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                chosen_username = Some(cand);
                break;
            }
        }
        let username =
            chosen_username.unwrap_or_else(|| format!("connect_{uid}_{}", Uuid::new_v4().simple()));
        let rec = UserRecord {
            id: format!("usr-{}", Uuid::new_v4().simple()),
            username,
            display_name: clean_display,
            email: email_norm,
            password_hash: "!oauth-only!".into(),
            oauth_subject: Some(oauth_subject.to_owned()),
            auth_provider: "oauth".into(),
            role,
            disabled: false,
            created_at: now,
        };
        tx.execute(
            "INSERT INTO users (id, username, display_name, email, password_hash, oauth_subject, auth_provider, role, disabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
            params![
                rec.id,
                rec.username,
                rec.display_name,
                rec.email,
                rec.password_hash,
                rec.oauth_subject,
                rec.auth_provider,
                rec.role.as_str(),
                rec.created_at,
            ],
        )?;
        tx.commit()?;
        Ok((rec, false))
    }

    pub fn claim_unowned_data_for_user(&mut self, user_id: &str) -> Result<(), CoreError> {
        let tx = self.conn.transaction()?;
        for table in [
            "accounts",
            "tags",
            "contact_groups",
            "contacts",
            "rules",
            "saved_searches",
            "signatures",
            "templates",
            "pending_ai_approvals",
            "ai_audit_logs",
        ] {
            tx.execute(
                &format!("UPDATE {table} SET owner_user_id = ?1 WHERE owner_user_id = ''"),
                params![user_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_user_role(&self, id: &str, role: UserRole) -> Result<bool, CoreError> {
        let changed = self.conn.execute(
            "UPDATE users SET role = ?2 WHERE id = ?1",
            params![id, role.as_str()],
        )?;
        Ok(changed == 1)
    }

    pub fn get_user_by_username(&self, username: &str) -> Result<Option<UserRecord>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, username, display_name, email, password_hash, oauth_subject, auth_provider, role, disabled, created_at
                 FROM users WHERE username = ?1",
                params![username.trim().to_ascii_lowercase()],
                map_user_record,
            )
            .optional()?)
    }

    pub fn get_user_by_id(&self, id: &str) -> Result<Option<UserRecord>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, username, display_name, email, password_hash, oauth_subject, auth_provider, role, disabled, created_at
                 FROM users WHERE id = ?1",
                params![id],
                map_user_record,
            )
            .optional()?)
    }

    pub fn list_users(&self) -> Result<Vec<PublicUser>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, username, display_name, email, oauth_subject, password_hash, auth_provider, role, disabled, created_at
             FROM users ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let role_s: String = r.get(7)?;
                Ok(PublicUser {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    email: r.get(3)?,
                    oauth_subject: r.get(4)?,
                    role: UserRole::from_db_str(&role_s),
                    disabled: r.get::<_, i64>(8)? != 0,
                    created_at: r.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn update_user_password(&self, id: &str, password_hash: &str) -> Result<bool, CoreError> {
        let changed = self.conn.execute(
            "UPDATE users SET password_hash = ?2 WHERE id = ?1",
            params![id, password_hash],
        )?;
        Ok(changed == 1)
    }

    pub fn set_user_disabled(&self, id: &str, disabled: bool) -> Result<bool, CoreError> {
        let changed = self.conn.execute(
            "UPDATE users SET disabled = ?2 WHERE id = ?1",
            params![id, i64::from(disabled)],
        )?;
        Ok(changed == 1)
    }

    pub fn count_active_admins(&self) -> Result<i64, CoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn delete_user(&mut self, id: &str) -> Result<bool, CoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM messages_fts WHERE msg_id IN (
                SELECT m.id FROM messages m JOIN accounts a ON a.id = m.account_id WHERE a.owner_user_id = ?1
            )",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM scheduled_sends WHERE account_id IN (SELECT id FROM accounts WHERE owner_user_id = ?1)",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM track_events WHERE track_id IN (
                SELECT m.track_id FROM messages m JOIN accounts a ON a.id = m.account_id
                WHERE a.owner_user_id = ?1 AND m.track_id IS NOT NULL
            )",
            params![id],
        )?;
        tx.execute("DELETE FROM accounts WHERE owner_user_id = ?1", params![id])?;
        for table in [
            "rules",
            "tags",
            "contacts",
            "contact_groups",
            "signatures",
            "templates",
            "saved_searches",
            "pending_ai_approvals",
            "ai_audit_logs",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE owner_user_id = ?1"),
                params![id],
            )?;
        }
        tx.execute(
            "DELETE FROM app_settings WHERE key LIKE ?1 ESCAPE '\\'",
            params![format!("user:{}:%", escape_like_pattern(id))],
        )?;
        let changed = tx.execute("DELETE FROM users WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Returns true if the user exists and is not disabled.
    pub fn is_user_active(&self, user_id: &str) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM users WHERE id = ?1 AND disabled = 0 LIMIT 1",
                params![user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    /// Returns true if the account is unowned (legacy single-user/test mode) or its owner exists and is enabled.
    pub fn is_account_owner_active(&self, account_id: &str) -> Result<bool, CoreError> {
        let Some(owner) = self.lookup_account_owner(account_id)? else {
            return Ok(false);
        };
        if owner.is_empty() {
            return Ok(true);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM users WHERE id = ?1 AND disabled = 0 LIMIT 1",
                params![owner],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn create_web_session(&self, session: &WebSession) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO web_sessions (token_hash, user_id, csrf_token, oauth_token_enc, user_agent, ip_addr, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                session.token_hash,
                session.user_id,
                session.csrf_token,
                session.oauth_token_enc,
                session.user_agent,
                session.ip_addr,
                session.created_at,
                session.expires_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_valid_web_session(
        &self,
        token_hash: &str,
        now: i64,
    ) -> Result<Option<(WebSession, PublicUser)>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT s.token_hash, s.user_id, s.csrf_token, s.oauth_token_enc, s.user_agent, s.ip_addr,
                        s.created_at, s.expires_at,
                        u.id, u.username, u.display_name, u.email, u.oauth_subject, u.role, u.disabled, u.created_at
                 FROM web_sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash = ?1 AND s.expires_at > ?2 AND u.disabled = 0",
                params![token_hash, now],
                |r| {
                    let role_s: String = r.get(13)?;
                    Ok((
                        WebSession {
                            token_hash: r.get(0)?,
                            user_id: r.get(1)?,
                            csrf_token: r.get(2)?,
                            oauth_token_enc: r.get(3)?,
                            user_agent: r.get(4)?,
                            ip_addr: r.get(5)?,
                            created_at: r.get(6)?,
                            expires_at: r.get(7)?,
                        },
                        PublicUser {
                            id: r.get(8)?,
                            username: r.get(9)?,
                            display_name: r.get(10)?,
                            email: r.get(11)?,
                            oauth_subject: r.get(12)?,
                            role: UserRole::from_db_str(&role_s),
                            disabled: r.get::<_, i64>(14)? != 0,
                            created_at: r.get(15)?,
                        },
                    ))
                },
            )
            .optional()?)
    }

    pub fn delete_web_session(&self, token_hash: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "DELETE FROM web_sessions WHERE token_hash = ?1",
            params![token_hash],
        )?;
        Ok(())
    }

    pub fn delete_user_web_sessions(&self, user_id: &str) -> Result<(), CoreError> {
        self.conn.execute(
            "DELETE FROM web_sessions WHERE user_id = ?1",
            params![user_id],
        )?;
        Ok(())
    }

    pub fn purge_expired_web_sessions(&self, now: i64) -> Result<usize, CoreError> {
        Ok(self.conn.execute(
            "DELETE FROM web_sessions WHERE expires_at <= ?1",
            params![now],
        )?)
    }

    pub fn set_account_owner(
        &self,
        account_id: &str,
        owner_user_id: &str,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE accounts SET owner_user_id = ?2 WHERE id = ?1",
            params![account_id, owner_user_id],
        )?;
        Ok(())
    }

    pub fn account_belongs_to(
        &self,
        account_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM accounts WHERE id = ?1 AND owner_user_id = ?2 LIMIT 1",
                params![account_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn folder_belongs_to(
        &self,
        folder_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE f.id = ?1 AND a.owner_user_id = ?2 LIMIT 1",
                params![folder_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn message_belongs_to(
        &self,
        message_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM messages m JOIN accounts a ON a.id = m.account_id
                 WHERE m.id = ?1 AND a.owner_user_id = ?2 LIMIT 1",
                params![message_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn attachment_belongs_to(
        &self,
        att_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM attachments att
                 JOIN messages m ON m.id = att.message_id
                 JOIN accounts a ON a.id = m.account_id
                 WHERE att.id = ?1 AND a.owner_user_id = ?2 LIMIT 1",
                params![att_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn contact_belongs_to(&self, id: &str, owner_user_id: &str) -> Result<bool, CoreError> {
        self.row_belongs_to("contacts", id, owner_user_id)
    }

    pub fn contact_group_belongs_to(
        &self,
        id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        self.row_belongs_to("contact_groups", id, owner_user_id)
    }

    pub fn tag_belongs_to(&self, id: &str, owner_user_id: &str) -> Result<bool, CoreError> {
        self.row_belongs_to("tags", id, owner_user_id)
    }

    pub fn rule_belongs_to(&self, id: &str, owner_user_id: &str) -> Result<bool, CoreError> {
        self.row_belongs_to("rules", id, owner_user_id)
    }

    pub fn signature_belongs_to(&self, id: &str, owner_user_id: &str) -> Result<bool, CoreError> {
        self.row_belongs_to("signatures", id, owner_user_id)
    }

    pub fn template_belongs_to(&self, id: &str, owner_user_id: &str) -> Result<bool, CoreError> {
        self.row_belongs_to("templates", id, owner_user_id)
    }

    pub fn saved_search_belongs_to(
        &self,
        id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        self.row_belongs_to("saved_searches", id, owner_user_id)
    }

    pub fn ai_approval_belongs_to(&self, id: &str, owner_user_id: &str) -> Result<bool, CoreError> {
        self.row_belongs_to("pending_ai_approvals", id, owner_user_id)
    }

    pub fn campaign_belongs_to(
        &self,
        campaign_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM campaigns c JOIN accounts a ON a.id = c.account_id
                 WHERE c.id = ?1 AND a.owner_user_id = ?2 LIMIT 1",
                params![campaign_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn campaign_recipient_belongs_to(
        &self,
        recipient_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM campaign_recipients r
                 JOIN campaigns c ON c.id = r.campaign_id
                 JOIN accounts a ON a.id = c.account_id
                 WHERE r.id = ?1 AND a.owner_user_id = ?2 LIMIT 1",
                params![recipient_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn scheduled_send_belongs_to(
        &self,
        sched_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM scheduled_sends s JOIN accounts a ON a.id = s.account_id
                 WHERE s.id = ?1 AND a.owner_user_id = ?2 LIMIT 1",
                params![sched_id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    fn row_belongs_to(
        &self,
        table: &str,
        id: &str,
        owner_user_id: &str,
    ) -> Result<bool, CoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE id = ?1 AND owner_user_id = ?2 LIMIT 1"),
                params![id, owner_user_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some())
    }

    pub fn lookup_account_owner(&self, account_id: &str) -> Result<Option<String>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT owner_user_id FROM accounts WHERE id = ?1",
                params![account_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn list_accounts_for_user(&self, owner_user_id: &str) -> Result<Vec<Account>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.name, a.email, a.protocol, a.enabled,
                    COALESCE(SUM(CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END), 0),
                    COUNT(m.id)
             FROM accounts a
             LEFT JOIN messages m ON m.account_id = a.id
             WHERE a.owner_user_id = ?1
             GROUP BY a.id
             ORDER BY a.created_at ASC, a.id ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], |r| {
            Ok(Account {
                id: r.get(0)?,
                name: r.get(1)?,
                email: r.get(2)?,
                protocol: r.get(3)?,
                enabled: r.get::<_, i64>(4)? != 0,
                unread_count: r.get(5)?,
                total_count: r.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn list_campaigns_for_user(&self, owner_user_id: &str) -> Result<Vec<Campaign>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.account_id, c.name, c.mode, c.status, c.mapping_json, c.created_at
             FROM campaigns c
             JOIN accounts a ON a.id = c.account_id
             WHERE a.owner_user_id = ?1
             ORDER BY c.created_at DESC, c.rowid DESC",
        )?;
        let raw_rows: Vec<(String, String, String, String, String, String, i64)> = stmt
            .query_map(params![owner_user_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(raw_rows.len());
        for (id, account_id, name, mode, status, mapping_json, created_at) in raw_rows {
            let config: CampaignConfig = serde_json::from_str(&mapping_json).unwrap_or_default();
            let stats = self.campaign_stats(&id)?;
            out.push(Campaign {
                id,
                account_id,
                name,
                mode: CampaignMode::from_str_lossy(&mode),
                status: CampaignStatus::from_str_lossy(&status),
                config,
                created_at,
                stats,
            });
        }
        Ok(out)
    }

    pub fn upsert_tag_for_user(&self, owner_user_id: &str, tag: &Tag) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO tags (id, owner_user_id, name, color)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, color = excluded.color
             WHERE tags.owner_user_id = excluded.owner_user_id",
            params![tag.id, owner_user_id, tag.name, tag.color],
        )?;
        Ok(())
    }

    pub fn list_tags_for_user(&self, owner_user_id: &str) -> Result<Vec<Tag>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, color FROM tags WHERE owner_user_id = ?1 ORDER BY name ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn list_messages_by_tag_for_user(
        &self,
        owner_user_id: &str,
        tag_id: &str,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             JOIN accounts a ON a.id = m.account_id
             JOIN message_tags mt ON mt.message_id = m.id
             WHERE a.owner_user_id = ?1 AND mt.tag_id = ?2
             ORDER BY m.sent_at DESC",
        )?;
        let items = stmt
            .query_map(params![owner_user_id, tag_id], map_summary_with_track_id)?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn upsert_saved_search_for_user(
        &self,
        owner_user_id: &str,
        ss: &SavedSearch,
    ) -> Result<(), CoreError> {
        let kind_s = match &ss.kind {
            SavedSearchKind::TodayUnread => "today_unread",
            SavedSearchKind::UnrepliedThreeDays => "unreplied_3d",
            SavedSearchKind::Custom(_) => "custom",
        };
        self.conn.execute(
            "INSERT INTO saved_searches (id, owner_user_id, name, kind, query, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, kind = excluded.kind,
                query = excluded.query, sort_order = excluded.sort_order
             WHERE saved_searches.owner_user_id = excluded.owner_user_id",
            params![
                ss.id,
                owner_user_id,
                ss.name,
                kind_s,
                ss.query,
                ss.sort_order
            ],
        )?;
        Ok(())
    }

    pub fn list_saved_searches_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<SavedSearch>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, kind, query, sort_order FROM saved_searches
             WHERE owner_user_id = ?1 ORDER BY sort_order ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], |r| {
            let kind_s: String = r.get(2)?;
            let query: String = r.get(3)?;
            let kind = match kind_s.as_str() {
                "today_unread" => SavedSearchKind::TodayUnread,
                "unreplied_3d" => SavedSearchKind::UnrepliedThreeDays,
                _ => SavedSearchKind::Custom(query.clone()),
            };
            Ok(SavedSearch {
                id: r.get(0)?,
                name: r.get(1)?,
                kind,
                query,
                sort_order: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn upsert_signature_for_user(
        &self,
        owner_user_id: &str,
        sig: &Signature,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO signatures (id, owner_user_id, account_id, name, html_body, is_default)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET account_id = excluded.account_id,
                name = excluded.name, html_body = excluded.html_body, is_default = excluded.is_default
             WHERE signatures.owner_user_id = excluded.owner_user_id",
            params![
                sig.id,
                owner_user_id,
                sig.account_id,
                sig.name,
                sig.html_body,
                i64::from(sig.is_default),
            ],
        )?;
        Ok(())
    }

    pub fn list_signatures_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<Signature>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, account_id, name, html_body, is_default FROM signatures
             WHERE owner_user_id = ?1 ORDER BY is_default DESC, name ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], map_signature_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn set_default_signature_for_user(
        &self,
        owner_user_id: &str,
        sig_id: &str,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "UPDATE signatures SET is_default = CASE WHEN id = ?2 THEN 1 ELSE 0 END
             WHERE owner_user_id = ?1",
            params![owner_user_id, sig_id],
        )?;
        Ok(())
    }

    pub fn upsert_template_for_user(
        &self,
        owner_user_id: &str,
        tpl: &MailTemplate,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO templates (id, owner_user_id, name, subject, html_body)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name,
                subject = excluded.subject, html_body = excluded.html_body
             WHERE templates.owner_user_id = excluded.owner_user_id",
            params![tpl.id, owner_user_id, tpl.name, tpl.subject, tpl.html_body],
        )?;
        Ok(())
    }

    pub fn list_templates_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<MailTemplate>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, subject, html_body FROM templates
             WHERE owner_user_id = ?1 ORDER BY name ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], |r| {
            Ok(MailTemplate {
                id: r.get(0)?,
                name: r.get(1)?,
                subject: r.get(2)?,
                html_body: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn upsert_contact_group_for_user(
        &self,
        owner_user_id: &str,
        group: &ContactGroup,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO contact_groups (id, owner_user_id, name) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name
             WHERE contact_groups.owner_user_id = excluded.owner_user_id",
            params![group.id, owner_user_id, group.name],
        )?;
        Ok(())
    }

    pub fn list_contact_groups_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<ContactGroup>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name FROM contact_groups WHERE owner_user_id = ?1 ORDER BY name ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], |r| {
            Ok(ContactGroup {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn upsert_contact_for_user(
        &self,
        owner_user_id: &str,
        c: &Contact,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO contacts (id, owner_user_id, name, email, company, group_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, email = excluded.email,
                company = excluded.company, group_id = excluded.group_id
             WHERE contacts.owner_user_id = excluded.owner_user_id",
            params![c.id, owner_user_id, c.name, c.email, c.company, c.group_id],
        )?;
        Ok(())
    }

    pub fn find_contact_by_email_for_user(
        &self,
        owner_user_id: &str,
        email: &str,
    ) -> Result<Option<Contact>, CoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, email, company, group_id FROM contacts
                 WHERE owner_user_id = ?1 AND LOWER(email) = LOWER(?2) LIMIT 1",
                params![owner_user_id, email.trim()],
                |r| {
                    Ok(Contact {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        email: r.get(2)?,
                        company: r.get(3)?,
                        group_id: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn list_contacts_for_user(
        &self,
        owner_user_id: &str,
        group_id: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<Contact>, CoreError> {
        let q_like = query
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", escape_like_pattern(&s.to_ascii_lowercase())));
        let gid = group_id.map(str::trim).filter(|s| !s.is_empty());
        let mut stmt = self.conn.prepare(
            "SELECT id, name, email, company, group_id FROM contacts
             WHERE owner_user_id = ?1
               AND (?2 IS NULL OR group_id = ?2)
               AND (?3 IS NULL OR LOWER(name) LIKE ?3 ESCAPE '\\' OR LOWER(email) LIKE ?3 ESCAPE '\\' OR LOWER(COALESCE(company,'')) LIKE ?3 ESCAPE '\\')
             ORDER BY name ASC, email ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id, gid, q_like], |r| {
            Ok(Contact {
                id: r.get(0)?,
                name: r.get(1)?,
                email: r.get(2)?,
                company: r.get(3)?,
                group_id: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_rule_raw_for_user(
        &self,
        owner_user_id: &str,
        id: &str,
        name: &str,
        account_id: Option<&str>,
        cond_json: &str,
        action_json: &str,
        enabled: bool,
        priority: i64,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO rules (id, owner_user_id, name, account_id, condition_json, action_json, enabled, priority)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, account_id = excluded.account_id,
                condition_json = excluded.condition_json, action_json = excluded.action_json,
                enabled = excluded.enabled, priority = excluded.priority
             WHERE rules.owner_user_id = excluded.owner_user_id",
            params![
                id,
                owner_user_id,
                name,
                account_id,
                cond_json,
                action_json,
                i64::from(enabled),
                priority,
            ],
        )?;
        Ok(())
    }

    pub fn list_rules_raw_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<RawRuleRow>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, account_id, condition_json, action_json, enabled, priority
             FROM rules WHERE owner_user_id = ?1 ORDER BY priority DESC, id ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get::<_, i64>(5)? != 0,
                r.get(6)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn search_messages_for_user(
        &self,
        owner_user_id: &str,
        query: &str,
        folder_id: Option<&str>,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let fts_query = build_fts_query(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages_fts f
             JOIN messages m ON m.id = f.msg_id
             JOIN accounts a ON a.id = m.account_id
             WHERE f.tokens MATCH ?1
               AND a.owner_user_id = ?2
               AND (?3 IS NULL OR m.folder_id = ?3)
             ORDER BY m.sent_at DESC
             LIMIT 200",
        )?;
        let items = stmt
            .query_map(
                params![fts_query, owner_user_id, folder_id],
                map_summary_with_track_id,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn list_saved_search_for_user(
        &self,
        owner_user_id: &str,
        kind: &SavedSearchKind,
        now_ts: i64,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let items = match kind {
            SavedSearchKind::TodayUnread => {
                let day_start = now_ts - 86_400;
                let mut stmt = self.conn.prepare(
                    "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                            m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                            m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                            m.track_id
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id
                     JOIN folders f ON f.id = m.folder_id
                     WHERE a.owner_user_id = ?1 AND f.role = 'inbox' AND m.is_read = 0 AND m.sent_at >= ?2
                     ORDER BY m.sent_at DESC",
                )?;
                stmt.query_map(params![owner_user_id, day_start], map_summary_with_track_id)?
                    .collect::<Result<Vec<_>, _>>()?
            }
            SavedSearchKind::UnrepliedThreeDays => {
                let cutoff = now_ts - 3 * 86_400;
                let mut stmt = self.conn.prepare(
                    "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                            m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                            m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                            m.track_id
                     FROM messages m
                     JOIN accounts a ON a.id = m.account_id
                     JOIN folders f ON f.id = m.folder_id
                     WHERE a.owner_user_id = ?1 AND f.role = 'inbox' AND m.sent_at >= ?2
                       AND NOT EXISTS (
                           SELECT 1 FROM messages s
                           JOIN folders sf ON sf.id = s.folder_id
                           WHERE sf.role = 'sent' AND s.account_id = m.account_id AND s.thread_id = m.thread_id
                       )
                     ORDER BY m.sent_at DESC",
                )?;
                stmt.query_map(params![owner_user_id, cutoff], map_summary_with_track_id)?
                    .collect::<Result<Vec<_>, _>>()?
            }
            SavedSearchKind::Custom(q) => {
                return self.search_messages_for_user(owner_user_id, q, None);
            }
        };
        self.hydrate_summary_rows(items)
    }

    pub fn list_flagged_messages_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             JOIN accounts a ON a.id = m.account_id
             WHERE a.owner_user_id = ?1 AND m.is_flagged = 1
             ORDER BY m.sent_at DESC",
        )?;
        let items = stmt
            .query_map(params![owner_user_id], map_summary_with_track_id)?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn list_correspondence_for_user(
        &self,
        owner_user_id: &str,
        addr: &str,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let needle = addr.trim().to_ascii_lowercase();
        let like_needle = format!("%\"{}\"%", escape_like_pattern(&needle));
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             JOIN accounts a ON a.id = m.account_id
             WHERE a.owner_user_id = ?1
               AND (LOWER(m.from_addr) = ?2 OR LOWER(m.to_addrs_json) LIKE ?3 ESCAPE '\\')
             ORDER BY m.sent_at DESC LIMIT ?4",
        )?;
        let items = stmt
            .query_map(
                params![owner_user_id, needle, like_needle, limit as i64],
                map_summary_with_track_id,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn list_thread_messages_for_user(
        &self,
        owner_user_id: &str,
        thread_id: &str,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             JOIN accounts a ON a.id = m.account_id
             WHERE a.owner_user_id = ?1 AND m.thread_id = ?2
             ORDER BY m.sent_at ASC",
        )?;
        let items = stmt
            .query_map(params![owner_user_id, thread_id], map_summary_with_track_id)?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn list_pending_scheduled_sends_for_user(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<ScheduledSend>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.account_id, s.outbox_msg_id, s.draft_json, s.enable_tracking,
                    s.send_at, s.status, s.last_error, s.created_at
             FROM scheduled_sends s
             JOIN accounts a ON a.id = s.account_id
             WHERE a.owner_user_id = ?1 AND s.status = 'pending'
             ORDER BY s.send_at ASC",
        )?;
        let rows = stmt.query_map(params![owner_user_id], map_scheduled_send_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn list_attachment_items_for_user(
        &self,
        owner_user_id: &str,
        query: Option<&str>,
    ) -> Result<Vec<AttachmentListItem>, CoreError> {
        let q_like = query
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", escape_like_pattern(&s.to_ascii_lowercase())));
        let mut stmt = self.conn.prepare(
            "SELECT att.id, att.message_id, att.filename, att.content_type, att.size_bytes,
                    att.blob_hash, att.content_id, att.is_inline,
                    m.subject, m.from_name, m.sent_at
             FROM attachments att
             JOIN messages m ON m.id = att.message_id
             JOIN accounts a ON a.id = m.account_id
             WHERE a.owner_user_id = ?1 AND att.is_inline = 0
               AND (?2 IS NULL OR LOWER(att.filename) LIKE ?2 ESCAPE '\\' OR LOWER(m.subject) LIKE ?2 ESCAPE '\\')
             ORDER BY m.sent_at DESC
             LIMIT 200",
        )?;
        let rows = stmt.query_map(params![owner_user_id, q_like], |r| {
            Ok(AttachmentListItem {
                meta: AttachmentMeta {
                    id: r.get(0)?,
                    message_id: r.get(1)?,
                    filename: r.get(2)?,
                    content_type: r.get(3)?,
                    size_bytes: r.get(4)?,
                    blob_hash: r.get(5)?,
                    content_id: r.get(6)?,
                    is_inline: r.get::<_, i64>(7)? != 0,
                },
                subject: r.get(8)?,
                from_name: r.get(9)?,
                sent_at: r.get(10)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn list_tracked_messages_for_user(
        &self,
        owner_user_id: &str,
        limit: usize,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             JOIN accounts a ON a.id = m.account_id
             WHERE a.owner_user_id = ?1 AND m.track_id IS NOT NULL
             ORDER BY m.sent_at DESC
             LIMIT ?2",
        )?;
        let items = stmt
            .query_map(
                params![owner_user_id, limit as i64],
                map_summary_with_track_id,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn list_recent_track_events_for_user(
        &self,
        owner_user_id: &str,
        limit: usize,
    ) -> Result<Vec<TrackEvent>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT e.id, e.track_id, e.kind, e.occurred_at, e.ip, e.location,
                    e.user_agent, e.detail, e.is_privacy_proxy
             FROM track_events e
             JOIN messages m ON m.track_id = e.track_id
             JOIN accounts a ON a.id = m.account_id
             WHERE a.owner_user_id = ?1
             ORDER BY e.occurred_at DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![owner_user_id, limit as i64], map_track_event_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn list_ai_approvals_for_user(
        &self,
        owner_user_id: &str,
        status_filter: Option<AiApprovalStatus>,
        limit: usize,
    ) -> Result<Vec<PendingAiApproval>, CoreError> {
        let raw_rows: Vec<(String, String, String, String, i64, Option<i64>)> = if let Some(st) =
            status_filter
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, client_name, draft_json, status, created_at, resolved_at
                 FROM pending_ai_approvals
                 WHERE owner_user_id = ?1 AND status = ?2
                 ORDER BY created_at DESC, rowid DESC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![owner_user_id, st.as_str(), limit as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, client_name, draft_json, status, created_at, resolved_at
                 FROM pending_ai_approvals
                 WHERE owner_user_id = ?1
                 ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, created_at DESC, rowid DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![owner_user_id, limit as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        raw_rows
            .into_iter()
            .map(decode_ai_approval_row)
            .collect::<Result<Vec<_>, _>>()
    }

    pub fn list_ai_audit_logs_for_user(
        &self,
        owner_user_id: &str,
        limit: usize,
    ) -> Result<Vec<AiAuditLog>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, client_name, tool_name, payload_json, result_summary, created_at
             FROM ai_audit_logs
             WHERE owner_user_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![owner_user_id, limit as i64], |r| {
            Ok(AiAuditLog {
                id: r.get(0)?,
                client_name: r.get(1)?,
                tool_name: r.get(2)?,
                payload_json: r.get(3)?,
                result_summary: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn insert_ai_audit_log_for_user(
        &self,
        owner_user_id: &str,
        log: &AiAuditLog,
    ) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO ai_audit_logs (id, owner_user_id, client_name, tool_name, payload_json, result_summary, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                log.id,
                owner_user_id,
                log.client_name,
                log.tool_name,
                log.payload_json,
                log.result_summary,
                log.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_tracked_messages(&self, limit: usize) -> Result<Vec<MessageSummary>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.account_id, m.folder_id, m.message_id, m.thread_id,
                    m.from_name, m.from_addr, m.to_addrs_json, m.subject, m.snippet,
                    m.sent_at, m.size_bytes, m.is_read, m.is_flagged, m.has_attachments,
                    m.track_id
             FROM messages m
             WHERE m.track_id IS NOT NULL
             ORDER BY m.sent_at DESC
             LIMIT ?1",
        )?;
        let items = stmt
            .query_map(params![limit as i64], map_summary_with_track_id)?
            .collect::<Result<Vec<_>, _>>()?;
        self.hydrate_summary_rows(items)
    }

    pub fn load_ai_settings(&self) -> Result<AiSettings, CoreError> {
        self.load_ai_settings_secure(None)
    }

    pub fn load_ai_settings_secure(
        &self,
        master_key: Option<&crate::vault::MasterKey>,
    ) -> Result<AiSettings, CoreError> {
        let raw = match master_key {
            Some(k) => self.get_encrypted_setting("ai_settings", k)?,
            None => self.get_setting("ai_settings")?,
        };
        let Some(raw) = raw else {
            return Ok(AiSettings::default());
        };
        serde_json::from_str(&raw).map_err(|e| CoreError::InvalidInput(e.to_string()))
    }

    pub fn save_ai_settings(&self, cfg: &AiSettings) -> Result<(), CoreError> {
        self.save_ai_settings_secure(cfg, None)
    }

    pub fn save_ai_settings_secure(
        &self,
        cfg: &AiSettings,
        master_key: Option<&crate::vault::MasterKey>,
    ) -> Result<(), CoreError> {
        let json =
            serde_json::to_string(cfg).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        match master_key {
            Some(k) => self.set_encrypted_setting("ai_settings", &json, k),
            None => self.set_setting("ai_settings", &json),
        }
    }

    pub fn insert_ai_audit_log(&self, log: &AiAuditLog) -> Result<(), CoreError> {
        self.conn.execute(
            "INSERT INTO ai_audit_logs (id, client_name, tool_name, payload_json, result_summary, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                log.id,
                log.client_name,
                log.tool_name,
                log.payload_json,
                log.result_summary,
                log.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_ai_audit_logs(&self, limit: usize) -> Result<Vec<AiAuditLog>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, client_name, tool_name, payload_json, result_summary, created_at
             FROM ai_audit_logs ORDER BY created_at DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(AiAuditLog {
                id: r.get(0)?,
                client_name: r.get(1)?,
                tool_name: r.get(2)?,
                payload_json: r.get(3)?,
                result_summary: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn create_ai_approval_for_user(
        &self,
        owner_user_id: &str,
        appr: &PendingAiApproval,
    ) -> Result<(), CoreError> {
        let payload = serde_json::json!({
            "account_id": appr.account_id,
            "draft": appr.draft,
            "reason": appr.reason,
        });
        let draft_json =
            serde_json::to_string(&payload).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO pending_ai_approvals (id, owner_user_id, client_name, draft_json, status, created_at, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                appr.id,
                owner_user_id,
                appr.client_name,
                draft_json,
                appr.status.as_str(),
                appr.created_at,
                appr.resolved_at,
            ],
        )?;
        Ok(())
    }

    pub fn create_ai_approval(&self, appr: &PendingAiApproval) -> Result<(), CoreError> {
        let payload = serde_json::json!({
            "account_id": appr.account_id,
            "draft": appr.draft,
            "reason": appr.reason,
        });
        let draft_json =
            serde_json::to_string(&payload).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO pending_ai_approvals (id, client_name, draft_json, status, created_at, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                appr.id,
                appr.client_name,
                draft_json,
                appr.status.as_str(),
                appr.created_at,
                appr.resolved_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_ai_approvals(
        &self,
        status_filter: Option<AiApprovalStatus>,
        limit: usize,
    ) -> Result<Vec<PendingAiApproval>, CoreError> {
        let raw_rows: Vec<(String, String, String, String, i64, Option<i64>)> = if let Some(st) =
            status_filter
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, client_name, draft_json, status, created_at, resolved_at
                     FROM pending_ai_approvals WHERE status = ?1
                     ORDER BY created_at DESC, rowid DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![st.as_str(), limit as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = self.conn.prepare(
                    "SELECT id, client_name, draft_json, status, created_at, resolved_at
                     FROM pending_ai_approvals
                     ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, created_at DESC, rowid DESC
                     LIMIT ?1",
                )?;
            let rows = stmt.query_map(params![limit as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        raw_rows
            .into_iter()
            .map(decode_ai_approval_row)
            .collect::<Result<Vec<_>, _>>()
    }

    pub fn get_ai_approval(&self, id: &str) -> Result<Option<PendingAiApproval>, CoreError> {
        let row: Option<(String, String, String, String, i64, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT id, client_name, draft_json, status, created_at, resolved_at
                 FROM pending_ai_approvals WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        row.map(decode_ai_approval_row).transpose()
    }

    /// Atomic state machine preventing replay/double-send:
    /// only `pending -> approved|rejected` and `approved -> sent|failed` are allowed.
    pub fn resolve_ai_approval(
        &self,
        id: &str,
        new_status: AiApprovalStatus,
        resolved_at: i64,
    ) -> Result<bool, CoreError> {
        let expected_prev = match new_status {
            AiApprovalStatus::Approved | AiApprovalStatus::Rejected => AiApprovalStatus::Pending,
            AiApprovalStatus::Sent | AiApprovalStatus::Failed => AiApprovalStatus::Approved,
            AiApprovalStatus::Pending => return Ok(false),
        };
        let changed = self.conn.execute(
            "UPDATE pending_ai_approvals
             SET status = ?2, resolved_at = ?3
             WHERE id = ?1 AND status = ?4",
            params![id, new_status.as_str(), resolved_at, expected_prev.as_str()],
        )?;
        Ok(changed == 1)
    }

    pub fn list_all_attachments(&self) -> Result<Vec<AttachmentMeta>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, message_id, filename, content_type, size_bytes, blob_hash, content_id, is_inline
             FROM attachments ORDER BY filename ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AttachmentMeta {
                id: r.get(0)?,
                message_id: r.get(1)?,
                filename: r.get(2)?,
                content_type: r.get(3)?,
                size_bytes: r.get(4)?,
                blob_hash: r.get(5)?,
                content_id: r.get(6)?,
                is_inline: r.get::<_, i64>(7)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn message_count(&self) -> Result<i64, CoreError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?)
    }

    /// Seeds realistic DreamMail-style demo data idempotently when the database is empty.
    pub fn seed_demo_data(&mut self) -> Result<bool, CoreError> {
        if self.message_count()? > 0 {
            return Ok(false);
        }
        let base_ts = 1_773_304_680i64; // 2026-03-12 08:38:00 UTC (16:38 CST)

        self.upsert_account(
            "acc-work",
            "工作邮箱",
            "ming@example.com",
            "imap",
            true,
            base_ts - 86_400,
        )?;
        self.upsert_folder(
            "fld-inbox",
            "acc-work",
            "已收邮件",
            FolderRole::Inbox,
            Some("INBOX"),
            1,
        )?;
        self.upsert_folder(
            "fld-outbox",
            "acc-work",
            "待发邮件",
            FolderRole::Outbox,
            None,
            2,
        )?;
        self.upsert_folder(
            "fld-sent",
            "acc-work",
            "已发邮件",
            FolderRole::Sent,
            Some("Sent"),
            3,
        )?;
        self.upsert_folder(
            "fld-drafts",
            "acc-work",
            "草稿",
            FolderRole::Drafts,
            Some("Drafts"),
            4,
        )?;
        self.upsert_folder(
            "fld-trash",
            "acc-work",
            "废纸篓",
            FolderRole::Trash,
            Some("Trash"),
            5,
        )?;
        self.upsert_folder(
            "fld-spam",
            "acc-work",
            "垃圾邮件",
            FolderRole::Spam,
            Some("Junk"),
            6,
        )?;
        self.upsert_folder(
            "fld-crm",
            "acc-work",
            "客户往来",
            FolderRole::Custom,
            Some("CRM"),
            7,
        )?;
        self.upsert_folder(
            "fld-docs",
            "acc-work",
            "产品资料",
            FolderRole::Custom,
            Some("Docs"),
            8,
        )?;

        let catalog_att = [AttachmentMeta {
            id: "att-1".into(),
            message_id: "msg-1".into(),
            filename: "2026春季家居照明产品目录.pdf".into(),
            content_type: "application/pdf".into(),
            size_bytes: 2_458_624,
            blob_hash: "0".repeat(64),
            content_id: None,
            is_inline: false,
        }];
        let sample_to = vec!["ming@example.com".to_owned()];

        self.insert_message(&NewMessage {
            id: "msg-1",
            account_id: "acc-work",
            folder_id: "fld-inbox",
            message_id: "<spring-invite@example.com>",
            thread_id: "thr-spring",
            in_reply_to: None,
            from_name: "沈禾",
            from_addr: "sales@example.com",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "春季选品会邀请",
            snippet: "周明，您好！诚邀您参加栖光照明春季选品会，已为您预留 3 月 19 日下午 2 点的场次。",
            text_body: "栖光照明 / SPRING\n\n周明，您好！\n\n诚邀您参加栖光照明春季选品会。我们为您预留了 3 月 19 日下午 2 点的场次，欢迎来上海展厅现场体验全新的家居照明系列。\n\n您可以先浏览产品目录，告诉我感兴趣的款式，我会提前备好样品。\n\n查看产品目录：https://example.com/catalog/2026-spring\n\n沈禾 | 栖光照明",
            html_body: Some(
                "<html><body><h1>栖光照明 · 春季选品会邀请</h1><p>周明，您好！</p><p>诚邀您参加栖光照明春季选品会。我们已为您预留专属参观场次，欢迎现场体验全新家居照明系列。</p><img src=\"https://cdn.example.com/spring-banner.png\" alt=\"春季选品会海报\"><table><tr><th>活动日期</th><th>场次时间</th><th>展厅地点</th></tr><tr><td>2026-03-18</td><td>14:00 – 17:00</td><td>上海浦东展厅 A 区</td></tr><tr><td>2026-03-19</td><td>14:00 – 16:30</td><td>上海浦东展厅 B 区</td></tr></table><blockquote>如需提前安排样品试装，请直接回复本邮件或联系沈禾。</blockquote><a href=\"https://example.com/catalog/2026-spring\">查看产品目录 →</a><p>沈禾 | 栖光照明</p></body></html>",
            ),
            raw_blob_hash: None,
            sent_at: base_ts,
            size_bytes: 3_120,
            is_read: false,
            is_flagged: true,
            track_id: Some("trk-spring-01"),
            attachments: &catalog_att,
        })?;

        self.insert_message(&NewMessage {
            id: "msg-2",
            account_id: "acc-work",
            folder_id: "fld-inbox",
            message_id: "<showroom@example.com>",
            thread_id: "thr-showroom",
            in_reply_to: None,
            from_name: "周妍",
            from_addr: "yan@example.com",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "展厅布置方案已更新",
            snippet: "最新动线图和灯具色温表已经整理完毕，麻烦今天下班前确认。",
            text_body: "周明你好，\n\n最新展厅布置方案和灯具色温报价单已经更新，请核对主展台的色温分区与样品清单。\n\n周妍",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 1_200,
            size_bytes: 1_280,
            is_read: false,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;

        self.insert_message(&NewMessage {
            id: "msg-3",
            account_id: "acc-work",
            folder_id: "fld-inbox",
            message_id: "<alex-spring@example.com>",
            thread_id: "thr-spring-en",
            in_reply_to: None,
            from_name: "Alex Chen",
            from_addr: "alex@luma.example",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "Re: Spring collection wholesale quote",
            snippet: "Thanks for sending the Luma Lighting sample list. Can we review lead times?",
            text_body: "Hi Ming,\n\nThanks for sending the Spring collection catalog. Could you share the wholesale quote and lead times for Singapore delivery?\n\nBest,\nAlex",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 3_600,
            size_bytes: 1_540,
            is_read: false,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;

        self.insert_message(&NewMessage {
            id: "msg-4",
            account_id: "acc-work",
            folder_id: "fld-inbox",
            message_id: "<samples@example.com>",
            thread_id: "thr-samples",
            in_reply_to: None,
            from_name: "许安",
            from_addr: "an@example.com",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "样品寄送安排",
            snippet: "顺丰单号已发出，预计明日上午送达上海浦东展厅。",
            text_body: "您好，三款落地灯样品已安排寄送，签收后请告知是否需要补充配件。\n\n许安",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 8_400,
            size_bytes: 980,
            is_read: true,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;

        self.insert_message(&NewMessage {
            id: "msg-5",
            account_id: "acc-work",
            folder_id: "fld-inbox",
            message_id: "<sg-visit@example.com>",
            thread_id: "thr-sg",
            in_reply_to: None,
            from_name: "李清和",
            from_addr: "qing@example.com",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "新加坡客户来访日程",
            snippet: "下周二上午客户将参观工厂产线，下午沟通经销授权方案。",
            text_body: "周明：\n\n新加坡灯具经销商团队确认下周二来访，请提前准备好新品报价与英文资料。\n\n李清和",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 14_400,
            size_bytes: 1_120,
            is_read: false,
            is_flagged: true,
            track_id: None,
            attachments: &[],
        })?;

        self.insert_message(&NewMessage {
            id: "msg-6",
            account_id: "acc-work",
            folder_id: "fld-inbox",
            message_id: "<follow-up@example.com>",
            thread_id: "thr-crm",
            in_reply_to: None,
            from_name: "陈沐",
            from_addr: "mu@example.com",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "本周客户跟进计划",
            snippet: "已汇总华东 12 家意向经销商的邮件打开与点击情况。",
            text_body: "本周有 8 位客户打开了春季邀请函，其中 4 位点击了产品目录链接，建议优先电话回访。",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 22_000,
            size_bytes: 1_040,
            is_read: true,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;

        let sent_to_sales = vec!["sales@example.com".to_owned()];
        self.insert_message(&NewMessage {
            id: "msg-7",
            account_id: "acc-work",
            folder_id: "fld-sent",
            message_id: "<re-spring-01@example.com>",
            thread_id: "thr-spring",
            in_reply_to: Some("<spring-invite@example.com>"),
            from_name: "周明",
            from_addr: "ming@example.com",
            to_addrs: &sent_to_sales,
            cc_addrs: &[],
            subject: "Re: 春季选品会邀请",
            snippet: "收到邀请，周四下午 2 点准时到场，重点想看新品系列报价。",
            text_body: "沈禾你好，\n\n周四下午 2 点可以到场，想重点看看新的吸顶灯系列和报价方案。\n\n周明",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 86_400,
            size_bytes: 890,
            is_read: true,
            is_flagged: false,
            track_id: Some("trk-spring-01"),
            attachments: &[],
        })?;

        self.insert_message(&NewMessage {
            id: "msg-8",
            account_id: "acc-work",
            folder_id: "fld-crm",
            message_id: "<prev-sales@example.com>",
            thread_id: "thr-spring",
            in_reply_to: None,
            from_name: "沈禾",
            from_addr: "sales@example.com",
            to_addrs: &sample_to,
            cc_addrs: &[],
            subject: "去年秋季展会合作回顾",
            snippet: "感谢周明总支持，附件为上季度经销返点对账单。",
            text_body: "周明总您好，感谢去年秋季展会的配合，今年春季新品将在上海首发。",
            html_body: None,
            raw_blob_hash: None,
            sent_at: base_ts - 172_800,
            size_bytes: 1_360,
            is_read: true,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        })?;

        let events = [
            TrackEvent {
                id: "ev-1".into(),
                track_id: "trk-spring-01".into(),
                kind: TrackEventKind::Sent,
                occurred_at: base_ts,
                ip: None,
                location: None,
                user_agent: None,
                detail: Some("通过工作邮箱发出".into()),
                is_privacy_proxy: false,
            },
            TrackEvent {
                id: "ev-2".into(),
                track_id: "trk-spring-01".into(),
                kind: TrackEventKind::Opened,
                occurred_at: base_ts + 840,
                ip: Some("101.88.24.16".into()),
                location: Some("上海".into()),
                user_agent: Some("Apple Mail".into()),
                detail: Some("首次打开邮件".into()),
                is_privacy_proxy: false,
            },
            TrackEvent {
                id: "ev-3".into(),
                track_id: "trk-spring-01".into(),
                kind: TrackEventKind::Clicked,
                occurred_at: base_ts + 1_020,
                ip: Some("101.88.24.16".into()),
                location: Some("上海".into()),
                user_agent: Some("Safari / macOS".into()),
                detail: Some("点击链接：查看产品目录".into()),
                is_privacy_proxy: false,
            },
            TrackEvent {
                id: "ev-4".into(),
                track_id: "trk-spring-01".into(),
                kind: TrackEventKind::Replied,
                occurred_at: base_ts + 2_040,
                ip: None,
                location: None,
                user_agent: None,
                detail: Some("周四下午可以到场，想看看新品。".into()),
                is_privacy_proxy: false,
            },
        ];
        for ev in &events {
            self.insert_track_event(ev)?;
        }

        self.upsert_tag(&Tag {
            id: "tag-vip".into(),
            name: "重点客户".into(),
            color: "#2563EB".into(),
        })?;
        self.upsert_tag(&Tag {
            id: "tag-quote".into(),
            name: "待跟进报价".into(),
            color: "#D97706".into(),
        })?;
        self.add_tag_to_message("msg-1", "tag-vip")?;
        self.add_tag_to_message("msg-3", "tag-quote")?;
        self.upsert_contact_group(&ContactGroup {
            id: "grp-1".into(),
            name: "华东经销商".into(),
        })?;
        self.upsert_contact_group(&ContactGroup {
            id: "grp-2".into(),
            name: "海外渠道".into(),
        })?;
        self.upsert_contact(&Contact {
            id: "ct-1".into(),
            name: "沈禾".into(),
            email: "sales@example.com".into(),
            company: Some("栖光照明".into()),
            group_id: Some("grp-1".into()),
        })?;
        self.upsert_contact(&Contact {
            id: "ct-2".into(),
            name: "Alex Chen".into(),
            email: "alex@luma.example".into(),
            company: Some("Luma Lighting".into()),
            group_id: Some("grp-2".into()),
        })?;
        self.upsert_contact(&Contact {
            id: "ct-3".into(),
            name: "李清和".into(),
            email: "qing@example.com".into(),
            company: Some("星海照明".into()),
            group_id: Some("grp-1".into()),
        })?;
        self.conn.execute(
            "INSERT OR IGNORE INTO contact_notes (id, contact_id, content, created_at)
             VALUES ('note-1', 'ct-1', '已确认对春季吸顶灯系列感兴趣，待准备样品。', ?1)",
            params![base_ts],
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO contact_notes (id, contact_id, content, created_at)
             VALUES ('note-2', 'ct-2', '新加坡经销商，关注交期与批发阶梯报价。', ?1)",
            params![base_ts - 3_600],
        )?;
        crate::rules::save_rule(
            self,
            &crate::rules::MailRule {
                id: "rule-vip-auto".into(),
                name: "重点客户自动打标".into(),
                account_id: Some("acc-work".into()),
                mode: crate::rules::MatchMode::Any,
                conditions: vec![
                    crate::rules::RuleCondition {
                        field: crate::rules::RuleField::From,
                        op: crate::rules::RuleOp::Contains,
                        value: "sales@example.com".into(),
                    },
                    crate::rules::RuleCondition {
                        field: crate::rules::RuleField::Subject,
                        op: crate::rules::RuleOp::Contains,
                        value: "选品会".into(),
                    },
                ],
                actions: vec![crate::rules::RuleAction::AddTag("tag-vip".into())],
                enabled: true,
                priority: 10,
            },
        )?;
        self.upsert_signature(&Signature {
            id: "sig-cn".into(),
            account_id: Some("acc-work".into()),
            name: "标准商务签名".into(),
            html_body: "<p>—<br>周明 | 栖光照明销售部<br>ming@example.com</p>".into(),
            is_default: true,
        })?;
        self.upsert_signature(&Signature {
            id: "sig-en".into(),
            account_id: Some("acc-work".into()),
            name: "简洁英文签名".into(),
            html_body: "<p>Best regards,<br>Ming Zhou | Luma Partner</p>".into(),
            is_default: false,
        })?;
        self.upsert_template(&MailTemplate {
            id: "tpl-quote".into(),
            name: "客户报价跟进模板".into(),
            subject: "关于贵司询价的阶梯报价方案".into(),
            html_body: "您好，\n\n附上针对贵司需求的阶梯报价与交期说明，请查收。如需安排样品寄送或线上对焦，请随时回复本邮件。\n\n顺祝商祺".into(),
        })?;
        self.upsert_template(&MailTemplate {
            id: "tpl-expo".into(),
            name: "展会邀约模板".into(),
            subject: "诚邀莅临 2026 春季新品选品会".into(),
            html_body: "您好，\n\n我们诚挚邀请您参加春季新品选品会，现场体验全新系列并沟通经销支持方案。期待您的回复确认参会场次！".into(),
        })?;

        let demo_camp_cfg = CampaignConfig {
            subject_template: "{邀请|邀约}：{{公司}} 2026 春季新品选品会".into(),
            html_template: "<p>{您好|你好}，{{姓名}}：</p><p>诚邀您参加栖光照明 2026 春季选品会，现场查看新品阶梯报价与样品方案。</p>".into(),
            text_template: "{您好|你好}，{{姓名}}：\n诚邀您参加栖光照明 2026 春季选品会，现场查看新品阶梯报价与样品方案。".into(),
            sender_account_ids: vec!["acc-work".into()],
            ..CampaignConfig::default()
        };
        let demo_rcpts = vec![
            NewCampaignRecipient {
                id: "camp-spring-r1".into(),
                campaign_id: "camp-spring-2026".into(),
                email: "sales@example.com".into(),
                vars: BTreeMap::from([
                    ("姓名".into(), "沈禾".into()),
                    ("公司".into(), "栖光照明".into()),
                ]),
                status: RecipientStatus::Sent,
            },
            NewCampaignRecipient {
                id: "camp-spring-r2".into(),
                campaign_id: "camp-spring-2026".into(),
                email: "alex@luma.example".into(),
                vars: BTreeMap::from([
                    ("姓名".into(), "Alex Chen".into()),
                    ("公司".into(), "Luma Lighting".into()),
                ]),
                status: RecipientStatus::Sent,
            },
            NewCampaignRecipient {
                id: "camp-spring-r3".into(),
                campaign_id: "camp-spring-2026".into(),
                email: "qing@example.com".into(),
                vars: BTreeMap::from([
                    ("姓名".into(), "李清和".into()),
                    ("公司".into(), "星海照明".into()),
                ]),
                status: RecipientStatus::Pending,
            },
        ];
        let _ = self.create_campaign(
            &Campaign {
                id: "camp-spring-2026".into(),
                account_id: "acc-work".into(),
                name: "2026 春季新品客户邀约".into(),
                mode: CampaignMode::PrecisionDispatch,
                status: CampaignStatus::Paused,
                config: demo_camp_cfg,
                created_at: base_ts - 600,
                stats: CampaignStats::default(),
            },
            &demo_rcpts,
        );
        self.mark_recipient_sent("camp-spring-r1", "acc-work", base_ts - 540)?;
        self.mark_recipient_sent("camp-spring-r2", "acc-work", base_ts - 510)?;

        let demo_appr = PendingAiApproval {
            id: "appr-demo-1".into(),
            client_name: "Codex Agent".into(),
            account_id: Some("acc-work".into()),
            draft: ComposeDraft {
                from_name: "工作邮箱".into(),
                from_addr: "ming@example.com".into(),
                to_addrs: vec![("Alex Chen".into(), "alex@luma.example".into())],
                cc_addrs: Vec::new(),
                bcc_addrs: Vec::new(),
                subject: "Re: Spring collection wholesale quote".into(),
                text_body: "Hi Alex,\n\nAttached is the tiered wholesale quotation for Singapore delivery (lead time 14 business days).\n\nBest,\nMing".into(),
                html_body: None,
                in_reply_to: Some("<alex-spring@example.com>".into()),
                attachments: Vec::new(),
            },
            reason: Some("基于客户询价邮件生成回复草稿，等待人工确认后发信".into()),
            status: AiApprovalStatus::Pending,
            created_at: base_ts - 180,
            resolved_at: None,
        };
        let _ = self.create_ai_approval(&demo_appr);
        let _ = self.insert_ai_audit_log(&AiAuditLog {
            id: "audit-demo-1".into(),
            client_name: "Codex Agent".into(),
            tool_name: "search_emails".into(),
            payload_json: r#"{"query":"wholesale quote"}"#.into(),
            result_summary: "返回 1 封匹配邮件".into(),
            created_at: base_ts - 210,
        });
        let _ = self.insert_ai_audit_log(&AiAuditLog {
            id: "audit-demo-2".into(),
            client_name: "Codex Agent".into(),
            tool_name: "submit_send_approval".into(),
            payload_json:
                r#"{"to":"alex@luma.example","subject":"Re: Spring collection wholesale quote"}"#
                    .into(),
            result_summary: "已写入待审批队列 appr-demo-1".into(),
            created_at: base_ts - 180,
        });
        Ok(true)
    }

    fn hydrate_summary_rows(
        &self,
        rows: Vec<(MessageSummary, Option<String>)>,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let msg_ids: Vec<&str> = rows.iter().map(|(m, _)| m.id.as_str()).collect();
        let mut tags_map: HashMap<String, Vec<Tag>> = HashMap::new();
        for chunk in msg_ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT mt.message_id, t.id, t.name, t.color
                 FROM tags t
                 JOIN message_tags mt ON mt.tag_id = t.id
                 WHERE mt.message_id IN ({placeholders})
                 ORDER BY t.name ASC"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mapped = stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Tag {
                        id: r.get(1)?,
                        name: r.get(2)?,
                        color: r.get(3)?,
                    },
                ))
            })?;
            for entry in mapped {
                let (mid, tag) = entry?;
                tags_map.entry(mid).or_default().push(tag);
            }
        }

        let track_ids: Vec<&str> = rows
            .iter()
            .filter_map(|(_, tid)| tid.as_deref())
            .collect();
        let mut events_map: HashMap<String, Vec<TrackEvent>> = HashMap::new();
        for chunk in track_ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy
                 FROM track_events
                 WHERE track_id IN ({placeholders})
                 ORDER BY occurred_at DESC"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mapped = stmt.query_map(
                rusqlite::params_from_iter(chunk.iter().copied()),
                map_track_event_row,
            )?;
            for entry in mapped {
                let ev = entry?;
                events_map.entry(ev.track_id.clone()).or_default().push(ev);
            }
        }

        let mut out = Vec::with_capacity(rows.len());
        for (mut item, track_id) in rows {
            if let Some(tags) = tags_map.remove(&item.id) {
                item.tags = tags;
            }
            if let Some(tid) = track_id {
                let events = events_map.get(&tid).map(Vec::as_slice).unwrap_or(&[]);
                item.track_status = compute_track_badge(events, true);
            }
            out.push(item);
        }
        Ok(out)
    }

    fn load_tags_for_message(&self, message_id: &str) -> Result<Vec<Tag>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.name, t.color
             FROM tags t
             JOIN message_tags mt ON mt.tag_id = t.id
             WHERE mt.message_id = ?1
             ORDER BY t.name ASC",
        )?;
        let rows = stmt.query_map(params![message_id], |r| {
            Ok(Tag {
                id: r.get(0)?,
                name: r.get(1)?,
                color: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }

    pub fn load_track_events(&self, track_id: &str) -> Result<Vec<TrackEvent>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy
             FROM track_events WHERE track_id = ?1 ORDER BY occurred_at DESC",
        )?;
        let rows = stmt.query_map(params![track_id], map_track_event_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(CoreError::from)
    }
}

fn map_user_record(r: &rusqlite::Row<'_>) -> rusqlite::Result<UserRecord> {
    let role_s: String = r.get(7)?;
    Ok(UserRecord {
        id: r.get(0)?,
        username: r.get(1)?,
        display_name: r.get(2)?,
        email: r.get(3)?,
        password_hash: r.get(4)?,
        oauth_subject: r.get(5)?,
        auth_provider: r.get(6)?,
        role: UserRole::from_db_str(&role_s),
        disabled: r.get::<_, i64>(8)? != 0,
        created_at: r.get(9)?,
    })
}

fn map_signature_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Signature> {
    Ok(Signature {
        id: r.get(0)?,
        account_id: r.get(1)?,
        name: r.get(2)?,
        html_body: r.get(3)?,
        is_default: r.get::<_, i64>(4)? != 0,
    })
}

fn map_summary_with_track_id(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<(MessageSummary, Option<String>)> {
    let summary = map_summary_row(r)?;
    let track_id: Option<String> = r.get(15)?;
    Ok((summary, track_id))
}

fn map_summary_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessageSummary> {
    let to_json: String = r.get(7)?;
    Ok(MessageSummary {
        id: r.get(0)?,
        account_id: r.get(1)?,
        folder_id: r.get(2)?,
        message_id: r.get(3)?,
        thread_id: r.get(4)?,
        from_name: r.get(5)?,
        from_addr: r.get(6)?,
        to_addrs: serde_json::from_str(&to_json).unwrap_or_default(),
        subject: r.get(8)?,
        snippet: r.get(9)?,
        sent_at: r.get(10)?,
        size_bytes: r.get(11)?,
        is_read: r.get::<_, i64>(12)? != 0,
        is_flagged: r.get::<_, i64>(13)? != 0,
        has_attachments: r.get::<_, i64>(14)? != 0,
        tags: Vec::new(),
        track_status: TrackStatusBadge::None,
    })
}

fn map_track_event_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackEvent> {
    let kind_str: String = r.get(2)?;
    Ok(TrackEvent {
        id: r.get(0)?,
        track_id: r.get(1)?,
        kind: TrackEventKind::from_db_str(&kind_str).unwrap_or(TrackEventKind::Sent),
        occurred_at: r.get(3)?,
        ip: r.get(4)?,
        location: r.get(5)?,
        user_agent: r.get(6)?,
        detail: r.get(7)?,
        is_privacy_proxy: r.get::<_, i64>(8)? != 0,
    })
}

fn compute_track_badge(events: &[TrackEvent], has_track_id: bool) -> TrackStatusBadge {
    if !has_track_id && events.is_empty() {
        return TrackStatusBadge::None;
    }
    let mut best = TrackStatusBadge::Sent;
    for ev in events {
        match ev.kind {
            TrackEventKind::Bounced => return TrackStatusBadge::Bounced,
            TrackEventKind::Replied => best = TrackStatusBadge::Replied,
            TrackEventKind::Clicked if !matches!(best, TrackStatusBadge::Replied) => {
                best = TrackStatusBadge::Clicked;
            }
            TrackEventKind::Opened if matches!(best, TrackStatusBadge::Sent) => {
                best = TrackStatusBadge::Opened;
            }
            _ => {}
        }
    }
    best
}

fn map_campaign_recipient(r: &rusqlite::Row<'_>) -> Result<CampaignRecipient, CoreError> {
    let vars_json: String = r.get(3)?;
    let status_s: String = r.get(4)?;
    let vars: BTreeMap<String, String> = serde_json::from_str(&vars_json).unwrap_or_default();
    Ok(CampaignRecipient {
        id: r.get(0)?,
        campaign_id: r.get(1)?,
        email: r.get(2)?,
        vars,
        status: RecipientStatus::from_str_lossy(&status_s),
        attempts: r.get::<_, i64>(5)?.max(0) as u32,
        last_error: r.get(6)?,
        sent_at: r.get(7)?,
        next_retry_at: r.get(8)?,
        assigned_account_id: r.get(9)?,
    })
}

fn decode_ai_approval_row(
    row: (String, String, String, String, i64, Option<i64>),
) -> Result<PendingAiApproval, CoreError> {
    let (id, client_name, draft_json, status_s, created_at, resolved_at) = row;
    let v: serde_json::Value =
        serde_json::from_str(&draft_json).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
    let (account_id, draft, reason) = if let Some(d) = v.get("draft") {
        let draft: ComposeDraft = serde_json::from_value(d.clone())
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        let acc = v
            .get("account_id")
            .and_then(|x| x.as_str())
            .map(str::to_owned);
        let reason = v.get("reason").and_then(|x| x.as_str()).map(str::to_owned);
        (acc, draft, reason)
    } else {
        let draft: ComposeDraft =
            serde_json::from_value(v).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        (None, draft, None)
    };
    Ok(PendingAiApproval {
        id,
        client_name,
        account_id,
        draft,
        reason,
        status: AiApprovalStatus::from_str_lossy(&status_s),
        created_at,
        resolved_at,
    })
}

fn map_scheduled_send_row(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<ScheduledSend, CoreError>> {
    let draft_json: String = r.get(3)?;
    let status_raw: String = r.get(6)?;
    let enable_tracking: i64 = r.get(4)?;
    let item = ScheduledSend {
        id: r.get(0)?,
        account_id: r.get(1)?,
        outbox_msg_id: r.get(2)?,
        draft: match serde_json::from_str::<ComposeDraft>(&draft_json) {
            Ok(d) => d,
            Err(e) => {
                return Ok(Err(CoreError::InvalidInput(format!(
                    "invalid scheduled draft json: {e}"
                ))));
            }
        },
        enable_tracking: enable_tracking != 0,
        send_at: r.get(5)?,
        status: ScheduledSendStatus::from_str_lossy(&status_raw),
        last_error: r.get(7)?,
        created_at: r.get(8)?,
    };
    Ok(Ok(item))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_idempotent_and_chinese_fts_search() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.init(false).unwrap();
        assert!(db.seed_demo_data().unwrap());
        assert!(!db.seed_demo_data().unwrap());

        assert_eq!(db.search_messages("周明", None).unwrap().len(), 5);
        assert!(db.search_messages("选品", None).unwrap().len() >= 2);
        assert!(db.search_messages("报价", None).unwrap().len() >= 2);
        // Both msg-1 ("SPRING") and msg-3 ("Spring collection") match case-insensitively.
        assert_eq!(db.search_messages("Spring", None).unwrap().len(), 2);
        assert_eq!(db.search_messages("Lighting", None).unwrap().len(), 1);
        // Punctuation/special characters must never cause an FTS5 syntax error.
        let _ = db.search_messages("re: \"Spring\" * -bad:", None).unwrap();
        assert!(db.search_messages(":::\"\"***", None).unwrap().is_empty());
    }

    #[test]
    fn saved_searches_correspondence_and_state_updates() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();
        let now_ts = 1_773_304_680i64 + 3_600;

        let today_unread = db
            .list_saved_search(&SavedSearchKind::TodayUnread, now_ts)
            .unwrap();
        assert_eq!(today_unread.len(), 4);

        let unreplied = db
            .list_saved_search(&SavedSearchKind::UnrepliedThreeDays, now_ts)
            .unwrap();
        // msg-1 belongs to thr-spring which has a sent reply msg-7.
        assert!(!unreplied.iter().any(|m| m.id == "msg-1"));
        assert!(unreplied.iter().any(|m| m.id == "msg-2"));

        let corr = db.list_correspondence("sales@example.com", 20).unwrap();
        assert_eq!(corr.len(), 3);

        let detail = db.get_message_detail("msg-1").unwrap().unwrap();
        assert_eq!(detail.summary.track_status, TrackStatusBadge::Replied);
        assert_eq!(detail.track_events.len(), 4);
        assert_eq!(detail.attachments.len(), 1);

        db.set_message_read("msg-1", true).unwrap();
        assert!(
            db.get_message_detail("msg-1")
                .unwrap()
                .unwrap()
                .summary
                .is_read
        );
        assert!(!db.toggle_message_flag("msg-1").unwrap());
        assert!(db.toggle_message_flag("msg-1").unwrap());

        db.move_message_to_trash("msg-2").unwrap();
        assert_eq!(
            db.get_message_detail("msg-2")
                .unwrap()
                .unwrap()
                .summary
                .folder_id,
            "fld-trash"
        );
    }

    #[test]
    fn account_config_sync_dedup_signatures_and_drafts() {
        use crate::model::{AccountAuthMode, AccountProtocol, TlsSecurity};

        let mut db = MailDb::open_in_memory().unwrap();
        let cfg = AccountConfig {
            protocol: AccountProtocol::Imap,
            imap_host: "127.0.0.1".into(),
            imap_port: 1143,
            imap_tls: TlsSecurity::Plain,
            pop3_host: String::new(),
            pop3_port: 0,
            pop3_tls: TlsSecurity::Plain,
            smtp_host: "127.0.0.1".into(),
            smtp_port: 1025,
            smtp_tls: TlsSecurity::Plain,
            username: "u@example.com".into(),
            auth_mode: AccountAuthMode::Password,
            keep_on_server: true,
            oauth_provider: None,
            oauth_client_id: None,
        };
        db.save_account_full(
            "acc-1",
            "主邮箱",
            "u@example.com",
            &cfg,
            Some("vault-json"),
            true,
            100,
        )
        .unwrap();
        db.ensure_default_folders("acc-1").unwrap();
        let (acc, loaded_cfg, cred) = db.get_account_full("acc-1").unwrap().unwrap();
        assert_eq!(acc.email, "u@example.com");
        assert_eq!(loaded_cfg.imap_port, 1143);
        assert_eq!(cred.as_deref(), Some("vault-json"));

        let inbox = db
            .find_folder_by_role("acc-1", FolderRole::Inbox)
            .unwrap()
            .unwrap();
        let to = vec!["u@example.com".to_owned()];
        let msg = NewMessage {
            id: "sync-1",
            account_id: "acc-1",
            folder_id: &inbox,
            message_id: "<m1@example.com>",
            thread_id: "<m1@example.com>",
            in_reply_to: None,
            from_name: "发件人",
            from_addr: "s@example.com",
            to_addrs: &to,
            cc_addrs: &[],
            subject: "同步测试",
            snippet: "你好",
            text_body: "你好",
            html_body: None,
            raw_blob_hash: None,
            sent_at: 200,
            size_bytes: 120,
            is_read: false,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        };
        assert!(db.upsert_synced_message(&msg, Some("42")).unwrap());
        let dup = NewMessage {
            id: "sync-2",
            ..msg
        };
        assert!(!db.upsert_synced_message(&dup, Some("42")).unwrap());
        assert_eq!(db.get_folder_max_remote_uid(&inbox).unwrap(), Some(42));
        assert!(db.list_folder_remote_uids(&inbox).unwrap().contains("42"));
        let rref = db.get_message_remote_ref("sync-1").unwrap().unwrap();
        assert_eq!(rref.0, "acc-1");
        assert_eq!(rref.2.as_deref(), Some("42"));

        db.upsert_signature(&Signature {
            id: "s1".into(),
            account_id: Some("acc-1".into()),
            name: "测试签名".into(),
            html_body: "<p>Sig</p>".into(),
            is_default: true,
        })
        .unwrap();
        assert_eq!(db.list_signatures(Some("acc-1")).unwrap().len(), 1);
        db.delete_signature("s1").unwrap();
        assert!(db.list_signatures(Some("acc-1")).unwrap().is_empty());

        let draft = ComposeDraft {
            from_name: "主邮箱".into(),
            from_addr: "u@example.com".into(),
            to_addrs: vec![("客户".into(), "c@example.com".into())],
            subject: "草稿主题".into(),
            text_body: "草稿正文".into(),
            ..ComposeDraft::default()
        };
        let draft_id = db.save_draft("acc-1", &draft, 300).unwrap();
        let draft_detail = db.get_message_detail(&draft_id).unwrap().unwrap();
        assert_eq!(draft_detail.summary.subject, "草稿主题");
        db.delete_message(&draft_id).unwrap();
        assert!(db.get_message_detail(&draft_id).unwrap().is_none());

        db.delete_account("acc-1").unwrap();
        assert!(db.get_account_full("acc-1").unwrap().is_none());
    }

    #[test]
    fn campaign_durable_queue_claim_recovery_and_retry() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.upsert_account("acc-1", "主邮箱", "u@example.com", "imap", true, 100)
            .unwrap();
        let camp = Campaign {
            id: "camp-t1".into(),
            account_id: "acc-1".into(),
            name: "测试群发".into(),
            mode: CampaignMode::Individual,
            status: CampaignStatus::Queued,
            config: CampaignConfig::default(),
            created_at: 200,
            stats: CampaignStats::default(),
        };
        let rcpts = vec![
            NewCampaignRecipient {
                id: "r1".into(),
                campaign_id: "camp-t1".into(),
                email: "a@example.com".into(),
                vars: BTreeMap::new(),
                status: RecipientStatus::Pending,
            },
            NewCampaignRecipient {
                id: "r2".into(),
                campaign_id: "camp-t1".into(),
                email: "b@example.com".into(),
                vars: BTreeMap::new(),
                status: RecipientStatus::Pending,
            },
        ];
        db.create_campaign(&camp, &rcpts).unwrap();
        assert!(matches!(
            db.peek_next_recipient_state("camp-t1", 200).unwrap(),
            QueueState::Ready
        ));

        let c1 = db
            .claim_next_due_recipient("camp-t1", 200)
            .unwrap()
            .unwrap();
        assert_eq!(c1.id, "r1");
        assert_eq!(c1.attempts, 1);
        assert_eq!(c1.status, RecipientStatus::Sending);

        // Simulate crash recovery of in-flight 'sending' row.
        assert_eq!(db.recover_interrupted_recipients("camp-t1").unwrap(), 1);
        let c1b = db
            .claim_next_due_recipient("camp-t1", 201)
            .unwrap()
            .unwrap();
        assert_eq!(c1b.id, "r1");
        db.mark_recipient_sent("r1", "acc-1", 202).unwrap();

        let c2 = db
            .claim_next_due_recipient("camp-t1", 203)
            .unwrap()
            .unwrap();
        assert_eq!(c2.id, "r2");
        db.mark_recipient_retry("r2", "acc-1", "421 try later", 260)
            .unwrap();
        assert!(matches!(
            db.peek_next_recipient_state("camp-t1", 210).unwrap(),
            QueueState::WaitingRetryAt(260)
        ));
        let c2_retry = db
            .claim_next_due_recipient("camp-t1", 260)
            .unwrap()
            .unwrap();
        assert_eq!(c2_retry.id, "r2");
        db.mark_recipient_failed("r2", Some("acc-1"), "550 rejected")
            .unwrap();

        let stats = db.campaign_stats("camp-t1").unwrap();
        assert_eq!(stats.sent, 1);
        assert_eq!(stats.failed, 1);

        assert_eq!(db.retry_failed_recipients("camp-t1").unwrap(), 1);
        assert!(matches!(
            db.peek_next_recipient_state("camp-t1", 261).unwrap(),
            QueueState::Ready
        ));
        assert!(matches!(
            db.list_campaign_recipients("camp-t1", 10, 0).unwrap().len(),
            2
        ));
        db.delete_campaign("camp-t1").unwrap();
        assert!(db.get_campaign("camp-t1").unwrap().is_none());
    }

    #[test]
    fn tracker_config_cursor_and_event_dedup() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();

        let cfg = TrackerConfig {
            enabled: true,
            base_url: "https://track.example.com".into(),
            api_token: "tok".into(),
            signing_secret: "sec".into(),
            self_open_grace_secs: 15,
        };
        db.save_tracker_config(&cfg).unwrap();
        assert_eq!(db.load_tracker_config().unwrap(), cfg);
        assert_eq!(db.get_tracker_cursor().unwrap(), 0);
        db.set_tracker_cursor(42).unwrap();
        assert_eq!(db.get_tracker_cursor().unwrap(), 42);

        let tid = db
            .find_track_id_by_message_id("spring-invite@example.com")
            .unwrap()
            .unwrap();
        assert_eq!(tid, "trk-spring-01");
        assert_eq!(
            db.find_latest_track_id_for_recipient("ming@example.com")
                .unwrap()
                .as_deref(),
            Some("trk-spring-01")
        );

        let ev = TrackEvent {
            id: "dedup-ev-1".into(),
            track_id: tid.clone(),
            kind: TrackEventKind::Opened,
            occurred_at: 1_773_310_000,
            ip: Some("1.1.1.1".into()),
            location: None,
            user_agent: None,
            detail: None,
            is_privacy_proxy: true,
        };
        assert!(db.upsert_track_event(&ev).unwrap());
        assert!(!db.upsert_track_event(&ev).unwrap());
        assert!(!db.list_tracked_messages(10).unwrap().is_empty());
    }

    #[test]
    fn ai_approvals_state_machine_and_audit_logs() {
        let db = MailDb::open_in_memory().unwrap();
        let cfg = AiSettings {
            mcp_http_enabled: true,
            mcp_bind_addr: "127.0.0.1:8788".into(),
            mcp_bearer_token: "tok-ai".into(),
            llm_base_url: "https://llm.example/v1".into(),
            llm_model: "gpt-4o-mini".into(),
            llm_api_key: "sk-test".into(),
        };
        db.save_ai_settings(&cfg).unwrap();
        assert_eq!(db.load_ai_settings().unwrap(), cfg);

        let appr = PendingAiApproval {
            id: "appr-1".into(),
            client_name: "TestBot".into(),
            account_id: Some("acc-1".into()),
            draft: ComposeDraft {
                to_addrs: vec![("A".into(), "a@example.com".into())],
                subject: "Hello".into(),
                text_body: "Body".into(),
                ..ComposeDraft::default()
            },
            reason: Some("test".into()),
            status: AiApprovalStatus::Pending,
            created_at: 10,
            resolved_at: None,
        };
        db.create_ai_approval(&appr).unwrap();
        // Cannot skip directly from Pending to Sent.
        assert!(
            !db.resolve_ai_approval("appr-1", AiApprovalStatus::Sent, 11)
                .unwrap()
        );
        // First approve succeeds; second approve fails (no double-send replay).
        assert!(
            db.resolve_ai_approval("appr-1", AiApprovalStatus::Approved, 12)
                .unwrap()
        );
        assert!(
            !db.resolve_ai_approval("appr-1", AiApprovalStatus::Approved, 13)
                .unwrap()
        );
        assert!(
            db.resolve_ai_approval("appr-1", AiApprovalStatus::Sent, 14)
                .unwrap()
        );
        assert_eq!(
            db.get_ai_approval("appr-1").unwrap().unwrap().status,
            AiApprovalStatus::Sent
        );

        db.insert_ai_audit_log(&AiAuditLog {
            id: "log-1".into(),
            client_name: "TestBot".into(),
            tool_name: "submit_send_approval".into(),
            payload_json: "{}".into(),
            result_summary: "ok".into(),
            created_at: 15,
        })
        .unwrap();
        assert_eq!(db.list_ai_audit_logs(10).unwrap().len(), 1);
    }

    #[test]
    fn templates_crud_and_auto_sync_interval() {
        let db = MailDb::open_in_memory().unwrap();
        assert_eq!(db.get_auto_sync_interval_mins().unwrap(), 5);
        db.set_auto_sync_interval_mins(15).unwrap();
        assert_eq!(db.get_auto_sync_interval_mins().unwrap(), 15);

        db.upsert_template(&MailTemplate {
            id: "t-1".into(),
            name: "询价回复".into(),
            subject: "Re: 报价".into(),
            html_body: "您好，这是报价正文。".into(),
        })
        .unwrap();
        assert_eq!(db.list_templates().unwrap().len(), 1);
        db.delete_template("t-1").unwrap();
        assert!(db.list_templates().unwrap().is_empty());
    }

    #[test]
    fn scheduled_send_outbox_lifecycle_and_folder_hygiene() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();

        let draft = ComposeDraft {
            from_name: "工作邮箱".into(),
            from_addr: "ming@example.com".into(),
            to_addrs: vec![("沈禾".into(), "sales@example.com".into())],
            cc_addrs: Vec::new(),
            bcc_addrs: vec![("审计".into(), "audit@example.com".into())],
            subject: "定时发送报价".into(),
            text_body: "请在明早查收。".into(),
            html_body: None,
            in_reply_to: None,
            attachments: Vec::new(),
        };
        let (sched_id, outbox_msg_id) = db
            .enqueue_scheduled_send("acc-work", &draft, true, 1_000, 900)
            .unwrap();
        assert!(
            db.find_scheduled_by_outbox_msg(&outbox_msg_id)
                .unwrap()
                .is_some()
        );
        assert!(db.claim_due_scheduled_sends(950).unwrap().is_empty());

        // Atomic claim prevents double-dispatch.
        let claimed = db.claim_due_scheduled_sends(1_000).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, sched_id);
        assert_eq!(claimed[0].draft.bcc_addrs.len(), 1);
        assert!(db.claim_due_scheduled_sends(1_000).unwrap().is_empty());

        db.complete_scheduled_send(&sched_id, &outbox_msg_id, true, None)
            .unwrap();
        assert!(db.get_message_detail(&outbox_msg_id).unwrap().is_none());

        // Cancel flow removes pending row and Outbox message.
        let (sched2, outbox2) = db
            .enqueue_scheduled_send("acc-work", &draft, false, 2_000, 900)
            .unwrap();
        assert!(db.cancel_scheduled_send(&sched2).unwrap());
        assert!(!db.cancel_scheduled_send(&sched2).unwrap());
        assert!(db.get_message_detail(&outbox2).unwrap().is_none());

        // Mark all read, empty trash, and safe custom folder deletion.
        assert!(db.mark_folder_all_read("fld-inbox").unwrap() > 0);
        assert_eq!(
            db.count_messages_in_folder("fld-inbox", MessageFilter::Unread)
                .unwrap(),
            0
        );

        let before_inbox = db
            .count_messages_in_folder("fld-inbox", MessageFilter::All)
            .unwrap();
        db.upsert_folder(
            "fld-temp",
            "acc-work",
            "临时归档",
            FolderRole::Custom,
            None,
            99,
        )
        .unwrap();
        db.move_message_to_folder("msg-1", "fld-temp").unwrap();
        assert!(db.delete_custom_folder("fld-temp").unwrap());
        assert_eq!(
            db.count_messages_in_folder("fld-inbox", MessageFilter::All)
                .unwrap(),
            before_inbox
        );
        assert!(!db.delete_custom_folder("fld-inbox").unwrap());

        db.move_message_to_trash("msg-1").unwrap();
        assert_eq!(db.empty_trash("acc-work").unwrap(), 1);
        assert_eq!(
            db.count_messages_in_folder("fld-trash", MessageFilter::All)
                .unwrap(),
            0
        );
    }

    #[test]
    fn thread_flagged_pending_scheduled_and_default_signature() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();

        let thread = db.list_thread_messages("thr-spring").unwrap();
        assert_eq!(thread.len(), 3);
        assert!(thread[0].sent_at <= thread[1].sent_at && thread[1].sent_at <= thread[2].sent_at);

        let flagged = db.list_flagged_messages().unwrap();
        assert!(!flagged.is_empty());
        assert!(flagged.iter().all(|m| m.is_flagged));

        let draft = ComposeDraft {
            from_name: "工作邮箱".into(),
            from_addr: "ming@example.com".into(),
            to_addrs: vec![("客户".into(), "c@example.com".into())],
            ..ComposeDraft::default()
        };
        let (sid, _) = db
            .enqueue_scheduled_send("acc-work", &draft, false, 9999, 100)
            .unwrap();
        let pending = db.list_pending_scheduled_sends().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, sid);

        db.set_default_signature("sig-en").unwrap();
        let sigs = db.list_signatures(None).unwrap();
        assert_eq!(sigs.iter().filter(|s| s.is_default).count(), 1);
        assert!(sigs.iter().any(|s| s.id == "sig-en" && s.is_default));
    }

    #[test]
    fn sql_paginated_threads_and_dark_theme_setting() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();

        assert!(!db.get_dark_theme().unwrap());
        db.set_dark_theme(true).unwrap();
        assert!(db.get_dark_theme().unwrap());

        // Move a second message of thr-spring into Inbox to test SQL thread grouping & count.
        let thr_msgs = db.list_thread_messages("thr-spring").unwrap();
        assert_eq!(thr_msgs.len(), 3);
        let msg_in_other = thr_msgs
            .iter()
            .find(|m| m.folder_id != "fld-inbox")
            .unwrap();
        db.move_message_to_folder(&msg_in_other.id, "fld-inbox")
            .unwrap();

        let flat_total = db
            .count_messages_in_folder("fld-inbox", MessageFilter::All)
            .unwrap();
        let thread_total = db
            .count_threads_in_folder("fld-inbox", MessageFilter::All)
            .unwrap();
        assert_eq!(thread_total, flat_total - 1);

        let page = db
            .list_threads_in_folder_page(
                "fld-inbox",
                MessageFilter::All,
                MessageSort::DateDesc,
                20,
                0,
            )
            .unwrap();
        assert_eq!(page.len(), thread_total);
        let (_, cnt) = page
            .iter()
            .find(|(m, _)| m.thread_id == "thr-spring")
            .unwrap();
        assert_eq!(*cnt, 2);

        let page_off1 = db
            .list_threads_in_folder_page(
                "fld-inbox",
                MessageFilter::All,
                MessageSort::DateDesc,
                2,
                1,
            )
            .unwrap();
        assert_eq!(page_off1.len(), 2);
        assert_eq!(page_off1[0].0.id, page[1].0.id);

        let page_asc = db
            .list_threads_in_folder_page(
                "fld-inbox",
                MessageFilter::All,
                MessageSort::DateAsc,
                20,
                0,
            )
            .unwrap();
        assert_eq!(page_asc.len(), thread_total);
        assert!(page_asc[0].0.sent_at <= page_asc[thread_total - 1].0.sent_at);

        let page_sz = db
            .list_threads_in_folder_page(
                "fld-inbox",
                MessageFilter::All,
                MessageSort::SizeDesc,
                20,
                0,
            )
            .unwrap();
        assert_eq!(page_sz.len(), thread_total);
        assert!(page_sz[0].0.size_bytes >= page_sz[thread_total - 1].0.size_bytes);
    }

    #[test]
    fn users_and_web_sessions_atomic_bootstrap() {
        let mut db = MailDb::open_in_memory().unwrap();
        assert_eq!(db.count_users().unwrap(), 0);
        let admin = UserRecord {
            id: "u-admin".into(),
            username: "Admin".into(),
            display_name: "管理员".into(),
            email: Some("admin@example.com".into()),
            password_hash: "hash-1".into(),
            oauth_subject: None,
            auth_provider: "local".into(),
            role: UserRole::Admin,
            disabled: false,
            created_at: 100,
        };
        db.create_user(&admin).unwrap();
        assert_eq!(
            db.get_user_by_username("admin").unwrap().unwrap().id,
            "u-admin"
        );
        assert_eq!(db.count_active_admins().unwrap(), 1);

        let member = UserRecord {
            id: "u-mem".into(),
            username: "alice".into(),
            display_name: "Alice".into(),
            email: Some("alice@example.com".into()),
            password_hash: "hash-2".into(),
            oauth_subject: None,
            auth_provider: "local".into(),
            role: UserRole::Member,
            disabled: false,
            created_at: 101,
        };
        db.create_user(&member).unwrap();
        assert_eq!(db.list_users().unwrap().len(), 2);

        let sess = WebSession {
            token_hash: "tok-hash".into(),
            user_id: "u-mem".into(),
            csrf_token: "csrf-1".into(),
            oauth_token_enc: None,
            user_agent: Some("UA".into()),
            ip_addr: Some("127.0.0.1".into()),
            created_at: 100,
            expires_at: 500,
        };
        db.create_web_session(&sess).unwrap();
        assert!(db.get_valid_web_session("tok-hash", 200).unwrap().is_some());
        assert!(db.get_valid_web_session("tok-hash", 600).unwrap().is_none());
        db.set_user_disabled("u-mem", true).unwrap();
        assert!(db.get_valid_web_session("tok-hash", 200).unwrap().is_none());
        assert_eq!(db.purge_expired_web_sessions(600).unwrap(), 1);
        assert!(db.delete_user("u-mem").unwrap());
    }

    #[test]
    fn oauth_user_migration_collision_and_multi_user_isolation() {
        let mut db = MailDb::open_in_memory().unwrap();
        // Legacy local user bound by lowercase email.
        let legacy = UserRecord {
            id: "u-legacy".into(),
            username: "ming".into(),
            display_name: "Old Ming".into(),
            email: Some("Ming@Example.com".into()),
            password_hash: "old-hash".into(),
            oauth_subject: None,
            auth_provider: "local".into(),
            role: UserRole::Admin,
            disabled: false,
            created_at: 10,
        };
        db.create_user(&legacy).unwrap();
        db.upsert_account("acc-old", "旧邮箱", "ming@example.com", "imap", true, 10)
            .unwrap();

        // Unverified email cannot take over a legacy admin unless force_admin=true.
        let (non_admin_collision, mig_collision) = db
            .upsert_oauth_user(
                "user:999",
                999,
                "spoof",
                "Spoof",
                Some("ming@example.com"),
                false,
                false,
                15,
            )
            .unwrap();
        assert!(!mig_collision);
        assert_ne!(non_admin_collision.id, "u-legacy");
        assert_eq!(non_admin_collision.role, UserRole::Member);

        let (bound, migrated) = db
            .upsert_oauth_user(
                "user:101",
                101,
                "ming",
                "周明",
                Some("ming@example.com"),
                true,
                false,
                20,
            )
            .unwrap();
        assert!(migrated);
        assert_eq!(bound.id, "u-legacy");
        assert_eq!(bound.oauth_subject.as_deref(), Some("user:101"));
        assert_eq!(bound.password_hash, "!oauth-only!");
        db.claim_unowned_data_for_user(&bound.id).unwrap();
        assert!(db.account_belongs_to("acc-old", "u-legacy").unwrap());

        // Repeat login hits same record without migration.
        let (again, mig2) = db
            .upsert_oauth_user(
                "user:101",
                101,
                "ming",
                "周明新",
                Some("ming@example.com"),
                false,
                false,
                30,
            )
            .unwrap();
        assert!(!mig2);
        assert_eq!(again.id, "u-legacy");
        assert_eq!(again.display_name, "周明新");

        // Second user with colliding preferred username gets fallback username.
        let (u2, mig3) = db
            .upsert_oauth_user(
                "user:202",
                202,
                "ming",
                "另一位明",
                Some("other@example.com"),
                false,
                false,
                40,
            )
            .unwrap();
        assert!(!mig3);
        assert_ne!(u2.id, "u-legacy");
        assert_eq!(u2.username, "ming_202");
        assert_eq!(u2.role, UserRole::Member);

        // Both users can create identically named tags/contacts independently.
        db.upsert_tag_for_user(
            "u-legacy",
            &Tag {
                id: "t-a".into(),
                name: "VIP".into(),
                color: "#111".into(),
            },
        )
        .unwrap();
        db.upsert_tag_for_user(
            &u2.id,
            &Tag {
                id: "t-b".into(),
                name: "VIP".into(),
                color: "#222".into(),
            },
        )
        .unwrap();
        assert_eq!(db.list_tags_for_user("u-legacy").unwrap().len(), 1);
        assert_eq!(db.list_tags_for_user(&u2.id).unwrap().len(), 1);
        assert!(!db.tag_belongs_to("t-a", &u2.id).unwrap());
        assert!(!db.account_belongs_to("acc-old", &u2.id).unwrap());
        assert!(db.list_accounts_for_user(&u2.id).unwrap().is_empty());
    }

    #[test]
    fn open_fast_and_batch_hydrate_tags_and_tracking() {
        let dir = std::env::temp_dir().join(format!("rustmail-fast-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");

        {
            let mut db = MailDb::open(&db_path).unwrap();
            db.upsert_account("acc-1", "Test", "t@example.com", "imap", true, 1_700_000_000)
                .unwrap();
            db.upsert_folder("fld-1", "acc-1", "收件箱", FolderRole::Inbox, Some("INBOX"), 1)
                .unwrap();
            db.upsert_tag(&Tag {
                id: "tag-a".into(),
                name: "重要".into(),
                color: "#2563eb".into(),
            })
            .unwrap();
            db.upsert_tag(&Tag {
                id: "tag-b".into(),
                name: "待办".into(),
                color: "#f59e0b".into(),
            })
            .unwrap();
            for (idx, tid) in [("1", Some("trk-1")), ("2", None)] {
                let id = format!("msg-{idx}");
                db.insert_message(&NewMessage {
                    id: &id,
                    account_id: "acc-1",
                    folder_id: "fld-1",
                    message_id: &format!("<{id}@example.com>"),
                    thread_id: &format!("thr-{idx}"),
                    in_reply_to: None,
                    from_name: "Alice",
                    from_addr: "alice@example.com",
                    to_addrs: &["t@example.com".into()],
                    cc_addrs: &[],
                    subject: &format!("Subj {idx}"),
                    snippet: "hi",
                    text_body: "hi",
                    html_body: None,
                    raw_blob_hash: None,
                    sent_at: 1_700_000_000 + idx.parse::<i64>().unwrap(),
                    size_bytes: 120,
                    is_read: false,
                    is_flagged: false,
                    track_id: tid,
                    attachments: &[],
                })
                .unwrap();
            }
            db.add_tag_to_message("msg-1", "tag-a").unwrap();
            db.add_tag_to_message("msg-1", "tag-b").unwrap();
            db.add_tag_to_message("msg-2", "tag-b").unwrap();
            db.insert_track_event(&TrackEvent {
                id: "ev-1".into(),
                track_id: "trk-1".into(),
                kind: TrackEventKind::Opened,
                occurred_at: 1_700_000_100,
                ip: Some("1.2.3.4".into()),
                location: None,
                user_agent: None,
                detail: None,
                is_privacy_proxy: false,
            })
            .unwrap();
        }

        let fast = MailDb::open_fast(&db_path).unwrap();
        let page = fast
            .list_messages_in_folder_page("fld-1", MessageFilter::All, MessageSort::DateDesc, 50, 0)
            .unwrap();
        assert_eq!(page.len(), 2);
        let m1 = page.iter().find(|m| m.id == "msg-1").unwrap();
        let m2 = page.iter().find(|m| m.id == "msg-2").unwrap();
        assert_eq!(m1.tags.len(), 2);
        assert_eq!(m1.track_status, TrackStatusBadge::Opened);
        assert_eq!(m2.tags.len(), 1);
        assert_eq!(m2.tags[0].id, "tag-b");
        assert_eq!(m2.track_status, TrackStatusBadge::None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
