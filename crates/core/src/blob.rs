use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::CoreError;

pub const MAX_DECOMPRESSED_BLOB_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, CoreError> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn put(&self, data: &[u8]) -> Result<String, CoreError> {
        let hash = sha256_hex(data);
        let path = self.path_for_verified_hash(&hash);
        if path.exists() {
            return Ok(hash);
        }
        let parent = path
            .parent()
            .ok_or_else(|| CoreError::InvalidInput("blob path missing parent".into()))?;
        fs::create_dir_all(parent)?;
        let compressed = zstd::bulk::compress(data, 3)?;
        let tmp = parent.join(format!(".{hash}.{}.tmp", uuid::Uuid::new_v4()));
        crate::storage::write_restricted_file(&tmp, &compressed)?;
        if let Err(err) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(hash)
    }

    pub fn get(&self, hash: &str) -> Result<Vec<u8>, CoreError> {
        validate_hash(hash)?;
        let path = self.path_for_verified_hash(hash);
        if !path.exists() {
            return Err(CoreError::NotFound(format!("blob {hash}")));
        }
        let file = fs::File::open(&path)?;
        let mut decoder = zstd::stream::read::Decoder::new(file)?;
        let mut raw = Vec::new();
        decoder
            .by_ref()
            .take(MAX_DECOMPRESSED_BLOB_BYTES.saturating_add(1))
            .read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_DECOMPRESSED_BLOB_BYTES {
            return Err(CoreError::InvalidInput(
                "blob exceeds max decompressed size".into(),
            ));
        }
        let actual = sha256_hex(&raw);
        if actual != hash {
            return Err(CoreError::IntegrityMismatch {
                expected: hash.to_owned(),
                actual,
            });
        }
        Ok(raw)
    }

    pub fn exists(&self, hash: &str) -> bool {
        validate_hash(hash).is_ok() && self.path_for_verified_hash(hash).exists()
    }

    pub fn delete(&self, hash: &str) -> Result<(), CoreError> {
        validate_hash(hash)?;
        let path = self.path_for_verified_hash(hash);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn path_for_verified_hash(&self, hash: &str) -> PathBuf {
        self.root.join(&hash[..2]).join(format!("{hash}.zst"))
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex::encode(digest)
}

pub(crate) fn validate_blob_hash(hash: &str) -> Result<(), CoreError> {
    validate_hash(hash)
}

fn validate_hash(hash: &str) -> Result<(), CoreError> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(CoreError::InvalidInput(format!(
            "invalid blob hash: {hash}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rustmail-blob-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dedup_roundtrip_and_delete() {
        let dir = temp_dir("roundtrip");
        let store = BlobStore::new(&dir).unwrap();
        let payload = "春季选品会邀请邮件原文".repeat(20).into_bytes();

        let h1 = store.put(&payload).unwrap();
        let h2 = store.put(&payload).unwrap();
        assert_eq!(h1, h2);
        assert!(store.exists(&h1));

        let files: Vec<_> = fs::read_dir(dir.join(&h1[..2])).unwrap().collect();
        assert_eq!(files.len(), 1);
        assert_eq!(store.get(&h1).unwrap(), payload);

        store.delete(&h1).unwrap();
        assert!(!store.exists(&h1));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_tampering_and_rejects_path_traversal() {
        let dir = temp_dir("tamper");
        let store = BlobStore::new(&dir).unwrap();
        let h = store.put(b"important mail bytes").unwrap();

        let path = store.path_for_verified_hash(&h);
        let tampered = zstd::bulk::compress(b"tampered mail bytes!", 3).unwrap();
        fs::write(&path, tampered).unwrap();
        assert!(matches!(
            store.get(&h),
            Err(CoreError::IntegrityMismatch { .. })
        ));

        assert!(matches!(
            store.get("../etc/passwd"),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(matches!(
            store.delete("ABCDEF"),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(!store.exists("../../secret"));
        let _ = fs::remove_dir_all(&dir);
    }
}
