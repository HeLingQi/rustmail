use crate::campaign::{CampaignStats, CampaignStatus};
use crate::model::{AccountConfig, AccountSecret, ComposeDraft};
use crate::update::UpdateReleaseInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageFilter {
    All,
    Unread,
    Flagged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageSort {
    DateDesc,
    DateAsc,
    SizeDesc,
}

/// Commands dispatched from the Rune UI thread to the background tokio runtime.
#[derive(Debug, Clone)]
pub enum UiCommand {
    TestConnection {
        account_id: Option<String>,
        config: Box<AccountConfig>,
        secret: Box<AccountSecret>,
    },
    SaveAccount {
        id: Option<String>,
        name: String,
        email: String,
        config: Box<AccountConfig>,
        secret: Box<AccountSecret>,
    },
    DeleteAccount {
        account_id: String,
    },
    SyncAccount {
        account_id: String,
    },
    SyncAllAccounts,
    SyncMessageFlags {
        message_id: String,
        is_read: Option<bool>,
        is_flagged: Option<bool>,
        move_trash: bool,
    },
    SaveDraft {
        account_id: String,
        draft: Box<ComposeDraft>,
    },
    SendDraft {
        account_id: String,
        draft: Box<ComposeDraft>,
        enable_tracking: bool,
    },
    StartCampaign {
        campaign_id: String,
    },
    PauseCampaign {
        campaign_id: String,
    },
    SyncTrackingEvents,
    ApproveAiSend {
        approval_id: String,
    },
    RunAiAssist {
        kind: String,
        subject: String,
        body: String,
    },
    ToggleMcpHttpServer {
        enable: bool,
    },
    UpdateSyncInterval {
        minutes: u32,
    },
    StartOAuthLogin {
        provider: String,
        client_id: String,
        client_secret: Option<String>,
    },
    SyncMoveMessage {
        account_id: String,
        from_remote_folder: String,
        remote_uid: u32,
        target_folder_id: String,
    },
    CreateRemoteFolder {
        account_id: String,
        folder_id: String,
        name: String,
    },
    EmptyRemoteTrash {
        account_id: String,
    },
    CheckForUpdate {
        manual: bool,
    },
    DownloadUpdate {
        release: Box<UpdateReleaseInfo>,
        dest_dir: String,
    },
}

/// Events pushed from the background tokio runtime to the Rune UI thread.
#[derive(Debug, Clone)]
pub enum CoreEvent {
    ConnectionTested {
        ok: bool,
        message: String,
    },
    AccountSaved {
        account_id: String,
    },
    AccountDeleted {
        account_id: String,
    },
    SyncStarted {
        account_id: String,
    },
    SyncProgress {
        account_id: String,
        folder: String,
        fetched: usize,
        total: usize,
    },
    SyncFinished {
        account_id: String,
        new_messages: usize,
        error: Option<String>,
    },
    SendFinished {
        ok: bool,
        saved_message_id: Option<String>,
        error: Option<String>,
    },
    DraftSaved {
        message_id: String,
    },
    CampaignProgress {
        campaign_id: String,
        stats: CampaignStats,
        status: CampaignStatus,
    },
    CampaignFinished {
        campaign_id: String,
        stats: CampaignStats,
        status: CampaignStatus,
        message: String,
    },
    TrackingSynced {
        new_events: usize,
        error: Option<String>,
    },
    AiApprovalResolved {
        approval_id: String,
        ok: bool,
        message: String,
    },
    AiAssistFinished {
        ok: bool,
        output: String,
        model_label: String,
    },
    McpServerStatus {
        running: bool,
        endpoint: Option<String>,
        message: String,
    },
    OAuthBrowserUrl {
        url: String,
    },
    OAuthFinished {
        ok: bool,
        access_token: Option<String>,
        refresh_token: Option<String>,
        expires_at: Option<i64>,
        message: String,
    },
    ScheduledSendDispatched {
        id: String,
        ok: bool,
        message: String,
    },
    UpdateCheckFinished {
        manual: bool,
        available: Option<Box<UpdateReleaseInfo>>,
        error: Option<String>,
    },
    UpdateDownloaded {
        ok: bool,
        path: Option<String>,
        message: String,
    },
    Error {
        message: String,
    },
}
