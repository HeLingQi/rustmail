use crate::tls::IO_TIMEOUT;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::{Duration, Instant, timeout};
use uuid::Uuid;

use crate::ProtoError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthEndpoint {
    pub provider: &'static str,
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub scopes: &'static [&'static str],
}

pub const GMAIL_OAUTH: OAuthEndpoint = OAuthEndpoint {
    provider: "gmail",
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    scopes: &["https://mail.google.com/"],
};

pub const OUTLOOK_OAUTH: OAuthEndpoint = OAuthEndpoint {
    provider: "outlook",
    auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scopes: &[
        "openid",
        "email",
        "offline_access",
        "https://outlook.office.com/IMAP.AccessAsUser.All",
        "https://outlook.office.com/SMTP.Send",
    ],
};

pub fn endpoint_for_provider(provider: &str) -> Option<&'static OAuthEndpoint> {
    match provider.to_ascii_lowercase().as_str() {
        "gmail" => Some(&GMAIL_OAUTH),
        "outlook" => Some(&OUTLOOK_OAUTH),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<i64>,
    pub token_type: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub id_token: Option<String>,
}

/// Best-effort extraction of account email claim from an OIDC JWT `id_token` returned by the token endpoint over TLS.
pub fn extract_id_token_email(id_token: &str) -> Option<String> {
    let payload_b64 = id_token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
        .ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    for key in ["preferred_username", "email", "upn"] {
        if let Some(s) = val
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| s.contains('@') && !s.is_empty())
        {
            return Some(s.chars().take(254).collect());
        }
    }
    None
}

pub fn generate_pkce_pair() -> PkcePair {
    let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    let state = Uuid::new_v4().simple().to_string();
    PkcePair {
        verifier,
        challenge,
        state,
    }
}

pub fn build_authorize_url(
    endpoint: &OAuthEndpoint,
    client_id: &str,
    redirect_uri: &str,
    pkce: &PkcePair,
) -> String {
    build_authorize_url_with_hint(endpoint, client_id, redirect_uri, pkce, None)
}

pub fn build_authorize_url_with_hint(
    endpoint: &OAuthEndpoint,
    client_id: &str,
    redirect_uri: &str,
    pkce: &PkcePair,
    login_hint: Option<&str>,
) -> String {
    let scope = endpoint.scopes.join(" ");
    let mut params = vec![
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", scope.as_str()),
        ("code_challenge", pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("state", pkce.state.as_str()),
    ];
    if endpoint.provider == "outlook" {
        params.push(("prompt", "select_account"));
    } else {
        params.push(("access_type", "offline"));
        params.push(("prompt", "consent"));
    }
    if let Some(hint) = login_hint.map(str::trim).filter(|s| !s.is_empty()) {
        params.push(("login_hint", hint));
    }
    let query = params
        .iter()
        .map(|(k, v)| format!("{k}={}", pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{query}", endpoint.auth_url)
}

/// Waits for a single loopback OAuth2 redirect and validates CSRF `state`.
pub async fn await_loopback_callback(
    listener: &TcpListener,
    expected_state: &str,
    wait_timeout: Duration,
) -> Result<String, ProtoError> {
    let deadline = Instant::now() + wait_timeout;
    let (mut reader, query) = loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(ProtoError::Auth("OAuth2 callback timeout".into()));
        }
        let remaining = deadline - now;
        let (stream, _) = timeout(remaining, listener.accept())
            .await
            .map_err(|_| ProtoError::Auth("OAuth2 callback timeout".into()))?
            .map_err(|e| ProtoError::Connection(e.to_string()))?;

        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        let line_wait = remaining.min(Duration::from_secs(5));
        const MAX_REQUEST_LINE_BYTES: u64 = 8192;
        match timeout(
            line_wait,
            (&mut reader)
                .take(MAX_REQUEST_LINE_BYTES)
                .read_line(&mut request_line),
        )
        .await
        {
            Ok(Ok(n)) if n > 0 => {
                if n as u64 >= MAX_REQUEST_LINE_BYTES && !request_line.ends_with('\n') {
                    let _ = reader
                        .get_mut()
                        .write_all(
                            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                    continue;
                }
            }
            _ => continue,
        }
        let target = request_line.split_whitespace().nth(1).unwrap_or("");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        // Ignore browser noise such as /favicon.ico or bare speculative probes.
        if path == "/favicon.ico" || (path != "/oauth/callback" && query.is_empty()) {
            let _ = reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            continue;
        }
        break (reader, query.to_owned());
    };
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(pct_decode(v)),
                "state" => state = Some(pct_decode(v)),
                "error" => error = Some(pct_decode(v)),
                _ => {}
            }
        }
    }

    let ok_html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n<!doctype html><meta charset=utf-8><h3>授权完成</h3><p>您可以关闭此页面并返回 RustMail。</p>";
    let err_html = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n<!doctype html><meta charset=utf-8><h3>授权校验失败</h3><p>请回到 RustMail 重新发起登录。</p>";

    if !state
        .as_deref()
        .is_some_and(|s| constant_time_eq(s.as_bytes(), expected_state.as_bytes()))
    {
        let _ = reader.get_mut().write_all(err_html.as_bytes()).await;
        return Err(ProtoError::Auth(
            "OAuth2 state mismatch (possible CSRF)".into(),
        ));
    }
    if let Some(err) = error {
        let _ = reader.get_mut().write_all(err_html.as_bytes()).await;
        return Err(ProtoError::Auth(format!("OAuth2 provider error: {err}")));
    }
    let Some(code) = code.filter(|c| !c.is_empty()) else {
        let _ = reader.get_mut().write_all(err_html.as_bytes()).await;
        return Err(ProtoError::Auth(
            "OAuth2 callback missing authorization code".into(),
        ));
    };
    let _ = reader.get_mut().write_all(ok_html.as_bytes()).await;
    Ok(code)
}

pub async fn exchange_code(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<OAuthTokenResponse, ProtoError> {
    exchange_code_with_scope(
        token_url,
        client_id,
        client_secret,
        code,
        redirect_uri,
        code_verifier,
        None,
    )
    .await
}

async fn build_oauth_http_client(url: &str) -> Result<reqwest::Client, ProtoError> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(IO_TIMEOUT);
    if let Some((host, addrs)) = crate::tls::resolve_http_addrs_ipv4_first(url).await {
        builder = builder.resolve_to_addrs(&host, &addrs);
    }
    builder
        .build()
        .map_err(|e| ProtoError::Connection(format!("oauth http client: {e}")))
}

pub async fn exchange_code_with_scope(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
    scope: Option<&str>,
) -> Result<OAuthTokenResponse, ProtoError> {
    let client = build_oauth_http_client(token_url).await?;
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
    ];
    if let Some(sc) = scope.map(str::trim).filter(|s| !s.is_empty()) {
        form.push(("scope", sc));
    }
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    let resp = client
        .post(token_url)
        .form(&form)
        .send()
        .await
        .map_err(|e| ProtoError::Connection(format!("oauth token request: {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(512)
            .collect();
        return Err(ProtoError::Auth(format!(
            "oauth exchange failed ({status}): {body}"
        )));
    }
    resp.json::<OAuthTokenResponse>()
        .await
        .map_err(|e| ProtoError::Protocol(format!("oauth token json: {e}")))
}

pub async fn refresh_access_token(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
) -> Result<OAuthTokenResponse, ProtoError> {
    let client = build_oauth_http_client(token_url).await?;
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token),
    ];
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    let resp = client
        .post(token_url)
        .form(&form)
        .send()
        .await
        .map_err(|e| ProtoError::Connection(format!("oauth refresh request: {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(512)
            .collect();
        return Err(ProtoError::Auth(format!(
            "oauth refresh failed ({status}): {body}"
        )));
    }
    resp.json::<OAuthTokenResponse>()
        .await
        .map_err(|e| ProtoError::Protocol(format!("oauth refresh json: {e}")))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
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

fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn callback_ignores_favicon_and_accepts_oauth_redirect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut s1 = tokio::net::TcpStream::connect(addr).await.unwrap();
            s1.write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
            let mut r1 = String::new();
            let _ = s1.read_to_string(&mut r1).await;
            assert!(r1.starts_with("HTTP/1.1 404"));

            let mut s2 = tokio::net::TcpStream::connect(addr).await.unwrap();
            s2.write_all(
                b"GET /oauth/callback?code=abc123&state=st-ok HTTP/1.1\r\nHost: localhost\r\n\r\n",
            )
            .await
            .unwrap();
            let mut r2 = String::new();
            let _ = s2.read_to_string(&mut r2).await;
            assert!(r2.starts_with("HTTP/1.1 200"));
        });
        let code = await_loopback_callback(&listener, "st-ok", Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(code, "abc123");
        task.await.unwrap();
    }

    #[test]
    fn extract_id_token_email_reads_preferred_username_or_email() {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"none"}"#);
        let p1 = URL_SAFE_NO_PAD.encode(r#"{"preferred_username":"main@live.com"}"#);
        assert_eq!(
            extract_id_token_email(&format!("{header}.{p1}.sig")).as_deref(),
            Some("main@live.com")
        );
        let p2 = URL_SAFE_NO_PAD.encode(r#"{"email":"alt@outlook.com"}"#);
        assert_eq!(
            extract_id_token_email(&format!("{header}.{p2}.sig")).as_deref(),
            Some("alt@outlook.com")
        );
        assert_eq!(extract_id_token_email("not-a-jwt"), None);
    }

    #[test]
    fn outlook_authorize_url_uses_select_account_login_hint_and_oidc_scopes() {
        let pkce = generate_pkce_pair();
        let url = build_authorize_url_with_hint(
            &OUTLOOK_OAUTH,
            "cid-ms",
            "https://mail.example.com/api/oauth/callback",
            &pkce,
            Some("vicsh@live.com"),
        );
        assert!(url.contains("prompt=select_account"));
        assert!(!url.contains("access_type=offline"));
        assert!(url.contains("login_hint=vicsh%40live.com"));
        assert!(url.contains("openid"));
        assert!(url.contains("email"));
        assert!(url.contains("IMAP.AccessAsUser.All"));
    }
}
