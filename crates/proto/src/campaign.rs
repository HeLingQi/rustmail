use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use rustmail_core::blob::BlobStore;
use rustmail_core::campaign::{
    AccountPoolScheduler, AcquireOutcome, CampaignStats, CampaignStatus, DeliveryFailureKind,
    FailureDecision, render_recipient_preview,
};
use rustmail_core::db::{MailDb, QueueState};
use rustmail_core::model::{ComposeDraft, DraftAttachment};
use rustmail_core::storage::AppPaths;
use rustmail_core::vault::MasterKey;

use crate::ProtoError;
use crate::service::send_draft_for_account;

const MAX_CAMPAIGN_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
const PROGRESS_THROTTLE: Duration = Duration::from_millis(80);
const CANCEL_POLL_SLICE_MS: u64 = 200;

pub fn classify_proto_error(err: &ProtoError) -> DeliveryFailureKind {
    match err {
        ProtoError::Auth(_) => DeliveryFailureKind::AuthBlocked,
        ProtoError::SmtpReply { code, .. } if (400..500).contains(code) => {
            DeliveryFailureKind::Transient4xx
        }
        ProtoError::SmtpReply { code, .. } if (500..600).contains(code) => {
            DeliveryFailureKind::Permanent5xx
        }
        ProtoError::Connection(_) => DeliveryFailureKind::Transient4xx,
        ProtoError::Protocol(_) | ProtoError::SmtpReply { .. } | ProtoError::Unsupported(_) => {
            DeliveryFailureKind::Permanent5xx
        }
    }
}

pub trait CampaignSender: Send + Sync {
    fn send_one(
        &self,
        account_id: &str,
        draft: &ComposeDraft,
        enable_tracking: bool,
    ) -> impl Future<Output = Result<String, ProtoError>> + Send;
}

pub struct SmtpCampaignSender {
    paths: AppPaths,
    key: MasterKey,
}

impl SmtpCampaignSender {
    pub fn new(paths: AppPaths, key: MasterKey) -> Self {
        Self { paths, key }
    }
}

impl CampaignSender for SmtpCampaignSender {
    async fn send_one(
        &self,
        account_id: &str,
        draft: &ComposeDraft,
        enable_tracking: bool,
    ) -> Result<String, ProtoError> {
        let mut db =
            MailDb::open(&self.paths.db_path).map_err(|e| ProtoError::Protocol(e.to_string()))?;
        let blobs = BlobStore::new(&self.paths.blobs_dir)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
        let mut resolved = draft.clone();
        if (resolved.from_addr.is_empty() || resolved.from_name.is_empty())
            && let Some((acc, _, _)) = db
                .get_account_full(account_id)
                .map_err(|e| ProtoError::Protocol(e.to_string()))?
        {
            if resolved.from_name.is_empty() {
                resolved.from_name = acc.name;
            }
            if resolved.from_addr.is_empty() {
                resolved.from_addr = acc.email;
            }
        }
        send_draft_for_account(
            &mut db,
            &blobs,
            account_id,
            &self.key,
            &resolved,
            enable_tracking,
        )
        .await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockMode {
    RealTime,
    SimulatedInstant { start_ms: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignRunSummary {
    pub final_status: CampaignStatus,
    pub stats: CampaignStats,
    pub attempted_in_run: usize,
    pub sent_in_run: usize,
    pub retried_in_run: usize,
    pub failed_in_run: usize,
    pub simulated_elapsed_ms: i64,
    pub circuit_breaks: usize,
}

pub async fn run_campaign<S: CampaignSender>(
    db: &mut MailDb,
    campaign_id: &str,
    sender: &S,
    cancel: Arc<AtomicBool>,
    clock: ClockMode,
    mut on_progress: impl FnMut(&CampaignStats, CampaignStatus),
) -> Result<CampaignRunSummary, ProtoError> {
    let campaign = db
        .get_campaign(campaign_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?
        .ok_or_else(|| ProtoError::Protocol(format!("campaign not found: {campaign_id}")))?;

    let pool = if campaign.config.sender_account_ids.is_empty() {
        vec![campaign.account_id.clone()]
    } else {
        campaign.config.sender_account_ids.clone()
    };

    let _ = db
        .recover_interrupted_recipients(campaign_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    db.update_campaign_status(campaign_id, CampaignStatus::Running)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;

    let start_ms = match clock {
        ClockMode::RealTime => Utc::now().timestamp_millis(),
        ClockMode::SimulatedInstant { start_ms } => start_ms,
    };
    let mut now_ms = start_ms;
    let mut scheduler =
        AccountPoolScheduler::new(pool, campaign.config.rate_limit.clone(), start_ms);

    let mut attempted_in_run = 0usize;
    let mut sent_in_run = 0usize;
    let mut retried_in_run = 0usize;
    let mut failed_in_run = 0usize;
    let mut last_emit = Instant::now() - PROGRESS_THROTTLE;
    let mut paused_reason: Option<CampaignStatus> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            paused_reason = Some(CampaignStatus::Paused);
            break;
        }
        let now_secs = now_ms / 1000;
        match db
            .peek_next_recipient_state(campaign_id, now_secs)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?
        {
            QueueState::Empty => break,
            QueueState::WaitingRetryAt(next_ts) => {
                let wait_ms = ((next_ts * 1000) - now_ms).max(1) as u64;
                if !sleep_or_advance(&mut now_ms, wait_ms, clock, &cancel).await {
                    paused_reason = Some(CampaignStatus::Paused);
                    break;
                }
                continue;
            }
            QueueState::Ready => {}
        }

        // Acquire rate-limit slot before claiming so cancel/quota pauses never strand 'sending' rows.
        let (account_id, jitter_ms) = match scheduler.acquire_account(now_ms) {
            AcquireOutcome::Acquired {
                account_id,
                jitter_ms,
            } => (account_id, jitter_ms),
            AcquireOutcome::WaitMs(wait_ms) => {
                if !sleep_or_advance(&mut now_ms, wait_ms, clock, &cancel).await {
                    paused_reason = Some(CampaignStatus::Paused);
                    break;
                }
                continue;
            }
            AcquireOutcome::QuotaExhausted => {
                paused_reason = Some(CampaignStatus::Paused);
                break;
            }
        };

        if jitter_ms > 0 && !sleep_or_advance(&mut now_ms, jitter_ms, clock, &cancel).await {
            paused_reason = Some(CampaignStatus::Paused);
            break;
        }

        let Some(rcpt) = db
            .claim_next_due_recipient(campaign_id, now_ms / 1000)
            .map_err(|e| ProtoError::Protocol(e.to_string()))?
        else {
            continue;
        };

        attempted_in_run += 1;
        let idx_seed = rcpt
            .id
            .rsplit_once("-r-")
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .unwrap_or(0);
        let rendered = render_recipient_preview(
            campaign_id,
            &campaign.config,
            idx_seed,
            &rcpt.email,
            &rcpt.vars,
        );

        let attachments = load_attachments(&rendered.attachment_paths);
        let draft = ComposeDraft {
            from_name: String::new(),
            from_addr: String::new(),
            to_addrs: vec![(rendered.to_name, rendered.to_email)],
            cc_addrs: Vec::new(),
            bcc_addrs: Vec::new(),
            subject: rendered.subject,
            text_body: rendered.text_body,
            html_body: (!rendered.html_body.trim().is_empty()).then_some(rendered.html_body),
            in_reply_to: None,
            attachments,
        };

        match sender
            .send_one(&account_id, &draft, campaign.config.enable_tracking)
            .await
        {
            Ok(_) => {
                scheduler.record_success(&account_id, now_ms);
                db.mark_recipient_sent(&rcpt.id, &account_id, now_ms / 1000)
                    .map_err(|e| ProtoError::Protocol(e.to_string()))?;
                sent_in_run += 1;
            }
            Err(err) => {
                let kind = classify_proto_error(&err);
                let msg = err.to_string();
                match scheduler.record_failure(&account_id, kind, rcpt.attempts, now_ms) {
                    FailureDecision::RetryAfterMs(delay_ms) => {
                        let next_ts = (now_ms + delay_ms as i64) / 1000 + 1;
                        db.mark_recipient_retry(&rcpt.id, &account_id, &msg, next_ts)
                            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
                        retried_in_run += 1;
                    }
                    FailureDecision::PermanentFail => {
                        db.mark_recipient_failed(&rcpt.id, Some(&account_id), &msg)
                            .map_err(|e| ProtoError::Protocol(e.to_string()))?;
                        failed_in_run += 1;
                    }
                }
            }
        }

        let should_emit = match clock {
            ClockMode::RealTime => last_emit.elapsed() >= PROGRESS_THROTTLE,
            ClockMode::SimulatedInstant { .. } => attempted_in_run.is_multiple_of(50),
        };
        if should_emit {
            let stats = db
                .campaign_stats(campaign_id)
                .map_err(|e| ProtoError::Protocol(e.to_string()))?;
            on_progress(&stats, CampaignStatus::Running);
            last_emit = Instant::now();
        }
    }

    let stats = db
        .campaign_stats(campaign_id)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let final_status = paused_reason.unwrap_or({
        if stats.sent == 0 && stats.failed > 0 {
            CampaignStatus::Failed
        } else {
            CampaignStatus::Completed
        }
    });
    db.update_campaign_status(campaign_id, final_status)
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    on_progress(&stats, final_status);

    Ok(CampaignRunSummary {
        final_status,
        stats,
        attempted_in_run,
        sent_in_run,
        retried_in_run,
        failed_in_run,
        simulated_elapsed_ms: now_ms - start_ms,
        circuit_breaks: scheduler.circuit_breaks(),
    })
}

async fn sleep_or_advance(
    now_ms: &mut i64,
    wait_ms: u64,
    clock: ClockMode,
    cancel: &AtomicBool,
) -> bool {
    match clock {
        ClockMode::SimulatedInstant { .. } => {
            *now_ms += wait_ms as i64;
            !cancel.load(Ordering::Relaxed)
        }
        ClockMode::RealTime => {
            let mut remaining = wait_ms;
            while remaining > 0 {
                if cancel.load(Ordering::Relaxed) {
                    return false;
                }
                let slice = remaining.min(CANCEL_POLL_SLICE_MS);
                tokio::time::sleep(Duration::from_millis(slice)).await;
                remaining -= slice;
            }
            *now_ms = Utc::now().timestamp_millis();
            !cancel.load(Ordering::Relaxed)
        }
    }
}

fn load_attachments(paths: &[String]) -> Vec<DraftAttachment> {
    let mut out = Vec::new();
    for raw in paths {
        let p = Path::new(raw);
        let Ok(meta) = std::fs::metadata(p) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_CAMPAIGN_ATTACHMENT_BYTES {
            continue;
        }
        let Ok(data) = std::fs::read(p) else {
            continue;
        };
        let filename = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "attachment.bin".into());
        out.push(DraftAttachment {
            filename,
            content_type: "application/octet-stream".into(),
            data,
        });
    }
    out
}
