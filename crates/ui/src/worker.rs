use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use chrono::Utc;
use rune::Waker;
use rustmail_ai::assistant::{AiAssistKind, run_ai_assist};
use rustmail_ai::http::{build_mcp_router, serve_mcp_http_with_shutdown, validate_loopback_bind};
use rustmail_ai::mcp::McpServer;
use rustmail_core::blob::BlobStore;
use rustmail_core::db::MailDb;
use rustmail_core::ipc::{CoreEvent, UiCommand};
use rustmail_core::model::{AccountSecret, AiApprovalStatus, AiAuditLog};
use rustmail_core::storage::AppPaths;
use rustmail_core::update::UpdatePolicy;
use rustmail_core::vault::MasterKey;
use rustmail_proto::campaign::{ClockMode, SmtpCampaignSender, run_campaign};
use rustmail_proto::imap::IdleEvent;
use rustmail_proto::oauth::{
    await_loopback_callback, build_authorize_url, endpoint_for_provider, exchange_code,
    generate_pkce_pair,
};
use rustmail_proto::service::{
    create_remote_folder, decrypt_account_secret, encrypt_account_secret, expunge_remote_trash,
    idle_once_for_account, send_draft_for_account, sync_account_to_db_with_retry,
    sync_flag_to_remote, sync_move_to_remote, test_account_connection,
};
use rustmail_proto::tracking::pull_tracking_events_to_db;
use uuid::Uuid;

type CancelMap = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

pub struct WorkerHandle {
    cmd_tx: Option<Sender<UiCommand>>,
    ev_rx: Option<Receiver<CoreEvent>>,
    waker: Arc<Mutex<Option<Waker>>>,
    campaign_cancels: CancelMap,
}

impl WorkerHandle {
    pub fn disabled() -> Self {
        Self {
            cmd_tx: None,
            ev_rx: None,
            waker: Arc::new(Mutex::new(None)),
            campaign_cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn spawn(paths: AppPaths, master_key_bytes: [u8; 32]) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<UiCommand>();
        let (ev_tx, ev_rx) = mpsc::channel::<CoreEvent>();
        let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let waker_clone = waker.clone();
        let campaign_cancels: CancelMap = Arc::new(Mutex::new(HashMap::new()));
        let cancels_clone = campaign_cancels.clone();
        let timer_tx = cmd_tx.clone();
        let update_boot_tx = cmd_tx.clone();
        let update_boot_paths = paths.clone();
        let idle_tx = cmd_tx.clone();
        let timer_paths = paths.clone();
        let timer_ev_tx = ev_tx.clone();
        let timer_waker = waker.clone();
        let initial_interval_secs = MailDb::open(&paths.db_path)
            .and_then(|db| db.get_auto_sync_interval_mins())
            .unwrap_or(5) as u64
            * 60;
        let sync_interval_secs = Arc::new(AtomicU64::new(initial_interval_secs));
        let timer_interval = sync_interval_secs.clone();

        let _ = thread::Builder::new()
            .name("rustmail-worker".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                else {
                    push_event(
                        &ev_tx,
                        &waker_clone,
                        CoreEvent::Error {
                            message: "后台运行时启动失败".into(),
                        },
                    );
                    return;
                };
                rt.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    let should_check = MailDb::open(&update_boot_paths.db_path)
                        .and_then(|db| db.load_update_settings())
                        .is_ok_and(|cfg| cfg.policy == UpdatePolicy::AutoCheck);
                    if should_check {
                        let _ = update_boot_tx.send(UiCommand::CheckForUpdate { manual: false });
                    }
                });
                let timer_key = MasterKey::from_bytes(master_key_bytes);
                rt.spawn(async move {
                    let mut elapsed = 0u64;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                        dispatch_due_scheduled_sends(
                            &timer_paths,
                            &timer_key,
                            &timer_ev_tx,
                            &timer_waker,
                        )
                        .await;
                        let target = timer_interval.load(Ordering::Relaxed);
                        if target == 0 {
                            elapsed = 0;
                            continue;
                        }
                        elapsed += 15;
                        if elapsed >= target {
                            elapsed = 0;
                            if timer_tx.send(UiCommand::SyncAllAccounts).is_err() {
                                break;
                            }
                            let _ = timer_tx.send(UiCommand::SyncTrackingEvents);
                        }
                    }
                });
                let key = MasterKey::from_bytes(master_key_bytes);
                let idle_stop = Arc::new(AtomicBool::new(false));
                let idle_stop_task = idle_stop.clone();
                let idle_paths = paths.clone();
                let idle_key = key.clone();
                rt.spawn(async move {
                    let mut active_tasks: HashMap<String, Arc<AtomicBool>> = HashMap::new();
                    while !idle_stop_task.load(Ordering::Relaxed) {
                        let imap_ids: std::collections::HashSet<String> =
                            MailDb::open(&idle_paths.db_path)
                                .and_then(|db| db.list_accounts())
                                .map(|accs| {
                                    accs.into_iter()
                                        .filter(|a| {
                                            a.enabled && a.protocol.eq_ignore_ascii_case("imap")
                                        })
                                        .map(|a| a.id)
                                        .collect()
                                })
                                .unwrap_or_default();

                        // Stop watchers for disabled or deleted accounts.
                        active_tasks.retain(|acc_id, stop_flag| {
                            if imap_ids.contains(acc_id) {
                                true
                            } else {
                                stop_flag.store(true, Ordering::Relaxed);
                                false
                            }
                        });

                        // Spawn one independent IDLE task per enabled IMAP account.
                        for acc_id in imap_ids {
                            if active_tasks.contains_key(&acc_id) {
                                continue;
                            }
                            let acc_stop = Arc::new(AtomicBool::new(false));
                            active_tasks.insert(acc_id.clone(), acc_stop.clone());
                            let global_stop = idle_stop_task.clone();
                            let tx_acc = idle_tx.clone();
                            let db_path = idle_paths.db_path.clone();
                            let acc_key = idle_key.clone();
                            tokio::spawn(async move {
                                let mut backoff_secs = 5u64;
                                while !global_stop.load(Ordering::Relaxed)
                                    && !acc_stop.load(Ordering::Relaxed)
                                {
                                    let res = idle_once_for_account(
                                        &db_path,
                                        &acc_id,
                                        &acc_key,
                                        std::time::Duration::from_secs(25 * 60),
                                        &acc_stop,
                                    )
                                    .await;
                                    match res {
                                        Ok(Some(IdleEvent::MailboxChanged)) => {
                                            backoff_secs = 5;
                                            if tx_acc
                                                .send(UiCommand::SyncAccount {
                                                    account_id: acc_id.clone(),
                                                })
                                                .is_err()
                                            {
                                                global_stop.store(true, Ordering::Relaxed);
                                                break;
                                            }
                                            sleep_until_stopped(&acc_stop, 5).await;
                                        }
                                        Ok(Some(IdleEvent::Timeout)) => {
                                            backoff_secs = 5;
                                            sleep_until_stopped(&acc_stop, 5).await;
                                        }
                                        Ok(Some(IdleEvent::Cancelled)) => break,
                                        Ok(None) => sleep_until_stopped(&acc_stop, 60).await,
                                        Err(_) => {
                                            sleep_until_stopped(&acc_stop, backoff_secs).await;
                                            backoff_secs = (backoff_secs * 2).min(60);
                                        }
                                    }
                                }
                            });
                        }
                        sleep_until_stopped(&idle_stop_task, 15).await;
                    }
                    for stop_flag in active_tasks.values() {
                        stop_flag.store(true, Ordering::Relaxed);
                    }
                });
                let mut mcp_shutdown: Option<tokio::sync::oneshot::Sender<()>> = None;
                while let Ok(cmd) = cmd_rx.recv() {
                    if let UiCommand::CheckForUpdate { manual } = cmd {
                        let ev_tx_u = ev_tx.clone();
                        let waker_u = waker_clone.clone();
                        let paths_u = paths.clone();
                        rt.spawn(async move {
                            let cfg = match MailDb::open(&paths_u.db_path)
                                .and_then(|db| db.load_update_settings())
                            {
                                Ok(c) => c,
                                Err(e) => {
                                    push_event(
                                        &ev_tx_u,
                                        &waker_u,
                                        CoreEvent::UpdateCheckFinished {
                                            manual,
                                            available: None,
                                            error: Some(e.to_string()),
                                        },
                                    );
                                    return;
                                }
                            };
                            if !manual && cfg.policy != UpdatePolicy::AutoCheck {
                                return;
                            }
                            match rustmail_proto::update::check_for_update(
                                env!("CARGO_PKG_VERSION"),
                                &cfg,
                                manual,
                            )
                            .await
                            {
                                Ok(avail) => {
                                    if let Ok(db) = MailDb::open(&paths_u.db_path) {
                                        let mut next = db.load_update_settings().unwrap_or(cfg);
                                        next.last_checked_at = Some(Utc::now().timestamp());
                                        let _ = db.save_update_settings(&next);
                                    }
                                    push_event(
                                        &ev_tx_u,
                                        &waker_u,
                                        CoreEvent::UpdateCheckFinished {
                                            manual,
                                            available: avail.map(Box::new),
                                            error: None,
                                        },
                                    );
                                }
                                Err(e) => push_event(
                                    &ev_tx_u,
                                    &waker_u,
                                    CoreEvent::UpdateCheckFinished {
                                        manual,
                                        available: None,
                                        error: Some(e.to_string()),
                                    },
                                ),
                            }
                        });
                        continue;
                    }
                    if let UiCommand::DownloadUpdate { release, dest_dir } = cmd {
                        let ev_tx_d = ev_tx.clone();
                        let waker_d = waker_clone.clone();
                        let paths_d = paths.clone();
                        rt.spawn(async move {
                            let require_sig = MailDb::open(&paths_d.db_path)
                                .and_then(|db| db.load_update_settings())
                                .is_ok_and(|cfg| {
                                    cfg.require_signature
                                        || cfg
                                            .effective_public_key(
                                                rustmail_proto::update::builtin_update_pubkey(),
                                            )
                                            .is_some()
                                });
                            match rustmail_proto::update::download_and_verify_update(
                                &release,
                                std::path::Path::new(&dest_dir),
                                require_sig,
                            )
                            .await
                            {
                                Ok(path) => push_event(
                                    &ev_tx_d,
                                    &waker_d,
                                    CoreEvent::UpdateDownloaded {
                                        ok: true,
                                        path: Some(path.display().to_string()),
                                        message: format!(
                                            "安装包下载并校验通过：{}",
                                            path.display()
                                        ),
                                    },
                                ),
                                Err(e) => push_event(
                                    &ev_tx_d,
                                    &waker_d,
                                    CoreEvent::UpdateDownloaded {
                                        ok: false,
                                        path: None,
                                        message: format!("更新下载失败：{e}"),
                                    },
                                ),
                            }
                        });
                        continue;
                    }
                    if let UiCommand::UpdateSyncInterval { minutes } = cmd {
                        sync_interval_secs.store((minutes as u64) * 60, Ordering::Relaxed);
                        continue;
                    }
                    if let UiCommand::StartOAuthLogin {
                        provider,
                        client_id,
                        client_secret,
                    } = cmd
                    {
                        let ev_tx_o = ev_tx.clone();
                        let waker_o = waker_clone.clone();
                        rt.spawn(async move {
                            let res = async {
                                let endpoint = endpoint_for_provider(&provider)
                                    .ok_or_else(|| format!("不支持的 OAuth2 提供商：{provider}"))?;
                                let listener =
                                    tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(
                                        |e| format!("绑定本地 OAuth2 回调端口失败：{e}"),
                                    )?;
                                let port = listener.local_addr().map_err(|e| e.to_string())?.port();
                                let redirect_uri =
                                    format!("http://127.0.0.1:{port}/oauth/callback");
                                let pkce = generate_pkce_pair();
                                let url =
                                    build_authorize_url(endpoint, &client_id, &redirect_uri, &pkce);
                                push_event(&ev_tx_o, &waker_o, CoreEvent::OAuthBrowserUrl { url });
                                let code = await_loopback_callback(
                                    &listener,
                                    &pkce.state,
                                    std::time::Duration::from_secs(120),
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                                let tok = exchange_code(
                                    endpoint.token_url,
                                    &client_id,
                                    client_secret.as_deref(),
                                    &code,
                                    &redirect_uri,
                                    &pkce.verifier,
                                )
                                .await
                                .map_err(|e| e.to_string())?;
                                Ok::<_, String>(tok)
                            }
                            .await;
                            match res {
                                Ok(tok) => push_event(
                                    &ev_tx_o,
                                    &waker_o,
                                    CoreEvent::OAuthFinished {
                                        ok: true,
                                        access_token: Some(tok.access_token),
                                        refresh_token: tok.refresh_token,
                                        expires_at: Some(
                                            Utc::now().timestamp() + tok.expires_in.unwrap_or(3600),
                                        ),
                                        message: "OAuth2 授权成功，可测试连接或保存账号".into(),
                                    },
                                ),
                                Err(message) => push_event(
                                    &ev_tx_o,
                                    &waker_o,
                                    CoreEvent::OAuthFinished {
                                        ok: false,
                                        access_token: None,
                                        refresh_token: None,
                                        expires_at: None,
                                        message,
                                    },
                                ),
                            }
                        });
                        continue;
                    }
                    if let UiCommand::ToggleMcpHttpServer { enable } = cmd {
                        if let Some(tx) = mcp_shutdown.take() {
                            let _ = tx.send(());
                        }
                        if !enable {
                            push_event(
                                &ev_tx,
                                &waker_clone,
                                CoreEvent::McpServerStatus {
                                    running: false,
                                    endpoint: None,
                                    message: "MCP HTTP 服务已停止".into(),
                                },
                            );
                            continue;
                        }
                        let cfg = MailDb::open(&paths.db_path)
                            .and_then(|db| db.load_ai_settings_secure(Some(&key)))
                            .map_err(|e| e.to_string());
                        let started = cfg.and_then(|ai| {
                            let addr = validate_loopback_bind(&ai.mcp_bind_addr)
                                .map_err(|e| e.to_string())?;
                            let server = Arc::new(McpServer::new(paths.db_path.clone()));
                            let router = build_mcp_router(server, ai.mcp_bearer_token)
                                .map_err(|e| e.to_string())?;
                            Ok((addr, router))
                        });
                        match started {
                            Ok((addr, router)) => {
                                let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                                let ev_tx_s = ev_tx.clone();
                                let waker_s = waker_clone.clone();
                                let bind_res = rt.block_on(tokio::net::TcpListener::bind(addr));
                                match bind_res {
                                    Ok(listener) => {
                                        let actual = listener
                                            .local_addr()
                                            .map(|a| format!("http://{a}/mcp"))
                                            .unwrap_or_else(|_| format!("http://{addr}/mcp"));
                                        mcp_shutdown = Some(tx);
                                        rt.spawn(async move {
                                            let _ =
                                                serve_mcp_http_with_shutdown(listener, router, rx)
                                                    .await;
                                        });
                                        push_event(
                                            &ev_tx_s,
                                            &waker_s,
                                            CoreEvent::McpServerStatus {
                                                running: true,
                                                endpoint: Some(actual.clone()),
                                                message: format!("MCP HTTP 已启动：{actual}"),
                                            },
                                        );
                                    }
                                    Err(e) => push_event(
                                        &ev_tx_s,
                                        &waker_s,
                                        CoreEvent::McpServerStatus {
                                            running: false,
                                            endpoint: None,
                                            message: format!("MCP 绑定端口失败：{e}"),
                                        },
                                    ),
                                }
                            }
                            Err(msg) => push_event(
                                &ev_tx,
                                &waker_clone,
                                CoreEvent::McpServerStatus {
                                    running: false,
                                    endpoint: None,
                                    message: msg,
                                },
                            ),
                        }
                        continue;
                    }
                    if let UiCommand::PauseCampaign { ref campaign_id } = cmd {
                        if let Ok(guard) = cancels_clone.lock()
                            && let Some(flag) = guard.get(campaign_id)
                        {
                            flag.store(true, Ordering::Relaxed);
                        }
                        continue;
                    }
                    if let UiCommand::StartCampaign { campaign_id } = cmd {
                        let flag = Arc::new(AtomicBool::new(false));
                        {
                            let Ok(mut guard) = cancels_clone.lock() else {
                                continue;
                            };
                            if let Some(existing) = guard.get(&campaign_id)
                                && !existing.load(Ordering::Relaxed)
                            {
                                push_event(
                                    &ev_tx,
                                    &waker_clone,
                                    CoreEvent::Error {
                                        message: "该群发任务正在运行中，请勿重复启动".into(),
                                    },
                                );
                                continue;
                            }
                            guard.insert(campaign_id.clone(), flag.clone());
                        }
                        let flag_cleanup = flag.clone();
                        let ev_tx_local = ev_tx.clone();
                        let waker_local = waker_clone.clone();
                        let paths_local = paths.clone();
                        let key_local = key.clone();
                        let cancels_done = cancels_clone.clone();
                        rt.spawn(async move {
                            let sender = SmtpCampaignSender::new(paths_local.clone(), key_local);
                            let res = match MailDb::open(&paths_local.db_path) {
                                Ok(mut db) => {
                                    let cid_prog = campaign_id.clone();
                                    let ev_prog = ev_tx_local.clone();
                                    let wk_prog = waker_local.clone();
                                    run_campaign(
                                        &mut db,
                                        &campaign_id,
                                        &sender,
                                        flag,
                                        ClockMode::RealTime,
                                        move |stats, status| {
                                            push_event(
                                                &ev_prog,
                                                &wk_prog,
                                                CoreEvent::CampaignProgress {
                                                    campaign_id: cid_prog.clone(),
                                                    stats: *stats,
                                                    status,
                                                },
                                            );
                                        },
                                    )
                                    .await
                                    .map_err(|e| e.to_string())
                                }
                                Err(e) => Err(e.to_string()),
                            };
                            if let Ok(mut guard) = cancels_done.lock()
                                && guard
                                    .get(&campaign_id)
                                    .is_some_and(|cur| Arc::ptr_eq(cur, &flag_cleanup))
                            {
                                guard.remove(&campaign_id);
                            }
                            match res {
                                Ok(summary) => push_event(
                                    &ev_tx_local,
                                    &waker_local,
                                    CoreEvent::CampaignFinished {
                                        campaign_id,
                                        stats: summary.stats,
                                        status: summary.final_status,
                                        message: format!(
                                            "群发任务{}：已发 {}/{}，失败 {}",
                                            summary.final_status.label_zh(),
                                            summary.stats.sent,
                                            summary.stats.total,
                                            summary.stats.failed
                                        ),
                                    },
                                ),
                                Err(message) => push_event(
                                    &ev_tx_local,
                                    &waker_local,
                                    CoreEvent::Error { message },
                                ),
                            }
                        });
                        continue;
                    }
                    let ev_tx_local = ev_tx.clone();
                    let waker_local = waker_clone.clone();
                    let paths_local = paths.clone();
                    let key_local = key.clone();
                    rt.block_on(handle_command(
                        cmd,
                        &paths_local,
                        &key_local,
                        &ev_tx_local,
                        &waker_local,
                    ));
                }
                idle_stop.store(true, Ordering::Relaxed);
            });

        Self {
            cmd_tx: Some(cmd_tx),
            ev_rx: Some(ev_rx),
            waker,
            campaign_cancels,
        }
    }

    pub fn pause_campaign(&self, campaign_id: &str) -> bool {
        if let Ok(guard) = self.campaign_cancels.lock()
            && let Some(flag) = guard.get(campaign_id)
        {
            flag.store(true, Ordering::Relaxed);
            return true;
        }
        self.send(UiCommand::PauseCampaign {
            campaign_id: campaign_id.to_owned(),
        })
    }

    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut guard) = self.waker.lock() {
            *guard = Some(waker);
        }
    }

    pub fn take_waker(&self) -> Option<Waker> {
        self.waker.lock().ok().and_then(|mut guard| guard.take())
    }

    pub fn is_enabled(&self) -> bool {
        self.cmd_tx.is_some()
    }

    pub fn send(&self, cmd: UiCommand) -> bool {
        self.cmd_tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    pub fn drain_events(&self) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        if let Some(rx) = self.ev_rx.as_ref() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }
}

async fn sleep_until_stopped(stop: &AtomicBool, total_secs: u64) {
    let mut waited_ms = 0u64;
    let target_ms = total_secs.saturating_mul(1000);
    while waited_ms < target_ms && !stop.load(Ordering::Relaxed) {
        let step = (target_ms - waited_ms).min(500);
        tokio::time::sleep(std::time::Duration::from_millis(step)).await;
        waited_ms += step;
    }
}

fn push_event(tx: &Sender<CoreEvent>, waker: &Arc<Mutex<Option<Waker>>>, ev: CoreEvent) {
    let _ = tx.send(ev);
    if let Ok(guard) = waker.lock()
        && let Some(w) = guard.as_ref()
    {
        w();
    }
}

fn resolve_test_secret(
    paths: &AppPaths,
    key: &MasterKey,
    account_id: Option<&str>,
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
    let db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
    let Some((_, _, Some(cred_ref))) = db.get_account_full(id).map_err(|e| e.to_string())? else {
        return Ok(secret);
    };
    decrypt_account_secret(key, &cred_ref).map_err(|e| e.to_string())
}

async fn handle_command(
    cmd: UiCommand,
    paths: &AppPaths,
    key: &MasterKey,
    ev_tx: &Sender<CoreEvent>,
    waker: &Arc<Mutex<Option<Waker>>>,
) {
    match cmd {
        UiCommand::TestConnection {
            account_id,
            config,
            secret,
        } => match resolve_test_secret(paths, key, account_id.as_deref(), *secret) {
            Ok(resolved_secret) => match test_account_connection(&config, &resolved_secret).await {
                Ok(message) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::ConnectionTested { ok: true, message },
                ),
                Err(err) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::ConnectionTested {
                        ok: false,
                        message: err.to_string(),
                    },
                ),
            },
            Err(message) => push_event(
                ev_tx,
                waker,
                CoreEvent::ConnectionTested { ok: false, message },
            ),
        },
        UiCommand::SaveAccount {
            id,
            name,
            email,
            config,
            secret,
        } => {
            let acc_id = id.unwrap_or_else(|| format!("acc-{}", Uuid::new_v4().simple()));
            let result = (|| -> Result<(), String> {
                let db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
                let cred_ref = if secret.password.as_deref().is_some_and(|s| !s.is_empty())
                    || secret.oauth_access_token.is_some()
                {
                    Some(encrypt_account_secret(key, &secret).map_err(|e| e.to_string())?)
                } else {
                    None
                };
                db.save_account_full(
                    &acc_id,
                    &name,
                    &email,
                    &config,
                    cred_ref.as_deref(),
                    true,
                    Utc::now().timestamp(),
                )
                .map_err(|e| e.to_string())?;
                db.ensure_default_folders(&acc_id)
                    .map_err(|e| e.to_string())?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    push_event(
                        ev_tx,
                        waker,
                        CoreEvent::AccountSaved {
                            account_id: acc_id.clone(),
                        },
                    );
                    // Immediately run initial sync after saving a brand-new account.
                    run_sync(paths, key, &acc_id, ev_tx, waker).await;
                }
                Err(message) => push_event(ev_tx, waker, CoreEvent::Error { message }),
            }
        }
        UiCommand::DeleteAccount { account_id } => {
            match MailDb::open(&paths.db_path).and_then(|db| db.delete_account(&account_id)) {
                Ok(()) => push_event(ev_tx, waker, CoreEvent::AccountDeleted { account_id }),
                Err(err) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::Error {
                        message: err.to_string(),
                    },
                ),
            }
        }
        UiCommand::SyncAccount { account_id } => {
            run_sync(paths, key, &account_id, ev_tx, waker).await;
        }
        UiCommand::SyncAllAccounts => {
            let ids = MailDb::open(&paths.db_path)
                .and_then(|db| db.list_accounts())
                .map(|list| {
                    list.into_iter()
                        .filter(|a| a.enabled)
                        .map(|a| a.id)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            for id in ids {
                run_sync(paths, key, &id, ev_tx, waker).await;
            }
        }
        UiCommand::SaveDraft { account_id, draft } => {
            let res = MailDb::open(&paths.db_path)
                .and_then(|mut db| db.save_draft(&account_id, &draft, Utc::now().timestamp()));
            match res {
                Ok(message_id) => push_event(ev_tx, waker, CoreEvent::DraftSaved { message_id }),
                Err(err) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::Error {
                        message: err.to_string(),
                    },
                ),
            }
        }
        UiCommand::SendDraft {
            account_id,
            draft,
            enable_tracking,
        } => {
            let res = async {
                let mut db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
                let blobs = BlobStore::new(&paths.blobs_dir).map_err(|e| e.to_string())?;
                send_draft_for_account(&mut db, &blobs, &account_id, key, &draft, enable_tracking)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            match res {
                Ok(saved_id) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::SendFinished {
                        ok: true,
                        saved_message_id: Some(saved_id),
                        error: None,
                    },
                ),
                Err(err) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::SendFinished {
                        ok: false,
                        saved_message_id: None,
                        error: Some(err),
                    },
                ),
            }
        }
        UiCommand::SyncMessageFlags {
            message_id,
            is_read,
            is_flagged,
            move_trash,
        } => {
            if let Ok(db) = MailDb::open(&paths.db_path) {
                let _ = sync_flag_to_remote(&db, key, &message_id, is_read, is_flagged, move_trash)
                    .await;
            }
        }
        UiCommand::SyncMoveMessage {
            account_id,
            from_remote_folder,
            remote_uid,
            target_folder_id,
        } => {
            if let Ok(db) = MailDb::open(&paths.db_path) {
                let _ = sync_move_to_remote(
                    &db,
                    key,
                    &account_id,
                    &from_remote_folder,
                    remote_uid,
                    &target_folder_id,
                )
                .await;
            }
        }
        UiCommand::CreateRemoteFolder {
            account_id,
            folder_id,
            name,
        } => {
            if let Ok(db) = MailDb::open(&paths.db_path) {
                let _ = create_remote_folder(&db, key, &account_id, &folder_id, &name).await;
            }
        }
        UiCommand::EmptyRemoteTrash { account_id } => {
            if let Ok(db) = MailDb::open(&paths.db_path) {
                let _ = expunge_remote_trash(&db, key, &account_id).await;
            }
        }
        UiCommand::SyncTrackingEvents => {
            let res = async {
                let db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
                let cfg = db
                    .load_tracker_config_secure(Some(key))
                    .map_err(|e| e.to_string())?;
                pull_tracking_events_to_db(&db, &cfg)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            match res {
                Ok(new_events) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::TrackingSynced {
                        new_events,
                        error: None,
                    },
                ),
                Err(err) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::TrackingSynced {
                        new_events: 0,
                        error: Some(err),
                    },
                ),
            }
        }
        UiCommand::ApproveAiSend { approval_id } => {
            let res = async {
                let mut db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
                let appr = db
                    .get_ai_approval(&approval_id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "审批单不存在".to_owned())?;
                let now = Utc::now().timestamp();
                if !db
                    .resolve_ai_approval(&approval_id, AiApprovalStatus::Approved, now)
                    .map_err(|e| e.to_string())?
                {
                    return Err("审批单已处理，禁止重复发送".to_owned());
                }
                let account_id = appr
                    .account_id
                    .or_else(|| {
                        db.list_accounts()
                            .ok()
                            .and_then(|v| v.into_iter().next().map(|a| a.id))
                    })
                    .ok_or_else(|| "无可用发信账号".to_owned())?;
                let blobs = BlobStore::new(&paths.blobs_dir).map_err(|e| e.to_string())?;
                match send_draft_for_account(&mut db, &blobs, &account_id, key, &appr.draft, true)
                    .await
                {
                    Ok(msg_id) => {
                        let _ = db.resolve_ai_approval(
                            &approval_id,
                            AiApprovalStatus::Sent,
                            Utc::now().timestamp(),
                        );
                        let _ = db.insert_ai_audit_log(&AiAuditLog {
                            id: format!("audit-{}", Uuid::new_v4().simple()),
                            client_name: "Human Approver".into(),
                            tool_name: "approve_send".into(),
                            payload_json: format!(r#"{{"approval_id":"{approval_id}"}}"#),
                            result_summary: format!("人工批准并已发送 {msg_id}"),
                            created_at: Utc::now().timestamp(),
                        });
                        Ok(format!("已批准并通过 SMTP 发送（{msg_id}）"))
                    }
                    Err(e) => {
                        let _ = db.resolve_ai_approval(
                            &approval_id,
                            AiApprovalStatus::Failed,
                            Utc::now().timestamp(),
                        );
                        Err(e.to_string())
                    }
                }
            }
            .await;
            match res {
                Ok(message) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::AiApprovalResolved {
                        approval_id,
                        ok: true,
                        message,
                    },
                ),
                Err(message) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::AiApprovalResolved {
                        approval_id,
                        ok: false,
                        message,
                    },
                ),
            }
        }
        UiCommand::RunAiAssist {
            kind,
            subject,
            body,
        } => {
            let res = async {
                let db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
                let ai = db
                    .load_ai_settings_secure(Some(key))
                    .map_err(|e| e.to_string())?;
                run_ai_assist(&ai, AiAssistKind::from_slug(&kind), &subject, &body)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            match res {
                Ok(out) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::AiAssistFinished {
                        ok: true,
                        output: out.output,
                        model_label: out.model_label,
                    },
                ),
                Err(err) => push_event(
                    ev_tx,
                    waker,
                    CoreEvent::AiAssistFinished {
                        ok: false,
                        output: format!("AI 处理失败：{err}"),
                        model_label: "错误".into(),
                    },
                ),
            }
        }
        UiCommand::StartCampaign { .. }
        | UiCommand::PauseCampaign { .. }
        | UiCommand::ToggleMcpHttpServer { .. }
        | UiCommand::UpdateSyncInterval { .. }
        | UiCommand::StartOAuthLogin { .. }
        | UiCommand::CheckForUpdate { .. }
        | UiCommand::DownloadUpdate { .. } => {}
    }
}

async fn dispatch_due_scheduled_sends(
    paths: &AppPaths,
    key: &MasterKey,
    ev_tx: &Sender<CoreEvent>,
    waker: &Arc<Mutex<Option<Waker>>>,
) {
    let due = MailDb::open(&paths.db_path)
        .and_then(|db| db.claim_due_scheduled_sends(Utc::now().timestamp()))
        .unwrap_or_default();
    for item in due {
        let res = async {
            let mut db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
            let blobs = BlobStore::new(&paths.blobs_dir).map_err(|e| e.to_string())?;
            send_draft_for_account(
                &mut db,
                &blobs,
                &item.account_id,
                key,
                &item.draft,
                item.enable_tracking,
            )
            .await
            .map_err(|e| e.to_string())
        }
        .await;
        match res {
            Ok(msg_id) => {
                if let Ok(db) = MailDb::open(&paths.db_path) {
                    let _ = db.complete_scheduled_send(&item.id, &item.outbox_msg_id, true, None);
                }
                push_event(
                    ev_tx,
                    waker,
                    CoreEvent::ScheduledSendDispatched {
                        id: item.id,
                        ok: true,
                        message: format!("定时邮件已发送（{msg_id}）"),
                    },
                );
            }
            Err(err) => {
                if let Ok(db) = MailDb::open(&paths.db_path) {
                    let _ = db.complete_scheduled_send(
                        &item.id,
                        &item.outbox_msg_id,
                        false,
                        Some(&err),
                    );
                }
                push_event(
                    ev_tx,
                    waker,
                    CoreEvent::ScheduledSendDispatched {
                        id: item.id,
                        ok: false,
                        message: format!("定时邮件发送失败：{err}"),
                    },
                );
            }
        }
    }
}

async fn run_sync(
    paths: &AppPaths,
    key: &MasterKey,
    account_id: &str,
    ev_tx: &Sender<CoreEvent>,
    waker: &Arc<Mutex<Option<Waker>>>,
) {
    push_event(
        ev_tx,
        waker,
        CoreEvent::SyncStarted {
            account_id: account_id.to_owned(),
        },
    );
    let res = async {
        let mut db = MailDb::open(&paths.db_path).map_err(|e| e.to_string())?;
        let blobs = BlobStore::new(&paths.blobs_dir).map_err(|e| e.to_string())?;
        let acc = account_id.to_owned();
        sync_account_to_db_with_retry(
            &mut db,
            &blobs,
            account_id,
            key,
            2,
            std::time::Duration::from_millis(500),
            |folder, fetched, total| {
                push_event(
                    ev_tx,
                    waker,
                    CoreEvent::SyncProgress {
                        account_id: acc.clone(),
                        folder: folder.to_owned(),
                        fetched,
                        total,
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())
    }
    .await;

    match res {
        Ok(new_messages) => push_event(
            ev_tx,
            waker,
            CoreEvent::SyncFinished {
                account_id: account_id.to_owned(),
                new_messages,
                error: None,
            },
        ),
        Err(err) => push_event(
            ev_tx,
            waker,
            CoreEvent::SyncFinished {
                account_id: account_id.to_owned(),
                new_messages: 0,
                error: Some(err),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustmail_core::model::{AccountAuthMode, AccountConfig, AccountProtocol, TlsSecurity};

    #[test]
    fn resolve_test_secret_falls_back_to_saved_encrypted_credentials() {
        let dir = std::env::temp_dir().join(format!("rustmail-worker-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = AppPaths::resolve_with_exe(None, Some(dir.to_str().unwrap())).unwrap();
        let key = MasterKey::from_bytes([7u8; 32]);
        let db = MailDb::open(&paths.db_path).unwrap();

        let saved_secret = AccountSecret {
            password: Some("stored-auth-code".into()),
            ..AccountSecret::default()
        };
        let cred_ref = encrypt_account_secret(&key, &saved_secret).unwrap();
        let cfg = AccountConfig {
            protocol: AccountProtocol::Imap,
            imap_host: "imap.example.com".into(),
            imap_port: 993,
            imap_tls: TlsSecurity::ImplicitTls,
            pop3_host: String::new(),
            pop3_port: 995,
            pop3_tls: TlsSecurity::ImplicitTls,
            smtp_host: "smtp.example.com".into(),
            smtp_port: 465,
            smtp_tls: TlsSecurity::ImplicitTls,
            username: "user@example.com".into(),
            auth_mode: AccountAuthMode::Password,
            keep_on_server: true,
            oauth_provider: None,
            oauth_client_id: None,
        };
        db.save_account_full(
            "acc-saved",
            "Work",
            "user@example.com",
            &cfg,
            Some(&cred_ref),
            true,
            0,
        )
        .unwrap();

        // Explicit new secret wins over stored secret.
        let fresh = AccountSecret {
            password: Some("new-code".into()),
            ..AccountSecret::default()
        };
        let resolved_fresh = resolve_test_secret(&paths, &key, Some("acc-saved"), fresh).unwrap();
        assert_eq!(resolved_fresh.password.as_deref(), Some("new-code"));

        // Empty edit secret falls back to decrypted stored credential.
        let resolved_saved =
            resolve_test_secret(&paths, &key, Some("acc-saved"), AccountSecret::default()).unwrap();
        assert_eq!(resolved_saved.password.as_deref(), Some("stored-auth-code"));

        // New account with empty secret stays empty without error.
        let resolved_none =
            resolve_test_secret(&paths, &key, None, AccountSecret::default()).unwrap();
        assert!(resolved_none.password.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
