#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rustmail_core::model::{AccountAuthMode, AccountConfig, AccountSecret, MailboxOAuthSettings};
use rustmail_proto::oauth::{
    build_authorize_url_with_hint, endpoint_for_provider, exchange_code_with_scope,
    extract_id_token_email, generate_pkce_pair,
};
use rustmail_proto::service::{
    decrypt_account_secret_for, encrypt_account_secret_for, refresh_oauth_secret_if_needed,
    test_account_connection,
};
use rustmail_proto::{
    PROVIDER_PRESETS, ProviderPreset, TlsMode, match_preset_for_email, match_preset_for_mx,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::auth::{
    AdminContext, AuthContext, MAILBOX_OAUTH_COOKIE_NAME, build_clear_mailbox_oauth_cookie,
    build_mailbox_oauth_cookie, constant_time_eq, extract_cookie, generate_random_token,
    json_error, set_cookie_header,
};
use crate::state::{
    AppState, CompletedOAuthResult, OAuthFlowStatus, PendingOAuthFlow, ServerEvent,
};
use crate::worker::{is_same_endpoint, resolve_test_secret, sync_single_account};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/presets", get(list_presets))
        .route("/api/accounts", get(list_accounts).post(save_account))
        .route(
            "/api/accounts/{id}",
            get(get_account).put(update_account).delete(delete_account),
        )
        .route("/api/accounts/discover", post(discover_account))
        .route("/api/accounts/test", post(test_connection))
        .route("/api/accounts/sync-all", post(trigger_sync_all))
        .route("/api/accounts/{id}/sync", post(trigger_sync_one))
        .route("/api/oauth/start", post(oauth_start))
        .route("/api/oauth/callback", get(oauth_callback))
        .route("/api/oauth/status/{flow_id}", get(oauth_status))
        .route(
            "/api/oauth/settings",
            get(get_oauth_settings).put(update_oauth_settings),
        )
}

#[derive(Serialize)]
struct PresetGuideDto {
    steps: &'static [&'static str],
    help_url: &'static str,
    help_label: &'static str,
}

#[derive(Serialize)]
struct PresetAuthGuidesDto {
    password: Option<PresetGuideDto>,
    oauth2: Option<PresetGuideDto>,
}

#[derive(Serialize)]
struct PresetDto {
    id: &'static str,
    label: &'static str,
    domains: &'static [&'static str],
    imap_host: &'static str,
    imap_port: u16,
    imap_tls: &'static str,
    pop3_host: &'static str,
    pop3_port: u16,
    pop3_tls: &'static str,
    smtp_host: &'static str,
    smtp_port: u16,
    smtp_tls: &'static str,
    auth_mode: &'static str,
    guide_steps: &'static [&'static str],
    help_url: &'static str,
    auth_guides: PresetAuthGuidesDto,
}

fn tls_mode_str(m: TlsMode) -> &'static str {
    match m {
        TlsMode::ImplicitTls => "implicit_tls",
        TlsMode::StartTls => "start_tls",
    }
}

fn preset_guide(id: &str) -> (&'static [&'static str], &'static str) {
    match id {
        "qq" => (
            &[
                "登录 QQ 邮箱网页版，进入「设置」下的「账号」",
                "向下找到「POP3/IMAP/SMTP/Exchange/CardDAV/CalDAV 服务」",
                "开启 IMAP/SMTP 服务，按短信提示生成 16 位授权码并粘贴到下方",
            ],
            "https://service.mail.qq.com/",
        ),
        "netease_163" => (
            &[
                "登录 163 邮箱网页版，进入「设置」下的「POP3/SMTP/IMAP」",
                "开启「IMAP/SMTP 服务」",
                "在「新增授权密码」中生成客户端授权码并填写",
            ],
            "https://mail.163.com/",
        ),
        "netease_126" => (
            &[
                "登录 126 邮箱网页版，进入「设置」下的「POP3/SMTP/IMAP」",
                "开启「IMAP/SMTP 服务」",
                "在「新增授权密码」中生成客户端授权码并填写",
            ],
            "https://mail.126.com/",
        ),
        "netease_yeah" => (
            &[
                "登录 Yeah 邮箱网页版，进入「设置」下的「POP3/SMTP/IMAP」",
                "开启「IMAP/SMTP 服务」并生成客户端授权密码",
            ],
            "https://www.yeah.net/",
        ),
        "tencent_exmail" => (
            &[
                "登录腾讯企业邮箱，进入「设置」下的「客户端设置」",
                "开启 IMAP/SMTP 服务",
                "若启用了安全登录，请使用生成的客户端专用密码",
            ],
            "https://exmail.qq.com/",
        ),
        "netease_qiye" => (
            &[
                "登录网易企业邮箱，进入「设置」下的「客户端设置」",
                "确认已由管理员开放 IMAP/SMTP 服务",
                "填写客户端授权码或邮箱密码",
            ],
            "https://qiye.163.com/",
        ),
        "aliyun_mail" => (
            &[
                "登录阿里企业邮箱，进入「设置」下的「账户与安全」",
                "开启 POP/IMAP/SMTP 服务并生成三方客户端安全密码",
            ],
            "https://qiye.aliyun.com/",
        ),
        "feishu" => (
            &[
                "登录飞书邮箱网页版，进入「设置」下的「三方邮箱客户端登录」",
                "开启 IMAP/SMTP 并生成专用密码",
                "若管理员未开放，请联系企业管理员启用",
            ],
            "https://www.feishu.cn/mail",
        ),
        "icloud" => (
            &[
                "访问 Apple 账户中心并登录（需开启双重认证）",
                "在「登录与安全」下的「App 专用密码」中生成专用密码",
                "将生成的专用密码填入下方（不要使用 Apple ID 登录密码）",
            ],
            "https://account.apple.com/",
        ),
        "sina" => (
            &[
                "登录新浪邮箱网页版，进入「设置」下的「客户端 POP/IMAP/SMTP」",
                "开启 IMAP4/SMTP 服务并生成授权码",
            ],
            "https://mail.sina.com.cn/",
        ),
        "gmail" => (
            &[
                "在 Google Cloud Console 创建 OAuth 2.0 Web 客户端凭据",
                "将下方回调地址加入已授权的重定向 URI",
                "填入 Client ID（及可选 Client Secret）后点击「发起 OAuth2 授权」",
            ],
            "https://console.cloud.google.com/apis/credentials",
        ),
        "outlook" => (
            &[
                "在 Microsoft Entra ID 注册应用（支持个人/工作账号）",
                "将下方回调地址配置为 Web 重定向 URI，添加 IMAP/SMTP 权限",
                "填入 Client ID（及可选 Client Secret）后发起 OAuth2 授权",
            ],
            "https://portal.azure.com/",
        ),
        _ => (
            &["向邮箱服务商确认 IMAP/POP3/SMTP 服务器地址与加密方式"],
            "",
        ),
    }
}

fn preset_auth_guides(id: &str) -> PresetAuthGuidesDto {
    match id {
        "gmail" => PresetAuthGuidesDto {
            oauth2: Some(PresetGuideDto {
                steps: &[
                    "在 Google Cloud Console 创建 OAuth 2.0 Web 客户端凭据",
                    "将下方回调地址加入已授权的重定向 URI",
                    "填入 Client ID（及可选 Client Secret）后点击「发起 OAuth2 授权」",
                ],
                help_url: "https://console.cloud.google.com/apis/credentials",
                help_label: "前往 Google Cloud Console 配置 OAuth2",
            }),
            password: Some(PresetGuideDto {
                steps: &[
                    "开启 Google 账号两步验证后，打开「应用专用密码」页面",
                    "输入应用名称（例如 RustMail）生成 16 位应用专用密码",
                    "复制生成的 16 位密码粘贴到下方（不要使用 Google 登录密码）",
                ],
                help_url: "https://myaccount.google.com/apppasswords",
                help_label: "前往 Google 账户生成应用专用密码",
            }),
        },
        "outlook" => PresetAuthGuidesDto {
            oauth2: Some(PresetGuideDto {
                steps: &[
                    "在 Microsoft Entra ID 注册应用（支持个人/工作账号）",
                    "将下方回调地址配置为 Web 重定向 URI，添加 IMAP/SMTP 权限",
                    "填入 Client ID（及可选 Client Secret）后发起 OAuth2 授权",
                ],
                help_url: "https://portal.azure.com/",
                help_label: "前往 Microsoft Entra 配置 OAuth2",
            }),
            password: Some(PresetGuideDto {
                steps: &[
                    "进入 Microsoft 账户「安全」下的「高级安全选项」",
                    "确认已开启双重验证，创建新的「应用密码」并填入下方",
                    "注意：微软已对所有个人邮箱（@live.com / @outlook.com / @hotmail.com）停用应用密码，个人邮箱请切回「OAuth2 安全授权」",
                ],
                help_url: "https://account.live.com/proofs/manage/additional",
                help_label: "前往 Microsoft 安全中心管理应用密码",
            }),
        },
        _ => {
            let (steps, help_url) = preset_guide(id);
            let help_label = match id {
                "qq" => "前往 QQ 邮箱获取授权码",
                "netease_163" => "前往 163 邮箱获取授权码",
                "netease_126" => "前往 126 邮箱获取授权码",
                "netease_yeah" => "前往 Yeah 邮箱获取授权码",
                "tencent_exmail" => "前往腾讯企业邮箱设置客户端",
                "netease_qiye" => "前往网易企业邮箱设置客户端",
                "aliyun_mail" => "前往阿里企业邮箱获取安全密码",
                "feishu" => "前往飞书邮箱开启三方客户端",
                "icloud" => "前往 Apple 账户生成 App 专用密码",
                "sina" => "前往新浪邮箱开启 IMAP 并获取授权码",
                _ => "前往邮箱设置获取授权码",
            };
            PresetAuthGuidesDto {
                password: Some(PresetGuideDto {
                    steps,
                    help_url,
                    help_label,
                }),
                oauth2: None,
            }
        }
    }
}

fn preset_to_dto(p: &'static ProviderPreset) -> PresetDto {
    let (guide_steps, help_url) = preset_guide(p.id);
    PresetDto {
        id: p.id,
        label: p.label,
        domains: p.domains,
        imap_host: p.imap_host,
        imap_port: p.imap_port,
        imap_tls: tls_mode_str(p.imap_tls),
        pop3_host: p.pop3_host,
        pop3_port: p.pop3_port,
        pop3_tls: tls_mode_str(p.pop3_tls),
        smtp_host: p.smtp_host,
        smtp_port: p.smtp_port,
        smtp_tls: tls_mode_str(p.smtp_tls),
        auth_mode: match p.auth {
            rustmail_proto::AuthKind::PasswordOrAuthCode => "password",
            rustmail_proto::AuthKind::OAuth2 => "oauth2",
        },
        guide_steps,
        help_url,
        auth_guides: preset_auth_guides(p.id),
    }
}

fn tls_security_from_proto(m: TlsMode) -> rustmail_core::model::TlsSecurity {
    match m {
        TlsMode::ImplicitTls => rustmail_core::model::TlsSecurity::ImplicitTls,
        TlsMode::StartTls => rustmail_core::model::TlsSecurity::StartTls,
    }
}

fn config_from_preset(p: &ProviderPreset, email: &str) -> AccountConfig {
    let auth_mode = match p.auth {
        rustmail_proto::AuthKind::PasswordOrAuthCode => AccountAuthMode::Password,
        rustmail_proto::AuthKind::OAuth2 => AccountAuthMode::OAuth2,
    };
    AccountConfig {
        protocol: rustmail_core::model::AccountProtocol::Imap,
        imap_host: p.imap_host.to_owned(),
        imap_port: p.imap_port,
        imap_tls: tls_security_from_proto(p.imap_tls),
        pop3_host: p.pop3_host.to_owned(),
        pop3_port: p.pop3_port,
        pop3_tls: tls_security_from_proto(p.pop3_tls),
        smtp_host: p.smtp_host.to_owned(),
        smtp_port: p.smtp_port,
        smtp_tls: tls_security_from_proto(p.smtp_tls),
        username: email.to_owned(),
        auth_mode,
        keep_on_server: true,
        oauth_provider: if auth_mode == AccountAuthMode::OAuth2 {
            Some(p.id.to_owned())
        } else {
            None
        },
        oauth_client_id: None,
    }
}

fn is_valid_mail_domain(domain: &str) -> bool {
    if domain.len() < 3
        || domain.len() > 253
        || !domain.contains('.')
        || domain.contains("..")
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.starts_with('-')
        || domain.ends_with('-')
        || domain.parse::<std::net::IpAddr>().is_ok()
    {
        return false;
    }
    domain.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

async fn resolve_mx_hosts_doh(domain: &str) -> Vec<String> {
    let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(2))
        .build()
    else {
        return Vec::new();
    };
    let endpoints = [
        format!("https://cloudflare-dns.com/dns-query?name={domain}&type=MX"),
        format!("https://dns.alidns.com/resolve?name={domain}&type=MX"),
    ];
    for url in endpoints {
        let Ok(resp) = client
            .get(&url)
            .header("Accept", "application/dns-json")
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(body) = resp.json::<serde_json::Value>().await else {
            continue;
        };
        let mut records: Vec<(u32, String)> = body
            .get("Answer")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter(|item| item.get("type").and_then(|t| t.as_u64()) == Some(15))
            .filter_map(|item| {
                let data = item.get("data")?.as_str()?.trim();
                let (prio_str, host_raw) = data.split_once(' ')?;
                let prio = prio_str.trim().parse::<u32>().ok()?;
                let host = host_raw.trim().trim_end_matches('.').to_ascii_lowercase();
                if host.is_empty() {
                    None
                } else {
                    Some((prio, host))
                }
            })
            .collect();
        if !records.is_empty() {
            records.sort_by_key(|(prio, _)| *prio);
            return records.into_iter().map(|(_, host)| host).collect();
        }
    }
    Vec::new()
}

#[derive(Debug, Deserialize)]
struct DiscoverAccountRequest {
    email: String,
}

async fn discover_account(_auth: AuthContext, Json(req): Json<DiscoverAccountRequest>) -> Response {
    let email = req.email.trim().to_ascii_lowercase();
    let Some((local, domain)) = email.rsplit_once('@') else {
        return json_error(StatusCode::BAD_REQUEST, "请输入有效的邮箱地址");
    };
    if local.is_empty() || !is_valid_mail_domain(domain) {
        return json_error(StatusCode::BAD_REQUEST, "邮箱地址或域名格式无效");
    }

    if let Some(p) = match_preset_for_email(&email) {
        return (
            StatusCode::OK,
            Json(json!({
                "detected_by": "domain",
                "mx_host": serde_json::Value::Null,
                "preset": preset_to_dto(p),
                "suggested_name": p.label,
                "config": config_from_preset(p, &email),
            })),
        )
            .into_response();
    }

    let mx_hosts = resolve_mx_hosts_doh(domain).await;
    for host in &mx_hosts {
        if let Some(p) = match_preset_for_mx(host) {
            return (
                StatusCode::OK,
                Json(json!({
                    "detected_by": "mx",
                    "mx_host": host,
                    "preset": preset_to_dto(p),
                    "suggested_name": format!("{} ({domain})", p.label),
                    "config": config_from_preset(p, &email),
                })),
            )
                .into_response();
        }
    }

    let heuristic = AccountConfig {
        protocol: rustmail_core::model::AccountProtocol::Imap,
        imap_host: format!("imap.{domain}"),
        imap_port: 993,
        imap_tls: rustmail_core::model::TlsSecurity::ImplicitTls,
        pop3_host: format!("pop.{domain}"),
        pop3_port: 995,
        pop3_tls: rustmail_core::model::TlsSecurity::ImplicitTls,
        smtp_host: format!("smtp.{domain}"),
        smtp_port: 465,
        smtp_tls: rustmail_core::model::TlsSecurity::ImplicitTls,
        username: email.clone(),
        auth_mode: AccountAuthMode::Password,
        keep_on_server: true,
        oauth_provider: None,
        oauth_client_id: None,
    };
    (
        StatusCode::OK,
        Json(json!({
            "detected_by": "heuristic",
            "mx_host": mx_hosts.first(),
            "preset": serde_json::Value::Null,
            "suggested_name": domain,
            "config": heuristic,
        })),
    )
        .into_response()
}

pub(crate) fn build_presets_payload(
    state: &AppState,
    db: &rustmail_core::db::MailDb,
) -> serde_json::Value {
    let presets: Vec<PresetDto> = PROVIDER_PRESETS.iter().map(preset_to_dto).collect();
    let oauth_redirect_uri = format!("{}/api/oauth/callback", state.config.server.public_base_url);
    let mk = state.master_key();
    let settings = db
        .load_mailbox_oauth_settings_secure(Some(&mk))
        .unwrap_or_default()
        .with_env_fallback();
    json!({
        "presets": presets,
        "oauth_redirect_uri": oauth_redirect_uri,
        "shared_oauth": {
            "outlook": settings.configured_for("outlook").is_some(),
            "gmail": settings.configured_for("gmail").is_some(),
        },
    })
}

async fn list_presets(State(state): State<Arc<AppState>>, _auth: AuthContext) -> Response {
    let st = state.clone();
    let payload = tokio::task::spawn_blocking(move || {
        if let Ok(db) = st.open_db() {
            return build_presets_payload(&st, &db);
        }
        let presets: Vec<PresetDto> = PROVIDER_PRESETS.iter().map(preset_to_dto).collect();
        let oauth_redirect_uri = format!("{}/api/oauth/callback", st.config.server.public_base_url);
        let settings = rustmail_core::model::MailboxOAuthSettings::default().with_env_fallback();
        json!({
            "presets": presets,
            "oauth_redirect_uri": oauth_redirect_uri,
            "shared_oauth": {
                "outlook": settings.configured_for("outlook").is_some(),
                "gmail": settings.configured_for("gmail").is_some(),
            },
        })
    })
    .await
    .unwrap_or_else(|_| json!({ "presets": [], "oauth_redirect_uri": "", "shared_oauth": { "outlook": false, "gmail": false } }));
    (StatusCode::OK, Json(payload)).into_response()
}

async fn list_accounts(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        db.list_accounts_for_user(&uid).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(accounts)) => (StatusCode::OK, Json(json!({ "accounts": accounts }))).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取邮箱账号失败"),
    }
}

async fn get_account(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.account_belongs_to(&id, &uid).unwrap_or(false) {
            return Ok::<_, String>(None);
        }
        let Some((account, config, cred_ref)) =
            db.get_account_full(&id).map_err(|e| e.to_string())?
        else {
            return Ok::<_, String>(None);
        };
        let (has_password, has_oauth_tokens, has_oauth_client_secret) = match cred_ref.as_deref() {
            Some(raw) => match decrypt_account_secret_for(&state.master_key(), raw, &id, &uid) {
                Ok(sec) => (
                    sec.password.as_deref().is_some_and(|s| !s.is_empty()),
                    sec.oauth_access_token
                        .as_deref()
                        .is_some_and(|s| !s.is_empty())
                        || sec
                            .oauth_refresh_token
                            .as_deref()
                            .is_some_and(|s| !s.is_empty()),
                    sec.oauth_client_secret
                        .as_deref()
                        .is_some_and(|s| !s.is_empty()),
                ),
                Err(_) => (false, false, false),
            },
            None => (false, false, false),
        };
        Ok(Some(json!({
            "account": account,
            "config": config,
            "has_password": has_password,
            "has_oauth_tokens": has_oauth_tokens,
            "has_oauth_client_secret": has_oauth_client_secret,
        })))
    })
    .await;
    match res {
        Ok(Ok(Some(payload))) => (StatusCode::OK, Json(payload)).into_response(),
        Ok(Ok(None)) => json_error(StatusCode::NOT_FOUND, "账号不存在"),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取账号详情失败"),
    }
}

#[derive(Debug, Deserialize)]
struct SaveAccountRequest {
    id: Option<String>,
    name: String,
    email: String,
    config: AccountConfig,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    oauth_client_secret: Option<String>,
    #[serde(default)]
    oauth_result_id: Option<String>,
    #[serde(default = "default_enabled")]
    enabled: bool,
}

fn default_enabled() -> bool {
    true
}

fn consume_oauth_result(
    state: &AppState,
    result_id: &str,
    user_id: &str,
) -> Result<CompletedOAuthResult, String> {
    let mut guard = state
        .oauth_results
        .lock()
        .map_err(|_| "oauth lock poisoned".to_owned())?;
    let Some(existing) = guard.get(result_id) else {
        return Err("OAuth2 授权凭据已过期或不存在，请重新授权".into());
    };
    if existing.user_id != user_id {
        return Err("无权使用其他用户的 OAuth2 授权凭据".into());
    }
    let res = guard
        .remove(result_id)
        .ok_or_else(|| "OAuth2 授权凭据已过期或不存在，请重新授权".to_owned())?;
    if res.created_at.elapsed().as_secs() > 600 {
        return Err("OAuth2 授权凭据已过期，请重新授权".into());
    }
    Ok(res)
}

async fn save_account(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<SaveAccountRequest>,
) -> Response {
    save_account_inner(state, &auth.user.id, req.id.clone(), req, true).await
}

async fn update_account(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
    Json(req): Json<SaveAccountRequest>,
) -> Response {
    save_account_inner(state, &auth.user.id, Some(id), req, false).await
}

const MAX_MAILBOX_OAUTH_ENTRIES: usize = 1024;

fn is_update_id(explicit_id: Option<&str>) -> bool {
    explicit_id.is_some_and(|s| !s.trim().is_empty())
}

async fn save_account_inner(
    state: Arc<AppState>,
    user_id: &str,
    explicit_id: Option<String>,
    req: SaveAccountRequest,
    trigger_sync: bool,
) -> Response {
    let email = req.email.trim().to_owned();
    if !email.contains('@') || email.len() > 254 {
        return json_error(StatusCode::BAD_REQUEST, "请输入有效的邮箱地址");
    }
    let name = if req.name.trim().is_empty() {
        email.clone()
    } else {
        req.name.trim().chars().take(64).collect()
    };

    let oauth_res = match req
        .oauth_result_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        Some(rid) => match consume_oauth_result(&state, rid.trim(), user_id) {
            Ok(v) => Some(v),
            Err(e) => return json_error(StatusCode::BAD_REQUEST, e),
        },
        None => None,
    };

    let is_update = is_update_id(explicit_id.as_deref());
    let acc_id = explicit_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("acc-{}", Uuid::new_v4().simple()));
    let acc_id_ret = acc_id.clone();
    let owner_uid = user_id.to_owned();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let db = st.open_db()?;
        if is_update && !db.account_belongs_to(&acc_id, &owner_uid).unwrap_or(false) {
            return Err("账号不存在".into());
        }
        let existing_full = db.get_account_full(&acc_id).map_err(|e| e.to_string())?;
        let existing_cfg = existing_full.as_ref().map(|(_, cfg, _)| cfg.clone());
        let existing_secret = existing_full.and_then(|(_, _, cred)| cred).and_then(|raw| {
            decrypt_account_secret_for(&st.master_key(), &raw, &acc_id, &owner_uid).ok()
        });

        let has_existing_secret = existing_secret.is_some();
        let mut next_secret = existing_secret.unwrap_or_default();
        let mut touched_secret = false;
        let mut supplied_password = false;
        let mut supplied_oauth_token = false;

        if let Some(pw) = req.password.filter(|s| !s.is_empty()) {
            next_secret.password = Some(pw);
            touched_secret = true;
            supplied_password = true;
        }
        if let Some(cs) = req.oauth_client_secret.filter(|s| !s.is_empty()) {
            next_secret.oauth_client_secret = Some(cs);
            touched_secret = true;
        }
        let mut config = req.config;
        if let Some(oauth) = oauth_res {
            next_secret.oauth_access_token = Some(oauth.access_token);
            if oauth.refresh_token.is_some() {
                next_secret.oauth_refresh_token = oauth.refresh_token;
            }
            next_secret.oauth_expires_at = Some(oauth.expires_at);
            if oauth.client_secret.is_some() {
                next_secret.oauth_client_secret = oauth.client_secret;
            }
            config.auth_mode = AccountAuthMode::OAuth2;
            config.oauth_provider = Some(oauth.provider);
            config.oauth_client_id = Some(oauth.client_id);
            if oauth.used_shared_client {
                config.oauth_client_id = None;
                next_secret.oauth_client_secret = None;
            }
            touched_secret = true;
            supplied_oauth_token = true;
        }
        if config.auth_mode == AccountAuthMode::OAuth2
            && config
                .oauth_client_id
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && next_secret.oauth_client_secret.is_some()
        {
            next_secret.oauth_client_secret = None;
            touched_secret = true;
        }

        if is_update
            && has_existing_secret
            && let Some(ref saved_cfg) = existing_cfg
            && !is_same_endpoint(&config, saved_cfg)
        {
            match config.auth_mode {
                AccountAuthMode::Password => {
                    if !supplied_password {
                        return Err(
                            "修改服务器地址、端口、协议、用户名或降低 TLS 级别时，必须重新输入密码"
                                .into(),
                        );
                    }
                    next_secret.oauth_access_token = None;
                    next_secret.oauth_refresh_token = None;
                    next_secret.oauth_expires_at = None;
                    next_secret.oauth_client_secret = None;
                }
                AccountAuthMode::OAuth2 => {
                    if !supplied_oauth_token {
                        return Err(
                            "修改服务器地址、端口、协议、用户名或降低 TLS 级别时，必须重新完成 OAuth2 授权"
                                .into(),
                        );
                    }
                    next_secret.password = None;
                }
            }
        }
        let cred_ref = if touched_secret {
            Some(
                encrypt_account_secret_for(&st.master_key(), &next_secret, &acc_id, &owner_uid)
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };

        db.save_account_full_for_user(
            &owner_uid,
            &acc_id,
            &name,
            &email,
            &config,
            cred_ref.as_deref(),
            req.enabled,
            Utc::now().timestamp(),
        )
        .map_err(|e| e.to_string())?;
        db.ensure_default_folders(&acc_id)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(acc_id)
    })
    .await;

    match res {
        Ok(Ok(id)) => {
            if trigger_sync && req.enabled {
                let st_sync = state.clone();
                let id_sync = id.clone();
                tokio::spawn(async move {
                    let _ = sync_single_account(st_sync, id_sync).await;
                });
            }
            (StatusCode::OK, Json(json!({ "id": acc_id_ret }))).into_response()
        }
        Ok(Err(e)) if e == "账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) if e.contains("UNIQUE") => json_error(StatusCode::CONFLICT, "该邮箱地址已存在"),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存账号失败"),
    }
}

async fn delete_account(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let uid = auth.user.id;
    let res = tokio::task::spawn_blocking(move || {
        let db = state.open_db()?;
        if !db.account_belongs_to(&id, &uid).unwrap_or(false) {
            return Err("账号不存在".into());
        }
        db.delete_account(&id).map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) if e == "账号不存在" => json_error(StatusCode::NOT_FOUND, e),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "删除账号失败"),
    }
}

#[derive(Debug, Deserialize)]
struct TestConnectionRequest {
    account_id: Option<String>,
    config: AccountConfig,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    oauth_client_secret: Option<String>,
    #[serde(default)]
    oauth_result_id: Option<String>,
}

async fn test_connection(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(req): Json<TestConnectionRequest>,
) -> Response {
    let mut secret = AccountSecret::default();
    secret.password = req.password.filter(|s| !s.is_empty());
    secret.oauth_client_secret = req.oauth_client_secret.filter(|s| !s.is_empty());
    if let Some(rid) = req
        .oauth_result_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        && let Ok(guard) = state.oauth_results.lock()
        && let Some(oauth) = guard.get(rid.trim())
    {
        if oauth.user_id != auth.user.id {
            return json_error(StatusCode::FORBIDDEN, "无权使用其他用户的 OAuth2 授权凭据");
        }
        if oauth.created_at.elapsed().as_secs() > 600 {
            return json_error(StatusCode::BAD_REQUEST, "OAuth2 授权结果已过期，请重新授权");
        }
        secret.oauth_access_token = Some(oauth.access_token.clone());
        secret.oauth_refresh_token = oauth.refresh_token.clone();
        secret.oauth_expires_at = Some(oauth.expires_at);
        if secret.oauth_client_secret.is_none() {
            secret.oauth_client_secret = oauth.client_secret.clone();
        }
    }

    if let Some(ref acc_id) = req.account_id
        && !state
            .open_db()
            .ok()
            .and_then(|db| db.account_belongs_to(acc_id, &auth.user.id).ok())
            .unwrap_or(false)
    {
        return json_error(StatusCode::NOT_FOUND, "账号不存在");
    }
    let mut resolved =
        match resolve_test_secret(&state, req.account_id.as_deref(), &req.config, secret) {
            Ok(s) => s,
            Err(e) => {
                return (StatusCode::OK, Json(json!({ "ok": false, "message": e })))
                    .into_response();
            }
        };
    if req.config.auth_mode == AccountAuthMode::OAuth2
        && req
            .oauth_result_id
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        && let Some(acc_id) = req.account_id.as_deref().filter(|s| !s.trim().is_empty())
        && resolved
            .oauth_refresh_token
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    {
        let mk = state.master_key();
        let (provider_matches, shared_client) =
            match state.open_db() {
                Ok(db) => {
                    let matches = db.get_account_full(acc_id).ok().flatten().is_some_and(
                        |(_, saved_cfg, _)| saved_cfg.oauth_provider == req.config.oauth_provider,
                    );
                    let shared = if matches {
                        req.config.oauth_provider.as_deref().and_then(|provider| {
                            let settings = db
                                .load_mailbox_oauth_settings_secure(Some(&mk))
                                .unwrap_or_default()
                                .with_env_fallback();
                            settings.configured_for(provider).cloned()
                        })
                    } else {
                        None
                    };
                    (matches, shared)
                }
                Err(_) => (false, None),
            };
        if !provider_matches {
            return (
                StatusCode::OK,
                Json(json!({ "ok": false, "message": "修改 OAuth2 服务商时，请重新发起授权" })),
            )
                .into_response();
        }
        match refresh_oauth_secret_if_needed(
            &req.config,
            &mk,
            acc_id,
            &auth.user.id,
            resolved,
            shared_client.as_ref(),
            None,
        )
        .await
        {
            Ok((updated, new_cred)) => {
                resolved = updated;
                if let Some(enc) = new_cred
                    && let Ok(db) = state.open_db()
                {
                    let _ = db.update_account_credential_ref(acc_id, &enc);
                }
            }
            Err(err) => {
                return (
                    StatusCode::OK,
                    Json(json!({ "ok": false, "message": err.to_string() })),
                )
                    .into_response();
            }
        }
    }
    match test_account_connection(&req.config, &resolved).await {
        Ok(message) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "message": message })),
        )
            .into_response(),
        Err(err) => {
            tracing::warn!(
                protocol = ?req.config.protocol,
                imap_host = %req.config.imap_host,
                username = %req.config.username,
                auth_mode = ?req.config.auth_mode,
                error = %err,
                "account connection test failed"
            );
            (
                StatusCode::OK,
                Json(json!({ "ok": false, "message": err.to_string() })),
            )
                .into_response()
        }
    }
}

async fn trigger_sync_one(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(id): Path<String>,
) -> Response {
    let owned = state
        .open_db()
        .ok()
        .and_then(|db| db.account_belongs_to(&id, &auth.user.id).ok())
        .unwrap_or(false);
    if !owned {
        return json_error(StatusCode::NOT_FOUND, "账号不存在");
    }
    tokio::spawn(async move {
        let _ = sync_single_account(state, id).await;
    });
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

async fn trigger_sync_all(State(state): State<Arc<AppState>>, auth: AuthContext) -> Response {
    let uid = auth.user.id;
    let st_db = state.clone();
    let ids = tokio::task::spawn_blocking(move || {
        st_db
            .open_db()
            .and_then(|db| db.list_accounts_for_user(&uid).map_err(|e| e.to_string()))
            .map(|list| {
                list.into_iter()
                    .filter(|a| a.enabled)
                    .map(|a| a.id)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    let st = state;
    tokio::spawn(async move {
        for id in ids {
            let _ = sync_single_account(st.clone(), id).await;
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

#[derive(Debug, Deserialize)]
struct ProviderOAuthInput {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateMailboxOAuthSettingsRequest {
    outlook: Option<ProviderOAuthInput>,
    gmail: Option<ProviderOAuthInput>,
}

async fn get_oauth_settings(State(state): State<Arc<AppState>>, _admin: AdminContext) -> Response {
    let redirect_uri = format!("{}/api/oauth/callback", state.config.server.public_base_url);
    let res = tokio::task::spawn_blocking(move || {
        let mk = state.master_key();
        let db = state.open_db()?;
        let cfg = db
            .load_mailbox_oauth_settings_secure(Some(&mk))
            .map_err(|e| e.to_string())?
            .with_env_fallback();
        Ok::<_, String>(json!({
            "redirect_uri": redirect_uri,
            "outlook": {
                "client_id": cfg.outlook.client_id,
                "has_client_secret": !cfg.outlook.client_secret.is_empty(),
            },
            "gmail": {
                "client_id": cfg.gmail.client_id,
                "has_client_secret": !cfg.gmail.client_secret.is_empty(),
            },
        }))
    })
    .await;
    match res {
        Ok(Ok(payload)) => (StatusCode::OK, Json(payload)).into_response(),
        _ => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取 OAuth2 配置失败"),
    }
}

fn apply_provider_oauth_input(
    target: &mut rustmail_core::model::SharedOAuthClient,
    input: ProviderOAuthInput,
) {
    let cid = input.client_id.trim().to_owned();
    if cid.is_empty() {
        target.client_id.clear();
        target.client_secret.clear();
        return;
    }
    target.client_id = cid;
    if let Some(sec) = input
        .client_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        target.client_secret = sec.to_owned();
    }
}

async fn update_oauth_settings(
    State(state): State<Arc<AppState>>,
    _admin: AdminContext,
    Json(req): Json<UpdateMailboxOAuthSettingsRequest>,
) -> Response {
    let res = tokio::task::spawn_blocking(move || {
        let mk = state.master_key();
        let db = state.open_db()?;
        let mut cfg: MailboxOAuthSettings = db
            .load_mailbox_oauth_settings_secure(Some(&mk))
            .unwrap_or_default()
            .with_env_fallback();
        if let Some(outlook) = req.outlook {
            apply_provider_oauth_input(&mut cfg.outlook, outlook);
        }
        if let Some(gmail) = req.gmail {
            apply_provider_oauth_input(&mut cfg.gmail, gmail);
        }
        db.save_mailbox_oauth_settings_secure(&cfg, Some(&mk))
            .map_err(|e| e.to_string())
    })
    .await;
    match res {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, e),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "保存 OAuth2 配置失败"),
    }
}

#[derive(Debug, Deserialize)]
struct OAuthStartRequest {
    provider: String,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    login_hint: Option<String>,
}

async fn oauth_start(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Json(mut req): Json<OAuthStartRequest>,
) -> Response {
    const MAX_OAUTH_FIELD_BYTES: usize = 512;
    const MAX_OAUTH_FLOWS_PER_USER: usize = 8;
    if req.client_id.as_deref().is_some_and(|s| s.len() > MAX_OAUTH_FIELD_BYTES)
        || req
            .client_secret
            .as_deref()
            .is_some_and(|s| s.len() > MAX_OAUTH_FIELD_BYTES)
        || req
            .login_hint
            .as_deref()
            .is_some_and(|s| s.len() > MAX_OAUTH_FIELD_BYTES)
    {
        return json_error(StatusCode::BAD_REQUEST, "OAuth2 参数长度超限");
    }
    let provider = req.provider.trim().to_ascii_lowercase();
    let Some(endpoint) = endpoint_for_provider(&provider) else {
        return json_error(
            StatusCode::BAD_REQUEST,
            format!("不支持的 OAuth2 提供商：{provider}"),
        );
    };
    let (client_id, used_shared_client) = match req
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom_id) => (custom_id.to_owned(), false),
        None => {
            let mk = state.master_key();
            let shared = state
                .open_db()
                .ok()
                .and_then(|db| db.load_mailbox_oauth_settings_secure(Some(&mk)).ok())
                .unwrap_or_default()
                .with_env_fallback()
                .configured_for(&provider)
                .cloned();
            let Some(sc) = shared else {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "尚未配置该服务商的平台共用 OAuth2 凭据，请先由管理员在「系统设置」中配置或展开填写自定义 Client ID",
                );
            };
            req.client_secret = (!sc.client_secret.is_empty()).then(|| sc.client_secret.clone());
            (sc.client_id.trim().to_owned(), true)
        }
    };
    let Ok(cookie_nonce) = generate_random_token() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "随机数生成失败");
    };
    let Ok(flow_id) = generate_random_token() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "随机数生成失败");
    };
    let redirect_uri = format!("{}/api/oauth/callback", state.config.server.public_base_url);
    let pkce = generate_pkce_pair();
    let authorize_url = build_authorize_url_with_hint(
        endpoint,
        &client_id,
        &redirect_uri,
        &pkce,
        req.login_hint.as_deref(),
    );
    {
        let Ok(mut status_guard) = state.oauth_statuses.lock() else {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "oauth status lock error");
        };
        status_guard.retain(|_, s| s.created_at.elapsed().as_secs() < 600);
        while status_guard
            .values()
            .filter(|s| s.user_id == auth.user.id)
            .count()
            >= MAX_OAUTH_FLOWS_PER_USER
        {
            let Some(oldest_k) = status_guard
                .iter()
                .filter(|(_, s)| s.user_id == auth.user.id)
                .min_by_key(|(_, s)| s.created_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            status_guard.remove(&oldest_k);
        }
        if status_guard.len() >= MAX_MAILBOX_OAUTH_ENTRIES {
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "当前授权请求过多，请稍后再试",
            );
        }
        status_guard.insert(
            flow_id.clone(),
            OAuthFlowStatus {
                user_id: auth.user.id.clone(),
                status: "pending",
                result_id: None,
                provider: provider.clone(),
                message: String::new(),
                authorized_email: None,
                created_at: Instant::now(),
            },
        );
    }
    let inserted_flow = {
        let Ok(mut guard) = state.oauth_flows.lock() else {
            if let Ok(mut status_guard) = state.oauth_statuses.lock() {
                status_guard.remove(&flow_id);
            }
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "oauth state lock error");
        };
        guard.retain(|_, f| f.created_at.elapsed().as_secs() < 600);
        while guard
            .values()
            .filter(|f| f.user_id == auth.user.id)
            .count()
            >= MAX_OAUTH_FLOWS_PER_USER
        {
            let Some(oldest_k) = guard
                .iter()
                .filter(|(_, f)| f.user_id == auth.user.id)
                .min_by_key(|(_, f)| f.created_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest_k);
        }
        if guard.len() >= MAX_MAILBOX_OAUTH_ENTRIES {
            false
        } else {
            guard.insert(
                pkce.state,
                PendingOAuthFlow {
                    flow_id: flow_id.clone(),
                    user_id: auth.user.id,
                    cookie_nonce: cookie_nonce.clone(),
                    provider,
                    client_id,
                    used_shared_client,
                    client_secret: req.client_secret.filter(|s| !s.is_empty()),
                    redirect_uri: redirect_uri.clone(),
                    verifier: pkce.verifier,
                    created_at: Instant::now(),
                },
            );
            true
        }
    };
    if !inserted_flow {
        if let Ok(mut status_guard) = state.oauth_statuses.lock() {
            status_guard.remove(&flow_id);
        }
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "当前授权请求过多，请稍后再试",
        );
    }
    let mut resp = (
        StatusCode::OK,
        Json(json!({
            "flow_id": flow_id,
            "authorize_url": authorize_url,
            "redirect_uri": redirect_uri,
        })),
    )
        .into_response();
    set_cookie_header(
        &mut resp,
        build_mailbox_oauth_cookie(&cookie_nonce, state.cookie_secure),
    );
    resp
}

#[derive(Debug, Deserialize)]
struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn set_oauth_flow_status(
    state: &AppState,
    flow_id: &str,
    status: &'static str,
    result_id: Option<String>,
    message: String,
    authorized_email: Option<String>,
) {
    if let Ok(mut guard) = state.oauth_statuses.lock()
        && let Some(entry) = guard.get_mut(flow_id)
    {
        entry.status = status;
        entry.result_id = result_id;
        entry.message = message;
        entry.authorized_email = authorized_email;
        entry.created_at = Instant::now();
    }
}

async fn oauth_status(
    State(state): State<Arc<AppState>>,
    auth: AuthContext,
    Path(flow_id): Path<String>,
) -> Response {
    let Ok(mut guard) = state.oauth_statuses.lock() else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "oauth status lock error");
    };
    guard.retain(|_, s| s.created_at.elapsed().as_secs() < 600);
    let Some(entry) = guard.get(&flow_id) else {
        return json_error(StatusCode::NOT_FOUND, "授权状态不存在或已过期");
    };
    if entry.user_id != auth.user.id {
        return json_error(StatusCode::NOT_FOUND, "授权状态不存在或已过期");
    }
    if entry.status == "pending" {
        return (StatusCode::OK, Json(json!({ "status": "pending" }))).into_response();
    }
    let Some(done) = guard.remove(&flow_id) else {
        return json_error(StatusCode::NOT_FOUND, "授权状态不存在或已过期");
    };
    (
        StatusCode::OK,
        Json(json!({
            "status": done.status,
            "ok": done.status == "succeeded",
            "result_id": done.result_id,
            "provider": done.provider,
            "message": done.message,
            "authorized_email": done.authorized_email,
        })),
    )
        .into_response()
}

fn oauth_html_response(status: StatusCode, title: &str, message: &str) -> Response {
    let esc_title = escape_html(title);
    let esc_msg = escape_html(message);
    let body = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>{esc_title}</title>\
         <style>body{{font-family:system-ui,sans-serif;padding:40px;text-align:center;color:#1e293b;background:#f8fafc;}}</style>\
         </head><body><h2>{esc_title}</h2><p>{esc_msg}</p><p>您可以关闭此标签页返回 RustMail。</p></body></html>"
    );
    (
        status,
        [
            (
                CONTENT_TYPE,
                axum::http::HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (
                CONTENT_SECURITY_POLICY,
                axum::http::HeaderValue::from_static(
                    "default-src 'none'; style-src 'unsafe-inline'",
                ),
            ),
            (
                CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            ),
        ],
        body,
    )
        .into_response()
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn oauth_callback(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(q): Query<OAuthCallbackQuery>,
) -> Response {
    let secure = state.cookie_secure;
    let clear = |mut r: Response| {
        set_cookie_header(&mut r, build_clear_mailbox_oauth_cookie(secure));
        r
    };
    let fail_flow = |flow_id: &str,
                     user_id: String,
                     provider: String,
                     status: StatusCode,
                     title: &str,
                     user_msg: String,
                     html_msg: &str| {
        set_oauth_flow_status(&state, flow_id, "failed", None, user_msg.clone(), None);
        state.emit_to(
            user_id,
            ServerEvent::OAuthFinished {
                ok: false,
                result_id: None,
                provider,
                message: user_msg,
                authorized_email: None,
            },
        );
        clear(oauth_html_response(status, title, html_msg))
    };
    let Some(provided_state) = q.state.as_deref() else {
        return clear(oauth_html_response(
            StatusCode::BAD_REQUEST,
            "授权校验失败",
            "缺少 state 参数。",
        ));
    };
    let Some(cookie_nonce) = extract_cookie(&headers, MAILBOX_OAUTH_COOKIE_NAME) else {
        return clear(oauth_html_response(
            StatusCode::BAD_REQUEST,
            "授权校验失败",
            "缺少邮箱授权防伪 Cookie，请从 RustMail 重新发起授权。",
        ));
    };
    let flow = {
        let Ok(mut guard) = state.oauth_flows.lock() else {
            return oauth_html_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "授权失败",
                "服务内部状态异常。",
            );
        };
        let matched_key = guard
            .keys()
            .find(|k| constant_time_eq(k.as_bytes(), provided_state.as_bytes()))
            .cloned();
        matched_key.and_then(|k| guard.remove(&k))
    };
    let Some(flow) = flow else {
        return oauth_html_response(
            StatusCode::BAD_REQUEST,
            "授权校验失败",
            "OAuth2 state 不匹配或已过期（可能存在 CSRF 风险），请重新发起授权。",
        );
    };
    if !constant_time_eq(flow.cookie_nonce.as_bytes(), cookie_nonce.as_bytes()) {
        if let Ok(mut status_guard) = state.oauth_statuses.lock() {
            status_guard.remove(&flow.flow_id);
        }
        return clear(oauth_html_response(
            StatusCode::FORBIDDEN,
            "授权校验失败",
            "OAuth2 回调与发起浏览器不匹配，已拒绝绑定。",
        ));
    }
    if flow.created_at.elapsed().as_secs() > 600 {
        return fail_flow(
            &flow.flow_id,
            flow.user_id,
            flow.provider,
            StatusCode::BAD_REQUEST,
            "授权超时",
            "OAuth2 授权超时，请重新发起".to_owned(),
            "请回到 RustMail 重新发起登录。",
        );
    }
    if let Some(err) = q.error {
        let msg = format!("OAuth2 服务商返回错误：{err}");
        return fail_flow(
            &flow.flow_id,
            flow.user_id,
            flow.provider,
            StatusCode::BAD_REQUEST,
            "授权被拒绝",
            msg.clone(),
            &msg,
        );
    }
    let Some(code) = q.code.filter(|c| !c.is_empty()) else {
        return fail_flow(
            &flow.flow_id,
            flow.user_id,
            flow.provider,
            StatusCode::BAD_REQUEST,
            "授权失败",
            "缺少授权码 code。".to_owned(),
            "缺少授权码 code。",
        );
    };
    let Some(endpoint) = endpoint_for_provider(&flow.provider) else {
        return fail_flow(
            &flow.flow_id,
            flow.user_id,
            flow.provider,
            StatusCode::BAD_REQUEST,
            "授权失败",
            "不支持的提供商。".to_owned(),
            "不支持的提供商。",
        );
    };

    let requested_scope = endpoint.scopes.join(" ");
    match exchange_code_with_scope(
        endpoint.token_url,
        &flow.client_id,
        flow.client_secret.as_deref(),
        &code,
        &flow.redirect_uri,
        &flow.verifier,
        Some(&requested_scope),
    )
    .await
    {
        Ok(tok) => {
            let result_id = format!("oa-{}", Uuid::new_v4().simple());
            let expires_at = Utc::now().timestamp() + tok.expires_in.unwrap_or(3600);
            let has_refresh = tok.refresh_token.is_some();
            let owner_uid = flow.user_id.clone();
            let queue_full = if let Ok(mut guard) = state.oauth_results.lock() {
                guard.retain(|_, r| r.created_at.elapsed().as_secs() < 600);
                if guard.len() >= MAX_MAILBOX_OAUTH_ENTRIES {
                    true
                } else {
                    guard.insert(
                        result_id.clone(),
                        CompletedOAuthResult {
                            user_id: flow.user_id,
                            provider: flow.provider.clone(),
                            client_id: flow.client_id,
                            used_shared_client: flow.used_shared_client,
                            client_secret: flow.client_secret,
                            access_token: tok.access_token,
                            refresh_token: tok.refresh_token,
                            expires_at,
                            created_at: Instant::now(),
                        },
                    );
                    false
                }
            } else {
                false
            };
            if queue_full {
                return fail_flow(
                    &flow.flow_id,
                    owner_uid,
                    flow.provider,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "授权队列已满",
                    "授权队列已满，请稍后重试。".to_owned(),
                    "请稍后重试。",
                );
            }
            let authorized_email = tok.id_token.as_deref().and_then(extract_id_token_email);
            let granted_scope = tok.scope.as_deref().unwrap_or("");
            let mut ok_msg = match authorized_email.as_deref() {
                Some(em) => format!("OAuth2 授权成功（授权账号：{em}）"),
                None => "OAuth2 授权成功，可测试连接或保存账号".to_owned(),
            };
            if flow.provider == "outlook"
                && !granted_scope.is_empty()
                && !granted_scope
                    .to_ascii_lowercase()
                    .contains("imap.accessasuser.all")
            {
                ok_msg.push_str(&format!(
                    "；警告：令牌未包含 IMAP.AccessAsUser.All（实际 scope：{granted_scope}）"
                ));
            }
            tracing::info!(
                provider = %flow.provider,
                authorized_email = ?authorized_email,
                granted_scope = %granted_scope,
                has_refresh,
                expires_in = ?tok.expires_in,
                "mailbox OAuth2 token exchanged"
            );
            set_oauth_flow_status(
                &state,
                &flow.flow_id,
                "succeeded",
                Some(result_id.clone()),
                ok_msg.clone(),
                authorized_email.clone(),
            );
            state.emit_to(
                owner_uid,
                ServerEvent::OAuthFinished {
                    ok: true,
                    result_id: Some(result_id),
                    provider: flow.provider,
                    message: ok_msg,
                    authorized_email,
                },
            );
            clear(oauth_html_response(
                StatusCode::OK,
                "授权成功",
                "已将加密凭据传回 RustMail。",
            ))
        }
        Err(e) => {
            let msg = format!("换取令牌失败：{e}");
            fail_flow(
                &flow.flow_id,
                flow.user_id,
                flow.provider,
                StatusCode::BAD_GATEWAY,
                "授权失败",
                msg.clone(),
                &msg,
            )
        }
    }
}
