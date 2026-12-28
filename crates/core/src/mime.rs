use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address;
use mail_parser::MessageParser;

use crate::error::CoreError;
use crate::model::ComposeDraft;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAttachment {
    pub filename: String,
    pub content_type: String,
    pub content_id: Option<String>,
    pub is_inline: bool,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEmail {
    pub message_id: String,
    pub in_reply_to: Option<String>,
    pub from_name: String,
    pub from_addr: String,
    pub to_addrs: Vec<String>,
    pub cc_addrs: Vec<String>,
    pub subject: String,
    pub text_body: String,
    pub html_body: Option<String>,
    pub sent_at: i64,
    pub attachments: Vec<ParsedAttachment>,
}

/// Parses raw RFC 5322 bytes using `mail-parser` (`full_encoding` enabled for GBK/GB18030/Big5).
pub fn parse_raw_email(raw: &[u8]) -> Result<ParsedEmail, CoreError> {
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| CoreError::Mime("failed to parse raw email".into()))?;
    let headers = msg.headers();

    let (from_name, from_addr) = headers
        .from()
        .and_then(|list| list.first())
        .map(|mb| {
            (
                mb.name().unwrap_or("").to_owned(),
                mb.address().unwrap_or("").to_owned(),
            )
        })
        .unwrap_or_default();

    let to_addrs = headers
        .to()
        .map(|list| {
            list.mailboxes()
                .filter_map(|mb| mb.address().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let cc_addrs = headers
        .cc()
        .map(|list| {
            list.mailboxes()
                .filter_map(|mb| mb.address().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let message_id = headers.message_id().unwrap_or("").to_owned();
    let in_reply_to = headers
        .in_reply_to()
        .and_then(|list| list.first())
        .map(str::to_owned);
    let subject = headers.subject().unwrap_or("").to_owned();
    let sent_at = headers.date().map(|d| d.to_timestamp()).unwrap_or(0);

    let text_body = msg
        .text_bodies()
        .map(|c| c.into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let html_parts: Vec<String> = msg.html_bodies().map(|c| c.into_owned()).collect();
    let html_body = if html_parts.is_empty() {
        None
    } else {
        Some(html_parts.join("\n"))
    };

    let attachments = msg
        .attachments()
        .map(|part| {
            let ct = part
                .content_type()
                .map(|c| match c.subtype() {
                    Some(sub) => format!("{}/{}", c.ctype(), sub),
                    None => c.ctype().to_owned(),
                })
                .unwrap_or_else(|| "application/octet-stream".to_owned());
            ParsedAttachment {
                filename: part
                    .attachment_name()
                    .unwrap_or("attachment.bin")
                    .to_owned(),
                content_type: ct,
                content_id: part.content_id().map(str::to_owned),
                is_inline: part.is_inline(),
                data: part.decoded().into_owned(),
            }
        })
        .collect();

    Ok(ParsedEmail {
        message_id,
        in_reply_to,
        from_name,
        from_addr,
        to_addrs,
        cc_addrs,
        subject,
        text_body,
        html_body,
        sent_at,
        attachments,
    })
}

/// Builds RFC 5322 bytes from a `ComposeDraft` using `mail-builder`.
pub fn build_raw_email(draft: &ComposeDraft) -> Result<Vec<u8>, CoreError> {
    build_raw_email_with_message_id(draft, None)
}

fn validate_header_value(label: &str, val: &str) -> Result<(), CoreError> {
    if val.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(CoreError::Mime(format!(
            "invalid control character in {label}"
        )));
    }
    Ok(())
}

fn validate_content_type(ct: &str) -> Result<&str, CoreError> {
    let trimmed = ct.trim();
    validate_header_value("Content-Type", trimmed)?;
    let Some((major, minor)) = trimmed.split_once('/') else {
        return Err(CoreError::Mime(format!("invalid Content-Type: {trimmed}")));
    };
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
    };
    if !ok(major) || !ok(minor) {
        return Err(CoreError::Mime(format!("invalid Content-Type: {trimmed}")));
    }
    Ok(trimmed)
}

/// Builds RFC 5322 bytes with an optional caller-assigned `Message-ID` so sent DB rows match the wire header.
pub fn build_raw_email_with_message_id(
    draft: &ComposeDraft,
    message_id: Option<&str>,
) -> Result<Vec<u8>, CoreError> {
    let mut builder = MessageBuilder::new().subject(draft.subject.as_str());
    if let Some(mid) = message_id {
        let bare = mid.trim().trim_matches(['<', '>']);
        validate_header_value("Message-ID", bare)?;
        if !bare.is_empty() {
            builder = builder.message_id(bare);
        }
    }

    if !draft.from_addr.is_empty() {
        validate_header_value("From", &draft.from_addr)?;
        let name = (!draft.from_name.is_empty()).then_some(draft.from_name.as_str());
        builder = builder.from(Address::new_address(name, draft.from_addr.as_str()));
    }
    if !draft.to_addrs.is_empty() {
        for (_, a) in &draft.to_addrs {
            validate_header_value("To", a)?;
        }
        let items = draft
            .to_addrs
            .iter()
            .map(|(n, a)| Address::new_address((!n.is_empty()).then_some(n.as_str()), a.as_str()))
            .collect();
        builder = builder.to(Address::new_list(items));
    }
    if !draft.cc_addrs.is_empty() {
        for (_, a) in &draft.cc_addrs {
            validate_header_value("Cc", a)?;
        }
        let items = draft
            .cc_addrs
            .iter()
            .map(|(n, a)| Address::new_address((!n.is_empty()).then_some(n.as_str()), a.as_str()))
            .collect();
        builder = builder.cc(Address::new_list(items));
    }
    for (_, a) in &draft.bcc_addrs {
        validate_header_value("Bcc", a)?;
    }
    if let Some(reply_to) = draft.in_reply_to.as_deref() {
        validate_header_value("In-Reply-To", reply_to)?;
        builder = builder.in_reply_to(reply_to).references(reply_to);
    }
    if !draft.text_body.is_empty() {
        builder = builder.text_body(draft.text_body.as_str());
    }
    if let Some(html) = draft.html_body.as_deref() {
        builder = builder.html_body(html);
    }
    for att in &draft.attachments {
        let ct = validate_content_type(&att.content_type)?;
        builder = builder.attachment(ct, att.filename.as_str(), att.data.as_slice());
    }

    builder
        .write_to_vec()
        .map_err(|e| CoreError::Mime(format!("failed to build raw email: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DraftAttachment;

    #[test]
    fn build_and_parse_utf8_roundtrip_with_attachment() {
        let draft = ComposeDraft {
            from_name: "沈禾".into(),
            from_addr: "sales@example.com".into(),
            to_addrs: vec![("周明".into(), "ming@example.com".into())],
            cc_addrs: vec![("周妍".into(), "yan@example.com".into())],
            bcc_addrs: Vec::new(),
            subject: "春季选品会邀请".into(),
            text_body: "周明，您好！请查收产品目录。".into(),
            html_body: Some("<p>周明，您好！<strong>请查收产品目录。</strong></p>".into()),
            in_reply_to: Some("<orig-1@example.com>".into()),
            attachments: vec![DraftAttachment {
                filename: "catalog.txt".into(),
                content_type: "text/plain".into(),
                data: b"sample catalog bytes".to_vec(),
            }],
        };

        let raw =
            build_raw_email_with_message_id(&draft, Some("<custom-123@rustmail.local>")).unwrap();
        let raw_text = String::from_utf8_lossy(&raw);
        let refs_ok = raw_text
            .lines()
            .any(|l| l.starts_with("References:") && l.contains("orig-1@example.com"));
        assert!(refs_ok, "expected References header in:\n{raw_text}");
        let parsed = parse_raw_email(&raw).unwrap();
        assert_eq!(parsed.message_id, "custom-123@rustmail.local");
        assert_eq!(parsed.from_name, "沈禾");
        assert_eq!(parsed.from_addr, "sales@example.com");
        assert_eq!(parsed.to_addrs, vec!["ming@example.com"]);
        assert_eq!(parsed.cc_addrs, vec!["yan@example.com"]);
        assert_eq!(parsed.subject, "春季选品会邀请");
        assert!(parsed.text_body.contains("请查收产品目录"));
        assert!(parsed.html_body.as_deref().unwrap().contains("<strong>"));
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename, "catalog.txt");
        assert_eq!(parsed.attachments[0].data, b"sample catalog bytes");
    }

    #[test]
    fn decodes_gb18030_and_gbk_encoded_headers_and_body() {
        // UTF-8 "春季报价单" -> GB18030/GBK bytes encoded in RFC 2047 Base64 header & body.
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD as BASE64;

        let gbk_subject: &[u8] = &[0xB4, 0xBA, 0xBC, 0xBE, 0xB1, 0xA8, 0xBC, 0xDB, 0xB5, 0xA5]; // 春季报价单
        let gbk_body: &[u8] = &[0xD6, 0xDC, 0xC3, 0xF7, 0xC4, 0xFA, 0xBA, 0xC3]; // 周明您好

        let mut raw = Vec::new();
        raw.extend_from_slice(b"From: sales@example.com\r\n");
        raw.extend_from_slice(b"To: ming@example.com\r\n");
        raw.extend_from_slice(
            format!("Subject: =?GB18030?B?{}?=\r\n", BASE64.encode(gbk_subject)).as_bytes(),
        );
        raw.extend_from_slice(b"MIME-Version: 1.0\r\n");
        raw.extend_from_slice(b"Content-Type: text/plain; charset=\"gbk\"\r\n");
        raw.extend_from_slice(b"Content-Transfer-Encoding: base64\r\n\r\n");
        raw.extend_from_slice(BASE64.encode(gbk_body).as_bytes());
        raw.extend_from_slice(b"\r\n");

        let parsed = parse_raw_email(&raw).unwrap();
        assert_eq!(parsed.subject, "春季报价单");
        assert_eq!(parsed.text_body.trim(), "周明您好");
    }
}
