use std::fs;
use std::path::Path;

use uuid::Uuid;

use crate::blob::BlobStore;
use crate::db::{MailDb, NewMessage};
use crate::error::CoreError;
use crate::mime::{build_raw_email, parse_raw_email};
use crate::model::{AttachmentMeta, ComposeDraft, Contact, ContactGroup};

const MAX_EML_IMPORT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_MBOX_IMPORT_BYTES: u64 = 512 * 1024 * 1024;

pub fn import_eml_file(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    folder_id: &str,
    path: &Path,
) -> Result<String, CoreError> {
    if fs::metadata(path)?.len() > MAX_EML_IMPORT_BYTES {
        return Err(CoreError::InvalidInput("EML 文件超出 50MB 导入上限".into()));
    }
    let raw = fs::read(path)?;
    import_raw_email_bytes(db, blobs, account_id, folder_id, &raw)
}

pub fn export_message_to_eml(
    db: &MailDb,
    blobs: &BlobStore,
    message_id: &str,
    dest: &Path,
) -> Result<(), CoreError> {
    let detail = db
        .get_message_detail(message_id)?
        .ok_or_else(|| CoreError::NotFound(format!("message {message_id}")))?;
    let raw = if let Some(hash) = detail.raw_blob_hash.as_deref()
        && blobs.exists(hash)
    {
        blobs.get(hash)?
    } else {
        let draft = ComposeDraft {
            from_name: detail.summary.from_name,
            from_addr: detail.summary.from_addr,
            to_addrs: detail
                .summary
                .to_addrs
                .into_iter()
                .map(|a| (String::new(), a))
                .collect(),
            cc_addrs: detail
                .cc_addrs
                .into_iter()
                .map(|a| (String::new(), a))
                .collect(),
            bcc_addrs: Vec::new(),
            subject: detail.summary.subject,
            text_body: detail.text_body,
            html_body: detail.html_body,
            in_reply_to: None,
            attachments: Vec::new(),
        };
        build_raw_email(&draft)?
    };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest, raw)?;
    Ok(())
}

const MAX_MBOX_IMPORT_MESSAGES: usize = 10_000;
const MAX_MBOX_SINGLE_MESSAGE_BYTES: usize = 50 * 1024 * 1024;
const MAX_CONTACT_IMPORT_ROWS: usize = 20_000;

/// Imports standard RFC 4155 MBOX or Foxmail `.box` archives into `folder_id` in streaming mode.
pub fn import_mbox_file(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    folder_id: &str,
    path: &Path,
) -> Result<usize, CoreError> {
    if fs::metadata(path)?.len() > MAX_MBOX_IMPORT_BYTES {
        return Err(CoreError::InvalidInput(
            "MBOX/BOX 文件超出 512MB 导入上限".into(),
        ));
    }
    const FOXMAIL_DELIM: &[u8] = &[0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x11, 0x11];
    let mut is_foxmail = false;
    {
        use std::io::Read;
        let mut probe = [0u8; 64 * 1024];
        let mut f = fs::File::open(path)?;
        let n = f.read(&mut probe)?;
        if probe[..n].windows(FOXMAIL_DELIM.len()).any(|w| w == FOXMAIL_DELIM) {
            is_foxmail = true;
        }
    }
    let mut imported = 0usize;
    let mut import_one = |buf: &[u8]| -> Result<(), CoreError> {
        let trimmed = buf.trim_ascii();
        if trimmed.is_empty() {
            return Ok(());
        }
        if imported >= MAX_MBOX_IMPORT_MESSAGES {
            return Err(CoreError::InvalidInput(format!(
                "MBOX/BOX 邮件数量超过 {MAX_MBOX_IMPORT_MESSAGES} 封上限"
            )));
        }
        import_raw_email_bytes(db, blobs, account_id, folder_id, trimmed)?;
        imported += 1;
        Ok(())
    };

    if is_foxmail {
        use std::io::Read;
        let mut reader = std::io::BufReader::new(fs::File::open(path)?);
        let mut current = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if current.len().saturating_add(n) > MAX_MBOX_SINGLE_MESSAGE_BYTES + FOXMAIL_DELIM.len() {
                return Err(CoreError::InvalidInput("单封邮件超出 50MB 导入上限".into()));
            }
            current.extend_from_slice(&chunk[..n]);
            while let Some(pos) = current
                .windows(FOXMAIL_DELIM.len())
                .position(|w| w == FOXMAIL_DELIM)
            {
                let msg = current[..pos].to_vec();
                current.drain(..pos + FOXMAIL_DELIM.len());
                import_one(&msg)?;
            }
        }
        import_one(&current)?;
        return Ok(imported);
    }

    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(fs::File::open(path)?);
    let mut line = Vec::with_capacity(1024);
    let mut current: Option<Vec<u8>> = None;
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if line.starts_with(b"From ") {
            if let Some(buf) = current.take() {
                import_one(&buf)?;
            }
            current = Some(Vec::new());
            continue;
        }
        let target = current.get_or_insert_with(Vec::new);
        let slice = if line.starts_with(b">From ") {
            &line[1..]
        } else {
            &line[..]
        };
        if target.len().saturating_add(slice.len()) > MAX_MBOX_SINGLE_MESSAGE_BYTES {
            return Err(CoreError::InvalidInput("单封邮件超出 50MB 导入上限".into()));
        }
        target.extend_from_slice(slice);
    }
    if let Some(buf) = current {
        import_one(&buf)?;
    }
    Ok(imported)
}

pub fn export_folder_to_mbox(
    db: &MailDb,
    blobs: &BlobStore,
    folder_id: &str,
    dest: &Path,
) -> Result<usize, CoreError> {
    let expected_account_id = db.get_folder_account_id(folder_id)?;
    let summaries = db.list_messages_in_folder(
        folder_id,
        crate::ipc::MessageFilter::All,
        crate::ipc::MessageSort::DateAsc,
    )?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::File::create(dest)?;
    let mut out = std::io::BufWriter::new(file);
    use std::io::Write;
    let mut count = 0usize;
    for sum in summaries {
        if let Some(ref acc_id) = expected_account_id
            && &sum.account_id != acc_id
        {
            continue;
        }
        let Some(detail) = db.get_message_detail(&sum.id)? else {
            continue;
        };
        let raw = if let Some(hash) = detail.raw_blob_hash.as_deref()
            && blobs.exists(hash)
        {
            blobs.get(hash)?
        } else {
            build_raw_email(&ComposeDraft {
                from_name: detail.summary.from_name.clone(),
                from_addr: detail.summary.from_addr.clone(),
                to_addrs: detail
                    .summary
                    .to_addrs
                    .iter()
                    .map(|a| (String::new(), a.clone()))
                    .collect(),
                cc_addrs: detail
                    .cc_addrs
                    .iter()
                    .map(|a| (String::new(), a.clone()))
                    .collect(),
                bcc_addrs: Vec::new(),
                subject: detail.summary.subject.clone(),
                text_body: detail.text_body,
                html_body: detail.html_body,
                in_reply_to: None,
                attachments: Vec::new(),
            })?
        };
        let sender = if detail.summary.from_addr.is_empty() {
            "unknown@local"
        } else {
            detail.summary.from_addr.as_str()
        };
        write!(out, "From {sender} Thu Jan  1 00:00:00 1970\r\n")?;
        for line in raw.split(|b| *b == b'\n') {
            let clean = line.strip_suffix(b"\r").unwrap_or(line);
            if clean.starts_with(b"From ") {
                out.write_all(b">")?;
            }
            out.write_all(clean)?;
            out.write_all(b"\r\n")?;
        }
        out.write_all(b"\r\n")?;
        count += 1;
    }
    out.flush()?;
    Ok(count)
}

/// Imports contacts from CSV supporting both Chinese (畅邮/QQ邮箱) and English headers.
pub fn import_contacts_csv(db: &MailDb, path: &Path) -> Result<usize, CoreError> {
    import_contacts_csv_for_user(db, "", path)
}

pub fn import_contacts_csv_for_user(
    db: &MailDb,
    owner_user_id: &str,
    path: &Path,
) -> Result<usize, CoreError> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_path(path)
        .map_err(|e| CoreError::InvalidInput(format!("read csv failed: {e}")))?;
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| CoreError::InvalidInput(format!("read csv headers: {e}")))?
        .iter()
        .map(|h| h.trim().trim_start_matches('\u{feff}').to_ascii_lowercase())
        .collect();

    let name_col = find_col(&headers, &["姓名", "名称", "name", "display name"]);
    let email_col = find_col(
        &headers,
        &[
            "邮箱",
            "电子邮箱",
            "电子邮件",
            "email",
            "e-mail",
            "e-mail address",
        ],
    );
    let company_col = find_col(&headers, &["公司", "单位", "company", "organization"]);
    let group_col = find_col(&headers, &["分组", "群组", "group", "category"]);
    let note_col = find_col(&headers, &["备注", "说明", "notes", "note"]);

    let Some(email_idx) = email_col else {
        return Err(CoreError::InvalidInput("CSV 缺少邮箱/Email 列".into()));
    };

    let existing_groups = db.list_contact_groups_for_user(owner_user_id)?;
    let mut group_map: std::collections::HashMap<String, String> = existing_groups
        .into_iter()
        .map(|g| (g.name, g.id))
        .collect();

    let now_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut count = 0usize;
    db.exec_in_transaction(|| {
        for rec in rdr.records() {
            if count >= MAX_CONTACT_IMPORT_ROWS {
                return Err(CoreError::InvalidInput(format!(
                    "联系人 CSV 超过 {MAX_CONTACT_IMPORT_ROWS} 行上限"
                )));
            }
            let rec = rec.map_err(|e| CoreError::InvalidInput(format!("csv row error: {e}")))?;
            let email = rec.get(email_idx).unwrap_or("").trim();
            if !email.contains('@') {
                continue;
            }
            let name = name_col
                .and_then(|i| rec.get(i))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(email);
            let company = company_col
                .and_then(|i| rec.get(i))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let group_id = if let Some(gname) = group_col
                .and_then(|i| rec.get(i))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(id) = group_map.get(gname) {
                    Some(id.clone())
                } else {
                    let id = format!("grp-{}", Uuid::new_v4().simple());
                    db.upsert_contact_group_for_user(
                        owner_user_id,
                        &ContactGroup {
                            id: id.clone(),
                            name: gname.to_owned(),
                        },
                    )?;
                    group_map.insert(gname.to_owned(), id.clone());
                    Some(id)
                }
            } else {
                None
            };

            let existing = db.find_contact_by_email_for_user(owner_user_id, email)?;
            let contact_id = existing
                .map(|c| c.id)
                .unwrap_or_else(|| format!("ct-{}", Uuid::new_v4().simple()));
            db.upsert_contact_for_user(
                owner_user_id,
                &Contact {
                    id: contact_id.clone(),
                    name: name.to_owned(),
                    email: email.to_owned(),
                    company,
                    group_id,
                },
            )?;
            if let Some(note) = note_col
                .and_then(|i| rec.get(i))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                db.add_contact_note(&contact_id, note, now_ts)?;
            }
            count += 1;
        }
        Ok(count)
    })
}

fn sanitize_csv_cell(s: &str) -> std::borrow::Cow<'_, str> {
    let raw_first = s.chars().next();
    let trimmed_first = s.trim_start().chars().next();
    if matches!(raw_first, Some('\t' | '\r' | '\n'))
        || matches!(
            trimmed_first,
            Some('=' | '+' | '-' | '@' | '|' | '\t' | '\r' | '\n')
        )
    {
        std::borrow::Cow::Owned(format!("'{s}"))
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

pub fn export_contacts_csv(db: &MailDb, dest: &Path) -> Result<usize, CoreError> {
    export_contacts_csv_for_user(db, "", dest)
}

pub fn export_contacts_csv_for_user(
    db: &MailDb,
    owner_user_id: &str,
    dest: &Path,
) -> Result<usize, CoreError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let groups: std::collections::HashMap<String, String> = db
        .list_contact_groups_for_user(owner_user_id)?
        .into_iter()
        .map(|g| (g.id, g.name))
        .collect();
    let contacts = db.list_contacts_for_user(owner_user_id, None, None)?;
    let mut wtr = csv::Writer::from_path(dest)
        .map_err(|e| CoreError::InvalidInput(format!("create csv failed: {e}")))?;
    wtr.write_record(["姓名", "邮箱", "公司", "分组", "备注"])
        .map_err(|e| CoreError::InvalidInput(e.to_string()))?;

    for c in &contacts {
        let group_name = c
            .group_id
            .as_deref()
            .and_then(|gid| groups.get(gid))
            .map(String::as_str)
            .unwrap_or("");
        let latest_note = db
            .list_contact_notes(&c.id)?
            .into_iter()
            .next()
            .map(|n| n.content)
            .unwrap_or_default();
        let name = sanitize_csv_cell(&c.name);
        let email = sanitize_csv_cell(&c.email);
        let company = sanitize_csv_cell(c.company.as_deref().unwrap_or(""));
        let group = sanitize_csv_cell(group_name);
        let note = sanitize_csv_cell(&latest_note);
        wtr.write_record([
            name.as_ref(),
            email.as_ref(),
            company.as_ref(),
            group.as_ref(),
            note.as_ref(),
        ])
        .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
    }
    wtr.flush()
        .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
    Ok(contacts.len())
}

fn import_raw_email_bytes(
    db: &mut MailDb,
    blobs: &BlobStore,
    account_id: &str,
    folder_id: &str,
    raw: &[u8],
) -> Result<String, CoreError> {
    let raw_hash = blobs.put(raw)?;
    let parsed = parse_raw_email(raw)?;
    let id = format!("imp-{}", Uuid::new_v4());
    let message_id = if parsed.message_id.is_empty() {
        format!("<{id}@imported>")
    } else {
        parsed.message_id
    };
    let thread_id = parsed
        .in_reply_to
        .clone()
        .unwrap_or_else(|| message_id.clone());
    let snippet: String = parsed.text_body.trim().chars().take(60).collect();

    let mut atts = Vec::with_capacity(parsed.attachments.len());
    for a in parsed.attachments {
        let h = blobs.put(&a.data)?;
        atts.push(AttachmentMeta {
            id: format!("att-{}", Uuid::new_v4()),
            message_id: id.clone(),
            filename: a.filename,
            content_type: a.content_type,
            size_bytes: a.data.len() as i64,
            blob_hash: h,
            content_id: a.content_id,
            is_inline: a.is_inline,
        });
    }

    db.insert_message(&NewMessage {
        id: &id,
        account_id,
        folder_id,
        message_id: &message_id,
        thread_id: &thread_id,
        in_reply_to: parsed.in_reply_to.as_deref(),
        from_name: &parsed.from_name,
        from_addr: &parsed.from_addr,
        to_addrs: &parsed.to_addrs,
        cc_addrs: &parsed.cc_addrs,
        subject: &parsed.subject,
        snippet: &snippet,
        text_body: &parsed.text_body,
        html_body: parsed.html_body.as_deref(),
        raw_blob_hash: Some(&raw_hash),
        sent_at: parsed.sent_at,
        size_bytes: raw.len() as i64,
        is_read: true,
        is_flagged: false,
        track_id: None,
        attachments: &atts,
    })?;
    Ok(id)
}

fn find_col(headers: &[String], candidates: &[&str]) -> Option<usize> {
    headers
        .iter()
        .position(|h| candidates.iter().any(|c| h == *c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{MessageFilter, MessageSort};

    #[test]
    fn eml_mbox_and_foxmail_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rustmail-io-{}", Uuid::new_v4()));
        let blobs = BlobStore::new(dir.join("blobs")).unwrap();
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();

        let eml_path = dir.join("msg1.eml");
        export_message_to_eml(&db, &blobs, "msg-1", &eml_path).unwrap();
        let imported_id =
            import_eml_file(&mut db, &blobs, "acc-work", "fld-docs", &eml_path).unwrap();
        let imported = db.get_message_detail(&imported_id).unwrap().unwrap();
        assert_eq!(imported.summary.subject, "春季选品会邀请");

        // MBOX roundtrip with a literal "From " line in body.
        let mbox_src = b"From a@example.com Thu Jan  1 00:00:00 1970\r\nSubject: One\r\nFrom: a@example.com\r\n\r\n>From quoted line\r\n\r\nFrom b@example.com Thu Jan  1 00:00:00 1970\r\nSubject: Two\r\nFrom: b@example.com\r\n\r\nSecond\r\n";
        let mbox_path = dir.join("in.mbox");
        fs::write(&mbox_path, mbox_src).unwrap();
        let n = import_mbox_file(&mut db, &blobs, "acc-work", "fld-drafts", &mbox_path).unwrap();
        assert_eq!(n, 2);
        let drafts = db
            .list_messages_in_folder("fld-drafts", MessageFilter::All, MessageSort::DateAsc)
            .unwrap();
        let one = drafts.iter().find(|m| m.subject == "One").unwrap();
        assert!(
            db.get_message_detail(&one.id)
                .unwrap()
                .unwrap()
                .text_body
                .contains("From quoted line")
        );

        let export_mbox = dir.join("out.mbox");
        let exported_n = export_folder_to_mbox(&db, &blobs, "fld-drafts", &export_mbox).unwrap();
        assert_eq!(exported_n, 2);

        // Foxmail `.box` delimiter import.
        let mut fox = Vec::new();
        fox.extend_from_slice(b"Subject: Fox1\r\nFrom: f@example.com\r\n\r\nBody1\r\n");
        fox.extend_from_slice(&[0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x11, 0x11]);
        fox.extend_from_slice(b"Subject: Fox2\r\nFrom: f2@example.com\r\n\r\nBody2\r\n");
        let fox_path = dir.join("archive.box");
        fs::write(&fox_path, fox).unwrap();
        let fn_count =
            import_mbox_file(&mut db, &blobs, "acc-work", "fld-spam", &fox_path).unwrap();
        assert_eq!(fn_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn contacts_csv_supports_chinese_and_english_headers() {
        let dir = std::env::temp_dir().join(format!("rustmail-csv-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let db = MailDb::open_in_memory().unwrap();

        let zh_csv = dir.join("qq_contacts.csv");
        fs::write(
            &zh_csv,
            "姓名,邮箱,公司,分组,备注\n张三,z@example.com,星河灯饰,华南渠道,待寄样\n",
        )
        .unwrap();
        assert_eq!(import_contacts_csv(&db, &zh_csv).unwrap(), 1);
        let z = db.find_contact_by_email("z@example.com").unwrap().unwrap();
        assert_eq!(z.name, "张三");
        let notes = db.list_contact_notes(&z.id).unwrap();
        assert_eq!(notes[0].content, "待寄样");
        assert!(notes[0].created_at > 0);

        let en_csv = dir.join("outlook.csv");
        fs::write(
            &en_csv,
            "Name,Email,Company,Group\nBob,bob@example.com,Apex,Export\n",
        )
        .unwrap();
        assert_eq!(import_contacts_csv(&db, &en_csv).unwrap(), 1);

        let out_csv = dir.join("exported.csv");
        assert_eq!(export_contacts_csv(&db, &out_csv).unwrap(), 2);
        let text = fs::read_to_string(&out_csv).unwrap();
        assert!(text.contains("张三"));
        assert!(text.contains("bob@example.com"));

        // Verify CSV formula injection (CWE-1236) neutralization on export.
        let formula_csv = dir.join("formula.csv");
        fs::write(
            &formula_csv,
            "Name,Email,Company,Group,Notes\n\"=CMD|' /C calc'!A0\",f@example.com,+1234,@SUM(A1),\" -note\"\n",
        )
        .unwrap();
        assert_eq!(import_contacts_csv(&db, &formula_csv).unwrap(), 1);
        let out_formula = dir.join("exported_formula.csv");
        assert_eq!(export_contacts_csv(&db, &out_formula).unwrap(), 3);
        let ftext = fs::read_to_string(&out_formula).unwrap();
        assert!(ftext.contains("'=CMD|' /C calc'!A0"));
        assert!(ftext.contains("'+1234"));
        assert!(ftext.contains("'@SUM(A1)"));
        assert!(ftext.contains("'-note"));
        assert_eq!(sanitize_csv_cell(" -note"), "' -note");

        let _ = fs::remove_dir_all(&dir);
    }
}
