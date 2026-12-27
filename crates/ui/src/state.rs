use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rune::{Mark, TextEdit};
use rustmail_ai::assistant::{AiAssistKind, offline_assist};
use rustmail_core::backup::{
    PortableKeyInclusion, create_backup_zip, create_portable_bundle_zip, restore_backup_zip,
};
use rustmail_core::blob::BlobStore;
use rustmail_core::campaign::{
    AccountPoolScheduler, AcquireOutcome, Campaign, CampaignConfig, CampaignMode,
    CampaignRecipient, CampaignStats, CampaignStatus, RateLimitConfig, RenderedCampaignMail,
    TabularDataset, auto_detect_email_column, build_campaign_recipients, dataset_from_contacts,
    load_tabular_file, parse_recipient_lines, render_recipient_preview,
};
use rustmail_core::db::{MailDb, NewMessage};
use rustmail_core::html::sanitize_email_html;
use rustmail_core::io_port::{
    export_contacts_csv, export_folder_to_mbox, import_contacts_csv, import_eml_file,
    import_mbox_file,
};
use rustmail_core::ipc::{CoreEvent, MessageFilter, MessageSort, UiCommand};
use rustmail_core::model::{
    Account, AccountAuthMode, AccountConfig, AccountProtocol, AccountSecret, ComposeDraft, Contact,
    ContactGroup, ContactNote, DraftAttachment, Folder, FolderRole, MessageDetail, MessageSummary,
    SavedSearch, SavedSearchKind, Signature, Tag, TlsSecurity,
};
use rustmail_core::model::{
    AiApprovalStatus, AiAuditLog, AiSettings, MailTemplate, PendingAiApproval,
};
use rustmail_core::rules::{
    MailRule, MatchMode, RuleAction, RuleCondition, RuleField, RuleOp, list_rules,
    run_rules_on_folder, save_rule,
};
use rustmail_core::storage::{
    AppPaths, KeyStoreMode, MasterKeyLoadState, disable_master_password, enable_master_password,
    load_platform_master_key, unlock_with_master_password,
};
use rustmail_proto::{AuthKind, ProviderPreset, TlsMode, match_preset_for_email, preset_by_id};
use rustmail_tracking::TrackerConfig;
use uuid::Uuid;

use crate::worker::WorkerHandle;

/// Fixed reference clock aligned with the seeded demo messages (2026-03-12 09:38 UTC).
pub const DEMO_NOW_TS: i64 = 1_773_304_680 + 3_600;
pub const LIST_PAGE_SIZE: usize = 100;
const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
type CidAssetMap = HashMap<String, (String, Vec<u8>)>;
type L2DocumentParts = (String, rustmail_core::html::SanitizedHtml, CidAssetMap);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailModule {
    Mail,
    Todo,
    Contacts,
    Campaigns,
    Tracking,
    Ai,
    Attachments,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarSelection {
    SavedSearch(SavedSearchKind),
    Folder(String),
    Tag(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabKind {
    Mailbox,
    Compose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabItem {
    pub id: String,
    pub title: String,
    pub kind: TabKind,
    pub closable: bool,
}

pub struct AppState {
    pub db: MailDb,
    pub worker: WorkerHandle,
    pub persistent_mode: bool,
    pub master_key: Option<rustmail_core::vault::MasterKey>,
    pub key_store_mode: KeyStoreMode,
    pub vault_locked: bool,
    pub vault_unlock_password: rune::TextEdit,
    pub vault_new_password: rune::TextEdit,
    pub auto_sync_mins: rune::TextEdit,
    pub update_settings: rustmail_core::update::UpdateSettings,
    pub update_feed_input: rune::TextEdit,
    pub update_pubkey_input: rune::TextEdit,
    pub update_checking: bool,
    pub update_downloading: bool,
    pub update_available: Option<rustmail_core::update::UpdateReleaseInfo>,
    pub update_status_text: Option<String>,
    pub templates: Vec<MailTemplate>,
    pub template_name_input: rune::TextEdit,
    pub compose_account_id: Option<String>,
    pub list_page_offset: usize,
    pub data_dir_display: String,
    pub is_portable_storage: bool,
    pub storage_paths: Option<AppPaths>,
    pub dark: bool,
    pub active_rail: RailModule,
    pub tabs: Vec<TabItem>,
    pub active_tab_id: String,
    pub split_left_ratio: f32,
    pub split_mid_ratio: f32,
    pub accounts: Vec<Account>,
    pub folders_by_account: HashMap<String, Vec<Folder>>,
    pub expanded_accounts: HashSet<String>,
    pub selection: SidebarSelection,
    pub filter: MessageFilter,
    pub sort: MessageSort,
    pub checked_msg_ids: HashSet<String>,
    pub new_folder_name: rune::TextEdit,
    pub show_move_picker: bool,
    pub thread_mode: bool,
    pub thread_messages: Vec<MessageSummary>,
    pub search_edit: TextEdit,
    pub selected_msg_id: Option<String>,
    pub selected_detail: Option<MessageDetail>,
    pub show_remote_images: bool,
    pub show_tracking: bool,
    pub show_correspondence: bool,
    pub show_raw_view: bool,
    pub show_l2_embedded: bool,
    pub l2_host: crate::l2_webview::L2WebViewHost,
    pub correspondence: Vec<MessageSummary>,
    // Account configuration dialog state.
    pub account_dialog_open: bool,
    pub acct_name: TextEdit,
    pub acct_email: TextEdit,
    pub acct_password: TextEdit,
    pub acct_protocol: AccountProtocol,
    pub acct_auth_mode: AccountAuthMode,
    pub acct_oauth_provider: String,
    pub acct_editing_id: Option<String>,
    pub acct_oauth_client_id: rune::TextEdit,
    pub acct_oauth_client_secret: rune::TextEdit,
    pub acct_oauth_access_token: Option<String>,
    pub acct_oauth_refresh_token: Option<String>,
    pub acct_oauth_expires_at: Option<i64>,
    pub pending_open_url: Option<String>,
    pub acct_in_host: TextEdit,
    pub acct_in_port: TextEdit,
    pub acct_smtp_host: TextEdit,
    pub acct_smtp_port: TextEdit,
    pub acct_tls: TlsSecurity,
    pub acct_preset_hint: Option<String>,
    pub acct_test_status: Option<(bool, String)>,
    pub acct_busy: bool,
    pub acct_wizard_step: u8,
    pub acct_selected_provider: Option<String>,
    // Rich compose state.
    pub compose_to: TextEdit,
    pub compose_cc: TextEdit,
    pub compose_bcc: TextEdit,
    pub compose_schedule_mins: rune::TextEdit,
    pub compose_subject: TextEdit,
    pub compose_body: TextEdit,
    pub compose_in_reply_to: Option<String>,
    pub compose_html_mode: bool,
    pub compose_attach_path: TextEdit,
    pub compose_attachments: Vec<DraftAttachment>,
    pub compose_tracking: bool,
    pub signatures: Vec<Signature>,
    pub selected_sig_id: Option<String>,
    pub next_compose_num: usize,
    pub syncing: bool,
    pub status_notice: Option<String>,
    // M4: Campaigns studio.
    pub campaigns: Vec<Campaign>,
    pub selected_campaign_id: Option<String>,
    pub campaign_recipients_view: Vec<CampaignRecipient>,
    pub campaign_name: rune::TextEdit,
    pub campaign_mode: CampaignMode,
    pub campaign_subject: rune::TextEdit,
    pub campaign_body: rune::TextEdit,
    pub campaign_data_path: rune::TextEdit,
    pub campaign_manual_recipients: rune::TextEdit,
    pub campaign_loaded_dataset: TabularDataset,
    pub campaign_email_col: Option<String>,
    pub campaign_attach_col: Option<String>,
    pub campaign_preview_idx: usize,
    pub campaign_rate_per_min: rune::TextEdit,
    pub campaign_daily_quota: rune::TextEdit,
    pub campaign_multi_account: bool,
    pub campaign_running_id: Option<String>,
    // M5: Email tracking config.
    pub tracker_enabled: bool,
    pub tracker_base_url: rune::TextEdit,
    pub tracker_api_token: rune::TextEdit,
    pub tracker_secret: rune::TextEdit,
    pub tracker_grace_secs: rune::TextEdit,
    // M6: External AI (MCP) & built-in assistant.
    pub ai_approvals: Vec<PendingAiApproval>,
    pub ai_audit_logs: Vec<AiAuditLog>,
    pub mcp_http_enabled: bool,
    pub mcp_http_running: bool,
    pub mcp_bind_addr: rune::TextEdit,
    pub mcp_bearer_token: rune::TextEdit,
    pub llm_base_url: rune::TextEdit,
    pub llm_model: rune::TextEdit,
    pub llm_api_key: rune::TextEdit,
    pub ai_assist_output: String,
    pub ai_assist_model: String,
    pub ai_assist_busy: bool,
    // M3: Tags, saved searches, rules, CRM, I/O & backup.
    pub tags: Vec<Tag>,
    pub saved_searches: Vec<SavedSearch>,
    pub rules: Vec<MailRule>,
    pub contacts: Vec<Contact>,
    pub contact_groups: Vec<ContactGroup>,
    pub selected_contact_id: Option<String>,
    pub contact_notes: Vec<ContactNote>,
    pub contact_correspondence: Vec<MessageSummary>,
    pub crm_search: TextEdit,
    pub crm_group_filter: Option<String>,
    pub crm_editing_contact_id: Option<String>,
    pub rule_action_kind: usize,
    pub new_contact_name: TextEdit,
    pub new_contact_email: TextEdit,
    pub new_contact_company: TextEdit,
    pub new_contact_group: TextEdit,
    pub new_contact_note: TextEdit,
    pub crm_csv_path: TextEdit,
    pub attach_search: TextEdit,
    pub attach_export_dir: TextEdit,
    pub rule_name: TextEdit,
    pub rule_keyword: TextEdit,
    pub io_file_path: TextEdit,
    pub backup_zip_path: TextEdit,
    pub sig_new_name: rune::TextEdit,
    pub sig_new_body: rune::TextEdit,
    pub tag_new_name: rune::TextEdit,
    pub window_normal_size: (f32, f32),
    pub window_last_saved: Option<(u32, u32, bool)>,
    pub window_initial_fit_checked: bool,
}

impl AppState {
    pub fn open_persistent() -> Self {
        let paths = match AppPaths::resolve() {
            Ok(p) => p,
            Err(err) => {
                let mut demo = Self::new_demo();
                demo.status_notice = Some(format!("持久化目录不可用，已进入演示模式：{err}"));
                return demo;
            }
        };
        let db = match MailDb::open(&paths.db_path) {
            Ok(db) => db,
            Err(err) => {
                let mut demo = Self::new_demo();
                demo.status_notice = Some(format!("数据库打开失败，已进入演示模式：{err}"));
                return demo;
            }
        };
        let (worker, master_key, key_store_mode, vault_locked) =
            match load_platform_master_key(&paths) {
                Ok(MasterKeyLoadState::Unlocked { key, mode }) => {
                    let wk = WorkerHandle::spawn(paths.clone(), *key.as_bytes());
                    (wk, Some(key), mode, false)
                }
                Ok(MasterKeyLoadState::LockedByPassword) => (
                    WorkerHandle::disabled(),
                    None,
                    KeyStoreMode::ManualMasterPassword,
                    true,
                ),
                Err(err) => {
                    let mut s = Self::from_db(
                        db,
                        WorkerHandle::disabled(),
                        true,
                        None,
                        KeyStoreMode::LocalFile0600,
                        false,
                        paths.data_dir.display().to_string(),
                        Some(paths),
                    );
                    s.status_notice = Some(format!("密钥库初始化失败：{err}"));
                    return s;
                }
            };
        Self::from_db(
            db,
            worker,
            true,
            master_key,
            key_store_mode,
            vault_locked,
            paths.data_dir.display().to_string(),
            Some(paths),
        )
    }

    pub fn new_demo() -> Self {
        let mut db = MailDb::open_in_memory().expect("in-memory sqlite must initialize");
        db.seed_demo_data().expect("demo seed must succeed");
        let mut s = Self::from_db(
            db,
            WorkerHandle::disabled(),
            false,
            None,
            KeyStoreMode::LocalFile0600,
            false,
            "内存演示模式".into(),
            None,
        );
        s.select_message_without_marking("msg-1");
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn from_db(
        db: MailDb,
        worker: WorkerHandle,
        persistent_mode: bool,
        master_key: Option<rustmail_core::vault::MasterKey>,
        key_store_mode: KeyStoreMode,
        vault_locked: bool,
        data_dir_display: String,
        storage_paths: Option<AppPaths>,
    ) -> Self {
        let mut state = Self {
            db,
            worker,
            persistent_mode,
            master_key,
            key_store_mode,
            vault_locked,
            vault_unlock_password: rune::TextEdit::new("").secure(),
            vault_new_password: rune::TextEdit::new("").secure(),
            auto_sync_mins: rune::TextEdit::new("5"),
            update_settings: rustmail_core::update::UpdateSettings::default(),
            update_feed_input: rune::TextEdit::new(rustmail_core::update::DEFAULT_UPDATE_FEED_URL),
            update_pubkey_input: rune::TextEdit::new(""),
            update_checking: false,
            update_downloading: false,
            update_available: None,
            update_status_text: None,
            templates: Vec::new(),
            template_name_input: rune::TextEdit::new(""),
            compose_account_id: None,
            list_page_offset: 0,
            data_dir_display,
            is_portable_storage: storage_paths.as_ref().is_some_and(AppPaths::is_portable),
            storage_paths,
            dark: false,
            active_rail: RailModule::Mail,
            tabs: vec![TabItem {
                id: "tab-mailbox".into(),
                title: "邮箱".into(),
                kind: TabKind::Mailbox,
                closable: false,
            }],
            active_tab_id: "tab-mailbox".into(),
            split_left_ratio: 0.20,
            split_mid_ratio: 0.39,
            accounts: Vec::new(),
            folders_by_account: HashMap::new(),
            expanded_accounts: HashSet::new(),
            selection: SidebarSelection::Folder("fld-inbox".into()),
            filter: MessageFilter::All,
            sort: MessageSort::DateDesc,
            checked_msg_ids: HashSet::new(),
            new_folder_name: rune::TextEdit::new(""),
            show_move_picker: false,
            thread_mode: false,
            thread_messages: Vec::new(),
            search_edit: TextEdit::new(""),
            selected_msg_id: None,
            selected_detail: None,
            show_remote_images: false,
            show_tracking: false,
            show_correspondence: false,
            show_raw_view: false,
            show_l2_embedded: false,
            l2_host: crate::l2_webview::L2WebViewHost::new(),
            correspondence: Vec::new(),
            account_dialog_open: false,
            acct_name: TextEdit::new(""),
            acct_email: TextEdit::new(""),
            acct_password: TextEdit::new("").secure(),
            acct_protocol: AccountProtocol::Imap,
            acct_auth_mode: AccountAuthMode::Password,
            acct_oauth_provider: "gmail".into(),
            acct_editing_id: None,
            acct_oauth_client_id: rune::TextEdit::new(""),
            acct_oauth_client_secret: rune::TextEdit::new("").secure(),
            acct_oauth_access_token: None,
            acct_oauth_refresh_token: None,
            acct_oauth_expires_at: None,
            pending_open_url: None,
            acct_in_host: TextEdit::new(""),
            acct_in_port: TextEdit::new("993"),
            acct_smtp_host: TextEdit::new(""),
            acct_smtp_port: TextEdit::new("465"),
            acct_tls: TlsSecurity::ImplicitTls,
            acct_preset_hint: None,
            acct_test_status: None,
            acct_busy: false,
            acct_wizard_step: 1,
            acct_selected_provider: None,
            compose_to: TextEdit::new(""),
            compose_cc: TextEdit::new(""),
            compose_bcc: TextEdit::new(""),
            compose_schedule_mins: rune::TextEdit::new("30"),
            compose_subject: TextEdit::new(""),
            compose_body: TextEdit::new("").rich().allow_color(true),
            compose_in_reply_to: None,
            compose_html_mode: false,
            compose_attach_path: TextEdit::new(""),
            compose_attachments: Vec::new(),
            compose_tracking: true,
            signatures: Vec::new(),
            selected_sig_id: None,
            next_compose_num: 1,
            syncing: false,
            status_notice: None,
            campaigns: Vec::new(),
            selected_campaign_id: None,
            campaign_recipients_view: Vec::new(),
            campaign_name: rune::TextEdit::new(""),
            campaign_mode: CampaignMode::PrecisionDispatch,
            campaign_subject: rune::TextEdit::new("{邀请|邀约}：{{公司}} 2026 春季新品报价"),
            campaign_body: rune::TextEdit::new(
                "{您好|你好}，{{姓名}}：\n\n附上针对 {{公司}} 整理的最新产品资料与报价说明，如需样品试装欢迎直接回复。",
            ),
            campaign_data_path: rune::TextEdit::new(""),
            campaign_manual_recipients: rune::TextEdit::new(""),
            campaign_loaded_dataset: TabularDataset::default(),
            campaign_email_col: None,
            campaign_attach_col: None,
            campaign_preview_idx: 0,
            campaign_rate_per_min: rune::TextEdit::new("20"),
            campaign_daily_quota: rune::TextEdit::new("1000"),
            campaign_multi_account: false,
            campaign_running_id: None,
            tracker_enabled: false,
            tracker_base_url: rune::TextEdit::new(""),
            tracker_api_token: rune::TextEdit::new(""),
            tracker_secret: rune::TextEdit::new("").secure(),
            tracker_grace_secs: rune::TextEdit::new("10"),
            ai_approvals: Vec::new(),
            ai_audit_logs: Vec::new(),
            mcp_http_enabled: false,
            mcp_http_running: false,
            mcp_bind_addr: rune::TextEdit::new("127.0.0.1:8787"),
            mcp_bearer_token: rune::TextEdit::new("").secure(),
            llm_base_url: rune::TextEdit::new(""),
            llm_model: rune::TextEdit::new("gpt-4o-mini"),
            llm_api_key: rune::TextEdit::new("").secure(),
            ai_assist_output: String::new(),
            ai_assist_model: "本地离线辅助引擎".into(),
            ai_assist_busy: false,
            tags: Vec::new(),
            saved_searches: Vec::new(),
            rules: Vec::new(),
            contacts: Vec::new(),
            contact_groups: Vec::new(),
            selected_contact_id: None,
            contact_notes: Vec::new(),
            contact_correspondence: Vec::new(),
            crm_search: TextEdit::new(""),
            crm_group_filter: None,
            crm_editing_contact_id: None,
            rule_action_kind: 0,
            new_contact_name: TextEdit::new(""),
            new_contact_email: TextEdit::new(""),
            new_contact_company: TextEdit::new(""),
            new_contact_group: TextEdit::new(""),
            new_contact_note: TextEdit::new(""),
            crm_csv_path: TextEdit::new(""),
            attach_search: TextEdit::new(""),
            attach_export_dir: TextEdit::new(""),
            rule_name: TextEdit::new(""),
            rule_keyword: TextEdit::new(""),
            io_file_path: TextEdit::new(""),
            backup_zip_path: TextEdit::new(""),
            sig_new_name: rune::TextEdit::new(""),
            sig_new_body: rune::TextEdit::new(""),
            tag_new_name: rune::TextEdit::new(""),
            window_normal_size: (1280.0, 740.0),
            window_last_saved: None,
            window_initial_fit_checked: false,
        };
        if state.persistent_mode {
            state.dark = state.db.get_dark_theme().unwrap_or(false);
        }
        state.refresh_counts();
        if let Ok(mins) = state.db.get_auto_sync_interval_mins() {
            state.auto_sync_mins.replace_text(mins.to_string());
        }
        if let Ok(ucfg) = state.db.load_update_settings() {
            state.update_feed_input.replace_text(ucfg.feed_url.clone());
            state
                .update_pubkey_input
                .replace_text(ucfg.signing_public_key.clone().unwrap_or_default());
            state.update_settings = ucfg;
        }
        if !state.vault_locked
            && let Ok(tcfg) = state
                .db
                .load_tracker_config_secure(state.master_key.as_ref())
        {
            state.tracker_enabled = tcfg.enabled;
            state.tracker_base_url.replace_text(tcfg.base_url);
            state.tracker_api_token.replace_text(tcfg.api_token);
            state.tracker_secret.replace_text(tcfg.signing_secret);
            state
                .tracker_grace_secs
                .replace_text(tcfg.self_open_grace_secs.to_string());
        }
        if !state.vault_locked
            && let Ok(acfg) = state.db.load_ai_settings_secure(state.master_key.as_ref())
        {
            state.mcp_http_enabled = acfg.mcp_http_enabled;
            state.mcp_bind_addr.replace_text(acfg.mcp_bind_addr);
            state.mcp_bearer_token.replace_text(acfg.mcp_bearer_token);
            state.llm_base_url.replace_text(acfg.llm_base_url);
            state.llm_model.replace_text(acfg.llm_model);
            state.llm_api_key.replace_text(acfg.llm_api_key);
        }
        for acc in &state.accounts {
            state.expanded_accounts.insert(acc.id.clone());
        }
        if let Some(first_acc) = state.accounts.first()
            && let Some(inbox) = state
                .folders_by_account
                .get(&first_acc.id)
                .and_then(|fs| fs.iter().find(|f| f.role == FolderRole::Inbox))
                .map(|f| f.id.clone())
        {
            state.selection = SidebarSelection::Folder(inbox);
            state.select_first_visible_or_clear();
        }
        state.reload_signatures();
        state
    }

    pub fn active_account(&self) -> Option<&Account> {
        self.accounts.first()
    }

    pub fn now_ts(&self) -> i64 {
        if self.persistent_mode {
            Utc::now().timestamp()
        } else {
            DEMO_NOW_TS
        }
    }

    pub fn refresh_counts(&mut self) {
        if let Ok(accounts) = self.db.list_accounts() {
            self.accounts = accounts;
        }
        let mut by_acc = HashMap::new();
        for acc in &self.accounts {
            if let Ok(folders) = self.db.list_folders_with_counts(&acc.id) {
                by_acc.insert(acc.id.clone(), folders);
            }
        }
        self.folders_by_account = by_acc;
        self.tags = self.db.list_tags().unwrap_or_default();
        self.saved_searches = self.db.list_saved_searches().unwrap_or_default();
        self.rules = list_rules(&self.db).unwrap_or_default();
        self.reload_campaigns();
        self.templates = self.db.list_templates().unwrap_or_default();
        self.ai_approvals = self.db.list_ai_approvals(None, 30).unwrap_or_default();
        self.ai_audit_logs = self.db.list_ai_audit_logs(40).unwrap_or_default();
        self.reload_contacts();
        self.reload_signatures();
    }

    pub fn reload_contacts(&mut self) {
        let q = self.crm_search.text.trim();
        let search = (!q.is_empty()).then_some(q);
        self.contact_groups = self.db.list_contact_groups().unwrap_or_default();
        self.contacts = self.db.list_contacts(None, search).unwrap_or_default();
        if self.selected_contact_id.is_none() {
            self.selected_contact_id = self.contacts.first().map(|c| c.id.clone());
        }
        self.reload_selected_contact_details();
    }

    pub fn reload_selected_contact_details(&mut self) {
        let Some(cid) = self.selected_contact_id.clone() else {
            self.contact_notes.clear();
            self.contact_correspondence.clear();
            return;
        };
        self.contact_notes = self.db.list_contact_notes(&cid).unwrap_or_default();
        let email = self
            .contacts
            .iter()
            .find(|c| c.id == cid)
            .map(|c| c.email.clone());
        self.contact_correspondence = match email {
            Some(addr) => self.db.list_correspondence(&addr, 20).unwrap_or_default(),
            None => Vec::new(),
        };
    }

    pub fn reload_signatures(&mut self) {
        let acc_id = self.active_account().map(|a| a.id.as_str());
        self.signatures = self.db.list_signatures(acc_id).unwrap_or_default();
        if self.selected_sig_id.is_none() {
            self.selected_sig_id = self
                .signatures
                .iter()
                .find(|s| s.is_default)
                .map(|s| s.id.clone());
        }
    }

    pub fn drain_worker_events(&mut self) -> bool {
        let events = self.worker.drain_events();
        if events.is_empty() {
            return false;
        }
        for ev in events {
            match ev {
                CoreEvent::ConnectionTested { ok, message } => {
                    self.acct_busy = false;
                    self.acct_test_status = Some((ok, message));
                }
                CoreEvent::AccountSaved { account_id } => {
                    self.acct_busy = false;
                    self.account_dialog_open = false;
                    self.acct_editing_id = None;
                    self.acct_password.replace_text("");
                    self.acct_oauth_client_secret.replace_text("");
                    self.acct_oauth_access_token = None;
                    self.acct_oauth_refresh_token = None;
                    self.acct_oauth_expires_at = None;
                    self.acct_test_status = None;
                    self.expanded_accounts.insert(account_id.clone());
                    self.refresh_counts();
                    if let Some(inbox) = self
                        .folders_by_account
                        .get(&account_id)
                        .and_then(|fs| fs.iter().find(|f| f.role == FolderRole::Inbox))
                        .map(|f| f.id.clone())
                    {
                        self.select_folder(inbox);
                    }
                    self.status_notice = Some("账号已加密保存，正在首次同步…".into());
                }
                CoreEvent::AccountDeleted { account_id } => {
                    self.expanded_accounts.remove(&account_id);
                    self.refresh_counts();
                    self.selected_msg_id = None;
                    self.selected_detail = None;
                    self.correspondence.clear();
                    self.thread_messages.clear();
                    self.show_l2_embedded = false;
                    self.l2_host.clear();
                    self.status_notice = Some("账号已移除".into());
                }
                CoreEvent::SyncStarted { .. } => {
                    self.syncing = true;
                    self.status_notice = Some("正在同步邮件…".into());
                }
                CoreEvent::SyncProgress {
                    folder,
                    fetched,
                    total,
                    ..
                } => {
                    self.syncing = true;
                    self.status_notice = Some(format!("同步 {folder} ({fetched}/{total})"));
                }
                CoreEvent::SyncFinished {
                    new_messages,
                    error,
                    ..
                } => {
                    self.syncing = false;
                    self.refresh_counts();
                    if self.selected_msg_id.is_none()
                        && let Some(first) = self.first_visible_message_id()
                    {
                        self.select_message_without_marking(&first);
                    }
                    self.status_notice = Some(match error {
                        Some(err) => format!("同步失败：{err}"),
                        None => format!("同步完成，新增 {new_messages} 封邮件"),
                    });
                }
                CoreEvent::SendFinished {
                    ok,
                    saved_message_id,
                    error,
                } => {
                    if ok {
                        let active = self.active_tab_id.clone();
                        self.close_tab(&active);
                        self.refresh_counts();
                        if let Some(id) = saved_message_id {
                            if let Some(sent_id) = self.active_account().and_then(|a| {
                                self.folders_by_account
                                    .get(&a.id)?
                                    .iter()
                                    .find(|f| f.role == FolderRole::Sent)
                                    .map(|f| f.id.clone())
                            }) {
                                self.select_folder(sent_id);
                            }
                            self.open_message(&id);
                        }
                        self.status_notice = Some("邮件已通过 SMTP 发送".into());
                    } else {
                        self.status_notice = Some(format!(
                            "发送失败：{}",
                            error.unwrap_or_else(|| "未知错误".into())
                        ));
                    }
                }
                CoreEvent::DraftSaved { message_id } => {
                    self.refresh_counts();
                    self.status_notice = Some(format!("草稿已保存（{message_id}）"));
                }
                CoreEvent::CampaignProgress {
                    campaign_id,
                    stats,
                    status,
                } => {
                    if status == CampaignStatus::Running {
                        self.campaign_running_id = Some(campaign_id.clone());
                    }
                    if let Some(c) = self.campaigns.iter_mut().find(|c| c.id == campaign_id) {
                        c.stats = stats;
                        c.status = status;
                    }
                    if self.selected_campaign_id.as_deref() == Some(campaign_id.as_str()) {
                        self.campaign_recipients_view = self
                            .db
                            .list_campaign_recipients(&campaign_id, 50, 0)
                            .unwrap_or_default();
                    }
                }
                CoreEvent::CampaignFinished {
                    campaign_id,
                    stats,
                    status,
                    message,
                } => {
                    if self.campaign_running_id.as_deref() == Some(campaign_id.as_str()) {
                        self.campaign_running_id = None;
                    }
                    self.reload_campaigns();
                    if let Some(c) = self.campaigns.iter_mut().find(|c| c.id == campaign_id) {
                        c.stats = stats;
                        c.status = status;
                    }
                    self.refresh_counts();
                    self.status_notice = Some(message);
                }
                CoreEvent::TrackingSynced { new_events, error } => {
                    if let Some(msg_id) = self.selected_msg_id.clone() {
                        self.selected_detail = self.db.get_message_detail(&msg_id).ok().flatten();
                    }
                    self.refresh_counts();
                    self.status_notice = Some(match error {
                        Some(err) => format!("追踪同步失败：{err}"),
                        None => format!("追踪动态已同步，新增 {new_events} 条记录"),
                    });
                }
                CoreEvent::AiApprovalResolved { ok, message, .. } => {
                    self.refresh_counts();
                    self.status_notice = Some(if ok {
                        message
                    } else {
                        format!("审批发送失败：{message}")
                    });
                }
                CoreEvent::AiAssistFinished {
                    output,
                    model_label,
                    ..
                } => {
                    self.ai_assist_busy = false;
                    self.ai_assist_output = output;
                    self.ai_assist_model = model_label;
                }
                CoreEvent::McpServerStatus {
                    running, message, ..
                } => {
                    self.mcp_http_running = running;
                    self.status_notice = Some(message);
                }
                CoreEvent::OAuthBrowserUrl { url } => {
                    self.pending_open_url = Some(url.clone());
                    self.acct_test_status = Some((true, format!("请在浏览器完成授权：{url}")));
                }
                CoreEvent::OAuthFinished {
                    ok,
                    access_token,
                    refresh_token,
                    expires_at,
                    message,
                } => {
                    self.acct_busy = false;
                    if ok {
                        self.acct_oauth_access_token = access_token;
                        self.acct_oauth_refresh_token = refresh_token;
                        self.acct_oauth_expires_at = expires_at;
                    }
                    self.acct_test_status = Some((ok, message));
                }
                CoreEvent::ScheduledSendDispatched { message, .. } => {
                    self.refresh_counts();
                    self.status_notice = Some(message);
                }
                CoreEvent::UpdateCheckFinished {
                    manual,
                    available,
                    error,
                } => {
                    self.update_checking = false;
                    if let Ok(ucfg) = self.db.load_update_settings() {
                        self.update_settings = ucfg;
                    }
                    if let Some(err) = error {
                        if manual {
                            let msg = format!("检查更新失败：{err}");
                            self.update_status_text = Some(msg.clone());
                            self.status_notice = Some(msg);
                        }
                    } else if let Some(rel) = available {
                        let msg = format!("发现新版本 v{}", rel.version);
                        self.update_status_text = Some(msg.clone());
                        self.update_available = Some(*rel);
                        self.status_notice = Some(msg);
                    } else {
                        self.update_available = None;
                        if manual {
                            let msg = format!("当前已是最新版本 v{}", env!("CARGO_PKG_VERSION"));
                            self.update_status_text = Some(msg.clone());
                            self.status_notice = Some(msg);
                        }
                    }
                }
                CoreEvent::UpdateDownloaded { ok, path, message } => {
                    self.update_downloading = false;
                    self.update_status_text = Some(message.clone());
                    self.status_notice = Some(message);
                    if ok
                        && self.persistent_mode
                        && let Some(p) = path
                        && let Some(parent) = Path::new(&p).parent()
                    {
                        let _ = rune::open_path(parent);
                    }
                }
                CoreEvent::Error { message } => {
                    self.acct_busy = false;
                    self.syncing = false;
                    self.status_notice = Some(format!("错误：{message}"));
                }
            }
        }
        true
    }

    pub fn visible_messages(&self) -> Vec<MessageSummary> {
        let query = self.search_edit.text.trim();
        let mut items = if !query.is_empty() {
            let folder_scope = match &self.selection {
                SidebarSelection::Folder(id) => Some(id.as_str()),
                SidebarSelection::SavedSearch(_) | SidebarSelection::Tag(_) => None,
            };
            let mut found = self
                .db
                .search_messages(query, folder_scope)
                .unwrap_or_default();
            if found.is_empty() && folder_scope.is_some() {
                found = self.db.search_messages(query, None).unwrap_or_default();
            }
            found
        } else {
            match &self.selection {
                SidebarSelection::Folder(id) => self
                    .db
                    .list_messages_in_folder(id, self.filter, self.sort)
                    .unwrap_or_default(),
                SidebarSelection::SavedSearch(kind) => self
                    .db
                    .list_saved_search(kind, self.now_ts())
                    .unwrap_or_default(),
                SidebarSelection::Tag(tag_id) => {
                    self.db.list_messages_by_tag(tag_id).unwrap_or_default()
                }
            }
        };

        if !query.is_empty() {
            match self.filter {
                MessageFilter::All => {}
                MessageFilter::Unread => items.retain(|m| !m.is_read),
                MessageFilter::Flagged => items.retain(|m| m.is_flagged),
            }
        }
        if !query.is_empty() || !matches!(self.selection, SidebarSelection::Folder(_)) {
            match self.sort {
                MessageSort::DateDesc => items.sort_by_key(|a| std::cmp::Reverse(a.sent_at)),
                MessageSort::DateAsc => items.sort_by_key(|a| a.sent_at),
                MessageSort::SizeDesc => items.sort_by(|a, b| {
                    b.size_bytes
                        .cmp(&a.size_bytes)
                        .then_with(|| b.sent_at.cmp(&a.sent_at))
                }),
            }
        }
        items
    }

    pub fn visible_messages_page(&self) -> (Vec<MessageSummary>, usize) {
        let query = self.search_edit.text.trim();
        if query.is_empty()
            && let SidebarSelection::Folder(ref id) = self.selection
        {
            let total = self
                .db
                .count_messages_in_folder(id, self.filter)
                .unwrap_or(0);
            let offset = if self.list_page_offset >= total && total > 0 {
                ((total - 1) / LIST_PAGE_SIZE) * LIST_PAGE_SIZE
            } else {
                self.list_page_offset
            };
            let items = self
                .db
                .list_messages_in_folder_page(id, self.filter, self.sort, LIST_PAGE_SIZE, offset)
                .unwrap_or_default();
            return (items, total);
        }
        let all = self.visible_messages();
        let total = all.len();
        let offset = if self.list_page_offset >= total && total > 0 {
            ((total - 1) / LIST_PAGE_SIZE) * LIST_PAGE_SIZE
        } else {
            self.list_page_offset
        };
        let end = (offset + LIST_PAGE_SIZE).min(total);
        (all[offset..end].to_vec(), total)
    }

    fn first_visible_message_id(&self) -> Option<String> {
        let query = self.search_edit.text.trim();
        if query.is_empty()
            && let SidebarSelection::Folder(ref id) = self.selection
        {
            if self.thread_mode {
                return self
                    .db
                    .list_threads_in_folder_page(id, self.filter, self.sort, 1, 0)
                    .ok()
                    .and_then(|v| v.into_iter().next().map(|(m, _)| m.id));
            }
            return self
                .db
                .list_messages_in_folder_page(id, self.filter, self.sort, 1, 0)
                .ok()
                .and_then(|v| v.into_iter().next().map(|m| m.id));
        }
        self.visible_messages().into_iter().next().map(|m| m.id)
    }

    fn select_first_visible_or_clear(&mut self) {
        if let Some(id) = self.first_visible_message_id() {
            self.select_message_without_marking(&id);
        } else {
            self.selected_msg_id = None;
            self.selected_detail = None;
            self.correspondence.clear();
            self.thread_messages.clear();
            self.show_l2_embedded = false;
            self.l2_host.clear();
        }
    }

    pub fn toggle_remote_images(&mut self) {
        self.show_remote_images = !self.show_remote_images;
        if self.show_l2_embedded
            && let Some((msg_id, sanitized, cid_map)) = self.build_l2_document_for_selected()
        {
            let doc = rustmail_core::html::inline_cid_images(&sanitized.sandbox_document, &cid_map);
            self.l2_host.set_document(&msg_id, doc);
        }
    }

    pub fn toggle_thread_mode(&mut self) {
        self.thread_mode = !self.thread_mode;
        self.list_page_offset = 0;
    }

    pub fn toggle_dark_theme(&mut self) {
        self.dark = !self.dark;
        let _ = self.db.set_dark_theme(self.dark);
    }

    pub fn select_adjacent_message(&mut self, delta: isize) {
        let (page, _) = self.visible_messages_page_with_threads();
        if page.is_empty() {
            return;
        }
        let next_idx = match self
            .selected_msg_id
            .as_deref()
            .and_then(|cur| page.iter().position(|(m, _)| m.id == cur))
        {
            Some(idx) => {
                let target = idx as isize + delta;
                target.clamp(0, page.len() as isize - 1) as usize
            }
            None => 0,
        };
        let next_id = page[next_idx].0.id.clone();
        self.open_message(&next_id);
    }

    pub fn visible_messages_page_with_threads(&self) -> (Vec<(MessageSummary, usize)>, usize) {
        if !self.thread_mode {
            let (items, total) = self.visible_messages_page();
            return (items.into_iter().map(|m| (m, 1)).collect(), total);
        }
        let query = self.search_edit.text.trim();
        if query.is_empty()
            && let SidebarSelection::Folder(ref id) = self.selection
        {
            let total = self
                .db
                .count_threads_in_folder(id, self.filter)
                .unwrap_or(0);
            let offset = if self.list_page_offset >= total && total > 0 {
                ((total - 1) / LIST_PAGE_SIZE) * LIST_PAGE_SIZE
            } else {
                self.list_page_offset
            };
            let items = self
                .db
                .list_threads_in_folder_page(id, self.filter, self.sort, LIST_PAGE_SIZE, offset)
                .unwrap_or_default();
            return (items, total);
        }
        let all = self.visible_messages();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for m in &all {
            *counts.entry(m.thread_id.clone()).or_insert(0) += 1;
        }
        let mut seen = HashSet::new();
        let mut grouped = Vec::new();
        for m in all {
            if seen.insert(m.thread_id.clone()) {
                let c = counts.get(&m.thread_id).copied().unwrap_or(1);
                grouped.push((m, c));
            }
        }
        let total = grouped.len();
        let offset = if self.list_page_offset >= total && total > 0 {
            ((total - 1) / LIST_PAGE_SIZE) * LIST_PAGE_SIZE
        } else {
            self.list_page_offset
        };
        let end = (offset + LIST_PAGE_SIZE).min(total);
        (grouped[offset..end].to_vec(), total)
    }

    pub fn list_prev_page(&mut self) {
        self.list_page_offset = self.list_page_offset.saturating_sub(LIST_PAGE_SIZE);
    }

    pub fn list_next_page(&mut self, total: usize) {
        if self.list_page_offset + LIST_PAGE_SIZE < total {
            self.list_page_offset += LIST_PAGE_SIZE;
        }
    }

    pub fn select_folder(&mut self, folder_id: String) {
        self.active_rail = RailModule::Mail;
        self.active_tab_id = "tab-mailbox".into();
        self.selection = SidebarSelection::Folder(folder_id);
        self.list_page_offset = 0;
        self.checked_msg_ids.clear();
        self.show_move_picker = false;
        self.search_edit.replace_text("");
        self.select_first_visible_or_clear();
    }

    pub fn select_saved_search(&mut self, kind: SavedSearchKind) {
        self.active_rail = RailModule::Mail;
        self.active_tab_id = "tab-mailbox".into();
        self.selection = SidebarSelection::SavedSearch(kind);
        self.list_page_offset = 0;
        self.checked_msg_ids.clear();
        self.show_move_picker = false;
        self.search_edit.replace_text("");
        self.select_first_visible_or_clear();
    }

    pub fn cycle_sort(&mut self) {
        self.sort = match self.sort {
            MessageSort::DateDesc => MessageSort::DateAsc,
            MessageSort::DateAsc => MessageSort::SizeDesc,
            MessageSort::SizeDesc => MessageSort::DateDesc,
        };
        self.list_page_offset = 0;
    }

    pub fn toggle_check_message(&mut self, id: &str) {
        if !self.checked_msg_ids.remove(id) {
            self.checked_msg_ids.insert(id.to_owned());
        }
    }

    pub fn toggle_select_all_visible(&mut self) {
        let (page, _) = self.visible_messages_page();
        if page.is_empty() {
            return;
        }
        let all_checked = page.iter().all(|m| self.checked_msg_ids.contains(&m.id));
        if all_checked {
            for m in page {
                self.checked_msg_ids.remove(&m.id);
            }
        } else {
            for m in page {
                self.checked_msg_ids.insert(m.id);
            }
        }
    }

    pub fn create_custom_folder(&mut self) {
        let name = self.new_folder_name.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let Some(acc_id) = self.active_account().map(|a| a.id.clone()) else {
            self.status_notice = Some("请先添加邮箱账号".into());
            return;
        };
        let next_order = self
            .folders_by_account
            .get(&acc_id)
            .map(|fs| fs.iter().map(|f| f.sort_order).max().unwrap_or(10) + 1)
            .unwrap_or(11);
        let fid = format!("fld-custom-{}", uuid::Uuid::new_v4().simple());
        match self
            .db
            .upsert_folder(&fid, &acc_id, &name, FolderRole::Custom, None, next_order)
        {
            Ok(()) => {
                if self.worker.is_enabled() {
                    let _ = self.worker.send(UiCommand::CreateRemoteFolder {
                        account_id: acc_id,
                        folder_id: fid,
                        name: name.clone(),
                    });
                }
                self.new_folder_name.replace_text("");
                self.refresh_counts();
                self.status_notice = Some(format!("已新建文件夹「{name}」"));
            }
            Err(e) => self.status_notice = Some(format!("新建文件夹失败：{e}")),
        }
    }

    pub fn move_selected_to_folder(&mut self, target_folder_id: &str) {
        let targets: Vec<String> = if !self.checked_msg_ids.is_empty() {
            self.checked_msg_ids.iter().cloned().collect()
        } else if let Some(id) = self.selected_msg_id.clone() {
            vec![id]
        } else {
            return;
        };
        let mut moved = 0usize;
        for id in &targets {
            let remote_ref = self.db.get_message_remote_ref(id).ok().flatten();
            if self.db.move_message_to_folder(id, target_folder_id).is_ok() {
                moved += 1;
                if self.worker.is_enabled()
                    && let Some((acc_id, Some(from_remote), Some(uid_s))) = remote_ref
                    && let Ok(remote_uid) = uid_s.parse::<u32>()
                {
                    let _ = self.worker.send(UiCommand::SyncMoveMessage {
                        account_id: acc_id,
                        from_remote_folder: from_remote,
                        remote_uid,
                        target_folder_id: target_folder_id.to_owned(),
                    });
                }
            }
        }
        let folder_name = self
            .folders_by_account
            .values()
            .flatten()
            .find(|f| f.id == target_folder_id)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "目标文件夹".into());
        self.checked_msg_ids.clear();
        self.show_move_picker = false;
        self.refresh_counts();
        self.select_first_visible_or_clear();
        self.status_notice = Some(format!("已移动 {moved} 封邮件到「{folder_name}」"));
    }

    pub fn mark_current_folder_all_read(&mut self) {
        let SidebarSelection::Folder(ref fid) = self.selection else {
            return;
        };
        let fid = fid.clone();
        match self.db.mark_folder_all_read(&fid) {
            Ok(n) => {
                if let Some(cur) = self.selected_msg_id.clone() {
                    self.selected_detail = self.db.get_message_detail(&cur).ok().flatten();
                }
                self.refresh_counts();
                self.status_notice = Some(format!("已将当前文件夹 {n} 封邮件标记为已读"));
            }
            Err(e) => self.status_notice = Some(format!("全部已读失败：{e}")),
        }
    }

    pub fn empty_current_trash(&mut self) {
        let Some(acc_id) = self.active_account().map(|a| a.id.clone()) else {
            return;
        };
        match self.db.empty_trash(&acc_id) {
            Ok(n) => {
                if self.worker.is_enabled() {
                    let _ = self
                        .worker
                        .send(UiCommand::EmptyRemoteTrash { account_id: acc_id });
                }
                self.checked_msg_ids.clear();
                self.selected_msg_id = None;
                self.selected_detail = None;
                self.correspondence.clear();
                self.thread_messages.clear();
                self.show_l2_embedded = false;
                self.l2_host.clear();
                self.refresh_counts();
                self.status_notice = Some(format!("已清空废纸篓（{n} 封）"));
            }
            Err(e) => self.status_notice = Some(format!("清空废纸篓失败：{e}")),
        }
    }

    pub fn delete_custom_folder(&mut self, folder_id: &str) {
        let was_selected = self.selection == SidebarSelection::Folder(folder_id.to_owned());
        match self.db.delete_custom_folder(folder_id) {
            Ok(true) => {
                self.refresh_counts();
                if was_selected
                    && let Some(inbox) = self.active_account().and_then(|a| {
                        self.folders_by_account
                            .get(&a.id)?
                            .iter()
                            .find(|f| f.role == FolderRole::Inbox)
                            .map(|f| f.id.clone())
                    })
                {
                    self.select_folder(inbox);
                }
                self.status_notice = Some("已删除自定义文件夹（邮件已安全移回已收邮件）".into());
            }
            Ok(false) => self.status_notice = Some("仅支持删除自定义文件夹".into()),
            Err(e) => self.status_notice = Some(format!("删除文件夹失败：{e}")),
        }
    }

    pub fn select_message_without_marking(&mut self, id: &str) {
        self.selected_msg_id = Some(id.to_owned());
        self.selected_detail = self.db.get_message_detail(id).ok().flatten();
        self.thread_messages = self
            .selected_detail
            .as_ref()
            .and_then(|d| self.db.list_thread_messages(&d.summary.thread_id).ok())
            .unwrap_or_default();
        self.show_remote_images = false;
        self.show_l2_embedded = false;
        self.l2_host.clear();
        self.reload_correspondence();
    }

    pub fn open_message(&mut self, id: &str) {
        let _ = self.db.set_message_read(id, true);
        self.select_message_without_marking(id);
        self.refresh_counts();
        if self.worker.is_enabled() {
            let _ = self.worker.send(UiCommand::SyncMessageFlags {
                message_id: id.to_owned(),
                is_read: Some(true),
                is_flagged: None,
                move_trash: false,
            });
        }
    }

    pub fn reload_correspondence(&mut self) {
        let my_email = self
            .active_account()
            .map(|a| a.email.as_str())
            .unwrap_or("");
        let peer = self.selected_detail.as_ref().map(|d| {
            if d.summary.from_addr.eq_ignore_ascii_case(my_email) {
                d.summary
                    .to_addrs
                    .first()
                    .cloned()
                    .unwrap_or_else(|| d.summary.from_addr.clone())
            } else {
                d.summary.from_addr.clone()
            }
        });
        self.correspondence = match peer {
            Some(email) => self.db.list_correspondence(&email, 20).unwrap_or_default(),
            None => Vec::new(),
        };
    }

    pub fn toggle_read_selected(&mut self) {
        if !self.checked_msg_ids.is_empty() {
            let ids: Vec<String> = self.checked_msg_ids.iter().cloned().collect();
            let any_unread = ids.iter().any(|id| {
                self.db
                    .get_message_detail(id)
                    .ok()
                    .flatten()
                    .is_some_and(|d| !d.summary.is_read)
            });
            for id in &ids {
                let _ = self.db.set_message_read(id, any_unread);
                if self.worker.is_enabled() {
                    let _ = self.worker.send(UiCommand::SyncMessageFlags {
                        message_id: id.clone(),
                        is_read: Some(any_unread),
                        is_flagged: None,
                        move_trash: false,
                    });
                }
            }
            if let Some(cur) = self.selected_msg_id.clone() {
                self.selected_detail = self.db.get_message_detail(&cur).ok().flatten();
            }
            self.refresh_counts();
            self.status_notice = Some(format!(
                "已将 {} 封邮件标记为{}",
                ids.len(),
                if any_unread { "已读" } else { "未读" }
            ));
            return;
        }
        let Some(id) = self.selected_msg_id.clone() else {
            return;
        };
        let next_read = !self
            .selected_detail
            .as_ref()
            .is_some_and(|d| d.summary.is_read);
        let _ = self.db.set_message_read(&id, next_read);
        self.selected_detail = self.db.get_message_detail(&id).ok().flatten();
        self.refresh_counts();
        if self.worker.is_enabled() {
            let _ = self.worker.send(UiCommand::SyncMessageFlags {
                message_id: id,
                is_read: Some(next_read),
                is_flagged: None,
                move_trash: false,
            });
        }
    }

    pub fn toggle_flag_selected(&mut self) {
        if !self.checked_msg_ids.is_empty() {
            let ids: Vec<String> = self.checked_msg_ids.iter().cloned().collect();
            for id in &ids {
                if let Ok(flagged) = self.db.toggle_message_flag(id)
                    && self.worker.is_enabled()
                {
                    let _ = self.worker.send(UiCommand::SyncMessageFlags {
                        message_id: id.clone(),
                        is_read: None,
                        is_flagged: Some(flagged),
                        move_trash: false,
                    });
                }
            }
            if let Some(cur) = self.selected_msg_id.clone() {
                self.selected_detail = self.db.get_message_detail(&cur).ok().flatten();
            }
            self.refresh_counts();
            self.status_notice = Some(format!("已切换 {} 封邮件的旗标", ids.len()));
            return;
        }
        let Some(id) = self.selected_msg_id.clone() else {
            return;
        };
        let flagged = self.db.toggle_message_flag(&id).ok();
        self.selected_detail = self.db.get_message_detail(&id).ok().flatten();
        self.refresh_counts();
        if let Some(f) = flagged
            && self.worker.is_enabled()
        {
            let _ = self.worker.send(UiCommand::SyncMessageFlags {
                message_id: id,
                is_read: None,
                is_flagged: Some(f),
                move_trash: false,
            });
        }
    }

    pub fn delete_selected(&mut self) {
        if !self.checked_msg_ids.is_empty() {
            let ids: Vec<String> = self.checked_msg_ids.iter().cloned().collect();
            let mut moved = 0usize;
            for id in &ids {
                if self.db.move_message_to_trash(id).is_ok() {
                    moved += 1;
                    if self.worker.is_enabled() {
                        let _ = self.worker.send(UiCommand::SyncMessageFlags {
                            message_id: id.clone(),
                            is_read: None,
                            is_flagged: None,
                            move_trash: true,
                        });
                    }
                }
            }
            self.checked_msg_ids.clear();
            self.refresh_counts();
            self.select_first_visible_or_clear();
            self.status_notice = Some(format!("已将 {moved} 封邮件移入废纸篓"));
            return;
        }
        let Some(id) = self.selected_msg_id.clone() else {
            return;
        };
        if self.db.move_message_to_trash(&id).is_ok() {
            self.status_notice = Some("已移入废纸篓".into());
            self.refresh_counts();
            if self.worker.is_enabled() {
                let _ = self.worker.send(UiCommand::SyncMessageFlags {
                    message_id: id,
                    is_read: None,
                    is_flagged: None,
                    move_trash: true,
                });
            }
            self.select_first_visible_or_clear();
        }
    }

    pub fn trigger_sync_all(&mut self) {
        if self.worker.is_enabled() {
            if self.accounts.is_empty() {
                self.open_account_dialog();
                return;
            }
            self.syncing = true;
            self.status_notice = Some("正在发起收信…".into());
            let _ = self.worker.send(UiCommand::SyncAllAccounts);
        } else {
            self.refresh_counts();
            self.status_notice = Some("演示模式已刷新本地邮件夹".into());
        }
    }

    pub fn trigger_sync_account(&mut self, account_id: String) {
        if self.worker.is_enabled() {
            self.syncing = true;
            let _ = self.worker.send(UiCommand::SyncAccount { account_id });
        } else {
            self.refresh_counts();
            self.status_notice = Some("演示模式已刷新账号".into());
        }
    }

    pub fn delete_account(&mut self, account_id: String) {
        if self.worker.is_enabled() {
            let _ = self.worker.send(UiCommand::DeleteAccount { account_id });
        } else if self.db.delete_account(&account_id).is_ok() {
            self.refresh_counts();
        }
    }

    // --- Account Dialog ---
    pub fn open_account_dialog(&mut self) {
        self.acct_editing_id = None;
        self.account_dialog_open = true;
        self.acct_wizard_step = 1;
        self.acct_selected_provider = None;
        self.acct_name.replace_text("");
        self.acct_email.replace_text("");
        self.acct_password.replace_text("");
        self.acct_protocol = AccountProtocol::Imap;
        self.acct_tls = TlsSecurity::ImplicitTls;
        self.acct_auth_mode = AccountAuthMode::Password;
        self.acct_in_host.replace_text("");
        self.acct_in_port.replace_text("993");
        self.acct_smtp_host.replace_text("");
        self.acct_smtp_port.replace_text("465");
        self.acct_oauth_provider = "gmail".into();
        self.acct_oauth_client_id.replace_text("");
        self.acct_oauth_client_secret.replace_text("");
        self.acct_oauth_access_token = None;
        self.acct_oauth_refresh_token = None;
        self.acct_oauth_expires_at = None;
        self.acct_preset_hint = None;
        self.acct_test_status = None;
        self.acct_busy = false;
    }

    pub fn open_edit_account_dialog(&mut self, account_id: &str) {
        self.acct_editing_id = Some(account_id.to_owned());
        self.acct_wizard_step = 2;
        self.acct_password.replace_text("");
        self.acct_oauth_client_secret.replace_text("");
        self.acct_oauth_access_token = None;
        self.acct_oauth_refresh_token = None;
        self.acct_oauth_expires_at = None;
        self.acct_test_status = None;
        self.acct_busy = false;
        if let Ok(Some((acc, cfg, _))) = self.db.get_account_full(account_id) {
            self.acct_name.replace_text(&acc.name);
            self.acct_email.replace_text(&acc.email);
            self.acct_protocol = cfg.protocol;
            self.acct_auth_mode = cfg.auth_mode;
            match cfg.protocol {
                AccountProtocol::Imap => {
                    self.acct_in_host.replace_text(&cfg.imap_host);
                    self.acct_in_port.replace_text(cfg.imap_port.to_string());
                    self.acct_tls = cfg.imap_tls;
                }
                AccountProtocol::Pop3 => {
                    self.acct_in_host.replace_text(&cfg.pop3_host);
                    self.acct_in_port.replace_text(cfg.pop3_port.to_string());
                    self.acct_tls = cfg.pop3_tls;
                }
            }
            self.acct_smtp_host.replace_text(&cfg.smtp_host);
            self.acct_smtp_port.replace_text(cfg.smtp_port.to_string());
            if let Some(p) = cfg.oauth_provider {
                self.acct_oauth_provider = p;
            }
            self.acct_oauth_client_id
                .replace_text(cfg.oauth_client_id.unwrap_or_default());
        } else if let Some(acc) = self.accounts.iter().find(|a| a.id == account_id).cloned() {
            self.acct_name.replace_text(&acc.name);
            self.acct_email.replace_text(&acc.email);
            self.apply_preset_from_email();
        }
        self.acct_selected_provider = match_preset_for_email(&self.acct_email.text)
            .map(|p| p.id.to_owned())
            .or_else(|| Some("custom".into()));
        self.account_dialog_open = true;
    }

    pub fn close_account_dialog(&mut self) {
        self.account_dialog_open = false;
        self.acct_busy = false;
    }

    pub fn effective_account_provider(&self) -> Option<&str> {
        if let Some(p) = match_preset_for_email(&self.acct_email.text) {
            Some(p.id)
        } else {
            self.acct_selected_provider.as_deref()
        }
    }

    pub fn select_account_provider(&mut self, provider_id: &str) {
        self.acct_selected_provider = Some(provider_id.to_owned());
        self.acct_test_status = None;
        if provider_id == "custom" {
            self.acct_in_host.replace_text("");
            self.acct_smtp_host.replace_text("");
            self.acct_auth_mode = AccountAuthMode::Password;
            self.acct_preset_hint =
                Some("已选择自定义服务器：下一步填写密码后配置 IMAP/POP3 与 SMTP 地址".into());
        } else if let Some(preset) = preset_by_id(provider_id) {
            self.apply_preset(preset);
        }
    }

    fn apply_preset(&mut self, preset: &ProviderPreset) {
        match self.acct_protocol {
            AccountProtocol::Imap => {
                self.acct_in_host.replace_text(preset.imap_host);
                self.acct_in_port.replace_text(preset.imap_port.to_string());
                self.acct_tls = match preset.imap_tls {
                    TlsMode::ImplicitTls => TlsSecurity::ImplicitTls,
                    TlsMode::StartTls => TlsSecurity::StartTls,
                };
            }
            AccountProtocol::Pop3 => {
                self.acct_in_host.replace_text(preset.pop3_host);
                self.acct_in_port.replace_text(preset.pop3_port.to_string());
                self.acct_tls = match preset.pop3_tls {
                    TlsMode::ImplicitTls => TlsSecurity::ImplicitTls,
                    TlsMode::StartTls => TlsSecurity::StartTls,
                };
            }
        }
        self.acct_smtp_host.replace_text(preset.smtp_host);
        self.acct_smtp_port
            .replace_text(preset.smtp_port.to_string());
        let auth_tip = match preset.auth {
            AuthKind::PasswordOrAuthCode => {
                self.acct_auth_mode = AccountAuthMode::Password;
                "请填写客户端授权码"
            }
            AuthKind::OAuth2 => {
                self.acct_auth_mode = AccountAuthMode::OAuth2;
                self.acct_oauth_provider = preset.id.to_owned();
                "已切换 OAuth2 模式，填 Client ID 后可浏览器授权，也可切回密码/授权码"
            }
        };
        self.acct_preset_hint = Some(format!("已自动匹配：{}（{auth_tip}）", preset.label));
    }

    pub fn apply_preset_from_email(&mut self) {
        let email = self.acct_email.text.trim();
        if let Some(preset) = match_preset_for_email(email) {
            self.acct_selected_provider = Some(preset.id.to_owned());
            self.apply_preset(preset);
        } else if let Some(sel) = self.acct_selected_provider.clone()
            && sel != "custom"
            && let Some(preset) = preset_by_id(&sel)
        {
            self.apply_preset(preset);
        } else {
            // Clear stale built-in preset hosts when switching to an unrecognized domain.
            if self.acct_editing_id.is_none()
                && self.acct_selected_provider.as_deref() != Some("custom")
            {
                self.acct_in_host.replace_text("");
                self.acct_smtp_host.replace_text("");
                self.acct_auth_mode = AccountAuthMode::Password;
            }
            self.acct_selected_provider = Some("custom".into());
            self.acct_preset_hint =
                Some("未匹配到内置预设，将在第 3 步手动填写收发服务器与端口".into());
        }
    }

    pub fn set_account_protocol(&mut self, protocol: AccountProtocol) {
        self.acct_protocol = protocol;
        if self.acct_selected_provider.as_deref() == Some("custom")
            && match_preset_for_email(&self.acct_email.text).is_none()
        {
            let default_port = match (protocol, self.acct_tls) {
                (AccountProtocol::Imap, TlsSecurity::ImplicitTls) => "993",
                (AccountProtocol::Imap, _) => "143",
                (AccountProtocol::Pop3, TlsSecurity::ImplicitTls) => "995",
                (AccountProtocol::Pop3, _) => "110",
            };
            self.acct_in_port.replace_text(default_port);
        } else {
            self.apply_preset_from_email();
        }
    }

    fn is_valid_account_email(email: &str) -> bool {
        email
            .trim()
            .rsplit_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
    }

    pub fn advance_account_wizard_step1(&mut self) {
        if !Self::is_valid_account_email(&self.acct_email.text) {
            self.acct_test_status =
                Some((false, "请先输入完整的邮箱地址（如 name@qq.com）".into()));
            return;
        }
        self.acct_test_status = None;
        self.apply_preset_from_email();
        self.acct_wizard_step = 2;
    }

    pub fn set_account_wizard_step(&mut self, step: u8) {
        if step <= 1 {
            self.acct_wizard_step = 1;
            self.acct_test_status = None;
            return;
        }
        if self.acct_editing_id.is_none() && !Self::is_valid_account_email(&self.acct_email.text) {
            self.acct_test_status = Some((false, "请先输入完整的邮箱地址".into()));
            self.acct_wizard_step = 1;
            return;
        }
        if self.acct_wizard_step == 1 && self.acct_editing_id.is_none() {
            self.apply_preset_from_email();
        }
        self.acct_test_status = None;
        self.acct_wizard_step = step.clamp(1, 3);
    }

    pub fn start_oauth_login(&mut self) {
        let client_id = self.acct_oauth_client_id.text.trim().to_owned();
        if client_id.is_empty() {
            self.acct_test_status = Some((false, "请先填写 OAuth2 Client ID".into()));
            return;
        }
        if !self.worker.is_enabled() {
            self.acct_oauth_access_token = Some("demo-oauth-access-token".into());
            self.acct_oauth_refresh_token = Some("demo-oauth-refresh-token".into());
            self.acct_oauth_expires_at = Some(Utc::now().timestamp() + 3600);
            self.acct_test_status = Some((true, "演示模式：已模拟完成 OAuth2 授权".into()));
            return;
        }
        self.acct_busy = true;
        self.acct_test_status = Some((true, "正在打开浏览器完成 OAuth2 授权…".into()));
        let client_secret = {
            let s = self.acct_oauth_client_secret.text.trim();
            (!s.is_empty()).then(|| s.to_owned())
        };
        let _ = self.worker.send(UiCommand::StartOAuthLogin {
            provider: self.acct_oauth_provider.clone(),
            client_id,
            client_secret,
        });
    }

    fn has_saved_credentials_for_mode(&self, mode: AccountAuthMode) -> bool {
        self.acct_editing_id
            .as_deref()
            .and_then(|id| self.db.get_account_full(id).ok().flatten())
            .is_some_and(|(_, cfg, cred)| cfg.auth_mode == mode && cred.is_some())
    }

    pub fn build_account_config(&self) -> Result<(AccountConfig, AccountSecret), String> {
        let email = self.acct_email.text.trim().to_owned();
        if !email.contains('@') {
            return Err("请输入有效邮箱地址".into());
        }
        let in_host = self.acct_in_host.text.trim().to_owned();
        let smtp_host = self.acct_smtp_host.text.trim().to_owned();
        if in_host.is_empty() || smtp_host.is_empty() {
            return Err("请填写收信与 SMTP 服务器地址".into());
        }
        let in_port: u16 = self
            .acct_in_port
            .text
            .trim()
            .parse()
            .map_err(|_| "收信端口无效".to_owned())?;
        let smtp_port: u16 = self
            .acct_smtp_port
            .text
            .trim()
            .parse()
            .map_err(|_| "SMTP 端口无效".to_owned())?;
        let (secret, oauth_provider, oauth_client_id) = match self.acct_auth_mode {
            AccountAuthMode::Password => {
                let password = self.acct_password.text.trim().to_owned();
                if password.is_empty()
                    && !self.has_saved_credentials_for_mode(AccountAuthMode::Password)
                {
                    return Err("请填写密码或客户端授权码".into());
                }
                (
                    AccountSecret {
                        password: (!password.is_empty()).then_some(password),
                        ..AccountSecret::default()
                    },
                    None,
                    None,
                )
            }
            AccountAuthMode::OAuth2 => {
                let client_id = self.acct_oauth_client_id.text.trim().to_owned();
                if client_id.is_empty() {
                    return Err("请填写 OAuth2 Client ID".into());
                }
                let access = self
                    .acct_oauth_access_token
                    .clone()
                    .filter(|s| !s.is_empty());
                if access.is_none() && !self.has_saved_credentials_for_mode(AccountAuthMode::OAuth2)
                {
                    return Err("请先完成浏览器 OAuth2 授权".into());
                }
                (
                    AccountSecret {
                        password: None,
                        oauth_access_token: access,
                        oauth_refresh_token: self.acct_oauth_refresh_token.clone(),
                        oauth_expires_at: self.acct_oauth_expires_at,
                        oauth_client_secret: {
                            let s = self.acct_oauth_client_secret.text.trim();
                            (!s.is_empty()).then(|| s.to_owned())
                        },
                    },
                    Some(self.acct_oauth_provider.clone()),
                    Some(client_id),
                )
            }
        };

        let (imap_host, imap_port, imap_tls, pop3_host, pop3_port, pop3_tls) =
            match self.acct_protocol {
                AccountProtocol::Imap => (
                    in_host,
                    in_port,
                    self.acct_tls,
                    String::new(),
                    995,
                    TlsSecurity::ImplicitTls,
                ),
                AccountProtocol::Pop3 => (
                    String::new(),
                    993,
                    TlsSecurity::ImplicitTls,
                    in_host,
                    in_port,
                    self.acct_tls,
                ),
            };

        let smtp_tls = if smtp_port == 587 {
            TlsSecurity::StartTls
        } else {
            self.acct_tls
        };

        let config = AccountConfig {
            protocol: self.acct_protocol,
            imap_host,
            imap_port,
            imap_tls,
            pop3_host,
            pop3_port,
            pop3_tls,
            smtp_host,
            smtp_port,
            smtp_tls,
            username: email,
            auth_mode: self.acct_auth_mode,
            keep_on_server: true,
            oauth_provider,
            oauth_client_id,
        };
        Ok((config, secret))
    }

    pub fn submit_test_connection(&mut self) {
        let (config, secret) = match self.build_account_config() {
            Ok(pair) => pair,
            Err(err) => {
                self.acct_test_status = Some((false, err));
                return;
            }
        };
        if !self.worker.is_enabled() {
            self.acct_test_status = Some((true, "演示模式：参数校验通过".into()));
            return;
        }
        self.acct_busy = true;
        self.acct_test_status = Some((true, "正在测试收发服务器连接…".into()));
        let _ = self.worker.send(UiCommand::TestConnection {
            account_id: self.acct_editing_id.clone(),
            config: Box::new(config),
            secret: Box::new(secret),
        });
    }

    pub fn submit_save_account(&mut self) {
        let (config, secret) = match self.build_account_config() {
            Ok(pair) => pair,
            Err(err) => {
                self.acct_test_status = Some((false, err));
                return;
            }
        };
        let email = self.acct_email.text.trim().to_owned();
        let name = if self.acct_name.text.trim().is_empty() {
            email.clone()
        } else {
            self.acct_name.text.trim().to_owned()
        };
        if !self.worker.is_enabled() {
            self.acct_test_status =
                Some((false, "当前为演示模式，请正常启动以保存真实账号".into()));
            return;
        }
        self.acct_busy = true;
        let _ = self.worker.send(UiCommand::SaveAccount {
            id: self.acct_editing_id.clone(),
            name,
            email,
            config: Box::new(config),
            secret: Box::new(secret),
        });
    }

    // --- Compose ---
    pub fn open_compose_tab(&mut self, to_prefill: &str, subject_prefill: &str) {
        self.open_compose_with_quote(to_prefill, subject_prefill, None, "");
    }

    pub fn open_compose_with_quote(
        &mut self,
        to_prefill: &str,
        subject_prefill: &str,
        in_reply_to: Option<String>,
        quote_text: &str,
    ) {
        let id = format!("tab-compose-{}", self.next_compose_num);
        self.next_compose_num += 1;
        let title = if subject_prefill.is_empty() {
            "写邮件".to_owned()
        } else {
            format!("写邮件: {}", truncate_chars(subject_prefill, 10))
        };
        self.tabs.push(TabItem {
            id: id.clone(),
            title,
            kind: TabKind::Compose,
            closable: true,
        });
        self.active_tab_id = id;
        self.active_rail = RailModule::Mail;
        self.compose_to.replace_text(to_prefill);
        self.compose_cc.replace_text("");
        self.compose_bcc.replace_text("");
        self.compose_subject.replace_text(subject_prefill);
        let initial_body = if let Some(sig) = self.signatures.iter().find(|s| s.is_default) {
            let sig_plain = strip_html_tags(&sig.html_body);
            if sig_plain.is_empty() {
                quote_text.to_owned()
            } else if quote_text.is_empty() {
                format!("\n\n{sig_plain}")
            } else {
                format!("\n\n{sig_plain}{quote_text}")
            }
        } else {
            quote_text.to_owned()
        };
        self.compose_body = TextEdit::new(&initial_body).rich().allow_color(true);
        self.compose_in_reply_to = in_reply_to;
        self.compose_html_mode = false;
        self.compose_attach_path.replace_text("");
        self.compose_attachments.clear();
        self.status_notice = None;
    }

    pub fn reply_to_selected(&mut self, reply_all: bool) {
        let Some(detail) = self.selected_detail.clone() else {
            return;
        };
        let subject = if detail.summary.subject.starts_with("Re:") {
            detail.summary.subject.clone()
        } else {
            format!("Re: {}", detail.summary.subject)
        };
        let quote = format!(
            "\n\n--- 原始邮件 ---\n发件人: {} <{}>\n主题: {}\n\n{}",
            detail.summary.from_name,
            detail.summary.from_addr,
            detail.summary.subject,
            detail.text_body
        );
        self.open_compose_with_quote(
            &detail.summary.from_addr,
            &subject,
            Some(detail.summary.message_id.clone()),
            &quote,
        );
        if reply_all {
            let my_email = self
                .active_account()
                .map(|a| a.email.to_ascii_lowercase())
                .unwrap_or_default();
            let sender_lower = detail.summary.from_addr.to_ascii_lowercase();
            let mut seen = HashSet::new();
            let mut cc_merged = Vec::new();
            for addr in detail.summary.to_addrs.iter().chain(detail.cc_addrs.iter()) {
                let lower = addr.trim().to_ascii_lowercase();
                if lower.is_empty() || lower == my_email || lower == sender_lower {
                    continue;
                }
                if seen.insert(lower) {
                    cc_merged.push(addr.trim().to_owned());
                }
            }
            if !cc_merged.is_empty() {
                self.compose_cc.replace_text(cc_merged.join(", "));
            }
        }
    }

    pub fn forward_selected(&mut self) {
        let Some(detail) = self.selected_detail.clone() else {
            return;
        };
        let subject = format!("Fwd: {}", detail.summary.subject);
        let quote = format!(
            "\n\n--- 转发邮件 ---\n发件人: {} <{}>\n主题: {}\n\n{}",
            detail.summary.from_name,
            detail.summary.from_addr,
            detail.summary.subject,
            detail.text_body
        );
        self.open_compose_with_quote("", &subject, None, &quote);
        let blobs = BlobStore::new(self.resolved_blobs_dir()).ok();
        for att in &detail.attachments {
            if att.is_inline {
                continue;
            }
            let data = blobs
                .as_ref()
                .and_then(|b| b.get(&att.blob_hash).ok())
                .or_else(|| {
                    (!self.persistent_mode)
                        .then(|| format!("[演示附件占位: {}]", att.filename).into_bytes())
                });
            if let Some(bytes) = data {
                self.compose_attachments.push(DraftAttachment {
                    filename: att.filename.clone(),
                    content_type: att.content_type.clone(),
                    data: bytes,
                });
            }
        }
    }

    pub fn close_tab(&mut self, tab_id: &str) {
        if let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id && t.closable) {
            self.tabs.remove(pos);
            if self.active_tab_id == tab_id {
                self.active_tab_id = self
                    .tabs
                    .last()
                    .map(|t| t.id.clone())
                    .unwrap_or_else(|| "tab-mailbox".into());
            }
        }
    }

    pub fn toggle_compose_mark(&mut self, mark: Mark) {
        self.compose_body.toggle_mark(mark);
    }

    pub fn set_compose_accent_color(&mut self, hex: Option<&str>) {
        self.compose_body.set_color(hex);
    }

    pub fn apply_selected_signature(&mut self, sig_id: &str) {
        self.selected_sig_id = Some(sig_id.to_owned());
        if let Some(sig) = self.signatures.iter().find(|s| s.id == sig_id) {
            let plain = strip_html_tags(&sig.html_body);
            let current = self.compose_body.text.clone();
            if !current.contains(plain.trim()) {
                self.compose_body
                    .replace_text(format!("{current}\n\n{}", plain.trim()));
            }
        }
    }

    pub fn add_attachment_from_path(&mut self) {
        let raw_path = self.compose_attach_path.text.trim().to_owned();
        if raw_path.is_empty() {
            return;
        }
        let path = Path::new(&raw_path);
        let Ok(meta) = fs::metadata(path) else {
            self.status_notice = Some(format!("附件文件不存在：{raw_path}"));
            return;
        };
        if !meta.is_file() {
            self.status_notice = Some("附件路径必须是普通文件".into());
            return;
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            self.status_notice = Some("单个附件不能超过 25 MB".into());
            return;
        }
        let Ok(data) = fs::read(path) else {
            self.status_notice = Some("读取附件文件失败".into());
            return;
        };
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "attachment.bin".into());
        self.compose_attachments.push(DraftAttachment {
            filename,
            content_type: "application/octet-stream".into(),
            data,
        });
        self.compose_attach_path.replace_text("");
    }

    pub fn remove_attachment(&mut self, index: usize) {
        if index < self.compose_attachments.len() {
            self.compose_attachments.remove(index);
        }
    }

    pub fn build_compose_draft(&self) -> ComposeDraft {
        let (from_name, from_addr) = self
            .effective_compose_account()
            .map(|a| (a.name.clone(), a.email.clone()))
            .unwrap_or_default();
        let to_addrs = parse_addr_list(&self.compose_to.text);
        let cc_addrs = parse_addr_list(&self.compose_cc.text);
        let bcc_addrs = parse_addr_list(&self.compose_bcc.text);
        let subject = self.compose_subject.text.trim().to_owned();
        let html_body = if self.compose_html_mode {
            Some(self.compose_body.text.clone())
        } else {
            Some(self.compose_body.to_html())
        };
        ComposeDraft {
            from_name,
            from_addr,
            to_addrs,
            cc_addrs,
            bcc_addrs,
            subject,
            text_body: self.compose_body.text.clone(),
            html_body,
            in_reply_to: self.compose_in_reply_to.clone(),
            attachments: self.compose_attachments.clone(),
        }
    }

    pub fn save_compose_draft(&mut self) {
        let Some(account_id) = self.effective_compose_account().map(|a| a.id.clone()) else {
            self.status_notice = Some("请先添加邮箱账号".into());
            return;
        };
        let draft = self.build_compose_draft();
        if self.worker.is_enabled() {
            let _ = self.worker.send(UiCommand::SaveDraft {
                account_id,
                draft: Box::new(draft),
            });
            self.status_notice = Some("正在保存草稿…".into());
        } else if let Ok(id) = self.db.save_draft(&account_id, &draft, self.now_ts()) {
            self.refresh_counts();
            self.status_notice = Some(format!("草稿已保存（{id}）"));
        }
    }

    pub fn schedule_compose_send(&mut self) {
        let Some(account_id) = self.effective_compose_account().map(|a| a.id.clone()) else {
            self.status_notice = Some("请先添加邮箱账号".into());
            return;
        };
        let draft = self.build_compose_draft();
        if draft.to_addrs.is_empty() && draft.cc_addrs.is_empty() && draft.bcc_addrs.is_empty() {
            self.status_notice = Some("请先填写收件人、抄送或密送邮箱".into());
            return;
        }
        let mins: i64 = match self.compose_schedule_mins.text.trim().parse::<i64>() {
            Ok(m) if (1..=43_200).contains(&m) => m,
            _ => {
                self.status_notice = Some("定时分钟数须在 1–43200 之间".into());
                return;
            }
        };
        let now = self.now_ts();
        let send_at = now + mins * 60;
        match self.db.enqueue_scheduled_send(
            &account_id,
            &draft,
            self.compose_tracking,
            send_at,
            now,
        ) {
            Ok((_, outbox_msg_id)) => {
                let active = self.active_tab_id.clone();
                self.close_tab(&active);
                self.refresh_counts();
                if let Some(outbox) = self
                    .db
                    .find_folder_by_role(&account_id, FolderRole::Outbox)
                    .ok()
                    .flatten()
                {
                    self.select_folder(outbox);
                    self.select_message_without_marking(&outbox_msg_id);
                }
                self.status_notice = Some(format!("已加入定时发送（{mins} 分钟后投递）"));
            }
            Err(e) => self.status_notice = Some(format!("创建定时发送失败：{e}")),
        }
    }

    pub fn cancel_selected_scheduled_send(&mut self) {
        let Some(msg_id) = self.selected_msg_id.clone() else {
            return;
        };
        let Some(sched) = self.db.find_scheduled_by_outbox_msg(&msg_id).ok().flatten() else {
            return;
        };
        match self.db.cancel_scheduled_send(&sched.id) {
            Ok(true) => {
                self.refresh_counts();
                self.select_first_visible_or_clear();
                self.status_notice = Some("已取消定时发送".into());
            }
            Ok(false) => self.status_notice = Some("该定时任务已在发送或已结束".into()),
            Err(e) => self.status_notice = Some(format!("取消定时发送失败：{e}")),
        }
    }

    pub fn send_compose(&mut self) {
        let Some(account_id) = self.effective_compose_account().map(|a| a.id.clone()) else {
            self.status_notice = Some("请先添加邮箱账号".into());
            return;
        };
        let draft = self.build_compose_draft();
        if draft.to_addrs.is_empty() {
            self.status_notice = Some("请先填写收件人邮箱".into());
            return;
        }
        if self.worker.is_enabled() {
            self.status_notice = Some("正在通过 SMTP 发送…".into());
            let _ = self.worker.send(UiCommand::SendDraft {
                account_id,
                draft: Box::new(draft),
                enable_tracking: self.compose_tracking,
            });
            return;
        }
        // Demo mode persists directly to local Sent folder.
        let msg_id = format!("msg-{}", Uuid::new_v4());
        let sent_folder = self
            .db
            .find_folder_by_role(&account_id, FolderRole::Sent)
            .ok()
            .flatten()
            .unwrap_or_else(|| "fld-sent".into());
        let track_id = self
            .compose_tracking
            .then(|| format!("trk-{}", Uuid::new_v4()));
        let to_vec: Vec<String> = draft.to_addrs.iter().map(|(_, a)| a.clone()).collect();
        let cc_vec: Vec<String> = draft.cc_addrs.iter().map(|(_, a)| a.clone()).collect();
        let snippet = truncate_chars(draft.text_body.trim(), 48);
        let subj = if draft.subject.is_empty() {
            "(无主题)".to_owned()
        } else {
            draft.subject.clone()
        };
        let msg = NewMessage {
            id: &msg_id,
            account_id: &account_id,
            folder_id: &sent_folder,
            message_id: &format!("<{msg_id}@example.com>"),
            thread_id: draft.in_reply_to.as_deref().unwrap_or(&msg_id),
            in_reply_to: draft.in_reply_to.as_deref(),
            from_name: &draft.from_name,
            from_addr: &draft.from_addr,
            to_addrs: &to_vec,
            cc_addrs: &cc_vec,
            subject: &subj,
            snippet: &snippet,
            text_body: &draft.text_body,
            html_body: draft.html_body.as_deref(),
            raw_blob_hash: None,
            sent_at: self.now_ts(),
            size_bytes: (subj.len() + draft.text_body.len() + 256) as i64,
            is_read: true,
            is_flagged: false,
            track_id: track_id.as_deref(),
            attachments: &[],
        };
        if self.db.insert_message(&msg).is_ok() {
            let active = self.active_tab_id.clone();
            self.close_tab(&active);
            self.refresh_counts();
            self.select_folder(sent_folder);
            self.open_message(&msg_id);
            self.status_notice = Some("已保存至「已发邮件」（演示模式）".into());
        }
    }

    pub fn active_tab_kind(&self) -> TabKind {
        self.tabs
            .iter()
            .find(|t| t.id == self.active_tab_id)
            .map(|t| t.kind.clone())
            .unwrap_or(TabKind::Mailbox)
    }

    pub fn select_tag(&mut self, tag_id: String) {
        self.active_rail = RailModule::Mail;
        self.active_tab_id = "tab-mailbox".into();
        self.selection = SidebarSelection::Tag(tag_id);
        self.list_page_offset = 0;
        self.checked_msg_ids.clear();
        self.show_move_picker = false;
        self.search_edit.replace_text("");
        self.select_first_visible_or_clear();
    }

    pub fn toggle_tag_on_selected(&mut self, tag_id: &str) {
        let Some(id) = self.selected_msg_id.clone() else {
            return;
        };
        let has_tag = self
            .selected_detail
            .as_ref()
            .is_some_and(|d| d.summary.tags.iter().any(|t| t.id == tag_id));
        let res = if has_tag {
            self.db.remove_tag_from_message(&id, tag_id)
        } else {
            self.db.add_tag_to_message(&id, tag_id)
        };
        if res.is_ok() {
            self.selected_detail = self.db.get_message_detail(&id).ok().flatten();
            self.refresh_counts();
        }
    }

    pub fn save_current_search_as_folder(&mut self) {
        let q = self.search_edit.text.trim().to_owned();
        if q.is_empty() {
            self.status_notice = Some("请先输入搜索关键词".into());
            return;
        }
        let ss = SavedSearch {
            id: format!("ss-{}", Uuid::new_v4().simple()),
            name: truncate_chars(&q, 12),
            kind: SavedSearchKind::Custom(q.clone()),
            query: q,
            sort_order: (self.saved_searches.len() + 1) as i64,
        };
        if self.db.upsert_saved_search(&ss).is_ok() {
            self.saved_searches = self.db.list_saved_searches().unwrap_or_default();
            self.status_notice = Some(format!("已保存搜索夹「{}」", ss.name));
        }
    }

    pub fn select_contact(&mut self, contact_id: String) {
        self.selected_contact_id = Some(contact_id);
        self.reload_selected_contact_details();
    }

    pub fn create_contact(&mut self) {
        let email = self.new_contact_email.text.trim().to_owned();
        if !email.contains('@') {
            self.status_notice = Some("请输入有效客户邮箱".into());
            return;
        }
        let name = if self.new_contact_name.text.trim().is_empty() {
            email.clone()
        } else {
            self.new_contact_name.text.trim().to_owned()
        };
        let company = (!self.new_contact_company.text.trim().is_empty())
            .then(|| self.new_contact_company.text.trim().to_owned());
        let group_id = if !self.new_contact_group.text.trim().is_empty() {
            let gname = self.new_contact_group.text.trim().to_owned();
            if let Some(g) = self.contact_groups.iter().find(|g| g.name == gname) {
                Some(g.id.clone())
            } else {
                let gid = format!("grp-{}", Uuid::new_v4().simple());
                let _ = self.db.upsert_contact_group(&ContactGroup {
                    id: gid.clone(),
                    name: gname,
                });
                Some(gid)
            }
        } else {
            None
        };
        let editing = self.crm_editing_contact_id.take();
        let is_edit = editing.is_some();
        let cid = editing
            .or_else(|| {
                self.db
                    .find_contact_by_email(&email)
                    .ok()
                    .flatten()
                    .map(|c| c.id)
            })
            .unwrap_or_else(|| format!("ct-{}", Uuid::new_v4().simple()));
        if self
            .db
            .upsert_contact(&Contact {
                id: cid.clone(),
                name,
                email,
                company,
                group_id,
            })
            .is_ok()
        {
            self.new_contact_name.replace_text("");
            self.new_contact_email.replace_text("");
            self.new_contact_company.replace_text("");
            self.new_contact_group.replace_text("");
            self.selected_contact_id = Some(cid);
            self.reload_contacts();
            self.status_notice = Some(if is_edit {
                "客户已更新".into()
            } else {
                "客户已保存".into()
            });
        }
    }

    pub fn start_edit_contact(&mut self, id: &str) {
        if let Some(c) = self.contacts.iter().find(|c| c.id == id).cloned() {
            self.crm_editing_contact_id = Some(c.id);
            self.new_contact_name.replace_text(&c.name);
            self.new_contact_email.replace_text(&c.email);
            self.new_contact_company
                .replace_text(c.company.as_deref().unwrap_or(""));
            let gname = c
                .group_id
                .as_deref()
                .and_then(|gid| {
                    self.contact_groups
                        .iter()
                        .find(|g| g.id == gid)
                        .map(|g| g.name.as_str())
                })
                .unwrap_or("");
            self.new_contact_group.replace_text(gname);
        }
    }

    pub fn delete_selected_contact(&mut self) {
        let Some(cid) = self.selected_contact_id.clone() else {
            return;
        };
        if self.db.delete_contact(&cid).is_ok() {
            if self.crm_editing_contact_id.as_deref() == Some(cid.as_str()) {
                self.crm_editing_contact_id = None;
            }
            self.selected_contact_id = None;
            self.contact_notes.clear();
            self.contact_correspondence.clear();
            self.reload_contacts();
            self.status_notice = Some("已删除客户".into());
        }
    }

    pub fn add_note_to_selected_contact(&mut self) {
        let Some(cid) = self.selected_contact_id.clone() else {
            return;
        };
        let content = self.new_contact_note.text.trim().to_owned();
        if content.is_empty() {
            return;
        }
        if self
            .db
            .add_contact_note(&cid, &content, self.now_ts())
            .is_ok()
        {
            self.new_contact_note.replace_text("");
            self.reload_selected_contact_details();
            self.status_notice = Some("已添加跟进备注".into());
        }
    }

    pub fn import_contacts_from_csv(&mut self) {
        let path_s = self.crm_csv_path.text.trim().to_owned();
        if path_s.is_empty() {
            self.status_notice = Some("请输入 CSV 文件路径".into());
            return;
        }
        match import_contacts_csv(&self.db, Path::new(&path_s)) {
            Ok(n) => {
                self.reload_contacts();
                self.status_notice = Some(format!("已导入 {n} 位客户"));
            }
            Err(e) => self.status_notice = Some(format!("导入失败：{e}")),
        }
    }

    pub fn export_contacts_to_csv(&mut self) {
        let path_s = self.crm_csv_path.text.trim().to_owned();
        if path_s.is_empty() {
            self.status_notice = Some("请输入目标 CSV 路径".into());
            return;
        }
        match export_contacts_csv(&self.db, Path::new(&path_s)) {
            Ok(n) => self.status_notice = Some(format!("已导出 {n} 位客户至 {path_s}")),
            Err(e) => self.status_notice = Some(format!("导出失败：{e}")),
        }
    }

    pub fn cycle_rule_action_kind(&mut self) {
        self.rule_action_kind = (self.rule_action_kind + 1) % 4;
    }

    pub fn rule_action_label(&self) -> &'static str {
        match self.rule_action_kind {
            1 => "标为已读",
            2 => "标为旗标",
            3 => "移入垃圾箱",
            _ => "自动打标",
        }
    }

    pub fn create_quick_rule(&mut self) {
        let kw = self.rule_keyword.text.trim().to_owned();
        if kw.is_empty() {
            self.status_notice = Some("请输入匹配关键词".into());
            return;
        }
        let name = if self.rule_name.text.trim().is_empty() {
            format!("包含「{kw}」自动打标")
        } else {
            self.rule_name.text.trim().to_owned()
        };
        let default_tag = self
            .tags
            .first()
            .map(|t| t.id.clone())
            .unwrap_or_else(|| "tag-vip".into());
        let rule = MailRule {
            id: format!("rule-{}", Uuid::new_v4().simple()),
            name,
            account_id: self.active_account().map(|a| a.id.clone()),
            mode: MatchMode::Any,
            conditions: vec![
                RuleCondition {
                    field: RuleField::Subject,
                    op: RuleOp::Contains,
                    value: kw.clone(),
                },
                RuleCondition {
                    field: RuleField::From,
                    op: RuleOp::Contains,
                    value: kw,
                },
            ],
            actions: vec![match self.rule_action_kind {
                1 => RuleAction::MarkRead,
                2 => RuleAction::MarkFlagged,
                3 => {
                    let spam_id = self
                        .active_account()
                        .and_then(|a| {
                            self.db
                                .find_folder_by_role(&a.id, FolderRole::Spam)
                                .ok()
                                .flatten()
                        })
                        .unwrap_or_else(|| "fld-spam".into());
                    RuleAction::MoveToFolder(spam_id)
                }
                _ => RuleAction::AddTag(default_tag),
            }],
            enabled: true,
            priority: 20,
        };
        if save_rule(&self.db, &rule).is_ok() {
            self.rule_name.replace_text("");
            self.rule_keyword.replace_text("");
            self.rules = list_rules(&self.db).unwrap_or_default();
            self.status_notice = Some("规则已创建".into());
        }
    }

    pub fn toggle_rule(&mut self, rule_id: &str) {
        if let Some(r) = self.rules.iter().find(|r| r.id == rule_id) {
            let next = !r.enabled;
            let _ = self.db.set_rule_enabled(rule_id, next);
            self.rules = list_rules(&self.db).unwrap_or_default();
        }
    }

    pub fn delete_rule(&mut self, rule_id: &str) {
        let _ = self.db.delete_rule(rule_id);
        self.rules = list_rules(&self.db).unwrap_or_default();
    }

    pub fn run_rules_on_inbox(&mut self) {
        let Some(acc_id) = self.active_account().map(|a| a.id.clone()) else {
            return;
        };
        let Some(inbox) = self
            .db
            .find_folder_by_role(&acc_id, FolderRole::Inbox)
            .ok()
            .flatten()
        else {
            return;
        };
        match run_rules_on_folder(&self.db, &inbox) {
            Ok(rep) => {
                self.refresh_counts();
                if let Some(mid) = self.selected_msg_id.clone() {
                    self.selected_detail = self.db.get_message_detail(&mid).ok().flatten();
                }
                self.status_notice = Some(format!(
                    "规则执行完成：评估 {} 封，命中 {} 条，执行 {} 次动作",
                    rep.evaluated_messages, rep.matched_rules, rep.executed_actions
                ));
            }
            Err(e) => self.status_notice = Some(format!("规则执行失败：{e}")),
        }
    }

    fn resolved_blobs_dir(&self) -> PathBuf {
        self.storage_paths
            .as_ref()
            .map(|p| p.blobs_dir.clone())
            .unwrap_or_else(|| std::env::temp_dir().join("rustmail-demo-blobs"))
    }

    pub fn import_mail_file(&mut self) {
        let path_s = self.io_file_path.text.trim().to_owned();
        let Some(acc_id) = self.active_account().map(|a| a.id.clone()) else {
            self.status_notice = Some("请先绑定邮箱账号".into());
            return;
        };
        let Some(inbox) = self
            .db
            .find_folder_by_role(&acc_id, FolderRole::Inbox)
            .ok()
            .flatten()
        else {
            return;
        };
        let Ok(blobs) = BlobStore::new(self.resolved_blobs_dir()) else {
            self.status_notice = Some("无法打开 Blob 存储".into());
            return;
        };
        let path = Path::new(&path_s);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let res = if ext == "eml" {
            import_eml_file(&mut self.db, &blobs, &acc_id, &inbox, path).map(|_| 1)
        } else {
            import_mbox_file(&mut self.db, &blobs, &acc_id, &inbox, path)
        };
        match res {
            Ok(n) => {
                self.refresh_counts();
                self.status_notice = Some(format!("已导入 {n} 封邮件"));
            }
            Err(e) => self.status_notice = Some(format!("导入失败：{e}")),
        }
    }

    pub fn export_current_folder_mbox(&mut self) {
        let path_s = self.io_file_path.text.trim().to_owned();
        let SidebarSelection::Folder(fid) = self.selection.clone() else {
            self.status_notice = Some("请先在左侧选中具体文件夹".into());
            return;
        };
        let Ok(blobs) = BlobStore::new(self.resolved_blobs_dir()) else {
            self.status_notice = Some("无法打开 Blob 存储".into());
            return;
        };
        match export_folder_to_mbox(&self.db, &blobs, &fid, Path::new(&path_s)) {
            Ok(n) => self.status_notice = Some(format!("已导出 {n} 封邮件至 {path_s}")),
            Err(e) => self.status_notice = Some(format!("导出失败：{e}")),
        }
    }

    pub fn create_backup(&mut self) {
        let path_s = self.backup_zip_path.text.trim().to_owned();
        if path_s.is_empty() {
            self.status_notice = Some("请输入备份 ZIP 路径".into());
            return;
        }
        let blobs_dir = self.resolved_blobs_dir();
        match create_backup_zip(&self.db, &blobs_dir, Path::new(&path_s), self.now_ts()) {
            Ok(m) => {
                self.status_notice = Some(format!(
                    "备份完成：包含 {} 个 Blob（SHA256 {}…）",
                    m.blob_count,
                    &m.db_sha256[..8]
                ));
            }
            Err(e) => self.status_notice = Some(format!("备份失败：{e}")),
        }
    }

    pub fn create_portable_bundle(&mut self) {
        let mut path_s = self.backup_zip_path.text.trim().to_owned();
        if path_s.is_empty() {
            let base = self
                .storage_paths
                .as_ref()
                .and_then(|p| p.data_dir.parent())
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            let default_path = base.join("rustmail-portable.zip");
            path_s = default_path.display().to_string();
            self.backup_zip_path.replace_text(path_s.clone());
        }
        let exe_path = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                self.status_notice = Some(format!("便携打包失败：无法定位当前程序：{e}"));
                return;
            }
        };
        let blobs_dir = self.resolved_blobs_dir();
        let enc_key_path = self
            .storage_paths
            .as_ref()
            .map(|p| p.enc_key_path.as_path())
            .filter(|p| p.is_file());
        match create_portable_bundle_zip(
            &self.db,
            &blobs_dir,
            &exe_path,
            enc_key_path,
            self.master_key.as_ref(),
            Path::new(&path_s),
            self.now_ts(),
        ) {
            Ok(report) => {
                let key_tip = match report.key_included {
                    PortableKeyInclusion::EncryptedMasterKey => "主密码加密密钥",
                    PortableKeyInclusion::PlainPortableKey => "便携随身密钥",
                    PortableKeyInclusion::None => "演示无密钥",
                };
                self.status_notice = Some(format!(
                    "便携包已生成：{}（含 {} + {} 个 Blob + {key_tip}）",
                    path_s, report.executable_included, report.manifest.blob_count
                ));
            }
            Err(e) => self.status_notice = Some(format!("便携打包失败：{e}")),
        }
    }

    pub fn restore_backup(&mut self) {
        let Some(paths) = self.storage_paths.clone() else {
            self.status_notice = Some("演示模式不支持原地还原，请正常启动".into());
            return;
        };
        let path_s = self.backup_zip_path.text.trim().to_owned();
        if path_s.is_empty() {
            self.status_notice = Some("请输入备份 ZIP 路径".into());
            return;
        }
        match restore_backup_zip(Path::new(&path_s), &paths) {
            Ok(m) => {
                if let Ok(reopened) = MailDb::open(&paths.db_path) {
                    self.db = reopened;
                }
                let prev_waker = self.worker.take_waker();
                match load_platform_master_key(&paths) {
                    Ok(MasterKeyLoadState::Unlocked { key, mode }) => {
                        let new_worker = WorkerHandle::spawn(paths.clone(), *key.as_bytes());
                        if let Some(w) = prev_waker {
                            new_worker.set_waker(w);
                        }
                        self.worker = new_worker;
                        self.master_key = Some(key);
                        self.key_store_mode = mode;
                        self.vault_locked = false;
                    }
                    Ok(MasterKeyLoadState::LockedByPassword) => {
                        let new_worker = WorkerHandle::disabled();
                        if let Some(w) = prev_waker {
                            new_worker.set_waker(w);
                        }
                        self.worker = new_worker;
                        self.master_key = None;
                        self.key_store_mode = KeyStoreMode::ManualMasterPassword;
                        self.vault_locked = true;
                    }
                    Err(_) => {
                        if let Some(w) = prev_waker {
                            self.worker.set_waker(w);
                        }
                    }
                }
                self.selected_msg_id = None;
                self.selected_detail = None;
                self.checked_msg_ids.clear();
                self.refresh_counts();
                self.status_notice = Some(format!("还原成功（{} 个 Blob）", m.blob_count));
            }
            Err(e) => self.status_notice = Some(format!("还原失败：{e}")),
        }
    }

    pub fn export_attachment(&mut self, att_id: &str) {
        let dir_s = self.attach_export_dir.text.trim().to_owned();
        let target_dir = if dir_s.is_empty() {
            std::env::temp_dir().join("rustmail-exports")
        } else {
            PathBuf::from(&dir_s)
        };
        let Ok(Some(meta)) = self.db.get_attachment(att_id) else {
            self.status_notice = Some("未找到附件记录".into());
            return;
        };
        let Ok(blobs) = BlobStore::new(self.resolved_blobs_dir()) else {
            return;
        };
        if let Ok(data) = blobs.get(&meta.blob_hash) {
            let _ = fs::create_dir_all(&target_dir);
            let safe_name = sanitize_export_filename(&meta.filename);
            let out = target_dir.join(safe_name);
            match fs::write(&out, data) {
                Ok(()) => self.status_notice = Some(format!("附件已导出至 {}", out.display())),
                Err(e) => self.status_notice = Some(format!("导出失败：{e}")),
            }
        } else {
            self.status_notice = Some("附件 Blob 内容不在本地（演示占位附件）".into());
        }
    }

    fn build_l2_document_for_selected(&self) -> Option<L2DocumentParts> {
        let detail = self.selected_detail.as_ref()?;
        let html = detail.html_body.as_deref()?;
        let mut cid_map = HashMap::new();
        if let Ok(blobs) = BlobStore::new(self.resolved_blobs_dir()) {
            for att in &detail.attachments {
                if let Some(cid) = att.content_id.as_deref()
                    && let Ok(bytes) = blobs.get(&att.blob_hash)
                {
                    cid_map.insert(cid.to_owned(), (att.content_type.clone(), bytes));
                }
            }
        }
        let sanitized = sanitize_email_html(html, self.show_remote_images);
        Some((detail.summary.id.clone(), sanitized, cid_map))
    }

    pub fn toggle_l2_embedded(&mut self) {
        if self.show_l2_embedded {
            self.show_l2_embedded = false;
            self.l2_host.clear();
            return;
        }
        let Some((msg_id, sanitized, cid_map)) = self.build_l2_document_for_selected() else {
            self.status_notice = Some("当前邮件无 HTML 正文".into());
            return;
        };
        let doc = rustmail_core::html::inline_cid_images(&sanitized.sandbox_document, &cid_map);
        self.show_raw_view = false;
        self.show_l2_embedded = true;
        self.l2_host.set_document(&msg_id, doc);
    }

    pub fn open_l2_sandbox_preview(&mut self) {
        let Some((msg_id, sanitized, cid_map)) = self.build_l2_document_for_selected() else {
            self.status_notice = Some("当前邮件无 HTML 正文".into());
            return;
        };
        match crate::renderer::export_sandbox_preview_with_cids(&sanitized, &msg_id, &cid_map) {
            Ok(path) => {
                if self.persistent_mode {
                    crate::renderer::open_in_os_viewer(&path);
                }
                let mode = if crate::renderer::l2_native_webview_supported() {
                    "已导出 L2 沙箱 HTML"
                } else {
                    "已生成 L2 严格 CSP 只读沙箱文件"
                };
                self.status_notice = Some(format!("{mode}：{}", path.display()));
            }
            Err(e) => self.status_notice = Some(format!("L2 导出失败：{e}")),
        }
    }

    pub fn folder_display_title(&self) -> String {
        match &self.selection {
            SidebarSelection::Folder(id) => self
                .folders_by_account
                .values()
                .flatten()
                .find(|f| &f.id == id)
                .map(|f| f.name.clone())
                .unwrap_or_else(|| "已收邮件".into()),
            SidebarSelection::SavedSearch(SavedSearchKind::TodayUnread) => "今天未读".into(),
            SidebarSelection::SavedSearch(SavedSearchKind::UnrepliedThreeDays) => {
                "三天内未回复".into()
            }
            SidebarSelection::SavedSearch(SavedSearchKind::Custom(q)) => format!("搜索：{q}"),
            SidebarSelection::Tag(tid) => self
                .tags
                .iter()
                .find(|t| &t.id == tid)
                .map(|t| format!("标签：{}", t.name))
                .unwrap_or_else(|| "标签".into()),
        }
    }

    // --- M4: Campaigns ---
    pub fn reload_campaigns(&mut self) {
        self.campaigns = self.db.list_campaigns().unwrap_or_default();
        if self.selected_campaign_id.is_none() {
            self.selected_campaign_id = self.campaigns.first().map(|c| c.id.clone());
        } else if let Some(ref sel) = self.selected_campaign_id
            && !self.campaigns.iter().any(|c| &c.id == sel)
        {
            self.selected_campaign_id = self.campaigns.first().map(|c| c.id.clone());
        }
        self.campaign_recipients_view = match self.selected_campaign_id.as_deref() {
            Some(id) => self
                .db
                .list_campaign_recipients(id, 50, 0)
                .unwrap_or_default(),
            None => Vec::new(),
        };
    }

    pub fn select_campaign(&mut self, campaign_id: String) {
        self.selected_campaign_id = Some(campaign_id.clone());
        self.campaign_recipients_view = self
            .db
            .list_campaign_recipients(&campaign_id, 50, 0)
            .unwrap_or_default();
    }

    pub fn load_campaign_file(&mut self) {
        let raw = self.campaign_data_path.text.trim().to_owned();
        if raw.is_empty() {
            self.status_notice = Some("请输入 CSV/TSV/Excel 文件路径".into());
            return;
        }
        match load_tabular_file(Path::new(&raw)) {
            Ok(ds) => {
                self.campaign_email_col =
                    auto_detect_email_column(&ds.headers).or_else(|| ds.headers.first().cloned());
                self.campaign_attach_col = ds
                    .headers
                    .iter()
                    .find(|h| {
                        let l = h.to_ascii_lowercase();
                        l.contains("附件") || l.contains("attach")
                    })
                    .cloned();
                let count = ds.rows.len();
                self.campaign_loaded_dataset = ds;
                self.campaign_preview_idx = 0;
                self.status_notice = Some(format!("已导入 {count} 行数据，请核对预览后入队"));
            }
            Err(e) => self.status_notice = Some(format!("表格导入失败：{e}")),
        }
    }

    pub fn load_campaign_from_crm(&mut self) {
        let ds = dataset_from_contacts(&self.contacts);
        let count = ds.rows.len();
        self.campaign_email_col = Some("邮箱".into());
        self.campaign_attach_col = None;
        self.campaign_loaded_dataset = ds;
        self.campaign_preview_idx = 0;
        self.status_notice = Some(format!("已从 CRM 载入 {count} 位客户"));
    }

    pub fn load_campaign_from_manual(&mut self) {
        let ds = parse_recipient_lines(&self.campaign_manual_recipients.text);
        let count = ds.rows.len();
        self.campaign_email_col = Some("邮箱".into());
        self.campaign_attach_col = None;
        self.campaign_loaded_dataset = ds;
        self.campaign_preview_idx = 0;
        self.status_notice = Some(format!("已解析 {count} 个收件人"));
    }

    pub fn insert_campaign_var(&mut self, col: &str) {
        let current = self.campaign_body.text.clone();
        self.campaign_body
            .replace_text(format!("{current}{{{{{col}}}}}"));
    }

    pub fn insert_campaign_spintax(&mut self) {
        let current = self.campaign_body.text.clone();
        self.campaign_body
            .replace_text(format!("{current}{{您好|你好|早上好}}"));
    }

    pub fn preview_prev(&mut self) {
        if self.campaign_preview_idx > 0 {
            self.campaign_preview_idx -= 1;
        }
    }

    pub fn preview_next(&mut self) {
        let len = self.campaign_loaded_dataset.rows.len();
        if self.campaign_preview_idx + 1 < len {
            self.campaign_preview_idx += 1;
        }
    }

    pub fn preview_current_campaign_mail(&self) -> Option<RenderedCampaignMail> {
        let rows = &self.campaign_loaded_dataset.rows;
        if rows.is_empty() {
            return None;
        }
        let idx = self.campaign_preview_idx.min(rows.len() - 1);
        let row = &rows[idx];
        let email_col = self.campaign_email_col.as_deref().unwrap_or("邮箱");
        let email = row.get(email_col).map(String::as_str).unwrap_or("");
        let cfg = self.build_campaign_config();
        Some(render_recipient_preview("preview", &cfg, idx, email, row))
    }

    fn build_campaign_config(&self) -> CampaignConfig {
        let per_min = self
            .campaign_rate_per_min
            .text
            .trim()
            .parse::<u32>()
            .unwrap_or(20)
            .max(1);
        let daily = self
            .campaign_daily_quota
            .text
            .trim()
            .parse::<u32>()
            .unwrap_or(1000)
            .max(1);
        let sender_account_ids = if self.campaign_multi_account && self.accounts.len() > 1 {
            self.accounts.iter().map(|a| a.id.clone()).collect()
        } else if let Some(acc) = self.active_account() {
            vec![acc.id.clone()]
        } else {
            Vec::new()
        };
        let text = self.campaign_body.text.clone();
        let html = format!("<p>{}</p>", text.replace('\n', "<br>"));
        CampaignConfig {
            subject_template: self.campaign_subject.text.clone(),
            html_template: html,
            text_template: text,
            sender_account_ids,
            column_mapping: BTreeMap::new(),
            attachment_column: self.campaign_attach_col.clone(),
            enable_tracking: true,
            rate_limit: RateLimitConfig {
                per_minute_per_account: per_min,
                daily_quota_per_account: daily,
                ..RateLimitConfig::default()
            },
        }
    }

    pub fn create_campaign_from_editor(&mut self) {
        let Some(account_id) = self.active_account().map(|a| a.id.clone()) else {
            self.status_notice = Some("请先绑定发信邮箱账号".into());
            return;
        };
        if self.campaign_loaded_dataset.rows.is_empty() {
            if !self.campaign_manual_recipients.text.trim().is_empty() {
                self.load_campaign_from_manual();
            } else {
                self.status_notice = Some("请先导入表格、从客户导入或填写收件人".into());
                return;
            }
        }
        let email_col = self
            .campaign_email_col
            .clone()
            .or_else(|| auto_detect_email_column(&self.campaign_loaded_dataset.headers))
            .unwrap_or_else(|| "邮箱".into());
        let camp_id = format!("camp-{}", Uuid::new_v4().simple());
        let (rcpts, report) =
            build_campaign_recipients(&camp_id, &self.campaign_loaded_dataset, &email_col);
        if rcpts.is_empty() {
            self.status_notice = Some(format!(
                "没有有效收件人（无效 {}，重复 {}）",
                report.invalid, report.duplicate
            ));
            return;
        }
        let name = if self.campaign_name.text.trim().is_empty() {
            format!("群发任务 {}", self.campaigns.len() + 1)
        } else {
            self.campaign_name.text.trim().to_owned()
        };
        let camp = Campaign {
            id: camp_id.clone(),
            account_id,
            name,
            mode: self.campaign_mode,
            status: CampaignStatus::Queued,
            config: self.build_campaign_config(),
            created_at: self.now_ts(),
            stats: CampaignStats::default(),
        };
        match self.db.create_campaign(&camp, &rcpts) {
            Ok(()) => {
                self.campaign_name.replace_text("");
                self.selected_campaign_id = Some(camp_id);
                self.reload_campaigns();
                self.status_notice = Some(format!(
                    "已入队 {} 位收件人（过滤无效 {}，去重 {}）",
                    report.valid, report.invalid, report.duplicate
                ));
            }
            Err(e) => self.status_notice = Some(format!("创建群发任务失败：{e}")),
        }
    }

    pub fn start_or_resume_campaign(&mut self) {
        let Some(camp_id) = self.selected_campaign_id.clone() else {
            return;
        };
        if self.worker.is_enabled() {
            self.campaign_running_id = Some(camp_id.clone());
            let _ = self.worker.send(UiCommand::StartCampaign {
                campaign_id: camp_id,
            });
            self.status_notice = Some("群发任务已在后台限流队列启动".into());
            return;
        }
        // Demo mode runs pending recipients locally through AccountPoolScheduler so UI flow is verifiable offline.
        let Ok(Some(camp)) = self.db.get_campaign(&camp_id) else {
            return;
        };
        let pool = if camp.config.sender_account_ids.is_empty() {
            vec![camp.account_id.clone()]
        } else {
            camp.config.sender_account_ids.clone()
        };
        let now_ms = self.now_ts() * 1000;
        let mut sched = AccountPoolScheduler::new(pool, camp.config.rate_limit.clone(), now_ms);
        let mut sent = 0usize;
        while let Ok(Some(rcpt)) = self.db.claim_next_due_recipient(&camp_id, self.now_ts()) {
            let acc_id = match sched.acquire_account(now_ms) {
                AcquireOutcome::Acquired { account_id, .. } => account_id,
                _ => camp.account_id.clone(),
            };
            sched.record_success(&acc_id, now_ms);
            let _ = self
                .db
                .mark_recipient_sent(&rcpt.id, &acc_id, self.now_ts());
            sent += 1;
        }
        let _ = self
            .db
            .update_campaign_status(&camp_id, CampaignStatus::Completed);
        self.reload_campaigns();
        self.status_notice = Some(format!("演示模式已完成投递：本次发送 {sent} 封"));
    }

    pub fn pause_selected_campaign(&mut self) {
        let Some(camp_id) = self.selected_campaign_id.clone() else {
            return;
        };
        if self.worker.is_enabled() {
            let _ = self.worker.pause_campaign(&camp_id);
            self.status_notice = Some("已请求暂停群发任务".into());
        } else {
            let _ = self
                .db
                .update_campaign_status(&camp_id, CampaignStatus::Paused);
            self.reload_campaigns();
            self.status_notice = Some("已暂停任务".into());
        }
    }

    pub fn retry_failed_selected_campaign(&mut self) {
        let Some(camp_id) = self.selected_campaign_id.clone() else {
            return;
        };
        if let Ok(n) = self.db.retry_failed_recipients(&camp_id) {
            if n > 0 {
                let _ = self
                    .db
                    .update_campaign_status(&camp_id, CampaignStatus::Queued);
            }
            self.reload_campaigns();
            self.status_notice = Some(format!("已将 {n} 条失败记录重新加入待发队列"));
        }
    }

    pub fn retry_single_campaign_recipient(&mut self, recipient_id: &str) {
        if self.db.retry_single_recipient(recipient_id).is_ok() {
            if let Some(camp_id) = self.selected_campaign_id.clone() {
                let _ = self
                    .db
                    .update_campaign_status(&camp_id, CampaignStatus::Queued);
            }
            self.reload_campaigns();
            self.status_notice = Some("已将该收件人重新排入待发队列".into());
        }
    }

    pub fn delete_selected_campaign(&mut self) {
        let Some(camp_id) = self.selected_campaign_id.clone() else {
            return;
        };
        if self.worker.is_enabled() {
            let _ = self.worker.pause_campaign(&camp_id);
        }
        let _ = self.db.delete_campaign(&camp_id);
        self.selected_campaign_id = None;
        self.reload_campaigns();
        self.status_notice = Some("群发任务已删除".into());
    }

    // --- M5: Tracking ---
    pub fn save_tracker_config(&mut self) {
        let grace = self
            .tracker_grace_secs
            .text
            .trim()
            .parse::<i64>()
            .unwrap_or(10)
            .max(0);
        let cfg = TrackerConfig {
            enabled: self.tracker_enabled,
            base_url: self.tracker_base_url.text.trim().to_owned(),
            api_token: self.tracker_api_token.text.trim().to_owned(),
            signing_secret: self.tracker_secret.text.trim().to_owned(),
            self_open_grace_secs: grace,
        };
        match self
            .db
            .save_tracker_config_secure(&cfg, self.master_key.as_ref())
        {
            Ok(()) => self.status_notice = Some("追踪服务端配置已保存".into()),
            Err(e) => self.status_notice = Some(format!("保存追踪配置失败：{e}")),
        }
    }

    pub fn trigger_sync_tracking(&mut self) {
        self.save_tracker_config();
        if self.worker.is_enabled() {
            let _ = self.worker.send(UiCommand::SyncTrackingEvents);
            self.status_notice = Some("正在从追踪服务端拉取互动事件…".into());
        } else {
            self.status_notice = Some("演示模式已刷新本地追踪动态".into());
        }
    }

    // --- M6: AI & MCP ---
    pub fn save_ai_settings(&mut self) {
        let cfg = AiSettings {
            mcp_http_enabled: self.mcp_http_enabled,
            mcp_bind_addr: self.mcp_bind_addr.text.trim().to_owned(),
            mcp_bearer_token: self.mcp_bearer_token.text.trim().to_owned(),
            llm_base_url: self.llm_base_url.text.trim().to_owned(),
            llm_model: self.llm_model.text.trim().to_owned(),
            llm_api_key: self.llm_api_key.text.trim().to_owned(),
        };
        match self
            .db
            .save_ai_settings_secure(&cfg, self.master_key.as_ref())
        {
            Ok(()) => self.status_notice = Some("AI 与 MCP 配置已保存".into()),
            Err(e) => self.status_notice = Some(format!("保存 AI 配置失败：{e}")),
        }
    }

    pub fn toggle_mcp_http_server(&mut self) {
        let target = !self.mcp_http_running;
        self.mcp_http_enabled = target;
        self.save_ai_settings();
        if self.worker.is_enabled() {
            let _ = self
                .worker
                .send(UiCommand::ToggleMcpHttpServer { enable: target });
        } else {
            self.mcp_http_running = target;
            self.status_notice = Some(if target {
                "演示模式：MCP 环回监听开关已开启".into()
            } else {
                "演示模式：MCP 环回监听开关已关闭".into()
            });
        }
    }

    pub fn approve_ai_send(&mut self, approval_id: &str) {
        if self.worker.is_enabled() {
            let _ = self.worker.send(UiCommand::ApproveAiSend {
                approval_id: approval_id.to_owned(),
            });
            self.status_notice = Some("已提交人工批准，正在通过 SMTP 发送…".into());
            return;
        }
        // Demo mode executes the atomic state transition and persists to local Sent folder.
        let Ok(Some(appr)) = self.db.get_ai_approval(approval_id) else {
            return;
        };
        let now = self.now_ts();
        if !self
            .db
            .resolve_ai_approval(approval_id, AiApprovalStatus::Approved, now)
            .unwrap_or(false)
        {
            self.status_notice = Some("审批单已处理，禁止重复发送".into());
            return;
        }
        let acc_id = appr
            .account_id
            .clone()
            .or_else(|| self.active_account().map(|a| a.id.clone()))
            .unwrap_or_else(|| "acc-work".into());
        let sent_folder = self
            .db
            .find_folder_by_role(&acc_id, FolderRole::Sent)
            .ok()
            .flatten()
            .unwrap_or_else(|| "fld-sent".into());
        let msg_id = format!("msg-ai-{}", Uuid::new_v4().simple());
        let to_vec: Vec<String> = appr.draft.to_addrs.iter().map(|(_, a)| a.clone()).collect();
        let cc_vec: Vec<String> = appr.draft.cc_addrs.iter().map(|(_, a)| a.clone()).collect();
        let snippet = truncate_chars(appr.draft.text_body.trim(), 48);
        let _ = self.db.insert_message(&NewMessage {
            id: &msg_id,
            account_id: &acc_id,
            folder_id: &sent_folder,
            message_id: &format!("<{msg_id}@rustmail.local>"),
            thread_id: appr.draft.in_reply_to.as_deref().unwrap_or(&msg_id),
            in_reply_to: appr.draft.in_reply_to.as_deref(),
            from_name: &appr.draft.from_name,
            from_addr: &appr.draft.from_addr,
            to_addrs: &to_vec,
            cc_addrs: &cc_vec,
            subject: &appr.draft.subject,
            snippet: &snippet,
            text_body: &appr.draft.text_body,
            html_body: appr.draft.html_body.as_deref(),
            raw_blob_hash: None,
            sent_at: now,
            size_bytes: appr.draft.text_body.len() as i64 + 256,
            is_read: true,
            is_flagged: false,
            track_id: None,
            attachments: &[],
        });
        let _ = self
            .db
            .resolve_ai_approval(approval_id, AiApprovalStatus::Sent, now);
        let _ = self.db.insert_ai_audit_log(&AiAuditLog {
            id: format!("audit-{}", Uuid::new_v4().simple()),
            client_name: "Human Approver".into(),
            tool_name: "approve_send".into(),
            payload_json: format!(r#"{{"approval_id":"{approval_id}"}}"#),
            result_summary: format!("演示模式人工批准并落盘已发邮件 {msg_id}"),
            created_at: now,
        });
        self.refresh_counts();
        self.status_notice = Some("已批准并保存至「已发邮件」（演示模式）".into());
    }

    pub fn reject_ai_send(&mut self, approval_id: &str) {
        let now = self.now_ts();
        if self
            .db
            .resolve_ai_approval(approval_id, AiApprovalStatus::Rejected, now)
            .unwrap_or(false)
        {
            let _ = self.db.insert_ai_audit_log(&AiAuditLog {
                id: format!("audit-{}", Uuid::new_v4().simple()),
                client_name: "Human Approver".into(),
                tool_name: "reject_send".into(),
                payload_json: format!(r#"{{"approval_id":"{approval_id}"}}"#),
                result_summary: "人工拒绝外部 AI 发信申请".into(),
                created_at: now,
            });
            self.refresh_counts();
            self.status_notice = Some("已拒绝该发信申请".into());
        }
    }

    pub fn run_ai_assist_on_selected(&mut self, kind: AiAssistKind) {
        let (subject, body) = self
            .selected_detail
            .as_ref()
            .map(|d| (d.summary.subject.clone(), d.text_body.clone()))
            .unwrap_or_else(|| ("未选中邮件".into(), "请先在收件箱选中一封邮件。".into()));
        let has_remote =
            !self.llm_base_url.text.trim().is_empty() && !self.llm_api_key.text.trim().is_empty();
        if self.worker.is_enabled() && has_remote {
            self.save_ai_settings();
            self.ai_assist_busy = true;
            let _ = self.worker.send(UiCommand::RunAiAssist {
                kind: kind.as_slug().to_owned(),
                subject,
                body,
            });
        } else {
            let res = offline_assist(kind, &subject, &body);
            self.ai_assist_output = res.output;
            self.ai_assist_model = res.model_label;
            self.ai_assist_busy = false;
        }
    }

    pub fn insert_ai_output_into_compose(&mut self) {
        if self.ai_assist_output.trim().is_empty() {
            return;
        }
        let (to, subj) = self
            .selected_detail
            .as_ref()
            .map(|d| {
                (
                    d.summary.from_addr.clone(),
                    format!("Re: {}", d.summary.subject),
                )
            })
            .unwrap_or_default();
        let text = self.ai_assist_output.clone();
        self.open_compose_tab(&to, &subj);
        self.compose_body.replace_text(text);
    }

    // --- v1.1: Vault unlock, templates, compose sender, draft resume & auto-sync ---
    pub fn effective_compose_account(&self) -> Option<&Account> {
        self.compose_account_id
            .as_deref()
            .and_then(|id| self.accounts.iter().find(|a| a.id == id))
            .or_else(|| self.active_account())
    }

    pub fn set_compose_account(&mut self, account_id: String) {
        self.compose_account_id = Some(account_id);
    }

    pub fn unlock_vault_with_password(&mut self) {
        let Some(paths) = self.storage_paths.clone() else {
            self.vault_locked = false;
            return;
        };
        let pw = self.vault_unlock_password.text.clone();
        match unlock_with_master_password(&paths, &pw) {
            Ok(key) => {
                self.vault_unlock_password.replace_text("");
                let prev_waker = self.worker.take_waker();
                let new_worker = WorkerHandle::spawn(paths, *key.as_bytes());
                if let Some(w) = prev_waker {
                    new_worker.set_waker(w);
                }
                self.worker = new_worker;
                self.master_key = Some(key);
                self.key_store_mode = KeyStoreMode::ManualMasterPassword;
                self.vault_locked = false;
                if let Ok(tcfg) = self.db.load_tracker_config_secure(self.master_key.as_ref()) {
                    self.tracker_enabled = tcfg.enabled;
                    self.tracker_base_url.replace_text(tcfg.base_url);
                    self.tracker_api_token.replace_text(tcfg.api_token);
                    self.tracker_secret.replace_text(tcfg.signing_secret);
                    self.tracker_grace_secs
                        .replace_text(tcfg.self_open_grace_secs.to_string());
                }
                if let Ok(acfg) = self.db.load_ai_settings_secure(self.master_key.as_ref()) {
                    self.mcp_http_enabled = acfg.mcp_http_enabled;
                    self.mcp_bind_addr.replace_text(acfg.mcp_bind_addr);
                    self.mcp_bearer_token.replace_text(acfg.mcp_bearer_token);
                    self.llm_base_url.replace_text(acfg.llm_base_url);
                    self.llm_model.replace_text(acfg.llm_model);
                    self.llm_api_key.replace_text(acfg.llm_api_key);
                }
                self.status_notice = Some("主密码校验通过，凭据库已解锁".into());
            }
            Err(e) => self.status_notice = Some(format!("主密码错误或密钥文件损坏：{e}")),
        }
    }

    pub fn enable_vault_master_password(&mut self) {
        let (Some(paths), Some(key)) = (self.storage_paths.clone(), self.master_key.as_ref())
        else {
            self.status_notice = Some("演示模式不支持启用主密码文件加密".into());
            return;
        };
        let pw = self.vault_new_password.text.clone();
        match enable_master_password(&paths, key, &pw) {
            Ok(()) => {
                self.vault_new_password.replace_text("");
                self.key_store_mode = KeyStoreMode::ManualMasterPassword;
                self.status_notice =
                    Some("已切换为手动主密码保护模式（Argon2id + AES-256-GCM）".into());
            }
            Err(e) => self.status_notice = Some(format!("设置主密码失败：{e}")),
        }
    }

    pub fn disable_vault_master_password(&mut self) {
        let (Some(paths), Some(key)) = (self.storage_paths.clone(), self.master_key.as_ref())
        else {
            return;
        };
        match disable_master_password(&paths, key) {
            Ok(mode) => {
                self.key_store_mode = mode;
                self.status_notice = Some(format!("已切回：{}", mode.label_zh()));
            }
            Err(e) => self.status_notice = Some(format!("停用主密码失败：{e}")),
        }
    }

    pub fn apply_template(&mut self, tpl_id: &str) {
        let Some(tpl) = self.templates.iter().find(|t| t.id == tpl_id).cloned() else {
            return;
        };
        if !tpl.subject.is_empty() && self.compose_subject.text.trim().is_empty() {
            self.compose_subject.replace_text(tpl.subject);
        }
        self.compose_body.replace_text(tpl.html_body);
        self.status_notice = Some(format!("已套用模板「{}」", tpl.name));
    }

    pub fn save_compose_as_template(&mut self) {
        let name = if self.template_name_input.text.trim().is_empty() {
            let s = self.compose_subject.text.trim();
            if s.is_empty() {
                format!("模板 {}", self.templates.len() + 1)
            } else {
                truncate_chars(s, 10)
            }
        } else {
            self.template_name_input.text.trim().to_owned()
        };
        let tpl = MailTemplate {
            id: format!("tpl-{}", Uuid::new_v4().simple()),
            name,
            subject: self.compose_subject.text.trim().to_owned(),
            html_body: self.compose_body.text.clone(),
        };
        if self.db.upsert_template(&tpl).is_ok() {
            self.template_name_input.replace_text("");
            self.templates = self.db.list_templates().unwrap_or_default();
            self.status_notice = Some(format!("已保存模板「{}」", tpl.name));
        }
    }

    pub fn delete_template(&mut self, tpl_id: &str) {
        if self.db.delete_template(tpl_id).is_ok() {
            self.templates = self.db.list_templates().unwrap_or_default();
        }
    }

    pub fn edit_selected_draft(&mut self) {
        let Some(detail) = self.selected_detail.clone() else {
            return;
        };
        let to = detail.summary.to_addrs.join(", ");
        let subj = detail.summary.subject.clone();
        let body = detail.text_body.clone();
        self.compose_account_id = Some(detail.summary.account_id.clone());
        self.open_compose_with_quote(&to, &subj, None, &body);
        if !detail.cc_addrs.is_empty() {
            self.compose_cc.replace_text(detail.cc_addrs.join(", "));
        }
        self.status_notice = Some("已载入草稿继续编辑".into());
    }

    pub fn create_signature(&mut self) {
        let name = self.sig_new_name.text.trim().to_owned();
        let body = self.sig_new_body.text.trim().to_owned();
        if name.is_empty() || body.is_empty() {
            self.status_notice = Some("请填写签名名称与内容".into());
            return;
        }
        let html_body = body.replace('\n', "<br>");
        let sig = Signature {
            id: format!("sig-{}", Uuid::new_v4().simple()),
            account_id: self.active_account().map(|a| a.id.clone()),
            name: name.clone(),
            html_body,
            is_default: false,
        };
        if self.db.upsert_signature(&sig).is_ok() {
            self.sig_new_name.replace_text("");
            self.sig_new_body.replace_text("");
            self.signatures = self.db.list_signatures(None).unwrap_or_default();
            self.status_notice = Some(format!("已新增签名「{name}」"));
        }
    }

    pub fn set_default_signature(&mut self, sig_id: &str) {
        if self.db.set_default_signature(sig_id).is_ok() {
            self.signatures = self.db.list_signatures(None).unwrap_or_default();
            self.status_notice = Some("已更新默认签名".into());
        }
    }

    pub fn unflag_message(&mut self, id: &str) {
        let is_flagged = self
            .db
            .get_message_detail(id)
            .ok()
            .flatten()
            .is_some_and(|d| d.summary.is_flagged);
        if is_flagged {
            let _ = self.db.toggle_message_flag(id);
            if self.worker.is_enabled() {
                let _ = self.worker.send(UiCommand::SyncMessageFlags {
                    message_id: id.to_owned(),
                    is_read: None,
                    is_flagged: Some(false),
                    move_trash: false,
                });
            }
        }
        if self.selected_msg_id.as_deref() == Some(id) {
            self.selected_detail = self.db.get_message_detail(id).ok().flatten();
        }
        self.refresh_counts();
        self.status_notice = Some("已标记待办完成".into());
    }

    pub fn quick_reply_message(&mut self, id: &str) {
        self.open_message(id);
        self.reply_to_selected(false);
    }

    pub fn cancel_scheduled_send_by_id(&mut self, sched_id: &str) {
        match self.db.cancel_scheduled_send(sched_id) {
            Ok(true) => {
                self.refresh_counts();
                self.status_notice = Some("已取消定时发送".into());
            }
            Ok(false) => self.status_notice = Some("该定时任务已在发送或已结束".into()),
            Err(e) => self.status_notice = Some(format!("取消定时发送失败：{e}")),
        }
    }

    pub fn delete_saved_search(&mut self, id: &str) {
        let deleted_kind = self
            .saved_searches
            .iter()
            .find(|ss| ss.id == id)
            .map(|ss| ss.kind.clone());
        if self.db.delete_saved_search(id).is_ok() {
            let was_selected =
                deleted_kind.is_some_and(|k| self.selection == SidebarSelection::SavedSearch(k));
            self.refresh_counts();
            if was_selected
                && let Some(inbox) = self.active_account().and_then(|a| {
                    self.folders_by_account
                        .get(&a.id)?
                        .iter()
                        .find(|f| f.role == FolderRole::Inbox)
                        .map(|f| f.id.clone())
                })
            {
                self.select_folder(inbox);
            }
            self.status_notice = Some("已删除搜索邮件夹".into());
        }
    }

    pub fn delete_signature(&mut self, id: &str) {
        if self.db.delete_signature(id).is_ok() {
            self.signatures = self.db.list_signatures(None).unwrap_or_default();
            if self.selected_sig_id.as_deref() == Some(id) {
                self.selected_sig_id = None;
            }
            self.status_notice = Some("已删除签名".into());
        }
    }

    pub fn create_tag(&mut self) {
        const PALETTE: &[&str] = &["#1570D8", "#D97706", "#059669", "#DC2626", "#7C3AED"];
        let name = self.tag_new_name.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let color = PALETTE[self.tags.len() % PALETTE.len()].to_owned();
        let tag = Tag {
            id: format!("tag-{}", Uuid::new_v4().simple()),
            name: name.clone(),
            color,
        };
        if self.db.upsert_tag(&tag).is_ok() {
            self.tag_new_name.replace_text("");
            self.refresh_counts();
            self.status_notice = Some(format!("已新增标签「{name}」"));
        }
    }

    pub fn delete_tag(&mut self, id: &str) {
        let was_selected = self.selection == SidebarSelection::Tag(id.to_owned());
        if self.db.delete_tag(id).is_ok() {
            self.refresh_counts();
            if was_selected
                && let Some(inbox) = self.active_account().and_then(|a| {
                    self.folders_by_account
                        .get(&a.id)?
                        .iter()
                        .find(|f| f.role == FolderRole::Inbox)
                        .map(|f| f.id.clone())
                })
            {
                self.select_folder(inbox);
            }
            self.status_notice = Some("已删除标签".into());
        }
    }

    pub fn save_auto_sync_interval(&mut self) {
        let mins = self
            .auto_sync_mins
            .text
            .trim()
            .parse::<u32>()
            .unwrap_or(5)
            .min(1440);
        if self.db.set_auto_sync_interval_mins(mins).is_ok() {
            self.auto_sync_mins.replace_text(mins.to_string());
            if self.worker.is_enabled() {
                let _ = self
                    .worker
                    .send(UiCommand::UpdateSyncInterval { minutes: mins });
            }
            self.status_notice = Some(if mins == 0 {
                "已关闭自动定时同步".into()
            } else {
                format!("已设置每 {mins} 分钟自动同步邮件与追踪事件")
            });
        }
    }

    pub fn cycle_update_policy(&mut self) {
        self.update_settings.policy = self.update_settings.policy.next();
        if let Err(e) = self.db.save_update_settings(&self.update_settings) {
            self.status_notice = Some(format!("保存更新策略失败：{e}"));
            return;
        }
        let msg = format!("更新策略已设为：{}", self.update_settings.policy.label_zh());
        self.update_status_text = Some(msg.clone());
        self.status_notice = Some(msg);
    }

    pub fn toggle_update_channel(&mut self) {
        self.update_settings.channel = self.update_settings.channel.toggle();
        if let Err(e) = self.db.save_update_settings(&self.update_settings) {
            self.status_notice = Some(format!("保存更新通道失败：{e}"));
            return;
        }
        let msg = format!(
            "更新通道已设为：{}",
            self.update_settings.channel.label_zh()
        );
        self.update_status_text = Some(msg.clone());
        self.status_notice = Some(msg);
    }

    pub fn toggle_update_require_signature(&mut self) {
        self.update_settings.require_signature = !self.update_settings.require_signature;
        if let Err(e) = self.db.save_update_settings(&self.update_settings) {
            self.status_notice = Some(format!("保存验签开关失败：{e}"));
            return;
        }
        let msg = if self.update_settings.require_signature {
            "已启用强制 Ed25519 签名校验"
        } else {
            "已关闭强制验签（若配置公钥仍会自动验签）"
        };
        self.update_status_text = Some(msg.into());
        self.status_notice = Some(msg.into());
    }

    pub fn save_update_settings(&mut self) -> bool {
        let feed = self.update_feed_input.text.trim();
        self.update_settings.feed_url = if feed.is_empty() {
            rustmail_core::update::DEFAULT_UPDATE_FEED_URL.to_owned()
        } else {
            feed.to_owned()
        };
        let pk = self.update_pubkey_input.text.trim();
        if !pk.is_empty() && (pk.len() != 64 || !pk.bytes().all(|b| b.is_ascii_hexdigit())) {
            let msg = "Ed25519 公钥必须是 64 位十六进制字符".to_owned();
            self.update_status_text = Some(msg.clone());
            self.status_notice = Some(msg);
            return false;
        }
        self.update_settings.signing_public_key = (!pk.is_empty()).then(|| pk.to_ascii_lowercase());
        self.update_feed_input
            .replace_text(self.update_settings.feed_url.clone());
        self.update_pubkey_input.replace_text(
            self.update_settings
                .signing_public_key
                .clone()
                .unwrap_or_default(),
        );
        match self.db.save_update_settings(&self.update_settings) {
            Ok(()) => {
                self.update_status_text = Some("更新策略已保存".into());
                self.status_notice = Some("更新策略已保存".into());
                true
            }
            Err(e) => {
                self.status_notice = Some(format!("保存更新策略失败：{e}"));
                false
            }
        }
    }

    pub fn trigger_check_update(&mut self) {
        if self.update_checking || !self.save_update_settings() {
            return;
        }
        if !self.worker.is_enabled() {
            let msg = format!(
                "当前为演示模式（本地版本 v{}），正常启动可联网检查更新",
                env!("CARGO_PKG_VERSION")
            );
            self.update_status_text = Some(msg.clone());
            self.status_notice = Some(msg);
            return;
        }
        self.update_checking = true;
        self.update_status_text = Some("正在检查新版本…".into());
        let _ = self.worker.send(UiCommand::CheckForUpdate { manual: true });
    }

    pub fn download_available_update(&mut self) {
        if self.update_downloading {
            return;
        }
        let Some(rel) = self.update_available.clone() else {
            return;
        };
        if !self.worker.is_enabled() {
            self.status_notice = Some("演示模式不支持下载安装包".into());
            return;
        }
        let dest_dir = self
            .storage_paths
            .as_ref()
            .map(|p| p.data_dir.join("updates"))
            .unwrap_or_else(|| std::env::temp_dir().join("rustmail-updates"));
        self.update_downloading = true;
        self.update_status_text = Some(format!("正在下载并校验 v{}…", rel.version));
        let _ = self.worker.send(UiCommand::DownloadUpdate {
            release: Box::new(rel),
            dest_dir: dest_dir.display().to_string(),
        });
    }

    pub fn open_available_update_page(&mut self) {
        if let Some(url) = self
            .update_available
            .as_ref()
            .map(|r| r.html_url.clone())
            .filter(|u| !u.is_empty())
        {
            self.pending_open_url = Some(url);
        }
    }

    pub fn skip_available_update(&mut self) {
        let Some(ver) = self.update_available.take().map(|r| r.version) else {
            return;
        };
        self.update_settings.skipped_version = Some(ver.clone());
        let _ = self.db.save_update_settings(&self.update_settings);
        let msg = format!("已忽略版本 v{ver}（手动检查仍可查看）");
        self.update_status_text = Some(msg.clone());
        self.status_notice = Some(msg);
    }

    pub fn clear_skipped_update(&mut self) {
        self.update_settings.skipped_version = None;
        let _ = self.db.save_update_settings(&self.update_settings);
        self.update_status_text = Some("已清除忽略的版本".into());
        self.status_notice = Some("已清除忽略的版本".into());
    }
}

fn parse_addr_list(raw: &str) -> Vec<(String, String)> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some((name, rest)) = s.split_once('<')
                && let Some(addr) = rest.strip_suffix('>')
            {
                (
                    name.trim().trim_matches('"').to_owned(),
                    addr.trim().to_owned(),
                )
            } else {
                (String::new(), s.to_owned())
            }
        })
        .collect()
}

pub fn strip_html_tags(html: &str) -> String {
    let normalized = html
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("</p>", "\n")
        .replace("</div>", "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut in_tag = false;
    for ch in normalized.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub(crate) fn sanitize_export_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '\0')
        .collect();
    let base = cleaned
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or("")
        .trim();
    if base.is_empty() || base == "." || base == ".." {
        "attachment.bin".into()
    } else {
        base.to_owned()
    }
}

#[cfg(test)]
mod state_security_tests {
    use super::sanitize_export_filename;

    #[test]
    fn sanitizes_traversal_and_control_chars_in_attachment_names() {
        assert_eq!(
            sanitize_export_filename("../../.ssh/authorized_keys"),
            "authorized_keys"
        );
        assert_eq!(sanitize_export_filename("/etc/passwd"), "passwd");
        assert_eq!(
            sanitize_export_filename(r"C:\Windows\System32\evil.dll"),
            "evil.dll"
        );
        assert_eq!(sanitize_export_filename(".."), "attachment.bin");
        assert_eq!(sanitize_export_filename("."), "attachment.bin");
        assert_eq!(sanitize_export_filename(""), "attachment.bin");
        assert_eq!(sanitize_export_filename("a\0b.pdf"), "ab.pdf");
    }
}
