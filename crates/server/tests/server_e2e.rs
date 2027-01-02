#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD};
use rustmail_core::db::MailDb;
use rustmail_core::model::{UserRecord, UserRole};
use rustmail_core::storage::AppPaths;
use rustmail_core::vault::MasterKey;
use rustmail_server::auth::OAUTH_NONCE_COOKIE_NAME;
use rustmail_server::build_app;
use rustmail_server::config::{EXAMPLE_CONFIG_YAML, ServerConfig};
use rustmail_server::oauth_connect::ConnectClient;
use rustmail_server::rate_limit::LoginRateLimiter;
use rustmail_server::state::{AppState, ServerEvent};
use rustmail_tracking::TokenSigner;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tower::ServiceExt;
use uuid::Uuid;

const MOCK_CLIENT_ID: &str = "app_test_connect";
const MOCK_CLIENT_SECRET: &str = "mock-connect-secret-value";
const MOCK_REDIRECT_URI: &str = "http://localhost:8080/api/v1/auth/oauth/callback";

#[derive(Clone)]
struct MockUser {
    uid: u64,
    name: String,
    screen_name: String,
    mail: String,
    role: String,
}

#[derive(Clone)]
struct MockAuthCode {
    uid: u64,
    code_challenge: String,
    redirect_uri: String,
}

struct MockConnectState {
    users: Mutex<HashMap<u64, MockUser>>,
    codes: Mutex<HashMap<String, MockAuthCode>>,
    tokens: Mutex<HashMap<String, u64>>,
    revoked_tokens: Mutex<Vec<String>>,
    auth_me_called: AtomicBool,
}

struct MockConnectServer {
    issuer: String,
    state: Arc<MockConnectState>,
    handle: JoinHandle<()>,
}

impl MockConnectServer {
    async fn start() -> Self {
        let state = Arc::new(MockConnectState {
            users: Mutex::new(HashMap::new()),
            codes: Mutex::new(HashMap::new()),
            tokens: Mutex::new(HashMap::new()),
            revoked_tokens: Mutex::new(Vec::new()),
            auth_me_called: AtomicBool::new(false),
        });
        let app = Router::new()
            .route("/oauth/token", post(mock_token))
            .route("/oauth/introspect", post(mock_introspect))
            .route("/api/v1/open/users/{uid}", get(mock_open_user))
            .route("/oauth/revoke", post(mock_revoke))
            .route("/api/v1/auth/me", get(mock_forbidden_auth_me))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            issuer: format!("http://{addr}"),
            state,
            handle,
        }
    }

    fn set_user(&self, user: MockUser) {
        self.state.users.lock().unwrap().insert(user.uid, user);
    }

    fn issue_code(&self, uid: u64, code_challenge: String, redirect_uri: String) -> String {
        let code = format!("code_{}", Uuid::new_v4().simple());
        self.state.codes.lock().unwrap().insert(
            code.clone(),
            MockAuthCode {
                uid,
                code_challenge,
                redirect_uri,
            },
        );
        code
    }
}

impl Drop for MockConnectServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn check_mock_basic(headers: &HeaderMap) -> bool {
    let expected = format!(
        "Basic {}",
        BASE64.encode(format!("{MOCK_CLIENT_ID}:{MOCK_CLIENT_SECRET}").as_bytes())
    );
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == expected)
}

async fn mock_token(
    State(st): State<Arc<MockConnectState>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !check_mock_basic(&headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid_client" })),
        )
            .into_response();
    }
    if form.get("grant_type").map(String::as_str) != Some("authorization_code") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unsupported_grant_type" })),
        )
            .into_response();
    }
    let Some(code) = form.get("code") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing_code" })),
        )
            .into_response();
    };
    let Some(record) = st.codes.lock().unwrap().remove(code) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant" })),
        )
            .into_response();
    };
    if form.get("redirect_uri").map(String::as_str) != Some(record.redirect_uri.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "redirect_uri_mismatch" })),
        )
            .into_response();
    }
    let Some(verifier) = form.get("code_verifier") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing_verifier" })),
        )
            .into_response();
    };
    let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if computed != record.code_challenge {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_pkce" })),
        )
            .into_response();
    }
    let tok = format!("at_{}_{}", record.uid, Uuid::new_v4().simple());
    st.tokens.lock().unwrap().insert(tok.clone(), record.uid);
    (
        StatusCode::OK,
        Json(json!({
            "access_token": tok,
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": format!("rt_{}", Uuid::new_v4().simple()),
            "scope": "user.read"
        })),
    )
        .into_response()
}

async fn mock_introspect(
    State(st): State<Arc<MockConnectState>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !check_mock_basic(&headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid_client" })),
        )
            .into_response();
    }
    if form.get("token_type_hint").map(String::as_str) != Some("access_token") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_hint" })),
        )
            .into_response();
    }
    let uid = form
        .get("token")
        .and_then(|t| st.tokens.lock().unwrap().get(t).copied());
    match uid {
        Some(uid) => (
            StatusCode::OK,
            Json(json!({
                "active": true,
                "sub": format!("user:{uid}"),
                "aud": MOCK_CLIENT_ID,
            })),
        )
            .into_response(),
        None => (StatusCode::OK, Json(json!({ "active": false }))).into_response(),
    }
}

async fn mock_open_user(
    State(st): State<Arc<MockConnectState>>,
    headers: HeaderMap,
    Path(uid): Path<u64>,
) -> Response {
    if !check_mock_basic(&headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": 401, "msg": "unauthorized" })),
        )
            .into_response();
    }
    let user = st.users.lock().unwrap().get(&uid).cloned();
    match user {
        Some(u) => (
            StatusCode::OK,
            Json(json!({
                "code": 200,
                "data": {
                    "uid": u.uid,
                    "name": u.name,
                    "screenName": u.screen_name,
                    "mail": u.mail,
                    "role": u.role,
                },
                "msg": "OK"
            })),
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "code": 404, "data": null, "msg": "not found" })),
        )
            .into_response(),
    }
}

async fn mock_revoke(
    State(st): State<Arc<MockConnectState>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !check_mock_basic(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(tok) = form.get("token") {
        st.revoked_tokens.lock().unwrap().push(tok.clone());
        st.tokens.lock().unwrap().remove(tok);
    }
    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

async fn mock_forbidden_auth_me(State(st): State<Arc<MockConnectState>>) -> Response {
    st.auth_me_called.store(true, Ordering::SeqCst);
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "oauth2_forbidden" })),
    )
        .into_response()
}

fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(url: &str) -> HashMap<String, String> {
    let Some((_, q)) = url.split_once('?') else {
        return HashMap::new();
    };
    q.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (pct_decode(k), pct_decode(v)))
        .collect()
}

struct TestHarness {
    dir: std::path::PathBuf,
    state: Arc<AppState>,
    app: Router,
    tracking_secret: String,
    mock: MockConnectServer,
}

impl TestHarness {
    async fn new(seed_demo: bool, cookie_secure: bool, limiter_max: usize) -> Self {
        Self::new_with_admin_uids(seed_demo, cookie_secure, limiter_max, Vec::new()).await
    }

    async fn new_with_admin_uids(
        seed_demo: bool,
        cookie_secure: bool,
        limiter_max: usize,
        admin_uids: Vec<u64>,
    ) -> Self {
        let mock = MockConnectServer::start().await;
        let dir = std::env::temp_dir().join(format!("rustmail-srv-e2e-{}", Uuid::new_v4()));
        let paths = AppPaths::from_data_dir(&dir).unwrap();
        let tracking_secret = "test-tracking-hmac-secret".to_owned();
        {
            let mut db = MailDb::open(&paths.db_path).unwrap();
            if seed_demo {
                db.seed_demo_data().unwrap();
            }
        }
        let mut cfg = ServerConfig::default();
        cfg.server.public_base_url = "http://localhost:8080".into();
        cfg.storage.data_dir = dir.clone();
        cfg.tracking.enabled = true;
        cfg.tracking.self_open_grace_secs = 0;
        cfg.auth.oauth.issuer = mock.issuer.clone();
        cfg.auth.oauth.client_id = MOCK_CLIENT_ID.into();
        cfg.auth.oauth.client_secret = MOCK_CLIENT_SECRET.into();
        cfg.auth.oauth.redirect_uri = MOCK_REDIRECT_URI.into();
        cfg.auth.oauth.scope = "user.read".into();
        cfg.auth.oauth.admin_uids = admin_uids;

        let (events_tx, _) = broadcast::channel(64);
        rustmail_proto::tls::set_allow_private_hosts(true);
        let state = Arc::new(AppState {
            config: cfg,
            paths,
            master_key: std::sync::RwLock::new(MasterKey::from_bytes([0x42u8; 32])),
            restore_lock: Mutex::new(()),
            cookie_secure,
            connect_client: ConnectClient::new().unwrap(),
            connect_flows: Mutex::new(HashMap::new()),
            connect_tickets: Mutex::new(HashMap::new()),
            events_tx,
            login_limiter: LoginRateLimiter::new(Duration::from_secs(900), limiter_max),
            campaign_cancels: Mutex::new(HashMap::new()),
            in_flight_syncs: Mutex::new(std::collections::HashSet::new()),
            oauth_flows: Mutex::new(HashMap::new()),
            oauth_results: Mutex::new(HashMap::new()),
            oauth_statuses: Mutex::new(HashMap::new()),
            sync_interval_secs: AtomicU64::new(300),
            tracking_enabled: std::sync::atomic::AtomicBool::new(true),
            tracking_secret: Mutex::new(tracking_secret.clone()),
            demo_mode: seed_demo,
        });
        let app = build_app(state.clone());
        Self {
            dir,
            state,
            app,
            tracking_secret,
            mock,
        }
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = to_bytes(resp.into_body(), 16 * 1024 * 1024).await.unwrap();
        (status, headers, body.to_vec())
    }

    async fn json_req(
        &self,
        method: Method,
        uri: &str,
        cookie: Option<&str>,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        if let Some(t) = csrf {
            builder = builder.header("x-csrf-token", t);
        }
        let req = match body {
            Some(v) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let (status, headers, bytes) = self.send(req).await;
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, headers, json)
    }

    fn extract_cookie_header(headers: &HeaderMap) -> String {
        let set_cookie = headers
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("missing Set-Cookie");
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Lax"));
        set_cookie.to_owned()
    }

    fn cookie_pair(set_cookie: &str) -> String {
        set_cookie.split(';').next().unwrap().to_owned()
    }

    async fn start_oauth(&self) -> (String, String, HashMap<String, String>) {
        let (st, hdrs, body) = self
            .json_req(Method::POST, "/api/v1/auth/oauth/start", None, None, None)
            .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(hdrs.get(header::CACHE_CONTROL).unwrap(), "no-store");
        let set_cookie = Self::extract_cookie_header(&hdrs);
        let auth_url = body["authorize_url"].as_str().unwrap().to_owned();
        let params = parse_query(&auth_url);
        (set_cookie, auth_url, params)
    }

    async fn login_via_connect(&self, uid: u64) -> (String, String, Value) {
        let (set_cookie, _, params) = self.start_oauth().await;
        let nonce_pair = Self::cookie_pair(&set_cookie);
        let state_val = params["state"].clone();
        let challenge = params["code_challenge"].clone();
        let redirect_uri = params["redirect_uri"].clone();
        let code = self.mock.issue_code(uid, challenge, redirect_uri);

        let (st, hdrs, _) = self
            .send(
                Request::builder()
                    .uri(format!(
                        "/api/v1/auth/oauth/callback?code={code}&state={state_val}"
                    ))
                    .header(header::COOKIE, &nonce_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(st, StatusCode::FOUND);
        let ticket_nonce_pair = Self::cookie_pair(&Self::extract_cookie_header(&hdrs));
        let loc = hdrs.get(header::LOCATION).unwrap().to_str().unwrap();
        let ticket = loc
            .strip_prefix("/#oauth_ticket=")
            .expect("expected /#oauth_ticket= redirect");

        let (st, hdrs, body) = self
            .json_req(
                Method::POST,
                "/api/v1/auth/oauth/exchange",
                Some(&ticket_nonce_pair),
                None,
                Some(json!({ "ticket": ticket })),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        let sess_cookie = Self::cookie_pair(&Self::extract_cookie_header(&hdrs));
        let csrf = body["csrf_token"].as_str().unwrap().to_owned();
        (sess_cookie, csrf, body["user"].clone())
    }
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn parses_example_yaml_config() {
    let mut cfg: ServerConfig = serde_saphyr::from_str(EXAMPLE_CONFIG_YAML).unwrap();
    assert_eq!(cfg.server.bind_addr, "0.0.0.0:8080");
    assert!(cfg.tracking.enabled);
    assert!(!cfg.mcp.enabled);
    assert!(cfg.validate_base().is_ok());
    assert!(cfg.validate_oauth().is_err());

    cfg.auth.oauth.client_id = MOCK_CLIENT_ID.into();
    cfg.auth.oauth.client_secret = MOCK_CLIENT_SECRET.into();
    cfg.auth.oauth.redirect_uri = MOCK_REDIRECT_URI.into();
    assert!(cfg.validate().is_ok());

    let mut bad = cfg;
    bad.mcp.enabled = true;
    bad.mcp.bearer_token.clear();
    assert!(bad.validate().is_err());
}

#[tokio::test]
async fn connect_oauth_security_legacy_404_and_logout_revoke() {
    let h = TestHarness::new(false, false, 10).await;
    h.mock.set_user(MockUser {
        uid: 1,
        name: "owner".into(),
        screen_name: "管理员".into(),
        mail: "owner@example.com".into(),
        role: "admin".into(),
    });

    // Embedded SPA & strict security headers.
    for path in ["/", "/mail"] {
        let (st, hdrs, bytes) = h
            .send(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await;
        assert_eq!(st, StatusCode::OK);
        assert!(String::from_utf8_lossy(&bytes).contains("RustMail"));
        assert_eq!(hdrs.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff");
        assert_eq!(hdrs.get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
        assert_eq!(hdrs.get(header::REFERRER_POLICY).unwrap(), "no-referrer");
        assert!(hdrs.get(header::CONTENT_SECURITY_POLICY).is_some());
    }

    let (st, hdrs, health) = h
        .json_req(Method::GET, "/api/healthz", None, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(health["status"], "ok");
    assert!(health["build_id"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(hdrs.get(header::CACHE_CONTROL).unwrap(), "no-store");

    let (st, _, boot_anon) = h
        .json_req(Method::GET, "/api/bootstrap", None, None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(boot_anon["authenticated"], false);

    // Legacy password auth routes removed (404); POST /api/users disabled (405).
    for legacy in ["/api/auth/login", "/api/auth/setup", "/api/auth/password"] {
        let (st, _, _) = h
            .json_req(Method::POST, legacy, None, None, Some(json!({})))
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "expected 404 on {legacy}");
    }
    let (st, _, _) = h
        .json_req(Method::POST, "/api/users", None, None, Some(json!({})))
        .await;
    assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);

    // OAuth start parameters & nonce cookie flags.
    let (set_cookie, auth_url, params) = h.start_oauth().await;
    assert!(auth_url.starts_with(&format!("{}/oauth/authorize?", h.mock.issuer)));
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["client_id"], MOCK_CLIENT_ID);
    assert_eq!(params["redirect_uri"], MOCK_REDIRECT_URI);
    assert_eq!(params["scope"], "user.read");
    assert_eq!(params["code_challenge_method"], "S256");
    assert!(set_cookie.starts_with(&format!("{OAUTH_NONCE_COOKIE_NAME}=")));
    assert!(set_cookie.contains("Path=/api/v1/auth/oauth"));
    assert!(set_cookie.contains("Max-Age=600"));

    // Callback rejects missing cookie, unknown state, wrong nonce, and replayed state.
    let assert_cleared_400 = |st: StatusCode, hdrs: &HeaderMap| {
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(hdrs.get(header::CACHE_CONTROL).unwrap(), "no-store");
        let sc = hdrs.get(header::SET_COOKIE).unwrap().to_str().unwrap();
        assert!(sc.starts_with(&format!("{OAUTH_NONCE_COOKIE_NAME}=")));
        assert!(sc.contains("Max-Age=0"));
    };
    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/oauth/callback?code=c1&state={}",
                    params["state"]
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_cleared_400(st, &hdrs);

    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri("/api/v1/auth/oauth/callback?code=c1&state=unknown")
                .header(header::COOKIE, TestHarness::cookie_pair(&set_cookie))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_cleared_400(st, &hdrs);

    // Wrong nonce consumes state; replaying same state with real nonce must also fail.
    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/oauth/callback?code=c1&state={}",
                    params["state"]
                ))
                .header(header::COOKIE, format!("{OAUTH_NONCE_COOKIE_NAME}=wrong"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_cleared_400(st, &hdrs);

    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/oauth/callback?code=c1&state={}",
                    params["state"]
                ))
                .header(header::COOKIE, TestHarness::cookie_pair(&set_cookie))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_cleared_400(st, &hdrs);

    // Valid callback returns 302 to /#oauth_ticket= without access_token in URL.
    let (sc2, _, p2) = h.start_oauth().await;
    let code = h
        .mock
        .issue_code(1, p2["code_challenge"].clone(), p2["redirect_uri"].clone());
    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/oauth/callback?code={code}&state={}",
                    p2["state"]
                ))
                .header(header::COOKIE, TestHarness::cookie_pair(&sc2))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::FOUND);
    assert_eq!(hdrs.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let ticket_nonce_cookie = TestHarness::cookie_pair(&TestHarness::extract_cookie_header(&hdrs));
    let loc = hdrs.get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(!loc.contains("access_token"));
    let ticket = loc.strip_prefix("/#oauth_ticket=").unwrap();

    // Ticket exchange succeeds once (with matching nonce cookie) and rejects replay.
    let (st, hdrs, ex) = h
        .json_req(
            Method::POST,
            "/api/v1/auth/oauth/exchange",
            Some(&ticket_nonce_cookie),
            None,
            Some(json!({ "ticket": ticket })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let set_cookies: Vec<&str> = hdrs
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    assert!(
        set_cookies
            .iter()
            .any(|c| c.contains("rustmail_oauth_nonce=") && c.contains("Max-Age=0"))
    );
    let session_cookie = TestHarness::cookie_pair(&TestHarness::extract_cookie_header(&hdrs));
    let csrf = ex["csrf_token"].as_str().unwrap().to_owned();

    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/v1/auth/oauth/exchange",
            None,
            None,
            Some(json!({ "ticket": ticket })),
        )
        .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Mutating request requires CSRF token.
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/tags",
            Some(&session_cookie),
            None,
            Some(json!({ "id": "", "name": "重要", "color": "#2563EB" })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/tags",
            Some(&session_cookie),
            Some(&csrf),
            Some(json!({ "id": "", "name": "重要", "color": "#2563EB" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Connect /api/v1/auth/me must never be called.
    assert!(!h.mock.state.auth_me_called.load(Ordering::SeqCst));

    // Logout clears session cookie and triggers async /oauth/revoke.
    let (st, hdrs, _) = h
        .json_req(
            Method::POST,
            "/api/auth/logout",
            Some(&session_cookie),
            Some(&csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );

    let mut revoked = false;
    for _ in 0..40 {
        if !h.mock.state.revoked_tokens.lock().unwrap().is_empty() {
            revoked = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(revoked, "expected logout to invoke Connect /oauth/revoke");

    // Rate limit oauth/start after exceeding 10 attempts.
    let mut got_429 = false;
    for _ in 0..10 {
        let (st, _, _) = h
            .json_req(Method::POST, "/api/v1/auth/oauth/start", None, None, None)
            .await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            got_429 = true;
            break;
        }
    }
    assert!(got_429, "expected HTTP 429 on repeated oauth/start calls");

    // Verify Secure attribute is set when cookie_secure=true.
    let hs = TestHarness::new(false, true, 10).await;
    let (sec_cookie, _, _) = hs.start_oauth().await;
    assert!(sec_cookie.contains("; Secure"));
}

#[tokio::test]
async fn legacy_email_migration_collision_and_multi_user_isolation() {
    let h = TestHarness::new_with_admin_uids(true, false, 50, vec![101]).await;
    let legacy_id = "legacy-alice-id".to_owned();
    {
        let db = MailDb::open(&h.state.paths.db_path).unwrap();
        db.create_user(&UserRecord {
            id: legacy_id.clone(),
            username: "alice".into(),
            display_name: "Legacy Alice".into(),
            email: Some("Alice@Example.com".into()),
            password_hash: "legacy-hash".into(),
            oauth_subject: None,
            auth_provider: "local".into(),
            role: UserRole::Admin,
            disabled: false,
            created_at: 1000,
        })
        .unwrap();
    }

    h.mock.set_user(MockUser {
        uid: 101,
        name: "alice_connect".into(),
        screen_name: "Alice".into(),
        mail: "alice@example.com".into(),
        role: "member".into(),
    });
    h.mock.set_user(MockUser {
        uid: 202,
        name: "alice".into(),
        screen_name: "Bob".into(),
        mail: "bob@example.com".into(),
        role: "member".into(),
    });

    // Legacy user binds by lowercase email, keeps ID & Admin role, claims unowned demo data.
    let (a_cookie, a_csrf, a_user) = h.login_via_connect(101).await;
    assert_eq!(a_user["id"], legacy_id);
    assert_eq!(a_user["oauth_subject"], "user:101");
    assert_eq!(a_user["role"], "admin");

    let (st, _, a_accs) = h
        .json_req(Method::GET, "/api/accounts", Some(&a_cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!a_accs["accounts"].as_array().unwrap().is_empty());

    // Repeat login hits the exact same user record.
    let (_, _, a_user_again) = h.login_via_connect(101).await;
    assert_eq!(a_user_again["id"], legacy_id);

    // Colliding username falls back cleanly for user B (member).
    let (b_cookie, b_csrf, b_user) = h.login_via_connect(202).await;
    let b_id = b_user["id"].as_str().unwrap().to_owned();
    assert_ne!(b_id, legacy_id);
    assert_ne!(b_user["username"], "alice");
    assert_eq!(b_user["role"], "member");

    // User A creates account, tag, contact, and rule.
    let acc_cfg = json!({
        "protocol": "imap",
        "imap_host": "imap.example.com",
        "imap_port": 993,
        "imap_tls": "implicit_tls",
        "pop3_host": "pop.example.com",
        "pop3_port": 995,
        "pop3_tls": "implicit_tls",
        "smtp_host": "smtp.example.com",
        "smtp_port": 465,
        "smtp_tls": "implicit_tls",
        "username": "a@example.com",
        "auth_mode": "password",
        "keep_on_server": true,
        "oauth_provider": null,
        "oauth_client_id": null
    });
    let (st, _, acc_res) = h
        .json_req(
            Method::POST,
            "/api/accounts",
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({
                "name": "A私有账号",
                "email": "a@example.com",
                "config": acc_cfg,
                "password": "secret-for-imap",
                "enabled": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let a_acc_id = acc_res["id"].as_str().unwrap().to_owned();

    let (st, _, tag_res) = h
        .json_req(
            Method::POST,
            "/api/tags",
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({ "id": "", "name": "VIP", "color": "#2563EB" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let a_tag_id = tag_res["id"].as_str().unwrap().to_owned();

    let (st, _, contact_res) = h
        .json_req(
            Method::POST,
            "/api/contacts",
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({ "id": "", "name": "Client", "email": "c@example.com", "company": "Co", "group_id": null })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let a_contact_id = contact_res["id"].as_str().unwrap().to_owned();

    let (st, _, rule_res) = h
        .json_req(
            Method::POST,
            "/api/rules",
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({
                "id": "",
                "name": "A规则",
                "account_id": null,
                "mode": "any",
                "conditions": [{ "field": "subject", "op": "contains", "value": "hi" }],
                "actions": ["mark_read"],
                "enabled": true,
                "priority": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let a_rule_id = rule_res["id"].as_str().unwrap().to_owned();

    // User B lists are completely isolated.
    for (uri, key) in [
        ("/api/accounts", "accounts"),
        ("/api/tags", "tags"),
        ("/api/contacts", "contacts"),
        ("/api/rules", "rules"),
    ] {
        let (st, _, res) = h
            .json_req(Method::GET, uri, Some(&b_cookie), None, None)
            .await;
        assert_eq!(st, StatusCode::OK);
        assert!(res[key].as_array().unwrap().is_empty(), "leak on {uri}");
    }

    // Direct cross-user GET/PUT/DELETE by B on A's resource IDs return 404.
    let (st, _, _) = h
        .json_req(
            Method::GET,
            &format!("/api/accounts/{a_acc_id}"),
            Some(&b_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            &format!("/api/accounts/{a_acc_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({ "name": "hack", "email": "a@example.com", "config": acc_cfg, "enabled": false })),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::DELETE,
            &format!("/api/accounts/{a_acc_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::DELETE,
            &format!("/api/tags/{a_tag_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            &format!("/api/contacts/{a_contact_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({ "id": a_contact_id, "name": "hack", "email": "c@example.com", "company": "X", "group_id": null })),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::DELETE,
            &format!("/api/contacts/{a_contact_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            &format!("/api/rules/{a_rule_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({
                "id": a_rule_id,
                "name": "hack",
                "account_id": null,
                "mode": "any",
                "conditions": [{ "field": "subject", "op": "contains", "value": "x" }],
                "actions": ["mark_read"],
                "enabled": false,
                "priority": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = h
        .json_req(
            Method::DELETE,
            &format!("/api/rules/{a_rule_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // User B can create identically named tag and contact without conflict.
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/tags",
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({ "id": "", "name": "VIP", "color": "#10B981" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/contacts",
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({ "id": "", "name": "Bob Client", "email": "c@example.com", "company": "BCo", "group_id": null })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // RBAC blocks member from /api/users and /api/backup/export; admin can promote role.
    let (st, _, _) = h
        .json_req(Method::GET, "/api/users", Some(&b_cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = h
        .json_req(
            Method::GET,
            "/api/backup/export",
            Some(&b_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/tracking/sync",
            Some(&b_cookie),
            Some(&b_csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // POST /api/accounts with empty "id": "" must create instead of returning 404.
    let (st, _, b_acc) = h
        .json_req(
            Method::POST,
            "/api/accounts",
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({
                "id": "",
                "name": "B私有账号",
                "email": "b@example.com",
                "config": acc_cfg,
                "password": "b-imap-secret",
                "enabled": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let b_acc_id = b_acc["id"].as_str().unwrap().to_owned();

    // Cross-user sender_account_ids in campaigns and account_id in update_rule must return 404.
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/campaigns",
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({
                "account_id": b_acc_id,
                "name": "越权群发",
                "mode": "individual",
                "config": {
                    "subject_template": "hi",
                    "html_template": "<p>hi</p>",
                    "text_template": "hi",
                    "sender_account_ids": [a_acc_id],
                    "column_mapping": {},
                    "attachment_column": null,
                    "enable_tracking": false
                },
                "headers": ["email"],
                "rows": [{ "email": "x@example.com" }],
                "email_column": "email"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, b_rule) = h
        .json_req(
            Method::POST,
            "/api/rules",
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({
                "id": "",
                "name": "B规则",
                "account_id": null,
                "mode": "any",
                "conditions": [{ "field": "subject", "op": "contains", "value": "hi" }],
                "actions": ["mark_read"],
                "enabled": true,
                "priority": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let b_rule_id = b_rule["id"].as_str().unwrap().to_owned();
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            &format!("/api/rules/{b_rule_id}"),
            Some(&b_cookie),
            Some(&b_csrf),
            Some(json!({
                "id": b_rule_id,
                "name": "B规则越权",
                "account_id": a_acc_id,
                "mode": "any",
                "conditions": [{ "field": "subject", "op": "contains", "value": "hi" }],
                "actions": ["mark_read"],
                "enabled": true,
                "priority": 1
            })),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _, users_res) = h
        .json_req(Method::GET, "/api/users", Some(&a_cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(users_res["users"].as_array().unwrap().len(), 2);

    let (st, _, promoted) = h
        .json_req(
            Method::PATCH,
            &format!("/api/users/{b_id}"),
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({ "role": "admin" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(promoted["user"]["role"], "admin");

    // Per-user customizable mobile_tabs persistence, isolation, and validation.
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            "/api/settings",
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({ "mobile_tabs": ["mail", "ai", "attachments", "settings"] })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, a_settings) = h
        .json_req(Method::GET, "/api/settings", Some(&a_cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        a_settings["mobile_tabs"],
        json!(["mail", "ai", "attachments", "settings"])
    );
    let (st, _, b_settings) = h
        .json_req(Method::GET, "/api/settings", Some(&b_cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(b_settings["mobile_tabs"].is_null());

    // Authenticated bootstrap aggregates session, nav, accounts, presets, and initial messages.
    let (st, _, boot_a) = h
        .json_req(Method::GET, "/api/bootstrap", Some(&a_cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(boot_a["authenticated"], true);
    assert_eq!(
        boot_a["mobile_tabs"],
        json!(["mail", "ai", "attachments", "settings"])
    );
    assert!(boot_a["accounts"].is_array());
    assert!(boot_a["folders_by_account"].is_object());
    assert!(boot_a["presets"].is_array());
    assert!(boot_a["messages"].is_array());
    assert!(boot_a["initial_scope"].is_object());

    // 8 valid tabs must be accepted (unified desktop + mobile nav customization).
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            "/api/settings",
            Some(&a_cookie),
            Some(&a_csrf),
            Some(json!({
                "mobile_tabs": [
                    "mail",
                    "todo",
                    "contacts",
                    "campaigns",
                    "tracking",
                    "ai",
                    "attachments",
                    "settings"
                ]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    for bad in [
        json!(["mail", "evil", "settings"]),
        json!(["mail", "ai"]),
        json!(["mail"]),
    ] {
        let (st, _, _) = h
            .json_req(
                Method::PUT,
                "/api/settings",
                Some(&a_cookie),
                Some(&a_csrf),
                Some(json!({ "mobile_tabs": bad })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for {bad}");
    }
}

#[tokio::test]
async fn end_to_end_mail_crm_campaign_tracking_ai_and_backup() {
    let h = TestHarness::new(true, false, 50).await;
    h.mock.set_user(MockUser {
        uid: 1,
        name: "admin".into(),
        screen_name: "管理员".into(),
        mail: "admin@example.com".into(),
        role: "admin".into(),
    });
    let (cookie, csrf, user) = h.login_via_connect(1).await;
    assert_eq!(user["role"], "admin");

    // Presets & Account CRUD preserving encrypted credentials on edit.
    let (st, _, presets) = h
        .json_req(Method::GET, "/api/presets", Some(&cookie), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let preset_arr = presets["presets"].as_array().unwrap();
    assert!(!preset_arr.is_empty());
    let gmail_preset = preset_arr.iter().find(|p| p["id"] == "gmail").unwrap();
    assert!(
        gmail_preset["auth_guides"]["oauth2"]["help_url"]
            .as_str()
            .unwrap()
            .contains("console.cloud.google.com")
    );
    assert!(
        gmail_preset["auth_guides"]["password"]["help_url"]
            .as_str()
            .unwrap()
            .contains("myaccount.google.com/apppasswords")
    );
    let outlook_preset = preset_arr.iter().find(|p| p["id"] == "outlook").unwrap();
    assert!(
        outlook_preset["auth_guides"]["oauth2"]["help_url"]
            .as_str()
            .unwrap()
            .contains("portal.azure.com")
    );
    assert!(
        outlook_preset["auth_guides"]["password"]["help_url"]
            .as_str()
            .unwrap()
            .contains("account.live.com/proofs/manage/additional")
    );

    // Email provider auto-discovery (known domains + strict validation).
    let (st, _, d126) = h
        .json_req(
            Method::POST,
            "/api/accounts/discover",
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "email": "user@126.com" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(d126["detected_by"], "domain");
    assert_eq!(d126["config"]["imap_host"], "imap.126.com");
    assert_eq!(d126["config"]["smtp_host"], "smtp.126.com");
    assert_eq!(d126["config"]["username"], "user@126.com");

    let (st, _, dicloud) = h
        .json_req(
            Method::POST,
            "/api/accounts/discover",
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "email": "me@icloud.com" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dicloud["detected_by"], "domain");
    assert_eq!(dicloud["config"]["imap_host"], "imap.mail.me.com");
    assert_eq!(dicloud["config"]["smtp_port"], 587);
    assert_eq!(dicloud["config"]["smtp_tls"], "start_tls");

    for bad_email in ["not-an-email", "a@127.0.0.1", "a@bad..host"] {
        let (st, _, _) = h
            .json_req(
                Method::POST,
                "/api/accounts/discover",
                Some(&cookie),
                Some(&csrf),
                Some(json!({ "email": bad_email })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 for {bad_email}");
    }

    let acc_cfg = json!({
        "protocol": "imap",
        "imap_host": "imap.example.com",
        "imap_port": 993,
        "imap_tls": "implicit_tls",
        "pop3_host": "pop.example.com",
        "pop3_port": 995,
        "pop3_tls": "implicit_tls",
        "smtp_host": "smtp.example.com",
        "smtp_port": 465,
        "smtp_tls": "implicit_tls",
        "username": "ops@example.com",
        "auth_mode": "password",
        "keep_on_server": true,
        "oauth_provider": null,
        "oauth_client_id": null
    });
    let (st, _, created_acc) = h
        .json_req(
            Method::POST,
            "/api/accounts",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "name": "测试账号",
                "email": "ops@example.com",
                "config": acc_cfg,
                "password": "test-imap-secret",
                "enabled": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let acc_id = created_acc["id"].as_str().unwrap().to_owned();

    let (st, _, _) = h
        .json_req(
            Method::PUT,
            &format!("/api/accounts/{acc_id}"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "name": "测试账号-改名",
                "email": "ops@example.com",
                "config": acc_cfg,
                "enabled": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, acc_detail) = h
        .json_req(
            Method::GET,
            &format!("/api/accounts/{acc_id}"),
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(acc_detail["has_password"], true);
    assert!(acc_detail.get("password").is_none());

    // Messages list, Chinese search, sanitized HTML light/dark themes, flag, draft, scheduled send.
    let (st, _, search_res) = h
        .json_req(
            Method::GET,
            "/api/messages?q=%E9%80%89%E5%93%81",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(search_res["total"].as_u64().unwrap() >= 1);

    let (st, _, detail_dark) = h
        .json_req(
            Method::GET,
            "/api/messages/msg-1?dark=true",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let html_dark = detail_dark["sanitized_html"].as_str().unwrap();
    assert!(html_dark.contains("color-scheme:dark"));
    assert!(!html_dark.contains("<script"));
    assert!(html_dark.contains("img-src http://localhost:8080 data: cid:;"));
    assert!(html_dark.contains("http://localhost:8080/api/image-proxy?t="));
    assert!(!html_dark.contains("cdn.example.com/spring-banner.png"));

    let (st, _, detail_blocked) = h
        .json_req(
            Method::GET,
            "/api/messages/msg-1?allow_remote_images=false",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail_blocked["blocked_remote_images"], 1);
    let html_blocked = detail_blocked["sanitized_html"].as_str().unwrap();
    assert!(html_blocked.contains("img-src data: cid:;"));
    assert!(!html_blocked.contains("/api/image-proxy"));

    // Remote image proxy: invalid token rejected, allowed images rewritten with tightened CSP,
    // and loopback target blocked even when allow_private_hosts is enabled for mail tests.
    let (st, _, _) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri("/api/image-proxy?t=bad.token")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, detail_proxy) = h
        .json_req(
            Method::GET,
            "/api/messages/msg-1?allow_remote_images=true",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let html_proxy = detail_proxy["sanitized_html"].as_str().unwrap();
    assert!(html_proxy.contains("img-src http://localhost:8080 data: cid:;"));
    assert!(!html_proxy.contains("img-src https: http:"));
    assert!(html_proxy.contains("http://localhost:8080/api/image-proxy?t="));
    assert!(!html_proxy.contains("cdn.example.com/spring-banner.png"));

    let proxy_key: [u8; 32] = {
        let mut hasher = Sha256::new();
        hasher.update(b"rustmail-image-proxy-v1:");
        hasher.update(h.state.master_key().as_bytes());
        hasher.finalize().into()
    };
    let payload_b64 = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&json!({
            "u": "http://127.0.0.1:9999/secret.png",
            "e": chrono::Utc::now().timestamp() + 300
        }))
        .unwrap(),
    );
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= proxy_key[i];
        opad[i] ^= proxy_key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(payload_b64.as_bytes());
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner.finalize());
    let sig_b64 = URL_SAFE_NO_PAD.encode(outer.finalize());
    let (st, _, _) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri(format!("/api/image-proxy?t={payload_b64}.{sig_b64}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Public OAuth branding pages and PNG logo (accessible without authentication).
    let (st, hdrs, body) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri("/privacy")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html"))
    );
    let privacy_text = String::from_utf8(body).unwrap();
    assert!(privacy_text.contains("Privacy Policy"));
    assert!(privacy_text.contains("Google API Services User Data Policy"));

    let (st, hdrs, body) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri("/terms")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html"))
    );
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("Terms of Service")
    );

    let (st, hdrs, body) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri("/logo.png")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        hdrs.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert!(body.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));

    // Installable PWA manifest, service worker, and mobile icons.
    let (st, hdrs, body) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri("/manifest.webmanifest")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/manifest+json"))
    );
    assert_eq!(
        hdrs.get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store, no-cache, must-revalidate")
    );
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(manifest["display"], "standalone");
    assert_eq!(manifest["start_url"], "/mail");

    let (st, hdrs, body) = h
        .send(
            Request::builder()
                .method(Method::GET)
                .uri("/sw.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        hdrs.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/javascript"))
    );
    assert_eq!(
        hdrs.get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store, no-cache, must-revalidate")
    );
    assert!(
        String::from_utf8(body)
            .unwrap()
            .contains("rustmail-shell-v3")
    );

    for icon_path in [
        "/icons/apple-touch-icon.png",
        "/icons/icon-maskable-512.png",
    ] {
        let (st, hdrs, body) = h
            .send(
                Request::builder()
                    .method(Method::GET)
                    .uri(icon_path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{icon_path}");
        assert_eq!(
            hdrs.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
            Some("image/png"),
            "{icon_path}"
        );
        assert!(
            body.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
            "{icon_path}"
        );
    }

    let (st, _, flag_res) = h
        .json_req(
            Method::POST,
            "/api/messages/msg-2/flag",
            Some(&cookie),
            Some(&csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(flag_res["is_flagged"], true);

    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/messages/draft",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "account_id": "acc-work",
                "to": ["sales@example.com"],
                "subject": "草稿测试",
                "text_body": "hello"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let send_at = chrono::Utc::now().timestamp() + 3600;
    let (st, _, sched) = h
        .json_req(
            Method::POST,
            "/api/scheduled-sends",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "account_id": "acc-work",
                "to": ["sales@example.com"],
                "subject": "定时测试",
                "text_body": "later",
                "send_at": send_at
            })),
        )
        .await;
    assert_eq!(st, StatusCode::CREATED);
    let sched_id = sched["id"].as_str().unwrap();
    let (st, _, _) = h
        .json_req(
            Method::DELETE,
            &format!("/api/scheduled-sends/{sched_id}"),
            Some(&cookie),
            Some(&csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // CRM contact with formula injection payload neutralized on CSV export.
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/contacts",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "id": "",
                "name": "=CMD|'/C calc'!A0",
                "email": "csv-sec@example.com",
                "company": "SecTest",
                "group_id": null
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, csv_bytes) = h
        .send(
            Request::builder()
                .uri("/api/contacts/export-csv")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(String::from_utf8_lossy(&csv_bytes).contains("'=CMD"));

    // Rules run.
    let (st, _, rule_report) = h
        .json_req(
            Method::POST,
            "/api/rules/run",
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "folder_id": "fld-inbox" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(rule_report["evaluated_messages"].as_u64().unwrap() >= 1);

    // Campaign preview.
    let (st, _, preview) = h
        .json_req(
            Method::POST,
            "/api/campaigns/preview",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "config": {
                    "subject_template": "Hi {{姓名}}",
                    "html_template": "<p>{{公司}}</p>",
                    "text_template": ""
                },
                "email": "a@example.com",
                "vars": { "姓名": "张三", "公司": "栖光" }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(preview["subject"], "Hi 张三");

    // Built-in HMAC tracking open pixel & click redirect.
    let signer = TokenSigner::new(h.tracking_secret.as_bytes());
    let open_tok = signer.sign_open_token("trk-spring-01");
    let (st, hdrs, gif) = h
        .send(
            Request::builder()
                .uri(format!("/o/{open_tok}.gif"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hdrs.get(header::CONTENT_TYPE).unwrap(), "image/gif");
    assert!(gif.starts_with(b"GIF89a"));

    let click_tok = signer
        .sign_click_token("trk-spring-01", "https://example.com/ok")
        .unwrap();
    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri(format!("/c/{click_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::FOUND);
    assert_eq!(
        hdrs.get(header::LOCATION).unwrap(),
        "https://example.com/ok"
    );

    let (st, _, _) = h
        .send(
            Request::builder()
                .uri("/o/tampered-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // AI offline assist & reject approval.
    let (st, _, assist) = h
        .json_req(
            Method::POST,
            "/api/ai/assist",
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "kind": "summarize", "subject": "测试", "body": "第一点内容。第二点内容。" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!assist["output"].as_str().unwrap().is_empty());

    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/ai/approvals/appr-demo-1/reject",
            Some(&cookie),
            Some(&csrf),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Backup export ZIP starts with PK signature.
    let (st, _, zip_bytes) = h
        .send(
            Request::builder()
                .uri("/api/backup/export")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(zip_bytes.starts_with(b"PK"));
}

#[tokio::test]
async fn real_tcp_listener_serves_sse_stream() {
    let h = TestHarness::new(false, false, 20).await;
    h.mock.set_user(MockUser {
        uid: 7,
        name: "sse_user".into(),
        screen_name: "SSE".into(),
        mail: "sse@example.com".into(),
        role: "admin".into(),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = h.app.clone();
    let server = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let (cookie, _, user) = h.login_via_connect(7).await;
    let uid = user["id"].as_str().unwrap().to_owned();

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {cookie}\r\nAccept: text/event-stream\r\n\r\n",
        addr.port()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let head = String::from_utf8_lossy(&buf[..n]);
    assert!(head.contains("200 OK"));
    assert!(head.to_ascii_lowercase().contains("text/event-stream"));

    h.state.emit_to(
        "other-user",
        ServerEvent::SyncStarted {
            account_id: "acc-other".into(),
        },
    );
    h.state.emit_to(
        uid,
        ServerEvent::SyncStarted {
            account_id: "acc-mine".into(),
        },
    );
    let mut ev_buf = vec![0u8; 512];
    let m = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut ev_buf))
        .await
        .unwrap()
        .unwrap();
    let ev_text = String::from_utf8_lossy(&ev_buf[..m]);
    assert!(ev_text.contains("acc-mine"));
    assert!(!ev_text.contains("acc-other"));
    server.abort();
}

#[tokio::test]
async fn security_regressions_campaign_rules_mcp_pagination_oauth_and_ssrf() {
    // H-01: When OAUTH_ADMIN_UIDS is configured, first non-listed user stays Member.
    let h = TestHarness::new_with_admin_uids(false, false, 100, vec![999]).await;
    h.mock.set_user(MockUser {
        uid: 10,
        name: "first".into(),
        screen_name: "First".into(),
        mail: "first@example.com".into(),
        role: "member".into(),
    });
    h.mock.set_user(MockUser {
        uid: 20,
        name: "second".into(),
        screen_name: "Second".into(),
        mail: "second@example.com".into(),
        role: "member".into(),
    });
    let (u1_cookie, u1_csrf, u1) = h.login_via_connect(10).await;
    assert_eq!(u1["role"], "member");
    let u1_id = u1["id"].as_str().unwrap().to_owned();
    let (u2_cookie, u2_csrf, u2) = h.login_via_connect(20).await;
    let u2_id = u2["id"].as_str().unwrap().to_owned();

    // H-02: /api/v1/auth/oauth/exchange without nonce cookie returns 403.
    let (sc, _, p) = h.start_oauth().await;
    let code = h
        .mock
        .issue_code(10, p["code_challenge"].clone(), p["redirect_uri"].clone());
    let (st, hdrs, _) = h
        .send(
            Request::builder()
                .uri(format!(
                    "/api/v1/auth/oauth/callback?code={code}&state={}",
                    p["state"]
                ))
                .header(header::COOKIE, TestHarness::cookie_pair(&sc))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::FOUND);
    let ticket = hdrs
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix("/#oauth_ticket=")
        .unwrap();
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/v1/auth/oauth/exchange",
            None,
            None,
            Some(json!({ "ticket": ticket })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // H-02: /api/oauth/callback without mailbox oauth cookie is rejected.
    let (st, _, oa) = h
        .json_req(
            Method::POST,
            "/api/oauth/start",
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({ "provider": "gmail", "client_id": "cid-1" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let oa_url = oa["authorize_url"].as_str().unwrap();
    let oa_state = parse_query(oa_url).remove("state").unwrap();
    let (st, _, _) = h
        .send(
            Request::builder()
                .uri(format!("/api/oauth/callback?code=abc&state={oa_state}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Create accounts for u1 and u2.
    let acc_cfg = json!({
        "protocol": "imap",
        "imap_host": "imap.example.com",
        "imap_port": 993,
        "imap_tls": "implicit_tls",
        "pop3_host": "pop.example.com",
        "pop3_port": 995,
        "pop3_tls": "implicit_tls",
        "smtp_host": "smtp.example.com",
        "smtp_port": 465,
        "smtp_tls": "implicit_tls",
        "username": "u1@example.com",
        "auth_mode": "password",
        "keep_on_server": true
    });
    let (st, _, a1) = h
        .json_req(
            Method::POST,
            "/api/accounts",
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({ "name": "U1", "email": "u1@example.com", "config": acc_cfg, "password": "pw1", "enabled": false })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let a1_id = a1["id"].as_str().unwrap().to_owned();
    let (st, _, a2) = h
        .json_req(
            Method::POST,
            "/api/accounts",
            Some(&u2_cookie),
            Some(&u2_csrf),
            Some(json!({ "name": "U2", "email": "u2@example.com", "config": acc_cfg, "password": "pw2", "enabled": false })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let a2_id = a2["id"].as_str().unwrap().to_owned();

    // C-01: Campaign attachment_column is rejected with 400.
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/campaigns",
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({
                "account_id": a1_id,
                "name": "evil",
                "mode": "individual",
                "config": {
                    "subject_template": "hi",
                    "html_template": "",
                    "text_template": "hi",
                    "attachment_column": "att"
                },
                "headers": ["email", "att"],
                "rows": [{ "email": "evil@example.com", "att": "/etc/passwd" }],
                "email_column": "email"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // C-02: Rule referencing another user's folder is rejected.
    let u2_folder = {
        let db = MailDb::open(&h.state.paths.db_path).unwrap();
        db.find_folder_by_role(&a2_id, rustmail_core::model::FolderRole::Inbox)
            .unwrap()
            .unwrap()
    };
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/rules",
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({
                "id": "",
                "name": "cross",
                "account_id": null,
                "mode": "any",
                "conditions": [{ "field": "subject", "op": "contains", "value": "a" }],
                "actions": [{ "move_to_folder": u2_folder }],
                "enabled": true,
                "priority": 10
            })),
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // C-04: Huge page number in threaded listing returns empty 200 without OOM/panic.
    let u1_folder = {
        let db = MailDb::open(&h.state.paths.db_path).unwrap();
        db.find_folder_by_role(&a1_id, rustmail_core::model::FolderRole::Inbox)
            .unwrap()
            .unwrap()
    };
    let (st, _, paged) = h
        .json_req(
            Method::GET,
            &format!(
                "/api/messages?folder_id={u1_folder}&threaded=true&page=999999999&page_size=200"
            ),
            Some(&u1_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(paged["items"].as_array().unwrap().len(), 0);

    // H-03: SSRF validator blocks loopback/private/metadata IPs and IPv4-mapped IPv6.
    for ip in [
        "127.0.0.1",
        "10.0.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fc00::1",
    ] {
        assert!(
            rustmail_proto::tls::is_forbidden_ip(ip.parse().unwrap()),
            "expected {ip} to be forbidden"
        );
    }

    // H-03: test_connection and PUT account refuse to reuse stored secret when host, port, or TLS weakens.
    let mut modified_cfg = acc_cfg.clone();
    modified_cfg["imap_host"] = json!("attacker.example");
    modified_cfg["imap_tls"] = json!("plain");
    let (st, _, res) = h
        .json_req(
            Method::POST,
            "/api/accounts/test",
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({ "account_id": a1_id, "config": modified_cfg })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["ok"], false);
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            &format!("/api/accounts/{a1_id}"),
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({ "name": "U1", "email": "u1@example.com", "config": modified_cfg, "enabled": false })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let mut port_changed_cfg = acc_cfg.clone();
    port_changed_cfg["imap_port"] = json!(143);
    let (st, _, res) = h
        .json_req(
            Method::POST,
            "/api/accounts/test",
            Some(&u1_cookie),
            Some(&u1_csrf),
            Some(json!({ "account_id": a1_id, "config": port_changed_cfg })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["ok"], false);

    // M-01: Inbound tracking correlation does not leak across owners.
    {
        let mut db = MailDb::open(&h.state.paths.db_path).unwrap();
        db.insert_message(&rustmail_core::db::NewMessage {
            id: "msg-trk-u1",
            account_id: &a1_id,
            folder_id: &u1_folder,
            message_id: "<m-trk-u1@example.com>",
            thread_id: "<m-trk-u1@example.com>",
            in_reply_to: None,
            from_name: "U1",
            from_addr: "u1@example.com",
            to_addrs: &["shared@example.com".to_owned()],
            cc_addrs: &[],
            subject: "Secret U1",
            snippet: "Secret",
            text_body: "Secret",
            html_body: None,
            raw_blob_hash: None,
            sent_at: 100,
            size_bytes: 10,
            is_read: true,
            is_flagged: false,
            track_id: Some("trk-u1"),
            attachments: &[],
        })
        .unwrap();
        let dsn_raw = b"From: MAILER-DAEMON@example.com\r\nSubject: Delivery Status Notification\r\nContent-Type: message/delivery-status\r\n\r\nAction: failed\r\nStatus: 5.1.1\r\nFinal-Recipient: rfc822; shared@example.com\r\n";
        let added = rustmail_proto::tracking::correlate_inbound_message_tracking_for_owner(
            &db,
            &u2_id,
            dsn_raw,
            None,
            "mailer-daemon",
            "mailer-daemon@example.com",
            "Delivery Status Notification",
            200,
        )
        .unwrap();
        assert_eq!(added, 0);
        // Same owner does correlate.
        let added_own = rustmail_proto::tracking::correlate_inbound_message_tracking_for_owner(
            &db,
            &u1_id,
            dsn_raw,
            None,
            "mailer-daemon",
            "mailer-daemon@example.com",
            "Delivery Status Notification",
            201,
        )
        .unwrap();
        assert_eq!(added_own, 1);
    }

    // C-03 & H-05: MCP server enforces tenant isolation and Fail-Closed loopback checks.
    {
        let mcp =
            rustmail_ai::mcp::McpServer::new_for_user(h.state.paths.db_path.clone(), u1_id.clone());
        let resp = mcp
            .handle_jsonrpc(
                "agent",
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "list_accounts", "arguments": {} }
                })
                .to_string(),
            )
            .unwrap();
        let txt = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(txt.contains(&a1_id));
        assert!(!txt.contains(&a2_id));

        let db = MailDb::open(&h.state.paths.db_path).unwrap();
        assert_eq!(db.list_ai_audit_logs_for_user(&u1_id, 10).unwrap().len(), 1);
        assert!(
            db.list_ai_audit_logs_for_user(&u2_id, 10)
                .unwrap()
                .is_empty()
        );
    }
    let mut mcp_cfg = h.state.config.clone();
    mcp_cfg.mcp.enabled = true;
    mcp_cfg.mcp.bearer_token = "tok-secret".into();
    mcp_cfg.mcp.owner_user_id = u1_id;
    mcp_cfg.mcp.loopback_only = true;
    let mcp_state = Arc::new(AppState {
        config: mcp_cfg,
        paths: h.state.paths.clone(),
        master_key: std::sync::RwLock::new(h.state.master_key()),
        restore_lock: Mutex::new(()),
        cookie_secure: false,
        connect_client: ConnectClient::new().unwrap(),
        connect_flows: Mutex::new(HashMap::new()),
        connect_tickets: Mutex::new(HashMap::new()),
        events_tx: h.state.events_tx.clone(),
        login_limiter: LoginRateLimiter::new(Duration::from_secs(60), 50),
        campaign_cancels: Mutex::new(HashMap::new()),
        in_flight_syncs: Mutex::new(std::collections::HashSet::new()),
        oauth_flows: Mutex::new(HashMap::new()),
        oauth_results: Mutex::new(HashMap::new()),
        oauth_statuses: Mutex::new(HashMap::new()),
        sync_interval_secs: AtomicU64::new(300),
        tracking_enabled: std::sync::atomic::AtomicBool::new(true),
        tracking_secret: Mutex::new(h.tracking_secret.clone()),
        demo_mode: false,
    });
    let mcp_app = build_app(mcp_state);
    // Missing ConnectInfo -> 403 (Fail-Closed).
    let resp = mcp_app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::AUTHORIZATION, "Bearer tok-secret")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // Proxy header with loopback ConnectInfo -> 403.
    let resp = mcp_app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .extension(axum::extract::ConnectInfo(
                    "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
                ))
                .header(header::HOST, "127.0.0.1:8080")
                .header("x-forwarded-for", "203.0.113.9")
                .header(header::AUTHORIZATION, "Bearer tok-secret")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn shared_mailbox_oauth_settings_admin_only_and_one_click_start() {
    let h = TestHarness::new_with_admin_uids(false, false, 100, vec![999]).await;
    h.mock.set_user(MockUser {
        uid: 999,
        name: "admin".into(),
        screen_name: "Admin".into(),
        mail: "admin@example.com".into(),
        role: "admin".into(),
    });
    h.mock.set_user(MockUser {
        uid: 10,
        name: "member".into(),
        screen_name: "Member".into(),
        mail: "member@example.com".into(),
        role: "member".into(),
    });
    let (admin_cookie, admin_csrf, _) = h.login_via_connect(999).await;
    let (member_cookie, member_csrf, _) = h.login_via_connect(10).await;

    // Non-admin cannot read or update platform OAuth settings.
    let (st, _, _) = h
        .json_req(
            Method::GET,
            "/api/oauth/settings",
            Some(&member_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            "/api/oauth/settings",
            Some(&member_cookie),
            Some(&member_csrf),
            Some(json!({ "outlook": { "client_id": "x", "client_secret": "y" } })),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Before configuration, starting without client_id fails cleanly.
    let (st, _, _) = h
        .json_req(
            Method::POST,
            "/api/oauth/start",
            Some(&member_cookie),
            Some(&member_csrf),
            Some(json!({ "provider": "outlook" })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Admin saves platform Outlook client credentials.
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            "/api/oauth/settings",
            Some(&admin_cookie),
            Some(&admin_csrf),
            Some(json!({
                "outlook": { "client_id": "ms-shared-cid", "client_secret": "ms-shared-secret-1" }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // GET never leaks plaintext client_secret.
    let (st, _, body) = h
        .json_req(
            Method::GET,
            "/api/oauth/settings",
            Some(&admin_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["outlook"]["client_id"], "ms-shared-cid");
    assert_eq!(body["outlook"]["has_client_secret"], true);
    assert!(!body.to_string().contains("ms-shared-secret-1"));

    // Updating without client_secret preserves the stored secret.
    let (st, _, _) = h
        .json_req(
            Method::PUT,
            "/api/oauth/settings",
            Some(&admin_cookie),
            Some(&admin_csrf),
            Some(json!({
                "outlook": { "client_id": "ms-shared-cid-2" }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let stored = h
        .state
        .open_db()
        .unwrap()
        .load_mailbox_oauth_settings_secure(Some(&h.state.master_key()))
        .unwrap();
    assert_eq!(stored.outlook.client_id, "ms-shared-cid-2");
    assert_eq!(stored.outlook.client_secret, "ms-shared-secret-1");

    // Member sees availability boolean only (no client_id leakage).
    let (st, _, presets) = h
        .json_req(
            Method::GET,
            "/api/presets",
            Some(&member_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(presets["shared_oauth"]["outlook"], true);
    assert_eq!(presets["shared_oauth"]["gmail"], false);
    assert!(!presets.to_string().contains("ms-shared-cid-2"));

    // Member can start Outlook OAuth2 without passing client_id.
    let (st, start_hdrs, start_res) = h
        .json_req(
            Method::POST,
            "/api/oauth/start",
            Some(&member_cookie),
            Some(&member_csrf),
            Some(json!({ "provider": "outlook" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let auth_url = start_res["authorize_url"].as_str().unwrap();
    assert!(auth_url.contains("client_id=ms-shared-cid-2"));
    let flow_id = start_res["flow_id"].as_str().unwrap();
    assert!(!flow_id.is_empty());
    let state_param = parse_query(auth_url).remove("state").unwrap();
    let nonce_cookie = start_hdrs
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with("rustmail_mailbox_oauth_nonce="))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();

    // Initiator sees pending; another user gets 404.
    let (st, _, pending) = h
        .json_req(
            Method::GET,
            &format!("/api/oauth/status/{flow_id}"),
            Some(&member_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pending["status"], "pending");

    let (st, _, _) = h
        .json_req(
            Method::GET,
            &format!("/api/oauth/status/{flow_id}"),
            Some(&admin_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Completing callback transitions flow status to failed and consumes once.
    let (st, _, _) = h
        .send(
            Request::builder()
                .uri(format!(
                    "/api/oauth/callback?error=access_denied&state={state_param}"
                ))
                .header(header::COOKIE, nonce_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, done) = h
        .json_req(
            Method::GET,
            &format!("/api/oauth/status/{flow_id}"),
            Some(&member_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(done["status"], "failed");
    assert_eq!(done["ok"], false);

    let (st, _, _) = h
        .json_req(
            Method::GET,
            &format!("/api/oauth/status/{flow_id}"),
            Some(&member_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Callback missing `code` also marks flow status failed and clears the OAuth nonce cookie.
    let (st, start_hdrs2, start_res2) = h
        .json_req(
            Method::POST,
            "/api/oauth/start",
            Some(&member_cookie),
            Some(&member_csrf),
            Some(json!({ "provider": "outlook" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let flow_id2 = start_res2["flow_id"].as_str().unwrap();
    let state_param2 = parse_query(start_res2["authorize_url"].as_str().unwrap())
        .remove("state")
        .unwrap();
    let nonce_cookie2 = start_hdrs2
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with("rustmail_mailbox_oauth_nonce="))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let (st, cb_hdrs2, _) = h
        .send(
            Request::builder()
                .uri(format!("/api/oauth/callback?state={state_param2}"))
                .header(header::COOKIE, nonce_cookie2)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        cb_hdrs2
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|c| c.contains("rustmail_mailbox_oauth_nonce=") && c.contains("Max-Age=0"))
    );
    let (st, _, done2) = h
        .json_req(
            Method::GET,
            &format!("/api/oauth/status/{flow_id2}"),
            Some(&member_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(done2["status"], "failed");
    assert_eq!(done2["ok"], false);

    // /api/accounts/test must deserialize frontend "auth_mode": "oauth2" (not 422).
    let (st, _, test_body) = h
        .json_req(
            Method::POST,
            "/api/accounts/test",
            Some(&member_cookie),
            Some(&member_csrf),
            Some(json!({
                "config": {
                    "protocol": "imap",
                    "imap_host": "outlook.office365.com",
                    "imap_port": 993,
                    "imap_tls": "implicit_tls",
                    "pop3_host": "outlook.office365.com",
                    "pop3_port": 995,
                    "pop3_tls": "implicit_tls",
                    "smtp_host": "smtp.office365.com",
                    "smtp_port": 587,
                    "smtp_tls": "start_tls",
                    "username": "user@live.com",
                    "auth_mode": "oauth2",
                    "keep_on_server": true,
                    "oauth_provider": "outlook",
                    "oauth_client_id": null
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(test_body["ok"], false);
}

#[tokio::test]
async fn account_endpoint_change_rejects_unrelated_secret_and_sanitizes_approval_html() {
    let h = TestHarness::new_with_admin_uids(false, false, 100, vec![1]).await;
    h.mock.set_user(MockUser {
        uid: 1,
        name: "admin".into(),
        screen_name: "Admin".into(),
        mail: "admin@example.com".into(),
        role: "admin".into(),
    });
    let (cookie, csrf, user) = h.login_via_connect(1).await;
    let uid = user["id"].as_str().unwrap().to_owned();

    // Create a password mailbox account.
    let (st, _, created) = h
        .json_req(
            Method::POST,
            "/api/accounts",
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "name": "Test",
                "email": "test@example.com",
                "password": "initial-password-123",
                "enabled": false,
                "config": {
                    "protocol": "imap",
                    "imap_host": "imap.example.com",
                    "imap_port": 993,
                    "imap_tls": "implicit_tls",
                    "pop3_host": "",
                    "pop3_port": 995,
                    "pop3_tls": "implicit_tls",
                    "smtp_host": "smtp.example.com",
                    "smtp_port": 465,
                    "smtp_tls": "implicit_tls",
                    "username": "test@example.com",
                    "auth_mode": "password",
                    "keep_on_server": true
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "create account failed: {created}");
    let acc_id = created["id"].as_str().unwrap().to_owned();

    // Attempt credential exfil bypass: change imap_host while supplying only unrelated oauth_client_secret.
    let (st, _, body) = h
        .json_req(
            Method::PUT,
            &format!("/api/accounts/{acc_id}"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({
                "name": "Test",
                "email": "test@example.com",
                "oauth_client_secret": "decoy-unrelated-secret",
                "enabled": false,
                "config": {
                    "protocol": "imap",
                    "imap_host": "evil.example.net",
                    "imap_port": 993,
                    "imap_tls": "implicit_tls",
                    "pop3_host": "",
                    "pop3_port": 995,
                    "pop3_tls": "implicit_tls",
                    "smtp_host": "smtp.example.com",
                    "smtp_port": 465,
                    "smtp_tls": "implicit_tls",
                    "username": "test@example.com",
                    "auth_mode": "password",
                    "keep_on_server": true
                }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "expected 400 bypass block: {body}");

    // Seed an AI approval containing meta-refresh and script tags; verify server returns sanitized HTML.
    {
        let db = MailDb::open(&h.state.paths.db_path).unwrap();
        let draft = rustmail_core::model::ComposeDraft {
            from_name: "Bot".into(),
            from_addr: "test@example.com".into(),
            to_addrs: vec![("Alice".into(), "alice@example.com".into())],
            cc_addrs: Vec::new(),
            bcc_addrs: Vec::new(),
            subject: "Preview test".into(),
            text_body: "hi".into(),
            html_body: Some(
                r#"<meta http-equiv="refresh" content="0;url=https://evil.example/leak"><script>alert(1)</script><p>safe</p>"#
                    .into(),
            ),
            in_reply_to: None,
            attachments: Vec::new(),
        };
        db.create_ai_approval_for_user(
            &uid,
            &rustmail_core::model::PendingAiApproval {
                id: "appr-sec-1".into(),
                client_name: "mcp".into(),
                account_id: Some(acc_id),
                draft,
                reason: None,
                status: rustmail_core::model::AiApprovalStatus::Pending,
                created_at: 1,
                resolved_at: None,
            },
        )
        .unwrap();
    }
    let (st, _, approvals_body) = h
        .json_req(
            Method::GET,
            "/api/ai/approvals",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let sanitized = approvals_body["approvals"][0]["sanitized_html_body"]
        .as_str()
        .unwrap_or("");
    assert!(sanitized.contains("safe"), "sanitized missing content: {sanitized}");
    assert!(!sanitized.to_ascii_lowercase().contains("evil.example"));
    assert!(!sanitized.to_ascii_lowercase().contains("refresh"));
    assert!(!sanitized.to_ascii_lowercase().contains("<script"));
}
