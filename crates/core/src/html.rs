use scraper::Html;
use scraper::node::Node;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HtmlBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    Quote(String),
    ListItem {
        ordered: bool,
        index: usize,
        text: String,
    },
    Table {
        rows: Vec<Vec<String>>,
    },
    LinkButton {
        label: String,
        href: String,
    },
    ImageCard {
        alt: String,
        src: String,
        blocked: bool,
    },
    Divider,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedHtml {
    pub blocks: Vec<HtmlBlock>,
    pub sandbox_document: String,
    pub blocked_remote_images: usize,
    pub is_complex_edm: bool,
}

const STRIPPED_TAGS: &[&str] = &[
    "script", "style", "head", "iframe", "object", "embed", "applet", "form", "noscript", "svg",
    "math", "base", "meta", "link",
];

pub fn sanitize_email_html(raw_html: &str, allow_remote_images: bool) -> SanitizedHtml {
    sanitize_email_html_with_theme(raw_html, allow_remote_images, false)
}

pub fn sanitize_email_html_with_theme(
    raw_html: &str,
    allow_remote_images: bool,
    dark: bool,
) -> SanitizedHtml {
    sanitize_email_html_with_proxy(raw_html, allow_remote_images, dark, None, |u| {
        Some(u.to_owned())
    })
}

pub fn sanitize_email_html_with_proxy<F>(
    raw_html: &str,
    allow_remote_images: bool,
    dark: bool,
    img_csp_origin: Option<&str>,
    mut rewrite_remote_img: F,
) -> SanitizedHtml
where
    F: FnMut(&str) -> Option<String>,
{
    let doc = Html::parse_document(raw_html);
    let mut blocks = Vec::new();
    let mut blocked_remote_images = 0usize;
    let mut is_complex_edm = false;
    let mut body_html = String::new();

    if let Some(body) = doc.root_element().children().find(|c| {
        matches!(
            c.value(),
            Node::Element(el) if el.name().eq_ignore_ascii_case("body")
        )
    }) {
        extract_blocks(
            body,
            allow_remote_images,
            &mut blocks,
            &mut 0,
            &mut is_complex_edm,
            &mut rewrite_remote_img,
        );
        sanitize_node_into(
            body,
            allow_remote_images,
            &mut body_html,
            &mut blocked_remote_images,
            &mut rewrite_remote_img,
        );
    } else {
        extract_blocks(
            *doc.root_element(),
            allow_remote_images,
            &mut blocks,
            &mut 0,
            &mut is_complex_edm,
            &mut rewrite_remote_img,
        );
        sanitize_node_into(
            *doc.root_element(),
            allow_remote_images,
            &mut body_html,
            &mut blocked_remote_images,
            &mut rewrite_remote_img,
        );
    }

    if raw_html.contains("<table") || raw_html.contains("linear-gradient") || blocks.len() >= 6 {
        is_complex_edm = true;
    }

    let safe_origin = img_csp_origin.map(str::trim).filter(|o| {
        !o.is_empty()
            && (o.starts_with("http://") || o.starts_with("https://"))
            && !o.chars().any(|c| {
                c.is_control() || c.is_whitespace() || matches!(c, ';' | '"' | '\'' | '<' | '>')
            })
    });
    let img_src_csp = if allow_remote_images {
        if let Some(origin) = safe_origin {
            format!("{origin} data: cid:")
        } else {
            "https: http: data: cid:".to_owned()
        }
    } else {
        "data: cid:".to_owned()
    };
    let mobile_css = "@media (max-width:600px){html,body{padding:10px !important;width:100% !important;max-width:100% !important;overflow-x:auto;-webkit-text-size-adjust:100%;}body>*,table,tbody,thead,tfoot,tr,td,th,div,center,section,article,p,pre,img{max-width:100% !important;min-width:0 !important;}table[width],td[width],th[width],table[style*=\"width\"],td[style*=\"width\"],th[style*=\"width\"],div[style*=\"width\"]{width:auto !important;}img{max-width:100% !important;height:auto !important;}pre{white-space:pre-wrap !important;word-break:break-word !important;}}";
    let theme_css = if dark {
        format!(
            ":root{{color-scheme:dark;}}html,body{{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,'Noto Sans CJK SC',sans-serif;line-height:1.6;background:#182231;color:#E8EEF5;padding:16px;margin:0;overflow-wrap:anywhere;}}*,*::before,*::after{{box-sizing:inherit;}}img{{max-width:100%;height:auto;border:0;}}table{{border-collapse:collapse;max-width:100%;}}td,th{{vertical-align:top;}}table:has(>thead)>thead>tr>th,table:has(>tbody>tr>th)>tbody>tr>th,table:has(>tr>th)>tr>th{{background:#1E2A3B;color:#E8EEF5;border-bottom:1px solid #2A3648;padding:6px 10px;text-align:left;}}table:has(>thead)>tbody>tr>td,table:has(>tbody>tr>th)>tbody>tr>td,table:has(>tr>th)>tr>td{{border-bottom:1px solid #2A3648;padding:6px 10px;}}blockquote{{border-left:3px solid #3B82F6;margin:10px 0;padding:4px 12px;color:#CBD5E1;background:#1C2737;}}a{{color:#60A5FA;}}{mobile_css}"
        )
    } else {
        format!(
            "html,body{{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,'Noto Sans CJK SC',sans-serif;line-height:1.6;color:#1f2937;padding:16px;margin:0;overflow-wrap:anywhere;}}*,*::before,*::after{{box-sizing:inherit;}}img{{max-width:100%;height:auto;border:0;}}table{{border-collapse:collapse;max-width:100%;}}td,th{{vertical-align:top;}}table:has(>thead)>thead>tr>th,table:has(>tbody>tr>th)>tbody>tr>th,table:has(>tr>th)>tr>th{{background:#f3f4f6;border-bottom:1px solid #d1d5db;padding:6px 10px;text-align:left;}}table:has(>thead)>tbody>tr>td,table:has(>tbody>tr>th)>tbody>tr>td,table:has(>tr>th)>tr>td{{border-bottom:1px solid #e5e7eb;padding:6px 10px;}}blockquote{{border-left:3px solid #2563eb;margin:10px 0;padding:4px 12px;color:#4b5563;background:#f8fafc;}}a{{color:#1570d8;}}{mobile_css}"
        )
    };
    let sandbox_document = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'; img-src {img_src_csp}; style-src 'unsafe-inline';\">\
         <style>{theme_css}</style>\
         </head><body>{body_html}</body></html>"
    );

    SanitizedHtml {
        blocks,
        sandbox_document,
        blocked_remote_images,
        is_complex_edm,
    }
}

fn is_remote_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn safe_href(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn safe_img_src<F>(src: &str, allow_remote: bool, rewrite_remote: &mut F) -> (Option<String>, bool)
where
    F: FnMut(&str) -> Option<String>,
{
    let trimmed = src.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:text/html")
    {
        return (None, false);
    }
    if is_remote_url(trimmed) {
        if allow_remote {
            match rewrite_remote(trimmed) {
                Some(rewritten) => (Some(rewritten), false),
                None => (None, true),
            }
        } else {
            (None, true)
        }
    } else if lower.starts_with("cid:")
        || [
            "data:image/png;",
            "data:image/jpeg;",
            "data:image/jpg;",
            "data:image/gif;",
            "data:image/webp;",
        ]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        (Some(trimmed.to_owned()), false)
    } else {
        (None, false)
    }
}

fn collect_visible_text(node: ego_tree::NodeRef<'_, Node>, out: &mut String) {
    match node.value() {
        Node::Text(t) => out.push_str(t),
        Node::Element(el) => {
            let tag = el.name().to_ascii_lowercase();
            if STRIPPED_TAGS.contains(&tag.as_str()) {
                return;
            }
            if tag == "br" {
                out.push('\n');
                return;
            }
            for child in node.children() {
                collect_visible_text(child, out);
            }
        }
        _ => {
            for child in node.children() {
                collect_visible_text(child, out);
            }
        }
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_blocks<F>(
    node: ego_tree::NodeRef<'_, Node>,
    allow_remote: bool,
    blocks: &mut Vec<HtmlBlock>,
    blocked_remote: &mut usize,
    is_complex_edm: &mut bool,
    rewrite_remote: &mut F,
) where
    F: FnMut(&str) -> Option<String>,
{
    for child in node.children() {
        let Node::Element(el) = child.value() else {
            if let Node::Text(t) = child.value() {
                let s = collapse_ws(t);
                if !s.is_empty() {
                    blocks.push(HtmlBlock::Paragraph(s));
                }
            }
            continue;
        };
        let tag = el.name().to_ascii_lowercase();
        if STRIPPED_TAGS.contains(&tag.as_str()) {
            continue;
        }
        match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = tag.as_bytes()[1] - b'0';
                let mut t = String::new();
                collect_visible_text(child, &mut t);
                let clean = collapse_ws(&t);
                if !clean.is_empty() {
                    blocks.push(HtmlBlock::Heading { level, text: clean });
                }
            }
            "hr" => blocks.push(HtmlBlock::Divider),
            "img" => {
                let src = el.attr("src").unwrap_or("").trim();
                let alt = el.attr("alt").unwrap_or("图片").trim();
                let (allowed, blocked) = safe_img_src(src, allow_remote, rewrite_remote);
                if blocked {
                    *blocked_remote += 1;
                }
                if blocked || allowed.is_some() {
                    blocks.push(HtmlBlock::ImageCard {
                        alt: if alt.is_empty() {
                            "图片".into()
                        } else {
                            alt.to_owned()
                        },
                        src: allowed.unwrap_or_else(|| src.to_owned()),
                        blocked,
                    });
                }
            }
            "a" => {
                let mut label = String::new();
                collect_visible_text(child, &mut label);
                let label = collapse_ws(&label);
                if let Some(href) = el.attr("href").and_then(safe_href)
                    && !label.is_empty()
                {
                    blocks.push(HtmlBlock::LinkButton { label, href });
                }
            }
            "blockquote" => {
                let mut t = String::new();
                collect_visible_text(child, &mut t);
                let clean = collapse_ws(&t);
                if !clean.is_empty() {
                    blocks.push(HtmlBlock::Quote(clean));
                }
            }
            "ul" | "ol" => {
                let ordered = tag == "ol";
                let mut idx = 1usize;
                for li in child.children() {
                    if let Node::Element(li_el) = li.value()
                        && li_el.name().eq_ignore_ascii_case("li")
                    {
                        let mut t = String::new();
                        collect_visible_text(li, &mut t);
                        let clean = collapse_ws(&t);
                        if !clean.is_empty() {
                            blocks.push(HtmlBlock::ListItem {
                                ordered,
                                index: idx,
                                text: clean,
                            });
                            idx += 1;
                        }
                    }
                }
            }
            "table" => {
                *is_complex_edm = true;
                let mut rows = Vec::new();
                extract_table_rows(child, &mut rows);
                if !rows.is_empty() {
                    blocks.push(HtmlBlock::Table { rows });
                }
            }
            "p" => {
                // Keep embedded images and CTA links distinct while extracting surrounding text.
                let mut has_rich_child = false;
                for c in child.children() {
                    if let Node::Element(ce) = c.value()
                        && matches!(
                            ce.name().to_ascii_lowercase().as_str(),
                            "img" | "a" | "table"
                        )
                    {
                        has_rich_child = true;
                        break;
                    }
                }
                if has_rich_child {
                    extract_blocks(
                        child,
                        allow_remote,
                        blocks,
                        blocked_remote,
                        is_complex_edm,
                        rewrite_remote,
                    );
                } else {
                    let mut t = String::new();
                    collect_visible_text(child, &mut t);
                    let clean = collapse_ws(&t);
                    if !clean.is_empty() {
                        blocks.push(HtmlBlock::Paragraph(clean));
                    }
                }
            }
            _ => {
                extract_blocks(
                    child,
                    allow_remote,
                    blocks,
                    blocked_remote,
                    is_complex_edm,
                    rewrite_remote,
                );
            }
        }
    }
}

fn extract_table_rows(node: ego_tree::NodeRef<'_, Node>, rows: &mut Vec<Vec<String>>) {
    for child in node.children() {
        let Node::Element(el) = child.value() else {
            continue;
        };
        let tag = el.name().to_ascii_lowercase();
        if tag == "tr" {
            let mut cells = Vec::new();
            for cell in child.children() {
                if let Node::Element(cel) = cell.value()
                    && matches!(cel.name().to_ascii_lowercase().as_str(), "td" | "th")
                {
                    let mut t = String::new();
                    collect_visible_text(cell, &mut t);
                    cells.push(collapse_ws(&t));
                }
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
        } else if matches!(tag.as_str(), "thead" | "tbody" | "tfoot") {
            extract_table_rows(child, rows);
        }
    }
}

fn sanitize_node_into<F>(
    node: ego_tree::NodeRef<'_, Node>,
    allow_remote: bool,
    out: &mut String,
    blocked: &mut usize,
    rewrite_remote: &mut F,
) where
    F: FnMut(&str) -> Option<String>,
{
    for child in node.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&escape_html(t)),
            Node::Element(el) => {
                let tag = el.name().to_ascii_lowercase();
                if STRIPPED_TAGS.contains(&tag.as_str()) {
                    continue;
                }
                if tag == "body" {
                    sanitize_node_into(child, allow_remote, out, blocked, rewrite_remote);
                    continue;
                }
                let allowed_tag = matches!(
                    tag.as_str(),
                    "div"
                        | "p"
                        | "span"
                        | "center"
                        | "br"
                        | "hr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "strong"
                        | "b"
                        | "em"
                        | "i"
                        | "u"
                        | "s"
                        | "code"
                        | "pre"
                        | "blockquote"
                        | "ul"
                        | "ol"
                        | "li"
                        | "table"
                        | "thead"
                        | "tbody"
                        | "tfoot"
                        | "tr"
                        | "th"
                        | "td"
                        | "a"
                        | "img"
                );
                if !allowed_tag {
                    sanitize_node_into(child, allow_remote, out, blocked, rewrite_remote);
                    continue;
                }
                out.push('<');
                out.push_str(&tag);
                push_safe_layout_attrs(el, &tag, out);
                if let Some(style) = el.attr("style")
                    && is_safe_inline_style(style)
                {
                    out.push_str(" style=\"");
                    out.push_str(&escape_attr(style));
                    out.push('"');
                }
                if tag == "a"
                    && let Some(href) = el.attr("href").and_then(safe_href)
                {
                    out.push_str(" href=\"");
                    out.push_str(&escape_attr(&href));
                    out.push_str("\" rel=\"noopener noreferrer\" target=\"_blank\"");
                }
                if tag == "img" {
                    let src = el.attr("src").unwrap_or("");
                    let alt = el.attr("alt").unwrap_or("");
                    let (ok_src, is_blocked) = safe_img_src(src, allow_remote, rewrite_remote);
                    if is_blocked {
                        *blocked += 1;
                    }
                    if let Some(safe) = ok_src {
                        out.push_str(" src=\"");
                        out.push_str(&escape_attr(&safe));
                        out.push('"');
                    }
                    out.push_str(" alt=\"");
                    out.push_str(&escape_attr(alt));
                    out.push('"');
                }
                if matches!(tag.as_str(), "br" | "hr" | "img") {
                    out.push('>');
                } else {
                    out.push('>');
                    sanitize_node_into(child, allow_remote, out, blocked, rewrite_remote);
                    out.push_str("</");
                    out.push_str(&tag);
                    out.push('>');
                }
            }
            _ => {}
        }
    }
}

fn safe_color_attr(val: &str) -> Option<String> {
    let t = val.trim();
    if let Some(hex) = t.strip_prefix('#') {
        if matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(t.to_owned());
        }
        return None;
    }
    if !t.is_empty() && t.len() <= 24 && t.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(t.to_ascii_lowercase())
    } else {
        None
    }
}

fn safe_uint_attr(val: &str, min: u32, max: u32) -> Option<String> {
    let t = val.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = t.parse::<u32>().ok()?;
    (min..=max).contains(&n).then(|| n.to_string())
}

fn safe_dim_attr(val: &str) -> Option<String> {
    let t = val.trim().to_ascii_lowercase();
    if t.is_empty() || t.len() > 16 {
        return None;
    }
    let num = t
        .strip_suffix("px")
        .or_else(|| t.strip_suffix('%'))
        .unwrap_or(&t);
    if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
        Some(t)
    } else {
        None
    }
}

fn push_safe_layout_attrs(el: &scraper::node::Element, tag: &str, out: &mut String) {
    let mut push_attr = |name: &str, val: &str| {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(&escape_attr(val));
        out.push('"');
    };
    if matches!(
        tag,
        "table"
            | "tr"
            | "td"
            | "th"
            | "div"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "center"
    ) {
        if let Some(align) = el.attr("align").map(|v| v.trim().to_ascii_lowercase())
            && matches!(align.as_str(), "left" | "center" | "right" | "justify")
        {
            push_attr("align", &align);
        }
        if let Some(dir) = el.attr("dir").map(|v| v.trim().to_ascii_lowercase())
            && matches!(dir.as_str(), "ltr" | "rtl" | "auto")
        {
            push_attr("dir", &dir);
        }
    }
    if matches!(tag, "table" | "tr" | "td" | "th") {
        if let Some(valign) = el.attr("valign").map(|v| v.trim().to_ascii_lowercase())
            && matches!(valign.as_str(), "top" | "middle" | "bottom" | "baseline")
        {
            push_attr("valign", &valign);
        }
        if let Some(bg) = el.attr("bgcolor").and_then(safe_color_attr) {
            push_attr("bgcolor", &bg);
        }
    }
    if matches!(tag, "td" | "th") {
        if let Some(v) = el.attr("colspan").and_then(|v| safe_uint_attr(v, 1, 99)) {
            push_attr("colspan", &v);
        }
        if let Some(v) = el.attr("rowspan").and_then(|v| safe_uint_attr(v, 1, 99)) {
            push_attr("rowspan", &v);
        }
    }
    if tag == "table" {
        for (name, max) in [("cellpadding", 100), ("cellspacing", 100), ("border", 100)] {
            if let Some(v) = el.attr(name).and_then(|v| safe_uint_attr(v, 0, max)) {
                push_attr(name, &v);
            }
        }
    }
    if matches!(tag, "table" | "td" | "th" | "img") {
        for name in ["width", "height"] {
            if let Some(v) = el.attr(name).and_then(safe_dim_attr) {
                push_attr(name, &v);
            }
        }
    }
}

fn is_safe_inline_style(style: &str) -> bool {
    let compact: String = style
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if compact.contains('\\') || compact.contains("/*") {
        return false;
    }
    ![
        "url(",
        "image-set(",
        "-webkit-image-set(",
        "@import",
        "expression(",
        "behavior:",
        "-moz-binding",
        "javascript:",
        "vbscript:",
        "position:fixed",
        "position:sticky",
        "position:absolute",
    ]
    .iter()
    .any(|bad| compact.contains(bad))
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(s: &str) -> String {
    escape_html(s).replace('"', "&quot;").replace('\'', "&#39;")
}

const MAX_INLINE_CID_BYTES: usize = 5 * 1024 * 1024;
const MAX_INLINE_TOTAL_BYTES: usize = 16 * 1024 * 1024;

/// Safely replaces `cid:<id>` references in sanitized HTML with base64 data URIs
/// ONLY for allowlisted raster image types (`png`/`jpeg`/`gif`/`webp`), rejecting SVG to prevent XSS.
pub fn inline_cid_images(
    sandbox_html: &str,
    cid_map: &std::collections::HashMap<String, (String, Vec<u8>)>,
) -> String {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD as BASE64;

    if cid_map.is_empty() {
        return sandbox_html.to_owned();
    }
    let mut out = sandbox_html.to_owned();
    for (raw_cid, (content_type, bytes)) in cid_map {
        if out.len() >= MAX_INLINE_TOTAL_BYTES {
            break;
        }
        let mime = content_type.trim().to_ascii_lowercase();
        let safe_mime = matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
        );
        if !safe_mime || bytes.is_empty() || bytes.len() > MAX_INLINE_CID_BYTES {
            continue;
        }
        let cid = raw_cid.trim().trim_matches(['<', '>']);
        if cid.is_empty() {
            continue;
        }
        let escaped = escape_attr(cid);
        let data_uri = format!("data:{mime};base64,{}", BASE64.encode(bytes));
        let double_needle = format!("src=\"cid:{escaped}\"");
        let single_needle = format!("src='cid:{escaped}'");
        let replacement = format!("src=\"{data_uri}\"");
        let hits = out.matches(&double_needle).count() + out.matches(&single_needle).count();
        if hits == 0 {
            continue;
        }
        let projected = out
            .len()
            .saturating_add(hits.saturating_mul(replacement.len()));
        if projected > MAX_INLINE_TOTAL_BYTES {
            continue;
        }
        out = out
            .replace(&double_needle, &replacement)
            .replace(&single_needle, &replacement);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_xss_blocks_remote_images_and_parses_edm_tables() {
        let raw = r#"
        <html><head><script>alert(1)</script><meta http-equiv="refresh" content="0;url=http://evil"></head>
        <body>
          <h1>春季选品会</h1>
          <p onclick="steal()">周明，您好！</p>
          <script>evil()</script>
          <iframe src="https://evil.example"></iframe>
          <img src="https://cdn.example.com/banner.png" alt="活动海报">
          <img src="javascript:alert(2)" alt="bad">
          <table>
            <tr><th>场次</th><th>时间</th></tr>
            <tr><td>上海展厅</td><td>3 月 19 日 14:00</td></tr>
          </table>
          <blockquote>欢迎预约样品体验。</blockquote>
          <a href="javascript:alert(3)">危险链接</a>
          <a href="https://example.com/catalog">查看产品目录</a>
        </body></html>"#;

        let blocked_res = sanitize_email_html(raw, false);
        assert!(blocked_res.is_complex_edm);
        assert_eq!(blocked_res.blocked_remote_images, 1);
        assert!(!blocked_res.sandbox_document.contains("<script"));
        assert!(!blocked_res.sandbox_document.contains("<iframe"));
        assert!(!blocked_res.sandbox_document.contains("onclick"));
        assert!(!blocked_res.sandbox_document.contains("javascript:"));
        assert!(
            !blocked_res
                .sandbox_document
                .contains("https://cdn.example.com/banner.png")
        );
        assert!(blocked_res.sandbox_document.contains("script-src 'none'"));
        assert!(
            blocked_res
                .blocks
                .iter()
                .any(|b| matches!(b, HtmlBlock::Heading { text, .. } if text == "春季选品会"))
        );
        assert!(blocked_res.blocks.iter().any(|b| matches!(b, HtmlBlock::Table { rows } if rows.len() == 2 && rows[1][0] == "上海展厅")));
        assert!(
            blocked_res.blocks.iter().any(
                |b| matches!(b, HtmlBlock::LinkButton { label, .. } if label == "查看产品目录")
            )
        );
        assert!(
            !blocked_res
                .blocks
                .iter()
                .any(|b| matches!(b, HtmlBlock::LinkButton { label, .. } if label == "危险链接"))
        );

        let allowed_res = sanitize_email_html(raw, true);
        assert_eq!(allowed_res.blocked_remote_images, 0);
        assert!(
            allowed_res
                .sandbox_document
                .contains("https://cdn.example.com/banner.png")
        );
    }

    #[test]
    fn inlines_safe_raster_cid_images_and_rejects_svg() {
        let mut cids = std::collections::HashMap::new();
        cids.insert(
            "<logo@example.com>".into(),
            ("image/png".into(), vec![0x89, 0x50, 0x4E, 0x47]),
        );
        cids.insert(
            "logo".into(),
            ("image/png".into(), vec![0x89, 0x50, 0x4E, 0x47]),
        );
        cids.insert(
            "evil@example.com".into(),
            ("image/svg+xml".into(), b"<svg onload=alert(1)>".to_vec()),
        );
        let html = r#"<img src="cid:logo@example.com"><img src="cid:evil@example.com"><img src="cid:logo"><img src="cid:logo2"><p>ref cid:logo</p>"#;
        let resolved = inline_cid_images(html, &cids);
        assert!(resolved.contains("data:image/png;base64,"));
        assert!(!resolved.contains("data:image/svg+xml"));
        assert!(resolved.contains("cid:evil@example.com"));
        assert!(resolved.contains("src=\"cid:logo2\""));
        assert!(resolved.contains("<p>ref cid:logo</p>"));
    }

    #[test]
    fn blocks_svg_data_uri_and_unsafe_inline_css() {
        let html = r#"
          <img src="data:image/svg+xml;base64,PHN2Zz4=" alt="svg">
          <p style="background:url(https://evil.example/pixel.gif)">css-url</p>
          <p style="background:ur\6c(https://evil.example/pixel.gif)">css-esc</p>
          <p style="color:#333;padding:8px">ok</p>
        "#;
        let res = sanitize_email_html(html, false);
        assert!(!res.sandbox_document.contains("data:image/svg+xml"));
        assert!(!res.sandbox_document.contains("evil.example"));
        assert!(!res.sandbox_document.contains(r"ur\6c"));
        assert!(res.sandbox_document.contains("color:#333;padding:8px"));
    }

    #[test]
    fn emits_dark_theme_css_when_requested() {
        let light = sanitize_email_html_with_theme("<p>Hello</p>", false, false);
        assert!(!light.sandbox_document.contains("color-scheme:dark"));
        assert!(light.sandbox_document.contains("color:#1f2937"));

        let dark = sanitize_email_html_with_theme("<p>Hello</p>", false, true);
        assert!(dark.sandbox_document.contains("color-scheme:dark"));
        assert!(dark.sandbox_document.contains("background:#182231"));
    }

    #[test]
    fn rewrites_remote_images_via_proxy_and_tightens_csp() {
        let html = r#"<img src="https://cdn.example.com/a.png" alt="a"><img src="https://blocked.example.com/b.png" alt="b">"#;
        let res = sanitize_email_html_with_proxy(
            html,
            true,
            false,
            Some("https://mail.example.com"),
            |u| {
                if u.contains("blocked.example.com") {
                    None
                } else {
                    Some("https://mail.example.com/api/image-proxy?t=tok".to_owned())
                }
            },
        );
        assert_eq!(res.blocked_remote_images, 1);
        assert!(
            res.sandbox_document
                .contains("img-src https://mail.example.com data: cid:;")
        );
        assert!(
            res.sandbox_document
                .contains("src=\"https://mail.example.com/api/image-proxy?t=tok\"")
        );
        assert!(!res.sandbox_document.contains("cdn.example.com/a.png"));
        assert!(!res.sandbox_document.contains("blocked.example.com/b.png"));
        assert!(res.blocks.iter().any(|b| matches!(
            b,
            HtmlBlock::ImageCard { src, blocked: false, .. }
            if src == "https://mail.example.com/api/image-proxy?t=tok"
        )));
    }

    #[test]
    fn preserves_safe_layout_attrs_without_forcing_layout_table_borders() {
        let html = r##"<center><table width="600" align="center" cellpadding="8" cellspacing="0" border="0" bgcolor="#f6f8fa"><tr><td width="40" valign="top" bgcolor="javascript:alert(1)"><img src="data:image/png;base64,AA==" width="32" height="32" alt="logo"></td><td width="calc(100%)" colspan="2">ok</td></tr></table></center>"##;
        let res = sanitize_email_html(html, false);
        assert!(res.sandbox_document.contains("<center>"));
        assert!(res.sandbox_document.contains(r#"align="center""#));
        assert!(res.sandbox_document.contains(r##"bgcolor="#f6f8fa""##));
        assert!(res.sandbox_document.contains(r#"cellpadding="8""#));
        assert!(res.sandbox_document.contains(r#"width="600""#));
        assert!(res.sandbox_document.contains(r#"width="32""#));
        assert!(res.sandbox_document.contains(r#"height="32""#));
        assert!(res.sandbox_document.contains(r#"colspan="2""#));
        assert!(!res.sandbox_document.contains("javascript:alert(1)"));
        assert!(!res.sandbox_document.contains("calc(100%)"));
        assert!(!res.sandbox_document.contains("th,td{border:1px solid"));
        assert!(
            res.sandbox_document
                .contains(r#"<meta name="viewport" content="width=device-width,initial-scale=1">"#)
        );
        assert!(res.sandbox_document.contains("@media (max-width:600px){"));
    }

    #[test]
    fn blocks_css_comment_bypass_in_inline_style() {
        let html = r#"<div style="position:/**/fixed;inset:0;background:red">overlay</div>"#;
        let res = sanitize_email_html(html, false);
        assert!(!res.sandbox_document.contains("position:"));
        assert!(!res.sandbox_document.contains("/**/"));
    }
}
