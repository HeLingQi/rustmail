use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rustmail_core::blob::BlobStore;
use rustmail_core::db::MailDb;
use rustmail_core::mime::build_raw_email;
use rustmail_core::model::{
    AccountAuthMode, AccountConfig, AccountProtocol, AccountSecret, ComposeDraft, DraftAttachment,
    FolderRole, TlsSecurity,
};
use rustmail_core::vault::MasterKey;
use rustmail_proto::ProtoError;
use rustmail_proto::oauth::{
    GMAIL_OAUTH, await_loopback_callback, build_authorize_url, exchange_code, generate_pkce_pair,
    refresh_access_token,
};
use rustmail_proto::service::{
    encrypt_account_secret, send_draft_for_account, sync_account_to_db, sync_flag_to_remote,
};
use rustmail_proto::smtp::{SmtpAuth, SmtpClient};
use rustmail_proto::utf7::encode_mutf7;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::Duration;

#[derive(Default)]
struct ImapState {
    id_seen: bool,
    appended: Vec<(String, Vec<u8>)>,
    stored_flags: Vec<(u32, String)>,
}

#[derive(Default)]
struct Pop3State {
    deleted: Vec<u32>,
}

#[derive(Default)]
struct SmtpState {
    received_raw: Vec<Vec<u8>>,
    saw_xoauth2: bool,
}

fn temp_blob_dir(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("rustmail-e2e-{label}-{}", uuid::Uuid::new_v4()))
}

fn gbk_sample_raw() -> Vec<u8> {
    let gbk_subject: &[u8] = &[0xB4, 0xBA, 0xBC, 0xBE, 0xB1, 0xA8, 0xBC, 0xDB, 0xB5, 0xA5]; // 春季报价单
    let gbk_body: &[u8] = &[0xD6, 0xDC, 0xC3, 0xF7, 0xC4, 0xFA, 0xBA, 0xC3]; // 周明您好
    let mut raw = Vec::new();
    raw.extend_from_slice(b"Message-ID: <gbk-1@mock.local>\r\n");
    raw.extend_from_slice(b"From: sales@mock.local\r\n");
    raw.extend_from_slice(b"To: me@mock.local\r\n");
    raw.extend_from_slice(
        format!("Subject: =?GB18030?B?{}?=\r\n", BASE64.encode(gbk_subject)).as_bytes(),
    );
    raw.extend_from_slice(b"MIME-Version: 1.0\r\n");
    raw.extend_from_slice(b"Content-Type: text/plain; charset=\"gbk\"\r\n");
    raw.extend_from_slice(b"Content-Transfer-Encoding: base64\r\n\r\n");
    raw.extend_from_slice(BASE64.encode(gbk_body).as_bytes());
    raw.extend_from_slice(b"\r\n");
    raw
}

async fn spawn_mock_imap(msg1: Vec<u8>, msg2: Vec<u8>) -> (u16, Arc<Mutex<ImapState>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(ImapState::default()));
    let state_clone = state.clone();
    let sent_mutf7 = encode_mutf7("已发送");

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = state_clone.clone();
            let m1 = msg1.clone();
            let m2 = msg2.clone();
            let sent_name = sent_mutf7.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let _ = reader
                    .get_mut()
                    .write_all(b"* OK [CAPABILITY IMAP4rev1 ID UIDPLUS] Mock IMAP ready\r\n")
                    .await;
                let mut current_folder = String::new();
                loop {
                    let mut line = String::new();
                    let Ok(n) = reader.read_line(&mut line).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    let Some((tag, rest)) = trimmed.split_once(' ') else {
                        break;
                    };
                    let upper = rest.to_ascii_uppercase();
                    if upper == "CAPABILITY" {
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!("* CAPABILITY IMAP4rev1 ID UIDPLUS\r\n{tag} OK done\r\n")
                                    .as_bytes(),
                            )
                            .await;
                    } else if upper.starts_with("ID ") {
                        st.lock().unwrap().id_seen = true;
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!("* ID (\"name\" \"MockIMAP\")\r\n{tag} OK done\r\n")
                                    .as_bytes(),
                            )
                            .await;
                    } else if upper.starts_with("LOGIN ") {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                            .await;
                    } else if upper.starts_with("LIST ") {
                        let resp = format!(
                            "* LIST () \"/\" \"INBOX\"\r\n* LIST (\\Sent) \"/\" \"{sent_name}\"\r\n{tag} OK LIST done\r\n"
                        );
                        let _ = reader.get_mut().write_all(resp.as_bytes()).await;
                    } else if upper.starts_with("SELECT ") {
                        current_folder = rest["SELECT ".len()..].trim_matches('"').to_owned();
                        let resp = format!(
                            "* OK [UIDVALIDITY 777] ok\r\n* 2 EXISTS\r\n{tag} OK [READ-WRITE] SELECT done\r\n"
                        );
                        let _ = reader.get_mut().write_all(resp.as_bytes()).await;
                    } else if upper.starts_with("UID SEARCH ") {
                        if current_folder == "INBOX" {
                            if upper.contains("UID 3:") {
                                let _ = reader
                                    .get_mut()
                                    .write_all(format!("* SEARCH\r\n{tag} OK done\r\n").as_bytes())
                                    .await;
                            } else {
                                let _ = reader
                                    .get_mut()
                                    .write_all(
                                        format!("* SEARCH 1 2\r\n{tag} OK done\r\n").as_bytes(),
                                    )
                                    .await;
                            }
                        } else {
                            let _ = reader
                                .get_mut()
                                .write_all(format!("* SEARCH\r\n{tag} OK done\r\n").as_bytes())
                                .await;
                        }
                    } else if upper.starts_with("UID FETCH ") {
                        let w = reader.get_mut();
                        let _ = w
                            .write_all(
                                format!(
                                    "* 1 FETCH (UID 1 FLAGS () RFC822.SIZE {} BODY[] {{{}}}\r\n",
                                    m1.len(),
                                    m1.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                        let _ = w.write_all(&m1).await;
                        let _ = w.write_all(b")\r\n").await;
                        let _ = w
                            .write_all(
                                format!("* 2 FETCH (UID 2 FLAGS (\\Flagged) RFC822.SIZE {} BODY[] {{{}}}\r\n", m2.len(), m2.len())
                                    .as_bytes(),
                            )
                            .await;
                        let _ = w.write_all(&m2).await;
                        let _ = w.write_all(b")\r\n").await;
                        let _ = w
                            .write_all(format!("{tag} OK FETCH done\r\n").as_bytes())
                            .await;
                    } else if upper.starts_with("APPEND ") {
                        let open = rest.rfind('{').unwrap();
                        let close = rest.rfind('}').unwrap();
                        let lit_len: usize = rest[open + 1..close].parse().unwrap();
                        let folder = rest["APPEND ".len()..]
                            .split_once(' ')
                            .unwrap()
                            .0
                            .trim_matches('"')
                            .to_owned();
                        let _ = reader.get_mut().write_all(b"+ Ready\r\n").await;
                        let mut data = vec![0u8; lit_len];
                        let _ = reader.read_exact(&mut data).await;
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        st.lock().unwrap().appended.push((folder, data));
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK APPEND completed\r\n").as_bytes())
                            .await;
                    } else if upper.starts_with("UID STORE ") {
                        let parts: Vec<&str> = rest.split_whitespace().collect();
                        let uid: u32 = parts[2].parse().unwrap();
                        let flag = parts[4..].join(" ");
                        st.lock().unwrap().stored_flags.push((uid, flag));
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK STORE completed\r\n").as_bytes())
                            .await;
                    } else if upper == "LOGOUT" {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("* BYE\r\n{tag} OK LOGOUT\r\n").as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK noop\r\n").as_bytes())
                            .await;
                    }
                }
            });
        }
    });

    (port, state)
}

async fn spawn_mock_smtp(expected_pass: &'static str) -> (u16, Arc<Mutex<SmtpState>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(SmtpState::default()));
    let state_clone = state.clone();

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = state_clone.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let _ = reader.get_mut().write_all(b"220 mock.smtp ESMTP\r\n").await;
                let mut authed = false;
                loop {
                    let mut line = String::new();
                    let Ok(n) = reader.read_line(&mut line).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    let upper = trimmed.to_ascii_uppercase();
                    if upper.starts_with("EHLO ") {
                        let _ = reader
                            .get_mut()
                            .write_all(b"250-mock.smtp\r\n250 AUTH PLAIN XOAUTH2\r\n")
                            .await;
                    } else if upper.starts_with("AUTH PLAIN ") {
                        let b64 = &trimmed["AUTH PLAIN ".len()..];
                        let decoded = BASE64.decode(b64).unwrap_or_default();
                        let parts: Vec<&[u8]> = decoded.split(|b| *b == 0).collect();
                        if parts.len() >= 3 && parts[2] == expected_pass.as_bytes() {
                            authed = true;
                            let _ = reader
                                .get_mut()
                                .write_all(b"235 Authentication succeeded\r\n")
                                .await;
                        } else {
                            let _ = reader
                                .get_mut()
                                .write_all(b"535 Invalid credentials\r\n")
                                .await;
                        }
                    } else if upper.starts_with("AUTH XOAUTH2 ") {
                        authed = true;
                        st.lock().unwrap().saw_xoauth2 = true;
                        let _ = reader
                            .get_mut()
                            .write_all(b"235 XOAUTH2 succeeded\r\n")
                            .await;
                    } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                        let code = if authed {
                            "250 OK\r\n"
                        } else {
                            "530 Auth required\r\n"
                        };
                        let _ = reader.get_mut().write_all(code.as_bytes()).await;
                    } else if upper == "DATA" {
                        let _ = reader
                            .get_mut()
                            .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                            .await;
                        let mut data = Vec::new();
                        loop {
                            let mut buf = Vec::new();
                            let Ok(m) = reader.read_until(b'\n', &mut buf).await else {
                                break;
                            };
                            if m == 0 || buf == b".\r\n" {
                                break;
                            }
                            if buf.starts_with(b"..") {
                                data.extend_from_slice(&buf[1..]);
                            } else {
                                data.extend_from_slice(&buf);
                            }
                        }
                        st.lock().unwrap().received_raw.push(data);
                        let _ = reader.get_mut().write_all(b"250 Queued ok\r\n").await;
                    } else if upper == "QUIT" {
                        let _ = reader.get_mut().write_all(b"221 Bye\r\n").await;
                        break;
                    } else {
                        let _ = reader.get_mut().write_all(b"250 OK\r\n").await;
                    }
                }
            });
        }
    });

    (port, state)
}

async fn spawn_mock_pop3(msg1: Vec<u8>, msg2: Vec<u8>) -> (u16, Arc<Mutex<Pop3State>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(Pop3State::default()));
    let state_clone = state.clone();

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = state_clone.clone();
            let m1 = msg1.clone();
            let m2 = msg2.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let _ = reader.get_mut().write_all(b"+OK Mock POP3 ready\r\n").await;
                loop {
                    let mut line = String::new();
                    let Ok(n) = reader.read_line(&mut line).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    let upper = trimmed.to_ascii_uppercase();
                    if upper.starts_with("USER ") || upper.starts_with("PASS ") {
                        let _ = reader.get_mut().write_all(b"+OK\r\n").await;
                    } else if upper == "UIDL" {
                        let _ = reader
                            .get_mut()
                            .write_all(b"+OK\r\n1 uidl-alpha\r\n2 uidl-beta\r\n.\r\n")
                            .await;
                    } else if upper == "RETR 1" {
                        let w = reader.get_mut();
                        let _ = w.write_all(b"+OK\r\n").await;
                        let _ = w.write_all(&m1).await;
                        let _ = w.write_all(b"\r\n.\r\n").await;
                    } else if upper == "RETR 2" {
                        let w = reader.get_mut();
                        let _ = w.write_all(b"+OK\r\n").await;
                        let _ = w.write_all(&m2).await;
                        let _ = w.write_all(b"\r\n.\r\n").await;
                    } else if let Some(arg) = upper.strip_prefix("DELE ") {
                        let num: u32 = arg.trim().parse().unwrap();
                        st.lock().unwrap().deleted.push(num);
                        let _ = reader.get_mut().write_all(b"+OK deleted\r\n").await;
                    } else if upper == "QUIT" {
                        let _ = reader.get_mut().write_all(b"+OK bye\r\n").await;
                        break;
                    } else {
                        let _ = reader.get_mut().write_all(b"-ERR unknown\r\n").await;
                    }
                }
            });
        }
    });

    (port, state)
}

#[tokio::test]
async fn imap_sync_dedup_gb18030_send_append_and_flags() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    let utf8_msg = build_raw_email(&ComposeDraft {
        from_name: "沈禾".into(),
        from_addr: "sales@mock.local".into(),
        to_addrs: vec![("周明".into(), "me@mock.local".into())],
        subject: "春季选品会附件通知".into(),
        text_body: "请查收最新产品目录。".into(),
        attachments: vec![DraftAttachment {
            filename: "catalog.txt".into(),
            content_type: "text/plain".into(),
            data: b"pdf-like-bytes".to_vec(),
        }],
        ..ComposeDraft::default()
    })
    .unwrap();
    let gbk_msg = gbk_sample_raw();

    let (imap_port, imap_state) = spawn_mock_imap(utf8_msg, gbk_msg).await;
    let (smtp_port, smtp_state) = spawn_mock_smtp("secret-auth").await;

    let blob_dir = temp_blob_dir("imap");
    let blobs = BlobStore::new(&blob_dir).unwrap();
    let mut db = MailDb::open_in_memory().unwrap();
    let key = MasterKey::from_bytes([9u8; 32]);

    let cfg = AccountConfig {
        protocol: AccountProtocol::Imap,
        imap_host: "127.0.0.1".into(),
        imap_port,
        imap_tls: TlsSecurity::Plain,
        pop3_host: String::new(),
        pop3_port: 0,
        pop3_tls: TlsSecurity::Plain,
        smtp_host: "127.0.0.1".into(),
        smtp_port,
        smtp_tls: TlsSecurity::Plain,
        username: "me@mock.local".into(),
        auth_mode: AccountAuthMode::Password,
        keep_on_server: true,
        oauth_provider: None,
        oauth_client_id: None,
    };
    let secret = {
        let mut __sec = AccountSecret::default();
        __sec.password = Some("secret-auth".into());
        __sec
    };
    let cred = encrypt_account_secret(&key, &secret).unwrap();
    db.save_account_full(
        "acc-imap",
        "测试工作邮箱",
        "me@mock.local",
        &cfg,
        Some(&cred),
        true,
        100,
    )
    .unwrap();

    let first_new = sync_account_to_db(&mut db, &blobs, "acc-imap", &key, |_, _, _| {})
        .await
        .unwrap();
    assert_eq!(first_new, 2);
    assert!(imap_state.lock().unwrap().id_seen);

    // FTS5 Chinese 2-char queries find both UTF-8 and GB18030 messages.
    assert_eq!(db.search_messages("选品", None).unwrap().len(), 1);
    assert_eq!(db.search_messages("报价", None).unwrap().len(), 1);

    // Second sync must deduplicate cleanly.
    let second_new = sync_account_to_db(&mut db, &blobs, "acc-imap", &key, |_, _, _| {})
        .await
        .unwrap();
    assert_eq!(second_new, 0);

    // Mark first message \Seen back to remote IMAP.
    let first_msg = db.search_messages("选品", None).unwrap().remove(0);
    sync_flag_to_remote(&db, &key, &first_msg.id, Some(true), None, false)
        .await
        .unwrap();
    assert!(
        imap_state
            .lock()
            .unwrap()
            .stored_flags
            .iter()
            .any(|(uid, fl)| *uid == 1 && fl.contains("\\Seen"))
    );

    // Send email via SMTP and confirm APPEND to remote Modified UTF-7 Sent folder.
    let draft = ComposeDraft {
        from_name: "周明".into(),
        from_addr: "me@mock.local".into(),
        to_addrs: vec![("沈禾".into(), "sales@mock.local".into())],
        subject: "Re: 春季选品会".into(),
        text_body: "收到，周四见。".into(),
        ..ComposeDraft::default()
    };
    let saved_id = send_draft_for_account(&mut db, &blobs, "acc-imap", &key, &draft, true)
        .await
        .unwrap();
    assert!(db.get_message_detail(&saved_id).unwrap().is_some());
    assert_eq!(smtp_state.lock().unwrap().received_raw.len(), 1);
    let appended = imap_state.lock().unwrap().appended.clone();
    assert_eq!(appended.len(), 1);
    assert_eq!(appended[0].0, encode_mutf7("已发送"));

    let _ = std::fs::remove_dir_all(&blob_dir);
}

#[tokio::test]
async fn pop3_uidl_sync_dedup_and_dele_policy() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    let m1 =
        b"Message-ID: <p1@mock>\r\nFrom: a@mock\r\nSubject: First\r\n\r\nLine1\r\n..DotLine\r\n"
            .to_vec();
    let m2 = b"Message-ID: <p2@mock>\r\nFrom: b@mock\r\nSubject: Second\r\n\r\nHello\r\n".to_vec();
    let (pop_port, pop_state) = spawn_mock_pop3(m1, m2).await;

    let blob_dir = temp_blob_dir("pop3");
    let blobs = BlobStore::new(&blob_dir).unwrap();
    let mut db = MailDb::open_in_memory().unwrap();
    let key = MasterKey::from_bytes([11u8; 32]);
    let cfg = AccountConfig {
        protocol: AccountProtocol::Pop3,
        imap_host: String::new(),
        imap_port: 0,
        imap_tls: TlsSecurity::Plain,
        pop3_host: "127.0.0.1".into(),
        pop3_port: pop_port,
        pop3_tls: TlsSecurity::Plain,
        smtp_host: String::new(),
        smtp_port: 0,
        smtp_tls: TlsSecurity::Plain,
        username: "p@mock".into(),
        auth_mode: AccountAuthMode::Password,
        keep_on_server: false,
        oauth_provider: None,
        oauth_client_id: None,
    };
    let cred = encrypt_account_secret(&key, &{
        let mut __sec = AccountSecret::default();
        __sec.password = Some("pw".into());
        __sec
    })
    .unwrap();
    db.save_account_full("acc-pop", "POP邮箱", "p@mock", &cfg, Some(&cred), true, 100)
        .unwrap();

    let count1 = sync_account_to_db(&mut db, &blobs, "acc-pop", &key, |_, _, _| {})
        .await
        .unwrap();
    assert_eq!(count1, 2);
    assert_eq!(pop_state.lock().unwrap().deleted, vec![1, 2]);

    // Leading ".." line must be unstuffed to single ".".
    let inbox = db
        .find_folder_by_role("acc-pop", FolderRole::Inbox)
        .unwrap()
        .unwrap();
    let msgs = db
        .list_messages_in_folder(
            &inbox,
            rustmail_core::ipc::MessageFilter::All,
            rustmail_core::ipc::MessageSort::DateDesc,
        )
        .unwrap();
    let first = msgs.iter().find(|m| m.subject == "First").unwrap();
    let detail = db.get_message_detail(&first.id).unwrap().unwrap();
    assert!(detail.text_body.contains("\n.DotLine"));

    let count2 = sync_account_to_db(&mut db, &blobs, "acc-pop", &key, |_, _, _| {})
        .await
        .unwrap();
    assert_eq!(count2, 0);

    let _ = std::fs::remove_dir_all(&blob_dir);
}

#[tokio::test]
async fn smtp_auth_xoauth2_dot_stuffing_and_auth_error() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    let (smtp_port, smtp_state) = spawn_mock_smtp("good-pass").await;

    let bad = SmtpClient::test_connection(
        "127.0.0.1",
        smtp_port,
        TlsSecurity::Plain,
        &SmtpAuth::Password {
            username: "u@mock".into(),
            password: "wrong-pass".into(),
        },
    )
    .await;
    assert!(matches!(bad, Err(ProtoError::Auth(_))));

    let mut smtp = SmtpClient::connect(
        "127.0.0.1",
        smtp_port,
        TlsSecurity::Plain,
        &SmtpAuth::XOAuth2 {
            username: "u@mock".into(),
            access_token: "tok-xyz".into(),
        },
    )
    .await
    .unwrap();
    smtp.send_raw(
        "u@mock",
        &["to@mock".into()],
        b"Subject: Dot\r\n\r\n.leading dot line\r\nnormal line\r\n",
    )
    .await
    .unwrap();
    smtp.quit().await.unwrap();

    let st = smtp_state.lock().unwrap();
    assert!(st.saw_xoauth2);
    let received = String::from_utf8_lossy(&st.received_raw[0]);
    assert!(received.contains("\r\n.leading dot line\r\n"));
}

#[tokio::test]
async fn oauth2_pkce_loopback_csrf_and_token_exchange() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    let pkce = generate_pkce_pair();
    let url = build_authorize_url(&GMAIL_OAUTH, "cid-123", "http://127.0.0.1:9999/cb", &pkce);
    assert!(url.contains("code_challenge_method=S256"));
    assert!(url.contains(&format!("state={}", pkce.state)));

    // 1. CSRF mismatch must fail.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cb_port = listener.local_addr().unwrap().port();
    let wrong_state = pkce.state.clone();
    let client_task = tokio::spawn(async move {
        let client = reqwest::Client::new();
        let _ = client
            .get(format!(
                "http://127.0.0.1:{cb_port}/cb?code=abc&state=tampered"
            ))
            .send()
            .await;
    });
    let res = await_loopback_callback(&listener, &wrong_state, Duration::from_secs(5)).await;
    let _ = client_task.await;
    assert!(matches!(res, Err(ProtoError::Auth(_))));

    // 2. Valid state returns auth code.
    let expected = pkce.state.clone();
    let ok_client = tokio::spawn(async move {
        let client = reqwest::Client::new();
        let _ = client
            .get(format!(
                "http://127.0.0.1:{cb_port}/cb?code=auth-code-9&state={expected}"
            ))
            .send()
            .await;
    });
    let code = await_loopback_callback(&listener, &pkce.state, Duration::from_secs(5))
        .await
        .unwrap();
    let _ = ok_client.await;
    assert_eq!(code, "auth-code-9");

    // 3. Mock token endpoint for exchange & refresh.
    let token_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_port = token_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = token_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let body = r#"{"access_token":"acc-1","refresh_token":"ref-1","expires_in":3600,"token_type":"Bearer"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        }
    });

    let token_url = format!("http://127.0.0.1:{token_port}/token");
    let tok = exchange_code(
        &token_url,
        "cid-123",
        Some("sec-1"),
        &code,
        "http://127.0.0.1/cb",
        &pkce.verifier,
    )
    .await
    .unwrap();
    assert_eq!(tok.access_token, "acc-1");
    assert_eq!(tok.refresh_token.as_deref(), Some("ref-1"));

    let refreshed = refresh_access_token(&token_url, "cid-123", Some("sec-1"), "ref-1")
        .await
        .unwrap();
    assert_eq!(refreshed.access_token, "acc-1");
}

#[tokio::test]
async fn imap_idle_push_and_reconnect_retry_without_duplicates() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    use rustmail_proto::imap::{IdleEvent, ImapAuth, ImapClient};
    use rustmail_proto::service::sync_account_to_db_with_retry;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    // 1. Mock IMAP supporting IDLE push (* 3 EXISTS) and DONE exit.
    let idle_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let idle_port = idle_listener.local_addr().unwrap().port();
    let done_seen = Arc::new(AtomicBool::new(false));
    let done_seen_srv = done_seen.clone();
    tokio::spawn(async move {
        let (stream, _) = idle_listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let _ = reader
            .get_mut()
            .write_all(b"* OK [CAPABILITY IMAP4rev1 IDLE] Mock IDLE\r\n")
            .await;
        loop {
            let mut line = String::new();
            let Ok(n) = reader.read_line(&mut line).await else {
                break;
            };
            if n == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let Some((tag, rest)) = trimmed.split_once(' ') else {
                break;
            };
            let upper = rest.to_ascii_uppercase();
            if upper == "CAPABILITY" {
                let _ = reader
                    .get_mut()
                    .write_all(
                        format!("* CAPABILITY IMAP4rev1 IDLE\r\n{tag} OK done\r\n").as_bytes(),
                    )
                    .await;
            } else if upper == "IDLE" {
                let _ = reader
                    .get_mut()
                    .write_all(b"+ idling\r\n* 3 EXISTS\r\n")
                    .await;
                let mut done_line = String::new();
                if reader.read_line(&mut done_line).await.is_ok()
                    && done_line.trim().eq_ignore_ascii_case("DONE")
                {
                    done_seen_srv.store(true, Ordering::Relaxed);
                }
                let _ = reader
                    .get_mut()
                    .write_all(format!("{tag} OK IDLE terminated\r\n").as_bytes())
                    .await;
            } else if upper == "LOGOUT" {
                let _ = reader
                    .get_mut()
                    .write_all(format!("* BYE\r\n{tag} OK LOGOUT\r\n").as_bytes())
                    .await;
                break;
            } else {
                let _ = reader
                    .get_mut()
                    .write_all(format!("{tag} OK ok\r\n").as_bytes())
                    .await;
            }
        }
    });

    let mut client = ImapClient::connect(
        "127.0.0.1",
        idle_port,
        TlsSecurity::Plain,
        "u@mock",
        ImapAuth::Password("pw".into()),
    )
    .await
    .unwrap();
    assert!(client.has_cap("IDLE"));
    let stop = AtomicBool::new(false);
    let ev = client
        .idle_wait("INBOX", Duration::from_secs(5), &stop)
        .await
        .unwrap();
    assert_eq!(ev, IdleEvent::MailboxChanged);
    assert!(done_seen.load(Ordering::Relaxed));
    let _ = client.logout().await;

    // 2. Drop first sync connection mid-way; retry must recover with zero duplicates.
    let drop_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let drop_port = drop_listener.local_addr().unwrap().port();
    let conn_count = Arc::new(AtomicUsize::new(0));
    let conn_count_srv = conn_count.clone();
    let sample_raw = b"Message-ID: <retry-1@mock>\r\nFrom: a@mock\r\nTo: u@mock\r\nSubject: RetryOK\r\n\r\nHello\r\n".to_vec();
    tokio::spawn(async move {
        while let Ok((stream, _)) = drop_listener.accept().await {
            let attempt = conn_count_srv.fetch_add(1, Ordering::SeqCst);
            let msg = sample_raw.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let _ = reader
                    .get_mut()
                    .write_all(b"* OK [CAPABILITY IMAP4rev1] Mock\r\n")
                    .await;
                let mut current_folder = String::new();
                loop {
                    let mut line = String::new();
                    let Ok(n) = reader.read_line(&mut line).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    let Some((tag, rest)) = trimmed.split_once(' ') else {
                        break;
                    };
                    let upper = rest.to_ascii_uppercase();
                    if upper == "CAPABILITY" {
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n").as_bytes(),
                            )
                            .await;
                    } else if upper.starts_with("LIST ") {
                        if attempt == 0 {
                            // Drop connection abruptly during first sync attempt.
                            break;
                        }
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!("* LIST () \"/\" \"INBOX\"\r\n{tag} OK LIST done\r\n")
                                    .as_bytes(),
                            )
                            .await;
                    } else if upper.starts_with("SELECT ") {
                        current_folder = rest["SELECT ".len()..].trim_matches('"').to_owned();
                        let _ = reader
                            .get_mut()
                            .write_all(
                                format!("* OK [UIDVALIDITY 1] ok\r\n* 1 EXISTS\r\n{tag} OK ok\r\n")
                                    .as_bytes(),
                            )
                            .await;
                    } else if upper.starts_with("UID SEARCH ") {
                        let hits = if current_folder == "INBOX" && !upper.contains("UID 2:") {
                            " 1"
                        } else {
                            ""
                        };
                        let _ = reader
                            .get_mut()
                            .write_all(format!("* SEARCH{hits}\r\n{tag} OK ok\r\n").as_bytes())
                            .await;
                    } else if upper.starts_with("UID FETCH ") {
                        let w = reader.get_mut();
                        let _ = w
                            .write_all(
                                format!(
                                    "* 1 FETCH (UID 1 FLAGS () RFC822.SIZE {} BODY[] {{{}}}\r\n",
                                    msg.len(),
                                    msg.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                        let _ = w.write_all(&msg).await;
                        let _ = w
                            .write_all(format!(")\r\n{tag} OK ok\r\n").as_bytes())
                            .await;
                    } else if upper == "LOGOUT" {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK bye\r\n").as_bytes())
                            .await;
                        break;
                    } else {
                        let _ = reader
                            .get_mut()
                            .write_all(format!("{tag} OK ok\r\n").as_bytes())
                            .await;
                    }
                }
            });
        }
    });

    let blob_dir = temp_blob_dir("retry");
    let blobs = BlobStore::new(&blob_dir).unwrap();
    let mut db = MailDb::open_in_memory().unwrap();
    let key = MasterKey::from_bytes([13u8; 32]);
    let cfg = AccountConfig {
        protocol: AccountProtocol::Imap,
        imap_host: "127.0.0.1".into(),
        imap_port: drop_port,
        imap_tls: TlsSecurity::Plain,
        pop3_host: String::new(),
        pop3_port: 0,
        pop3_tls: TlsSecurity::Plain,
        smtp_host: String::new(),
        smtp_port: 0,
        smtp_tls: TlsSecurity::Plain,
        username: "u@mock".into(),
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
        "acc-retry",
        "重试邮箱",
        "u@mock",
        &cfg,
        Some(&cred),
        true,
        100,
    )
    .unwrap();

    let first_new = sync_account_to_db_with_retry(
        &mut db,
        &blobs,
        "acc-retry",
        &key,
        2,
        Duration::from_millis(20),
        |_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(first_new, 1);
    assert!(conn_count.load(Ordering::SeqCst) >= 2);

    let second_new = sync_account_to_db_with_retry(
        &mut db,
        &blobs,
        "acc-retry",
        &key,
        2,
        Duration::from_millis(20),
        |_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(second_new, 0);
    let _ = std::fs::remove_dir_all(&blob_dir);
}

#[tokio::test]
async fn oauth2_expired_token_auto_refreshes_and_persists_to_vault() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    use rustmail_proto::service::{decrypt_account_secret_for, ensure_valid_account_secret};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"access_token":"fresh-acc-99","refresh_token":"fresh-ref-99","expires_in":3600,"token_type":"Bearer"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let db = MailDb::open_in_memory().unwrap();
    let key = MasterKey::from_bytes([17u8; 32]);
    let cfg = AccountConfig {
        protocol: AccountProtocol::Imap,
        imap_host: "imap.gmail.com".into(),
        imap_port: 993,
        imap_tls: TlsSecurity::ImplicitTls,
        pop3_host: String::new(),
        pop3_port: 995,
        pop3_tls: TlsSecurity::ImplicitTls,
        smtp_host: "smtp.gmail.com".into(),
        smtp_port: 465,
        smtp_tls: TlsSecurity::ImplicitTls,
        username: "alex@gmail.com".into(),
        auth_mode: AccountAuthMode::OAuth2,
        keep_on_server: true,
        oauth_provider: Some("gmail".into()),
        oauth_client_id: Some("cid-oauth-1".into()),
    };
    let expired = AccountSecret {
        password: None,
        oauth_access_token: Some("expired-tok".into()),
        oauth_refresh_token: Some("old-ref".into()),
        oauth_expires_at: Some(chrono::Utc::now().timestamp() - 10),
        oauth_client_secret: None,
    };
    let cred = encrypt_account_secret(&key, &expired).unwrap();
    db.save_account_full(
        "acc-oauth",
        "Gmail",
        "alex@gmail.com",
        &cfg,
        Some(&cred),
        true,
        100,
    )
    .unwrap();

    let token_url = format!("http://127.0.0.1:{port}/token");
    let updated =
        ensure_valid_account_secret(&db, "acc-oauth", &cfg, &key, expired, Some(&token_url))
            .await
            .unwrap();
    assert_eq!(updated.oauth_access_token.as_deref(), Some("fresh-acc-99"));
    assert_eq!(updated.oauth_refresh_token.as_deref(), Some("fresh-ref-99"));

    let (_, _, stored_cred) = db.get_account_full("acc-oauth").unwrap().unwrap();
    let decrypted =
        decrypt_account_secret_for(&key, stored_cred.as_deref().unwrap(), "acc-oauth", "").unwrap();
    assert_eq!(
        decrypted.oauth_access_token.as_deref(),
        Some("fresh-acc-99")
    );
    assert_eq!(
        decrypted.oauth_refresh_token.as_deref(),
        Some("fresh-ref-99")
    );
}

#[tokio::test]
async fn shared_oauth_client_refreshes_and_rotates_secret_dynamically() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    use rustmail_core::model::MailboxOAuthSettings;
    use rustmail_proto::service::{decrypt_account_secret_for, ensure_valid_account_secret};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_srv = captured.clone();
    tokio::spawn(async move {
        for idx in 1..=3 {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                captured_srv
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let body = format!(
                    r#"{{"access_token":"SHARED_ACC_{idx}","refresh_token":"SHARED_REF_{idx}","expires_in":3600,"token_type":"Bearer"}}"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        }
    });

    let db = MailDb::open_in_memory().unwrap();
    let key = MasterKey::from_bytes([23u8; 32]);
    let mut shared = MailboxOAuthSettings::default();
    shared.outlook.client_id = "shared-ms-cid".into();
    shared.outlook.client_secret = "secret-v1".into();
    db.save_mailbox_oauth_settings_secure(&shared, Some(&key))
        .unwrap();

    let cfg = AccountConfig {
        protocol: AccountProtocol::Imap,
        imap_host: "outlook.office365.com".into(),
        imap_port: 993,
        imap_tls: TlsSecurity::ImplicitTls,
        pop3_host: String::new(),
        pop3_port: 995,
        pop3_tls: TlsSecurity::ImplicitTls,
        smtp_host: "smtp.office365.com".into(),
        smtp_port: 587,
        smtp_tls: TlsSecurity::StartTls,
        username: "user@live.com".into(),
        auth_mode: AccountAuthMode::OAuth2,
        keep_on_server: true,
        oauth_provider: Some("outlook".into()),
        oauth_client_id: None,
    };
    let expired = AccountSecret {
        password: None,
        oauth_access_token: Some("expired-tok".into()),
        oauth_refresh_token: Some("old-ref".into()),
        oauth_expires_at: Some(chrono::Utc::now().timestamp() - 10),
        oauth_client_secret: None,
    };
    let cred = encrypt_account_secret(&key, &expired).unwrap();
    db.save_account_full(
        "acc-shared-oauth",
        "Live",
        "user@live.com",
        &cfg,
        Some(&cred),
        true,
        100,
    )
    .unwrap();

    let token_url = format!("http://127.0.0.1:{port}/token");
    let first = ensure_valid_account_secret(
        &db,
        "acc-shared-oauth",
        &cfg,
        &key,
        expired,
        Some(&token_url),
    )
    .await
    .unwrap();
    assert_eq!(first.oauth_access_token.as_deref(), Some("SHARED_ACC_1"));
    assert_eq!(first.oauth_client_secret, None);

    // Rotate platform secret and expire the account token again.
    shared.outlook.client_secret = "secret-v2".into();
    db.save_mailbox_oauth_settings_secure(&shared, Some(&key))
        .unwrap();
    let mut expired_again = first;
    expired_again.oauth_expires_at = Some(chrono::Utc::now().timestamp() - 10);
    let second = ensure_valid_account_secret(
        &db,
        "acc-shared-oauth",
        &cfg,
        &key,
        expired_again,
        Some(&token_url),
    )
    .await
    .unwrap();
    assert_eq!(second.oauth_access_token.as_deref(), Some("SHARED_ACC_2"));

    let (_, _, stored_cred) = db.get_account_full("acc-shared-oauth").unwrap().unwrap();
    let decrypted = decrypt_account_secret_for(
        &key,
        stored_cred.as_deref().unwrap(),
        "acc-shared-oauth",
        "",
    )
    .unwrap();
    assert_eq!(decrypted.oauth_client_secret, None);
    {
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0].contains("client_id=shared-ms-cid"));
        assert!(reqs[0].contains("client_secret=secret-v1"));
        assert!(reqs[1].contains("client_id=shared-ms-cid"));
        assert!(reqs[1].contains("client_secret=secret-v2"));
    }

    // Legacy account storing the same client_id and a stale client_secret must prefer the rotated platform secret.
    let mut legacy_cfg = cfg;
    legacy_cfg.oauth_client_id = Some("shared-ms-cid".into());
    let legacy_expired = AccountSecret {
        password: None,
        oauth_access_token: Some("expired-legacy".into()),
        oauth_refresh_token: Some("legacy-ref".into()),
        oauth_expires_at: Some(chrono::Utc::now().timestamp() - 10),
        oauth_client_secret: Some("stale-old-secret".into()),
    };
    let legacy_cred = encrypt_account_secret(&key, &legacy_expired).unwrap();
    db.save_account_full(
        "acc-legacy-same-cid",
        "Legacy Live",
        "legacy@live.com",
        &legacy_cfg,
        Some(&legacy_cred),
        true,
        101,
    )
    .unwrap();
    let third = ensure_valid_account_secret(
        &db,
        "acc-legacy-same-cid",
        &legacy_cfg,
        &key,
        legacy_expired,
        Some(&token_url),
    )
    .await
    .unwrap();
    assert_eq!(third.oauth_access_token.as_deref(), Some("SHARED_ACC_3"));
    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs[2].contains("client_id=shared-ms-cid"));
    assert!(reqs[2].contains("client_secret=secret-v2"));
    assert!(!reqs[2].contains("stale-old-secret"));
}

#[tokio::test]
async fn imap_move_create_mailbox_expunge_and_bcc_envelope() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    use rustmail_proto::imap::{ImapAuth, ImapClient};

    async fn spawn_cmd_mock(caps: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let cmds = Arc::new(Mutex::new(Vec::new()));
        let cmds_srv = cmds.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let _ = reader
                .get_mut()
                .write_all(format!("* OK [CAPABILITY {caps}] Mock\r\n").as_bytes())
                .await;
            loop {
                let mut line = String::new();
                let Ok(n) = reader.read_line(&mut line).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                let Some((tag, rest)) = trimmed.split_once(' ') else {
                    break;
                };
                cmds_srv.lock().unwrap().push(rest.to_owned());
                let upper = rest.to_ascii_uppercase();
                if upper == "CAPABILITY" {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("* CAPABILITY {caps}\r\n{tag} OK done\r\n").as_bytes())
                        .await;
                } else if upper == "LOGOUT" {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("* BYE\r\n{tag} OK bye\r\n").as_bytes())
                        .await;
                    break;
                } else {
                    let _ = reader
                        .get_mut()
                        .write_all(format!("{tag} OK done\r\n").as_bytes())
                        .await;
                }
            }
        });
        (port, cmds)
    }

    // 1. Server with RFC 6851 MOVE capability uses UID MOVE directly.
    let (p1, cmds1) = spawn_cmd_mock("IMAP4rev1 MOVE").await;
    let mut c1 = ImapClient::connect(
        "127.0.0.1",
        p1,
        TlsSecurity::Plain,
        "u@mock",
        ImapAuth::Password("pw".into()),
    )
    .await
    .unwrap();
    let remote = c1.create_mailbox("重要合同").await.unwrap();
    assert_eq!(remote, encode_mutf7("重要合同"));
    c1.move_message("INBOX", 42, &remote).await.unwrap();
    c1.empty_mailbox("Trash").await.unwrap();
    let _ = c1.logout().await;
    let log1 = cmds1.lock().unwrap().clone();
    assert!(
        log1.iter()
            .any(|c| c.starts_with(&format!("CREATE \"{remote}\"")))
    );
    assert!(
        log1.iter()
            .any(|c| c == &format!("UID MOVE 42 \"{remote}\""))
    );
    assert!(
        log1.iter()
            .any(|c| c == "STORE 1:* +FLAGS.SILENT (\\Deleted)")
    );
    assert!(log1.iter().any(|c| c == "EXPUNGE"));

    // 2. Server without MOVE falls back to UID COPY + UID STORE \Deleted + EXPUNGE.
    let (p2, cmds2) = spawn_cmd_mock("IMAP4rev1").await;
    let mut c2 = ImapClient::connect(
        "127.0.0.1",
        p2,
        TlsSecurity::Plain,
        "u@mock",
        ImapAuth::Password("pw".into()),
    )
    .await
    .unwrap();
    c2.move_message("INBOX", 7, "Archive").await.unwrap();
    let _ = c2.logout().await;
    let log2 = cmds2.lock().unwrap().clone();
    assert!(log2.iter().any(|c| c == "UID COPY 7 \"Archive\""));
    assert!(
        log2.iter()
            .any(|c| c == "UID STORE 7 +FLAGS.SILENT (\\Deleted)")
    );
    assert!(log2.iter().any(|c| c == "EXPUNGE"));

    // 3. BCC reaches SMTP RCPT TO envelope but never leaks into MIME headers.
    let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_port = smtp_listener.local_addr().unwrap().port();
    let rcpts = Arc::new(Mutex::new(Vec::<String>::new()));
    let raw_seen = Arc::new(Mutex::new(String::new()));
    let rcpts_srv = rcpts.clone();
    let raw_srv = raw_seen.clone();
    tokio::spawn(async move {
        if let Ok((stream, _)) = smtp_listener.accept().await {
            let mut reader = BufReader::new(stream);
            let _ = reader.get_mut().write_all(b"220 mock ESMTP\r\n").await;
            loop {
                let mut line = String::new();
                let Ok(n) = reader.read_line(&mut line).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                let upper = trimmed.to_ascii_uppercase();
                if upper.starts_with("EHLO ") {
                    let _ = reader
                        .get_mut()
                        .write_all(b"250-mock\r\n250 AUTH PLAIN\r\n")
                        .await;
                } else if upper.starts_with("AUTH PLAIN ") {
                    let _ = reader.get_mut().write_all(b"235 OK\r\n").await;
                } else if upper.starts_with("RCPT TO:") {
                    rcpts_srv.lock().unwrap().push(trimmed.to_owned());
                    let _ = reader.get_mut().write_all(b"250 OK\r\n").await;
                } else if upper == "DATA" {
                    let _ = reader.get_mut().write_all(b"354 go\r\n").await;
                    let mut buf = String::new();
                    loop {
                        let mut l = String::new();
                        let Ok(m) = reader.read_line(&mut l).await else {
                            break;
                        };
                        if m == 0 || l == ".\r\n" {
                            break;
                        }
                        buf.push_str(&l);
                    }
                    *raw_srv.lock().unwrap() = buf;
                    let _ = reader.get_mut().write_all(b"250 queued\r\n").await;
                } else if upper == "QUIT" {
                    let _ = reader.get_mut().write_all(b"221 bye\r\n").await;
                    break;
                } else {
                    let _ = reader.get_mut().write_all(b"250 OK\r\n").await;
                }
            }
        }
    });

    let blob_dir = temp_blob_dir("bcc");
    let blobs = BlobStore::new(&blob_dir).unwrap();
    let mut db = MailDb::open_in_memory().unwrap();
    let key = MasterKey::from_bytes([21u8; 32]);
    let cfg = AccountConfig {
        protocol: AccountProtocol::Pop3,
        imap_host: String::new(),
        imap_port: 0,
        imap_tls: TlsSecurity::Plain,
        pop3_host: String::new(),
        pop3_port: 0,
        pop3_tls: TlsSecurity::Plain,
        smtp_host: "127.0.0.1".into(),
        smtp_port,
        smtp_tls: TlsSecurity::Plain,
        username: "me@mock".into(),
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
    db.save_account_full("acc-bcc", "BCC", "me@mock", &cfg, Some(&cred), true, 100)
        .unwrap();
    let draft = ComposeDraft {
        from_name: "Me".into(),
        from_addr: "me@mock".into(),
        to_addrs: vec![("To".into(), "to@mock".into())],
        cc_addrs: vec![("Cc".into(), "cc@mock".into())],
        bcc_addrs: vec![("Hidden".into(), "secret-bcc@mock".into())],
        subject: "BCC Check".into(),
        text_body: "Confidential".into(),
        html_body: None,
        in_reply_to: None,
        attachments: Vec::new(),
    };
    send_draft_for_account(&mut db, &blobs, "acc-bcc", &key, &draft, false)
        .await
        .unwrap();
    let seen_rcpts = rcpts.lock().unwrap().join(" ");
    assert!(seen_rcpts.contains("to@mock"));
    assert!(seen_rcpts.contains("cc@mock"));
    assert!(seen_rcpts.contains("secret-bcc@mock"));
    assert!(
        !raw_seen
            .lock()
            .unwrap()
            .to_ascii_lowercase()
            .contains("\nbcc:")
    );
    assert!(!raw_seen.lock().unwrap().contains("secret-bcc@mock"));
    let _ = std::fs::remove_dir_all(&blob_dir);
}
