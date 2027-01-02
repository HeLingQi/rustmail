use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::db::MailDb;
use crate::error::CoreError;
use crate::storage::{AppPaths, PORTABLE_MARKER_FILE};
use crate::vault::MasterKey;

const BACKUP_VERSION: u8 = 1;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_DB_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_BLOB_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_RESTORE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_BACKUP_ARCHIVE_ENTRIES: usize = 100_000;

fn strip_sessions_from_snapshot(snapshot_db: &Path) {
    if let Ok(conn) = rusqlite::Connection::open(snapshot_db) {
        let _ = conn.execute("DELETE FROM web_sessions", []);
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_private_temp_dir(prefix: &str) -> Result<TempDirGuard, CoreError> {
    let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
    Ok(TempDirGuard(dir))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub version: u8,
    pub created_at: i64,
    pub db_sha256: String,
    pub blob_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortableKeyInclusion {
    EncryptedMasterKey,
    PlainPortableKey,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableBundleReport {
    pub manifest: BackupManifest,
    pub executable_included: String,
    pub key_included: PortableKeyInclusion,
}

fn validate_dest_zip(dest_zip: &Path, blobs_dir: &Path) -> Result<(), CoreError> {
    if dest_zip.file_name().is_none_or(|n| n.is_empty()) {
        return Err(CoreError::InvalidInput("无效的目标 ZIP 文件名".into()));
    }
    if dest_zip.is_dir() {
        return Err(CoreError::InvalidInput("目标路径不能是目录".into()));
    }
    if let Some(parent) = dest_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
        if blobs_dir.exists()
            && let (Ok(canon_parent), Ok(canon_blobs)) =
                (fs::canonicalize(parent), fs::canonicalize(blobs_dir))
            && canon_parent.starts_with(&canon_blobs)
        {
            return Err(CoreError::InvalidInput(
                "目标 ZIP 不能保存在 blobs 附件目录内部".into(),
            ));
        }
    }
    Ok(())
}

fn open_restricted_new_file(path: &Path) -> Result<File, CoreError> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    Ok(opts.open(path)?)
}

fn write_atomic_restricted_zip<T, F>(dest_zip: &Path, f: F) -> Result<T, CoreError>
where
    F: FnOnce(&mut ZipWriter<File>) -> Result<T, CoreError>,
{
    let staging_zip = dest_zip.with_extension(format!("part-{}", Uuid::new_v4()));
    let write_res = (|| -> Result<T, CoreError> {
        let file = open_restricted_new_file(&staging_zip)?;
        let mut zip = ZipWriter::new(file);
        let value = f(&mut zip)?;
        zip.finish()
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        Ok(value)
    })();
    match write_res {
        Ok(value) => {
            if let Err(e) = fs::rename(&staging_zip, dest_zip) {
                let _ = fs::remove_file(&staging_zip);
                return Err(e.into());
            }
            Ok(value)
        }
        Err(e) => {
            let _ = fs::remove_file(&staging_zip);
            Err(e)
        }
    }
}

pub fn create_backup_zip(
    db: &MailDb,
    blobs_dir: &Path,
    dest_zip: &Path,
    created_at: i64,
) -> Result<BackupManifest, CoreError> {
    validate_dest_zip(dest_zip, blobs_dir)?;
    let tmp_dir = create_private_temp_dir("rustmail-backup")?;
    let tmp_db = tmp_dir.0.join("rustmail.db");
    db.backup_to_path(&tmp_db)?;
    strip_sessions_from_snapshot(&tmp_db);
    let db_sha256 = sha256_file(&tmp_db)?;

    write_atomic_restricted_zip(dest_zip, |zip| {
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Zstd);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

        zip.start_file("rustmail.db", opts)
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        let mut db_reader = File::open(&tmp_db)?;
        std::io::copy(&mut db_reader, zip)?;

        let mut blob_files = Vec::new();
        if blobs_dir.exists() {
            collect_files(blobs_dir, blobs_dir, &mut blob_files)?;
        }
        for (rel, full) in &blob_files {
            let entry_name = format!("blobs/{rel}");
            zip.start_file(entry_name, stored)
                .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
            let mut blob_reader = File::open(full)?;
            std::io::copy(&mut blob_reader, zip)?;
        }

        let manifest = BackupManifest {
            version: BACKUP_VERSION,
            created_at,
            db_sha256,
            blob_count: blob_files.len(),
        };
        let manifest_json = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        zip.start_file("manifest.json", opts)
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        zip.write_all(&manifest_json)?;
        Ok(manifest)
    })
}

/// Packages the executable (or macOS `.app` bundle), portable marker, online SQLite snapshot,
/// deduplicated blobs, and master key (wrapped `master.key.enc` when password-locked, else
/// portable `master.key`) into one self-contained ZIP ready for cross-computer migration.
#[allow(clippy::too_many_arguments)]
pub fn create_portable_bundle_zip(
    db: &MailDb,
    blobs_dir: &Path,
    exe_path: &Path,
    enc_key_path: Option<&Path>,
    active_master_key: Option<&MasterKey>,
    dest_zip: &Path,
    created_at: i64,
) -> Result<PortableBundleReport, CoreError> {
    if !exe_path.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "executable not found: {}",
            exe_path.display()
        )));
    }
    validate_dest_zip(dest_zip, blobs_dir)?;
    if dest_zip.exists()
        && let (Ok(c_dest), Ok(c_exe)) = (fs::canonicalize(dest_zip), fs::canonicalize(exe_path))
        && c_dest == c_exe
    {
        return Err(CoreError::InvalidInput(
            "目标 ZIP 不能覆盖当前可执行程序".into(),
        ));
    }

    let macos_app_dir = exe_path.parent().and_then(|exe_dir| {
        if exe_dir.file_name() == Some(OsStr::new("MacOS"))
            && let Some(contents) = exe_dir.parent()
            && contents.file_name() == Some(OsStr::new("Contents"))
            && let Some(app_dir) = contents.parent()
            && app_dir.extension() == Some(OsStr::new("app"))
            && app_dir.is_dir()
        {
            Some(app_dir.to_path_buf())
        } else {
            None
        }
    });
    if let Some(app_dir) = macos_app_dir.as_deref()
        && let Some(parent) = dest_zip.parent()
        && !parent.as_os_str().is_empty()
        && let (Ok(c_parent), Ok(c_app)) = (fs::canonicalize(parent), fs::canonicalize(app_dir))
        && c_parent.starts_with(&c_app)
    {
        return Err(CoreError::InvalidInput(
            "目标 ZIP 不能保存在 .app 包目录内部".into(),
        ));
    }

    let tmp_dir = create_private_temp_dir("rustmail-portable")?;
    let tmp_db = tmp_dir.0.join("rustmail.db");
    db.backup_to_path(&tmp_db)?;
    strip_sessions_from_snapshot(&tmp_db);
    let db_sha256 = sha256_file(&tmp_db)?;

    write_atomic_restricted_zip(dest_zip, |zip| {
        let zstd_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Zstd);
        let zstd_exec = zstd_opts.unix_permissions(0o755);
        let zstd_600 = zstd_opts.unix_permissions(0o600);
        let stored_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let stored_600 = stored_opts.unix_permissions(0o600);

        let executable_included = if let Some(app_dir) = macos_app_dir.as_deref() {
            let app_name = app_dir
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| CoreError::InvalidInput("invalid .app bundle name".into()))?;
            let mut app_files = Vec::new();
            collect_files(app_dir, app_dir, &mut app_files)?;
            for (rel, full) in &app_files {
                let entry_name = format!("{app_name}/{rel}");
                let opts = if rel.starts_with("Contents/MacOS/") {
                    zstd_exec
                } else {
                    zstd_opts.unix_permissions(0o644)
                };
                zip.start_file(entry_name, opts)
                    .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
                let mut r = File::open(full)?;
                std::io::copy(&mut r, zip)?;
            }
            app_name.to_owned()
        } else {
            let exe_name = exe_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| CoreError::InvalidInput("invalid executable filename".into()))?;
            zip.start_file(exe_name, zstd_exec)
                .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
            let mut r = File::open(exe_path)?;
            std::io::copy(&mut r, zip)?;
            exe_name.to_owned()
        };

        zip.start_file(format!("data/{PORTABLE_MARKER_FILE}"), stored_opts)
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        zip.write_all(b"rustmail-portable-v1\n")?;

        zip.start_file("data/rustmail.db", zstd_600)
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        let mut db_reader = File::open(&tmp_db)?;
        std::io::copy(&mut db_reader, zip)?;

        let mut blob_files = Vec::new();
        if blobs_dir.exists() {
            collect_files(blobs_dir, blobs_dir, &mut blob_files)?;
        }
        for (rel, full) in &blob_files {
            zip.start_file(format!("data/blobs/{rel}"), stored_opts)
                .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
            let mut blob_reader = File::open(full)?;
            std::io::copy(&mut blob_reader, zip)?;
        }

        let key_included = if let Some(enc_path) = enc_key_path.filter(|p| p.is_file()) {
            zip.start_file("data/master.key.enc", stored_600)
                .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
            let mut kr = File::open(enc_path)?;
            std::io::copy(&mut kr, zip)?;
            PortableKeyInclusion::EncryptedMasterKey
        } else if let Some(mk) = active_master_key {
            zip.start_file("data/master.key", stored_600)
                .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
            zip.write_all(mk.as_bytes())?;
            PortableKeyInclusion::PlainPortableKey
        } else {
            PortableKeyInclusion::None
        };

        let manifest = BackupManifest {
            version: BACKUP_VERSION,
            created_at,
            db_sha256,
            blob_count: blob_files.len(),
        };
        let manifest_json = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        zip.start_file("data/manifest.json", zstd_opts)
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        zip.write_all(&manifest_json)?;

        Ok(PortableBundleReport {
            manifest,
            executable_included,
            key_included,
        })
    })
}

pub fn restore_backup_zip(src_zip: &Path, target: &AppPaths) -> Result<BackupManifest, CoreError> {
    restore_backup_zip_with_options(src_zip, target, true)
}

pub fn restore_backup_zip_with_options(
    src_zip: &Path,
    target: &AppPaths,
    allow_encrypted_master_key: bool,
) -> Result<BackupManifest, CoreError> {
    let file = File::open(src_zip)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| CoreError::InvalidInput(format!("invalid backup zip: {e}")))?;
    if archive.len() > MAX_BACKUP_ARCHIVE_ENTRIES {
        return Err(CoreError::InvalidInput(
            "backup archive contains too many entries".into(),
        ));
    }

    // Validate all archive entries before extracting anything to block Zip-Slip traversal and duplicates.
    let mut seen_names = std::collections::HashSet::with_capacity(archive.len());
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| CoreError::InvalidInput(format!("corrupt zip entry: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| CoreError::InvalidInput(format!("invalid zip entry name: {e}")))?
            .into_owned();
        if !is_safe_rel_path(&name) {
            return Err(CoreError::InvalidInput(format!(
                "unsafe path in backup archive: {name}"
            )));
        }
        if !seen_names.insert(name.clone()) {
            return Err(CoreError::InvalidInput(format!(
                "duplicate entry in backup archive: {name}"
            )));
        }
    }

    // Support both plain backup ZIPs (root layout) and portable bundles (`data/` layout).
    let prefix = if archive.by_name("manifest.json").is_ok() {
        ""
    } else if archive.by_name("data/manifest.json").is_ok() {
        "data/"
    } else {
        ""
    };
    let manifest_name = format!("{prefix}manifest.json");
    let db_name = format!("{prefix}rustmail.db");
    let blobs_prefix = format!("{prefix}blobs/");
    let enc_key_name = format!("{prefix}master.key.enc");
    let plain_key_name = format!("{prefix}master.key");

    let manifest_bytes = read_entry_bounded(&mut archive, &manifest_name, MAX_MANIFEST_BYTES)?;
    let manifest: BackupManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| CoreError::InvalidInput(format!("invalid backup manifest: {e}")))?;
    if manifest.version != BACKUP_VERSION {
        return Err(CoreError::InvalidInput(format!(
            "unsupported backup version: {}",
            manifest.version
        )));
    }

    enum PendingRestoredKey {
        Encrypted(Vec<u8>),
        Plain([u8; 32]),
        None,
    }
    let pending_key = if archive.by_name(&enc_key_name).is_ok() {
        if !allow_encrypted_master_key {
            return Err(CoreError::InvalidInput(
                "服务端不支持还原主密码加密密钥（master.key.enc）".into(),
            ));
        }
        let bytes = read_entry_bounded(&mut archive, &enc_key_name, 64 * 1024)?;
        let _: crate::vault::VaultEnvelope = serde_json::from_slice(&bytes).map_err(|e| {
            CoreError::InvalidInput(format!("invalid encrypted master key in backup: {e}"))
        })?;
        PendingRestoredKey::Encrypted(bytes)
    } else if archive.by_name(&plain_key_name).is_ok() {
        let bytes = zeroize::Zeroizing::new(read_entry_bounded(&mut archive, &plain_key_name, 64)?);
        let arr: [u8; 32] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| CoreError::InvalidInput("invalid master.key length in backup".into()))?;
        PendingRestoredKey::Plain(arr)
    } else {
        PendingRestoredKey::None
    };

    // Stage and validate the restored DB before touching the live DB or its WAL/SHM sidecars.
    if let Some(parent) = target.db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let staging_db = target
        .db_path
        .with_extension(format!("{}.restore.tmp", uuid::Uuid::new_v4()));
    let _ = fs::remove_file(&staging_db);
    let mut total_bytes = manifest_bytes.len() as u64;

    let actual_sha = (|| -> Result<String, CoreError> {
        let mut entry = archive
            .by_name(&db_name)
            .map_err(|e| CoreError::InvalidInput(format!("missing backup entry {db_name}: {e}")))?;
        let mut out = File::create(&staging_db)?;
        let (written, sha) = copy_bounded_sha256(&mut entry, &mut out, MAX_DB_BYTES)?;
        out.sync_all()?;
        total_bytes = total_bytes.saturating_add(written);
        if total_bytes > MAX_TOTAL_RESTORE_BYTES {
            return Err(CoreError::InvalidInput(
                "backup exceeds total size limit".into(),
            ));
        }
        Ok(sha)
    })()
    .inspect_err(|_| {
        let _ = fs::remove_file(&staging_db);
    })?;
    if actual_sha != manifest.db_sha256 {
        let _ = fs::remove_file(&staging_db);
        return Err(CoreError::IntegrityMismatch {
            expected: manifest.db_sha256,
            actual: actual_sha,
        });
    }
    if let Err(e) = MailDb::open(&staging_db) {
        let _ = fs::remove_file(&staging_db);
        return Err(e);
    }

    fs::create_dir_all(&target.blobs_dir)?;
    let mut restored_blobs = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        let name = entry
            .name()
            .map_err(|e| CoreError::InvalidInput(format!("invalid zip entry name: {e}")))?
            .into_owned();
        if let Some(rel_blob) = name.strip_prefix(&blobs_prefix)
            && !entry.is_dir()
        {
            let expected_hash = validate_blob_rel_path(rel_blob)?;
            let remaining = MAX_TOTAL_RESTORE_BYTES.saturating_sub(total_bytes);
            let limit = MAX_BLOB_BYTES.min(remaining);
            let dest = target.blobs_dir.join(rel_blob);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp_blob = dest.with_extension(format!("{}.restore.tmp", uuid::Uuid::new_v4()));
            let copy_res = (|| -> Result<u64, CoreError> {
                let mut out = File::create(&tmp_blob)?;
                let (written, _) = copy_bounded_sha256(&mut entry, &mut out, limit)?;
                out.sync_all()?;
                drop(out);
                // Stream-decompress with a fixed buffer so nested zstd bombs cannot OOM or bypass total_bytes.
                let compressed = File::open(&tmp_blob)?;
                let mut decoder = zstd::stream::read::Decoder::new(compressed)?;
                let mut hasher = Sha256::new();
                let mut buf = [0u8; 64 * 1024];
                let mut decompressed = 0u64;
                let max_blob = crate::blob::MAX_DECOMPRESSED_BLOB_BYTES.min(remaining);
                loop {
                    let n = decoder.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    decompressed = decompressed.saturating_add(n as u64);
                    if decompressed > max_blob {
                        return Err(CoreError::InvalidInput(
                            "backup blob exceeds max decompressed size".into(),
                        ));
                    }
                    hasher.update(&buf[..n]);
                }
                let actual_hash = hex::encode(hasher.finalize());
                if actual_hash != expected_hash {
                    return Err(CoreError::IntegrityMismatch {
                        expected: expected_hash.to_owned(),
                        actual: actual_hash,
                    });
                }
                Ok(written.max(decompressed))
            })();
            match copy_res {
                Ok(written) => {
                    fs::rename(&tmp_blob, &dest)?;
                    total_bytes = total_bytes.saturating_add(written);
                    restored_blobs += 1;
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp_blob);
                    let _ = fs::remove_file(&staging_db);
                    return Err(e);
                }
            }
        }
    }
    if restored_blobs != manifest.blob_count {
        let _ = fs::remove_file(&staging_db);
        return Err(CoreError::InvalidInput(format!(
            "backup blob count mismatch (expected {}, got {restored_blobs})",
            manifest.blob_count
        )));
    }

    // Use SQLite online backup API so live WAL readers/writers are never corrupted by unlink+rename.
    if target.db_path.exists() {
        let bk_res = (|| -> Result<(), CoreError> {
            let src_conn = rusqlite::Connection::open(&staging_db)?;
            let mut dst_conn = rusqlite::Connection::open(&target.db_path)?;
            dst_conn.busy_timeout(std::time::Duration::from_millis(5000))?;
            let backup = rusqlite::backup::Backup::new(&src_conn, &mut dst_conn)?;
            backup.run_to_completion(128, std::time::Duration::from_millis(10), None)?;
            Ok(())
        })();
        let _ = fs::remove_file(&staging_db);
        bk_res?;
    } else {
        fs::rename(&staging_db, &target.db_path).inspect_err(|_| {
            let _ = fs::remove_file(&staging_db);
        })?;
    }
    match pending_key {
        PendingRestoredKey::Encrypted(bytes) => {
            crate::storage::apply_restored_encrypted_key(target, &bytes)?;
        }
        PendingRestoredKey::Plain(arr) => {
            let key = MasterKey::from_bytes(arr);
            let _ = crate::storage::disable_master_password(target, &key)?;
        }
        PendingRestoredKey::None => {}
    }
    Ok(manifest)
}

fn validate_blob_rel_path(rel_blob: &str) -> Result<&str, CoreError> {
    let Some((prefix, file)) = rel_blob.split_once('/') else {
        return Err(CoreError::InvalidInput(format!(
            "invalid blob path in backup: {rel_blob}"
        )));
    };
    if file.contains('/') {
        return Err(CoreError::InvalidInput(format!(
            "invalid blob path in backup: {rel_blob}"
        )));
    }
    let Some(hash) = file.strip_suffix(".zst") else {
        return Err(CoreError::InvalidInput(format!(
            "invalid blob extension in backup: {rel_blob}"
        )));
    };
    crate::blob::validate_blob_hash(hash)?;
    if prefix != &hash[..2] {
        return Err(CoreError::InvalidInput(format!(
            "mismatched blob prefix in backup: {rel_blob}"
        )));
    }
    Ok(hash)
}

fn sha256_file(path: &Path) -> Result<String, CoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn read_entry_bounded(
    archive: &mut ZipArchive<File>,
    name: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, CoreError> {
    let entry = archive
        .by_name(name)
        .map_err(|e| CoreError::InvalidInput(format!("missing backup entry {name}: {e}")))?;
    let mut buf = Vec::new();
    entry
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(CoreError::InvalidInput(format!(
            "backup entry {name} exceeds size limit"
        )));
    }
    Ok(buf)
}

fn copy_bounded_sha256(
    reader: &mut impl Read,
    writer: &mut impl Write,
    max_bytes: u64,
) -> Result<(u64, String), CoreError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(CoreError::InvalidInput(
                "backup entry exceeds size limit".into(),
            ));
        }
        hasher.update(&buf[..n]);
        writer.write_all(&buf[..n])?;
    }
    Ok((total, hex::encode(hasher.finalize())))
}

fn collect_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), CoreError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_files(root, &path, out)?;
        } else if ft.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
            out.push((rel.to_string_lossy().replace('\\', "/"), path));
        }
    }
    Ok(())
}

fn is_safe_rel_path(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') || name.contains('\0') {
        return false;
    }
    for comp in Path::new(name).components() {
        if !matches!(comp, Component::Normal(_)) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob::BlobStore;

    #[test]
    fn backup_restore_roundtrip_and_security_checks() {
        let root = std::env::temp_dir().join(format!("rustmail-bk-{}", Uuid::new_v4()));
        let src_paths = AppPaths::from_data_dir(root.join("src")).unwrap();
        let mut db = MailDb::open(&src_paths.db_path).unwrap();
        db.seed_demo_data().unwrap();
        let blobs = BlobStore::new(&src_paths.blobs_dir).unwrap();
        let h = blobs.put(b"attachment raw bytes for backup").unwrap();

        let zip_path = root.join("backup.zip");
        let manifest =
            create_backup_zip(&db, &src_paths.blobs_dir, &zip_path, 1_773_304_680).unwrap();
        assert_eq!(manifest.blob_count, 1);

        let dst_paths = AppPaths::from_data_dir(root.join("dst")).unwrap();
        let restored = restore_backup_zip(&zip_path, &dst_paths).unwrap();
        assert_eq!(restored.db_sha256, manifest.db_sha256);

        let dst_db = MailDb::open(&dst_paths.db_path).unwrap();
        assert_eq!(dst_db.message_count().unwrap(), db.message_count().unwrap());
        let dst_blobs = BlobStore::new(&dst_paths.blobs_dir).unwrap();
        assert_eq!(
            dst_blobs.get(&h).unwrap(),
            b"attachment raw bytes for backup"
        );

        // Malicious Zip-Slip entry must be rejected.
        let evil_zip = root.join("evil.zip");
        {
            let f = File::create(&evil_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("../escape.txt", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"pwn").unwrap();
            zw.finish().unwrap();
        }
        assert!(matches!(
            restore_backup_zip(&evil_zip, &dst_paths),
            Err(CoreError::InvalidInput(_))
        ));

        // Tampered DB inside ZIP must fail SHA-256 verification.
        let bad_zip = root.join("tampered.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("manifest.json", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(&serde_json::to_vec(&manifest).unwrap())
                .unwrap();
            zw.start_file("rustmail.db", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"corrupted sqlite bytes").unwrap();
            zw.finish().unwrap();
        }
        assert!(matches!(
            restore_backup_zip(&bad_zip, &dst_paths),
            Err(CoreError::IntegrityMismatch { .. })
        ));
        // Existing destination DB must remain intact after failed restore.
        let intact_db = MailDb::open(&dst_paths.db_path).unwrap();
        assert_eq!(
            intact_db.message_count().unwrap(),
            db.message_count().unwrap()
        );

        // Oversized manifest must be rejected before overwriting existing DB.
        let bomb_zip = root.join("bomb.zip");
        {
            let f = File::create(&bomb_zip).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("manifest.json", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(&vec![b' '; (MAX_MANIFEST_BYTES + 16) as usize])
                .unwrap();
            zw.finish().unwrap();
        }
        assert!(matches!(
            restore_backup_zip(&bomb_zip, &dst_paths),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(!is_safe_rel_path(""));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn portable_bundle_cross_machine_roundtrip_and_validation() {
        use crate::model::{
            AccountAuthMode, AccountConfig, AccountProtocol, AccountSecret, TlsSecurity,
        };
        use crate::storage::{KeyStoreMode, MasterKeyLoadState, load_platform_master_key};
        use crate::vault::{KeyStoreBackend, encrypt_secret};

        let root = std::env::temp_dir().join(format!("rustmail-pbundle-{}", Uuid::new_v4()));
        let src_paths = AppPaths::from_data_dir(root.join("machine-a")).unwrap();
        let mut db = MailDb::open(&src_paths.db_path).unwrap();
        db.seed_demo_data().unwrap();
        let key = MasterKey::from_bytes([0x5Au8; 32]);
        let secret = AccountSecret {
            password: Some("secret-auth-code".into()),
            oauth_access_token: None,
            oauth_refresh_token: None,
            oauth_expires_at: None,
            oauth_client_secret: None,
        };
        let env = encrypt_secret(&key, &serde_json::to_vec(&secret).unwrap()).unwrap();
        let cred_json = serde_json::to_string(&env).unwrap();
        db.save_account_full(
            "acc-port",
            "便携邮箱",
            "port@example.com",
            &AccountConfig {
                protocol: AccountProtocol::Imap,
                imap_host: "imap.example.com".into(),
                imap_port: 993,
                imap_tls: TlsSecurity::ImplicitTls,
                pop3_host: String::new(),
                pop3_port: 995,
                pop3_tls: TlsSecurity::ImplicitTls,
                smtp_host: "smtp.example.com".into(),
                smtp_port: 465,
                smtp_tls: TlsSecurity::ImplicitTls,
                username: "port@example.com".into(),
                auth_mode: AccountAuthMode::Password,
                keep_on_server: true,
                oauth_provider: None,
                oauth_client_id: None,
            },
            Some(&cred_json),
            true,
            1_773_304_680,
        )
        .unwrap();

        let blobs = BlobStore::new(&src_paths.blobs_dir).unwrap();
        let h = blobs.put(b"portable attachment payload").unwrap();
        let fake_exe = root.join("rustmail-ui");
        fs::write(&fake_exe, b"fake-binary").unwrap();

        // Reject directory destination and missing executable.
        let bad_dir = root.join("already-dir");
        fs::create_dir_all(&bad_dir).unwrap();
        assert!(
            create_portable_bundle_zip(
                &db,
                &src_paths.blobs_dir,
                &fake_exe,
                None,
                Some(&key),
                &bad_dir,
                1_773_304_680,
            )
            .is_err()
        );
        let bundle_zip = root.join("rustmail-portable.zip");
        assert!(
            create_portable_bundle_zip(
                &db,
                &src_paths.blobs_dir,
                &root.join("missing-bin"),
                None,
                Some(&key),
                &bundle_zip,
                1_773_304_680,
            )
            .is_err()
        );

        // Pack portable bundle and simulate extracting onto a fresh computer ("machine-b").
        let report = create_portable_bundle_zip(
            &db,
            &src_paths.blobs_dir,
            &fake_exe,
            None,
            Some(&key),
            &bundle_zip,
            1_773_304_680,
        )
        .unwrap();
        assert_eq!(report.executable_included, "rustmail-ui");
        assert_eq!(report.key_included, PortableKeyInclusion::PlainPortableKey);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&bundle_zip).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let machine_b = root.join("machine-b");
        fs::create_dir_all(&machine_b).unwrap();
        let mut archive = ZipArchive::new(File::open(&bundle_zip).unwrap()).unwrap();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let name = entry.name().unwrap().into_owned();
            assert!(is_safe_rel_path(&name));
            let dest = machine_b.join(&name);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            let mut out = File::create(&dest).unwrap();
            std::io::copy(&mut entry, &mut out).unwrap();
        }

        let b_exe = machine_b.join("rustmail-ui");
        assert_eq!(fs::read(&b_exe).unwrap(), b"fake-binary");
        let b_paths = AppPaths::resolve_with_exe(Some(&b_exe), None).unwrap();
        assert!(b_paths.is_portable());
        let b_key = match load_platform_master_key(&b_paths).unwrap() {
            MasterKeyLoadState::Unlocked { key, mode } => {
                assert_eq!(mode, KeyStoreMode::PortableFile);
                key
            }
            MasterKeyLoadState::LockedByPassword => panic!("expected portable key"),
        };
        assert_eq!(b_key.as_bytes(), key.as_bytes());
        let b_db = MailDb::open(&b_paths.db_path).unwrap();
        let (_, _, b_cred) = b_db.get_account_full("acc-port").unwrap().unwrap();
        let b_env: crate::vault::VaultEnvelope = serde_json::from_str(&b_cred.unwrap()).unwrap();
        let pt = crate::vault::decrypt_secret(&b_key, &b_env).unwrap();
        let parsed: AccountSecret = serde_json::from_slice(&pt).unwrap();
        assert_eq!(parsed.password.as_deref(), Some("secret-auth-code"));
        let b_blobs = BlobStore::new(&b_paths.blobs_dir).unwrap();
        assert_eq!(b_blobs.get(&h).unwrap(), b"portable attachment payload");

        // restore_backup_zip also accepts a portable bundle ZIP (`data/` prefix) and restores its key.
        let restored_dir = AppPaths::from_data_dir(root.join("restored")).unwrap();
        crate::storage::FileKeyStore::new(&restored_dir.key_path)
            .save_master_key("default", &MasterKey::from_bytes([0x11u8; 32]))
            .unwrap();
        let restored = restore_backup_zip(&bundle_zip, &restored_dir).unwrap();
        assert_eq!(restored.db_sha256, report.manifest.db_sha256);
        let r_key = match load_platform_master_key(&restored_dir).unwrap() {
            MasterKeyLoadState::Unlocked { key, .. } => key,
            MasterKeyLoadState::LockedByPassword => panic!("expected restored plain key"),
        };
        assert_eq!(r_key.as_bytes(), key.as_bytes());
        let r_db = MailDb::open(&restored_dir.db_path).unwrap();
        let (_, _, r_cred) = r_db.get_account_full("acc-port").unwrap().unwrap();
        let r_env: crate::vault::VaultEnvelope = serde_json::from_str(&r_cred.unwrap()).unwrap();
        let r_pt = crate::vault::decrypt_secret(&r_key, &r_env).unwrap();
        let r_parsed: AccountSecret = serde_json::from_slice(&r_pt).unwrap();
        assert_eq!(r_parsed.password.as_deref(), Some("secret-auth-code"));

        let _ = fs::remove_dir_all(&root);
    }
}
