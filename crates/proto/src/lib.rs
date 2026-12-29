pub mod campaign;
pub mod imap;
pub mod oauth;
pub mod pop3;
pub mod service;
pub mod smtp;
pub mod tls;
pub mod tracking;
pub mod update;
pub mod utf7;

use rustmail_core::model::ComposeDraft;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("connection failed: {0}")]
    Connection(String),
    #[error("authentication failed: {0}")]
    Auth(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("smtp reply {code}: {message}")]
    SmtpReply { code: u16, message: String },
    #[error("unsupported operation: {0}")]
    Unsupported(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    ImplicitTls,
    StartTls,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    PasswordOrAuthCode,
    #[serde(rename = "oauth2", alias = "o_auth2")]
    OAuth2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub domains: &'static [&'static str],
    pub imap_host: &'static str,
    pub imap_port: u16,
    pub imap_tls: TlsMode,
    pub pop3_host: &'static str,
    pub pop3_port: u16,
    pub pop3_tls: TlsMode,
    pub smtp_host: &'static str,
    pub smtp_port: u16,
    pub smtp_tls: TlsMode,
    pub auth: AuthKind,
}

pub const PROVIDER_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "qq",
        label: "QQ 个人邮箱",
        domains: &["qq.com", "foxmail.com"],
        imap_host: "imap.qq.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.qq.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.qq.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "netease_163",
        label: "网易 163 邮箱",
        domains: &["163.com"],
        imap_host: "imap.163.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.163.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.163.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "netease_126",
        label: "网易 126 邮箱",
        domains: &["126.com"],
        imap_host: "imap.126.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.126.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.126.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "netease_yeah",
        label: "网易 Yeah 邮箱",
        domains: &["yeah.net"],
        imap_host: "imap.yeah.net",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.yeah.net",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.yeah.net",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "tencent_exmail",
        label: "腾讯企业邮箱",
        domains: &["exmail.qq.com"],
        imap_host: "imap.exmail.qq.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.exmail.qq.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.exmail.qq.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "netease_qiye",
        label: "网易企业邮箱",
        domains: &["qiye.163.com"],
        imap_host: "imap.qiye.163.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.qiye.163.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.qiye.163.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "aliyun_mail",
        label: "阿里企业邮箱",
        domains: &["qiye.aliyun.com", "aliyun.com"],
        imap_host: "imap.qiye.aliyun.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.qiye.aliyun.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.qiye.aliyun.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "feishu",
        label: "飞书邮箱",
        domains: &["feishu.cn"],
        imap_host: "imap.feishu.cn",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.feishu.cn",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.feishu.cn",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "icloud",
        label: "Apple iCloud",
        domains: &["icloud.com", "me.com", "mac.com"],
        imap_host: "imap.mail.me.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.mail.me.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.mail.me.com",
        smtp_port: 587,
        smtp_tls: TlsMode::StartTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "sina",
        label: "新浪邮箱",
        domains: &["sina.com", "sina.cn", "vip.sina.com"],
        imap_host: "imap.sina.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.sina.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.sina.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::PasswordOrAuthCode,
    },
    ProviderPreset {
        id: "gmail",
        label: "Google Gmail",
        domains: &["gmail.com", "googlemail.com"],
        imap_host: "imap.gmail.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "pop.gmail.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.gmail.com",
        smtp_port: 465,
        smtp_tls: TlsMode::ImplicitTls,
        auth: AuthKind::OAuth2,
    },
    ProviderPreset {
        id: "outlook",
        label: "Microsoft Outlook",
        domains: &["outlook.com", "hotmail.com", "live.com", "msn.com"],
        imap_host: "outlook.office365.com",
        imap_port: 993,
        imap_tls: TlsMode::ImplicitTls,
        pop3_host: "outlook.office365.com",
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "smtp.office365.com",
        smtp_port: 587,
        smtp_tls: TlsMode::StartTls,
        auth: AuthKind::OAuth2,
    },
];

/// Matches an email address domain against built-in provider presets.
pub fn match_preset_for_email(email: &str) -> Option<&'static ProviderPreset> {
    let domain = email.trim().rsplit_once('@')?.1.to_ascii_lowercase();
    PROVIDER_PRESETS
        .iter()
        .find(|p| p.domains.iter().any(|d| *d == domain))
}

/// Matches a DNS MX host against built-in enterprise/cloud mail provider presets.
pub fn match_preset_for_mx(mx_host: &str) -> Option<&'static ProviderPreset> {
    let host = mx_host.trim().trim_end_matches('.').to_ascii_lowercase();
    let ends_with_any = |suffixes: &[&str]| {
        suffixes
            .iter()
            .any(|s| host == *s || host.ends_with(&format!(".{s}")))
    };
    let id = if ends_with_any(&["qq.com"]) {
        "tencent_exmail"
    } else if ends_with_any(&["mxhichina.com", "qiye.aliyun.com", "aliyun.com"]) {
        "aliyun_mail"
    } else if ends_with_any(&["qiye.163.com", "mxmail.netease.com", "icoremail.net"]) {
        "netease_qiye"
    } else if ends_with_any(&["feishu.cn", "larksuite.com"]) {
        "feishu"
    } else if ends_with_any(&["google.com", "googlemail.com"]) {
        "gmail"
    } else if ends_with_any(&["protection.outlook.com", "outlook.com"]) {
        "outlook"
    } else if ends_with_any(&["icloud.com", "me.com"]) {
        "icloud"
    } else {
        return None;
    };
    preset_by_id(id)
}

/// Looks up a built-in provider preset by stable identifier (used for enterprise custom domains).
pub fn preset_by_id(id: &str) -> Option<&'static ProviderPreset> {
    PROVIDER_PRESETS.iter().find(|p| p.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedFolder {
    pub remote_name: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncBatch {
    pub raw_messages: Vec<(String, Vec<u8>)>,
    pub uid_validity: Option<u32>,
    pub highest_modseq: Option<u64>,
}

/// Outbound transport contract.
pub trait MailTransport: Send + Sync {
    fn send_draft(
        &self,
        draft: &ComposeDraft,
    ) -> impl std::future::Future<Output = Result<String, ProtoError>> + Send;
}

/// Inbound folder/message sync contract.
pub trait MailSyncClient: Send + Sync {
    fn list_folders(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Vec<SyncedFolder>, ProtoError>> + Send;

    fn sync_folder(
        &mut self,
        remote_folder: &str,
        since_uid: Option<&str>,
    ) -> impl std::future::Future<Output = Result<SyncBatch, ProtoError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_email_providers_case_insensitively() {
        let qq = match_preset_for_email("Sales@QQ.COM").unwrap();
        assert_eq!(qq.id, "qq");
        assert_eq!(qq.imap_host, "imap.qq.com");

        let gmail = match_preset_for_email("ming@gmail.com").unwrap();
        assert_eq!(gmail.id, "gmail");
        assert_eq!(gmail.auth, AuthKind::OAuth2);

        let outlook = match_preset_for_email("alex@outlook.com").unwrap();
        assert_eq!(outlook.id, "outlook");
        assert_eq!(outlook.smtp_tls, TlsMode::StartTls);

        let netease = match_preset_for_email("hr@163.com").unwrap();
        assert_eq!(netease.id, "netease_163");

        let netease126 = match_preset_for_email("hr@126.com").unwrap();
        assert_eq!(netease126.id, "netease_126");
        assert_eq!(netease126.imap_host, "imap.126.com");

        let icloud = match_preset_for_email("me@icloud.com").unwrap();
        assert_eq!(icloud.id, "icloud");
        assert_eq!(icloud.imap_host, "imap.mail.me.com");
        assert_eq!(icloud.smtp_port, 587);
        assert_eq!(icloud.smtp_tls, TlsMode::StartTls);

        let feishu = match_preset_for_email("ops@feishu.cn").unwrap();
        assert_eq!(feishu.id, "feishu");

        assert_eq!(
            match_preset_for_mx("mxbiz1.qq.com.").unwrap().id,
            "tencent_exmail"
        );
        assert_eq!(
            match_preset_for_mx("mxn.mxhichina.com.").unwrap().id,
            "aliyun_mail"
        );
        assert_eq!(
            match_preset_for_mx("qiye163mx01.mxmail.netease.com.")
                .unwrap()
                .id,
            "netease_qiye"
        );
        assert_eq!(
            match_preset_for_mx("aspmx.l.google.com.").unwrap().id,
            "gmail"
        );
        assert_eq!(
            match_preset_for_mx("foo.mail.protection.outlook.com.")
                .unwrap()
                .id,
            "outlook"
        );
        assert_eq!(match_preset_for_mx("mx1.feishu.cn.").unwrap().id, "feishu");
        assert!(match_preset_for_mx("mail.custom-corp.example.").is_none());

        assert!(match_preset_for_email("user@custom-company.example").is_none());
        assert!(match_preset_for_email("not-an-email").is_none());
    }
}
