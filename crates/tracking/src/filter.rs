#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClassification {
    IgnoreSelfOpen,
    IgnoreSecurityScanner(&'static str),
    PrivacyProxy(&'static str),
    Genuine,
}

const SCANNER_SIGNATURES: &[(&str, &str)] = &[
    ("proofpoint", "Proofpoint"),
    ("mimecast", "Mimecast"),
    ("barracuda", "Barracuda"),
    ("trendmicro", "TrendMicro"),
    ("symantec", "Symantec"),
    ("fortimail", "FortiMail"),
    ("safelinks", "Microsoft SafeLinks"),
    ("microsoft-atp", "Microsoft ATP"),
    ("google-safety", "Google Safety"),
    ("headlesschrome", "HeadlessChrome"),
    ("curl/", "curl"),
    ("wget/", "wget"),
    ("python-requests", "python-requests"),
];

pub fn classify_open_hit(
    user_agent: Option<&str>,
    sent_at: Option<i64>,
    now: i64,
    grace_secs: i64,
) -> OpenClassification {
    if let Some(sent) = sent_at {
        let delta = now - sent;
        if (-5..=grace_secs.max(0)).contains(&delta) {
            return OpenClassification::IgnoreSelfOpen;
        }
    }

    let ua = user_agent.unwrap_or("").to_ascii_lowercase();
    for (needle, label) in SCANNER_SIGNATURES {
        if ua.contains(needle) {
            return OpenClassification::IgnoreSecurityScanner(label);
        }
    }
    if ua.contains("googleimageproxy") || ua.contains("ggpht.com") {
        return OpenClassification::PrivacyProxy("Google Image Proxy");
    }
    if ua.contains("applemail")
        || ua.contains("icloud-mail-proxy")
        || (ua.contains("mozilla/5.0") && (ua.contains("apple-mpp") || ua.contains("mail-privacy")))
    {
        return OpenClassification::PrivacyProxy("Apple MPP");
    }
    OpenClassification::Genuine
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_self_open_scanners_privacy_proxies_and_genuine() {
        assert_eq!(
            classify_open_hit(Some("Mozilla/5.0"), Some(100), 108, 10),
            OpenClassification::IgnoreSelfOpen
        );
        assert!(matches!(
            classify_open_hit(Some("Barracuda Email Security"), Some(100), 200, 10),
            OpenClassification::IgnoreSecurityScanner("Barracuda")
        ));
        assert!(matches!(
            classify_open_hit(Some("curl/8.5.0"), Some(100), 200, 10),
            OpenClassification::IgnoreSecurityScanner("curl")
        ));
        assert!(matches!(
            classify_open_hit(
                Some("Mozilla/5.0 GoogleImageProxy ggpht.com"),
                Some(100),
                200,
                10
            ),
            OpenClassification::PrivacyProxy("Google Image Proxy")
        ));
        assert!(matches!(
            classify_open_hit(
                Some("Mozilla/5.0 (Macintosh) Apple-MPP Mail-Privacy"),
                Some(100),
                200,
                10
            ),
            OpenClassification::PrivacyProxy("Apple MPP")
        ));
        assert_eq!(
            classify_open_hit(Some("Thunderbird/128.0"), Some(100), 120, 10),
            OpenClassification::Genuine
        );
    }
}
