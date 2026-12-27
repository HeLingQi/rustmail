use std::io::Cursor;
use std::sync::Arc;

use rustmail_ai::AiError;
use rustmail_ai::assistant::{AiAssistKind, run_ai_assist};
use rustmail_ai::http::{build_mcp_router, validate_loopback_bind};
use rustmail_ai::mcp::McpServer;
use rustmail_core::db::MailDb;
use rustmail_core::ipc::{MessageFilter, MessageSort};
use rustmail_core::model::{AiApprovalStatus, AiSettings};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
async fn stdio_mcp_tools_approval_hard_boundary_and_audit_log() {
    let dir = std::env::temp_dir().join(format!("rustmail-mcp-stdio-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("mail.db");
    {
        let mut db = MailDb::open(&db_path).unwrap();
        db.seed_demo_data().unwrap();
    }

    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_accounts","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_emails","arguments":{"query":"报价"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"read_email","arguments":{"message_id":"msg-1"}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"list_contacts","arguments":{"query":"Alex"}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"create_draft","arguments":{"account_id":"acc-work","to_addrs":["alex@luma.example"],"subject":"AI Draft","text_body":"Draft body"}}}),
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"preview_campaign","arguments":{"subject_template":"{Hi|Hello} {{姓名}}","text_template":"Body","email":"a@example.com","vars":{"姓名":"Sam"}}}}),
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"submit_send_approval","arguments":{"account_id":"acc-work","to_addrs":["alex@luma.example"],"subject":"Pending Approval","text_body":"Wait for human","reason":"AI follow-up"}}}),
    ];
    let mut input = String::new();
    for r in &requests {
        input.push_str(&serde_json::to_string(r).unwrap());
        input.push('\n');
    }

    let server = McpServer::new(db_path.clone());
    let mut output = Vec::new();
    server
        .serve_stdio_io(
            "Codex Test",
            tokio::io::BufReader::new(Cursor::new(input)),
            &mut output,
        )
        .await
        .unwrap();

    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // 10 inputs minus 1 notification = 9 responses.
    assert_eq!(lines.len(), 9);
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 7);
    for resp in &lines[2..] {
        assert_eq!(resp["result"]["isError"], false, "tool failed: {resp}");
    }
    let acc_text = lines[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!acc_text.contains("credential_ref"));
    assert!(!acc_text.contains("password"));

    // Hard boundary check: Sent folder stays at seeded count (1), new approval is Pending.
    let db = MailDb::open(&db_path).unwrap();
    let sent = db
        .list_messages_in_folder("fld-sent", MessageFilter::All, MessageSort::DateDesc)
        .unwrap();
    assert_eq!(sent.len(), 1);
    let approvals = db
        .list_ai_approvals(Some(AiApprovalStatus::Pending), 10)
        .unwrap();
    assert!(
        approvals
            .iter()
            .any(|a| a.draft.subject == "Pending Approval" && a.client_name == "Codex Test")
    );
    let logs = db.list_ai_audit_logs(20).unwrap();
    assert!(logs.len() >= 7);

    // CRLF-injected recipient addresses must be stripped/rejected by submit_send_approval.
    let bad_req = json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"submit_send_approval","arguments":{"account_id":"acc-work","to_addrs":["bad@example.com\r\nRCPT TO:<evil@example.com>"],"subject":"Inject","text_body":"x"}}});
    let bad_resp = server
        .handle_jsonrpc("Untrusted", &bad_req.to_string())
        .unwrap();
    assert_eq!(bad_resp["result"]["isError"], true);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn http_mcp_rejects_non_loopback_enforces_bearer_auth_and_serves_tools() {
    assert!(matches!(
        validate_loopback_bind("0.0.0.0:8787"),
        Err(AiError::NonLoopbackBindForbidden(_))
    ));
    assert!(matches!(
        validate_loopback_bind("192.168.1.10:8787"),
        Err(AiError::NonLoopbackBindForbidden(_))
    ));
    assert!(validate_loopback_bind("127.0.0.1:8787").is_ok());
    assert!(validate_loopback_bind("[::1]:8787").is_ok());

    let dir = std::env::temp_dir().join(format!("rustmail-mcp-http-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("mail.db");
    {
        let mut db = MailDb::open(&db_path).unwrap();
        db.seed_demo_data().unwrap();
    }

    let server = Arc::new(McpServer::new(db_path.clone()));
    let router = build_mcp_router(server, "mcp-secret-token".into()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_accounts","arguments":{}}}"#;

    // Missing token -> 401.
    let mut s1 = TcpStream::connect(addr).await.unwrap();
    s1.write_all(
        format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut resp1 = String::new();
    s1.read_to_string(&mut resp1).await.unwrap();
    assert!(resp1.starts_with("HTTP/1.1 401"));

    // Valid Bearer -> 200.
    let mut s2 = TcpStream::connect(addr).await.unwrap();
    s2.write_all(
        format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer mcp-secret-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut resp2 = String::new();
    s2.read_to_string(&mut resp2).await.unwrap();
    assert!(resp2.starts_with("HTTP/1.1 200"));
    assert!(resp2.contains("ming@example.com"));

    // DNS rebinding Host header -> 403.
    let mut s3 = TcpStream::connect(addr).await.unwrap();
    s3.write_all(
        format!(
            "POST /mcp HTTP/1.1\r\nHost: evil.attacker.com\r\nAuthorization: Bearer mcp-secret-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut resp3 = String::new();
    s3.read_to_string(&mut resp3).await.unwrap();
    assert!(resp3.starts_with("HTTP/1.1 403"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn builtin_assistant_calls_mock_openai_endpoint_and_falls_back_offline() {
    let offline = run_ai_assist(
        &AiSettings::default(),
        AiAssistKind::Summarize,
        "选品会",
        "第一行内容\n第二行内容",
    )
    .await
    .unwrap();
    assert!(!offline.used_remote_llm);
    assert!(offline.output.contains("离线摘要"));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sock.read(&mut buf).await.unwrap();
        let json = r#"{"choices":[{"message":{"content":"远程模型摘要结果"}}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
    });

    let cfg = AiSettings {
        llm_base_url: format!("http://{addr}/v1"),
        llm_model: "mock-model".into(),
        llm_api_key: "sk-mock".into(),
        ..AiSettings::default()
    };
    let remote = run_ai_assist(&cfg, AiAssistKind::Summarize, "报价", "测试正文")
        .await
        .unwrap();
    assert!(remote.used_remote_llm);
    assert_eq!(remote.model_label, "mock-model");
    assert_eq!(remote.output, "远程模型摘要结果");
}
