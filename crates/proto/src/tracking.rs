use rustmail_core::db::MailDb;
use rustmail_core::error::CoreError;
use rustmail_tracking::dsn::parse_dsn_bounce;
use rustmail_tracking::{
    PullEventsResponse, RegisterTrackRequest, TrackEvent, TrackEventKind, TrackerConfig,
};
use sha2::{Digest, Sha256};

use crate::ProtoError;

pub async fn register_track_remote(
    cfg: &TrackerConfig,
    track_id: &str,
    sent_at: i64,
    recipient_email: Option<&str>,
) -> Result<(), ProtoError> {
    let base = cfg.base_url.trim().trim_end_matches('/');
    if !cfg.enabled || base.is_empty() || cfg.api_token.trim().is_empty() {
        return Ok(());
    }
    let (host, addrs) =
        crate::tls::validate_outbound_http_url(base, crate::tls::allow_private_hosts()).await?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5));
    if !addrs.is_empty() {
        builder = builder.resolve_to_addrs(&host, &addrs);
    }
    let client = builder
        .build()
        .map_err(|e| ProtoError::Connection(e.to_string()))?;
    let resp = client
        .post(format!("{base}/api/v1/tracks"))
        .bearer_auth(cfg.api_token.trim())
        .json(&RegisterTrackRequest {
            track_id: track_id.to_owned(),
            sent_at,
            recipient_email: recipient_email.map(str::to_owned),
        })
        .send()
        .await
        .map_err(|e| ProtoError::Connection(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(ProtoError::Protocol(format!(
            "tracker register failed: HTTP {}",
            resp.status()
        )));
    }
    Ok(())
}

pub async fn pull_tracking_events_to_db(
    db: &MailDb,
    cfg: &TrackerConfig,
) -> Result<usize, ProtoError> {
    let base = cfg.base_url.trim().trim_end_matches('/');
    if !cfg.enabled || base.is_empty() || cfg.api_token.trim().is_empty() {
        return Err(ProtoError::Protocol("追踪服务端尚未配置或未启用".into()));
    }
    let cursor = db
        .get_tracker_cursor()
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let (host, addrs) =
        crate::tls::validate_outbound_http_url(base, crate::tls::allow_private_hosts()).await?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10));
    if !addrs.is_empty() {
        builder = builder.resolve_to_addrs(&host, &addrs);
    }
    let client = builder
        .build()
        .map_err(|e| ProtoError::Connection(e.to_string()))?;
    let resp = client
        .get(format!("{base}/api/v1/events?since={cursor}&limit=200"))
        .bearer_auth(cfg.api_token.trim())
        .send()
        .await
        .map_err(|e| ProtoError::Connection(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(ProtoError::Protocol(format!(
            "拉取追踪事件失败：HTTP {}",
            resp.status()
        )));
    }
    let body: PullEventsResponse = resp
        .json()
        .await
        .map_err(|e| ProtoError::Protocol(format!("解析追踪事件失败：{e}")))?;
    let mut inserted = 0usize;
    for ev in &body.events {
        if db
            .upsert_track_event(ev)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?
        {
            inserted += 1;
        }
    }
    if body.next_cursor > cursor {
        db.set_tracker_cursor(body.next_cursor)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    }
    Ok(inserted)
}

pub fn correlate_inbound_message_tracking(
    db: &MailDb,
    raw: &[u8],
    in_reply_to: Option<&str>,
    from_name: &str,
    from_addr: &str,
    subject: &str,
    sent_at: i64,
) -> Result<usize, CoreError> {
    correlate_inbound_message_tracking_for_owner(
        db,
        "",
        raw,
        in_reply_to,
        from_name,
        from_addr,
        subject,
        sent_at,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn correlate_inbound_message_tracking_for_owner(
    db: &MailDb,
    owner_user_id: &str,
    raw: &[u8],
    in_reply_to: Option<&str>,
    from_name: &str,
    from_addr: &str,
    subject: &str,
    sent_at: i64,
) -> Result<usize, CoreError> {
    let mut added = 0usize;

    if let Some(bounce) = parse_dsn_bounce(raw) {
        let track_id = bounce
            .original_message_id
            .as_deref()
            .and_then(|mid| {
                db.find_track_id_by_message_id_for_owner(owner_user_id, mid)
                    .ok()
                    .flatten()
            })
            .or_else(|| {
                bounce.final_recipient.as_deref().and_then(|rcpt| {
                    db.find_latest_track_id_for_recipient_and_owner(owner_user_id, rcpt)
                        .ok()
                        .flatten()
                })
            });
        if let Some(tid) = track_id {
            let detail = format!(
                "{} {} {}",
                bounce.action,
                bounce.status_code.as_deref().unwrap_or(""),
                bounce.diagnostic_code.as_deref().unwrap_or("")
            )
            .trim()
            .to_owned();
            let ev_id = deterministic_event_id("bounce", &tid, &detail, sent_at);
            if db.upsert_track_event(&TrackEvent {
                id: ev_id,
                track_id: tid,
                kind: TrackEventKind::Bounced,
                occurred_at: sent_at,
                ip: None,
                location: None,
                user_agent: None,
                detail: Some(detail),
                is_privacy_proxy: false,
            })? {
                added += 1;
            }
            return Ok(added);
        }
    }

    if let Some(parent_mid) = in_reply_to
        && let Some(tid) = db.find_track_id_by_message_id_for_owner(owner_user_id, parent_mid)?
    {
        let sender = if from_name.is_empty() {
            from_addr
        } else {
            from_name
        };
        let detail = format!("来自 {sender}：{subject}");
        let ev_id = deterministic_event_id("reply", &tid, parent_mid, sent_at);
        if db.upsert_track_event(&TrackEvent {
            id: ev_id,
            track_id: tid,
            kind: TrackEventKind::Replied,
            occurred_at: sent_at,
            ip: None,
            location: None,
            user_agent: None,
            detail: Some(detail),
            is_privacy_proxy: false,
        })? {
            added += 1;
        }
    }

    Ok(added)
}

fn deterministic_event_id(kind: &str, track_id: &str, key: &str, ts: i64) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update(b":");
    h.update(track_id.as_bytes());
    h.update(b":");
    h.update(key.as_bytes());
    h.update(b":");
    h.update(ts.to_le_bytes());
    let digest = h.finalize();
    let mut hex_id = String::with_capacity(20);
    for b in &digest[..10] {
        hex_id.push_str(&format!("{b:02x}"));
    }
    format!("ev-{kind}-{hex_id}")
}
