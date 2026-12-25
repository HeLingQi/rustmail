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

pub async fn run_ai_assist(
    settings: &AiSettings,
    kind: AiAssistKind,
    subject: &str,
    body: &str,
) -> Result<AiAssistResult, AiError> {
    let base = settings.llm_base_url.trim().trim_end_matches('/');
    let api_key = settings.llm_api_key.trim();
    if base.is_empty() || api_key.is_empty() {
        return Ok(offline_assist(kind, subject, body));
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

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| AiError::Http(e.to_string()))?;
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
