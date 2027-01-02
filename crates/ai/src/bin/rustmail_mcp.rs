use std::env;
use std::path::PathBuf;
use std::sync::Arc;

use rustmail_ai::http::{build_mcp_router, validate_loopback_bind};
use rustmail_ai::mcp::McpServer;
use rustmail_core::storage::AppPaths;

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    let mut http_addr: Option<String> = None;
    let mut db_path: Option<PathBuf> = None;
    let mut token = env::var("RUSTMAIL_MCP_TOKEN").unwrap_or_default();
    let mut owner_user_id = env::var("RUSTMAIL_MCP_OWNER_USER_ID").unwrap_or_default();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--http" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数 --http 缺少地址值");
                    std::process::exit(2);
                };
                http_addr = Some(val.clone());
                i += 1;
            }
            "--db" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数 --db 缺少文件路径");
                    std::process::exit(2);
                };
                db_path = Some(PathBuf::from(val));
                i += 1;
            }
            "--token" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数 --token 缺少令牌值");
                    std::process::exit(2);
                };
                token = val.clone();
                i += 1;
            }
            "--owner-user-id" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数 --owner-user-id 缺少用户 ID");
                    std::process::exit(2);
                };
                owner_user_id = val.clone();
                i += 1;
            }
            "--stdio" => {}
            other => {
                eprintln!("未知参数：{other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    let resolved_db = match db_path {
        Some(p) => p,
        None => match AppPaths::resolve() {
            Ok(p) => p.db_path,
            Err(e) => {
                eprintln!("无法解析默认数据目录：{e}");
                std::process::exit(2);
            }
        },
    };
    let owner_uid = owner_user_id.trim().to_owned();
    if owner_uid.is_empty() {
        eprintln!(
            "必须通过 --owner-user-id 或环境变量 RUSTMAIL_MCP_OWNER_USER_ID 指定绑定用户 ID"
        );
        std::process::exit(2);
    }
    let server = Arc::new(McpServer::new_for_user(resolved_db, owner_uid));

    if let Some(addr_str) = http_addr {
        let addr = match validate_loopback_bind(&addr_str) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("错误：{e}");
                std::process::exit(2);
            }
        };
        let router = match build_mcp_router(server, token) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("错误：{e}");
                std::process::exit(2);
            }
        };
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .expect("failed to bind loopback MCP listener");
        eprintln!("rustmail-mcp HTTP listening on http://{addr}/mcp");
        axum::serve(listener, router)
            .await
            .expect("MCP HTTP exited");
    } else {
        let stdin = tokio::io::BufReader::new(tokio::io::stdin());
        let stdout = tokio::io::stdout();
        if let Err(e) = server
            .serve_stdio_io("STDIO MCP Client", stdin, stdout)
            .await
        {
            eprintln!("rustmail-mcp stdio error: {e}");
            std::process::exit(1);
        }
    }
}
