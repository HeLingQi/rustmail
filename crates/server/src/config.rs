#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default)]
    pub server: HttpConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub tracking: TrackingServerSettings,
    #[serde(default)]
    pub mcp: McpServerSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpConfig {
    #[serde(default = "default_bind_addr")]
    pub bind_addr: String,
    #[serde(default = "default_public_base_url")]
    pub public_base_url: String,
    #[serde(default)]
    pub trust_proxy: bool,
    #[serde(default)]
    pub allow_private_mail_hosts: bool,
    #[serde(default)]
    pub tls: Option<TlsConfig>,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            bind_addr: default_bind_addr(),
            public_base_url: default_public_base_url(),
            trust_proxy: false,
            allow_private_mail_hosts: false,
            tls: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsConfig {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default)]
    pub master_key_file: Option<PathBuf>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            master_key_file: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct OAuthConnectConfig {
    #[serde(default = "default_oauth_issuer")]
    pub issuer: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub redirect_uri: String,
    #[serde(default = "default_oauth_scope")]
    pub scope: String,
    #[serde(default)]
    pub admin_uids: Vec<u64>,
    #[serde(default)]
    pub allowed_uids: Vec<u64>,
}

impl std::fmt::Debug for OAuthConnectConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthConnectConfig")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &if self.client_secret.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("redirect_uri", &self.redirect_uri)
            .field("scope", &self.scope)
            .field("admin_uids", &self.admin_uids)
            .field("allowed_uids", &self.allowed_uids)
            .finish()
    }
}

impl Default for OAuthConnectConfig {
    fn default() -> Self {
        Self {
            issuer: default_oauth_issuer(),
            client_id: String::new(),
            client_secret: String::new(),
            redirect_uri: String::new(),
            scope: default_oauth_scope(),
            admin_uids: Vec::new(),
            allowed_uids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    #[serde(default = "default_session_ttl_hours")]
    pub session_ttl_hours: u64,
    #[serde(default = "default_cookie_secure")]
    pub cookie_secure: String,
    #[serde(default)]
    pub oauth: OAuthConnectConfig,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            session_ttl_hours: default_session_ttl_hours(),
            cookie_secure: default_cookie_secure(),
            oauth: OAuthConnectConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default = "default_sync_interval_mins")]
    pub auto_sync_interval_mins: u32,
    #[serde(default = "default_true")]
    pub imap_idle_enabled: bool,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            auto_sync_interval_mins: default_sync_interval_mins(),
            imap_idle_enabled: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TrackingServerSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub signing_secret: String,
    #[serde(default = "default_self_open_grace")]
    pub self_open_grace_secs: i64,
}

impl std::fmt::Debug for TrackingServerSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrackingServerSettings")
            .field("enabled", &self.enabled)
            .field(
                "signing_secret",
                &if self.signing_secret.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("self_open_grace_secs", &self.self_open_grace_secs)
            .finish()
    }
}

impl Default for TrackingServerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            signing_secret: String::new(),
            self_open_grace_secs: default_self_open_grace(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct McpServerSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub bearer_token: String,
    #[serde(default)]
    pub owner_user_id: String,
    #[serde(default = "default_true")]
    pub loopback_only: bool,
}

impl std::fmt::Debug for McpServerSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServerSettings")
            .field("enabled", &self.enabled)
            .field(
                "bearer_token",
                &if self.bearer_token.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("owner_user_id", &self.owner_user_id)
            .field("loopback_only", &self.loopback_only)
            .finish()
    }
}

impl Default for McpServerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bearer_token: String::new(),
            owner_user_id: String::new(),
            loopback_only: true,
        }
    }
}

fn default_bind_addr() -> String {
    "0.0.0.0:8080".into()
}
fn default_public_base_url() -> String {
    "http://localhost:8080".into()
}
fn default_data_dir() -> PathBuf {
    PathBuf::from("./data")
}
fn default_oauth_issuer() -> String {
    "https://connect.helingqi.com".into()
}
fn default_oauth_scope() -> String {
    "user.read".into()
}
fn default_session_ttl_hours() -> u64 {
    168
}
fn default_cookie_secure() -> String {
    "auto".into()
}
fn default_sync_interval_mins() -> u32 {
    5
}
fn default_self_open_grace() -> i64 {
    60
}
fn default_true() -> bool {
    true
}

fn parse_uid_list(raw: &str) -> Vec<u64> {
    raw.split([',', ' ', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok().filter(|&n| n > 0))
        .collect()
}

impl ServerConfig {
    pub fn load_or_default(path: Option<&Path>) -> Result<Self, String> {
        let mut cfg = if let Some(p) = path {
            let raw = fs::read_to_string(p)
                .map_err(|e| format!("读取配置文件 {} 失败：{e}", p.display()))?;
            serde_saphyr::from_str::<ServerConfig>(&raw)
                .map_err(|e| format!("解析 YAML 配置 {} 失败：{e}", p.display()))?
        } else {
            Self::default()
        };
        cfg.apply_env_overrides();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("RUSTMAIL_BIND_ADDR")
            && !v.trim().is_empty()
        {
            self.server.bind_addr = v.trim().to_owned();
        }
        if let Ok(v) = std::env::var("RUSTMAIL_PUBLIC_BASE_URL")
            && !v.trim().is_empty()
        {
            self.server.public_base_url = v.trim().trim_end_matches('/').to_owned();
        }
        if let Ok(v) = std::env::var("RUSTMAIL_DATA_DIR")
            && !v.trim().is_empty()
        {
            self.storage.data_dir = PathBuf::from(v.trim());
        }
        if let Ok(v) = std::env::var("OAUTH_ISSUER")
            && !v.trim().is_empty()
        {
            self.auth.oauth.issuer = v.trim().trim_end_matches('/').to_owned();
        }
        if let Ok(v) = std::env::var("OAUTH_CLIENT_ID")
            && !v.trim().is_empty()
        {
            self.auth.oauth.client_id = v.trim().to_owned();
        }
        if let Ok(v) = std::env::var("OAUTH_CLIENT_SECRET")
            && !v.trim().is_empty()
        {
            self.auth.oauth.client_secret = v.trim().to_owned();
        }
        if let Ok(v) = std::env::var("OAUTH_REDIRECT_URI")
            && !v.trim().is_empty()
        {
            self.auth.oauth.redirect_uri = v.trim().to_owned();
        }
        if let Ok(v) = std::env::var("OAUTH_SCOPE")
            && !v.trim().is_empty()
        {
            self.auth.oauth.scope = v.trim().to_owned();
        }
        if let Ok(v) = std::env::var("OAUTH_ADMIN_UIDS") {
            self.auth.oauth.admin_uids = parse_uid_list(&v);
        }
        if let Ok(v) = std::env::var("OAUTH_ALLOWED_UIDS") {
            self.auth.oauth.allowed_uids = parse_uid_list(&v);
        }
        if let Ok(v) = std::env::var("RUSTMAIL_ALLOW_PRIVATE_MAIL_HOSTS") {
            self.server.allow_private_mail_hosts =
                matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
        }
        if let Ok(v) = std::env::var("RUSTMAIL_MCP_OWNER_USER_ID")
            && !v.trim().is_empty()
        {
            self.mcp.owner_user_id = v.trim().to_owned();
        }
        self.server.public_base_url = self.server.public_base_url.trim_end_matches('/').to_owned();
        self.auth.oauth.issuer = self.auth.oauth.issuer.trim_end_matches('/').to_owned();
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_base()?;
        self.validate_oauth()
    }

    pub fn validate_base(&self) -> Result<(), String> {
        if self.server.bind_addr.trim().is_empty() {
            return Err("server.bind_addr 不能为空".into());
        }
        let base = self.server.public_base_url.trim();
        if !base.starts_with("http://") && !base.starts_with("https://") {
            return Err("server.public_base_url 必须以 http:// 或 https:// 开头".into());
        }
        if self.auth.session_ttl_hours == 0 || self.auth.session_ttl_hours > 24 * 365 {
            return Err("auth.session_ttl_hours 必须在 1..=8760 之间".into());
        }
        match self.auth.cookie_secure.to_ascii_lowercase().as_str() {
            "auto" | "true" | "false" => {}
            other => {
                return Err(format!(
                    "auth.cookie_secure 必须是 auto/true/false，当前为：{other}"
                ));
            }
        }
        if self.mcp.enabled && self.mcp.bearer_token.trim().is_empty() {
            return Err("启用 mcp.enabled 时必须配置 mcp.bearer_token".into());
        }
        if self.mcp.enabled && self.mcp.owner_user_id.trim().is_empty() {
            return Err("启用 mcp.enabled 时必须配置 mcp.owner_user_id 以隔离租户数据".into());
        }
        if let Some(tls) = &self.server.tls
            && (!tls.cert_file.is_file() || !tls.key_file.is_file())
        {
            return Err("server.tls.cert_file 或 key_file 不存在".into());
        }
        Ok(())
    }

    pub fn validate_oauth(&self) -> Result<(), String> {
        let oa = &self.auth.oauth;
        if !oa.issuer.starts_with("http://") && !oa.issuer.starts_with("https://") {
            return Err("OAUTH_ISSUER 必须以 http:// 或 https:// 开头".into());
        }
        if oa.client_id.trim().is_empty() {
            return Err("缺少 OAUTH_CLIENT_ID 环境变量".into());
        }
        if oa.client_secret.trim().is_empty() {
            return Err("缺少 OAUTH_CLIENT_SECRET 环境变量".into());
        }
        if !oa.redirect_uri.starts_with("http://") && !oa.redirect_uri.starts_with("https://") {
            return Err("OAUTH_REDIRECT_URI 必须为完整的 http(s):// 回调地址".into());
        }
        if oa.scope.trim().is_empty() {
            return Err("OAUTH_SCOPE 不能为空".into());
        }
        Ok(())
    }

    pub fn resolve_cookie_secure(&self) -> bool {
        match self.auth.cookie_secure.to_ascii_lowercase().as_str() {
            "true" => true,
            "false" => false,
            _ => self.server.tls.is_some() || self.server.public_base_url.starts_with("https://"),
        }
    }

    pub fn public_origin(&self) -> String {
        let base = self.server.public_base_url.trim_end_matches('/');
        if let Some((scheme, rest)) = base.split_once("://") {
            let host = rest.split('/').next().unwrap_or(rest);
            format!("{scheme}://{host}")
        } else {
            base.to_owned()
        }
    }
}

pub const EXAMPLE_CONFIG_YAML: &str = include_str!("../../../config.example.yaml");
