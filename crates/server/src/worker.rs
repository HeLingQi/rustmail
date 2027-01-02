#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use rustmail_core::blob::BlobStore;
use rustmail_core::db::MailDb;
use rustmail_core::model::AccountSecret;
use rustmail_proto::campaign::{ClockMode, SmtpCampaignSender, run_campaign};
use rustmail_proto::imap::IdleEvent;
use rustmail_proto::service::{
    decrypt_account_secret_for, idle_once_for_account, send_draft_for_account,
    sync_account_to_db_with_retry,
};
use rustmail_proto::tracking::pull_tracking_events_to_db;

use crate::state::{AppState, ServerEvent};

pub fn spawn_background_workers(state: Arc<AppState>, shutdown: Arc<AtomicBool>) {
    // Periodic scheduled sends, auto sync, and session/OAuth TTL cleanup.
    let st_timer = state.clone();
    let stop_timer = shutdown.clone();
    tokio::spawn(async move {
        let mut sync_elapsed = 0u64;
        let mut cleanup_elapsed = 0u64;
        while !stop_timer.load(Ordering::Relaxed) {
            sleep_until_stopped(&stop_timer, 15).await;
            if stop_timer.load(Ordering::Relaxed) {
                break;
            }
            dispatch_due_scheduled_sends(&st_timer).await;

            cleanup_elapsed += 15;
            if cleanup_elapsed >= 600 {
                cleanup_elapsed = 0;
                cleanup_expired(&st_timer);
            }

            let target = st_timer.sync_interval_secs.load(Ordering::Relaxed);
            if target == 0 {
                sync_elapsed = 0;
                continue;
            }
            sync_elapsed += 15;
            if sync_elapsed >= target {
                sync_elapsed = 0;
                let st_sync = st_timer.clone();
                tokio::spawn(async move {
                    sync_all_accounts(st_sync).await;
                });
                let st_trk = st_timer.clone();
                tokio::spawn(async move {
                    let _ = pull_external_tracking(&st_trk).await;
                });
            }
        }
    });

    if state.config.sync.imap_idle_enabled {
        let st_idle = state;
        let stop_idle = shutdown;
        tokio::spawn(async move {
            let mut active: HashMap<String, Arc<AtomicBool>> = HashMap::new();
            while !stop_idle.load(Ordering::Relaxed) {
                let db_path = st_idle.paths.db_path.clone();
                let imap_ids: std::collections::HashSet<String> =
                    tokio::task::spawn_blocking(move || {
                        MailDb::open_fast(&db_path)
                            .and_then(|db| {
                                let accs = db.list_accounts()?;
                                Ok(accs
                                    .into_iter()
                                    .filter(|a| {
                                        a.enabled
                                            && a.protocol.eq_ignore_ascii_case("imap")
                                            && db.is_account_owner_active(&a.id).unwrap_or(false)
                                    })
                                    .map(|a| a.id)
                                    .collect())
                            })
                            .unwrap_or_default()
                    })
                    .await
                    .unwrap_or_default();

                active.retain(|id, flag| {
                    if imap_ids.contains(id) {
                        true
                    } else {
                        flag.store(true, Ordering::Relaxed);
                        false
                    }
                });

                for acc_id in imap_ids {
                    if active.contains_key(&acc_id) {
                        continue;
                    }
                    let acc_stop = Arc::new(AtomicBool::new(false));
                    active.insert(acc_id.clone(), acc_stop.clone());
                    let g_stop = stop_idle.clone();
                    let st_acc = st_idle.clone();
                    tokio::spawn(async move {
                        let mut backoff = 5u64;
                        while !g_stop.load(Ordering::Relaxed) && !acc_stop.load(Ordering::Relaxed) {
                            let mk = st_acc.master_key();
                            let res = idle_once_for_account(
                                &st_acc.paths.db_path,
                                &acc_id,
                                &mk,
                                Duration::from_secs(25 * 60),
                                &acc_stop,
                            )
                            .await;
                            match res {
                                Ok(Some(IdleEvent::MailboxChanged)) => {
                                    backoff = 5;
                                    let _ =
                                        sync_single_account(st_acc.clone(), acc_id.clone()).await;
                                    sleep_until_stopped(&acc_stop, 5).await;
                                }
                                Ok(Some(IdleEvent::Timeout)) => {
                                    backoff = 5;
                                    sleep_until_stopped(&acc_stop, 5).await;
                                }
                                Ok(Some(IdleEvent::Cancelled)) => break,
                                Ok(None) => sleep_until_stopped(&acc_stop, 60).await,
                                Err(_) => {
                                    sleep_until_stopped(&acc_stop, backoff).await;
                                    backoff = (backoff * 2).min(60);
                                }
                            }
                        }
                    });
                }
                sleep_until_stopped(&stop_idle, 15).await;
            }
            for flag in active.values() {
                flag.store(true, Ordering::Relaxed);
            }
        });
    }
}

pub async fn sleep_until_stopped(stop: &AtomicBool, total_secs: u64) {
    let mut waited_ms = 0u64;
    let target_ms = total_secs.saturating_mul(1000);
    while waited_ms < target_ms && !stop.load(Ordering::Relaxed) {
        let step = (target_ms - waited_ms).min(500);
        tokio::time::sleep(Duration::from_millis(step)).await;
        waited_ms += step;
    }
}

fn cleanup_expired(state: &Arc<AppState>) {
    let now_ts = Utc::now().timestamp();
    let db_path = state.paths.db_path.clone();
    tokio::task::spawn_blocking(move || {
        if let Ok(db) = MailDb::open_fast(&db_path) {
            let _ = db.purge_expired_web_sessions(now_ts);
        }
    });
    let ttl = Duration::from_secs(600);
    if let Ok(mut flows) = state.oauth_flows.lock() {
        flows.retain(|_, v| v.created_at.elapsed() < ttl);
    }
    if let Ok(mut results) = state.oauth_results.lock() {
        results.retain(|_, v| v.created_at.elapsed() < ttl);
    }
    if let Ok(mut statuses) = state.oauth_statuses.lock() {
        statuses.retain(|_, v| v.created_at.elapsed() < ttl);
    }
    if let Ok(mut flows) = state.connect_flows.lock() {
        flows.retain(|_, v| v.created_at.elapsed() < ttl);
    }
    if let Ok(mut tickets) = state.connect_tickets.lock() {
        tickets.retain(|_, v| v.created_at.elapsed() < Duration::from_secs(60));
    }
}

pub async fn sync_all_accounts(state: Arc<AppState>) {
    let db_path = state.paths.db_path.clone();
    let ids = tokio::task::spawn_blocking(move || {
        MailDb::open_fast(&db_path)
            .and_then(|db| {
                let list = db.list_accounts()?;
                Ok(list
                    .into_iter()
                    .filter(|a| a.enabled && db.is_account_owner_active(&a.id).unwrap_or(false))
                    .map(|a| a.id)
                    .collect::<Vec<_>>())
            })
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    for id in ids {
        let _ = sync_single_account(state.clone(), id).await;
    }
}

static SYNC_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
static CAMPAIGN_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

struct InFlightSyncGuard {
    state: Arc<AppState>,
    account_id: String,
}

impl Drop for InFlightSyncGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.state.in_flight_syncs.lock() {
            g.remove(&self.account_id);
        }
    }
}

struct CampaignCancelGuard {
    state: Arc<AppState>,
    campaign_id: String,
    flag: Arc<AtomicBool>,
}

impl Drop for CampaignCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.campaign_cancels.lock()
            && guard
                .get(&self.campaign_id)
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.flag))
        {
            guard.remove(&self.campaign_id);
        }
    }
}

pub async fn sync_single_account(
    state: Arc<AppState>,
    account_id: String,
) -> Result<usize, String> {
    {
        let mut g = state
            .in_flight_syncs
            .lock()
            .map_err(|_| "sync dedup lock poisoned".to_owned())?;
        if !g.insert(account_id.clone()) {
            return Ok(0);
        }
    }
    let guard = InFlightSyncGuard {
        state: state.clone(),
        account_id: account_id.clone(),
    };
    let permit = SYNC_SEM
        .acquire()
        .await
        .map_err(|_| "sync semaphore closed".to_owned())?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("rustmail-sync".into())
        .spawn(move || {
            let _guard = guard;
            let _permit = permit;
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let res = match rt {
                Ok(rt) => rt.block_on(sync_single_account_inner(state, account_id)),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(res);
        })
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

async fn sync_single_account_inner(
    state: Arc<AppState>,
    account_id: String,
) -> Result<usize, String> {
    state.emit_for_account(
        &account_id,
        ServerEvent::SyncStarted {
            account_id: account_id.clone(),
        },
    );
    let res = async {
        let mut db = state.open_db()?;
        if !db.is_account_owner_active(&account_id).unwrap_or(false) {
            return Err("账号所属用户已禁用或不存在".into());
        }
        let owner = db
            .lookup_account_owner(&account_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
        let ev_tx = state.events_tx.clone();
        let acc = account_id.clone();
        sync_account_to_db_with_retry(
            &mut db,
            &blobs,
            &account_id,
            &state.master_key(),
            2,
            Duration::from_millis(500),
            |folder, fetched, total| {
                let _ = ev_tx.send(crate::state::TargetedEvent {
                    owner_user_id: owner.clone(),
                    event: ServerEvent::SyncProgress {
                        account_id: acc.clone(),
                        folder: folder.to_owned(),
                        fetched,
                        total,
                    },
                });
            },
        )
        .await
        .map_err(|e| e.to_string())
    }
    .await;

    match &res {
        Ok(new_messages) => state.emit_for_account(
            &account_id,
            ServerEvent::SyncFinished {
                account_id: account_id.clone(),
                new_messages: *new_messages,
                error: None,
            },
        ),
        Err(err) => state.emit_for_account(
            &account_id,
            ServerEvent::SyncFinished {
                account_id: account_id.clone(),
                new_messages: 0,
                error: Some(err.clone()),
            },
        ),
    }
    res
}

pub async fn pull_external_tracking(state: &Arc<AppState>) -> Result<usize, String> {
    let st = state.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("rustmail-tracking-pull".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let res = match rt {
                Ok(rt) => rt.block_on(async {
                    let db = st.open_db()?;
                    let mk = st.master_key();
                    let cfg = db
                        .load_tracker_config_secure(Some(&mk))
                        .map_err(|e| e.to_string())?;
                    if !cfg.enabled || cfg.api_token.trim().is_empty() {
                        return Ok(0);
                    }
                    pull_tracking_events_to_db(&db, &cfg)
                        .await
                        .map_err(|e| e.to_string())
                }),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(res);
        })
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

pub async fn dispatch_due_scheduled_sends(state: &Arc<AppState>) {
    let due = match state.open_db() {
        Ok(db) => db
            .claim_due_scheduled_sends(Utc::now().timestamp())
            .unwrap_or_default(),
        Err(_) => return,
    };
    for item in due {
        let res = async {
            let mut db = state.open_db()?;
            if !db
                .is_account_owner_active(&item.account_id)
                .unwrap_or(false)
            {
                return Err("账号所属用户已禁用或不存在".into());
            }
            let blobs = BlobStore::new(&state.paths.blobs_dir).map_err(|e| e.to_string())?;
            let mk = state.master_key();
            send_draft_for_account(
                &mut db,
                &blobs,
                &item.account_id,
                &mk,
                &item.draft,
                item.enable_tracking,
            )
            .await
            .map_err(|e| e.to_string())
        }
        .await;
        match res {
            Ok(msg_id) => {
                if let Ok(db) = state.open_db() {
                    let _ = db.complete_scheduled_send(&item.id, &item.outbox_msg_id, true, None);
                }
                state.emit_for_account(
                    &item.account_id,
                    ServerEvent::ScheduledSent {
                        id: item.id,
                        ok: true,
                        message: format!("定时邮件已发送（{msg_id}）"),
                    },
                );
            }
            Err(err) => {
                if let Ok(db) = state.open_db() {
                    let _ = db.complete_scheduled_send(
                        &item.id,
                        &item.outbox_msg_id,
                        false,
                        Some(&err),
                    );
                }
                state.emit_for_account(
                    &item.account_id,
                    ServerEvent::ScheduledSent {
                        id: item.id,
                        ok: false,
                        message: format!("定时邮件发送失败：{err}"),
                    },
                );
            }
        }
    }
}

fn tls_rank(t: rustmail_core::model::TlsSecurity) -> u8 {
    match t {
        rustmail_core::model::TlsSecurity::Plain => 0,
        rustmail_core::model::TlsSecurity::StartTls => 1,
        rustmail_core::model::TlsSecurity::ImplicitTls => 2,
    }
}

pub fn is_same_endpoint(
    req_config: &rustmail_core::model::AccountConfig,
    saved_cfg: &rustmail_core::model::AccountConfig,
) -> bool {
    req_config.protocol == saved_cfg.protocol
        && req_config
            .imap_host
            .eq_ignore_ascii_case(&saved_cfg.imap_host)
        && req_config.imap_port == saved_cfg.imap_port
        && req_config
            .pop3_host
            .eq_ignore_ascii_case(&saved_cfg.pop3_host)
        && req_config.pop3_port == saved_cfg.pop3_port
        && req_config
            .smtp_host
            .eq_ignore_ascii_case(&saved_cfg.smtp_host)
        && req_config.smtp_port == saved_cfg.smtp_port
        && req_config.username == saved_cfg.username
        && tls_rank(req_config.imap_tls) >= tls_rank(saved_cfg.imap_tls)
        && tls_rank(req_config.pop3_tls) >= tls_rank(saved_cfg.pop3_tls)
        && tls_rank(req_config.smtp_tls) >= tls_rank(saved_cfg.smtp_tls)
}

pub fn resolve_test_secret(
    state: &AppState,
    account_id: Option<&str>,
    req_config: &rustmail_core::model::AccountConfig,
    secret: AccountSecret,
) -> Result<AccountSecret, String> {
    if secret.password.as_deref().is_some_and(|s| !s.is_empty())
        || secret
            .oauth_access_token
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    {
        return Ok(secret);
    }
    let Some(id) = account_id else {
        return Ok(secret);
    };
    let db = state.open_db()?;
    let Some((_, saved_cfg, Some(cred_ref))) =
        db.get_account_full(id).map_err(|e| e.to_string())?
    else {
        return Ok(secret);
    };
    // Prevent exfiltrating stored credentials by testing against a modified host/port/protocol or weaker TLS.
    if !is_same_endpoint(req_config, &saved_cfg) {
        return Err(
            "修改服务器地址、端口、协议、用户名或降低 TLS 级别时，必须重新输入密码或授权码".into(),
        );
    }
    let owner_uid = db
        .lookup_account_owner(id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let mk = state.master_key();
    decrypt_account_secret_for(&mk, &cred_ref, id, &owner_uid).map_err(|e| e.to_string())
}

pub fn start_campaign_task(state: Arc<AppState>, campaign_id: String) -> Result<(), String> {
    let permit = CAMPAIGN_SEM
        .try_acquire()
        .map_err(|_| "当前同时运行的群发任务已达上限（2），请稍后再试".to_owned())?;
    let flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = state
            .campaign_cancels
            .lock()
            .map_err(|_| "campaign lock poisoned".to_owned())?;
        if let Some(existing) = guard.get(&campaign_id)
            && !existing.load(Ordering::Relaxed)
        {
            return Err("该群发任务正在运行中，请勿重复启动".into());
        }
        guard.insert(campaign_id.clone(), flag.clone());
    }
    let cancel_guard = CampaignCancelGuard {
        state: state.clone(),
        campaign_id: campaign_id.clone(),
        flag: flag.clone(),
    };
    let owner_user_id = state
        .open_db()
        .ok()
        .and_then(|db| {
            let c = db.get_campaign(&campaign_id).ok().flatten()?;
            db.lookup_account_owner(&c.account_id).ok().flatten()
        })
        .unwrap_or_default();
    let spawn_state = state.clone();
    let spawn_cid = campaign_id.clone();
    let spawn_res = std::thread::Builder::new()
        .name("rustmail-campaign".into())
        .spawn(move || {
            let _cancel_guard = cancel_guard;
            let _permit = permit;
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    state.emit_to(
                        owner_user_id.clone(),
                        ServerEvent::CampaignFinished {
                            campaign_id,
                            status: "failed".into(),
                            message: e.to_string(),
                        },
                    );
                    return;
                }
            };
            let sender = SmtpCampaignSender::new(state.paths.clone(), state.master_key());
            let res = match state.open_db() {
                Ok(mut db) => {
                    let cid = campaign_id.clone();
                    let ev_tx = state.events_tx.clone();
                    let owner_prog = owner_user_id.clone();
                    rt.block_on(run_campaign(
                        &mut db,
                        &campaign_id,
                        &sender,
                        flag,
                        ClockMode::RealTime,
                        move |stats, status| {
                            let _ = ev_tx.send(crate::state::TargetedEvent {
                                owner_user_id: owner_prog.clone(),
                                event: ServerEvent::CampaignProgress {
                                    campaign_id: cid.clone(),
                                    sent: stats.sent,
                                    failed: stats.failed,
                                    total: stats.total,
                                    status: status.as_str().to_owned(),
                                },
                            });
                        },
                    ))
                    .map_err(|e| e.to_string())
                }
                Err(e) => Err(e),
            };
            match res {
                Ok(summary) => state.emit_to(
                    owner_user_id,
                    ServerEvent::CampaignFinished {
                        campaign_id,
                        status: summary.final_status.as_str().to_owned(),
                        message: format!(
                            "群发任务{}：已发 {}/{}，失败 {}",
                            summary.final_status.label_zh(),
                            summary.stats.sent,
                            summary.stats.total,
                            summary.stats.failed
                        ),
                    },
                ),
                Err(message) => state.emit_to(
                    owner_user_id,
                    ServerEvent::CampaignFinished {
                        campaign_id,
                        status: "failed".into(),
                        message,
                    },
                ),
            }
        });
    if let Err(e) = spawn_res {
        if let Ok(mut guard) = spawn_state.campaign_cancels.lock() {
            guard.remove(&spawn_cid);
        }
        return Err(e.to_string());
    }
    Ok(())
}

pub fn pause_campaign_task(state: &AppState, campaign_id: &str) {
    if let Ok(guard) = state.campaign_cancels.lock()
        && let Some(flag) = guard.get(campaign_id)
    {
        flag.store(true, Ordering::Relaxed);
    }
}
