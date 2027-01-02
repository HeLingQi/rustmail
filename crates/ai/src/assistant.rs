use rustmail_core::model::AiSettings;
use serde_json::json;

use crate::AiError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAssistKind {
    Summarize,
    ReplyDraft,
    TranslateZhEn,
    PolishBusiness,
}

impl AiAssistKind {
    pub fn as_slug(self) -> &'static str {
        match self {
            Self::Summarize => "summarize",
            Self::ReplyDraft => "reply_draft",
            Self::TranslateZhEn => "translate_zh_en",
            Self::PolishBusiness => "polish_business",
        }
    }

    pub fn from_slug(slug: &str) -> Self {
        match slug {
            "reply_draft" => Self::ReplyDraft,
            "translate_zh_en" => Self::TranslateZhEn,
            "polish_business" => Self::PolishBusiness,
            _ => Self::Summarize,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Summarize => "摘要",
            Self::ReplyDraft => "回复草稿",
            Self::TranslateZhEn => "中英互译",
            Self::PolishBusiness => "商务润色",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiAssistResult {
    pub output: String,
    pub used_remote_llm: bool,
    pub model_label: String,
}

fn is_forbidden_llm_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || oct[0] == 0
                || (oct[0] == 100 && (64..=127).contains(&oct[1]))
                || (oct[0] == 192 && oct[1] == 0 && oct[2] == 0)
                || (oct[0] == 198 && (oct[1] == 18 || oct[1] == 19))
                || oct[0] >= 240
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4() {
                return is_forbidden_llm_ip(std::net::IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] & 0xffc0) == 0xfec0
                || (seg[0] == 0x0064
                    && seg[1] == 0xff9b
                    && ((seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0)
                        || seg[2] == 0x0001))
                || (seg[0] == 0
                    && seg[1] == 0
                    && seg[2] == 0
                    && seg[3] == 0
                    && seg[4] == 0xffff
                    && seg[5] == 0)
                || seg[0] == 0x2002
                || (seg[0] == 0x2001 && (seg[1] == 0x0000 || seg[1] == 0x0db8))
        }
    }
}

pub async fn run_ai_assist(
    settings: &AiSettings,
    kind: AiAssistKind,
    subject: &str,
    body: &str,
) -> Result<AiAssistResult, AiError> {
    run_ai_assist_with_policy(settings, kind, subject, body, true).await
}

pub async fn run_ai_assist_with_policy(
    settings: &AiSettings,
    kind: AiAssistKind,
    subject: &str,
    body: &str,
    allow_private: bool,
) -> Result<AiAssistResult, AiError> {
    let base = settings.llm_base_url.trim().trim_end_matches('/');
    let api_key = settings.llm_api_key.trim();
    if base.is_empty() || api_key.is_empty() {
        return Ok(offline_assist(kind, subject, body));
    }
    let lower_base = base.to_ascii_lowercase();
    if (!lower_base.starts_with("http://") && !lower_base.starts_with("https://"))
        || base.contains(['?', '#'])
        || base.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(AiError::InvalidConfig("LLM Base URL 格式无效".into()));
    }
    let parsed = reqwest::Url::parse(base)
        .map_err(|e| AiError::InvalidConfig(format!("LLM Base URL 格式无效：{e}")))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| AiError::InvalidConfig("LLM Base URL 缺少主机名".into()))?
        .trim_matches(['[', ']'])
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(80);
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20));
    if !allow_private {
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| AiError::Http(format!("LLM DNS 解析失败：{e}")))?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| is_forbidden_llm_ip(a.ip())) {
            return Err(AiError::InvalidConfig(
                "禁止 LLM 请求连接到内网、环回或元数据地址".into(),
            ));
        }
        // Pin resolved public IPs to prevent DNS rebinding TOCTOU between validation and connect.
        builder = builder.resolve_to_addrs(&host, &addrs);
    }

    let model = if settings.llm_model.trim().is_empty() {
        "gpt-4o-mini"
    } else {
        settings.llm_model.trim()
    };
    let instruction = match kind {
        AiAssistKind::Summarize => "请用简洁中文列出这封邮件的核心要点与待办事项。",
        AiAssistKind::ReplyDraft => "请基于邮件内容起草一封专业礼貌的中文回复草稿。",
        AiAssistKind::TranslateZhEn => {
            "若正文以中文为主请译为地道商务英文，若以英文为主请译为自然中文。"
        }
        AiAssistKind::PolishBusiness => "请将以下邮件正文润色为清晰、得体的商务沟通表达。",
    };

    let client = builder.build().map_err(|e| AiError::Http(e.to_string()))?;
    let resp = client
        .post(format!("{base}/chat/completions"))
        .bearer_auth(api_key)
        .json(&json!({
            "model": model,
            "messages": [
                { "role": "system", "content": instruction },
                { "role": "user", "content": format!("主题：{subject}\n\n{body}") }
            ]
        }))
        .send()
        .await
        .map_err(|e| AiError::Http(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(AiError::Http(format!(
            "LLM API 返回 HTTP {}",
            resp.status()
        )));
    }
    let payload: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AiError::Http(e.to_string()))?;
    let output = payload["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| AiError::Http("LLM 响应缺少 choices[0].message.content".into()))?
        .trim()
        .to_owned();
    Ok(AiAssistResult {
        output,
        used_remote_llm: true,
        model_label: model.to_owned(),
    })
}

pub fn offline_assist(kind: AiAssistKind, subject: &str, body: &str) -> AiAssistResult {
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let preview: String = lines.iter().take(3).copied().collect::<Vec<_>>().join("；");
    let output = match kind {
        AiAssistKind::Summarize => format!(
            "【离线摘要】主题：{subject}\n关键内容：{}\n（未配置远程 LLM，已使用本地规则提取）",
            if preview.is_empty() {
                "无正文内容"
            } else {
                &preview
            }
        ),
        AiAssistKind::ReplyDraft => format!(
            "您好，\n\n感谢您关于「{subject}」的来信。我们已收到相关需求并正在核对细节，稍后将第一时间为您同步具体安排。\n\n顺祝商祺"
        ),
        AiAssistKind::TranslateZhEn => format!(
            "[Offline Preview · 请配置 LLM API 获取高质量互译]\nSubject: {subject}\n{preview}"
        ),
        AiAssistKind::PolishBusiness => format!(
            "您好：\n\n关于「{subject}」，特此同步以下信息：\n{}\n\n如有任何疑问，欢迎随时与我们联系。",
            body.trim()
        ),
    };
    AiAssistResult {
        output,
        used_remote_llm: false,
        model_label: "本地离线辅助引擎".into(),
    }
}
