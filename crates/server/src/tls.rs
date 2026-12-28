#![forbid(unsafe_code)]

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use rustls::ServerConfig as RustlsServerConfig;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

pub fn build_tls_acceptor(cert_file: &Path, key_file: &Path) -> Result<TlsAcceptor, String> {
    let cert_f = File::open(cert_file)
        .map_err(|e| format!("打开 TLS 证书 {} 失败：{e}", cert_file.display()))?;
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_reader_iter(&mut BufReader::new(cert_f))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("解析 TLS 证书失败：{e}"))?;
    if certs.is_empty() {
        return Err("TLS 证书文件为空".into());
    }

    let key_f = File::open(key_file)
        .map_err(|e| format!("打开 TLS 私钥 {} 失败：{e}", key_file.display()))?;
    let key = PrivateKeyDer::from_pem_reader(&mut BufReader::new(key_f))
        .map_err(|e| format!("解析 TLS 私钥失败：{e}"))?;

    #[allow(deprecated)]
    let mut cfg = RustlsServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("TLS 协议版本配置失败：{e}"))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| format!("初始化 Rustls ServerConfig 失败：{e}"))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}
