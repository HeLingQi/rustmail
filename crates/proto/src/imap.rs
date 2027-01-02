use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rustmail_core::model::{FolderRole, TlsSecurity};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::ProtoError;
use crate::tls::{
    IO_TIMEOUT, MAX_MESSAGE_BYTES, MailStream, validate_protocol_single_line,
    validate_xoauth2_field,
};

const MAX_IMAP_LINE_BYTES: usize = 64 * 1024;
const MAX_IMAP_UNTAGGED_FRAMES: usize = 20_000;
const MAX_IMAP_TOTAL_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
use crate::utf7::decode_mutf7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdleEvent {
    MailboxChanged,
    Timeout,
    Cancelled,
}

#[derive(Debug, Clone)]
pub enum ImapAuth {
    Password(String),
    XOAuth2(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapFolder {
    pub remote_name: String,
    pub display_name: String,
    pub role: FolderRole,
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapFetchedMessage {
    pub uid: u32,
    pub is_read: bool,
    pub is_flagged: bool,
    pub size_bytes: usize,
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapSyncResult {
    pub uid_validity: Option<u32>,
    pub messages: Vec<ImapFetchedMessage>,
}

struct ImapFrame {
    line: String,
    literals: Vec<Vec<u8>>,
}

pub struct ImapClient {
    reader: BufReader<MailStream>,
    tag_seq: u32,
    capabilities: Vec<String>,
}

impl ImapClient {
    pub async fn connect(
        host: &str,
        port: u16,
        tls: TlsSecurity,
        username: &str,
        auth: ImapAuth,
    ) -> Result<Self, ProtoError> {
        match Self::connect_once(host, port, tls, username, &auth, true).await {
            Ok(client) => Ok(client),
            Err(err) => {
                if matches!(auth, ImapAuth::XOAuth2(_))
                    && err
                        .to_string()
                        .to_ascii_lowercase()
                        .contains("authenticated but not connected")
                {
                    tracing::warn!(
                        host,
                        username,
                        error = %err,
                        "IMAP XOAUTH2 returned authenticated-but-not-connected; retrying without SASL-IR"
                    );
                    return Self::connect_once(host, port, tls, username, &auth, false).await;
                }
                Err(err)
            }
        }
    }

    async fn connect_once(
        host: &str,
        port: u16,
        tls: TlsSecurity,
        username: &str,
        auth: &ImapAuth,
        use_sasl_ir: bool,
    ) -> Result<Self, ProtoError> {
        let stream = match tls {
            TlsSecurity::ImplicitTls => MailStream::connect_implicit_tls(host, port).await?,
            TlsSecurity::StartTls | TlsSecurity::Plain => {
                MailStream::connect_plain(host, port).await?
            }
        };
        let mut client = Self {
            reader: BufReader::new(stream),
            tag_seq: 0,
            capabilities: Vec::new(),
        };

        let greeting = client.read_frame().await?;
        if !greeting.line.starts_with("* OK") && !greeting.line.starts_with("* PREAUTH") {
            return Err(ProtoError::Connection(format!(
                "unexpected IMAP greeting: {}",
                crate::tls::sanitize_banner(&greeting.line)
            )));
        }
        client.refresh_capabilities().await?;

        if tls == TlsSecurity::StartTls {
            let resp = client.run_command("STARTTLS").await?;
            if !is_tagged_ok(&resp.0) {
                return Err(ProtoError::Connection(format!(
                    "STARTTLS failed: {}",
                    resp.0
                )));
            }
            let upgraded = client.reader.into_inner().upgrade_starttls(host).await?;
            client.reader = BufReader::new(upgraded);
            client.refresh_capabilities().await?;
        }

        match auth {
            ImapAuth::Password(pass) => {
                let cmd = format!(
                    "LOGIN {} {}",
                    quote_imap_string_checked("IMAP username", username)?,
                    quote_imap_string_checked("IMAP password", pass)?
                );
                let (tagged, _) = client.run_command(&cmd).await?;
                if !is_tagged_ok(&tagged) {
                    tracing::warn!(
                        host,
                        peer = ?client.reader.get_ref().peer_addr(),
                        username,
                        use_sasl_ir,
                        error = %tagged,
                        "IMAP auth rejected"
                    );
                    return Err(ProtoError::Auth(format!("IMAP login failed: {tagged}")));
                }
            }
            ImapAuth::XOAuth2(access_token) => {
                validate_xoauth2_field("IMAP username", username)?;
                validate_xoauth2_field("IMAP XOAuth2 token", access_token)?;
                let raw = format!("user={username}\x01auth=Bearer {access_token}\x01\x01");
                let b64 = BASE64.encode(raw.as_bytes());
                let (tagged, challenge_detail) =
                    client.authenticate_xoauth2(&b64, use_sasl_ir).await?;
                if !is_tagged_ok(&tagged) {
                    let msg = match challenge_detail {
                        Some(detail) if !detail.is_empty() => {
                            format!("IMAP XOAUTH2 failed: {tagged} ({detail})")
                        }
                        _ => format!("IMAP XOAUTH2 failed: {tagged}"),
                    };
                    tracing::warn!(
                        host,
                        peer = ?client.reader.get_ref().peer_addr(),
                        username,
                        use_sasl_ir,
                        error = %tagged,
                        "IMAP auth rejected"
                    );
                    return Err(ProtoError::Auth(msg));
                }
            }
        }

        let _ = client.refresh_capabilities().await;
        // Send RFC 2971 ID after authentication (NetEase 163 requires it before SELECT/FETCH; Exchange prefers post-auth).
        if client.has_cap("ID") {
            let _ = client
                .run_command(
                    "ID (\"name\" \"RustMail\" \"version\" \"0.1\" \"vendor\" \"RustMail\")",
                )
                .await;
        }
        Ok(client)
    }

    pub fn has_cap(&self, cap: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(cap))
    }

    pub async fn refresh_capabilities(&mut self) -> Result<(), ProtoError> {
        let (tagged, frames) = self.run_command("CAPABILITY").await?;
        if !is_tagged_ok(&tagged) {
            return Ok(());
        }
        for f in frames {
            if let Some(rest) = f.line.strip_prefix("* CAPABILITY ") {
                self.capabilities = rest.split_whitespace().map(str::to_owned).collect();
            }
        }
        Ok(())
    }

    pub async fn list_folders(&mut self) -> Result<Vec<ImapFolder>, ProtoError> {
        let (tagged, frames) = self.run_command("LIST \"\" \"*\"").await?;
        if !is_tagged_ok(&tagged) {
            return Err(ProtoError::Protocol(format!("LIST failed: {tagged}")));
        }
        let mut folders = Vec::new();
        for f in frames {
            if let Some(folder) = parse_list_response(&f.line) {
                folders.push(folder);
            }
        }
        Ok(folders)
    }

    pub async fn sync_folder(
        &mut self,
        remote_name: &str,
        since_uid: Option<u32>,
        max_messages: usize,
    ) -> Result<ImapSyncResult, ProtoError> {
        let (sel_tagged, sel_frames) = self
            .run_command(&format!(
                "SELECT {}",
                quote_imap_string_checked("IMAP folder", remote_name)?
            ))
            .await?;
        if !is_tagged_ok(&sel_tagged) {
            return Err(ProtoError::Protocol(format!(
                "SELECT {remote_name} failed: {sel_tagged}"
            )));
        }
        let mut uid_validity = None;
        for f in &sel_frames {
            if let Some(v) = parse_uidvalidity(&f.line) {
                uid_validity = Some(v);
            }
        }

        let search_cmd = match since_uid {
            Some(uid) if uid > 0 => format!("UID SEARCH UID {}:*", uid.saturating_add(1)),
            _ => "UID SEARCH ALL".to_owned(),
        };
        let (srch_tagged, srch_frames) = self.run_command(&search_cmd).await?;
        if !is_tagged_ok(&srch_tagged) {
            return Err(ProtoError::Protocol(format!(
                "UID SEARCH failed: {srch_tagged}"
            )));
        }

        let mut uids = Vec::new();
        for f in &srch_frames {
            if let Some(rest) = f.line.strip_prefix("* SEARCH") {
                for tok in rest.split_whitespace() {
                    if let Ok(uid) = tok.parse::<u32>()
                        && since_uid.is_none_or(|min_uid| uid > min_uid)
                    {
                        uids.push(uid);
                    }
                }
            }
        }
        uids.sort_unstable();
        uids.dedup();
        if max_messages > 0 && uids.len() > max_messages {
            let skip = uids.len() - max_messages;
            uids.drain(..skip);
        }

        let mut messages = Vec::new();
        for chunk in uids.chunks(20) {
            let uid_set = chunk
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let cmd = format!("UID FETCH {uid_set} (UID FLAGS RFC822.SIZE BODY.PEEK[])");
            let (fetch_tagged, fetch_frames) = self.run_command(&cmd).await?;
            if !is_tagged_ok(&fetch_tagged) {
                return Err(ProtoError::Protocol(format!(
                    "UID FETCH failed: {fetch_tagged}"
                )));
            }
            for f in fetch_frames {
                if let Some(msg) = parse_fetch_frame(f) {
                    messages.push(msg);
                }
            }
        }

        Ok(ImapSyncResult {
            uid_validity,
            messages,
        })
    }

    pub async fn append_message(
        &mut self,
        remote_folder: &str,
        flags: &str,
        raw: &[u8],
    ) -> Result<(), ProtoError> {
        let tag = self.next_tag();
        validate_protocol_single_line("IMAP flags", flags)?;
        let header = format!(
            "{tag} APPEND {} ({flags}) {{{}}}\r\n",
            quote_imap_string_checked("IMAP folder", remote_folder)?,
            raw.len()
        );
        write_with_timeout(self.reader.get_mut(), header.as_bytes()).await?;

        let cont = self.read_frame().await?;
        if !cont.line.starts_with('+') {
            return Err(ProtoError::Protocol(format!(
                "APPEND continuation expected, got: {}",
                cont.line
            )));
        }

        tokio::time::timeout(IO_TIMEOUT, async {
            self.reader.get_mut().write_all(raw).await?;
            self.reader.get_mut().write_all(b"\r\n").await?;
            self.reader.get_mut().flush().await
        })
        .await
        .map_err(|_| ProtoError::Connection("IMAP I/O timeout".into()))?
        .map_err(|e| ProtoError::Connection(e.to_string()))?;

        let (tagged, _) = self.read_until_tagged(&tag).await?;
        if !is_tagged_ok(&tagged) {
            return Err(ProtoError::Protocol(format!("APPEND failed: {tagged}")));
        }
        Ok(())
    }

    pub async fn store_flag(
        &mut self,
        remote_folder: &str,
        uid: u32,
        add: bool,
        flag: &str,
    ) -> Result<(), ProtoError> {
        let (sel_tagged, _) = self
            .run_command(&format!(
                "SELECT {}",
                quote_imap_string_checked("IMAP folder", remote_folder)?
            ))
            .await?;
        if !is_tagged_ok(&sel_tagged) {
            return Err(ProtoError::Protocol(format!(
                "SELECT {remote_folder} failed: {sel_tagged}"
            )));
        }
        let op = if add {
            "+FLAGS.SILENT"
        } else {
            "-FLAGS.SILENT"
        };
        let (tagged, _) = self
            .run_command(&{
                validate_protocol_single_line("IMAP flag", flag)?;
                format!("UID STORE {uid} {op} ({flag})")
            })
            .await?;
        if !is_tagged_ok(&tagged) {
            return Err(ProtoError::Protocol(format!("UID STORE failed: {tagged}")));
        }
        Ok(())
    }

    pub async fn move_message(
        &mut self,
        from_folder: &str,
        uid: u32,
        to_folder: &str,
    ) -> Result<(), ProtoError> {
        let (sel_tagged, _) = self
            .run_command(&format!(
                "SELECT {}",
                quote_imap_string_checked("IMAP folder", from_folder)?
            ))
            .await?;
        if !is_tagged_ok(&sel_tagged) {
            return Err(ProtoError::Protocol(format!(
                "SELECT {from_folder} failed: {sel_tagged}"
            )));
        }
        let quoted_dest = quote_imap_string_checked("IMAP destination folder", to_folder)?;
        if self.has_cap("MOVE") {
            let (tagged, _) = self
                .run_command(&format!("UID MOVE {uid} {quoted_dest}"))
                .await?;
            if !is_tagged_ok(&tagged) {
                return Err(ProtoError::Protocol(format!("UID MOVE failed: {tagged}")));
            }
            return Ok(());
        }
        let (copy_tagged, _) = self
            .run_command(&format!("UID COPY {uid} {quoted_dest}"))
            .await?;
        if !is_tagged_ok(&copy_tagged) {
            return Err(ProtoError::Protocol(format!(
                "UID COPY failed: {copy_tagged}"
            )));
        }
        let (del_tagged, _) = self
            .run_command(&format!("UID STORE {uid} +FLAGS.SILENT (\\Deleted)"))
            .await?;
        if !is_tagged_ok(&del_tagged) {
            return Err(ProtoError::Protocol(format!(
                "UID STORE \\Deleted failed: {del_tagged}"
            )));
        }
        let (exp_tagged, _) = self.run_command("EXPUNGE").await?;
        if !is_tagged_ok(&exp_tagged) {
            return Err(ProtoError::Protocol(format!(
                "EXPUNGE failed: {exp_tagged}"
            )));
        }
        Ok(())
    }

    pub async fn create_mailbox(&mut self, display_name: &str) -> Result<String, ProtoError> {
        let remote = crate::utf7::encode_mutf7(display_name);
        let (tagged, _) = self
            .run_command(&format!(
                "CREATE {}",
                quote_imap_string_checked("IMAP mailbox", &remote)?
            ))
            .await?;
        if !is_tagged_ok(&tagged) {
            return Err(ProtoError::Protocol(format!("CREATE failed: {tagged}")));
        }
        Ok(remote)
    }

    pub async fn empty_mailbox(&mut self, remote_folder: &str) -> Result<(), ProtoError> {
        let (sel_tagged, _) = self
            .run_command(&format!(
                "SELECT {}",
                quote_imap_string_checked("IMAP folder", remote_folder)?
            ))
            .await?;
        if !is_tagged_ok(&sel_tagged) {
            return Err(ProtoError::Protocol(format!(
                "SELECT {remote_folder} failed: {sel_tagged}"
            )));
        }
        // Servers may return NO for STORE 1:* on an already-empty mailbox.
        let _ = self
            .run_command("STORE 1:* +FLAGS.SILENT (\\Deleted)")
            .await;
        let (exp_tagged, _) = self.run_command("EXPUNGE").await?;
        if !is_tagged_ok(&exp_tagged) {
            return Err(ProtoError::Protocol(format!(
                "EXPUNGE failed: {exp_tagged}"
            )));
        }
        Ok(())
    }

    pub async fn idle_wait(
        &mut self,
        remote_name: &str,
        max_wait: Duration,
        stop: &AtomicBool,
    ) -> Result<IdleEvent, ProtoError> {
        let (sel_tagged, _) = self
            .run_command(&format!(
                "SELECT {}",
                quote_imap_string_checked("IMAP folder", remote_name)?
            ))
            .await?;
        if !is_tagged_ok(&sel_tagged) {
            return Err(ProtoError::Protocol(format!(
                "SELECT {remote_name} failed: {sel_tagged}"
            )));
        }

        let tag = self.next_tag();
        let line = format!("{tag} IDLE\r\n");
        write_with_timeout(self.reader.get_mut(), line.as_bytes()).await?;

        let cont = self.read_frame().await?;
        if !cont.line.starts_with('+') {
            return Err(ProtoError::Protocol(format!(
                "IDLE continuation expected, got: {}",
                cont.line
            )));
        }

        let deadline = tokio::time::Instant::now() + max_wait;
        let mut outcome = IdleEvent::Timeout;
        // Keep buffer outside timeout slices so a mid-line timeout never drops partial bytes.
        let mut chunk = String::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                outcome = IdleEvent::Cancelled;
                break;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let slice = (deadline - now).min(Duration::from_millis(250));
            let mut limited = (&mut self.reader).take(MAX_IMAP_LINE_BYTES as u64 + 1);
            match tokio::time::timeout(slice, limited.read_line(&mut chunk)).await {
                Err(_) => continue,
                Ok(Err(e)) => return Err(ProtoError::Connection(e.to_string())),
                Ok(Ok(0)) => {
                    return Err(ProtoError::Connection("unexpected EOF during IDLE".into()));
                }
                Ok(Ok(_)) => {
                    if chunk.len() > MAX_IMAP_LINE_BYTES && !chunk.ends_with('\n') {
                        return Err(ProtoError::Protocol(
                            "IMAP IDLE response line exceeds 64 KiB limit".into(),
                        ));
                    }
                    let trimmed = chunk.trim_end_matches(['\r', '\n']);
                    if trimmed.starts_with("* BYE") {
                        return Err(ProtoError::Connection(format!(
                            "server closed IDLE session: {trimmed}"
                        )));
                    }
                    let upper = trimmed.to_ascii_uppercase();
                    let changed = upper.starts_with("* ")
                        && (upper.contains(" EXISTS")
                            || upper.contains(" RECENT")
                            || upper.contains(" EXPUNGE"));
                    chunk.clear();
                    if changed {
                        outcome = IdleEvent::MailboxChanged;
                        break;
                    }
                }
            }
        }

        write_with_timeout(self.reader.get_mut(), b"DONE\r\n").await?;
        let (tagged, _) = self.read_until_tagged(&tag).await?;
        if !is_tagged_ok(&tagged) {
            return Err(ProtoError::Protocol(format!("IDLE DONE failed: {tagged}")));
        }
        Ok(outcome)
    }

    pub async fn logout(&mut self) -> Result<(), ProtoError> {
        let _ = self.run_command("LOGOUT").await;
        Ok(())
    }

    fn next_tag(&mut self) -> String {
        self.tag_seq += 1;
        format!("A{:04}", self.tag_seq)
    }

    async fn run_command(&mut self, command: &str) -> Result<(String, Vec<ImapFrame>), ProtoError> {
        validate_protocol_single_line("IMAP command", command)?;
        let tag = self.next_tag();
        let line = format!("{tag} {command}\r\n");
        write_with_timeout(self.reader.get_mut(), line.as_bytes()).await?;
        self.read_until_tagged(&tag).await
    }

    async fn authenticate_xoauth2(
        &mut self,
        b64_payload: &str,
        use_sasl_ir: bool,
    ) -> Result<(String, Option<String>), ProtoError> {
        let tag = self.next_tag();
        let mut sent_payload = use_sasl_ir && self.has_cap("SASL-IR");
        let cmd = if sent_payload {
            format!("{tag} AUTHENTICATE XOAUTH2 {b64_payload}\r\n")
        } else {
            format!("{tag} AUTHENTICATE XOAUTH2\r\n")
        };
        validate_protocol_single_line("IMAP XOAUTH2 command", cmd.trim_end())?;
        write_with_timeout(self.reader.get_mut(), cmd.as_bytes()).await?;

        const MAX_XOAUTH2_CHALLENGES: usize = 4;
        let mut challenges = 0usize;
        let mut challenge_detail: Option<String> = None;
        loop {
            let frame = self.read_frame().await?;
            if frame.line.starts_with(&tag)
                && frame
                    .line
                    .as_bytes()
                    .get(tag.len())
                    .is_some_and(|b| *b == b' ')
            {
                return Ok((frame.line, challenge_detail));
            }
            if frame.line.starts_with('+') {
                challenges += 1;
                if challenges > MAX_XOAUTH2_CHALLENGES {
                    return Err(ProtoError::Auth(
                        "IMAP XOAUTH2 too many continuation challenges".into(),
                    ));
                }
                let raw_chal = frame.line.trim_start_matches('+').trim();
                if !sent_payload && raw_chal.is_empty() {
                    let reply = format!("{b64_payload}\r\n");
                    write_with_timeout(self.reader.get_mut(), reply.as_bytes()).await?;
                    sent_payload = true;
                } else {
                    if !raw_chal.is_empty() && challenge_detail.is_none() {
                        let decoded = BASE64
                            .decode(raw_chal)
                            .ok()
                            .and_then(|bytes| String::from_utf8(bytes).ok())
                            .unwrap_or_else(|| raw_chal.to_owned());
                        challenge_detail = Some(decoded.chars().take(512).collect());
                    }
                    // Acknowledge error challenge per RFC 4959 / Microsoft / Google XOAUTH2 spec.
                    write_with_timeout(self.reader.get_mut(), b"\r\n").await?;
                }
            }
        }
    }

    async fn read_until_tagged(
        &mut self,
        tag: &str,
    ) -> Result<(String, Vec<ImapFrame>), ProtoError> {
        let mut untagged = Vec::new();
        let mut total_bytes = 0usize;
        loop {
            let frame = self.read_frame().await?;
            if frame.line.starts_with(tag)
                && frame
                    .line
                    .as_bytes()
                    .get(tag.len())
                    .is_some_and(|b| *b == b' ')
            {
                return Ok((frame.line, untagged));
            }
            if frame.line.starts_with('+') {
                return Err(ProtoError::Protocol(format!(
                    "unexpected continuation: {}",
                    frame.line
                )));
            }
            if untagged.len() >= MAX_IMAP_UNTAGGED_FRAMES {
                return Err(ProtoError::Protocol(
                    "IMAP untagged response exceeded frame limit".into(),
                ));
            }
            total_bytes = total_bytes
                .saturating_add(frame.line.len())
                .saturating_add(frame.literals.iter().map(Vec::len).sum::<usize>());
            if total_bytes > MAX_IMAP_TOTAL_RESPONSE_BYTES {
                return Err(ProtoError::Protocol(
                    "IMAP response exceeded 64 MiB limit".into(),
                ));
            }
            untagged.push(frame);
        }
    }

    /// Reads one IMAP logical response line, pulling any `{N}` literals with `read_exact`
    /// so CRLF sequences inside message bodies never corrupt response framing.
    async fn read_frame(&mut self) -> Result<ImapFrame, ProtoError> {
        let mut line = String::new();
        let mut literals = Vec::new();

        loop {
            let chunk = crate::tls::read_line_bounded(&mut self.reader, MAX_IMAP_LINE_BYTES, "IMAP")
                .await?;
            let trimmed = chunk.trim_end_matches(['\r', '\n']);
            if line.len().saturating_add(trimmed.len()) > MAX_IMAP_LINE_BYTES {
                return Err(ProtoError::Protocol(
                    "IMAP response line exceeds 64 KiB limit".into(),
                ));
            }
            line.push_str(trimmed);

            if let Some(lit_len) = parse_trailing_literal_len(trimmed) {
                if lit_len > MAX_MESSAGE_BYTES {
                    return Err(ProtoError::Protocol(format!(
                        "IMAP literal {lit_len} exceeds 64 MiB limit"
                    )));
                }
                let mut data = vec![0u8; lit_len];
                tokio::time::timeout(IO_TIMEOUT, self.reader.read_exact(&mut data))
                    .await
                    .map_err(|_| ProtoError::Connection("IMAP literal timeout".into()))?
                    .map_err(|e| ProtoError::Connection(e.to_string()))?;
                literals.push(data);
                continue;
            }
            break;
        }

        Ok(ImapFrame { line, literals })
    }
}

async fn write_with_timeout(stream: &mut MailStream, bytes: &[u8]) -> Result<(), ProtoError> {
    tokio::time::timeout(IO_TIMEOUT, async {
        stream.write_all(bytes).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| ProtoError::Connection("IMAP I/O timeout".into()))?
    .map_err(|e| ProtoError::Connection(e.to_string()))
}

fn is_tagged_ok(line: &str) -> bool {
    line.split_once(' ')
        .is_some_and(|(_, rest)| rest.starts_with("OK"))
}

fn quote_imap_string_checked(label: &str, s: &str) -> Result<String, ProtoError> {
    validate_protocol_single_line(label, s)?;
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

fn parse_trailing_literal_len(line: &str) -> Option<usize> {
    let rest = line.strip_suffix('}')?;
    let (_, digits) = rest.rsplit_once('{')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

fn parse_uidvalidity(line: &str) -> Option<u32> {
    let upper = line.to_ascii_uppercase();
    let idx = upper.find("UIDVALIDITY ")?;
    let digits: String = upper[idx + "UIDVALIDITY ".len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn parse_list_response(line: &str) -> Option<ImapFolder> {
    let rest = line.strip_prefix("* LIST ")?;
    let (attrs, after_attrs) = if let Some(inner) = rest.strip_prefix('(') {
        let close = inner.find(')')?;
        (&inner[..close], inner[close + 1..].trim_start())
    } else {
        ("", rest)
    };
    let lower_attrs = attrs.to_ascii_lowercase();
    let selectable = !lower_attrs.contains("\\noselect");

    // Skip delimiter token (either quoted or NIL).
    let after_delim = if let Some(q) = after_attrs.strip_prefix('"') {
        let end = q.find('"')?;
        q[end + 1..].trim_start()
    } else {
        after_attrs.split_once(' ')?.1.trim_start()
    };

    let remote_name = parse_imap_atom_or_quoted(after_delim);
    if remote_name.is_empty() {
        return None;
    }
    let display_name = decode_mutf7(&remote_name);
    let role = infer_folder_role(&lower_attrs, &display_name);
    Some(ImapFolder {
        remote_name,
        display_name,
        role,
        selectable,
    })
}

fn parse_imap_atom_or_quoted(s: &str) -> String {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(esc) = chars.next() {
                    out.push(esc);
                }
            } else if c == '"' {
                break;
            } else {
                out.push(c);
            }
        }
        out
    } else {
        s.to_owned()
    }
}

fn infer_folder_role(lower_attrs: &str, display_name: &str) -> FolderRole {
    if lower_attrs.contains("\\sent") {
        return FolderRole::Sent;
    }
    if lower_attrs.contains("\\drafts") {
        return FolderRole::Drafts;
    }
    if lower_attrs.contains("\\trash") {
        return FolderRole::Trash;
    }
    if lower_attrs.contains("\\junk") || lower_attrs.contains("\\spam") {
        return FolderRole::Spam;
    }
    let lower = display_name.to_ascii_lowercase();
    match lower.as_str() {
        "inbox" | "收件箱" | "已收邮件" => FolderRole::Inbox,
        "sent" | "sent messages" | "sent items" | "已发送" | "已发邮件" => FolderRole::Sent,
        "drafts" | "草稿" | "草稿箱" => FolderRole::Drafts,
        "trash" | "deleted" | "deleted messages" | "已删除" | "废纸篓" | "回收站" => {
            FolderRole::Trash
        }
        "junk" | "spam" | "垃圾邮件" => FolderRole::Spam,
        _ => FolderRole::Custom,
    }
}

fn parse_fetch_frame(frame: ImapFrame) -> Option<ImapFetchedMessage> {
    if !frame.line.starts_with("* ") || !frame.line.to_ascii_uppercase().contains(" FETCH ") {
        return None;
    }
    let raw = frame.literals.into_iter().next().unwrap_or_default();
    let upper = frame.line.to_ascii_uppercase();
    let uid = extract_number_after(&upper, "UID ")?;
    let size_bytes = extract_number_after(&upper, "RFC822.SIZE ")
        .map(|n| n as usize)
        .unwrap_or(raw.len());
    let flags_lower = extract_flags(&frame.line).to_ascii_lowercase();
    Some(ImapFetchedMessage {
        uid,
        is_read: flags_lower.contains("\\seen"),
        is_flagged: flags_lower.contains("\\flagged"),
        size_bytes,
        raw,
    })
}

fn extract_number_after(haystack: &str, key: &str) -> Option<u32> {
    let idx = haystack.find(key)?;
    let digits: String = haystack[idx + key.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn extract_flags(line: &str) -> &str {
    let upper = line.to_ascii_uppercase();
    let Some(idx) = upper.find("FLAGS (") else {
        return "";
    };
    let start = idx + "FLAGS (".len();
    line[start..]
        .find(')')
        .map(|end| &line[start..start + end])
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    #[test]
    fn rejects_crlf_in_imap_quoted_strings() {
        assert!(quote_imap_string_checked("IMAP folder", "INBOX").is_ok());
        assert!(quote_imap_string_checked("IMAP folder", "INBOX\r\nLOGOUT").is_err());
        assert!(quote_imap_string_checked("IMAP password", "pw\0bad").is_err());
    }

    #[tokio::test]
    async fn rejects_oversized_imap_literal_without_allocating() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = sock
                .write_all(b"* 1 FETCH (UID 1 BODY[] {100000000}\r\n")
                .await;
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let stream = MailStream::Plain(tcp);
        let mut client = ImapClient {
            reader: BufReader::new(stream),
            tag_seq: 0,
            capabilities: Vec::new(),
        };
        let err = client.read_frame().await.err().unwrap();
        assert!(matches!(err, ProtoError::Protocol(_)));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_excessive_xoauth2_continuations() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
            for _ in 0..8 {
                if sock.write_all(b"+ \r\n").await.is_err() {
                    break;
                }
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
            }
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut client = ImapClient {
            reader: BufReader::new(MailStream::Plain(tcp)),
            tag_seq: 0,
            capabilities: vec!["SASL-IR".into()],
        };
        let err = client
            .authenticate_xoauth2("dGVzdA==", true)
            .await
            .err()
            .unwrap();
        assert!(matches!(err, ProtoError::Auth(_)));
        server.abort();
    }

    #[tokio::test]
    async fn authenticate_xoauth2_two_step_when_sasl_ir_disabled() {
        use tokio::io::AsyncBufReadExt;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let (rd, mut wr) = sock.into_split();
            let mut reader = BufReader::new(rd);
            let mut first = String::new();
            reader.read_line(&mut first).await.unwrap();
            assert_eq!(first, "A0001 AUTHENTICATE XOAUTH2\r\n");
            wr.write_all(b"+ \r\n").await.unwrap();
            let mut second = String::new();
            reader.read_line(&mut second).await.unwrap();
            assert_eq!(second, "dGVzdA==\r\n");
            wr.write_all(b"A0001 OK authenticated\r\n").await.unwrap();
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut client = ImapClient {
            reader: BufReader::new(MailStream::Plain(tcp)),
            tag_seq: 0,
            capabilities: vec!["SASL-IR".into()],
        };
        let (tagged, detail) = client
            .authenticate_xoauth2("dGVzdA==", false)
            .await
            .unwrap();
        assert_eq!(tagged, "A0001 OK authenticated");
        assert!(detail.is_none());
        server.await.unwrap();
    }
}
