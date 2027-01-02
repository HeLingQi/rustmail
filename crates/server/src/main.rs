#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as HyperAutoBuilder;
use hyper_util::service::TowerToHyperService;
use rustmail_core::db::MailDb;
use rustmail_core::storage::{AppPaths, FileKeyStore, load_or_create_master_key};
use rustmail_server::auth::generate_random_token;
use rustmail_server::build_app;
use rustmail_server::config::{EXAMPLE_CONFIG_YAML, ServerConfig};
use rustmail_server::oauth_connect::ConnectClient;
use rustmail_server::rate_limit::LoginRateLimiter;
use rustmail_server::state::AppState;
use rustmail_server::tls::build_tls_acceptor;
use rustmail_server::worker::spawn_background_workers;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tracing::{error, info, warn};
use uuid::Uuid;

struct CliArgs {
    config_path: Option<PathBuf>,
    demo: bool,
    init_config: Option<PathBuf>,
    show_version: bool,
    show_help: bool,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = std::env::args().skip(1);
    let mut out = CliArgs {
        config_path: std::env::var("RUSTMAIL_CONFIG")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        demo: false,
        init_config: None,
        show_version: false,
        show_help: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                let p = args.next().ok_or("--config 缺少文件路径")?;
                out.config_path = Some(PathBuf::from(p));
            }
            "--demo" => out.demo = true,
            "--version" | "-V" => out.show_version = true,
            "--help" | "-h" => out.show_help = true,
            "--init-config" => {
                let p = args
                    .next()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("config.yaml"));
                out.init_config = Some(p);
            }
            other => return Err(format!("未知参数：{other}（使用 --help 查看帮助）")),
        }
    }
    Ok(out)
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("参数错误：{e}");
            std::process::exit(2);
        }
    };

    if cli.show_help {
        println!(
            "RustMail {} - 自托管单二进制 Web 邮箱服务\n\n\
             用法:\n  rustmail [选项]\n\n\
             选项:\n  -c, --config <path>      YAML 配置文件路径（或环境变量 RUSTMAIL_CONFIG）\n  \
             --init-config [path]     写入默认 config.yaml 示例文件\n  \
             --demo                   空库时自动注入演示数据\n  \
             -V, --version            显示版本\n  \
             -h, --help               显示帮助\n\n\
             登录环境变量:\n  OAUTH_ISSUER / OAUTH_CLIENT_ID / OAUTH_CLIENT_SECRET / OAUTH_REDIRECT_URI / OAUTH_SCOPE",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    if cli.show_version {
        println!("rustmail {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Some(path) = cli.init_config {
        if path.exists() {
            eprintln!("文件已存在，拒绝覆盖：{}", path.display());
            std::process::exit(1);
        }
        if let Err(e) = std::fs::write(&path, EXAMPLE_CONFIG_YAML) {
            eprintln!("写入配置文件失败：{e}");
            std::process::exit(1);
        }
        println!("已写入配置示例：{}", path.display());
        return;
    }
    let _ = io::stdout();

    let config = match ServerConfig::load_or_default(cli.config_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            error!("{e}");
            std::process::exit(1);
        }
    };

    rustmail_proto::tls::set_allow_private_hosts(config.server.allow_private_mail_hosts);
    let mut paths = match AppPaths::from_data_dir(&config.storage.data_dir) {
        Ok(p) => p,
        Err(e) => {
            error!("初始化数据目录失败：{e}");
            std::process::exit(1);
        }
    };
    if let Some(custom_key) = &config.storage.master_key_file {
        paths.key_path = custom_key.clone();
    }
    let master_key = match load_or_create_master_key(&FileKeyStore::new(&paths.key_path)) {
        Ok(k) => k,
        Err(e) => {
            error!("加载主密钥失败：{e}");
            std::process::exit(1);
        }
    };

    let tracking_secret = {
        let mut db = match MailDb::open(&paths.db_path) {
            Ok(d) => d,
            Err(e) => {
                error!("打开 SQLite 数据库失败：{e}");
                std::process::exit(1);
            }
        };
        if cli.demo && db.seed_demo_data().unwrap_or(false) {
            info!("已注入演示数据（--demo）");
        }
        let _ = db.set_auto_sync_interval_mins(config.sync.auto_sync_interval_mins);
        match db.migrate_vault_v1_to_v2(&master_key) {
            Ok(upgraded) if upgraded > 0 => {
                info!("已将 {upgraded} 条存量密文升级为 AAD 绑定 v2 格式");
            }
            Ok(_) => {}
            Err(e) => warn!("存量密文升级为 AAD v2 失败：{e}"),
        }

        let mut trk = db
            .load_tracker_config_secure(Some(&master_key))
            .unwrap_or_default();
        trk.enabled = config.tracking.enabled;
        trk.self_open_grace_secs = config.tracking.self_open_grace_secs;
        if trk.base_url.trim().is_empty() {
            trk.base_url = config.server.public_base_url.clone();
        }
        if !config.tracking.signing_secret.trim().is_empty() {
            trk.signing_secret = config.tracking.signing_secret.trim().to_owned();
        } else if trk.signing_secret.trim().is_empty() {
            trk.signing_secret =
                generate_random_token().unwrap_or_else(|_| Uuid::new_v4().to_string());
        }
        let _ = db.save_tracker_config_secure(&trk, Some(&master_key));
        trk.signing_secret
    };

    let connect_client = match ConnectClient::new() {
        Ok(c) => c,
        Err(e) => {
            error!("{e}");
            std::process::exit(1);
        }
    };

    let (events_tx, _) = broadcast::channel(256);
    let cookie_secure = config.resolve_cookie_secure();
    let sync_interval_secs = (config.sync.auto_sync_interval_mins as u64) * 60;
    let tracking_enabled = config.tracking.enabled;
    let bind_addr = config.server.bind_addr.clone();
    let tls_cfg = config.server.tls.clone();

    let state = Arc::new(AppState {
        config,
        paths,
        master_key: std::sync::RwLock::new(master_key),
        restore_lock: Mutex::new(()),
        cookie_secure,
        connect_client,
        connect_flows: Mutex::new(HashMap::new()),
        connect_tickets: Mutex::new(HashMap::new()),
        events_tx,
        login_limiter: LoginRateLimiter::new(Duration::from_secs(15 * 60), 20),
        campaign_cancels: Mutex::new(HashMap::new()),
        in_flight_syncs: Mutex::new(std::collections::HashSet::new()),
        oauth_flows: Mutex::new(HashMap::new()),
        oauth_results: Mutex::new(HashMap::new()),
        oauth_statuses: Mutex::new(HashMap::new()),
        sync_interval_secs: AtomicU64::new(sync_interval_secs),
        tracking_enabled: AtomicBool::new(tracking_enabled),
        tracking_secret: Mutex::new(tracking_secret),
        demo_mode: cli.demo,
    });

    let shutdown_flag = Arc::new(AtomicBool::new(false));
    spawn_background_workers(state.clone(), shutdown_flag.clone());

    let app = build_app(state.clone());
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(l) => l,
        Err(e) => {
            error!("监听地址 {bind_addr} 失败：{e}");
            std::process::exit(1);
        }
    };
    let local = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or(bind_addr);

    if let Some(tls) = tls_cfg {
        let acceptor = match build_tls_acceptor(&tls.cert_file, &tls.key_file) {
            Ok(a) => a,
            Err(e) => {
                error!("{e}");
                std::process::exit(1);
            }
        };
        info!("RustMail HTTPS 服务已启动：https://{local}");
        let conn_sem = Arc::new(tokio::sync::Semaphore::new(2048));
        let mut conn_tasks = tokio::task::JoinSet::new();
        let shutdown = shutdown_signal();
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                Some(_) = conn_tasks.join_next(), if !conn_tasks.is_empty() => {}
                accepted = listener.accept() => {
                    let (stream, peer_addr) = match accepted {
                        Ok(v) => v,
                        Err(e) => {
                            warn!("accept error: {e}");
                            continue;
                        }
                    };
                    let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let acceptor = acceptor.clone();
                    let router = app.clone();
                    let mut builder = HyperAutoBuilder::new(TokioExecutor::new());
                    builder
                        .http1()
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(15));
                    conn_tasks.spawn(async move {
                        let _permit = permit;
                        let Ok(Ok(tls_stream)) = tokio::time::timeout(
                            Duration::from_secs(10),
                            acceptor.accept(stream),
                        )
                        .await
                        else {
                            return;
                        };
                        let io = TokioIo::new(tls_stream);
                        let svc_router =
                            router.layer(axum::Extension(axum::extract::ConnectInfo(peer_addr)));
                        let hyper_svc = TowerToHyperService::new(svc_router);
                        if let Err(e) = builder.serve_connection(io, hyper_svc).await {
                            warn!("tls connection error from {peer_addr}: {e}");
                        }
                    });
                }
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while conn_tasks.join_next().await.is_some() {}
        })
        .await;
    } else {
        info!("RustMail HTTP 服务已启动：http://{local}");
        if let Err(e) = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal())
        .await
        {
            error!("服务运行出错：{e}");
            std::process::exit(1);
        }
    }

    shutdown_flag.store(true, Ordering::Relaxed);
    state.cancel_all_campaigns();
    info!("RustMail 已优雅退出");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
