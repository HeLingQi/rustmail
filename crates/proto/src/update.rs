use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rustmail_core::update::{
    UpdateReleaseInfo, UpdateSettings, parse_sha256sums, select_latest_release,
};
use sha2::{Digest, Sha256};

use crate::ProtoError;
use crate::tls::IO_TIMEOUT;

const MAX_FEED_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 1024 * 1024;
const MAX_SIG_BYTES: usize = 4 * 1024;
const MAX_UPDATE_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const DOWNLOAD_TIMEOUT_SECS: u64 = 180;

pub fn builtin_update_pubkey() -> Option<&'static str> {
    option_env!("RUSTMAIL_UPDATE_PUBKEY")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn generate_ed25519_keypair_hex() -> Result<(String, String), ProtoError> {
    let rng = SystemRandom::new();
    let mut seed = [0u8; 32];
    rng.fill(&mut seed)
        .map_err(|_| ProtoError::Protocol("系统随机数生成失败".into()))?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|_| ProtoError::Protocol("Ed25519 密钥生成失败".into()))?;
    Ok((encode_hex(&seed), encode_hex(pair.public_key().as_ref())))
}

pub fn sign_ed25519_hex(seed_hex: &str, data: &[u8]) -> Result<String, ProtoError> {
    let seed = decode_hex_exact::<32>(seed_hex.trim())
        .map_err(|e| ProtoError::Protocol(format!("Ed25519 私钥种子无效：{e}")))?;
    let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
        .map_err(|_| ProtoError::Protocol("Ed25519 私钥初始化失败".into()))?;
    Ok(encode_hex(pair.sign(data).as_ref()))
}

pub fn verify_ed25519_hex(pubkey_hex: &str, data: &[u8], sig_hex: &str) -> Result<(), ProtoError> {
    let pk = decode_hex_exact::<32>(pubkey_hex.trim())
        .map_err(|e| ProtoError::Protocol(format!("Ed25519 公钥无效：{e}")))?;
    let sig = decode_hex_exact::<64>(sig_hex.trim())
        .map_err(|e| ProtoError::Protocol(format!("Ed25519 签名格式无效：{e}")))?;
    let verifier = UnparsedPublicKey::new(&ED25519, &pk);
    verifier
        .verify(data, &sig)
        .map_err(|_| ProtoError::Protocol("更新清单 Ed25519 签名校验失败，已拒绝信任".into()))
}

fn validate_update_url(url: &str) -> Result<(), ProtoError> {
    let trimmed = url.trim();
    if trimmed.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(ProtoError::Protocol(
            "invalid characters in update url".into(),
        ));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| ProtoError::Protocol("更新源 URL 无效".into()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ProtoError::Protocol("更新源 URL 不允许包含 userinfo".into()));
    }
    let is_loopback_http = parsed.scheme() == "http"
        && matches!(
            parsed.host_str(),
            Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
        );
    if parsed.scheme() == "https" || is_loopback_http {
        Ok(())
    } else {
        Err(ProtoError::Protocol(
            "更新源必须使用 HTTPS（本地镜像仅允许 127.0.0.1/localhost）".into(),
        ))
    }
}

pub async fn check_for_update(
    current_version: &str,
    settings: &UpdateSettings,
    ignore_skipped: bool,
) -> Result<Option<UpdateReleaseInfo>, ProtoError> {
    check_for_update_for_os(
        current_version,
        settings,
        ignore_skipped,
        std::env::consts::OS,
    )
    .await
}

fn validated_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("重定向次数过多");
        }
        if let Err(e) = validate_update_url(attempt.url().as_str()) {
            return attempt.error(e.to_string());
        }
        attempt.follow()
    })
}

pub async fn check_for_update_for_os(
    current_version: &str,
    settings: &UpdateSettings,
    ignore_skipped: bool,
    target_os: &str,
) -> Result<Option<UpdateReleaseInfo>, ProtoError> {
    let feed_url = settings.feed_url.trim();
    if feed_url.is_empty() {
        return Err(ProtoError::Protocol("更新源地址不能为空".into()));
    }
    validate_update_url(feed_url)?;

    let effective_pubkey = settings.effective_public_key(builtin_update_pubkey());
    if settings.require_signature && effective_pubkey.is_none() {
        return Err(ProtoError::Protocol(
            "已启用强制验签，但未配置 Ed25519 公钥".into(),
        ));
    }

    let client = reqwest::Client::builder()
        .redirect(validated_redirect_policy())
        .timeout(IO_TIMEOUT)
        .user_agent(format!("RustMail/{current_version}"))
        .build()
        .map_err(|e| ProtoError::Connection(e.to_string()))?;

    let resp = client
        .get(feed_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| ProtoError::Connection(format!("检查更新失败：{e}")))?;
    if !resp.status().is_success() {
        return Err(ProtoError::Protocol(format!(
            "更新源返回 HTTP {}",
            resp.status()
        )));
    }
    let bytes = read_bounded_response(resp, MAX_FEED_BYTES, "更新清单").await?;
    let body = String::from_utf8(bytes)
        .map_err(|e| ProtoError::Protocol(format!("更新清单非 UTF-8：{e}")))?;

    let Some(mut release) =
        select_latest_release(&body, current_version, settings, ignore_skipped, target_os)
            .map_err(ProtoError::Protocol)?
    else {
        return Ok(None);
    };

    if let Some(pubkey) = effective_pubkey {
        let sums_url = release
            .checksums_url
            .as_deref()
            .ok_or_else(|| ProtoError::Protocol("更新发布缺少校验清单 SHA256SUMS.txt".into()))?;
        let sig_url = release.checksums_sig_url.as_deref().ok_or_else(|| {
            ProtoError::Protocol("更新发布缺少 Ed25519 签名文件 SHA256SUMS.txt.sig".into())
        })?;
        validate_update_url(sums_url)?;
        validate_update_url(sig_url)?;

        let sum_bytes =
            fetch_bounded_bytes(&client, sums_url, MAX_CHECKSUMS_BYTES, "SHA256SUMS.txt").await?;
        let sig_bytes =
            fetch_bounded_bytes(&client, sig_url, MAX_SIG_BYTES, "SHA256SUMS.txt.sig").await?;
        let sig_text = String::from_utf8(sig_bytes)
            .map_err(|_| ProtoError::Protocol("SHA256SUMS.txt.sig 不是有效 UTF-8".into()))?;

        // Verify raw SHA256SUMS.txt bytes before trusting any hash inside it.
        verify_ed25519_hex(pubkey, &sum_bytes, sig_text.trim())?;
        release.signature_verified = true;

        let sum_text = String::from_utf8(sum_bytes)
            .map_err(|_| ProtoError::Protocol("SHA256SUMS.txt 不是有效 UTF-8".into()))?;
        rustmail_core::update::verify_sha256sums_version(&sum_text, &release.version)
            .map_err(ProtoError::Protocol)?;
        if let Some(asset_name) = release.asset_name.as_deref() {
            let sha = parse_sha256sums(&sum_text, asset_name).ok_or_else(|| {
                ProtoError::Protocol(format!(
                    "已验签的 SHA256SUMS.txt 中未找到当前平台安装包 {asset_name} 的哈希"
                ))
            })?;
            release.asset_sha256 = Some(sha);
        }
    } else if let (Some(sums_url), Some(asset_name)) = (
        release.checksums_url.as_deref(),
        release.asset_name.as_deref(),
    ) && validate_update_url(sums_url).is_ok()
        && let Ok(sum_bytes) =
            fetch_bounded_bytes(&client, sums_url, MAX_CHECKSUMS_BYTES, "SHA256SUMS.txt").await
        && let Ok(sum_text) = String::from_utf8(sum_bytes)
    {
        release.asset_sha256 = parse_sha256sums(&sum_text, asset_name);
    }

    Ok(Some(release))
}

async fn fetch_bounded_bytes(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, ProtoError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| ProtoError::Connection(format!("拉取 {label} 失败：{e}")))?;
    if !resp.status().is_success() {
        return Err(ProtoError::Protocol(format!(
            "拉取 {label} 返回 HTTP {}",
            resp.status()
        )));
    }
    read_bounded_response(resp, max_bytes, label).await
}

async fn read_bounded_response(
    mut resp: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, ProtoError> {
    if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
        return Err(ProtoError::Protocol(format!("{label} 体积超出上限")));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| ProtoError::Connection(e.to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ProtoError::Protocol(format!("{label} 体积超出上限")));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub async fn download_and_verify_update(
    release: &UpdateReleaseInfo,
    dest_dir: &Path,
    require_signature: bool,
) -> Result<PathBuf, ProtoError> {
    if require_signature && (!release.signature_verified || release.asset_sha256.is_none()) {
        return Err(ProtoError::Protocol(
            "更新包未通过 Ed25519 签名与 SHA-256 验证，已拒绝下载".into(),
        ));
    }
    let url = release
        .asset_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ProtoError::Protocol("当前平台暂无可下载安装包，请前往 Release 页面".into())
        })?;
    validate_update_url(url)?;

    let raw_name = release
        .asset_name
        .as_deref()
        .unwrap_or("rustmail-update.bin");
    let safe_name = sanitize_asset_filename(raw_name);
    fs::create_dir_all(dest_dir).map_err(|e| ProtoError::Protocol(e.to_string()))?;
    let final_path = dest_dir.join(&safe_name);
    let tmp_path = dest_dir.join(format!(".{safe_name}.{}.part", uuid::Uuid::new_v4()));

    let client = reqwest::Client::builder()
        .redirect(validated_redirect_policy())
        .timeout(std::time::Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
        .user_agent("RustMail-Updater")
        .build()
        .map_err(|e| ProtoError::Connection(e.to_string()))?;

    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| ProtoError::Connection(format!("下载安装包失败：{e}")))?;
    if !resp.status().is_success() {
        return Err(ProtoError::Protocol(format!(
            "下载安装包返回 HTTP {}",
            resp.status()
        )));
    }

    let mut file = create_part_file(&tmp_path)?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;

    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                total = total.saturating_add(chunk.len() as u64);
                if total > MAX_UPDATE_ARCHIVE_BYTES {
                    drop(file);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(ProtoError::Protocol("安装包体积超过 256 MiB 上限".into()));
                }
                hasher.update(&chunk);
                if let Err(e) = file.write_all(&chunk) {
                    drop(file);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(ProtoError::Protocol(e.to_string()));
                }
            }
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = fs::remove_file(&tmp_path);
                return Err(ProtoError::Connection(format!("下载中断：{e}")));
            }
        }
    }
    file.sync_all()
        .map_err(|e| ProtoError::Protocol(e.to_string()))?;
    drop(file);

    let actual_hex = encode_hex(&hasher.finalize());
    if let Some(expected) = release.asset_sha256.as_deref()
        && !actual_hex.eq_ignore_ascii_case(expected.trim())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(ProtoError::Protocol(format!(
            "SHA-256 校验失败（预期 {expected}，实际 {actual_hex}），已删除损坏文件"
        )));
    }

    fs::rename(&tmp_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        ProtoError::Protocol(e.to_string())
    })?;
    Ok(final_path)
}

fn create_part_file(path: &Path) -> Result<File, ProtoError> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|e| ProtoError::Protocol(e.to_string()))
}

fn sanitize_asset_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '\0')
        .collect();
    let base = cleaned
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .trim();
    if base.is_empty() || base == "." || base == ".." {
        "rustmail-update.bin".into()
    } else {
        base.to_owned()
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn decode_hex_exact<const N: usize>(hex_str: &str) -> Result<[u8; N], &'static str> {
    if hex_str.len() != N * 2 {
        return Err("hex length mismatch");
    }
    let bytes = hex_str.as_bytes();
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2]).ok_or("invalid hex character")?;
        let lo = hex_nibble(bytes[i * 2 + 1]).ok_or("invalid hex character")?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn ed25519_keygen_sign_verify_and_tamper_rejection() {
        let (seed, pubkey) = generate_ed25519_keypair_hex().unwrap();
        assert_eq!(seed.len(), 64);
        assert_eq!(pubkey.len(), 64);

        let msg = b"a1b2c3  rustmail-windows-x86_64.zip\n";
        let sig = sign_ed25519_hex(&seed, msg).unwrap();
        assert_eq!(sig.len(), 128);
        assert!(verify_ed25519_hex(&pubkey, msg, &sig).is_ok());
        assert!(verify_ed25519_hex(&pubkey, b"tampered", &sig).is_err());

        let (_, other_pub) = generate_ed25519_keypair_hex().unwrap();
        assert!(verify_ed25519_hex(&other_pub, msg, &sig).is_err());
    }

    #[tokio::test]
    async fn checks_ed25519_signed_release_verifies_sha256_and_rejects_tampered() {
        let (seed, pubkey) = generate_ed25519_keypair_hex().unwrap();
        let payload = b"rustmail-release-zip-bytes".to_vec();
        let expected_sha = encode_hex(&Sha256::digest(&payload));
        let sums_body = format!("{expected_sha}  rustmail-windows-x86_64.zip\n");
        let valid_sig = sign_ed25519_hex(&seed, sums_body.as_bytes()).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload_srv = payload.clone();
        let sums_srv = sums_body.clone();
        let sig_srv = valid_sig.clone();

        let server = tokio::spawn(async move {
            for _ in 0..9 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (ct, body): (&str, Vec<u8>) = match path {
                    "/releases" => (
                        "application/json",
                        format!(
                            r#"[{{"tag_name":"v0.2.0","draft":false,"prerelease":false,"body":"新增 Ed25519 验签","html_url":"https://github.com/HeLingQi/rustmail/releases/tag/v0.2.0","assets":[{{"name":"rustmail-windows-x86_64.zip","browser_download_url":"http://{addr}/asset.zip"}},{{"name":"SHA256SUMS.txt","browser_download_url":"http://{addr}/SHA256SUMS.txt"}},{{"name":"SHA256SUMS.txt.sig","browser_download_url":"http://{addr}/SHA256SUMS.txt.sig"}}]}}]"#
                        )
                        .into_bytes(),
                    ),
                    "/releases-nosig" => (
                        "application/json",
                        format!(
                            r#"[{{"tag_name":"v0.2.0","draft":false,"prerelease":false,"body":"missing sig","assets":[{{"name":"rustmail-windows-x86_64.zip","browser_download_url":"http://{addr}/asset.zip"}},{{"name":"SHA256SUMS.txt","browser_download_url":"http://{addr}/SHA256SUMS.txt"}}]}}]"#
                        )
                        .into_bytes(),
                    ),
                    "/releases-badsig" => (
                        "application/json",
                        format!(
                            r#"[{{"tag_name":"v0.2.0","draft":false,"prerelease":false,"body":"tampered manifest","assets":[{{"name":"rustmail-windows-x86_64.zip","browser_download_url":"http://{addr}/asset.zip"}},{{"name":"SHA256SUMS.txt","browser_download_url":"http://{addr}/SHA256SUMS-tampered.txt"}},{{"name":"SHA256SUMS.txt.sig","browser_download_url":"http://{addr}/SHA256SUMS.txt.sig"}}]}}]"#
                        )
                        .into_bytes(),
                    ),
                    "/SHA256SUMS.txt" => ("text/plain", sums_srv.as_bytes().to_vec()),
                    "/SHA256SUMS-tampered.txt" => (
                        "text/plain",
                        format!("{}  rustmail-windows-x86_64.zip\n", "0".repeat(64)).into_bytes(),
                    ),
                    "/SHA256SUMS.txt.sig" => ("text/plain", sig_srv.as_bytes().to_vec()),
                    "/asset.zip" => ("application/octet-stream", payload_srv.clone()),
                    "/tampered.zip" => ("application/octet-stream", b"tampered-bytes".to_vec()),
                    _ => ("text/plain", b"not found".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            }
        });

        let cfg = UpdateSettings {
            feed_url: format!("http://{addr}/releases"),
            signing_public_key: Some(pubkey.clone()),
            require_signature: true,
            ..UpdateSettings::default()
        };
        let release = check_for_update_for_os("0.1.0", &cfg, false, "windows")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(release.version, "0.2.0");
        assert!(release.signature_verified);
        assert_eq!(release.asset_sha256.as_deref(), Some(expected_sha.as_str()));

        let dir = std::env::temp_dir().join(format!("rustmail-upd-{}", uuid::Uuid::new_v4()));
        let saved = download_and_verify_update(&release, &dir, true)
            .await
            .unwrap();
        assert_eq!(fs::read(&saved).unwrap(), payload);

        // Tampered binary fails SHA-256 verification and cleans up .part.
        let mut bad_rel = release.clone();
        bad_rel.asset_url = Some(format!("http://{addr}/tampered.zip"));
        bad_rel.asset_name = Some("bad.zip".into());
        assert!(
            download_and_verify_update(&bad_rel, &dir, true)
                .await
                .is_err()
        );
        assert!(!dir.join("bad.zip").exists());
        assert!(!dir.join(".bad.zip.part").exists());

        // Missing .sig file is rejected when public key is configured.
        let nosig_cfg = UpdateSettings {
            feed_url: format!("http://{addr}/releases-nosig"),
            signing_public_key: Some(pubkey.clone()),
            require_signature: true,
            ..UpdateSettings::default()
        };
        assert!(
            check_for_update_for_os("0.1.0", &nosig_cfg, false, "windows")
                .await
                .is_err()
        );

        // Tampered SHA256SUMS.txt fails Ed25519 signature verification.
        let badsig_cfg = UpdateSettings {
            feed_url: format!("http://{addr}/releases-badsig"),
            signing_public_key: Some(pubkey),
            require_signature: true,
            ..UpdateSettings::default()
        };
        assert!(
            check_for_update_for_os("0.1.0", &badsig_cfg, false, "windows")
                .await
                .is_err()
        );

        // Plain HTTP to non-loopback or prefix-spoofed loopback host is rejected.
        for bad_url in [
            "http://evil.example.com/releases",
            "http://localhost.evil.com/releases",
            "http://127.0.0.1.evil.com/releases",
        ] {
            let bad_cfg = UpdateSettings {
                feed_url: bad_url.into(),
                ..UpdateSettings::default()
            };
            assert!(
                check_for_update_for_os("0.1.0", &bad_cfg, false, "windows")
                    .await
                    .is_err(),
                "expected {bad_url} to be rejected"
            );
        }

        let _ = fs::remove_dir_all(&dir);
        server.await.unwrap();
    }
}
