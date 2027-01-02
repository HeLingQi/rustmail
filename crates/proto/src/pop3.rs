use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rustmail_core::model::TlsSecurity;
use tokio::io::{AsyncWriteExt, BufReader};

use crate::ProtoError;
use crate::tls::{
    IO_TIMEOUT, MAX_MESSAGE_BYTES, MailStream, validate_protocol_single_line,
    validate_xoauth2_field,
};

#[derive(Debug, Clone)]
pub enum Pop3Auth {
    Password(String),
    XOAuth2(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pop3Message {
    pub uidl: String,
    pub raw: Vec<u8>,
}

pub struct Pop3Client {
    reader: BufReader<MailStream>,
}

impl Pop3Client {
    pub async fn connect(
        host: &str,
        port: u16,
        tls: TlsSecurity,
        username: &str,
        auth: Pop3Auth,
    ) -> Result<Self, ProtoError> {
        let stream = match tls {
            TlsSecurity::ImplicitTls => MailStream::connect_implicit_tls(host, port).await?,
            TlsSecurity::StartTls | TlsSecurity::Plain => {
                MailStream::connect_plain(host, port).await?
            }
        };
        let mut client = Self {
            reader: BufReader::new(stream),
        };

        let greeting = client.read_line().await?;
        if !greeting.starts_with("+OK") {
            return Err(ProtoError::Connection(format!(
                "unexpected POP3 greeting: {}",
                crate::tls::sanitize_banner(&greeting)
            )));
        }

        if tls == TlsSecurity::StartTls {
            client.send_cmd("STLS").await?;
            let resp = client.read_line().await?;
            if !resp.starts_with("+OK") {
                return Err(ProtoError::Connection(format!("POP3 STLS failed: {resp}")));
            }
            let upgraded = client.reader.into_inner().upgrade_starttls(host).await?;
            client.reader = BufReader::new(upgraded);
        }

        match auth {
            Pop3Auth::Password(pass) => {
                validate_protocol_single_line("POP3 username", username)?;
                validate_protocol_single_line("POP3 password", &pass)?;
                client.send_cmd(&format!("USER {username}")).await?;
                let user_resp = client.read_line().await?;
                if !user_resp.starts_with("+OK") {
                    return Err(ProtoError::Auth(format!("POP3 USER failed: {user_resp}")));
                }
                client.send_cmd(&format!("PASS {pass}")).await?;
                let pass_resp = client.read_line().await?;
                if !pass_resp.starts_with("+OK") {
                    return Err(ProtoError::Auth(format!("POP3 PASS failed: {pass_resp}")));
                }
            }
            Pop3Auth::XOAuth2(token) => {
                validate_xoauth2_field("POP3 username", username)?;
                validate_xoauth2_field("POP3 XOAuth2 token", &token)?;
                let raw = format!("user={username}\x01auth=Bearer {token}\x01\x01");
                let b64 = BASE64.encode(raw.as_bytes());
                client.send_cmd(&format!("AUTH XOAUTH2 {b64}")).await?;
                let resp = client.read_line().await?;
                if !resp.starts_with("+OK") {
                    return Err(ProtoError::Auth(format!("POP3 XOAUTH2 failed: {resp}")));
                }
            }
        }

        Ok(client)
    }

    pub async fn uidl(&mut self) -> Result<Vec<(u32, String)>, ProtoError> {
        const MAX_POP3_UIDL_ENTRIES: usize = 50_000;
        self.send_cmd("UIDL").await?;
        let status = self.read_line().await?;
        if !status.starts_with("+OK") {
            return Err(ProtoError::Protocol(format!("POP3 UIDL failed: {status}")));
        }
        let mut out = Vec::new();
        loop {
            let line = self.read_line().await?;
            if line == "." {
                break;
            }
            if out.len() >= MAX_POP3_UIDL_ENTRIES {
                return Err(ProtoError::Protocol("POP3 UIDL exceeds entry limit".into()));
            }
            if let Some((num_s, uidl)) = line.split_once(' ')
                && let Ok(num) = num_s.trim().parse::<u32>()
            {
                out.push((num, uidl.trim().to_owned()));
            }
        }
        Ok(out)
    }

    /// Downloads one message and unstuffs RFC 1939 leading `..` lines.
    pub async fn retr(&mut self, msg_num: u32) -> Result<Vec<u8>, ProtoError> {
        const MAX_POP3_LINE_BYTES: usize = 16 * 1024;
        self.send_cmd(&format!("RETR {msg_num}")).await?;
        let status = self.read_line().await?;
        if !status.starts_with("+OK") {
            return Err(ProtoError::Protocol(format!("POP3 RETR failed: {status}")));
        }
        let mut raw = Vec::new();
        let mut buf = Vec::new();
        loop {
            let remaining = MAX_MESSAGE_BYTES.saturating_sub(raw.len());
            let line_cap = MAX_POP3_LINE_BYTES.min(remaining.saturating_add(16));
            let n = crate::tls::read_until_newline_bounded(
                &mut self.reader,
                &mut buf,
                line_cap,
                "POP3",
            )
            .await?;
            if n == 0 {
                return Err(ProtoError::Connection(
                    "unexpected EOF during POP3 RETR".into(),
                ));
            }
            if buf == b".\r\n" || buf == b".\n" {
                break;
            }
            let chunk = if buf.starts_with(b"..") {
                &buf[1..]
            } else {
                &buf[..]
            };
            if raw.len().saturating_add(chunk.len()) > MAX_MESSAGE_BYTES {
                return Err(ProtoError::Protocol(
                    "POP3 message exceeds 64 MiB limit".into(),
                ));
            }
            raw.extend_from_slice(chunk);
        }
        Ok(raw)
    }

    pub async fn dele(&mut self, msg_num: u32) -> Result<(), ProtoError> {
        self.send_cmd(&format!("DELE {msg_num}")).await?;
        let status = self.read_line().await?;
        if !status.starts_with("+OK") {
            return Err(ProtoError::Protocol(format!("POP3 DELE failed: {status}")));
        }
        Ok(())
    }

    pub async fn quit(&mut self) -> Result<(), ProtoError> {
        let _ = self.send_cmd("QUIT").await;
        let _ = self.read_line().await;
        Ok(())
    }

    async fn send_cmd(&mut self, cmd: &str) -> Result<(), ProtoError> {
        validate_protocol_single_line("POP3 command", cmd)?;
        tokio::time::timeout(IO_TIMEOUT, async {
            self.reader
                .get_mut()
                .write_all(format!("{cmd}\r\n").as_bytes())
                .await?;
            self.reader.get_mut().flush().await
        })
        .await
        .map_err(|_| ProtoError::Connection("POP3 I/O timeout".into()))?
        .map_err(|e| ProtoError::Connection(e.to_string()))?;
        Ok(())
    }

    async fn read_line(&mut self) -> Result<String, ProtoError> {
        const MAX_POP3_LINE_BYTES: usize = 16 * 1024;
        let line =
            crate::tls::read_line_bounded(&mut self.reader, MAX_POP3_LINE_BYTES, "POP3").await?;
        Ok(line.trim_end_matches(['\r', '\n']).to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn rejects_crlf_in_pop3_commands() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = tokio::spawn(async move {
            let _ = listener.accept().await;
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let stream = MailStream::Plain(tcp);
        let mut client = Pop3Client {
            reader: BufReader::new(stream),
        };
        let err = client.send_cmd("USER a@b.com\r\nQUIT").await.unwrap_err();
        assert!(matches!(err, ProtoError::Protocol(_)));
    }
}
