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
use crate::storage::AppPaths;

const BACKUP_VERSION: u8 = 1;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_DB_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_BLOB_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_RESTORE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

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

pub fn create_backup_zip(
    db: &MailDb,
    blobs_dir: &Path,
    dest_zip: &Path,
    created_at: i64,
) -> Result<BackupManifest, CoreError> {
    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_dir = create_private_temp_dir("rustmail-backup")?;
    let tmp_db = tmp_dir.0.join("rustmail.db");
    db.backup_to_path(&tmp_db)?;
    let db_sha256 = sha256_file(&tmp_db)?;

    let file = File::create(dest_zip)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Zstd);
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    zip.start_file("rustmail.db", opts)
        .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
    let mut db_reader = File::open(&tmp_db)?;
    std::io::copy(&mut db_reader, &mut zip)?;

    let mut blob_files = Vec::new();
    if blobs_dir.exists() {
        collect_files(blobs_dir, blobs_dir, &mut blob_files)?;
    }
    for (rel, full) in &blob_files {
        let entry_name = format!("blobs/{rel}");
        zip.start_file(entry_name, stored)
            .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
        let mut blob_reader = File::open(full)?;
        std::io::copy(&mut blob_reader, &mut zip)?;
    }

    let manifest = BackupManifest {
        version: BACKUP_VERSION,
        created_at,
        db_sha256,
        blob_count: blob_files.len(),
    };
    let manifest_json =
        serde_json::to_vec_pretty(&manifest).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
    zip.start_file("manifest.json", opts)
        .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
    zip.write_all(&manifest_json)?;
    zip.finish()
        .map_err(|e| CoreError::Io(std::io::Error::other(e.to_string())))?;
    Ok(manifest)
}

pub fn restore_backup_zip(src_zip: &Path, target: &AppPaths) -> Result<BackupManifest, CoreError> {
    let file = File::open(src_zip)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| CoreError::InvalidInput(format!("invalid backup zip: {e}")))?;

    // Validate all archive entries before extracting anything to block Zip-Slip traversal.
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
    }

    let manifest_bytes = read_entry_bounded(&mut archive, "manifest.json", MAX_MANIFEST_BYTES)?;
    let manifest: BackupManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| CoreError::InvalidInput(format!("invalid backup manifest: {e}")))?;
    if manifest.version != BACKUP_VERSION {
        return Err(CoreError::InvalidInput(format!(
            "unsupported backup version: {}",
            manifest.version
        )));
    }

    // Stage and validate the restored DB before touching the live DB or its WAL/SHM sidecars.
    if let Some(parent) = target.db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let staging_db = target.db_path.with_extension("restore.tmp");
    let _ = fs::remove_file(&staging_db);
    let mut total_bytes = manifest_bytes.len() as u64;

    let actual_sha = (|| -> Result<String, CoreError> {
        let mut entry = archive.by_name("rustmail.db").map_err(|e| {
            CoreError::InvalidInput(format!("missing backup entry rustmail.db: {e}"))
        })?;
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
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        let name = entry
            .name()
            .map_err(|e| CoreError::InvalidInput(format!("invalid zip entry name: {e}")))?
            .into_owned();
        if let Some(rel_blob) = name.strip_prefix("blobs/")
            && !entry.is_dir()
        {
            let remaining = MAX_TOTAL_RESTORE_BYTES.saturating_sub(total_bytes);
            let limit = MAX_BLOB_BYTES.min(remaining);
            let dest = target.blobs_dir.join(rel_blob);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp_blob = dest.with_extension("restore.tmp");
            let copy_res = (|| -> Result<u64, CoreError> {
                let mut out = File::create(&tmp_blob)?;
                let (written, _) = copy_bounded_sha256(&mut entry, &mut out, limit)?;
                out.sync_all()?;
                Ok(written)
            })();
            match copy_res {
                Ok(written) => {
                    fs::rename(&tmp_blob, &dest)?;
                    total_bytes = total_bytes.saturating_add(written);
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp_blob);
                    let _ = fs::remove_file(&staging_db);
                    return Err(e);
                }
            }
        }
    }

    // Remove stale WAL/SHM sidecars only after the staged DB and blobs are ready.
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{}", target.db_path.display(), suffix));
        if sidecar.exists() {
            let _ = fs::remove_file(sidecar);
        }
    }
    fs::rename(&staging_db, &target.db_path)?;
    Ok(manifest)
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
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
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
}
