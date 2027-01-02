use std::sync::atomic::AtomicBool;
use std::time::Duration;

use chrono::Utc;
use rustmail_core::blob::BlobStore;
use rustmail_core::db::{MailDb, NewMessage};
use rustmail_core::mime::{build_raw_email_with_message_id, parse_raw_email};
use rustmail_core::model::{
    AccountAuthMode, AccountConfig, AccountProtocol, AccountSecret, AttachmentMeta, ComposeDraft,
    FolderRole,
};
use rustmail_core::vault::{
    MasterKey, VaultEnvelope, decrypt_secret, decrypt_secret_with_aad, encrypt_secret,
    encrypt_secret_with_aad,
};
use uuid::Uuid;

use crate::ProtoError;
use crate::imap::{IdleEvent, ImapAuth, ImapClient};
use crate::pop3::{Pop3Auth, Pop3Client};
use crate::smtp::{SmtpAuth, SmtpClient};

pub fn encrypt_account_secret(
    key: &MasterKey,
    secret: &AccountSecret,
) -> Result<String, ProtoError> {
    let json = serde_json::to_vec(secret)
        .map_err(|e| ProtoError::Protocol(format!("serialize secret: {e}")))?;
    let env = encrypt_secret(key, &json).map_err(|e| ProtoError::Auth(e.to_string()))?;
    serde_json::to_string(&env)
        .map_err(|e| ProtoError::Protocol(format!("serialize vault envelope: {e}")))
}

pub fn decrypt_account_secret(
    key: &MasterKey,
    cred_ref: &str,
) -> Result<AccountSecret, ProtoError> {
    let env: VaultEnvelope = serde_json::from_str(cred_ref)
        .map_err(|e| ProtoError::Auth(format!("invalid vault envelope: {e}")))?;
    let plain = decrypt_secret(key, &env).map_err(|e| ProtoError::Auth(e.to_string()))?;
    serde_json::from_slice(&plain)
        .map_err(|e| ProtoError::Auth(format!("invalid secret json: {e}")))
}

pub fn encrypt_account_secret_for(
    key: &MasterKey,
    secret: &AccountSecret,
    account_id: &str,
    owner_user_id: &str,
) -> Result<String, ProtoError> {
    let json = zeroize::Zeroizing::new(
        serde_json::to_vec(secret)
            .map_err(|e| ProtoError::Protocol(format!("serialize secret: {e}")))?,
    );
    let aad = format!("account:{account_id}:{owner_user_id}");
    let env = encrypt_secret_with_aad(key, &json, aad.as_bytes())
        .map_err(|e| ProtoError::Auth(e.to_string()))?;
    serde_json::to_string(&env)
        .map_err(|e| ProtoError::Protocol(format!("serialize vault envelope: {e}")))
}

pub fn decrypt_account_secret_for(
    key: &MasterKey,
    cred_ref: &str,
    account_id: &str,
    owner_user_id: &str,
) -> Result<AccountSecret, ProtoError> {
    let env: VaultEnvelope = serde_json::from_str(cred_ref)
        .map_err(|e| ProtoError::Auth(format!("invalid vault envelope: {e}")))?;
    let aad = format!("account:{account_id}:{owner_user_id}");
    let plain = decrypt_secret_with_aad(key, &env, aad.as_bytes())
        .map_err(|e| ProtoError::Auth(e.to_string()))?;
    serde_json::from_slice(&plain)
        .map_err(|e| ProtoError::Auth(format!("invalid secret json: {e}")))
}

pub async fn test_account_connection(
    config: &AccountConfig,
    secret: &AccountSecret,
) -> Result<String, ProtoError> {
    match config.protocol {
        AccountProtocol::Imap => {
            let auth = imap_auth(config, secret)?;
            let mut imap = match ImapClient::connect(
                &config.imap_host,
                config.imap_port,
                config.imap_tls,
                &config.username,
                auth,
            )
            .await
            {
                Ok(client) => client,
                Err(err) => {
                    if err
                        .to_string()
                        .to_ascii_lowercase()
                        .contains("authenticated but not connected")
                        && let Ok(s_auth) = smtp_auth(config, secret)
                    {
                        let smtp_note = match SmtpClient::test_connection(
                            &config.smtp_host,
                            config.smtp_port,
                            config.smtp_tls,
                            &s_auth,
                        )
                        .await
                        {
                            Ok(()) => "（诊断：SMTP 同令牌验证成功）".to_owned(),
                            Err(se) => format!("（诊断：SMTP 同样失败：{se}）"),
                        };
                        let base_msg = match err {
                            ProtoError::Auth(m) => m,
                            other => other.to_string(),
                        };
                        tracing::warn!(
                            imap_host = %config.imap_host,
                            smtp_host = %config.smtp_host,
                            username = %config.username,
                            imap_err = %base_msg,
                            smtp_note = %smtp_note,
                            "IMAP XOAUTH2 rejected while probing SMTP"
                        );
                        return Err(ProtoError::Auth(format!("{base_msg} {smtp_note}")));
                    }
                    return Err(err);
                }
            };
            let folders = imap.list_folders().await.unwrap_or_default();
            let _ = imap.logout().await;
            let smtp_auth = smtp_auth(config, secret)?;
            SmtpClient::test_connection(
                &config.smtp_host,
                config.smtp_port,
                config.smtp_tls,
                &smtp_auth,
            )
            .await?;
            Ok(format!(
                "连接成功：IMAP（{} 个文件夹）与 SMTP 均已验证通过",
                folders.len()
            ))
        }
        AccountProtocol::Pop3 => {
            let auth = pop3_auth(config, secret)?;
            let mut pop3 = Pop3Client::connect(
                &config.pop3_host,
                config.pop3_port,
                config.pop3_tls,
                &config.username,
                auth,
            )
            .await?;
            let list = pop3.uidl().await.unwrap_or_default();
            let _ = pop3.quit().await;
            let smtp_auth = smtp_auth(config, secret)?;
            SmtpClient::test_connection(
                &config.smtp_host,
                config.smtp_port,
                config.smtp_tls,
                &smtp_auth,
            )
            .await?;
            Ok(format!(
                "连接成功：POP3（{} 封邮件）与 SMTP 均已验证通过",
                list.len()
            ))
        }
    }
}

fn load_shared_oauth_client(
    db: &MailDb,
    key: &MasterKey,
    config: &AccountConfig,
) -> Option<rustmail_core::model::SharedOAuthClient> {
    let provider = config.oauth_provider.as_deref()?;
    let settings = db
        .load_mailbox_oauth_settings_secure(Some(key))
        .unwrap_or_default()
        .with_env_fallback();
    settings.configured_for(provider).cloned()
}

/// Refreshes an expired OAuth2 access token if needed and returns `(secret, Option<new_encrypted_cred>)`
/// so callers never hold `&MailDb` (which is `!Sync`) across an `.await` point.
pub async fn refresh_oauth_secret_if_needed(
    config: &AccountConfig,
    key: &MasterKey,
    account_id: &str,
    owner_user_id: &str,
    mut secret: AccountSecret,
    shared_client: Option<&rustmail_core::model::SharedOAuthClient>,
    token_url_override: Option<&str>,
) -> Result<(AccountSecret, Option<String>), ProtoError> {
    if config.auth_mode != AccountAuthMode::OAuth2 {
        return Ok((secret, None));
    }
    let now = Utc::now().timestamp();
    let needs_refresh = secret
        .oauth_access_token
        .as_deref()
        .is_none_or(str::is_empty)
        || secret.oauth_expires_at.is_some_and(|exp| exp <= now + 120);
    if !needs_refresh {
        return Ok((secret, None));
    }
    let refresh_token = secret
        .oauth_refresh_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ProtoError::Auth("OAuth2 access token expired and no refresh token".into())
        })?;
    let custom_client_id = config
        .oauth_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (client_id, client_secret) = match custom_client_id {
        Some(cid) => {
            let sec = shared_client
                .filter(|sc| sc.client_id.trim() == cid && !sc.client_secret.is_empty())
                .map(|sc| sc.client_secret.as_str())
                .or_else(|| {
                    secret
                        .oauth_client_secret
                        .as_deref()
                        .filter(|s| !s.is_empty())
                });
            (cid, sec)
        }
        None => {
            let sc = shared_client.ok_or_else(|| {
                ProtoError::Auth("OAuth2 missing client_id for token refresh".into())
            })?;
            let cid = sc.client_id.trim();
            if cid.is_empty() {
                return Err(ProtoError::Auth(
                    "OAuth2 missing client_id for token refresh".into(),
                ));
            }
            let sec = (!sc.client_secret.is_empty()).then_some(sc.client_secret.as_str());
            (cid, sec)
        }
    };
    let token_url = token_url_override
        .or_else(|| {
            config
                .oauth_provider
                .as_deref()
                .and_then(crate::oauth::endpoint_for_provider)
                .map(|ep| ep.token_url)
        })
        .ok_or_else(|| ProtoError::Auth("OAuth2 unsupported provider for token refresh".into()))?;

    let tok =
        crate::oauth::refresh_access_token(token_url, client_id, client_secret, refresh_token)
            .await?;
    secret.oauth_access_token = Some(tok.access_token);
    if let Some(new_ref) = tok.refresh_token.filter(|s| !s.is_empty()) {
        secret.oauth_refresh_token = Some(new_ref);
    }
    secret.oauth_expires_at = Some(Utc::now().timestamp() + tok.expires_in.unwrap_or(3600));
    let encrypted = encrypt_account_secret_for(key, &secret, account_id, owner_user_id)?;
    Ok((secret, Some(encrypted)))
}

pub async fn ensure_valid_account_secret(
    db: &MailDb,
    account_id: &str,
    config: &AccountConfig,
    key: &MasterKey,
    secret: AccountSecret,
    token_url_override: Option<&str>,
) -> Result<AccountSecret, ProtoError> {
    let owner = db
        .lookup_account_owner(account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let shared_client = load_shared_oauth_client(db, key, config);
    let (updated, encrypted) = refresh_oauth_secret_if_needed(
        config,
        key,
        account_id,
        &owner,
        secret,
        shared_client.as_ref(),
        token_url_override,
    )
    .await?;
    if let Some(enc) = encrypted {
        db.update_account_credential_ref(account_id, &enc)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    }
    Ok(updated)
}

pub async fn sync_account_to_db_with_retry(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    key: &MasterKey,
    max_retries: usize,
    base_backoff: Duration,
    mut progress: impl FnMut(&str, usize, usize),
) -> Result<usize, ProtoError> {
    let mut attempt = 0usize;
    loop {
        match sync_account_to_db(db, blobs, account_id, key, &mut progress).await {
            Ok(n) => return Ok(n),
            Err(ProtoError::Connection(_)) if attempt < max_retries => {
                let wait = base_backoff * (1u32 << attempt.min(4));
                tokio::time::sleep(wait).await;
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

pub async fn idle_once_for_account(
    db_path: &std::path::Path,
    account_id: &str,
    key: &MasterKey,
    max_wait: Duration,
    stop: &AtomicBool,
) -> Result<Option<IdleEvent>, ProtoError> {
    let (config, cred_ref, owner_uid, shared_client) = {
        let db = MailDb::open_fast(db_path).map_err(|e| ProtoError::Protocol(e.to_string()))?;
        let Some((_, config, Some(cred_ref))) = db
            .get_account_full(account_id)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?
        else {
            return Ok(None);
        };
        let owner_uid = db
            .lookup_account_owner(account_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        let shared_client = load_shared_oauth_client(&db, key, &config);
        (config, cred_ref, owner_uid, shared_client)
    };
    if config.protocol != AccountProtocol::Imap {
        return Ok(None);
    }
    let raw_secret = decrypt_account_secret_for(key, &cred_ref, account_id, &owner_uid)?;
    let (secret, updated_cred) = refresh_oauth_secret_if_needed(
        &config,
        key,
        account_id,
        &owner_uid,
        raw_secret,
        shared_client.as_ref(),
        None,
    )
    .await?;
    if let Some(enc) = updated_cred {
        let db = MailDb::open_fast(db_path).map_err(|e| ProtoError::Protocol(e.to_string()))?;
        db.update_account_credential_ref(account_id, &enc)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    }
    let auth = imap_auth(&config, &secret)?;
    let mut imap = ImapClient::connect(
        &config.imap_host,
        config.imap_port,
        config.imap_tls,
        &config.username,
        auth,
    )
    .await?;
    if !imap.has_cap("IDLE") {
        let _ = imap.logout().await;
        return Ok(None);
    }
    let ev = imap.idle_wait("INBOX", max_wait, stop).await;
    let _ = imap.logout().await;
    ev.map(Some)
}

pub async fn sync_account_to_db(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    key: &MasterKey,
    mut progress: impl FnMut(&str, usize, usize),
) -> Result<usize, ProtoError> {
    let (_, config, cred_ref) = db
        .get_account_full(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
        .ok_or_else(|| ProtoError::Protocol(format!("account not found: {account_id}")))?;
    let owner_uid = db
        .lookup_account_owner(account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_secret = match cred_ref.as_deref() {
        Some(raw) => decrypt_account_secret_for(key, raw, account_id, &owner_uid)?,
        None => {
            return Err(ProtoError::Auth(
                "account missing stored credentials".into(),
            ));
        }
    };
    let secret =
        ensure_valid_account_secret(db, account_id, &config, key, raw_secret, None).await?;
    db.ensure_default_folders(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;

    match config.protocol {
        AccountProtocol::Imap => {
            sync_imap(db, blobs, account_id, &config, &secret, &mut progress).await
        }
        AccountProtocol::Pop3 => {
            sync_pop3(db, blobs, account_id, &config, &secret, &mut progress).await
        }
    }
}

async fn sync_imap(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    config: &AccountConfig,
    secret: &AccountSecret,
    progress: &mut impl FnMut(&str, usize, usize),
) -> Result<usize, ProtoError> {
    let auth = imap_auth(config, secret)?;
    let mut imap = ImapClient::connect(
        &config.imap_host,
        config.imap_port,
        config.imap_tls,
        &config.username,
        auth,
    )
    .await?;
    let remote_folders = imap.list_folders().await?;
    let mut new_total = 0usize;

    for (idx, rf) in remote_folders
        .into_iter()
        .filter(|f| f.selectable)
        .enumerate()
    {
        let local_fid = if rf.role != FolderRole::Custom {
            if let Some(id) = db
                .find_folder_by_role(account_id, rf.role)
                .map_err(|e| ProtoError::Protocol(e.to_string()))?
            {
                let _ = db.upsert_folder(
                    &id,
                    account_id,
                    &display_name_for_role(rf.role, &rf.display_name),
                    rf.role,
                    Some(&rf.remote_name),
                    (idx + 1) as i64,
                );
                id
            } else {
                let id = format!("{account_id}-{}", slug_for_folder(&rf.remote_name));
                db.upsert_folder(
                    &id,
                    account_id,
                    &rf.display_name,
                    rf.role,
                    Some(&rf.remote_name),
                    (idx + 10) as i64,
                )
                .map_err(|e| ProtoError::Protocol(e.to_string()))?;
                id
            }
        } else if let Some(id) = db
            .find_folder_by_remote_name(account_id, &rf.remote_name)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?
        {
            id
        } else {
            let id = format!("{account_id}-{}", slug_for_folder(&rf.remote_name));
            db.upsert_folder(
                &id,
                account_id,
                &rf.display_name,
                FolderRole::Custom,
                Some(&rf.remote_name),
                (idx + 10) as i64,
            )
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
            id
        };

        let since_uid = db
            .get_folder_max_remote_uid(&local_fid)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
        let batch = imap.sync_folder(&rf.remote_name, since_uid, 100).await?;
        db.update_folder_sync_state(&local_fid, batch.uid_validity, None)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;

        let total = batch.messages.len();
        progress(&rf.display_name, 0, total);
        for (i, msg) in batch.messages.into_iter().enumerate() {
            let uid_str = msg.uid.to_string();
            if store_raw_message(
                db,
                blobs,
                account_id,
                &local_fid,
                &msg.raw,
                msg.is_read,
                msg.is_flagged,
                Some(&uid_str),
            )? {
                new_total += 1;
            }
            progress(&rf.display_name, i + 1, total);
        }
    }

    let _ = imap.logout().await;
    Ok(new_total)
}

async fn sync_pop3(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    config: &AccountConfig,
    secret: &AccountSecret,
    progress: &mut impl FnMut(&str, usize, usize),
) -> Result<usize, ProtoError> {
    let inbox_id = db
        .find_folder_by_role(account_id, FolderRole::Inbox)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
        .ok_or_else(|| ProtoError::Protocol("inbox folder missing".into()))?;
    let existing = db
        .list_folder_remote_uids(&inbox_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;

    let auth = pop3_auth(config, secret)?;
    let mut pop3 = Pop3Client::connect(
        &config.pop3_host,
        config.pop3_port,
        config.pop3_tls,
        &config.username,
        auth,
    )
    .await?;
    let list = pop3.uidl().await?;
    let pending: Vec<(u32, String)> = list
        .into_iter()
        .filter(|(_, uidl)| !existing.contains(uidl))
        .collect();
    let total = pending.len();
    let mut new_total = 0usize;

    for (idx, (num, uidl)) in pending.into_iter().enumerate() {
        let raw = pop3.retr(num).await?;
        if store_raw_message(
            db,
            blobs,
            account_id,
            &inbox_id,
            &raw,
            false,
            false,
            Some(&uidl),
        )? {
            new_total += 1;
        }
        if !config.keep_on_server {
            pop3.dele(num).await?;
        }
        progress("已收邮件", idx + 1, total);
    }

    let _ = pop3.quit().await;
    Ok(new_total)
}

pub async fn send_draft_for_account(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    key: &MasterKey,
    draft: &ComposeDraft,
    enable_tracking: bool,
) -> Result<String, ProtoError> {
    let (_, config, cred_ref) = db
        .get_account_full(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
        .ok_or_else(|| ProtoError::Protocol(format!("account not found: {account_id}")))?;
    let owner_uid = db
        .lookup_account_owner(account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_secret = match cred_ref.as_deref() {
        Some(raw) => decrypt_account_secret_for(key, raw, account_id, &owner_uid)?,
        None => {
            return Err(ProtoError::Auth(
                "account missing stored credentials".into(),
            ));
        }
    };
    let shared_client = load_shared_oauth_client(db, key, &config);
    let (secret, updated_cred) = refresh_oauth_secret_if_needed(
        &config,
        key,
        account_id,
        &owner_uid,
        raw_secret,
        shared_client.as_ref(),
        None,
    )
    .await?;
    if let Some(enc) = updated_cred {
        db.update_account_credential_ref(account_id, &enc)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    }

    let sent_at = Utc::now().timestamp();
    let msg_id = format!("msg-{}", Uuid::new_v4());
    let track_id = enable_tracking.then(|| format!("trk-{}", Uuid::new_v4()));
    let tracker_cfg = if enable_tracking {
        db.load_tracker_config_secure(Some(key)).unwrap_or_default()
    } else {
        rustmail_tracking::TrackerConfig::default()
    };

    let mut effective_draft = draft.clone();
    if let Some(tid) = track_id.as_deref()
        && tracker_cfg.enabled
        && !tracker_cfg.base_url.trim().is_empty()
        && !tracker_cfg.signing_secret.trim().is_empty()
    {
        let signer = rustmail_tracking::TokenSigner::new(tracker_cfg.signing_secret.as_bytes());
        let src_html = effective_draft
            .html_body
            .clone()
            .filter(|h| !h.trim().is_empty())
            .unwrap_or_else(|| {
                rustmail_tracking::rewrite::wrap_plain_text_as_html(&effective_draft.text_body)
            });
        let rewritten = rustmail_tracking::rewrite::rewrite_html_for_tracking(
            &src_html,
            &tracker_cfg.base_url,
            tid,
            &signer,
        );
        effective_draft.html_body = Some(rewritten.html);
    }

    let bare_mid = format!("{msg_id}@rustmail.local");
    let bracketed_mid = format!("<{bare_mid}>");
    let raw = build_raw_email_with_message_id(&effective_draft, Some(&bare_mid))
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let rcpts: Vec<String> = effective_draft
        .to_addrs
        .iter()
        .chain(effective_draft.cc_addrs.iter())
        // Include BCC only in SMTP envelope; build_raw_email omits Bcc headers.
        .chain(effective_draft.bcc_addrs.iter())
        .map(|(_, addr)| addr.clone())
        .collect();
    if rcpts.is_empty() {
        return Err(ProtoError::Protocol(
            "at least one recipient is required".into(),
        ));
    }

    let s_auth = smtp_auth(&config, &secret)?;
    let mut smtp = SmtpClient::connect(
        &config.smtp_host,
        config.smtp_port,
        config.smtp_tls,
        &s_auth,
    )
    .await?;
    smtp.send_raw(&effective_draft.from_addr, &rcpts, &raw)
        .await?;
    let _ = smtp.quit().await;

    if let Some(tid) = track_id.as_deref()
        && tracker_cfg.enabled
    {
        let first_rcpt = rcpts.first().map(String::as_str);
        let _ =
            crate::tracking::register_track_remote(&tracker_cfg, tid, sent_at, first_rcpt).await;
    }

    db.ensure_default_folders(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let sent_id = db
        .find_folder_by_role(account_id, FolderRole::Sent)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
        .ok_or_else(|| ProtoError::Protocol("sent folder missing".into()))?;
    let raw_hash = blobs
        .put(&raw)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let to_addrs: Vec<String> = effective_draft
        .to_addrs
        .iter()
        .map(|(_, a)| a.clone())
        .collect();
    let cc_addrs: Vec<String> = effective_draft
        .cc_addrs
        .iter()
        .map(|(_, a)| a.clone())
        .collect();
    let snippet: String = effective_draft.text_body.trim().chars().take(60).collect();

    let mut sent_attachments = Vec::with_capacity(effective_draft.attachments.len());
    for att in &effective_draft.attachments {
        let hash = blobs
            .put(&att.data)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
        sent_attachments.push(AttachmentMeta {
            id: format!("att-{}", Uuid::new_v4()),
            message_id: msg_id.clone(),
            filename: att.filename.clone(),
            content_type: att.content_type.clone(),
            size_bytes: att.data.len() as i64,
            blob_hash: hash,
            content_id: None,
            is_inline: false,
        });
    }

    db.insert_message(&NewMessage {
        id: &msg_id,
        account_id,
        folder_id: &sent_id,
        message_id: &bracketed_mid,
        thread_id: effective_draft.in_reply_to.as_deref().unwrap_or(&msg_id),
        in_reply_to: effective_draft.in_reply_to.as_deref(),
        from_name: &effective_draft.from_name,
        from_addr: &effective_draft.from_addr,
        to_addrs: &to_addrs,
        cc_addrs: &cc_addrs,
        subject: &effective_draft.subject,
        snippet: &snippet,
        text_body: &effective_draft.text_body,
        html_body: effective_draft.html_body.as_deref(),
        raw_blob_hash: Some(&raw_hash),
        sent_at,
        size_bytes: raw.len() as i64,
        is_read: true,
        is_flagged: false,
        track_id: track_id.as_deref(),
        attachments: &sent_attachments,
    })
    .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    if let Some(tid) = track_id.as_deref() {
        let _ = db.upsert_track_event(&rustmail_tracking::TrackEvent {
            id: format!("sent-{tid}"),
            track_id: tid.to_owned(),
            kind: rustmail_tracking::TrackEventKind::Sent,
            occurred_at: sent_at,
            ip: None,
            location: None,
            user_agent: None,
            detail: rcpts.first().map(|r| format!("发往 {r}")),
            is_privacy_proxy: false,
        });
    }

    if config.protocol == AccountProtocol::Imap
        && let Ok(i_auth) = imap_auth(&config, &secret)
        && let Ok(mut imap) = ImapClient::connect(
            &config.imap_host,
            config.imap_port,
            config.imap_tls,
            &config.username,
            i_auth,
        )
        .await
    {
        let remote_sent = db
            .list_folders_with_counts(account_id)
            .ok()
            .and_then(|fs| {
                fs.into_iter()
                    .find(|f| f.role == FolderRole::Sent)
                    .and_then(|f| f.remote_name)
            })
            .unwrap_or_else(|| "Sent".to_owned());
        let _ = imap.append_message(&remote_sent, "\\Seen", &raw).await;
        let _ = imap.logout().await;
    }

    Ok(msg_id)
}

pub async fn sync_flag_to_remote(
    db: &MailDb,
    key: &MasterKey,
    message_id: &str,
    is_read: Option<bool>,
    is_flagged: Option<bool>,
    move_trash: bool,
) -> Result<(), ProtoError> {
    let Some((account_id, Some(remote_folder), Some(remote_uid_s))) = db
        .get_message_remote_ref(message_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    let Ok(uid) = remote_uid_s.parse::<u32>() else {
        return Ok(());
    };
    let Some((_, config, Some(cred_ref))) = db
        .get_account_full(&account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    if config.protocol != AccountProtocol::Imap {
        return Ok(());
    }
    let owner_uid = db
        .lookup_account_owner(&account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_secret = decrypt_account_secret_for(key, &cred_ref, &account_id, &owner_uid)?;
    let secret =
        ensure_valid_account_secret(db, &account_id, &config, key, raw_secret, None).await?;
    let auth = imap_auth(&config, &secret)?;
    let mut imap = ImapClient::connect(
        &config.imap_host,
        config.imap_port,
        config.imap_tls,
        &config.username,
        auth,
    )
    .await?;
    if let Some(read) = is_read {
        let _ = imap.store_flag(&remote_folder, uid, read, "\\Seen").await;
    }
    if let Some(flagged) = is_flagged {
        let _ = imap
            .store_flag(&remote_folder, uid, flagged, "\\Flagged")
            .await;
    }
    if move_trash {
        let _ = imap
            .store_flag(&remote_folder, uid, true, "\\Deleted")
            .await;
    }
    let _ = imap.logout().await;
    Ok(())
}

pub async fn sync_move_to_remote(
    db: &MailDb,
    key: &MasterKey,
    account_id: &str,
    from_remote_folder: &str,
    remote_uid: u32,
    target_folder_id: &str,
) -> Result<(), ProtoError> {
    let Some(target_remote) = db
        .get_folder_remote_name(target_folder_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    let Some((_, config, Some(cred_ref))) = db
        .get_account_full(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    if config.protocol != AccountProtocol::Imap {
        return Ok(());
    }
    let owner_uid = db
        .lookup_account_owner(account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_secret = decrypt_account_secret_for(key, &cred_ref, account_id, &owner_uid)?;
    let secret =
        ensure_valid_account_secret(db, account_id, &config, key, raw_secret, None).await?;
    let auth = imap_auth(&config, &secret)?;
    let mut imap = ImapClient::connect(
        &config.imap_host,
        config.imap_port,
        config.imap_tls,
        &config.username,
        auth,
    )
    .await?;
    let res = imap
        .move_message(from_remote_folder, remote_uid, &target_remote)
        .await;
    let _ = imap.logout().await;
    res
}

pub async fn create_remote_folder(
    db: &MailDb,
    key: &MasterKey,
    account_id: &str,
    folder_id: &str,
    display_name: &str,
) -> Result<Option<String>, ProtoError> {
    let Some((_, config, Some(cred_ref))) = db
        .get_account_full(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(None);
    };
    if config.protocol != AccountProtocol::Imap {
        return Ok(None);
    }
    let owner_uid = db
        .lookup_account_owner(account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_secret = decrypt_account_secret_for(key, &cred_ref, account_id, &owner_uid)?;
    let secret =
        ensure_valid_account_secret(db, account_id, &config, key, raw_secret, None).await?;
    let auth = imap_auth(&config, &secret)?;
    let mut imap = ImapClient::connect(
        &config.imap_host,
        config.imap_port,
        config.imap_tls,
        &config.username,
        auth,
    )
    .await?;
    let remote = imap.create_mailbox(display_name).await;
    let _ = imap.logout().await;
    let remote = remote?;
    db.update_folder_remote_name(folder_id, &remote)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    Ok(Some(remote))
}

pub async fn expunge_remote_trash(
    db: &MailDb,
    key: &MasterKey,
    account_id: &str,
) -> Result<(), ProtoError> {
    let Some(trash_id) = db
        .find_folder_by_role(account_id, FolderRole::Trash)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    let Some(remote_trash) = db
        .get_folder_remote_name(&trash_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    let Some((_, config, Some(cred_ref))) = db
        .get_account_full(account_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
    else {
        return Ok(());
    };
    if config.protocol != AccountProtocol::Imap {
        return Ok(());
    }
    let owner_uid = db
        .lookup_account_owner(account_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let raw_secret = decrypt_account_secret_for(key, &cred_ref, account_id, &owner_uid)?;
    let secret =
        ensure_valid_account_secret(db, account_id, &config, key, raw_secret, None).await?;
    let auth = imap_auth(&config, &secret)?;
    let mut imap = ImapClient::connect(
        &config.imap_host,
        config.imap_port,
        config.imap_tls,
        &config.username,
        auth,
    )
    .await?;
    let res = imap.empty_mailbox(&remote_trash).await;
    let _ = imap.logout().await;
    res
}

#[allow(clippy::too_many_arguments)]
fn store_raw_message(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    folder_id: &str,
    raw: &[u8],
    is_read: bool,
    is_flagged: bool,
    remote_uid: Option<&str>,
) -> Result<bool, ProtoError> {
    let raw_hash = blobs
        .put(raw)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let parsed = parse_raw_email(raw).map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let id = format!("msg-{}", Uuid::new_v4());
    let message_id = if parsed.message_id.is_empty() {
        format!("<{id}@rustmail.local>")
    } else {
        parsed.message_id
    };
    let thread_id = parsed
        .in_reply_to
        .clone()
        .unwrap_or_else(|| message_id.clone());
    let snippet: String = parsed.text_body.trim().chars().take(60).collect();

    let mut att_meta = Vec::with_capacity(parsed.attachments.len());
    for att in parsed.attachments {
        let hash = blobs
            .put(&att.data)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
        att_meta.push(AttachmentMeta {
            id: format!("att-{}", Uuid::new_v4()),
            message_id: id.clone(),
            filename: att.filename,
            content_type: att.content_type,
            size_bytes: att.data.len() as i64,
            blob_hash: hash,
            content_id: att.content_id,
            is_inline: att.is_inline,
        });
    }

    let sent_at = if parsed.sent_at > 0 {
        parsed.sent_at
    } else {
        Utc::now().timestamp()
    };
    let inserted = db
        .upsert_synced_message(
            &NewMessage {
                id: &id,
                account_id,
                folder_id,
                message_id: &message_id,
                thread_id: &thread_id,
                in_reply_to: parsed.in_reply_to.as_deref(),
                from_name: &parsed.from_name,
                from_addr: &parsed.from_addr,
                to_addrs: &parsed.to_addrs,
                cc_addrs: &parsed.cc_addrs,
                subject: &parsed.subject,
                snippet: &snippet,
                text_body: &parsed.text_body,
                html_body: parsed.html_body.as_deref(),
                raw_blob_hash: Some(&raw_hash),
                sent_at,
                size_bytes: raw.len() as i64,
                is_read,
                is_flagged,
                track_id: None,
                attachments: &att_meta,
            },
            remote_uid,
        )
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    if inserted {
        let owner_uid = db
            .lookup_account_owner(account_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        let _ = crate::tracking::correlate_inbound_message_tracking_for_owner(
            db,
            &owner_uid,
            raw,
            parsed.in_reply_to.as_deref(),
            &parsed.from_name,
            &parsed.from_addr,
            &parsed.subject,
            sent_at,
        );
        let _ = rustmail_core::rules::apply_rules_to_message_for_user(db, &owner_uid, &id);
    }
    Ok(inserted)
}

fn imap_auth(config: &AccountConfig, secret: &AccountSecret) -> Result<ImapAuth, ProtoError> {
    match config.auth_mode {
        AccountAuthMode::Password => {
            Ok(ImapAuth::Password(secret.password.clone().ok_or_else(
                || ProtoError::Auth("missing password/auth code".into()),
            )?))
        }
        AccountAuthMode::OAuth2 => Ok(ImapAuth::XOAuth2(
            secret
                .oauth_access_token
                .clone()
                .ok_or_else(|| ProtoError::Auth("missing OAuth2 access token".into()))?,
        )),
    }
}

fn pop3_auth(config: &AccountConfig, secret: &AccountSecret) -> Result<Pop3Auth, ProtoError> {
    match config.auth_mode {
        AccountAuthMode::Password => {
            Ok(Pop3Auth::Password(secret.password.clone().ok_or_else(
                || ProtoError::Auth("missing password/auth code".into()),
            )?))
        }
        AccountAuthMode::OAuth2 => Ok(Pop3Auth::XOAuth2(
            secret
                .oauth_access_token
                .clone()
                .ok_or_else(|| ProtoError::Auth("missing OAuth2 access token".into()))?,
        )),
    }
}

fn smtp_auth(config: &AccountConfig, secret: &AccountSecret) -> Result<SmtpAuth, ProtoError> {
    match config.auth_mode {
        AccountAuthMode::Password => Ok(SmtpAuth::Password {
            username: config.username.clone(),
            password: secret
                .password
                .clone()
                .ok_or_else(|| ProtoError::Auth("missing password/auth code".into()))?,
        }),
        AccountAuthMode::OAuth2 => Ok(SmtpAuth::XOAuth2 {
            username: config.username.clone(),
            access_token: secret
                .oauth_access_token
                .clone()
                .ok_or_else(|| ProtoError::Auth("missing OAuth2 access token".into()))?,
        }),
    }
}

fn display_name_for_role(role: FolderRole, fallback: &str) -> String {
    match role {
        FolderRole::Inbox => "已收邮件".into(),
        FolderRole::Outbox => "待发邮件".into(),
        FolderRole::Sent => "已发邮件".into(),
        FolderRole::Drafts => "草稿".into(),
        FolderRole::Trash => "废纸篓".into(),
        FolderRole::Spam => "垃圾邮件".into(),
        FolderRole::Custom => fallback.to_owned(),
    }
}

fn slug_for_folder(name: &str) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(name.as_bytes());
    let mut out = String::with_capacity(12);
    for b in &digest[..6] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
