#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::HeaderMap;

const MAX_BUCKETS: usize = 4096;
const PRUNE_INTERVAL: Duration = Duration::from_secs(30);

struct LimiterState {
    buckets: HashMap<String, Vec<Instant>>,
    last_prune: Instant,
}

pub struct LoginRateLimiter {
    window: Duration,
    max_attempts: usize,
    state: Mutex<LimiterState>,
}

impl LoginRateLimiter {
    pub fn new(window: Duration, max_attempts: usize) -> Self {
        Self {
            window,
            max_attempts,
            state: Mutex::new(LimiterState {
                buckets: HashMap::new(),
                last_prune: Instant::now(),
            }),
        }
    }

    pub fn allow(&self, client_ip: &str) -> bool {
        let now = Instant::now();
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if !st.buckets.contains_key(client_ip) && st.buckets.len() >= MAX_BUCKETS {
            if now.duration_since(st.last_prune) >= PRUNE_INTERVAL {
                let window = self.window;
                st.buckets.retain(|_, hits| {
                    hits.retain(|t| now.duration_since(*t) < window);
                    !hits.is_empty()
                });
                st.last_prune = now;
            }
            if st.buckets.len() >= MAX_BUCKETS {
                return false;
            }
        }
        let hits = st.buckets.entry(client_ip.to_owned()).or_default();
        hits.retain(|t| now.duration_since(*t) < self.window);
        if hits.len() >= self.max_attempts {
            return false;
        }
        hits.push(now);
        true
    }
}

fn normalize_ip_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                v4.to_string()
            } else {
                let s = v6.segments();
                // Group IPv6 addresses by /64 prefix to prevent trivial per-address rotation bypass.
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        }
    }
}

pub fn extract_client_ip(
    headers: &HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
    trust_proxy: bool,
) -> String {
    if trust_proxy
        && let Some(raw) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                headers
                    .get_all("x-forwarded-for")
                    .into_iter()
                    .last()
                    .and_then(|v| v.to_str().ok())
                    // Take rightmost hop appended by the trusted reverse proxy, not client-spoofed left hops.
                    .and_then(|s| s.split(',').next_back())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
        && let Ok(parsed) = raw.parse::<IpAddr>()
    {
        return normalize_ip_key(parsed);
    }
    connect_info
        .map(|ci| normalize_ip_key(ci.0.ip()))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn rate_limiter_fails_closed_at_bucket_cap() {
        let limiter = LoginRateLimiter::new(Duration::from_secs(60), 5);
        for i in 0..MAX_BUCKETS {
            assert!(limiter.allow(&format!("10.0.{}.{}", i / 256, i % 256)));
        }
        assert!(!limiter.allow("198.51.100.1"));
        // Existing bucket still works up to max_attempts.
        assert!(limiter.allow("10.0.0.0"));
    }

    #[test]
    fn extract_client_ip_validates_and_normalizes_ipv6() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 2001:db8:abcd:1234::1"),
        );
        assert_eq!(
            extract_client_ip(&headers, None, true),
            "2001:db8:abcd:1234::/64"
        );
        headers.insert("x-real-ip", HeaderValue::from_static("not-an-ip"));
        let ci = ConnectInfo("127.0.0.1:4321".parse().unwrap());
        assert_eq!(extract_client_ip(&headers, Some(&ci), true), "127.0.0.1");
    }
}
