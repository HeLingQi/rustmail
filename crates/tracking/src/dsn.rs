#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BounceReport {
    pub original_message_id: Option<String>,
    pub final_recipient: Option<String>,
    pub status_code: Option<String>,
    pub diagnostic_code: Option<String>,
    pub action: String,
    pub is_permanent: bool,
}

/// Parses RFC 3464 Delivery Status Notifications (`message/delivery-status`)
/// and common mailer-daemon bounce reports.
pub fn parse_dsn_bounce(raw_email: &[u8]) -> Option<BounceReport> {
    let text = String::from_utf8_lossy(raw_email);
    let lower = text.to_ascii_lowercase();

    let is_dsn = lower.contains("message/delivery-status")
        || lower.contains("report-type=delivery-status")
        || ((lower.contains("mailer-daemon") || lower.contains("postmaster"))
            && (lower.contains("undeliver")
                || lower.contains("delivery status")
                || lower.contains("退信")
                || lower.contains("投递失败")));
    if !is_dsn {
        return None;
    }

    let action = extract_header_value(&text, "Action")
        .unwrap_or_else(|| "failed".into())
        .to_ascii_lowercase();
    let status_code = extract_header_value(&text, "Status");
    let final_recipient = extract_header_value(&text, "Final-Recipient")
        .or_else(|| extract_header_value(&text, "Original-Recipient"))
        .map(|raw| {
            raw.split_once(';')
                .map(|(_, addr)| addr)
                .unwrap_or(&raw)
                .trim()
                .trim_matches(['<', '>'])
                .to_owned()
        })
        .filter(|s| !s.is_empty());
    let diagnostic_code = extract_header_value(&text, "Diagnostic-Code");

    let original_message_id = extract_header_value(&text, "Original-Message-ID")
        .or_else(|| extract_embedded_message_id(&text))
        .or_else(|| extract_header_value(&text, "In-Reply-To"));

    let is_permanent = action == "failed"
        || status_code
            .as_deref()
            .is_some_and(|s| s.trim_start().starts_with('5'));

    Some(BounceReport {
        original_message_id,
        final_recipient,
        status_code,
        diagnostic_code,
        action,
        is_permanent,
    })
}

fn extract_header_value(text: &str, name: &str) -> Option<String> {
    let prefix = format!("{}:", name.to_ascii_lowercase());
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
        {
            let mut val = trimmed[prefix.len()..].trim().to_owned();
            for cont in &lines[idx + 1..] {
                let c = cont.trim_end_matches('\r');
                if c.starts_with(' ') || c.starts_with('\t') {
                    val.push(' ');
                    val.push_str(c.trim());
                } else {
                    break;
                }
            }
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn extract_embedded_message_id(text: &str) -> Option<String> {
    let marker = "message/rfc822";
    let lower = text.to_ascii_lowercase();
    let idx = lower.find(marker)?;
    extract_header_value(&text[idx..], "Message-ID")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3464_and_chinese_bounce_reports() {
        let dsn = b"From: MAILER-DAEMON@example.com\r\n\
Subject: Delivery Status Notification (Failure)\r\n\
Content-Type: multipart/report; report-type=delivery-status; boundary=\"b\"\r\n\r\n\
--b\r\n\
Content-Type: message/delivery-status\r\n\r\n\
Action: failed\r\n\
Status: 5.1.1\r\n\
Final-Recipient: rfc822; bad@example.com\r\n\
Diagnostic-Code: smtp; 550 5.1.1 user unknown\r\n\
 Original host rejected\r\n\r\n\
--b\r\n\
Content-Type: message/rfc822\r\n\r\n\
Message-ID: <orig-123@rustmail.local>\r\n\
Subject: Quote\r\n\r\n\
--b--\r\n";

        let rep = parse_dsn_bounce(dsn).unwrap();
        assert!(rep.is_permanent);
        assert_eq!(rep.action, "failed");
        assert_eq!(rep.status_code.as_deref(), Some("5.1.1"));
        assert_eq!(rep.final_recipient.as_deref(), Some("bad@example.com"));
        assert_eq!(
            rep.original_message_id.as_deref(),
            Some("<orig-123@rustmail.local>")
        );
        assert!(rep.diagnostic_code.unwrap().contains("550 5.1.1"));

        let cn_bounce = b"From: postmaster@example.com\r\nSubject: \xe7\xb3\xbb\xe7\xbb\x9f\xe9\x80\x80\xe4\xbf\xa1\r\nIn-Reply-To: <cn-1@example.com>\r\n\r\n\xe6\x8a\x95\xe9\x80\x92\xe5\xa4\xb1\xe8\xb4\xa5";
        let rep_cn = parse_dsn_bounce(cn_bounce).unwrap();
        assert_eq!(
            rep_cn.original_message_id.as_deref(),
            Some("<cn-1@example.com>")
        );

        let normal = b"From: a@example.com\r\nSubject: Hello\r\n\r\nHi there";
        assert!(parse_dsn_bounce(normal).is_none());
    }
}
