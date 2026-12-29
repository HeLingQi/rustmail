use rustmail_core::blob::BlobStore;
use rustmail_core::db::MailDb;
use rustmail_core::error::CoreError;
use rustmail_core::html::sanitize_email_html;
use rustmail_core::model::{AiApprovalStatus, AiSettings, ComposeDraft, PendingAiApproval};
use rustmail_core::tokenizer::build_fts_query;
use rustmail_core::vault::MasterKey;
use rustmail_tracking::TrackerConfig;

#[test]
fn encrypted_settings_hide_secrets_at_rest_and_reject_wrong_key() {
    let dir = std::env::temp_dir().join(format!("rustmail-sec-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("sec.db");
    let db = MailDb::open(&db_path).unwrap();
    let key = MasterKey::from_bytes([0x5Au8; 32]);
    let wrong_key = MasterKey::from_bytes([0xA5u8; 32]);

    let tcfg = TrackerConfig {
        enabled: true,
        base_url: "https://track.example.com".into(),
        api_token: "TOP_SECRET_TRACKER_TOKEN".into(),
        signing_secret: "TOP_SECRET_HMAC_KEY".into(),
        self_open_grace_secs: 12,
    };
    db.save_tracker_config_secure(&tcfg, Some(&key)).unwrap();

    let acfg = AiSettings {
        mcp_http_enabled: true,
        mcp_bind_addr: "127.0.0.1:8787".into(),
        mcp_bearer_token: "TOP_SECRET_MCP_TOKEN".into(),
        llm_base_url: "https://llm.example/v1".into(),
        llm_model: "gpt-4o-mini".into(),
        llm_api_key: "sk-TOP_SECRET_LLM_KEY".into(),
    };
    db.save_ai_settings_secure(&acfg, Some(&key)).unwrap();

    // Verify raw SQLite rows contain encrypted envelopes and zero plaintext secrets.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    for (setting_key, forbidden) in [
        ("tracker_config", "TOP_SECRET_TRACKER_TOKEN"),
        ("tracker_config", "TOP_SECRET_HMAC_KEY"),
        ("ai_settings", "TOP_SECRET_MCP_TOKEN"),
        ("ai_settings", "sk-TOP_SECRET_LLM_KEY"),
    ] {
        let raw: String = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [setting_key],
                |r| r.get(0),
            )
            .unwrap();
        assert!(raw.starts_with("vault:v1:"));
        assert!(!raw.contains(forbidden));
    }

    assert_eq!(db.load_tracker_config_secure(Some(&key)).unwrap(), tcfg);
    assert_eq!(db.load_ai_settings_secure(Some(&key)).unwrap(), acfg);
    assert!(db.load_tracker_config_secure(Some(&wrong_key)).is_err());
    assert!(db.load_ai_settings_secure(Some(&wrong_key)).is_err());

    let mut oauth_cfg = rustmail_core::model::MailboxOAuthSettings::default();
    oauth_cfg.outlook.client_id = "ms-client-id-1".into();
    oauth_cfg.outlook.client_secret = "TOP_SECRET_MS_OAUTH_SECRET".into();
    oauth_cfg.gmail.client_id = "google-client-id-1".into();
    oauth_cfg.gmail.client_secret = "TOP_SECRET_GOOGLE_OAUTH_SECRET".into();
    db.save_mailbox_oauth_settings_secure(&oauth_cfg, Some(&key))
        .unwrap();

    let oauth_raw: String = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'mailbox_oauth_settings'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(oauth_raw.starts_with("vault:v1:"));
    assert!(!oauth_raw.contains("TOP_SECRET_MS_OAUTH_SECRET"));
    assert!(!oauth_raw.contains("TOP_SECRET_GOOGLE_OAUTH_SECRET"));
    assert_eq!(
        db.load_mailbox_oauth_settings_secure(Some(&key)).unwrap(),
        oauth_cfg
    );
    assert!(
        db.load_mailbox_oauth_settings_secure(Some(&wrong_key))
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oauth2_auth_mode_serde_uses_oauth2_and_accepts_legacy_alias() {
    use rustmail_core::model::AccountAuthMode;
    assert_eq!(
        serde_json::to_string(&AccountAuthMode::OAuth2).unwrap(),
        "\"oauth2\""
    );
    assert_eq!(
        serde_json::from_str::<AccountAuthMode>("\"oauth2\"").unwrap(),
        AccountAuthMode::OAuth2
    );
    assert_eq!(
        serde_json::from_str::<AccountAuthMode>("\"o_auth2\"").unwrap(),
        AccountAuthMode::OAuth2
    );
}

#[test]
fn blob_store_blocks_traversal_and_bitflip_tampering() {
    let dir = std::env::temp_dir().join(format!("rustmail-blob-sec-{}", uuid::Uuid::new_v4()));
    let store = BlobStore::new(&dir).unwrap();
    let hash = store.put(b"sensitive attachment bytes").unwrap();

    for bad in [
        "../etc/passwd",
        "../../master.key",
        "abc\0def",
        "0000",
        "ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ",
    ] {
        assert!(matches!(store.get(bad), Err(CoreError::InvalidInput(_))));
    }

    let blob_path = dir.join(&hash[..2]).join(format!("{hash}.zst"));
    let mut bytes = std::fs::read(&blob_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&blob_path, bytes).unwrap();
    assert!(store.get(&hash).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn html_sanitizer_blocks_xss_and_emits_strict_csp() {
    let hostile = r#"<html><body>
<script>alert('xss')</script>
<iframe src="javascript:alert(1)"></iframe>
<form action="https://evil.example/steal"><input name="pw"/></form>
<img src="https://tracker.evil/pixel.gif" onerror="alert(2)" alt="pic"/>
<a href="javascript:alert(3)" onclick="alert(4)">Click</a>
<p>Safe text</p>
</body></html>"#;
    let sanitized = sanitize_email_html(hostile, false);
    assert_eq!(sanitized.blocked_remote_images, 1);
    assert!(sanitized.sandbox_document.contains("script-src 'none'"));
    assert!(!sanitized.sandbox_document.contains("<script"));
    assert!(!sanitized.sandbox_document.contains("<iframe"));
    assert!(!sanitized.sandbox_document.contains("<form"));
    assert!(!sanitized.sandbox_document.contains("onerror="));
    assert!(!sanitized.sandbox_document.contains("onclick="));
    assert!(!sanitized.sandbox_document.contains("javascript:"));
    assert!(sanitized.sandbox_document.contains("Safe text"));
}

#[test]
fn fts_query_builder_neutralizes_injection_syntax() {
    let mut db = MailDb::open_in_memory().unwrap();
    db.seed_demo_data().unwrap();
    for hostile in [
        r#"" OR 1=1 --"#,
        "NEAR/3 *",
        "\"unbalanced",
        "^prefix* -exclude",
        "报价：（测试）【*】\"\"",
    ] {
        let _q = build_fts_query(hostile);
        assert!(db.search_messages(hostile, None).is_ok());
    }
}

#[test]
fn ai_approval_state_machine_prevents_replay_and_skip() {
    let db = MailDb::open_in_memory().unwrap();
    db.create_ai_approval(&PendingAiApproval {
        id: "sec-appr-1".into(),
        client_name: "UntrustedAgent".into(),
        account_id: Some("acc-1".into()),
        draft: ComposeDraft::default(),
        reason: None,
        status: AiApprovalStatus::Pending,
        created_at: 1,
        resolved_at: None,
    })
    .unwrap();
    assert!(
        !db.resolve_ai_approval("sec-appr-1", AiApprovalStatus::Sent, 2)
            .unwrap()
    );
    assert!(
        db.resolve_ai_approval("sec-appr-1", AiApprovalStatus::Rejected, 3)
            .unwrap()
    );
    assert!(
        !db.resolve_ai_approval("sec-appr-1", AiApprovalStatus::Approved, 4)
            .unwrap()
    );
}

#[test]
fn vault_v2_aad_blocks_cross_context_swap_and_migrates_v1() {
    use rustmail_core::vault::{decrypt_secret_with_aad, encrypt_secret, encrypt_secret_with_aad};

    let key = MasterKey::from_bytes([0x11u8; 32]);
    let env_v2 = encrypt_secret_with_aad(&key, b"super-secret", b"account:a1:u1").unwrap();
    assert_eq!(env_v2.version, 2);
    assert_eq!(
        decrypt_secret_with_aad(&key, &env_v2, b"account:a1:u1")
            .unwrap()
            .as_slice(),
        b"super-secret"
    );
    assert!(decrypt_secret_with_aad(&key, &env_v2, b"account:a2:u2").is_err());

    // Legacy v1 row migrates to v2 AAD-bound envelope cleanly.
    let dir = std::env::temp_dir().join(format!("rustmail-mig-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("mig.db");
    let mut db = MailDb::open(&db_path).unwrap();
    let v1_env = encrypt_secret(&key, br#"{"enabled":false,"base_url":"","api_token":"old","signing_secret":"sec","self_open_grace_secs":10}"#).unwrap();
    let v1_raw = format!("vault:v1:{}", serde_json::to_string(&v1_env).unwrap());
    db.set_setting("tracker_config", &v1_raw).unwrap();
    assert_eq!(db.migrate_vault_v1_to_v2(&key).unwrap(), 1);
    let upgraded_raw = db.get_setting("tracker_config").unwrap().unwrap();
    let upgraded_env: rustmail_core::vault::VaultEnvelope =
        serde_json::from_str(upgraded_raw.strip_prefix("vault:v1:").unwrap()).unwrap();
    assert_eq!(upgraded_env.version, 2);
    assert_eq!(
        db.load_tracker_config_secure(Some(&key)).unwrap().api_token,
        "old"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mime_builder_rejects_header_crlf_and_invalid_content_type() {
    use rustmail_core::mime::build_raw_email;
    use rustmail_core::model::DraftAttachment;

    let bad_reply = ComposeDraft {
        from_addr: "a@example.com".into(),
        to_addrs: vec![("".into(), "b@example.com".into())],
        in_reply_to: Some("<orig@example.com>\r\nBcc: evil@attacker.com".into()),
        ..ComposeDraft::default()
    };
    assert!(build_raw_email(&bad_reply).is_err());

    let bad_ct = ComposeDraft {
        from_addr: "a@example.com".into(),
        to_addrs: vec![("".into(), "b@example.com".into())],
        attachments: vec![DraftAttachment {
            filename: "a.txt".into(),
            content_type: "text/plain\r\nX-Evil: 1".into(),
            data: b"hi".to_vec(),
        }],
        ..ComposeDraft::default()
    };
    assert!(build_raw_email(&bad_ct).is_err());
}

#[test]
fn html_sanitizer_blocks_image_set_unicode_href_and_counts_table_images() {
    let html = r#"
      <table><tr><td><a href="https://example.com"><img src="https://track.evil/1.gif" alt="px"></a></td></tr></table>
      <p style="background-image:image-set('https://track.evil/bg.png' 1x);position:fixed;inset:0">styled</p>
      <a href="ht&#x00a0;tps://example.com">weird</a>
    "#;
    let res = sanitize_email_html(html, false);
    assert_eq!(res.blocked_remote_images, 1);
    assert!(!res.sandbox_document.contains("image-set("));
    assert!(!res.sandbox_document.contains("position:fixed"));
    assert!(!res.sandbox_document.contains("ht\u{00a0}tps://"));
}

#[test]
fn tracking_rejects_empty_secret_and_unsafe_base_url() {
    use rustmail_tracking::TokenSigner;
    use rustmail_tracking::rewrite::{is_safe_tracking_base_url, rewrite_html_for_tracking};

    let empty = TokenSigner::new(Vec::<u8>::new());
    assert!(
        empty
            .sign_click_token("tid", "https://example.com")
            .is_err()
    );
    assert!(empty.verify_open_token("dGlk.AAAA").is_err());

    assert!(!is_safe_tracking_base_url(
        "https://t.example\" onclick=\"alert(1)"
    ));
    let signer = TokenSigner::new(b"secret".to_vec());
    let out = rewrite_html_for_tracking(
        r#"<a href="https://example.com">link</a>"#,
        "https://t.example\" onclick=\"alert(1)",
        "tid",
        &signer,
    );
    assert!(!out.pixel_injected);
    assert_eq!(out.rewritten_links, 0);
}

#[test]
fn blob_store_caps_decompression_and_spreadsheet_preflight_blocks_bomb() {
    use std::io::Write;

    let dir = std::env::temp_dir().join(format!("rustmail-bomb-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    // Create a >64 MiB zero-filled zstd blob (compresses to a few KB).
    let store = BlobStore::new(dir.join("blobs")).unwrap();
    let fake_hash = "0".repeat(64);
    let shard = dir.join("blobs").join("00");
    std::fs::create_dir_all(&shard).unwrap();
    let zst_path = shard.join(format!("{fake_hash}.zst"));
    {
        let mut enc =
            zstd::stream::write::Encoder::new(std::fs::File::create(&zst_path).unwrap(), 1)
                .unwrap();
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..66 {
            enc.write_all(&zeros).unwrap();
        }
        enc.finish().unwrap();
    }
    let err = store.get(&fake_hash).unwrap_err();
    assert!(matches!(err, CoreError::InvalidInput(_)));

    // Create an .xlsx zip whose uncompressed entry exceeds 64 MiB.
    let xlsx_path = dir.join("bomb.xlsx");
    {
        let file = std::fs::File::create(&xlsx_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        let zeros = vec![b' '; 1024 * 1024];
        for _ in 0..66 {
            zip.write_all(&zeros).unwrap();
        }
        zip.finish().unwrap();
    }
    assert!(rustmail_core::campaign::load_tabular_file(&xlsx_path).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backup_restore_rejects_encrypted_key_on_server_and_csv_escapes_newline_pipe() {
    use rustmail_core::backup::{create_portable_bundle_zip, restore_backup_zip_with_options};
    use rustmail_core::io_port::{export_contacts_csv_for_user, import_contacts_csv_for_user};
    use rustmail_core::model::Contact;
    use rustmail_core::storage::{AppPaths, enable_master_password};

    let dir = std::env::temp_dir().join(format!("rustmail-bk-srv-{}", uuid::Uuid::new_v4()));
    let src_paths = AppPaths::from_data_dir(dir.join("src")).unwrap();
    let dst_paths = AppPaths::from_data_dir(dir.join("dst")).unwrap();
    let key = MasterKey::from_bytes([0x22u8; 32]);
    let db = MailDb::open(&src_paths.db_path).unwrap();
    enable_master_password(&src_paths, &key, "strong-pass-123").unwrap();
    let dummy_exe = dir.join("rustmail.bin");
    std::fs::write(&dummy_exe, b"bin").unwrap();
    let bundle = dir.join("bundle.zip");
    create_portable_bundle_zip(
        &db,
        &src_paths.blobs_dir,
        &dummy_exe,
        Some(&src_paths.enc_key_path),
        None,
        &bundle,
        1,
    )
    .unwrap();
    assert!(restore_backup_zip_with_options(&bundle, &dst_paths, false).is_err());

    // CSV formula injection with leading newline or pipe.
    db.upsert_contact_for_user(
        "u1",
        &Contact {
            id: "c1".into(),
            name: "\n=CMD()".into(),
            email: "x@example.com".into(),
            company: Some("|calc".into()),
            group_id: None,
        },
    )
    .unwrap();
    let out_csv = dir.join("out.csv");
    export_contacts_csv_for_user(&db, "u1", &out_csv).unwrap();
    let text = std::fs::read_to_string(&out_csv).unwrap();
    assert!(text.contains("'\n=CMD()") || text.contains("'\""));
    assert!(text.contains("'|calc"));
    let _ = import_contacts_csv_for_user(&db, "u2", &out_csv).unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rules_and_move_reject_cross_account_and_cross_tenant() {
    use rustmail_core::model::FolderRole;
    use rustmail_core::rules::{
        MailRule, MatchMode, RuleAction, RuleCondition, RuleField, RuleOp, apply_rules_to_message,
        save_rule_for_user,
    };

    let mut db = MailDb::open_in_memory().unwrap();
    db.seed_demo_data().unwrap();
    db.set_account_owner("acc-work", "owner-a").unwrap();
    db.upsert_account("acc-b", "B", "b@example.com", "imap", true, 10)
        .unwrap();
    db.set_account_owner("acc-b", "owner-b").unwrap();
    db.ensure_default_folders("acc-b").unwrap();
    let b_inbox = db
        .find_folder_by_role("acc-b", FolderRole::Inbox)
        .unwrap()
        .unwrap();

    // Direct cross-account move is rejected.
    assert!(db.move_message_to_folder("msg-1", &b_inbox).is_err());

    // Owner B's catch-all rule must not hijack Owner A's messages.
    save_rule_for_user(
        &db,
        "owner-b",
        &MailRule {
            id: "r-evil".into(),
            name: "hijack".into(),
            account_id: None,
            mode: MatchMode::Any,
            conditions: vec![RuleCondition {
                field: RuleField::Subject,
                op: RuleOp::NotContains,
                value: "zzzzzz".into(),
            }],
            actions: vec![RuleAction::MoveToFolder(b_inbox.clone())],
            enabled: true,
            priority: 999,
        },
    )
    .unwrap();
    apply_rules_to_message(&db, "msg-1").unwrap();
    assert_eq!(
        db.get_message_detail("msg-1")
            .unwrap()
            .unwrap()
            .summary
            .folder_id,
        "fld-inbox"
    );
}
