#![forbid(unsafe_code)]

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD};
use reqwest::redirect::Policy;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::OAuthConnectConfig;

#[derive(Debug, Clone)]
pub struct PkceS256 {
    pub verifier: String,
    pub challenge: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectTokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub expires_in: Option<i64>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct IntrospectResponse {
    active: bool,
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    aud: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenUserEnvelope {
    code: i64,
    data: Option<ConnectUserProfile>,
    #[serde(default)]
    msg: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectUserProfile {
    pub uid: u64,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "screenName", default)]
    pub screen_name: String,
    #[serde(default)]
    pub mail: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
}

#[derive(Clone)]
pub struct ConnectClient {
    http: reqwest::Client,
}

impl ConnectClient {
    pub fn new() -> Result<Self, String> {
        let http = reqwest::Client::builder()
            // Disable automatic redirects to avoid leaking Basic Auth or tokens.
            .redirect(Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| format!("init connect http client: {e}"))?;
        Ok(Self { http })
    }

    fn basic_auth(cfg: &OAuthConnectConfig) -> String {
        let raw = format!("{}:{}", cfg.client_id, cfg.client_secret);
        format!("Basic {}", BASE64.encode(raw.as_bytes()))
    }

    pub async fn exchange_code(
        &self,
        cfg: &OAuthConnectConfig,
        code: &str,
        code_verifier: &str,
    ) -> Result<ConnectTokenResponse, String> {
        let url = format!("{}/oauth/token", cfg.issuer.trim_end_matches('/'));
        let resp = self
            .http
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, Self::basic_auth(cfg))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", cfg.redirect_uri.as_str()),
                ("code_verifier", code_verifier),
            ])
            .send()
            .await
            .map_err(|e| format!("oauth token request failed: {e}"))?;
        if !resp.status().is_success() {
            let st = resp.status();
            let body: String = resp
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(256)
                .collect();
            return Err(format!("oauth token exchange failed ({st}): {body}"));
        }
        let tok: ConnectTokenResponse = resp
            .json()
            .await
            .map_err(|e| format!("invalid oauth token response: {e}"))?;
        if tok.access_token.trim().is_empty() {
            return Err("oauth token response missing access_token".into());
        }
        Ok(tok)
    }

    pub async fn introspect_token(
        &self,
        cfg: &OAuthConnectConfig,
        access_token: &str,
    ) -> Result<(String, u64), String> {
        let url = format!("{}/oauth/introspect", cfg.issuer.trim_end_matches('/'));
        let resp = self
            .http
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, Self::basic_auth(cfg))
            .form(&[("token", access_token), ("token_type_hint", "access_token")])
            .send()
            .await
            .map_err(|e| format!("oauth introspect failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("oauth introspect rejected ({})", resp.status()));
        }
        let info: IntrospectResponse = resp
            .json()
            .await
            .map_err(|e| format!("invalid introspect json: {e}"))?;
        if !info.active {
            return Err("oauth token is not active".into());
        }
        let aud_ok = match info.aud.as_ref() {
            Some(serde_json::Value::String(s)) => s == &cfg.client_id,
            Some(serde_json::Value::Array(arr)) => arr
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s == cfg.client_id)),
            _ => false,
        };
        if !aud_ok {
            return Err("oauth token audience mismatch".into());
        }
        let sub = info
            .sub
            .as_deref()
            .map(str::trim)
            .ok_or_else(|| "oauth token missing sub".to_owned())?;
        let uid = parse_connect_sub(sub)?;
        Ok((sub.to_owned(), uid))
    }

    pub async fn fetch_user_profile(
        &self,
        cfg: &OAuthConnectConfig,
        uid: u64,
    ) -> Result<ConnectUserProfile, String> {
        let url = format!(
            "{}/api/v1/open/users/{uid}",
            cfg.issuer.trim_end_matches('/')
        );
        let resp = self
            .http
            .get(&url)
            .header(reqwest::header::AUTHORIZATION, Self::basic_auth(cfg))
            .send()
            .await
            .map_err(|e| format!("fetch connect user failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("fetch connect user rejected ({})", resp.status()));
        }
        let env: OpenUserEnvelope = resp
            .json()
            .await
            .map_err(|e| format!("invalid connect user envelope: {e}"))?;
        if env.code != 200 {
            return Err(format!(
                "connect user api error ({}): {}",
                env.code, env.msg
            ));
        }
        let profile = env
            .data
            .ok_or_else(|| "connect user response missing data".to_owned())?;
        if profile.uid != uid {
            return Err("connect user uid mismatch".into());
        }
        Ok(profile)
    }

    pub async fn revoke_token(&self, cfg: &OAuthConnectConfig, token: &str) {
        let url = format!("{}/oauth/revoke", cfg.issuer.trim_end_matches('/'));
        let _ = self
            .http
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, Self::basic_auth(cfg))
            .form(&[("token", token)])
            .send()
            .await;
    }
}

pub fn parse_connect_sub(sub: &str) -> Result<u64, String> {
    let digits = sub
        .strip_prefix("user:")
        .ok_or_else(|| "oauth sub must start with 'user:'".to_owned())?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("oauth sub uid must be positive integer".into());
    }
    let uid: u64 = digits
        .parse()
        .map_err(|_| "oauth sub uid overflow".to_owned())?;
    if uid == 0 {
        return Err("oauth sub uid must be positive".into());
    }
    Ok(uid)
}

pub fn generate_pkce_s256() -> Result<PkceS256, String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| format!("rng failed: {e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(raw);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok(PkceS256 {
        verifier,
        challenge,
    })
}

pub fn build_authorize_url(cfg: &OAuthConnectConfig, state: &str, code_challenge: &str) -> String {
    let issuer = cfg.issuer.trim_end_matches('/');
    let params = [
        ("response_type", "code"),
        ("client_id", cfg.client_id.as_str()),
        ("redirect_uri", cfg.redirect_uri.as_str()),
        ("scope", cfg.scope.as_str()),
        ("state", state),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
    ];
    let query = params
        .iter()
        .map(|(k, v)| format!("{k}={}", pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{issuer}/oauth/authorize?{query}")
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_is_43_chars_and_sub_parsing_strict() {
        let p = generate_pkce_s256().unwrap();
        assert_eq!(p.verifier.len(), 43);
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(p.verifier.as_bytes()));
        assert_eq!(p.challenge, expected);

        assert_eq!(parse_connect_sub("user:42").unwrap(), 42);
        assert!(parse_connect_sub("user:0").is_err());
        assert!(parse_connect_sub("user:-1").is_err());
        assert!(parse_connect_sub("admin:42").is_err());
        assert!(parse_connect_sub("42").is_err());
    }
}
