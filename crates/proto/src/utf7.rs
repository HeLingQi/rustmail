use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;

/// Decodes RFC 3501 Modified UTF-7 mailbox names (e.g. `&UXZO1mWHTvZZOQ-` -> `已发送`).
pub fn decode_mutf7(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'&' {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        let start = i + 1;
        let Some(rel_end) = bytes[start..].iter().position(|&b| b == b'-') else {
            out.push_str(&input[i..]);
            break;
        };
        let end = start + rel_end;
        if start == end {
            out.push('&');
        } else {
            let b64 = input[start..end].replace(',', "/");
            if let Ok(raw) = STANDARD_NO_PAD.decode(b64.as_bytes()) {
                let units: Vec<u16> = raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes(*c))
                    .collect();
                out.push_str(&String::from_utf16_lossy(&units));
            } else {
                out.push_str(&input[i..=end]);
            }
        }
        i = end + 1;
    }

    out
}

/// Encodes a mailbox name into RFC 3501 Modified UTF-7.
pub fn encode_mutf7(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut non_ascii = Vec::new();

    let flush = |buf: &mut Vec<u16>, dst: &mut String| {
        if buf.is_empty() {
            return;
        }
        let mut bytes = Vec::with_capacity(buf.len() * 2);
        for &u in buf.iter() {
            bytes.extend_from_slice(&u.to_be_bytes());
        }
        let b64 = STANDARD_NO_PAD.encode(bytes).replace('/', ",");
        dst.push('&');
        dst.push_str(&b64);
        dst.push('-');
        buf.clear();
    };

    for ch in input.chars() {
        if ch == '&' {
            flush(&mut non_ascii, &mut out);
            out.push_str("&-");
        } else if ('\x20'..='\x7e').contains(&ch) {
            flush(&mut non_ascii, &mut out);
            out.push(ch);
        } else {
            let mut u16_buf = [0u16; 2];
            non_ascii.extend_from_slice(ch.encode_utf16(&mut u16_buf));
        }
    }
    flush(&mut non_ascii, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modified_utf7_roundtrip_chinese_and_ampersand() {
        // Real RFC 3501 Modified UTF-7 fixture from Chinese IMAP servers ("其他文件夹").
        assert_eq!(decode_mutf7("&UXZO1mWHTvZZOQ-"), "其他文件夹");
        assert_eq!(encode_mutf7("其他文件夹"), "&UXZO1mWHTvZZOQ-");
        assert_eq!(decode_mutf7("R&-D/&UXZO1mWHTvZZOQ-"), "R&D/其他文件夹");
        assert_eq!(encode_mutf7("R&D/其他文件夹"), "R&-D/&UXZO1mWHTvZZOQ-");
        let sent_encoded = encode_mutf7("已发送");
        assert_eq!(decode_mutf7(&sent_encoded), "已发送");
        assert_eq!(decode_mutf7("INBOX"), "INBOX");
        assert_eq!(
            decode_mutf7(&encode_mutf7("客户往来 & 报价")),
            "客户往来 & 报价"
        );
    }
}
