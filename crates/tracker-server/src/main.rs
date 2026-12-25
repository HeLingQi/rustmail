use std::env;
use std::path::PathBuf;
use std::sync::Arc;

use rustmail_tracker::{TrackerServerConfig, TrackerState, TrackerStore, build_router};
use rustmail_tracking::TokenSigner;

#[tokio::main]
async fn main() {
    let signing_secret = env::var("TRACKER_SECRET").unwrap_or_default();
    let api_token = env::var("TRACKER_API_TOKEN").unwrap_or_default();
    if signing_secret.trim().is_empty() || api_token.trim().is_empty() {
        eprintln!("错误：必须设置非空环境变量 TRACKER_SECRET 与 TRACKER_API_TOKEN");
        std::process::exit(2);
    }

    let cfg = TrackerServerConfig {
        bind_addr: env::var("TRACKER_BIND").unwrap_or_else(|_| "0.0.0.0:8090".into()),
        db_path: PathBuf::from(
            env::var("TRACKER_DB_PATH").unwrap_or_else(|_| "./tracker.db".into()),
        ),
        signing_secret,
        api_token,
        self_open_grace_secs: env::var("TRACKER_GRACE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10),
    };

    let store = TrackerStore::open(&cfg.db_path).expect("failed to open tracker SQLite database");
    let state = Arc::new(TrackerState {
        store,
        signer: TokenSigner::new(cfg.signing_secret.into_bytes()),
        api_token: cfg.api_token,
        self_open_grace_secs: cfg.self_open_grace_secs,
    });
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&cfg.bind_addr)
        .await
        .expect("failed to bind tracker listener");
    println!("rustmail-tracker listening on {}", cfg.bind_addr);
    axum::serve(listener, app)
        .await
        .expect("tracker server exited with error");
}
