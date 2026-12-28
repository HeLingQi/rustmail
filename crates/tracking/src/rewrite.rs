use crate::TokenSigner;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewriteResult {
    pub html: String,
    pub rewritten_links: usize,
    pub pixel_injected: bool,
}

const UNSUBSCRIBE_KEYWORDS: &[&str] = &["unsubscribe", "opt-out", "optout", "退订", "取消订阅"];

pub fn is_safe_tracking_base_url(base: &str) -> bool {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '?' | '#')
        })
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

pub fn rewrite_html_for_tracking(
    html: &str,
    base_url: &str,
    track_id: &str,
    signer: &TokenSigner,
) -> RewriteResult {
    let base = base_url.trim().trim_end_matches('/');
    if !is_safe_tracking_base_url(base) {
        return RewriteResult {
            html: html.to_owned(),
            rewritten_links: 0,
            pixel_injected: false,
        };
    }
    let mut out = String::with_capacity(html.len() + 256);
    let mut rewritten_links = 0usize;
    let mut pos = 0usize;
    let bytes = html.as_bytes();
    let click_prefix = format!("{base}/c/");

    while pos < html.len() {
        let Some(rel_lt) = html[pos..].find('<') else {
            out.push_str(&html[pos..]);
            break;
        };
        let lt = pos + rel_lt;
        out.push_str(&html[pos..lt]);

        let Some(rel_gt) = html[lt..].find('>') else {
            out.push_str(&html[lt..]);
            break;
        };
        let gt = lt + rel_gt;
        let tag = &html[lt..=gt];

        let is_anchor_open = bytes
            .get(lt + 1)
            .is_some_and(|b| b.eq_ignore_ascii_case(&b'a'))
            && bytes
                .get(lt + 2)
                .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'>'));

        if !is_anchor_open {
            out.push_str(tag);
            pos = gt + 1;
            continue;
        }

        let inner_text = html[gt + 1..]
            .find("</a>")
            .or_else(|| find_ascii_ci(&html[gt + 1..], "</a>"))
            .map(|end| &html[gt + 1..gt + 1 + end])
            .unwrap_or("");

        let (new_tag, did_rewrite) =
            rewrite_anchor_tag(tag, inner_text, base, &click_prefix, track_id, signer);
        out.push_str(&new_tag);
        if did_rewrite {
            rewritten_links += 1;
        }
        pos = gt + 1;
    }

    let open_token = signer.sign_open_token(track_id);
    let pixel = format!(
        r#"<img src="{base}/o/{open_token}.gif" width="1" height="1" alt="" style="display:none;border:0;width:1px;height:1px;" />"#
    );
    let pixel_injected = true;
    if let Some(body_close) = find_ascii_ci(&out, "</body>") {
        out.insert_str(body_close, &pixel);
    } else {
        out.push_str(&pixel);
    }

    RewriteResult {
        html: out,
        rewritten_links,
        pixel_injected,
    }
}

pub fn wrap_plain_text_as_html(text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("\r\n", "<br>")
        .replace('\n', "<br>");
    format!("<html><body><p>{escaped}</p></body></html>")
}

fn rewrite_anchor_tag(
    tag: &str,
    inner_text: &str,
    base: &str,
    click_prefix: &str,
    track_id: &str,
    signer: &TokenSigner,
) -> (String, bool) {
    let Some((val_start, val_end)) = find_href_attr_value(tag) else {
        return (tag.to_owned(), false);
    };
    let raw_href = tag[val_start..val_end].trim();
    let decoded_href = raw_href.replace("&amp;", "&");
    let lower_href = decoded_href.to_ascii_lowercase();

    if !(lower_href.starts_with("http://") || lower_href.starts_with("https://")) {
        return (tag.to_owned(), false);
    }
    if decoded_href.starts_with(click_prefix) {
        return (tag.to_owned(), false);
    }
    let lower_inner = inner_text.to_lowercase();
    if UNSUBSCRIBE_KEYWORDS
        .iter()
        .any(|kw| lower_href.contains(kw) || lower_inner.contains(kw))
    {
        return (tag.to_owned(), false);
    }

    let Ok(token) = signer.sign_click_token(track_id, &decoded_href) else {
        return (tag.to_owned(), false);
    };
    let mut updated = String::with_capacity(tag.len() + token.len() + 32);
    updated.push_str(&tag[..val_start]);
    updated.push_str(&format!("{base}/c/{token}"));
    updated.push_str(&tag[val_end..]);
    (updated, true)
}

fn find_href_attr_value(tag: &str) -> Option<(usize, usize)> {
    let bytes = tag.as_bytes();
    let mut i = 2usize;
    while i + 5 < bytes.len() {
        let boundary_ok = matches!(bytes[i - 1], b' ' | b'\t' | b'\r' | b'\n');
        if boundary_ok && bytes[i..i + 4].eq_ignore_ascii_case(b"href") {
            let mut j = i + 4;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                let quote = bytes[j];
                if quote == b'"' || quote == b'\'' {
                    let start = j + 1;
                    let rel_end = tag[start..].find(quote as char)?;
                    return Some((start, start + rel_end));
                }
                let start = j;
                let mut end = start;
                while end < bytes.len() && !bytes[end].is_ascii_whitespace() && bytes[end] != b'>' {
                    end += 1;
                }
                return Some((start, end));
            }
        }
        i += 1;
    }
    None
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_http_links_skips_unsubscribe_and_injects_pixel() {
        let signer = TokenSigner::new(b"rw-secret".to_vec());
        let raw = r##"<html><body>
<a href="https://example.com/p?a=1&amp;b=2">查看报价</a>
<a href='mailto:sales@example.com'>发邮件</a>
<a href="tel:+8613800000000">电话</a>
<a href="#section">锚点</a>
<a href="https://example.com/unsubscribe?id=1">退订</a>
<a href="https://example.com/leave">取消订阅</a>
</body></html>"##;

        let res = rewrite_html_for_tracking(raw, "https://track.example.com/", "trk-9", &signer);
        assert_eq!(res.rewritten_links, 1);
        assert!(res.pixel_injected);
        assert!(res.html.contains("https://track.example.com/c/"));
        assert!(res.html.contains("https://track.example.com/o/"));
        assert!(res.html.contains(".gif\""));
        assert!(res.html.contains("mailto:sales@example.com"));
        assert!(res.html.contains("tel:+8613800000000"));
        assert!(res.html.contains("href=\"#section\""));
        assert!(res.html.contains("https://example.com/unsubscribe?id=1"));
        assert!(res.html.contains("https://example.com/leave"));
        assert!(res.html.find(".gif").unwrap() < res.html.find("</body>").unwrap());

        // Verify signed click URL decodes the unescaped query string accurately.
        let marker = "https://track.example.com/c/";
        let start = res.html.find(marker).unwrap() + marker.len();
        let end = res.html[start..].find('"').unwrap() + start;
        let (tid, url) = signer.verify_click_token(&res.html[start..end]).unwrap();
        assert_eq!(tid, "trk-9");
        assert_eq!(url, "https://example.com/p?a=1&b=2");
    }
}
