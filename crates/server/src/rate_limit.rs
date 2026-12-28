#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::HeaderMap;

pub struct LoginRateLimiter {
    window: Duration,
    max_attempts: usize,
    buckets: Mutex<HashMap<String, Vec<Instant>>>,
}

impl LoginRateLimiter {
    pub fn new(window: Duration, max_attempts: usize) -> Self {
        Self {
            window,
            max_attempts,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn allow(&self, client_ip: &str) -> bool {
        let now = Instant::now();
        let Ok(mut map) = self.buckets.lock() else {
            return false;
        };
        if map.len() > 4096 {
            map.retain(|_, hits| {
                hits.retain(|t| now.duration_since(*t) < self.window);
                !hits.is_empty()
            });
        }
        let hits = map.entry(client_ip.to_owned()).or_default();
        hits.retain(|t| now.duration_since(*t) < self.window);
        if hits.len() >= self.max_attempts {
            return false;
        }
        hits.push(now);
        true
    }
}

pub fn extract_client_ip(
    headers: &HeaderMap,
    connect_info: Option<&ConnectInfo<SocketAddr>>,
    trust_proxy: bool,
) -> String {
    if trust_proxy
        && let Some(ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                headers
                    .get("x-forwarded-for")
                    .and_then(|v| v.to_str().ok())
                    // Take rightmost hop appended by the trusted reverse proxy, not client-spoofed left hops.
                    .and_then(|s| s.split(',').next_back())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    {
        return ip.chars().take(128).collect();
    }
    connect_info
        .map(|ci| ci.0.ip().to_string())
        .unwrap_or_else(|| "unknown".into())
}
