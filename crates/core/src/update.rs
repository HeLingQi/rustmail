use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

pub const DEFAULT_UPDATE_FEED_URL: &str = "https://api.github.com/repos/HeLingQi/rustmail/releases";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    #[default]
    AutoCheck,
    ManualOnly,
    Disabled,
}

impl UpdatePolicy {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::AutoCheck => "启动自动检查",
            Self::ManualOnly => "仅手动检查",
            Self::Disabled => "关闭更新检查",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::AutoCheck => Self::ManualOnly,
            Self::ManualOnly => Self::Disabled,
            Self::Disabled => Self::AutoCheck,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    PreRelease,
}

impl UpdateChannel {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Stable => "稳定版（Stable）",
            Self::PreRelease => "预发布版（Pre-release）",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Stable => Self::PreRelease,
            Self::PreRelease => Self::Stable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSettings {
    #[serde(default)]
    pub policy: UpdatePolicy,
    #[serde(default)]
    pub channel: UpdateChannel,
    #[serde(default = "default_feed_url")]
    pub feed_url: String,
    #[serde(default)]
    pub skipped_version: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<i64>,
    #[serde(default)]
    pub signing_public_key: Option<String>,
    #[serde(default = "default_true")]
    pub require_signature: bool,
}

fn default_true() -> bool {
    true
}

impl UpdateSettings {
    /// Prefers the compile-time pinned public key so local config cannot swap trust roots.
    pub fn effective_public_key<'a>(&'a self, builtin: Option<&'a str>) -> Option<&'a str> {
        builtin
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.signing_public_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }
}

fn default_feed_url() -> String {
    DEFAULT_UPDATE_FEED_URL.to_owned()
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            policy: UpdatePolicy::AutoCheck,
            channel: UpdateChannel::Stable,
            feed_url: default_feed_url(),
            skipped_version: None,
            last_checked_at: None,
            signing_public_key: None,
            require_signature: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub notes: String,
    pub html_url: String,
    pub published_at: Option<String>,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub checksums_url: Option<String>,
    #[serde(default)]
    pub checksums_sig_url: Option<String>,
    pub asset_sha256: Option<String>,
    #[serde(default)]
    pub signature_verified: bool,
    pub is_prerelease: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let no_build = s.split_once('+').map(|(a, _)| a).unwrap_or(s);
        let (core, pre) = match no_build.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_owned())),
            Some((c, _)) => (c, None),
            None => (no_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                // Stable release always outranks pre-release of the same version.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let a_parts: Vec<&str> = a.split('.').collect();
    let b_parts: Vec<&str> = b.split('.').collect();
    for (pa, pb) in a_parts.iter().zip(b_parts.iter()) {
        let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => pa.cmp(pb),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a_parts.len().cmp(&b_parts.len())
}

#[derive(Debug, Deserialize)]
struct FeedAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct FeedRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<FeedAsset>,
}

/// Parses either a GitHub Releases JSON array or a single release object and returns
/// the highest eligible release newer than `current_version`.
pub fn select_latest_release(
    feed_json: &str,
    current_version: &str,
    settings: &UpdateSettings,
    ignore_skipped: bool,
    target_os: &str,
) -> Result<Option<UpdateReleaseInfo>, String> {
    let current = SemVer::parse(current_version)
        .ok_or_else(|| format!("invalid current version: {current_version}"))?;
    let val: serde_json::Value =
        serde_json::from_str(feed_json).map_err(|e| format!("invalid update feed json: {e}"))?;
    let releases: Vec<FeedRelease> = if val.is_array() {
        serde_json::from_value(val).map_err(|e| format!("invalid releases list: {e}"))?
    } else {
        vec![serde_json::from_value(val).map_err(|e| format!("invalid release object: {e}"))?]
    };

    let skipped = if ignore_skipped {
        None
    } else {
        settings.skipped_version.as_deref().and_then(SemVer::parse)
    };

    let mut best: Option<(SemVer, FeedRelease)> = None;
    for rel in releases {
        if rel.draft {
            continue;
        }
        let Some(ver) = SemVer::parse(&rel.tag_name) else {
            continue;
        };
        let is_pre = rel.prerelease || ver.pre.is_some();
        if settings.channel == UpdateChannel::Stable && is_pre {
            continue;
        }
        if ver <= current {
            continue;
        }
        if skipped.as_ref().is_some_and(|s| *s == ver) {
            continue;
        }
        if best.as_ref().is_none_or(|(b, _)| ver > *b) {
            best = Some((ver, rel));
        }
    }

    let Some((ver, rel)) = best else {
        return Ok(None);
    };
    let checksums_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());
    let checksums_sig_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt.sig"))
        .map(|a| a.browser_download_url.clone());
    let matched_asset = match_platform_asset(&rel.assets, target_os);
    let normalized = match ver.pre {
        Some(p) => format!("{}.{}.{}-{p}", ver.major, ver.minor, ver.patch),
        None => format!("{}.{}.{}", ver.major, ver.minor, ver.patch),
    };
    let is_prerelease = rel.prerelease || normalized.contains('-');
    let notes = rel
        .body
        .unwrap_or_default()
        .trim()
        .chars()
        .take(600)
        .collect();
    let html_url = rel
        .html_url
        .filter(|u| is_safe_release_html_url(u))
        .unwrap_or_default();
    Ok(Some(UpdateReleaseInfo {
        version: normalized,
        tag_name: rel.tag_name,
        notes,
        html_url,
        published_at: rel.published_at,
        asset_name: matched_asset.map(|a| a.name.clone()),
        asset_url: matched_asset.map(|a| a.browser_download_url.clone()),
        checksums_url,
        checksums_sig_url,
        asset_sha256: None,
        signature_verified: false,
        is_prerelease,
    }))
}

fn is_safe_release_html_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://")
        || ["http://127.0.0.1", "http://localhost", "http://[::1]"]
            .iter()
            .any(|prefix| {
                lower.strip_prefix(prefix).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with('/') || rest.starts_with(':')
                })
            })
}

fn match_platform_asset<'a>(assets: &'a [FeedAsset], target_os: &str) -> Option<&'a FeedAsset> {
    let os = target_os.to_ascii_lowercase();
    let arch = std::env::consts::ARCH.to_ascii_lowercase();
    let os_matches = |n: &str| match os.as_str() {
        "windows" => n.contains("windows") || n.ends_with(".exe") || n.ends_with(".msi"),
        "macos" => n.contains("macos") || n.contains("darwin") || n.ends_with(".dmg"),
        "linux" => n.contains("linux") || n.contains("musl"),
        _ => false,
    };
    let candidates: Vec<&'a FeedAsset> = assets
        .iter()
        .filter(|a| {
            let n = a.name.to_ascii_lowercase();
            n != "sha256sums.txt" && n != "sha256sums.txt.sig" && os_matches(&n)
        })
        .collect();
    candidates
        .iter()
        .copied()
        .find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.contains(&arch) || (arch == "aarch64" && n.contains("arm64"))
        })
        .or_else(|| candidates.into_iter().next())
}

/// Rejects signed manifests whose optional `# version:` header disagrees with the advertised release.
pub fn verify_sha256sums_version(text: &str, expected_version: &str) -> Result<(), String> {
    let expected = expected_version
        .trim()
        .strip_prefix('v')
        .unwrap_or(expected_version.trim());
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# version:") {
            let actual = rest.trim().strip_prefix('v').unwrap_or(rest.trim());
            if actual != expected {
                return Err(format!(
                    "签名清单版本不匹配（清单 {actual}，目标 {expected}），疑似降级重放"
                ));
            }
        }
    }
    Ok(())
}

/// Parses standard `sha256sum` lines (`<64-hex>  <filename>`) for `asset_name`.
pub fn parse_sha256sums(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(file) = parts.next() else {
            continue;
        };
        let clean_file = file
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(file);
        if clean_file == asset_name
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_prerelease_and_numeric_parts() {
        let v010 = SemVer::parse("0.1.0").unwrap();
        let v020_beta2 = SemVer::parse("v0.2.0-beta.2").unwrap();
        let v020_beta10 = SemVer::parse("v0.2.0-beta.10").unwrap();
        let v020 = SemVer::parse("v0.2.0").unwrap();
        assert!(v010 < v020_beta2);
        assert!(v020_beta2 < v020_beta10);
        assert!(v020_beta10 < v020);
        assert!(SemVer::parse("not-a-ver").is_none());
    }

    #[test]
    fn selects_platform_release_respects_channel_and_skipped_version() {
        let feed = r#"[
          {
            "tag_name": "v0.3.0-rc.1",
            "draft": false,
            "prerelease": true,
            "body": "RC notes",
            "html_url": "https://github.com/HeLingQi/rustmail/releases/tag/v0.3.0-rc.1",
            "assets": [
              {"name": "rustmail-windows-x86_64.zip", "browser_download_url": "https://example.com/rc-win.zip"}
            ]
          },
          {
            "tag_name": "v0.2.0",
            "draft": false,
            "prerelease": false,
            "body": "Stable release",
            "html_url": "https://github.com/HeLingQi/rustmail/releases/tag/v0.2.0",
            "assets": [
              {"name": "rustmail-windows-x86_64.zip", "browser_download_url": "https://example.com/win.zip"},
              {"name": "rustmail-macos-app.tar.gz", "browser_download_url": "https://example.com/mac.tar.gz"},
              {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.com/SHA256SUMS.txt"},
              {"name": "SHA256SUMS.txt.sig", "browser_download_url": "https://example.com/SHA256SUMS.txt.sig"}
            ]
          }
        ]"#;

        let mut cfg = UpdateSettings::default();
        let rel = select_latest_release(feed, "0.1.0", &cfg, false, "windows")
            .unwrap()
            .unwrap();
        assert_eq!(rel.version, "0.2.0");
        assert_eq!(
            rel.asset_name.as_deref(),
            Some("rustmail-windows-x86_64.zip")
        );
        assert_eq!(
            rel.checksums_url.as_deref(),
            Some("https://example.com/SHA256SUMS.txt")
        );
        assert_eq!(
            rel.checksums_sig_url.as_deref(),
            Some("https://example.com/SHA256SUMS.txt.sig")
        );

        // Skipped version is suppressed on auto check but returned on manual check.
        cfg.skipped_version = Some("0.2.0".into());
        assert!(
            select_latest_release(feed, "0.1.0", &cfg, false, "windows")
                .unwrap()
                .is_none()
        );
        assert!(
            select_latest_release(feed, "0.1.0", &cfg, true, "windows")
                .unwrap()
                .is_some()
        );

        // PreRelease channel picks v0.3.0-rc.1.
        cfg.channel = UpdateChannel::PreRelease;
        let pre = select_latest_release(feed, "0.1.0", &cfg, false, "windows")
            .unwrap()
            .unwrap();
        assert_eq!(pre.version, "0.3.0-rc.1");
        assert!(pre.is_prerelease);

        let sha = "a".repeat(64);
        let sums = format!("{sha}  dist/rustmail-windows-x86_64.zip\n");
        assert_eq!(
            parse_sha256sums(&sums, "rustmail-windows-x86_64.zip").as_deref(),
            Some(sha.as_str())
        );

        let evil_feed = r#"[{
            "tag_name": "v9.9.9",
            "draft": false,
            "prerelease": false,
            "html_url": "file:///etc/passwd",
            "assets": []
        }]"#;
        let evil_rel = select_latest_release(
            evil_feed,
            "0.1.0",
            &UpdateSettings::default(),
            true,
            "windows",
        )
        .unwrap()
        .unwrap();
        assert!(evil_rel.html_url.is_empty());
    }
}
