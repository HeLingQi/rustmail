use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CoreError;
use crate::model::Contact;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignMode {
    Individual,
    PrecisionDispatch,
}

impl CampaignMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Individual => "individual",
            Self::PrecisionDispatch => "precision_dispatch",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "precision_dispatch" => Self::PrecisionDispatch,
            _ => Self::Individual,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Individual => "群发单显",
            Self::PrecisionDispatch => "精准分发",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignStatus {
    Draft,
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Aborted,
}

impl CampaignStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Aborted => "aborted",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "aborted" => Self::Aborted,
            _ => Self::Draft,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Draft => "草稿",
            Self::Queued => "待发送",
            Self::Running => "发送中",
            Self::Paused => "已暂停",
            Self::Completed => "已完成",
            Self::Failed => "已失败",
            Self::Aborted => "已终止",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipientStatus {
    Pending,
    Sending,
    Sent,
    RetryScheduled,
    Failed,
    Skipped,
}

impl RecipientStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::RetryScheduled => "retry_scheduled",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "sending" => Self::Sending,
            "sent" => Self::Sent,
            "retry_scheduled" => Self::RetryScheduled,
            "failed" => Self::Failed,
            "skipped" => Self::Skipped,
            _ => Self::Pending,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Pending => "待发",
            Self::Sending => "投递中",
            Self::Sent => "已发",
            Self::RetryScheduled => "待重试",
            Self::Failed => "失败",
            Self::Skipped => "已跳过",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitConfig {
    pub per_minute_per_account: u32,
    pub hourly_quota_per_account: u32,
    pub daily_quota_per_account: u32,
    pub jitter_ms_min: u64,
    pub jitter_ms_max: u64,
    pub max_retries: u32,
    pub base_backoff_secs: u64,
    pub circuit_breaker_threshold: u32,
    pub circuit_cooldown_secs: u64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            per_minute_per_account: 20,
            hourly_quota_per_account: 200,
            daily_quota_per_account: 1000,
            jitter_ms_min: 300,
            jitter_ms_max: 1500,
            max_retries: 3,
            base_backoff_secs: 30,
            circuit_breaker_threshold: 5,
            circuit_cooldown_secs: 300,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignConfig {
    pub subject_template: String,
    pub html_template: String,
    pub text_template: String,
    #[serde(default)]
    pub sender_account_ids: Vec<String>,
    #[serde(default)]
    pub column_mapping: BTreeMap<String, String>,
    #[serde(default)]
    pub attachment_column: Option<String>,
    #[serde(default = "default_true")]
    pub enable_tracking: bool,
    #[serde(default)]
    pub rate_limit: RateLimitConfig,
}

fn default_true() -> bool {
    true
}

impl Default for CampaignConfig {
    fn default() -> Self {
        Self {
            subject_template: String::new(),
            html_template: String::new(),
            text_template: String::new(),
            sender_account_ids: Vec::new(),
            column_mapping: BTreeMap::new(),
            attachment_column: None,
            enable_tracking: true,
            rate_limit: RateLimitConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignStats {
    pub total: usize,
    pub pending: usize,
    pub sending: usize,
    pub sent: usize,
    pub retry_scheduled: usize,
    pub failed: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Campaign {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub mode: CampaignMode,
    pub status: CampaignStatus,
    pub config: CampaignConfig,
    pub created_at: i64,
    pub stats: CampaignStats,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignRecipient {
    pub id: String,
    pub campaign_id: String,
    pub email: String,
    pub vars: BTreeMap<String, String>,
    pub status: RecipientStatus,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub sent_at: Option<i64>,
    pub next_retry_at: Option<i64>,
    pub assigned_account_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCampaignRecipient {
    pub id: String,
    pub campaign_id: String,
    pub email: String,
    pub vars: BTreeMap<String, String>,
    pub status: RecipientStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabularDataset {
    pub headers: Vec<String>,
    pub rows: Vec<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuildRecipientsReport {
    pub valid: usize,
    pub invalid: usize,
    pub duplicate: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedCampaignMail {
    pub to_email: String,
    pub to_name: String,
    pub subject: String,
    pub html_body: String,
    pub text_body: String,
    pub attachment_paths: Vec<String>,
    pub missing_vars: Vec<String>,
}

pub fn load_tabular_file(path: &Path) -> Result<TabularDataset, CoreError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "csv" | "tsv" => load_csv_or_tsv(path, if ext == "tsv" { b'\t' } else { b',' }),
        "xlsx" | "xls" | "xlsb" | "ods" => load_spreadsheet(path),
        _ => Err(CoreError::InvalidInput(format!(
            "不支持的表格格式：.{ext}（支持 csv/tsv/xlsx/xls/xlsb/ods）"
        ))),
    }
}

fn push_cell_within_budget(
    value: String,
    total_bytes: &mut usize,
) -> Result<String, CoreError> {
    if value.len() > MAX_CELL_BYTES {
        return Err(CoreError::InvalidInput(
            "表格单个单元格内容超过 8 KiB 上限".into(),
        ));
    }
    *total_bytes = total_bytes.saturating_add(value.len());
    if *total_bytes > MAX_DATASET_TOTAL_BYTES {
        return Err(CoreError::InvalidInput(
            "表格解析后数据体积超过 32 MiB 上限".into(),
        ));
    }
    Ok(value)
}

fn load_csv_or_tsv(path: &Path, delimiter: u8) -> Result<TabularDataset, CoreError> {
    let file = File::open(path)?;
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(BufReader::new(file));

    let raw_headers = rdr
        .headers()
        .map_err(|e| CoreError::InvalidInput(format!("读取表头失败：{e}")))?;
    let mut total_bytes = 0usize;
    let mut headers: Vec<String> = Vec::new();
    for (i, h) in raw_headers.iter().take(MAX_DATASET_COLS).enumerate() {
        let trimmed = if i == 0 {
            h.strip_prefix('\u{feff}').unwrap_or(h)
        } else {
            h
        };
        let clean = trimmed.trim();
        let name = if clean.is_empty() {
            format!("列{}", i + 1)
        } else {
            clean.to_owned()
        };
        headers.push(push_cell_within_budget(name, &mut total_bytes)?);
    }
    if headers.is_empty() {
        return Ok(TabularDataset::default());
    }

    let mut rows = Vec::new();
    for rec in rdr.records() {
        if rows.len() >= MAX_DATASET_ROWS {
            return Err(CoreError::InvalidInput(format!(
                "表格数据超过 {MAX_DATASET_ROWS} 行上限"
            )));
        }
        let rec = rec.map_err(|e| CoreError::InvalidInput(format!("解析表格行失败：{e}")))?;
        let mut map = BTreeMap::new();
        let mut any_non_empty = false;
        for (i, header) in headers.iter().enumerate() {
            let val = push_cell_within_budget(
                rec.get(i).unwrap_or("").trim().to_owned(),
                &mut total_bytes,
            )?;
            if !val.is_empty() {
                any_non_empty = true;
            }
            map.insert(header.clone(), val);
        }
        if any_non_empty {
            rows.push(map);
        }
    }
    Ok(TabularDataset { headers, rows })
}

pub const MAX_DATASET_ROWS: usize = 50_000;
const MAX_DATASET_COLS: usize = 100;
const MAX_CELL_BYTES: usize = 8 * 1024;
const MAX_DATASET_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const MAX_SPREADSHEET_ZIP_ENTRIES: usize = 512;
const MAX_SPREADSHEET_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

fn preflight_spreadsheet_zip(path: &Path) -> Result<(), CoreError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "xlsx" | "ods" | "xlsb") {
        return Ok(());
    }
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| CoreError::InvalidInput(format!("电子表格 ZIP 结构无效：{e}")))?;
    if archive.len() > MAX_SPREADSHEET_ZIP_ENTRIES {
        return Err(CoreError::InvalidInput("电子表格内部文件数量超限".into()));
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::InvalidInput(format!("读取电子表格条目失败：{e}")))?;
        let remaining = MAX_SPREADSHEET_UNCOMPRESSED_BYTES.saturating_sub(total);
        use std::io::Read;
        let written = std::io::copy(
            &mut entry.by_ref().take(remaining.saturating_add(1)),
            &mut std::io::sink(),
        )?;
        total = total.saturating_add(written);
        if total > MAX_SPREADSHEET_UNCOMPRESSED_BYTES {
            return Err(CoreError::InvalidInput(
                "电子表格解压后体积超过 64 MiB 安全上限".into(),
            ));
        }
    }
    Ok(())
}

fn data_ref_to_string(cell: &calamine::DataRef<'_>) -> String {
    match cell {
        calamine::DataRef::Int(v) => v.to_string(),
        calamine::DataRef::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{f:.0}")
            } else {
                f.to_string()
            }
        }
        calamine::DataRef::SharedString(s) => s.trim().to_owned(),
        calamine::DataRef::String(s)
        | calamine::DataRef::DateTimeIso(s)
        | calamine::DataRef::DurationIso(s) => s.trim().to_owned(),
        calamine::DataRef::Bool(b) => b.to_string(),
        calamine::DataRef::DateTime(dt) => dt.to_string(),
        calamine::DataRef::Error(_) | calamine::DataRef::Empty => String::new(),
    }
}

fn assemble_streamed_dataset(
    raw_rows: BTreeMap<usize, BTreeMap<usize, String>>,
    mut total_bytes: usize,
) -> Result<TabularDataset, CoreError> {
    let mut iter = raw_rows.into_iter();
    let Some((_, header_cells)) = iter.next() else {
        return Ok(TabularDataset::default());
    };
    let max_col = header_cells.keys().copied().max().unwrap_or(0).min(MAX_DATASET_COLS - 1);
    let mut headers = Vec::with_capacity(max_col + 1);
    for col in 0..=max_col {
        let s = header_cells.get(&col).map(String::as_str).unwrap_or("");
        let name = if s.is_empty() {
            push_cell_within_budget(format!("列{}", col + 1), &mut total_bytes)?
        } else {
            s.to_owned()
        };
        headers.push(name);
    }
    let mut rows = Vec::new();
    for (_, row_cells) in iter {
        if rows.len() >= MAX_DATASET_ROWS {
            return Err(CoreError::InvalidInput(format!(
                "表格数据超过 {MAX_DATASET_ROWS} 行上限"
            )));
        }
        let mut map = BTreeMap::new();
        let mut any_non_empty = false;
        for (col, header) in headers.iter().enumerate() {
            let val = row_cells.get(&col).cloned().unwrap_or_default();
            if !val.is_empty() {
                any_non_empty = true;
            }
            map.insert(header.clone(), val);
        }
        if any_non_empty {
            rows.push(map);
        }
    }
    Ok(TabularDataset { headers, rows })
}

fn load_range_dataset(range: &calamine::Range<Data>) -> Result<TabularDataset, CoreError> {
    let (height, _width) = range.get_size();
    if height > MAX_DATASET_ROWS + 1 {
        return Err(CoreError::InvalidInput(format!(
            "表格数据超过 {MAX_DATASET_ROWS} 行上限"
        )));
    }
    let mut iter = range.rows();
    let Some(header_row) = iter.next() else {
        return Ok(TabularDataset::default());
    };
    let mut total_bytes = 0usize;
    let mut headers = Vec::new();
    for (i, cell) in header_row.iter().take(MAX_DATASET_COLS).enumerate() {
        let s = cell_to_string(cell);
        let name = if s.is_empty() {
            format!("列{}", i + 1)
        } else {
            s
        };
        headers.push(push_cell_within_budget(name, &mut total_bytes)?);
    }
    let mut rows = Vec::new();
    for row in iter {
        if rows.len() >= MAX_DATASET_ROWS {
            return Err(CoreError::InvalidInput(format!(
                "表格数据超过 {MAX_DATASET_ROWS} 行上限"
            )));
        }
        let mut map = BTreeMap::new();
        let mut any_non_empty = false;
        for (i, header) in headers.iter().enumerate() {
            let val = push_cell_within_budget(
                row.get(i).map(cell_to_string).unwrap_or_default(),
                &mut total_bytes,
            )?;
            if !val.is_empty() {
                any_non_empty = true;
            }
            map.insert(header.clone(), val);
        }
        if any_non_empty {
            rows.push(map);
        }
    }
    Ok(TabularDataset { headers, rows })
}

fn load_spreadsheet(path: &Path) -> Result<TabularDataset, CoreError> {
    preflight_spreadsheet_zip(path)?;
    let workbook = open_workbook_auto(path)
        .map_err(|e| CoreError::InvalidInput(format!("打开电子表格失败：{e}")))?;
    match workbook {
        calamine::Sheets::Xlsx(mut wb) => {
            for name in wb.sheet_names() {
                let Ok(mut reader) = wb.worksheet_cells_reader(&name) else {
                    continue;
                };
                let mut raw_rows: BTreeMap<usize, BTreeMap<usize, String>> = BTreeMap::new();
                let mut total_bytes = 0usize;
                while let Some(cell) = reader
                    .next_cell()
                    .map_err(|e| CoreError::InvalidInput(format!("解析表格单元格失败：{e}")))?
                {
                    let (r, c) = cell.get_position();
                    let row = r as usize;
                    let col = c as usize;
                    if row > MAX_DATASET_ROWS {
                        return Err(CoreError::InvalidInput(format!(
                            "表格数据超过 {MAX_DATASET_ROWS} 行上限"
                        )));
                    }
                    if col >= MAX_DATASET_COLS {
                        continue;
                    }
                    let val = push_cell_within_budget(
                        data_ref_to_string(cell.get_value()),
                        &mut total_bytes,
                    )?;
                    if !val.is_empty() {
                        raw_rows.entry(row).or_default().insert(col, val);
                    }
                }
                if !raw_rows.is_empty() {
                    return assemble_streamed_dataset(raw_rows, total_bytes);
                }
            }
            Ok(TabularDataset::default())
        }
        calamine::Sheets::Xlsb(mut wb) => {
            for name in wb.sheet_names() {
                let Ok(mut reader) = wb.worksheet_cells_reader(&name) else {
                    continue;
                };
                let mut raw_rows: BTreeMap<usize, BTreeMap<usize, String>> = BTreeMap::new();
                let mut total_bytes = 0usize;
                while let Some(cell) = reader
                    .next_cell()
                    .map_err(|e| CoreError::InvalidInput(format!("解析表格单元格失败：{e}")))?
                {
                    let (r, c) = cell.get_position();
                    let row = r as usize;
                    let col = c as usize;
                    if row > MAX_DATASET_ROWS {
                        return Err(CoreError::InvalidInput(format!(
                            "表格数据超过 {MAX_DATASET_ROWS} 行上限"
                        )));
                    }
                    if col >= MAX_DATASET_COLS {
                        continue;
                    }
                    let val = push_cell_within_budget(
                        data_ref_to_string(cell.get_value()),
                        &mut total_bytes,
                    )?;
                    if !val.is_empty() {
                        raw_rows.entry(row).or_default().insert(col, val);
                    }
                }
                if !raw_rows.is_empty() {
                    return assemble_streamed_dataset(raw_rows, total_bytes);
                }
            }
            Ok(TabularDataset::default())
        }
        calamine::Sheets::Xls(mut wb) => {
            for name in wb.sheet_names() {
                let Ok(range) = wb.worksheet_range(&name) else {
                    continue;
                };
                let ds = load_range_dataset(&range)?;
                if !ds.headers.is_empty() {
                    return Ok(ds);
                }
            }
            Ok(TabularDataset::default())
        }
        calamine::Sheets::Ods(mut wb) => {
            for name in wb.sheet_names() {
                let Ok(range) = wb.worksheet_range(&name) else {
                    continue;
                };
                let ds = load_range_dataset(&range)?;
                if !ds.headers.is_empty() {
                    return Ok(ds);
                }
            }
            Ok(TabularDataset::default())
        }
    }
}

fn cell_to_string(cell: &Data) -> String {
    match cell {
        Data::Int(v) => v.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{f:.0}")
            } else {
                f.to_string()
            }
        }
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.trim().to_owned(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => dt.to_string(),
        Data::Error(_) | Data::Empty => String::new(),
    }
}

pub fn parse_recipient_lines(raw: &str) -> TabularDataset {
    let headers = vec!["姓名".into(), "邮箱".into()];
    let mut rows = Vec::new();
    for token in raw.split(['\n', '\r', ',', ';', '，', '；']) {
        if rows.len() >= MAX_DATASET_ROWS {
            break;
        }
        let s = token.trim();
        if s.is_empty() {
            continue;
        }
        let (name, email) = if let Some((n, rest)) = s.split_once('<')
            && let Some(addr) = rest.strip_suffix('>')
        {
            (
                n.trim().trim_matches('"').to_owned(),
                addr.trim().to_owned(),
            )
        } else {
            (String::new(), s.to_owned())
        };
        let mut map = BTreeMap::new();
        map.insert("姓名".into(), name);
        map.insert("邮箱".into(), email);
        rows.push(map);
    }
    TabularDataset { headers, rows }
}

pub fn dataset_from_contacts(contacts: &[Contact]) -> TabularDataset {
    let headers = vec!["姓名".into(), "邮箱".into(), "公司".into()];
    let rows = contacts
        .iter()
        .map(|c| {
            let mut m = BTreeMap::new();
            m.insert("姓名".into(), c.name.clone());
            m.insert("邮箱".into(), c.email.clone());
            m.insert("公司".into(), c.company.clone().unwrap_or_default());
            m
        })
        .collect();
    TabularDataset { headers, rows }
}

pub fn auto_detect_email_column(headers: &[String]) -> Option<String> {
    let patterns = ["email", "邮箱", "邮件", "e-mail", "mail"];
    headers
        .iter()
        .find(|h| {
            let lower = h.trim().to_ascii_lowercase();
            patterns.iter().any(|p| lower.contains(p))
        })
        .cloned()
}

pub fn is_valid_email(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

pub fn build_campaign_recipients(
    campaign_id: &str,
    dataset: &TabularDataset,
    email_col: &str,
) -> (Vec<NewCampaignRecipient>, BuildRecipientsReport) {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut report = BuildRecipientsReport::default();

    for (idx, row) in dataset.rows.iter().enumerate() {
        let email = row
            .get(email_col)
            .map(|s| s.trim())
            .unwrap_or_default()
            .to_owned();
        if !is_valid_email(&email) {
            report.invalid += 1;
            continue;
        }
        let norm = email.to_ascii_lowercase();
        if !seen.insert(norm) {
            report.duplicate += 1;
            continue;
        }
        report.valid += 1;
        out.push(NewCampaignRecipient {
            id: format!("{campaign_id}-r-{idx}"),
            campaign_id: campaign_id.to_owned(),
            email,
            vars: row.clone(),
            status: RecipientStatus::Pending,
        });
    }
    (out, report)
}

pub fn extract_template_vars(template: &str) -> Vec<String> {
    let mut vars = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let expr = &after[..end];
        let key = expr.split_once('|').map(|(k, _)| k).unwrap_or(expr).trim();
        if !key.is_empty() && seen.insert(key.to_owned()) {
            vars.push(key.to_owned());
        }
        rest = &after[end + 2..];
    }
    vars
}

/// Single-pass compiler handling `{{var}}` / `{{var|fallback}}` and deterministic `{a|b|c}` spintax
/// without re-parsing substituted variable values.
pub fn compile_template(
    template: &str,
    vars: &BTreeMap<String, String>,
    seed: u64,
) -> (String, Vec<String>) {
    compile_template_inner(template, vars, seed, false)
}

/// HTML-escaping variant used for `html_template` so recipient variables cannot inject tags/scripts.
pub fn compile_template_html(
    template: &str,
    vars: &BTreeMap<String, String>,
    seed: u64,
) -> (String, Vec<String>) {
    compile_template_inner(template, vars, seed, true)
}

fn escape_html_value(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn compile_template_inner(
    template: &str,
    vars: &BTreeMap<String, String>,
    seed: u64,
    escape_vars: bool,
) -> (String, Vec<String>) {
    let mut out = String::with_capacity(template.len());
    let mut missing = Vec::new();
    let mut seen_missing = HashSet::new();
    let mut rest = template;
    let mut spintax_idx = 0u64;

    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        if let Some(after_open) = tail.strip_prefix("{{") {
            if let Some(end) = after_open.find("}}") {
                let expr = &after_open[..end];
                let (raw_key, fallback) = expr
                    .split_once('|')
                    .map(|(k, fb)| (k.trim(), Some(fb)))
                    .unwrap_or((expr.trim(), None));
                if let Some(val) = vars.get(raw_key).filter(|v| !v.is_empty()) {
                    if escape_vars {
                        out.push_str(&escape_html_value(val));
                    } else {
                        out.push_str(val);
                    }
                } else if let Some(fb) = fallback {
                    out.push_str(fb);
                } else {
                    if !raw_key.is_empty() && seen_missing.insert(raw_key.to_owned()) {
                        missing.push(raw_key.to_owned());
                    }
                    out.push_str(&tail[..end + 4]);
                }
                rest = &after_open[end + 2..];
                continue;
            }
            out.push_str("{{");
            rest = after_open;
            continue;
        }

        let after_single = &tail[1..];
        if let Some(end) = after_single.find('}') {
            let inner = &after_single[..end];
            if inner.contains('|') && !inner.contains('{') {
                let opts: Vec<&str> = inner.split('|').collect();
                let pick = (splitmix64(seed ^ spintax_idx.wrapping_mul(0x9E37_79B9_7F4A_7C15))
                    as usize)
                    % opts.len();
                out.push_str(opts[pick]);
                spintax_idx += 1;
                rest = &after_single[end + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after_single;
    }
    out.push_str(rest);
    (out, missing)
}

pub fn render_recipient_preview(
    campaign_id: &str,
    config: &CampaignConfig,
    recipient_idx: usize,
    email: &str,
    row_vars: &BTreeMap<String, String>,
) -> RenderedCampaignMail {
    let mut merged = row_vars.clone();
    for (target_var, source_col) in &config.column_mapping {
        if let Some(val) = row_vars.get(source_col) {
            merged.insert(target_var.clone(), val.clone());
        }
    }
    merged
        .entry("email".into())
        .or_insert_with(|| email.to_owned());
    merged
        .entry("邮箱".into())
        .or_insert_with(|| email.to_owned());

    let to_name = merged
        .get("姓名")
        .or_else(|| merged.get("name"))
        .cloned()
        .unwrap_or_default();

    let seed = deterministic_seed(campaign_id, recipient_idx, email);
    let (subject, mut missing) = compile_template(&config.subject_template, &merged, seed ^ 0x11);
    let (html_body, missing_html) =
        compile_template_html(&config.html_template, &merged, seed ^ 0x22);
    for m in missing_html {
        if !missing.contains(&m) {
            missing.push(m);
        }
    }
    let text_body = if config.text_template.trim().is_empty() {
        strip_html_basic(&html_body)
    } else {
        let (txt, missing_txt) = compile_template(&config.text_template, &merged, seed ^ 0x33);
        for m in missing_txt {
            if !missing.contains(&m) {
                missing.push(m);
            }
        }
        txt
    };

    let attachment_paths = config
        .attachment_column
        .as_deref()
        .and_then(|col| row_vars.get(col))
        .map(|raw| {
            raw.split([';', '|', ','])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    RenderedCampaignMail {
        to_email: email.to_owned(),
        to_name,
        subject,
        html_body,
        text_body,
        attachment_paths,
        missing_vars: missing,
    }
}

fn strip_html_basic(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let normalized = html
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</div>", "\n");
    for ch in normalized.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_owned()
}

fn deterministic_seed(campaign_id: &str, idx: usize, email: &str) -> u64 {
    let mut h = Sha256::new();
    h.update(campaign_id.as_bytes());
    h.update(b":");
    h.update((idx as u64).to_le_bytes());
    h.update(b":");
    h.update(email.to_ascii_lowercase().as_bytes());
    let digest = h.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(bytes)
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryFailureKind {
    Transient4xx,
    Permanent5xx,
    AuthBlocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcquireOutcome {
    Acquired { account_id: String, jitter_ms: u64 },
    WaitMs(u64),
    QuotaExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureDecision {
    RetryAfterMs(u64),
    PermanentFail,
}

struct AccountSlot {
    id: String,
    tokens: f64,
    last_refill_ms: i64,
    hour_window_start_ms: i64,
    hour_sent: u32,
    day_window_start_ms: i64,
    day_sent: u32,
    consecutive_failures: u32,
    circuit_open_until_ms: Option<i64>,
}

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;

/// Clock-injectable anti-abuse scheduler combining per-account token buckets,
/// hourly/daily quotas, round-robin dispatch, exponential backoff, and circuit breaking.
pub struct AccountPoolScheduler {
    slots: Vec<AccountSlot>,
    cursor: usize,
    cfg: RateLimitConfig,
    seq: u64,
    circuit_breaks: usize,
}

impl AccountPoolScheduler {
    pub fn new(account_ids: Vec<String>, cfg: RateLimitConfig, start_ms: i64) -> Self {
        let burst = cfg.per_minute_per_account.max(1) as f64;
        let slots = account_ids
            .into_iter()
            .map(|id| AccountSlot {
                id,
                tokens: burst,
                last_refill_ms: start_ms,
                hour_window_start_ms: start_ms,
                hour_sent: 0,
                day_window_start_ms: start_ms,
                day_sent: 0,
                consecutive_failures: 0,
                circuit_open_until_ms: None,
            })
            .collect();
        Self {
            slots,
            cursor: 0,
            cfg,
            seq: 1,
            circuit_breaks: 0,
        }
    }

    pub fn circuit_breaks(&self) -> usize {
        self.circuit_breaks
    }

    pub fn acquire_account(&mut self, now_ms: i64) -> AcquireOutcome {
        if self.slots.is_empty() {
            return AcquireOutcome::QuotaExhausted;
        }
        let burst = self.cfg.per_minute_per_account.max(1) as f64;
        let refill_per_ms = burst / 60_000.0;
        let len = self.slots.len();
        let mut min_wait_ms: Option<u64> = None;

        for offset in 0..len {
            let idx = (self.cursor + offset) % len;
            let slot = &mut self.slots[idx];

            if now_ms - slot.hour_window_start_ms >= HOUR_MS {
                slot.hour_window_start_ms = now_ms;
                slot.hour_sent = 0;
            }
            if now_ms - slot.day_window_start_ms >= DAY_MS {
                slot.day_window_start_ms = now_ms;
                slot.day_sent = 0;
            }
            let elapsed = (now_ms - slot.last_refill_ms).max(0) as f64;
            if elapsed > 0.0 {
                slot.tokens = (slot.tokens + elapsed * refill_per_ms).min(burst);
                slot.last_refill_ms = now_ms;
            }

            if self.cfg.daily_quota_per_account > 0
                && slot.day_sent >= self.cfg.daily_quota_per_account
            {
                continue;
            }
            if self.cfg.hourly_quota_per_account > 0
                && slot.hour_sent >= self.cfg.hourly_quota_per_account
            {
                let wait = (slot.hour_window_start_ms + HOUR_MS - now_ms).max(1) as u64;
                min_wait_ms = Some(min_wait_ms.map_or(wait, |w| w.min(wait)));
                continue;
            }
            if let Some(until) = slot.circuit_open_until_ms {
                if now_ms < until {
                    let wait = (until - now_ms).max(1) as u64;
                    min_wait_ms = Some(min_wait_ms.map_or(wait, |w| w.min(wait)));
                    continue;
                }
                slot.circuit_open_until_ms = None;
                slot.consecutive_failures = 0;
            }
            if slot.tokens < 1.0 {
                let wait = ((1.0 - slot.tokens) / refill_per_ms).ceil().max(1.0) as u64;
                min_wait_ms = Some(min_wait_ms.map_or(wait, |w| w.min(wait)));
                continue;
            }

            slot.tokens -= 1.0;
            let account_id = slot.id.clone();
            self.cursor = (idx + 1) % len;
            let jitter_ms = self.next_jitter();
            return AcquireOutcome::Acquired {
                account_id,
                jitter_ms,
            };
        }

        match min_wait_ms {
            Some(wait) => AcquireOutcome::WaitMs(wait),
            None => AcquireOutcome::QuotaExhausted,
        }
    }

    pub fn record_success(&mut self, account_id: &str, _now_ms: i64) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == account_id) {
            slot.consecutive_failures = 0;
            slot.circuit_open_until_ms = None;
            slot.hour_sent += 1;
            slot.day_sent += 1;
        }
    }

    pub fn record_failure(
        &mut self,
        account_id: &str,
        kind: DeliveryFailureKind,
        attempts: u32,
        now_ms: i64,
    ) -> FailureDecision {
        match kind {
            DeliveryFailureKind::Permanent5xx => FailureDecision::PermanentFail,
            DeliveryFailureKind::AuthBlocked => {
                if let Some(slot) = self.slots.iter_mut().find(|s| s.id == account_id) {
                    slot.circuit_open_until_ms =
                        Some(now_ms + (self.cfg.circuit_cooldown_secs as i64) * 1000);
                    self.circuit_breaks += 1;
                }
                if attempts < self.cfg.max_retries {
                    FailureDecision::RetryAfterMs(self.backoff_ms(attempts))
                } else {
                    FailureDecision::PermanentFail
                }
            }
            DeliveryFailureKind::Transient4xx => {
                if let Some(slot) = self.slots.iter_mut().find(|s| s.id == account_id) {
                    slot.consecutive_failures += 1;
                    if slot.consecutive_failures >= self.cfg.circuit_breaker_threshold.max(1) {
                        slot.circuit_open_until_ms =
                            Some(now_ms + (self.cfg.circuit_cooldown_secs as i64) * 1000);
                        slot.consecutive_failures = 0;
                        self.circuit_breaks += 1;
                    }
                }
                if attempts < self.cfg.max_retries {
                    FailureDecision::RetryAfterMs(self.backoff_ms(attempts))
                } else {
                    FailureDecision::PermanentFail
                }
            }
        }
    }

    fn backoff_ms(&self, attempts: u32) -> u64 {
        let exp = attempts.saturating_sub(1).min(10);
        let secs = self
            .cfg
            .base_backoff_secs
            .saturating_mul(1u64 << exp)
            .min(3600);
        secs * 1000
    }

    fn next_jitter(&mut self) -> u64 {
        let min = self.cfg.jitter_ms_min;
        let max = self.cfg.jitter_ms_max.max(min);
        let span = max - min;
        if span == 0 {
            return min;
        }
        let r = splitmix64(self.seq);
        self.seq = self.seq.wrapping_add(1);
        min + (r % (span + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    #[test]
    fn compiles_variables_fallbacks_and_deterministic_spintax() {
        let mut vars = BTreeMap::new();
        vars.insert("姓名".into(), "沈禾".into());
        vars.insert("公司".into(), "栖光照明".into());

        let tpl = "{您好|你好}，{{姓名}}（{{公司}}），职务：{{职务|客户经理}}，未填：{{缺失}}";
        let (a, missing_a) = compile_template(tpl, &vars, 42);
        let (b, missing_b) = compile_template(tpl, &vars, 42);
        assert_eq!(a, b);
        assert_eq!(missing_a, vec!["缺失"]);
        assert_eq!(missing_b, vec!["缺失"]);
        assert!(a.starts_with("您好") || a.starts_with("你好"));
        assert!(a.contains("沈禾"));
        assert!(a.contains("栖光照明"));
        assert!(a.contains("客户经理"));
        assert!(a.contains("{{缺失}}"));

        // Variable values containing braces/pipes must not be re-expanded as spintax.
        vars.insert("备注".into(), "{A|B}".into());
        let (literal, _) = compile_template("备注={{备注}}", &vars, 7);
        assert_eq!(literal, "备注={A|B}");

        let extracted = extract_template_vars("{{姓名}} / {{公司|未知}} / {{姓名}}");
        assert_eq!(extracted, vec!["姓名", "公司"]);
    }

    #[test]
    fn loads_csv_and_xlsx_tabular_datasets_and_deduplicates() {
        let dir = std::env::temp_dir().join(format!("rustmail-camp-io-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let csv_path = dir.join("clients.csv");
        std::fs::write(
            &csv_path,
            "\u{feff}姓名,邮箱,公司\n沈禾,sales@example.com,栖光照明\n沈禾重复,SALES@EXAMPLE.COM,栖光照明\n无效,not-an-email,测试\nAlex,alex@luma.example,Luma\n",
        )
        .unwrap();
        let ds = load_tabular_file(&csv_path).unwrap();
        let email_col = auto_detect_email_column(&ds.headers).unwrap();
        assert_eq!(email_col, "邮箱");
        let (rcpts, rep) = build_campaign_recipients("c1", &ds, &email_col);
        assert_eq!(rcpts.len(), 2);
        assert_eq!(rep.valid, 2);
        assert_eq!(rep.duplicate, 1);
        assert_eq!(rep.invalid, 1);

        let xlsx_path = dir.join("clients.xlsx");
        write_minimal_xlsx(&xlsx_path);
        let xds = load_tabular_file(&xlsx_path).unwrap();
        assert_eq!(xds.headers, vec!["姓名", "邮箱", "金额"]);
        assert_eq!(xds.rows.len(), 1);
        assert_eq!(xds.rows[0].get("姓名").map(String::as_str), Some("林悦"));
        assert_eq!(
            xds.rows[0].get("邮箱").map(String::as_str),
            Some("lin@example.com")
        );
        assert_eq!(xds.rows[0].get("金额").map(String::as_str), Some("1200"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scheduler_enforces_token_bucket_round_robin_quotas_and_circuit_breaker() {
        let cfg = RateLimitConfig {
            per_minute_per_account: 2,
            hourly_quota_per_account: 3,
            daily_quota_per_account: 3,
            jitter_ms_min: 10,
            jitter_ms_max: 20,
            max_retries: 3,
            base_backoff_secs: 10,
            circuit_breaker_threshold: 2,
            circuit_cooldown_secs: 60,
        };
        let mut sched = AccountPoolScheduler::new(vec!["acc-a".into(), "acc-b".into()], cfg, 0);

        let AcquireOutcome::Acquired { account_id: a1, .. } = sched.acquire_account(0) else {
            panic!("expected slot 1");
        };
        let AcquireOutcome::Acquired { account_id: a2, .. } = sched.acquire_account(0) else {
            panic!("expected slot 2");
        };
        assert_eq!(a1, "acc-a");
        assert_eq!(a2, "acc-b");

        // Trip acc-a circuit after 2 consecutive 4xx errors.
        assert_eq!(
            sched.record_failure("acc-a", DeliveryFailureKind::Transient4xx, 1, 0),
            FailureDecision::RetryAfterMs(10_000)
        );
        assert_eq!(
            sched.record_failure("acc-a", DeliveryFailureKind::Transient4xx, 2, 0),
            FailureDecision::RetryAfterMs(20_000)
        );
        assert_eq!(sched.circuit_breaks(), 1);

        // Next acquire must skip circuit-broken acc-a and pick acc-b.
        let AcquireOutcome::Acquired { account_id: a3, .. } = sched.acquire_account(0) else {
            panic!("expected healthy acc-b");
        };
        assert_eq!(a3, "acc-b");
        sched.record_success("acc-b", 0);

        // Both accounts now lack tokens or are open; should wait.
        assert!(matches!(
            sched.acquire_account(0),
            AcquireOutcome::WaitMs(_)
        ));

        // Exhaust daily quota on acc-b.
        for t in [60_000, 120_000] {
            let _ = sched.acquire_account(t);
            sched.record_success("acc-b", t);
        }
        // Exhaust acc-a after cooldown.
        for t in [180_000, 240_000, 300_000] {
            if let AcquireOutcome::Acquired { account_id, .. } = sched.acquire_account(t) {
                sched.record_success(&account_id, t);
            }
        }
        assert_eq!(
            sched.acquire_account(300_000),
            AcquireOutcome::QuotaExhausted
        );

        // Permanent 5xx never retries.
        assert_eq!(
            sched.record_failure("acc-a", DeliveryFailureKind::Permanent5xx, 1, 300_000),
            FailureDecision::PermanentFail
        );
    }

    fn write_minimal_xlsx(path: &Path) {
        let f = File::create(path).unwrap();
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

        let files: &[(&str, &str)] = &[
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>姓名</t></is></c>
      <c r="B1" t="inlineStr"><is><t>邮箱</t></is></c>
      <c r="C1" t="inlineStr"><is><t>金额</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>林悦</t></is></c>
      <c r="B2" t="inlineStr"><is><t>lin@example.com</t></is></c>
      <c r="C2"><v>1200.0</v></c>
    </row>
  </sheetData>
</worksheet>"#,
            ),
        ];

        for (name, body) in files {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn rejects_sparse_xlsx_bomb_and_caps_recipient_lines() {
        let dir = std::env::temp_dir().join(format!("rustmail-xlsx-bomb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bomb.xlsx");
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        let files: &[(&str, &str)] = &[
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>邮箱</t></is></c></row>
    <row r="1048576"><c r="XFD1048576" t="inlineStr"><is><t>x</t></is></c></row>
  </sheetData>
</worksheet>"#,
            ),
        ];
        for (name, body) in files {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let err = load_tabular_file(&path).unwrap_err();
        assert!(err.to_string().contains("上限"), "unexpected error: {err}");
        let _ = std::fs::remove_dir_all(&dir);

        let huge_lines = (0..(MAX_DATASET_ROWS + 50))
            .map(|i| format!("u{i}@example.com"))
            .collect::<Vec<_>>()
            .join("\n");
        let parsed = parse_recipient_lines(&huge_lines);
        assert_eq!(parsed.rows.len(), MAX_DATASET_ROWS);
    }
}
