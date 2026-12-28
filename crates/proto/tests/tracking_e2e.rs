use std::sync::{Arc, Mutex};

use rustmail_core::blob::BlobStore;
use rustmail_core::db::MailDb;
use rustmail_core::model::{
    AccountAuthMode, AccountConfig, AccountProtocol, AccountSecret, ComposeDraft, TlsSecurity,
    TrackStatusBadge,
};
use rustmail_core::vault::MasterKey;
use rustmail_proto::service::{encrypt_account_secret, send_draft_for_account};
use rustmail_proto::tracking::{correlate_inbound_message_tracking, pull_tracking_events_to_db};
use rustmail_tracking::{PullEventsResponse, TrackEvent, TrackEventKind, TrackerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn full_tracking_closed_loop_rewrite_register_pull_reply_and_dsn_bounce() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    // 1. Mock SMTP server capturing transmitted raw MIME.
    let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_addr = smtp_listener.local_addr().unwrap();
    let captured_mime = Arc::new(Mutex::new(String::new()));
    let mime_ref = captured_mime.clone();

    let smtp_task = tokio::spawn(async move {
        let (sock, _) = smtp_listener.accept().await.unwrap();
        let mut r = tokio::io::BufReader::new(sock);
        let mut line = String::new();
        use tokio::io::AsyncBufReadExt;
        r.get_mut()
            .write_all(b"220 mock-smtp ready\r\n")
            .await
            .unwrap();
        loop {
            line.clear();
            if r.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            let t = line.trim_end_matches(['\r', '\n']);
            if t.starts_with("EHLO") {
                r.get_mut()
                    .write_all(b"250-mock\r\n250 AUTH PLAIN\r\n")
                    .await
                    .unwrap();
            } else if t.starts_with("AUTH PLAIN") {
                r.get_mut().write_all(b"235 ok\r\n").await.unwrap();
            } else if t.starts_with("MAIL FROM:") || t.starts_with("RCPT TO:") {
                r.get_mut().write_all(b"250 ok\r\n").await.unwrap();
            } else if t == "DATA" {
                r.get_mut().write_all(b"354 go\r\n").await.unwrap();
                let mut body = String::new();
                loop {
                    line.clear();
                    r.read_line(&mut line).await.unwrap();
                    if line == ".\r\n" {
                        break;
                    }
                    body.push_str(&line);
                }
                *mime_ref.lock().unwrap() = body;
                r.get_mut().write_all(b"250 queued\r\n").await.unwrap();
            } else if t == "QUIT" {
                r.get_mut().write_all(b"221 bye\r\n").await.unwrap();
                break;
            }
        }
    });

    // 2. Mock HTTP tracker server handling POST /api/v1/tracks and GET /api/v1/events.
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    let registered_track_id = Arc::new(Mutex::new(String::new()));
    let reg_ref = registered_track_id.clone();

    let http_task = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = http_listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            if req.starts_with("POST /api/v1/tracks") {
                let body = req.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                let v: serde_json::Value = serde_json::from_str(body).unwrap();
                let tid = v["track_id"].as_str().unwrap().to_owned();
                *reg_ref.lock().unwrap() = tid;
                sock.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                )
                .await
                .unwrap();
            } else if req.starts_with("GET /api/v1/events") {
                let tid = reg_ref.lock().unwrap().clone();
                let payload = PullEventsResponse {
                    events: vec![
                        TrackEvent {
                            id: "remote-open-1".into(),
                            track_id: tid.clone(),
                            kind: TrackEventKind::Opened,
                            occurred_at: 2_000,
                            ip: Some("1.2.3.4".into()),
                            location: None,
                            user_agent: Some("Apple-MPP".into()),
                            detail: Some("通过 Apple MPP 预加载".into()),
                            is_privacy_proxy: true,
                        },
                        TrackEvent {
                            id: "remote-click-1".into(),
                            track_id: tid,
                            kind: TrackEventKind::Clicked,
                            occurred_at: 2_100,
                            ip: Some("8.8.8.8".into()),
                            location: None,
                            user_agent: Some("Mozilla/5.0".into()),
                            detail: Some("https://example.com/quote".into()),
                            is_privacy_proxy: false,
                        },
                    ],
                    next_cursor: 2,
                };
                let json = serde_json::to_string(&payload).unwrap();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        }
    });

    let dir = std::env::temp_dir().join(format!("rustmail-trk-e2e-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = MailDb::open(dir.join("mail.db")).unwrap();
    let blobs = BlobStore::new(dir.join("blobs")).unwrap();
    let key = MasterKey::from_bytes([9u8; 32]);

    let tracker_cfg = TrackerConfig {
        enabled: true,
        base_url: format!("http://{http_addr}"),
        api_token: "secret-api-tok".into(),
        signing_secret: "secret-hmac".into(),
        self_open_grace_secs: 10,
    };
    db.save_tracker_config(&tracker_cfg).unwrap();

    let acc_cfg = AccountConfig {
        protocol: AccountProtocol::Pop3,
        imap_host: String::new(),
        imap_port: 993,
        imap_tls: TlsSecurity::Plain,
        pop3_host: "127.0.0.1".into(),
        pop3_port: 110,
        pop3_tls: TlsSecurity::Plain,
        smtp_host: "127.0.0.1".into(),
        smtp_port: smtp_addr.port(),
        smtp_tls: TlsSecurity::Plain,
        username: "me@example.com".into(),
        auth_mode: AccountAuthMode::Password,
        keep_on_server: true,
        oauth_provider: None,
        oauth_client_id: None,
    };
    let cred = encrypt_account_secret(&key, &{
        let mut __sec = AccountSecret::default();
        __sec.password = Some("pw".into());
        __sec
    })
    .unwrap();
    db.save_account_full(
        "acc-t",
        "我",
        "me@example.com",
        &acc_cfg,
        Some(&cred),
        true,
        1,
    )
    .unwrap();

    let draft = ComposeDraft {
        from_name: "周明".into(),
        from_addr: "me@example.com".into(),
        to_addrs: vec![("客户".into(), "client@example.com".into())],
        cc_addrs: Vec::new(),
        bcc_addrs: Vec::new(),
        subject: "报价单".into(),
        text_body: "查看报价".into(),
        html_body: Some(
            r#"<html><body><a href="https://example.com/quote">报价</a> <a href="mailto:me@example.com">联系</a> <a href="https://example.com/unsubscribe">退订</a></body></html>"#.into(),
        ),
        in_reply_to: None,
        attachments: vec![rustmail_core::model::DraftAttachment {
            filename: "quote.txt".into(),
            content_type: "text/plain".into(),
            data: b"quote body".to_vec(),
        }],
    };

    let msg_id = send_draft_for_account(&mut db, &blobs, "acc-t", &key, &draft, true)
        .await
        .unwrap();
    smtp_task.await.unwrap();

    let mime = captured_mime.lock().unwrap().clone();
    let parsed_sent = rustmail_core::mime::parse_raw_email(mime.as_bytes()).unwrap();
    let html = parsed_sent.html_body.unwrap();
    assert!(html.contains("/c/"));
    assert!(html.contains("/o/"));
    assert!(html.contains(".gif"));
    assert!(html.contains("mailto:me@example.com"));
    assert!(html.contains("https://example.com/unsubscribe"));

    // Pull remote Opened + Clicked events.
    let pulled = pull_tracking_events_to_db(&db, &tracker_cfg).await.unwrap();
    http_task.await.unwrap();
    assert_eq!(pulled, 2);

    // Correlate inbound customer reply via actual wire Message-ID from SMTP stream.
    let sent_detail = db.get_message_detail(&msg_id).unwrap().unwrap();
    assert_eq!(sent_detail.attachments.len(), 1);
    assert_eq!(
        parsed_sent.message_id,
        sent_detail.summary.message_id.trim_matches(['<', '>'])
    );
    let parent_mid = format!("<{}>", parsed_sent.message_id);
    correlate_inbound_message_tracking(
        &db,
        b"From: client@example.com\r\nSubject: Re: Quote\r\n\r\nThanks",
        Some(&parent_mid),
        "客户",
        "client@example.com",
        "Re: 报价单",
        2_200,
    )
    .unwrap();

    // Correlate RFC 3464 DSN bounce report.
    let dsn_raw = format!(
        "From: MAILER-DAEMON@example.com\r\nContent-Type: message/delivery-status\r\n\r\nAction: failed\r\nStatus: 5.1.1\r\nFinal-Recipient: rfc822; client@example.com\r\nOriginal-Message-ID: {parent_mid}\r\nDiagnostic-Code: smtp; 550 user unknown\r\n"
    );
    correlate_inbound_message_tracking(
        &db,
        dsn_raw.as_bytes(),
        None,
        "MAILER-DAEMON",
        "mailer-daemon@example.com",
        "Undelivered",
        2_300,
    )
    .unwrap();

    let final_detail = db.get_message_detail(&msg_id).unwrap().unwrap();
    let kinds: Vec<TrackEventKind> = final_detail.track_events.iter().map(|e| e.kind).collect();
    assert!(kinds.contains(&TrackEventKind::Sent));
    assert!(kinds.contains(&TrackEventKind::Opened));
    assert!(kinds.contains(&TrackEventKind::Clicked));
    assert!(kinds.contains(&TrackEventKind::Replied));
    assert!(kinds.contains(&TrackEventKind::Bounced));
    assert_eq!(final_detail.summary.track_status, TrackStatusBadge::Bounced);
    assert!(
        final_detail
            .track_events
            .iter()
            .any(|e| e.kind == TrackEventKind::Opened && e.is_privacy_proxy)
    );

    let _ = std::fs::remove_dir_all(&dir);
}
