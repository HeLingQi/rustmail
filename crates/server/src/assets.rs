#![forbid(unsafe_code)]

use std::sync::OnceLock;

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use include_dir::{Dir, include_dir};

static FRONTEND_DIR: Dir<'_> = include_dir!("$OUT_DIR/frontend_dist");
static FRONTEND_BUILD_ID: OnceLock<String> = OnceLock::new();

pub fn frontend_build_id() -> &'static str {
    FRONTEND_BUILD_ID
        .get_or_init(|| {
            FRONTEND_DIR
                .get_file("version.json")
                .and_then(|f| serde_json::from_slice::<serde_json::Value>(f.contents()).ok())
                .and_then(|v| {
                    v.get("build_id")
                        .and_then(|b| b.as_str())
                        .map(str::to_owned)
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "dev".to_owned())
        })
        .as_str()
}

const PRIVACY_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>RustMail 隐私权政策 / Privacy Policy</title>
  <style>html,body{margin:0;padding:0;background:#f8fafc;color:#1f2937;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI','Noto Sans CJK SC',sans-serif;line-height:1.7}main{max-width:760px;margin:40px auto;padding:32px;background:#fff;border:1px solid #e5e7eb;border-radius:12px}header{display:flex;align-items:center;gap:12px;margin-bottom:24px;padding-bottom:16px;border-bottom:1px solid #e5e7eb}header img{border-radius:8px}h1{font-size:22px;margin:0}h2{font-size:16px;margin:24px 0 8px;color:#111827}p,li{font-size:14px;color:#374151}ul{padding-left:20px;margin:8px 0}a{color:#1570d8;text-decoration:none}a:hover{text-decoration:underline}footer{margin-top:28px;padding-top:16px;border-top:1px solid #e5e7eb;font-size:13px;color:#6b7280;display:flex;gap:16px;flex-wrap:wrap}</style>
</head>
<body>
  <main>
    <header>
      <img src="/logo.png" alt="RustMail" width="36" height="36">
      <div>
        <h1>RustMail 隐私权政策 / Privacy Policy</h1>
        <p style="margin:0;font-size:12px;color:#6b7280">生效日期 / Effective Date: 2026-12-29</p>
      </div>
    </header>
    <p>RustMail 是自托管网页邮箱客户端（Self-hosted Webmail Client），用于帮助用户统一收发、检索和管理其本人授权接入的电子邮件账号。</p>
    <h2>1. 数据收集与使用范围</h2>
    <ul>
      <li>仅在用户主动发起授权后，通过 OAuth2（包括 Google Gmail <code>https://mail.google.com/</code> 及 Microsoft Outlook IMAP/SMTP 权限）或用户显式提供的 IMAP/SMTP 凭据，同步和收发邮件。</li>
      <li>邮件数据、文件夹与附件仅用于向当前登录用户提供邮箱客户端核心功能（阅读、搜索、撰写、回复、发送与管理邮件）。</li>
      <li>不会向任何第三方出售、出租或共享用户邮件数据，也不将其用于广告投放、用户画像或训练通用 AI 模型。</li>
    </ul>
    <h2>2. 存储与安全</h2>
    <ul>
      <li>所有 OAuth2 令牌与邮箱凭据均使用实例主密钥经 AES-256-GCM 加密后存储于当前自托管服务器数据库中，界面不回显明文密钥。</li>
      <li>邮件正文在受限沙箱（<code>iframe sandbox</code>）中渲染，外部图片默认经由本服务器代理拉取，避免向发件方暴露客户端真实 IP。</li>
    </ul>
    <h2>3. Google API Services User Data Policy (Limited Use)</h2>
    <p>RustMail's use and transfer to any other app of information received from Google APIs will adhere to the <a href="https://developers.google.com/terms/api-services-user-data-policy" rel="noopener noreferrer" target="_blank">Google API Services User Data Policy</a>, including the Limited Use requirements.</p>
    <h2>4. 授权撤销与数据删除</h2>
    <ul>
      <li>用户可随时在 RustMail「设置」中删除已绑定的邮箱账号及其本地邮件数据。</li>
      <li>用户也可随时前往 <a href="https://myaccount.google.com/permissions" rel="noopener noreferrer" target="_blank">Google 账号权限管理</a> 或 Microsoft 账户安全设置撤销对 RustMail 的授权。</li>
    </ul>
    <footer>
      <a href="/">返回首页 / Home</a>
      <a href="/terms">服务条款 / Terms of Service</a>
    </footer>
  </main>
</body>
</html>"#;

const TERMS_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>RustMail 服务条款 / Terms of Service</title>
  <style>html,body{margin:0;padding:0;background:#f8fafc;color:#1f2937;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI','Noto Sans CJK SC',sans-serif;line-height:1.7}main{max-width:760px;margin:40px auto;padding:32px;background:#fff;border:1px solid #e5e7eb;border-radius:12px}header{display:flex;align-items:center;gap:12px;margin-bottom:24px;padding-bottom:16px;border-bottom:1px solid #e5e7eb}header img{border-radius:8px}h1{font-size:22px;margin:0}h2{font-size:16px;margin:24px 0 8px;color:#111827}p,li{font-size:14px;color:#374151}ul{padding-left:20px;margin:8px 0}a{color:#1570d8;text-decoration:none}a:hover{text-decoration:underline}footer{margin-top:28px;padding-top:16px;border-top:1px solid #e5e7eb;font-size:13px;color:#6b7280;display:flex;gap:16px;flex-wrap:wrap}</style>
</head>
<body>
  <main>
    <header>
      <img src="/logo.png" alt="RustMail" width="36" height="36">
      <div>
        <h1>RustMail 服务条款 / Terms of Service</h1>
        <p style="margin:0;font-size:12px;color:#6b7280">生效日期 / Effective Date: 2026-12-29</p>
      </div>
    </header>
    <p>欢迎使用 RustMail。访问或使用本自托管邮箱客户端即表示您同意以下条款。</p>
    <h2>1. 服务范围</h2>
    <p>RustMail is a self-hosted webmail client provided strictly for authorized users to access and manage their own email accounts via IMAP, SMTP, POP3, and OAuth2.</p>
    <h2>2. 合规使用与账号责任</h2>
    <ul>
      <li>您仅可接入本人拥有或已获明确授权的邮箱账号，并妥善保管登录凭据。</li>
      <li>禁止将本服务用于发送垃圾邮件、钓鱼攻击、恶意传播或其他违反法律法规及上游邮件服务商条款的行为。</li>
    </ul>
    <h2>3. 免责与终止使用</h2>
    <ul>
      <li>本服务按“现状”提供，不对上游邮件服务商（如 Google、Microsoft 等）的可用性、限流或策略变更作保证。</li>
      <li>您可随时停止使用、删除本地绑定账号或在上游服务商撤销授权；管理员也可因安全或合规原因中止异常账号访问。</li>
    </ul>
    <footer>
      <a href="/">返回首页 / Home</a>
      <a href="/privacy">隐私权政策 / Privacy Policy</a>
    </footer>
  </main>
</body>
</html>"#;

fn html_page(body: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600"),
            ),
        ],
        body,
    )
        .into_response()
}

pub async fn serve_privacy() -> Response {
    html_page(PRIVACY_HTML)
}

pub async fn serve_terms() -> Response {
    html_page(TERMS_HTML)
}

pub async fn serve_spa(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    if raw_path.starts_with("api/") || raw_path == "api" || raw_path == "mcp" {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }

    if !raw_path.is_empty()
        && !raw_path.contains("..")
        && let Some(file) = FRONTEND_DIR.get_file(raw_path)
    {
        let mime = content_type_for_path(raw_path);
        let cache = if raw_path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else if matches!(
            raw_path,
            "index.html" | "sw.js" | "manifest.webmanifest" | "version.json"
        ) {
            "no-store, no-cache, must-revalidate"
        } else {
            "public, max-age=3600"
        };
        return (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static(mime)),
                (CACHE_CONTROL, HeaderValue::from_static(cache)),
            ],
            file.contents(),
        )
            .into_response();
    }

    let Some(index) = FRONTEND_DIR.get_file("index.html") else {
        return (StatusCode::NOT_FOUND, "frontend index.html missing").into_response();
    };
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("no-store, no-cache, must-revalidate"),
            ),
        ],
        index.contents(),
    )
        .into_response()
}

fn content_type_for_path(path: &str) -> &'static str {
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}
