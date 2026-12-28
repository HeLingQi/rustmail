use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustmail_core::campaign::{
    Campaign, CampaignConfig, CampaignMode, CampaignStats, CampaignStatus, NewCampaignRecipient,
    RateLimitConfig, RecipientStatus,
};
use rustmail_core::db::MailDb;
use rustmail_core::model::{
    AccountAuthMode, AccountConfig, AccountProtocol, AccountSecret, ComposeDraft, FolderRole,
    TlsSecurity,
};
use rustmail_core::storage::AppPaths;
use rustmail_core::vault::MasterKey;
use rustmail_proto::ProtoError;
use rustmail_proto::campaign::{CampaignSender, ClockMode, SmtpCampaignSender, run_campaign};
use rustmail_proto::service::encrypt_account_secret;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

struct MockCampaignSender {
    delivered: Mutex<Vec<(String, ComposeDraft)>>,
    fail_550: HashSet<String>,
    remaining_421_on_acc_a: AtomicUsize,
    crash_after_sent: Option<usize>,
    cancel: Arc<AtomicBool>,
    sent_count: AtomicUsize,
}

impl CampaignSender for MockCampaignSender {
    async fn send_one(
        &self,
        account_id: &str,
        draft: &ComposeDraft,
        _enable_tracking: bool,
    ) -> Result<String, ProtoError> {
        // Every outbound message in Individual/PrecisionDispatch must be single-recipient.
        assert_eq!(draft.to_addrs.len(), 1);
        let rcpt = &draft.to_addrs[0].1;

        if self.fail_550.contains(rcpt) {
            return Err(ProtoError::SmtpReply {
                code: 550,
                message: "user unknown".into(),
            });
        }
        if account_id == "acc-a" {
            let left = self.remaining_421_on_acc_a.load(Ordering::SeqCst);
            if left > 0 {
                self.remaining_421_on_acc_a.fetch_sub(1, Ordering::SeqCst);
                return Err(ProtoError::SmtpReply {
                    code: 421,
                    message: "too many requests".into(),
                });
            }
        }

        self.delivered
            .lock()
            .unwrap()
            .push((account_id.to_owned(), draft.clone()));
        let n = self.sent_count.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(limit) = self.crash_after_sent
            && n >= limit
        {
            self.cancel.store(true, Ordering::SeqCst);
        }
        Ok(format!("mock-{n}"))
    }
}

#[tokio::test]
async fn stress_1000_recipients_rate_limit_round_robin_backoff_circuit_breaker_and_crash_resume() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    let dir = std::env::temp_dir().join(format!("rustmail-camp-stress-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("mail.db");
    let mut db = MailDb::open(&db_path).unwrap();
    db.upsert_account("acc-a", "A号", "a@example.com", "imap", true, 1)
        .unwrap();
    db.upsert_account("acc-b", "B号", "b@example.com", "imap", true, 1)
        .unwrap();

    let camp_id = "camp-stress-1000";
    let cfg = CampaignConfig {
        subject_template: "{报价|方案} - {{公司}}".into(),
        html_template: "<p>{您好|你好} {{姓名}}</p>".into(),
        text_template: "{您好|你好} {{姓名}} / {{公司}}".into(),
        sender_account_ids: vec!["acc-a".into(), "acc-b".into()],
        rate_limit: RateLimitConfig {
            per_minute_per_account: 60,
            hourly_quota_per_account: 600,
            daily_quota_per_account: 1200,
            jitter_ms_min: 10,
            jitter_ms_max: 25,
            max_retries: 3,
            base_backoff_secs: 5,
            circuit_breaker_threshold: 3,
            circuit_cooldown_secs: 120,
        },
        ..CampaignConfig::default()
    };

    let mut recipients = Vec::with_capacity(1000);
    for i in 0..1000 {
        recipients.push(NewCampaignRecipient {
            id: format!("{camp_id}-r-{i}"),
            campaign_id: camp_id.into(),
            email: format!("client-{i}@example.com"),
            vars: BTreeMap::from([
                ("姓名".into(), format!("客户{i}")),
                ("公司".into(), format!("企业{i}")),
            ]),
            status: RecipientStatus::Pending,
        });
    }
    db.create_campaign(
        &Campaign {
            id: camp_id.into(),
            account_id: "acc-a".into(),
            name: "1000封压测".into(),
            mode: CampaignMode::PrecisionDispatch,
            status: CampaignStatus::Queued,
            config: cfg,
            created_at: 1_700_000_000,
            stats: CampaignStats::default(),
        },
        &recipients,
    )
    .unwrap();

    let fail_550: HashSet<String> = (10..15)
        .map(|i| format!("client-{i}@example.com"))
        .collect();

    // Run 1: inject 4x 421 on acc-a (tripping circuit at 3) and simulate crash after 400 sent.
    let cancel_1 = Arc::new(AtomicBool::new(false));
    let sender_1 = MockCampaignSender {
        delivered: Mutex::new(Vec::new()),
        fail_550: fail_550.clone(),
        remaining_421_on_acc_a: AtomicUsize::new(4),
        crash_after_sent: Some(400),
        cancel: cancel_1.clone(),
        sent_count: AtomicUsize::new(0),
    };
    let s1 = run_campaign(
        &mut db,
        camp_id,
        &sender_1,
        cancel_1,
        ClockMode::SimulatedInstant {
            start_ms: 1_700_000_000_000,
        },
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(s1.final_status, CampaignStatus::Paused);
    assert_eq!(s1.stats.sent, 400);
    assert!(s1.circuit_breaks >= 1);

    // Force 2 un-sent rows into 'sending' to verify crash recovery on resume.
    db.claim_next_due_recipient(camp_id, 1_700_000_000).unwrap();
    db.claim_next_due_recipient(camp_id, 1_700_000_000).unwrap();

    // Run 2: reopen SQLite from disk and resume to completion.
    let mut db2 = MailDb::open(&db_path).unwrap();
    let cancel_2 = Arc::new(AtomicBool::new(false));
    let sender_2 = MockCampaignSender {
        delivered: Mutex::new(Vec::new()),
        fail_550: HashSet::new(), // Will inspect first completion with 5 permanent failures below.
        remaining_421_on_acc_a: AtomicUsize::new(0),
        crash_after_sent: None,
        cancel: cancel_2.clone(),
        sent_count: AtomicUsize::new(0),
    };
    // Keep same 5 permanent failures during run 2.
    let sender_2_with_550 = MockCampaignSender {
        delivered: Mutex::new(Vec::new()),
        fail_550,
        remaining_421_on_acc_a: AtomicUsize::new(0),
        crash_after_sent: None,
        cancel: cancel_2.clone(),
        sent_count: AtomicUsize::new(0),
    };
    drop(sender_2);

    let s2 = run_campaign(
        &mut db2,
        camp_id,
        &sender_2_with_550,
        cancel_2,
        ClockMode::SimulatedInstant {
            start_ms: 1_700_000_100_000,
        },
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(s2.final_status, CampaignStatus::Completed);
    assert_eq!(s2.stats.sent, 995);
    assert_eq!(s2.stats.failed, 5);
    assert_eq!(s2.stats.pending, 0);
    assert_eq!(s2.stats.sending, 0);

    // Ensure zero duplicate deliveries and both accounts participated.
    let mut seen_emails = HashSet::new();
    let mut by_acc: HashMap<String, usize> = HashMap::new();
    for (acc, draft) in sender_1
        .delivered
        .lock()
        .unwrap()
        .iter()
        .chain(sender_2_with_550.delivered.lock().unwrap().iter())
    {
        assert!(seen_emails.insert(draft.to_addrs[0].1.clone()));
        *by_acc.entry(acc.clone()).or_default() += 1;
    }
    assert_eq!(seen_emails.len(), 995);
    assert!(by_acc.get("acc-a").copied().unwrap_or(0) > 100);
    assert!(by_acc.get("acc-b").copied().unwrap_or(0) > 100);

    // Retry failed 5 with healthy sender -> reaches 1000/1000 Completed.
    assert_eq!(db2.retry_failed_recipients(camp_id).unwrap(), 5);
    let cancel_3 = Arc::new(AtomicBool::new(false));
    let sender_3 = MockCampaignSender {
        delivered: Mutex::new(Vec::new()),
        fail_550: HashSet::new(),
        remaining_421_on_acc_a: AtomicUsize::new(0),
        crash_after_sent: None,
        cancel: cancel_3.clone(),
        sent_count: AtomicUsize::new(0),
    };
    let s3 = run_campaign(
        &mut db2,
        camp_id,
        &sender_3,
        cancel_3,
        ClockMode::SimulatedInstant {
            start_ms: 1_700_000_200_000,
        },
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(s3.final_status, CampaignStatus::Completed);
    assert_eq!(s3.stats.sent, 1000);
    assert_eq!(s3.stats.failed, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

type RecordedEnvelopes = Arc<Mutex<Vec<(String, Vec<String>)>>>;

#[tokio::test]
async fn real_tcp_mock_smtp_campaign_delivery() {
    rustmail_proto::tls::set_allow_private_hosts(true);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let envelopes: RecordedEnvelopes = Arc::new(Mutex::new(Vec::new()));
    let envelopes_srv = envelopes.clone();

    let server = tokio::spawn(async move {
        for _ in 0..5 {
            let (sock, _) = listener.accept().await.unwrap();
            let env_ref = envelopes_srv.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(sock);
                reader
                    .get_mut()
                    .write_all(b"220 mock-smtp ready\r\n")
                    .await
                    .unwrap();
                let mut mail_from = String::new();
                let mut rcpts = Vec::new();
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed.starts_with("EHLO") {
                        reader
                            .get_mut()
                            .write_all(b"250-mock\r\n250 AUTH PLAIN\r\n")
                            .await
                            .unwrap();
                    } else if trimmed.starts_with("AUTH PLAIN") {
                        reader
                            .get_mut()
                            .write_all(b"235 auth ok\r\n")
                            .await
                            .unwrap();
                    } else if let Some(rest) = trimmed.strip_prefix("MAIL FROM:") {
                        mail_from = rest.trim().to_owned();
                        reader.get_mut().write_all(b"250 ok\r\n").await.unwrap();
                    } else if let Some(rest) = trimmed.strip_prefix("RCPT TO:") {
                        rcpts.push(rest.trim().to_owned());
                        reader.get_mut().write_all(b"250 ok\r\n").await.unwrap();
                    } else if trimmed == "DATA" {
                        reader
                            .get_mut()
                            .write_all(b"354 end with dot\r\n")
                            .await
                            .unwrap();
                        loop {
                            line.clear();
                            reader.read_line(&mut line).await.unwrap();
                            if line == ".\r\n" {
                                break;
                            }
                        }
                        env_ref
                            .lock()
                            .unwrap()
                            .push((mail_from.clone(), rcpts.clone()));
                        reader.get_mut().write_all(b"250 queued\r\n").await.unwrap();
                    } else if trimmed == "QUIT" {
                        reader.get_mut().write_all(b"221 bye\r\n").await.unwrap();
                        break;
                    }
                }
            });
        }
    });

    let dir = std::env::temp_dir().join(format!("rustmail-camp-smtp-{}", uuid::Uuid::new_v4()));
    let paths = AppPaths {
        data_dir: dir.clone(),
        db_path: dir.join("mail.db"),
        blobs_dir: dir.join("blobs"),
        key_path: dir.join("master.key"),
        enc_key_path: dir.join("master.key.enc"),
    };
    std::fs::create_dir_all(&paths.blobs_dir).unwrap();
    let key = MasterKey::from_bytes([7u8; 32]);
    let mut db = MailDb::open(&paths.db_path).unwrap();
    let cfg = AccountConfig {
        protocol: AccountProtocol::Pop3,
        imap_host: String::new(),
        imap_port: 993,
        imap_tls: TlsSecurity::Plain,
        pop3_host: "127.0.0.1".into(),
        pop3_port: 110,
        pop3_tls: TlsSecurity::Plain,
        smtp_host: "127.0.0.1".into(),
        smtp_port: addr.port(),
        smtp_tls: TlsSecurity::Plain,
        username: "sender@example.com".into(),
        auth_mode: AccountAuthMode::Password,
        keep_on_server: true,
        oauth_provider: None,
        oauth_client_id: None,
    };
    let cred = encrypt_account_secret(&key, &{
        let mut __sec = AccountSecret::default();
        __sec.password = Some("secret".into());
        __sec
    })
    .unwrap();
    db.save_account_full(
        "acc-smtp",
        "发信箱",
        "sender@example.com",
        &cfg,
        Some(&cred),
        true,
        10,
    )
    .unwrap();
    db.ensure_default_folders("acc-smtp").unwrap();

    let camp_id = "camp-smtp-5";
    let recipients: Vec<NewCampaignRecipient> = (0..5)
        .map(|i| NewCampaignRecipient {
            id: format!("{camp_id}-r-{i}"),
            campaign_id: camp_id.into(),
            email: format!("u{i}@example.com"),
            vars: BTreeMap::from([("姓名".into(), format!("用户{i}"))]),
            status: RecipientStatus::Pending,
        })
        .collect();
    db.create_campaign(
        &Campaign {
            id: camp_id.into(),
            account_id: "acc-smtp".into(),
            name: "SMTP实测".into(),
            mode: CampaignMode::Individual,
            status: CampaignStatus::Queued,
            config: CampaignConfig {
                subject_template: "你好 {{姓名}}".into(),
                html_template: "<p>单显测试</p>".into(),
                text_template: "单显测试".into(),
                sender_account_ids: vec!["acc-smtp".into()],
                rate_limit: RateLimitConfig {
                    per_minute_per_account: 600,
                    jitter_ms_min: 0,
                    jitter_ms_max: 0,
                    ..RateLimitConfig::default()
                },
                ..CampaignConfig::default()
            },
            created_at: 20,
            stats: CampaignStats::default(),
        },
        &recipients,
    )
    .unwrap();

    let sender = SmtpCampaignSender::new(paths.clone(), key);
    let summary = run_campaign(
        &mut db,
        camp_id,
        &sender,
        Arc::new(AtomicBool::new(false)),
        ClockMode::SimulatedInstant { start_ms: 20_000 },
        |_, _| {},
    )
    .await
    .unwrap();
    server.await.unwrap();

    assert_eq!(summary.final_status, CampaignStatus::Completed);
    assert_eq!(summary.stats.sent, 5);
    let recorded = envelopes.lock().unwrap();
    assert_eq!(recorded.len(), 5);
    for (_, rcpts) in recorded.iter() {
        assert_eq!(rcpts.len(), 1);
    }
    let sent_fid = db
        .find_folder_by_role("acc-smtp", FolderRole::Sent)
        .unwrap()
        .unwrap();
    let sent_msgs = db
        .list_messages_in_folder(
            &sent_fid,
            rustmail_core::ipc::MessageFilter::All,
            rustmail_core::ipc::MessageSort::DateDesc,
        )
        .unwrap();
    assert_eq!(sent_msgs.len(), 5);

    let _ = std::fs::remove_dir_all(&dir);
}
