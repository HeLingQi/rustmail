use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rustmail_core::model::TlsSecurity;
use tokio::io::{AsyncWriteExt, BufReader};

use crate::ProtoError;
use crate::tls::{IO_TIMEOUT, MailStream, validate_protocol_single_line, validate_xoauth2_field};

#[derive(Debug, Clone)]
pub enum SmtpAuth {
    Password {
        username: String,
        password: String,
    },
    XOAuth2 {
        username: String,
        access_token: String,
    },
}

pub struct SmtpClient {
    reader: BufReader<MailStream>,
    ehlo_caps: Vec<String>,
}

impl SmtpClient {
    pub async fn connect(
        host: &str,
        port: u16,
        tls: TlsSecurity,
        auth: &SmtpAuth,
    ) -> Result<Self, ProtoError> {
        let stream = match tls {
            TlsSecurity::ImplicitTls => MailStream::connect_implicit_tls(host, port).await?,
            TlsSecurity::StartTls | TlsSecurity::Plain => {
                MailStream::connect_plain(host, port).await?
            }
        };
        let mut client = Self {
            reader: BufReader::new(stream),
            ehlo_caps: Vec::new(),
        };

        let (code, text) = client.read_reply().await?;
        if code != 220 {
            return Err(ProtoError::Connection(format!(
                "unexpected SMTP greeting {code}: {}",
                crate::tls::sanitize_banner(&text)
            )));
        }

        client.ehlo().await?;

        if tls == TlsSecurity::StartTls {
            client.send_line("STARTTLS").await?;
            let (code, text) = client.read_reply().await?;
            if code != 220 {
                return Err(ProtoError::Connection(format!(
                    "SMTP STARTTLS failed {code}: {text}"
                )));
            }
            let upgraded = client.reader.into_inner().upgrade_starttls(host).await?;
            client.reader = BufReader::new(upgraded);
            client.ehlo().await?;
        }

        client.authenticate(auth).await?;
        Ok(client)
    }

    pub async fn test_connection(
        host: &str,
        port: u16,
        tls: TlsSecurity,
        auth: &SmtpAuth,
    ) -> Result<(), ProtoError> {
        let mut client = Self::connect(host, port, tls, auth).await?;
        client.quit().await
    }

    pub async fn send_raw(
        &mut self,
        from_addr: &str,
        rcpts: &[String],
        raw: &[u8],
    ) -> Result<String, ProtoError> {
        validate_smtp_addr("MAIL FROM", from_addr)?;
        for rcpt in rcpts {
            validate_smtp_addr("RCPT TO", rcpt)?;
        }
        self.send_line(&format!("MAIL FROM:<{from_addr}>")).await?;
        let (code, text) = self.read_reply().await?;
        if code != 250 {
            return Err(ProtoError::SmtpReply {
                code,
                message: format!("MAIL FROM failed: {text}"),
            });
        }

        for rcpt in rcpts {
            self.send_line(&format!("RCPT TO:<{rcpt}>")).await?;
            let (code, text) = self.read_reply().await?;
            if !matches!(code, 250 | 251) {
                return Err(ProtoError::SmtpReply {
                    code,
                    message: format!("RCPT TO <{rcpt}> failed: {text}"),
                });
            }
        }

        self.send_line("DATA").await?;
        let (code, text) = self.read_reply().await?;
        if code != 354 {
            return Err(ProtoError::SmtpReply {
                code,
                message: format!("DATA rejected: {text}"),
            });
        }

        let stuffed = dot_stuff(raw);
        tokio::time::timeout(IO_TIMEOUT, async {
            self.reader.get_mut().write_all(&stuffed).await?;
            if !stuffed.ends_with(b"\r\n") {
                self.reader.get_mut().write_all(b"\r\n").await?;
            }
            self.reader.get_mut().write_all(b".\r\n").await?;
            self.reader.get_mut().flush().await
        })
        .await
        .map_err(|_| ProtoError::Connection("SMTP I/O timeout".into()))?
        .map_err(|e| ProtoError::Connection(e.to_string()))?;

        let (code, text) = self.read_reply().await?;
        if code != 250 {
            return Err(ProtoError::SmtpReply {
                code,
                message: format!("message rejected: {text}"),
            });
        }
        Ok(text)
    }

    pub async fn quit(&mut self) -> Result<(), ProtoError> {
        let _ = self.send_line("QUIT").await;
        let _ = self.read_reply().await;
        Ok(())
    }

    async fn ehlo(&mut self) -> Result<(), ProtoError> {
        self.send_line("EHLO rustmail.local").await?;
        let (code, text) = self.read_reply().await?;
        if code != 250 {
            return Err(ProtoError::Protocol(format!("EHLO failed {code}: {text}")));
        }
        self.ehlo_caps = text.lines().map(str::to_ascii_uppercase).collect();
        Ok(())
    }

    async fn authenticate(&mut self, auth: &SmtpAuth) -> Result<(), ProtoError> {
        match auth {
            SmtpAuth::XOAuth2 {
                username,
                access_token,
            } => {
                validate_xoauth2_field("SMTP username", username)?;
                validate_xoauth2_field("SMTP XOAuth2 token", access_token)?;
                let raw = format!("user={username}\x01auth=Bearer {access_token}\x01\x01");
                let b64 = BASE64.encode(raw.as_bytes());
                self.send_line(&format!("AUTH XOAUTH2 {b64}")).await?;
                let (mut code, mut text) = self.read_reply().await?;
                let mut challenge: Option<String> = None;
                if code == 334 {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        self.send_line(&b64).await?;
                    } else {
                        let decoded = BASE64
                            .decode(trimmed)
                            .ok()
                            .and_then(|bytes| String::from_utf8(bytes).ok())
                            .unwrap_or_else(|| trimmed.to_owned());
                        challenge = Some(decoded.chars().take(512).collect());
                        self.send_line("").await?;
                    }
                    (code, text) = self.read_reply().await?;
                }
                if code != 235 {
                    let msg = match challenge {
                        Some(detail) if !detail.is_empty() => {
                            format!("SMTP XOAUTH2 failed {code}: {text} ({detail})")
                        }
                        _ => format!("SMTP XOAUTH2 failed {code}: {text}"),
                    };
                    return Err(ProtoError::Auth(msg));
                }
            }
            SmtpAuth::Password { username, password } => {
                validate_protocol_single_line("SMTP username", username)?;
                validate_protocol_single_line("SMTP password", password)?;
                let use_plain = self
                    .ehlo_caps
                    .iter()
                    .any(|c| c.contains("AUTH") && c.contains("PLAIN"));
                if use_plain || self.ehlo_caps.is_empty() {
                    let mut raw = Vec::new();
                    raw.push(0);
                    raw.extend_from_slice(username.as_bytes());
                    raw.push(0);
                    raw.extend_from_slice(password.as_bytes());
                    let b64 = BASE64.encode(&raw);
                    self.send_line(&format!("AUTH PLAIN {b64}")).await?;
                    let (code, text) = self.read_reply().await?;
                    if code != 235 {
                        return Err(ProtoError::Auth(format!(
                            "SMTP AUTH PLAIN failed {code}: {text}"
                        )));
                    }
                } else {
                    self.send_line("AUTH LOGIN").await?;
                    let (code, text) = self.read_reply().await?;
                    if code != 334 {
                        return Err(ProtoError::Auth(format!(
                            "SMTP AUTH LOGIN failed {code}: {text}"
                        )));
                    }
                    self.send_line(&BASE64.encode(username.as_bytes())).await?;
                    let (code, text) = self.read_reply().await?;
                    if code != 334 {
                        return Err(ProtoError::Auth(format!(
                            "SMTP AUTH LOGIN user failed {code}: {text}"
                        )));
                    }
                    self.send_line(&BASE64.encode(password.as_bytes())).await?;
                    let (code, text) = self.read_reply().await?;
                    if code != 235 {
                        return Err(ProtoError::Auth(format!(
                            "SMTP AUTH LOGIN pass failed {code}: {text}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), ProtoError> {
        validate_protocol_single_line("SMTP command", line)?;
        tokio::time::timeout(IO_TIMEOUT, async {
            self.reader
                .get_mut()
                .write_all(format!("{line}\r\n").as_bytes())
                .await?;
            self.reader.get_mut().flush().await
        })
        .await
        .map_err(|_| ProtoError::Connection("SMTP I/O timeout".into()))?
        .map_err(|e| ProtoError::Connection(e.to_string()))?;
        Ok(())
    }

    async fn read_reply(&mut self) -> Result<(u16, String), ProtoError> {
        const MAX_SMTP_LINE_BYTES: usize = 16 * 1024;
        const MAX_SMTP_REPLY_LINES: usize = 256;
        let mut collected = Vec::new();
        loop {
            if collected.len() >= MAX_SMTP_REPLY_LINES {
                return Err(ProtoError::Protocol("SMTP reply exceeded line limit".into()));
            }
            let line = crate::tls::read_line_bounded(&mut self.reader, MAX_SMTP_LINE_BYTES, "SMTP")
                .await?;
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let Some(code) = trimmed.get(..3).and_then(|s| s.parse::<u16>().ok()) else {
                return Err(ProtoError::Protocol(format!(
                    "invalid SMTP code: {trimmed}"
                )));
            };
            let rest = trimmed.get(4..).unwrap_or("");
            collected.push(rest.to_owned());
            let sep = trimmed.as_bytes().get(3).copied();
            if sep != Some(b'-') {
                return Ok((code, collected.join("\n")));
            }
        }
    }
}

/// RFC 5321 transparency: normalize line endings to CRLF and double any leading `.` byte.
pub fn dot_stuff(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 16);
    let mut at_line_start = true;
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        if at_line_start && b == b'.' {
            out.push(b'.');
        }
        if b == b'\r' {
            out.push(b'\r');
            if raw.get(i + 1) == Some(&b'\n') {
                out.push(b'\n');
                i += 1;
            } else {
                out.push(b'\n');
            }
            at_line_start = true;
        } else if b == b'\n' {
            out.push(b'\r');
            out.push(b'\n');
            at_line_start = true;
        } else {
            out.push(b);
            at_line_start = false;
        }
        i += 1;
    }
    out
}

fn validate_smtp_addr(label: &str, addr: &str) -> Result<(), ProtoError> {
    validate_protocol_single_line(label, addr)?;
    if addr.contains('<') || addr.contains('>') {
        return Err(ProtoError::Protocol(format!(
            "invalid angle bracket in {label}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_stuff_doubles_leading_dots_and_normalizes_crlf() {
        let input = b"hello\n.leading\r\n..double\nend";
        let stuffed = dot_stuff(input);
        assert_eq!(stuffed, b"hello\r\n..leading\r\n...double\r\nend");
    }

    #[test]
    fn rejects_crlf_and_angle_bracket_injection_in_smtp_addresses() {
        assert!(validate_smtp_addr("MAIL FROM", "a@example.com").is_ok());
        assert!(validate_smtp_addr("MAIL FROM", "a@example.com>\r\nDATA").is_err());
        assert!(validate_smtp_addr("RCPT TO", "b@example.com\nRSET").is_err());
        assert!(validate_smtp_addr("RCPT TO", "<b@example.com>").is_err());
    }

    #[tokio::test]
    async fn smtp_reply_handles_multibyte_utf8_without_panic() {
        for payload in ["a中\r\n", "\r\n", "25\r\n"] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let body = payload.to_owned();
            tokio::spawn(async move {
                if let Ok((mut s, _)) = listener.accept().await {
                    let _ = s.write_all(body.as_bytes()).await;
                }
            });
            let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let mut client = SmtpClient {
                reader: BufReader::new(MailStream::Plain(tcp)),
                ehlo_caps: Vec::new(),
            };
            assert!(matches!(client.read_reply().await, Err(ProtoError::Protocol(_))));
        }
    }
}
