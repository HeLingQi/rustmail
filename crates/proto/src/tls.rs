use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::task::{Context, Poll};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::ProtoError;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const IO_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

pub fn validate_protocol_single_line(label: &str, value: &str) -> Result<(), ProtoError> {
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(ProtoError::Protocol(format!(
            "invalid control character in {label}"
        )));
    }
    Ok(())
}

pub fn validate_xoauth2_field(label: &str, value: &str) -> Result<(), ProtoError> {
    if value
        .bytes()
        .any(|b| matches!(b, b'\r' | b'\n' | b'\0' | 0x01))
    {
        return Err(ProtoError::Protocol(format!(
            "invalid control character in {label}"
        )));
    }
    Ok(())
}

static RING_INIT: Once = Once::new();
static ALLOW_PRIVATE_HOSTS: AtomicBool = AtomicBool::new(false);

pub fn set_allow_private_hosts(allow: bool) {
    ALLOW_PRIVATE_HOSTS.store(allow, Ordering::Relaxed);
}

pub fn allow_private_hosts() -> bool {
    ALLOW_PRIVATE_HOSTS.load(Ordering::Relaxed)
}

pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || oct[0] == 0
                // RFC 6598 CGNAT 100.64.0.0/10
                || (oct[0] == 100 && (64..=127).contains(&oct[1]))
                // RFC 6890 IETF protocol assignments 192.0.0.0/24
                || (oct[0] == 192 && oct[1] == 0 && oct[2] == 0)
                // RFC 2544 benchmarking 198.18.0.0/15
                || (oct[0] == 198 && (oct[1] == 18 || oct[1] == 19))
                // Reserved 240.0.0.0/4
                || oct[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4() {
                return is_forbidden_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fc00::/7 unique local
                || (seg[0] & 0xfe00) == 0xfc00
                // fe80::/10 link-local
                || (seg[0] & 0xffc0) == 0xfe80
                // fec0::/10 deprecated site-local
                || (seg[0] & 0xffc0) == 0xfec0
                // 64:ff9b::/96 and 64:ff9b:1::/48 NAT64
                || (seg[0] == 0x0064
                    && seg[1] == 0xff9b
                    && ((seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0)
                        || seg[2] == 0x0001))
                // ::ffff:0:0:0/96 IPv4-translated
                || (seg[0] == 0
                    && seg[1] == 0
                    && seg[2] == 0
                    && seg[3] == 0
                    && seg[4] == 0xffff
                    && seg[5] == 0)
                // 2002::/16 6to4
                || seg[0] == 0x2002
                // 2001::/32 Teredo and 2001:db8::/32 documentation
                || (seg[0] == 0x2001 && (seg[1] == 0x0000 || seg[1] == 0x0db8))
        }
    }
}

fn prefer_ipv4(addrs: &mut [SocketAddr]) {
    // Some dual-stack mail providers (e.g. Outlook.com) reject IMAP sessions over IPv6 while keeping IPv4 working.
    addrs.sort_by_key(|a| a.is_ipv6());
}

pub async fn resolve_and_validate_addrs(
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, ProtoError> {
    let clean = host.trim();
    if clean.is_empty() || clean.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(ProtoError::Connection("invalid host".into()));
    }
    let mut addrs: Vec<SocketAddr> =
        timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((clean, port)))
            .await
            .map_err(|_| ProtoError::Connection(format!("dns timeout: {clean}")))?
            .map_err(|e| ProtoError::Connection(format!("dns resolve {clean}: {e}")))?
            .collect();
    if addrs.is_empty() {
        return Err(ProtoError::Connection(format!(
            "dns returned no address for {clean}"
        )));
    }
    if !allow_private_hosts() {
        for addr in &addrs {
            if is_forbidden_ip(addr.ip()) {
                return Err(ProtoError::Connection(
                    "禁止连接到内网、环回或元数据地址".into(),
                ));
            }
        }
    }
    prefer_ipv4(&mut addrs);
    Ok(addrs)
}

pub async fn validate_outbound_http_url(
    url: &str,
    allow_private: bool,
) -> Result<(String, Vec<SocketAddr>), ProtoError> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
    {
        return Err(ProtoError::Protocol("URL 包含非法字符".into()));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| ProtoError::Protocol(format!("URL 格式无效：{e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ProtoError::Protocol("仅允许 http/https URL".into()));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ProtoError::Protocol("URL 缺少主机名".into()))?
        .trim_matches(['[', ']'])
        .to_owned();
    let port = parsed.port_or_known_default().unwrap_or(80);
    if !allow_private {
        if let Ok(ip) = host.parse::<IpAddr>() {
            if is_forbidden_ip(ip) {
                return Err(ProtoError::Protocol(
                    "禁止访问内网、环回或元数据地址".into(),
                ));
            }
            return Ok((host, vec![SocketAddr::new(ip, port)]));
        }
        let mut addrs: Vec<SocketAddr> = timeout(
            CONNECT_TIMEOUT,
            tokio::net::lookup_host((host.as_str(), port)),
        )
        .await
        .map_err(|_| ProtoError::Connection("dns timeout".into()))?
        .map_err(|e| ProtoError::Connection(format!("dns resolve failed: {e}")))?
        .collect();
        if addrs.is_empty() || addrs.iter().any(|a| is_forbidden_ip(a.ip())) {
            return Err(ProtoError::Protocol(
                "禁止访问内网、环回或元数据地址".into(),
            ));
        }
        prefer_ipv4(&mut addrs);
        return Ok((host, addrs));
    }
    Ok((host, Vec::new()))
}

pub async fn resolve_http_addrs_ipv4_first(url: &str) -> Option<(String, Vec<SocketAddr>)> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.trim_matches(['[', ']']).to_owned();
    if host.parse::<IpAddr>().is_ok() {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    let mut addrs: Vec<SocketAddr> = timeout(
        CONNECT_TIMEOUT,
        tokio::net::lookup_host((host.as_str(), port)),
    )
    .await
    .ok()?
    .ok()?
    .collect();
    if addrs.is_empty() {
        return None;
    }
    prefer_ipv4(&mut addrs);
    Some((host, addrs))
}

pub fn sanitize_banner(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(120).collect()
}

#[allow(deprecated)]
pub fn ensure_rustls_ring_provider() {
    RING_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[allow(deprecated)]
fn tls_connector() -> Result<TlsConnector, ProtoError> {
    ensure_rustls_ring_provider();
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| ProtoError::Connection(format!("tls protocol config: {e}")))?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

pub enum MailStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl MailStream {
    pub fn peer_addr(&self) -> Option<SocketAddr> {
        match self {
            Self::Plain(s) => s.peer_addr().ok(),
            Self::Tls(s) => s.get_ref().0.peer_addr().ok(),
        }
    }

    pub async fn connect_plain(host: &str, port: u16) -> Result<Self, ProtoError> {
        let addrs = resolve_and_validate_addrs(host, port).await?;
        let mut last_err = None;
        for addr in addrs {
            match timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
                Ok(Ok(tcp)) => {
                    let _ = tcp.set_nodelay(true);
                    return Ok(Self::Plain(tcp));
                }
                Ok(Err(e)) => last_err = Some(format!("connect {addr}: {e}")),
                Err(_) => last_err = Some(format!("connect timeout: {addr}")),
            }
        }
        Err(ProtoError::Connection(last_err.unwrap_or_else(|| {
            format!("connect failed: {host}:{port}")
        })))
    }

    pub async fn connect_implicit_tls(host: &str, port: u16) -> Result<Self, ProtoError> {
        let Self::Plain(tcp) = Self::connect_plain(host, port).await? else {
            unreachable!();
        };
        upgrade_tcp_to_tls(tcp, host).await
    }

    pub async fn upgrade_starttls(self, host: &str) -> Result<Self, ProtoError> {
        match self {
            Self::Plain(tcp) => upgrade_tcp_to_tls(tcp, host).await,
            tls @ Self::Tls(_) => Ok(tls),
        }
    }
}

pub(crate) async fn read_line_bounded<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    label: &str,
) -> Result<String, ProtoError> {
    let mut buf = Vec::new();
    let n = read_until_newline_bounded(reader, &mut buf, max_bytes, label).await?;
    if n == 0 {
        return Err(ProtoError::Connection(format!(
            "unexpected EOF from {label} server"
        )));
    }
    String::from_utf8(buf)
        .map_err(|_| ProtoError::Protocol(format!("non-UTF-8 {label} response line")))
}

pub(crate) async fn read_until_newline_bounded<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
    label: &str,
) -> Result<usize, ProtoError> {
    use tokio::io::AsyncBufReadExt;
    out.clear();
    let cap = max_bytes.saturating_add(1);
    let n = timeout(
        IO_TIMEOUT,
        tokio::io::AsyncReadExt::take(reader, cap as u64).read_until(b'\n', out),
    )
    .await
    .map_err(|_| ProtoError::Connection(format!("{label} I/O timeout")))?
    .map_err(|e| ProtoError::Connection(e.to_string()))?;
    if out.len() > max_bytes && !out.ends_with(b"\n") {
        return Err(ProtoError::Protocol(format!(
            "{label} response line exceeds {max_bytes} byte limit"
        )));
    }
    Ok(n)
}

async fn upgrade_tcp_to_tls(tcp: TcpStream, host: &str) -> Result<MailStream, ProtoError> {
    let connector = tls_connector()?;
    let server_name = ServerName::try_from(host.to_owned())
        .map_err(|_| ProtoError::Connection(format!("invalid TLS server name: {host}")))?;
    let tls = timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| ProtoError::Connection(format!("tls handshake timeout: {host}")))?
        .map_err(|e| ProtoError::Connection(format!("tls handshake {host}: {e}")))?;
    Ok(MailStream::Tls(Box::new(tls)))
}

impl AsyncRead for MailStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MailStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_validators_reject_control_characters() {
        assert!(validate_protocol_single_line("u", "user@example.com").is_ok());
        assert!(validate_protocol_single_line("u", "a\rb").is_err());
        assert!(validate_protocol_single_line("u", "a\nb").is_err());
        assert!(validate_protocol_single_line("u", "a\0b").is_err());
        assert!(validate_xoauth2_field("tok", "ya29.valid").is_ok());
        assert!(validate_xoauth2_field("tok", "a\x01auth=Bearer evil").is_err());
        assert!(validate_xoauth2_field("tok", "a\r\nb").is_err());
    }

    #[test]
    fn prefer_ipv4_keeps_ipv6_fallback() {
        let v6_a: SocketAddr = "[2603:1036:308:2829::2]:993".parse().unwrap();
        let v4_a: SocketAddr = "52.98.10.1:993".parse().unwrap();
        let v6_b: SocketAddr = "[2603:1036:308:2829::3]:993".parse().unwrap();
        let v4_b: SocketAddr = "52.98.10.2:993".parse().unwrap();
        let mut addrs = vec![v6_a, v4_a, v6_b, v4_b];
        prefer_ipv4(&mut addrs);
        assert_eq!(addrs, vec![v4_a, v4_b, v6_a, v6_b]);
    }

    #[test]
    fn blocks_extended_ssrf_ranges() {
        for s in [
            "192.0.0.1",
            "198.18.0.1",
            "198.19.255.254",
            "240.0.0.1",
            "::127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::127.0.0.1",
            "64:ff9b:1::1",
            "::ffff:0:127.0.0.1",
            "2002:7f00:0001::",
            "2001::1",
            "2001:db8::1",
            "fec0::1",
        ] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_forbidden_ip(ip), "expected forbidden: {s}");
        }
        assert!(!is_forbidden_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_forbidden_ip("2606:4700:4700::1111".parse().unwrap()));
    }
}
