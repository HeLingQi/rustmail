use std::sync::{Arc, Mutex};

use rune::NativeView;

/// Under WebView2's 2 MB `load_html` inline string limit.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
pub const MAX_L2_INLINE_HTML_BYTES: usize = 1_900_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxNavAction {
    AllowInternal,
    OpenExternal(String),
    Block,
}

/// Strictly confines L2 sandbox navigation: internal document schemes stay in view,
/// `http(s)` links are delegated to the OS browser, and executable/local schemes are blocked.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
pub fn evaluate_sandbox_navigation(url: &str) -> SandboxNavAction {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return SandboxNavAction::Block;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "about:blank" || lower == "about:srcdoc" || lower.starts_with("data:text/html") {
        return SandboxNavAction::AllowInternal;
    }
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return SandboxNavAction::OpenExternal(trimmed.to_owned());
    }
    SandboxNavAction::Block
}

pub struct L2WebViewHost {
    slot: NativeView,
    active_msg_id: Option<String>,
    active_html_hash: u64,
    pending_html: Option<String>,
    pending_external_links: Arc<Mutex<Vec<String>>>,
    last_error: Option<String>,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    webview: Option<wry::WebView>,
}

impl L2WebViewHost {
    pub fn new() -> Self {
        Self {
            slot: NativeView::new(),
            active_msg_id: None,
            active_html_hash: 0,
            pending_html: None,
            pending_external_links: Arc::new(Mutex::new(Vec::new())),
            last_error: None,
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            webview: None,
        }
    }

    pub const fn is_native_supported() -> bool {
        cfg!(any(target_os = "windows", target_os = "macos"))
    }

    pub fn slot(&self) -> &NativeView {
        &self.slot
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn set_document(&mut self, msg_id: &str, html: String) {
        let hash = fnv1a_64(html.as_bytes());
        if self.active_msg_id.as_deref() == Some(msg_id) && self.active_html_hash == hash {
            return;
        }
        self.active_msg_id = Some(msg_id.to_owned());
        self.active_html_hash = hash;
        self.pending_html = Some(html);
        self.sync_native();
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn sync_native(&mut self) {
        if !self.slot.in_window() {
            return;
        }
        let Some(html) = self.pending_html.take() else {
            return;
        };
        if html.len() > MAX_L2_INLINE_HTML_BYTES {
            self.last_error = Some("HTML 超过 WebView2 1.9MB 限制，请使用导出文件查看".into());
            return;
        }
        if let Some(wv) = self.webview.as_ref() {
            match wv.load_html(&html) {
                Ok(()) => self.last_error = None,
                Err(e) => self.last_error = Some(e.to_string()),
            }
            return;
        }
        let nav_links = self.pending_external_links.clone();
        let win_links = self.pending_external_links.clone();
        let res = wry::WebViewBuilder::new()
            .with_html(&html)
            .with_devtools(false)
            .with_incognito(true)
            .with_navigation_handler(move |url| match evaluate_sandbox_navigation(&url) {
                SandboxNavAction::AllowInternal => true,
                SandboxNavAction::OpenExternal(ext) => {
                    if let Ok(mut guard) = nav_links.lock() {
                        guard.push(ext);
                    }
                    false
                }
                SandboxNavAction::Block => false,
            })
            .with_new_window_req_handler(move |url, _features| {
                if let SandboxNavAction::OpenExternal(ext) = evaluate_sandbox_navigation(&url)
                    && let Ok(mut guard) = win_links.lock()
                {
                    guard.push(ext);
                }
                wry::NewWindowResponse::Deny
            })
            .build_as_child(&self.slot);
        match res {
            Ok(wv) => {
                self.slot.set_occupied(true);
                self.webview = Some(wv);
                self.last_error = None;
            }
            Err(e) => {
                self.last_error = Some(e.to_string());
            }
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub fn sync_native(&mut self) {
        // Linux/headless builds omit wry/WebKit2GTK and gracefully fall back to L1.
    }

    pub fn drain_external_links(&self) -> Vec<String> {
        self.pending_external_links
            .lock()
            .map(|mut guard| std::mem::take(&mut *guard))
            .unwrap_or_default()
    }

    pub fn clear(&mut self) {
        self.active_msg_id = None;
        self.active_html_hash = 0;
        self.pending_html = None;
        self.last_error = None;
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::{SandboxNavAction, evaluate_sandbox_navigation};

    #[test]
    fn sandbox_navigation_policy_allows_internal_redirects_http_and_blocks_dangerous_schemes() {
        assert_eq!(
            evaluate_sandbox_navigation("about:blank"),
            SandboxNavAction::AllowInternal
        );
        assert_eq!(
            evaluate_sandbox_navigation("about:srcdoc"),
            SandboxNavAction::AllowInternal
        );
        assert_eq!(
            evaluate_sandbox_navigation("data:text/html;charset=utf-8,<h1>hi</h1>"),
            SandboxNavAction::AllowInternal
        );
        assert_eq!(
            evaluate_sandbox_navigation("https://cy-email.com/"),
            SandboxNavAction::OpenExternal("https://cy-email.com/".into())
        );
        assert_eq!(
            evaluate_sandbox_navigation("http://example.com/path"),
            SandboxNavAction::OpenExternal("http://example.com/path".into())
        );
        assert_eq!(
            evaluate_sandbox_navigation("javascript:alert(1)"),
            SandboxNavAction::Block
        );
        assert_eq!(
            evaluate_sandbox_navigation("file:///etc/passwd"),
            SandboxNavAction::Block
        );
        assert_eq!(
            evaluate_sandbox_navigation("vbscript:msgbox(1)"),
            SandboxNavAction::Block
        );
        assert_eq!(
            evaluate_sandbox_navigation("mailto:a@b.com"),
            SandboxNavAction::Block
        );
        assert_eq!(evaluate_sandbox_navigation(""), SandboxNavAction::Block);
    }
}
