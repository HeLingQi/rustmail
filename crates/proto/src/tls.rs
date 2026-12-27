use std::io;
use std::pin::Pin;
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
    pub async fn connect_plain(host: &str, port: u16) -> Result<Self, ProtoError> {
        let addr = format!("{host}:{port}");
        let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
            .await
            .map_err(|_| ProtoError::Connection(format!("connect timeout: {addr}")))?
            .map_err(|e| ProtoError::Connection(format!("connect {addr}: {e}")))?;
        let _ = tcp.set_nodelay(true);
        Ok(Self::Plain(tcp))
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
}
