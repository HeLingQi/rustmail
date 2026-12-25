use std::net::SocketAddr;
use std::sync::Arc;

use chrono::Utc;
use rustmail_tracker::{TrackerState, TrackerStore, build_router};
use rustmail_tracking::{PullEventsResponse, TokenSigner, TrackEventKind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn http_req(addr: SocketAddr, raw: &str) -> (u16, String, Vec<u8>) {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    sock.write_all(raw.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    sock.read_to_end(&mut buf).await.unwrap();
    let sep = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("valid HTTP response");
    let head = String::from_utf8_lossy(&buf[..sep]).into_owned();
    let body = buf[sep + 4..].to_vec();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, head, body)
}

#[tokio::test]
async fn tracker_server_auth_anti_false_positive_redirect_and_cursor_sync() {
    let secret = "super-secret-hmac";
    let token = "api-bearer-token";
    let state = Arc::new(TrackerState {
        store: TrackerStore::open_in_memory().unwrap(),
        signer: TokenSigner::new(secret.as_bytes().to_vec()),
        api_token: token.into(),
        self_open_grace_secs: 10,
    });
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Health check.
    let (code, _, _) = http_req(
        addr,
        &format!("GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 200);

    // Protected endpoints reject missing/wrong bearer token.
    let (code, _, _) = http_req(
        addr,
        &format!("GET /api/v1/events HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 401);

    let signer = TokenSigner::new(secret.as_bytes().to_vec());
    let now = Utc::now().timestamp();

    // Register track-self (sent just now -> self-open suppressed) & track-main (sent 60s ago).
    for (tid, sent_at) in [("trk-self", now), ("trk-main", now - 60)] {
        let body = format!(
            r#"{{"track_id":"{tid}","sent_at":{sent_at},"recipient_email":"client@example.com"}}"#
        );
        let req = format!(
            "POST /api/v1/tracks HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (code, _, _) = http_req(addr, &req).await;
        assert_eq!(code, 200);
    }

    // Self-open within 10s -> returns GIF but records NO event.
    let tok_self = signer.sign_open_token("trk-self");
    let (code, head, body) = http_req(
        addr,
        &format!("GET /o/{tok_self}.gif HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: Mozilla/5.0\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 200);
    assert!(head.to_ascii_lowercase().contains("image/gif"));
    assert_eq!(&body[..6], b"GIF89a");

    // Security scanner UA -> suppressed.
    let tok_main = signer.sign_open_token("trk-main");
    let (code, _, _) = http_req(
        addr,
        &format!("GET /o/{tok_main}.gif HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: Proofpoint-Scanner/1.0\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 200);

    // Privacy proxy open -> recorded with is_privacy_proxy = true.
    let (code, _, _) = http_req(
        addr,
        &format!("GET /o/{tok_main}.gif HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: Mozilla/5.0 Apple-MPP\r\nX-Forwarded-For: 1.2.3.4\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 200);

    // Genuine open -> recorded with is_privacy_proxy = false.
    let (code, _, _) = http_req(
        addr,
        &format!("GET /o/{tok_main}.gif HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: Thunderbird/128.0\r\nX-Forwarded-For: 8.8.8.8\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 200);

    // Valid signed click -> 302 redirect.
    let click_tok = signer
        .sign_click_token("trk-main", "https://example.com/catalog?ref=1")
        .unwrap();
    let (code, head, _) = http_req(
        addr,
        &format!("GET /c/{click_tok} HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: Thunderbird/128.0\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 302);
    assert!(head.contains("https://example.com/catalog?ref=1"));

    // Tampered token -> 400.
    let (code, _, _) = http_req(
        addr,
        &format!("GET /c/{click_tok}x HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 400);

    // Pull events with cursor pagination.
    let (code, _, body) = http_req(
        addr,
        &format!("GET /api/v1/events?since=0&limit=10 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(code, 200);
    let page1: PullEventsResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(page1.events.len(), 3);
    assert!(page1.events[0].kind == TrackEventKind::Opened && page1.events[0].is_privacy_proxy);
    assert!(page1.events[1].kind == TrackEventKind::Opened && !page1.events[1].is_privacy_proxy);
    assert_eq!(page1.events[1].ip.as_deref(), Some("8.8.8.8"));
    assert_eq!(page1.events[2].kind, TrackEventKind::Clicked);

    let (code, _, body2) = http_req(
        addr,
        &format!("GET /api/v1/events?since={}&limit=10 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n", page1.next_cursor),
    )
    .await;
    assert_eq!(code, 200);
    let page2: PullEventsResponse = serde_json::from_slice(&body2).unwrap();
    assert!(page2.events.is_empty());

    // Oversized JSON body is rejected with 413 Payload Too Large.
    let big_pad = "x".repeat(70 * 1024);
    let big_body = format!(r#"{{"track_id":"{big_pad}","sent_at":{now}}}"#);
    let (code, _, _) = http_req(
        addr,
        &format!(
            "POST /api/v1/tracks HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{big_body}",
            big_body.len()
        ),
    )
    .await;
    assert_eq!(code, 413);
}

#[test]
fn tracker_store_caps_events_per_track_and_truncates_fields() {
    let store = TrackerStore::open_in_memory().unwrap();
    let long_ua = "U".repeat(1000);
    let mut inserted = 0usize;
    for i in 0..1010 {
        let ok = store
            .record_event(&rustmail_tracking::TrackEvent {
                id: format!("ev-cap-{i}"),
                track_id: "trk-cap".into(),
                kind: TrackEventKind::Opened,
                occurred_at: 100 + i as i64,
                ip: Some("1.2.3.4".into()),
                location: None,
                user_agent: Some(long_ua.clone()),
                detail: None,
                is_privacy_proxy: false,
            })
            .unwrap();
        if ok {
            inserted += 1;
        }
    }
    assert_eq!(inserted, 1000);
    let pulled = store.pull_events(0, 10).unwrap();
    assert_eq!(pulled.events[0].user_agent.as_deref().unwrap().len(), 512);
}
