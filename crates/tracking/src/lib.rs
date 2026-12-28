pub mod dsn;
pub mod filter;
pub mod rewrite;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use thiserror::Error;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Error)]
pub enum TrackingError {
    #[error("invalid tracking token format")]
    InvalidFormat,
    #[error("tracking token signature mismatch")]
    BadSignature,
    #[error("invalid tracking token payload")]
    InvalidPayload,
    #[error("invalid url scheme for click tracking: {0}")]
    UnsafeUrl(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackEventKind {
    Sent,
    Opened,
    Clicked,
    Replied,
    Bounced,
}

impl TrackEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Opened => "opened",
            Self::Clicked => "clicked",
            Self::Replied => "replied",
            Self::Bounced => "bounced",
        }
    }

    pub fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "sent" => Some(Self::Sent),
            "opened" => Some(Self::Opened),
            "clicked" => Some(Self::Clicked),
            "replied" => Some(Self::Replied),
            "bounced" => Some(Self::Bounced),
            _ => None,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Sent => "邮件已发出",
            Self::Opened => "打开邮件",
            Self::Clicked => "点击链接",
            Self::Replied => "收到回复",
            Self::Bounced => "收到退信",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackEvent {
    pub id: String,
    pub track_id: String,
    pub kind: TrackEventKind,
    pub occurred_at: i64,
    pub ip: Option<String>,
    pub location: Option<String>,
    pub user_agent: Option<String>,
    pub detail: Option<String>,
    pub is_privacy_proxy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerConfig {
    pub enabled: bool,
    pub base_url: String,
    pub api_token: String,
    pub signing_secret: String,
    pub self_open_grace_secs: i64,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: String::new(),
            api_token: String::new(),
            signing_secret: String::new(),
            self_open_grace_secs: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterTrackRequest {
    pub track_id: String,
    pub sent_at: i64,
    pub recipient_email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullEventsResponse {
    pub events: Vec<TrackEvent>,
    pub next_cursor: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ClickPayload {
    tid: String,
    url: String,
}

#[derive(Debug, Clone)]
pub struct TokenSigner {
    secret: Vec<u8>,
}

impl TokenSigner {
    pub fn new(secret: impl Into<Vec<u8>>) -> Self {
        Self {
            secret: secret.into(),
        }
    }

    pub fn sign_open_token(&self, track_id: &str) -> String {
        self.sign_payload(b"o:", track_id.as_bytes())
    }

    pub fn verify_open_token(&self, token: &str) -> Result<String, TrackingError> {
        let payload = self.verify_payload(b"o:", token)?;
        String::from_utf8(payload).map_err(|_| TrackingError::InvalidPayload)
    }

    pub fn sign_click_token(
        &self,
        track_id: &str,
        target_url: &str,
    ) -> Result<String, TrackingError> {
        if self.secret.is_empty() {
            return Err(TrackingError::BadSignature);
        }
        validate_redirect_url(target_url)?;
        let bytes = serde_json::to_vec(&ClickPayload {
            tid: track_id.to_owned(),
            url: target_url.to_owned(),
        })
        .map_err(|_| TrackingError::InvalidPayload)?;
        Ok(self.sign_payload(b"c:", &bytes))
    }

    pub fn verify_click_token(&self, token: &str) -> Result<(String, String), TrackingError> {
        let payload = self.verify_payload(b"c:", token)?;
        let decoded: ClickPayload =
            serde_json::from_slice(&payload).map_err(|_| TrackingError::InvalidPayload)?;
        validate_redirect_url(&decoded.url)?;
        Ok((decoded.tid, decoded.url))
    }

    fn sign_payload(&self, domain: &[u8], payload: &[u8]) -> String {
        let mut mac =
            HmacSha256::new_from_slice(&self.secret).expect("HMAC accepts keys of any length");
        mac.update(domain);
        mac.update(payload);
        let sig = mac.finalize().into_bytes();
        format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(payload),
            URL_SAFE_NO_PAD.encode(sig)
        )
    }

    fn verify_payload(&self, domain: &[u8], token: &str) -> Result<Vec<u8>, TrackingError> {
        if self.secret.is_empty() {
            return Err(TrackingError::BadSignature);
        }
        let (encoded_payload, encoded_sig) =
            token.split_once('.').ok_or(TrackingError::InvalidFormat)?;
        let payload = URL_SAFE_NO_PAD
            .decode(encoded_payload)
            .map_err(|_| TrackingError::InvalidFormat)?;
        let sig = URL_SAFE_NO_PAD
            .decode(encoded_sig)
            .map_err(|_| TrackingError::InvalidFormat)?;
        let mut mac =
            HmacSha256::new_from_slice(&self.secret).expect("HMAC accepts keys of any length");
        mac.update(domain);
        mac.update(&payload);
        mac.verify_slice(&sig)
            .map_err(|_| TrackingError::BadSignature)?;
        Ok(payload)
    }
}

fn validate_redirect_url(url: &str) -> Result<(), TrackingError> {
    let trimmed = url.trim();
    if trimmed.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(TrackingError::UnsafeUrl(trimmed.to_owned()));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(())
    } else {
        Err(TrackingError::UnsafeUrl(trimmed.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_token_roundtrip_and_tamper_rejected() {
        let signer = TokenSigner::new(b"test-secret-key".to_vec());
        let token = signer.sign_open_token("trk-001");
        assert_eq!(signer.verify_open_token(&token).unwrap(), "trk-001");

        let (payload, sig) = token.split_once('.').unwrap();
        let forged_payload = URL_SAFE_NO_PAD.encode(b"trk-002");
        let forged = format!("{forged_payload}.{sig}");
        assert!(matches!(
            signer.verify_open_token(&forged),
            Err(TrackingError::BadSignature)
        ));

        let mut bad_sig = sig.as_bytes().to_vec();
        bad_sig[0] = if bad_sig[0] == b'A' { b'B' } else { b'A' };
        let bad = format!("{payload}.{}", String::from_utf8(bad_sig).unwrap());
        assert!(matches!(
            signer.verify_open_token(&bad),
            Err(TrackingError::BadSignature)
        ));
    }

    #[test]
    fn click_token_roundtrip_and_rejects_unsafe_schemes() {
        let signer = TokenSigner::new(b"click-secret".to_vec());
        let token = signer
            .sign_click_token("trk-42", "https://example.com/catalog?p=1")
            .unwrap();
        let (tid, url) = signer.verify_click_token(&token).unwrap();
        assert_eq!(tid, "trk-42");
        assert_eq!(url, "https://example.com/catalog?p=1");

        assert!(matches!(
            signer.sign_click_token("trk-42", "javascript:alert(1)"),
            Err(TrackingError::UnsafeUrl(_))
        ));
        assert!(matches!(
            signer.sign_click_token("trk-42", "data:text/html,<script>"),
            Err(TrackingError::UnsafeUrl(_))
        ));
        assert!(matches!(
            signer.sign_click_token("trk-42", "https://example.com/\r\nX-Inject: 1"),
            Err(TrackingError::UnsafeUrl(_))
        ));
        assert!(
            signer
                .sign_click_token("trk-42", "HTTPS://example.com/a")
                .is_ok()
        );
        // Open token cannot be replayed as a click token (domain separation).
        let open_tok = signer.sign_open_token("trk-42");
        assert!(signer.verify_click_token(&open_tok).is_err());
    }
}
