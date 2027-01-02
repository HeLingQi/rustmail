#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use rustmail_core::db::MailDb;
use rustmail_core::storage::AppPaths;
use rustmail_core::vault::MasterKey;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::config::ServerConfig;
use crate::oauth_connect::ConnectClient;

#[derive(Debug, Clone)]
pub struct TargetedEvent {
    pub owner_user_id: String,
    pub event: ServerEvent,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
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
    CampaignProgress {
        campaign_id: String,
        sent: usize,
        failed: usize,
        total: usize,
        status: String,
    },
    CampaignFinished {
        campaign_id: String,
        status: String,
        message: String,
    },
    TrackingEvent {
        track_id: String,
        kind: String,
        occurred_at: i64,
    },
    ScheduledSent {
        id: String,
        ok: bool,
        message: String,
    },
    #[serde(rename = "oauth_finished")]
    OAuthFinished {
        ok: bool,
        result_id: Option<String>,
        provider: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        authorized_email: Option<String>,
    },
}

pub struct PendingConnectFlow {
    pub cookie_nonce: String,
    pub code_verifier: String,
    pub created_at: Instant,
}

pub struct PendingLoginTicket {
    pub user_id: String,
    pub cookie_nonce: String,
    pub oauth_token_enc: Option<String>,
    pub created_at: Instant,
}

pub struct PendingOAuthFlow {
    pub flow_id: String,
    pub user_id: String,
    pub cookie_nonce: String,
    pub provider: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub used_shared_client: bool,
    pub redirect_uri: String,
    pub verifier: String,
    pub created_at: Instant,
}

pub struct CompletedOAuthResult {
    pub user_id: String,
    pub provider: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub used_shared_client: bool,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: i64,
    pub created_at: Instant,
}

pub struct OAuthFlowStatus {
    pub user_id: String,
    pub status: &'static str,
    pub result_id: Option<String>,
    pub provider: String,
    pub message: String,
    pub authorized_email: Option<String>,
    pub created_at: Instant,
}

pub struct AppState {
    pub config: ServerConfig,
    pub paths: AppPaths,
    pub master_key: RwLock<MasterKey>,
    pub restore_lock: Mutex<()>,
    pub cookie_secure: bool,
    pub connect_client: ConnectClient,
    pub connect_flows: Mutex<HashMap<String, PendingConnectFlow>>,
    pub connect_tickets: Mutex<HashMap<String, PendingLoginTicket>>,
    pub events_tx: broadcast::Sender<TargetedEvent>,
    pub login_limiter: crate::rate_limit::LoginRateLimiter,
    pub campaign_cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub in_flight_syncs: Mutex<HashSet<String>>,
    pub oauth_flows: Mutex<HashMap<String, PendingOAuthFlow>>,
    pub oauth_results: Mutex<HashMap<String, CompletedOAuthResult>>,
    pub oauth_statuses: Mutex<HashMap<String, OAuthFlowStatus>>,
    pub sync_interval_secs: std::sync::atomic::AtomicU64,
    pub tracking_enabled: std::sync::atomic::AtomicBool,
    pub tracking_secret: Mutex<String>,
    pub demo_mode: bool,
}

impl AppState {
    pub fn open_db(&self) -> Result<MailDb, String> {
        MailDb::open_fast(&self.paths.db_path).map_err(|e| e.to_string())
    }

    pub fn emit_to(&self, owner_user_id: impl Into<String>, ev: ServerEvent) {
        let _ = self.events_tx.send(TargetedEvent {
            owner_user_id: owner_user_id.into(),
            event: ev,
        });
    }

    pub fn emit_for_account(&self, account_id: &str, ev: ServerEvent) {
        if let Ok(db) = self.open_db()
            && let Ok(Some(owner)) = db.lookup_account_owner(account_id)
            && !owner.is_empty()
        {
            self.emit_to(owner, ev);
        }
    }

    pub fn master_key(&self) -> MasterKey {
        self.master_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn cancel_all_campaigns(&self) {
        if let Ok(guard) = self.campaign_cancels.lock() {
            for flag in guard.values() {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn cancel_user_campaigns(&self, user_id: &str) {
        let active_ids: Vec<String> = self
            .campaign_cancels
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default();
        if active_ids.is_empty() {
            return;
        }
        let Ok(db) = self.open_db() else {
            return;
        };
        let to_cancel: Vec<String> = active_ids
            .into_iter()
            .filter(|cid| {
                db.get_campaign(cid)
                    .ok()
                    .flatten()
                    .and_then(|c| db.lookup_account_owner(&c.account_id).ok().flatten())
                    .is_some_and(|owner| owner == user_id)
            })
            .collect();
        if let Ok(guard) = self.campaign_cancels.lock() {
            for cid in to_cancel {
                if let Some(flag) = guard.get(&cid) {
                    flag.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    pub fn replace_master_key(&self, next: MasterKey) {
        if let Ok(mut guard) = self.master_key.write() {
            *guard = next;
        }
    }

    pub fn tracking_signing_secret(&self) -> String {
        self.tracking_secret
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_event_oauth_finished_serializes_with_expected_type_tag() {
        let v = serde_json::to_value(ServerEvent::OAuthFinished {
            ok: true,
            result_id: Some("oa-123".into()),
            provider: "outlook".into(),
            message: "ok".into(),
            authorized_email: None,
        })
        .unwrap();
        assert_eq!(v["type"], "oauth_finished");
    }
}
