use std::fs;
use std::path::{Path, PathBuf};

use crate::error::CoreError;
use crate::vault::{
    KeyStoreBackend, MasterKey, VaultEnvelope, decrypt_with_password, encrypt_with_password,
};

const DEFAULT_KEY_ACCOUNT: &str = "default";
#[cfg(any(target_os = "windows", target_os = "macos"))]
const KEYRING_SERVICE: &str = "com.rustmail.desktop";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStoreMode {
    OsKeyring,
    LocalFile0600,
    ManualMasterPassword,
}

impl KeyStoreMode {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::OsKeyring => "系统原生凭据库（Credential Manager / Keychain）",
            Self::LocalFile0600 => "本地受限密钥文件（Unix 0600）",
            Self::ManualMasterPassword => "手动主密码解锁（Argon2id + AES-256-GCM）",
        }
    }
}

pub enum MasterKeyLoadState {
    Unlocked { key: MasterKey, mode: KeyStoreMode },
    LockedByPassword,
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub blobs_dir: PathBuf,
    pub key_path: PathBuf,
    pub enc_key_path: PathBuf,
}

impl AppPaths {
    /// Resolves persistent storage paths from `RUSTMAIL_DATA_DIR` or the OS data directory.
    pub fn resolve() -> Result<Self, CoreError> {
        let base = if let Ok(custom) = std::env::var("RUSTMAIL_DATA_DIR")
            && !custom.trim().is_empty()
        {
            PathBuf::from(custom)
        } else {
            dirs::data_dir()
                .ok_or_else(|| {
                    CoreError::Io(std::io::Error::other("OS data directory unavailable"))
                })?
                .join("rustmail")
        };
        Self::from_data_dir(base)
    }

    pub fn from_data_dir(data_dir: impl Into<PathBuf>) -> Result<Self, CoreError> {
        let data_dir = data_dir.into();
        let blobs_dir = data_dir.join("blobs");
        fs::create_dir_all(&blobs_dir)?;
        Ok(Self {
            db_path: data_dir.join("rustmail.db"),
            key_path: data_dir.join("master.key"),
            enc_key_path: data_dir.join("master.key.enc"),
            blobs_dir,
            data_dir,
        })
    }
}

/// OS native credential backend (Windows Credential Manager / macOS Keychain).
#[derive(Debug, Default, Clone, Copy)]
pub struct OsKeyStore;

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl KeyStoreBackend for OsKeyStore {
    fn load_master_key(&self, account: &str) -> Result<Option<MasterKey>, CoreError> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD as BASE64;
        let entry = keyring::Entry::new(KEYRING_SERVICE, account)
            .map_err(|e| CoreError::Crypto(format!("keyring init failed: {e}")))?;
        match entry.get_password() {
            Ok(b64) => {
                let bytes = BASE64
                    .decode(b64.trim())
                    .map_err(|e| CoreError::Crypto(format!("invalid keyring base64: {e}")))?;
                let arr: [u8; 32] = bytes
                    .try_into()
                    .map_err(|_| CoreError::Crypto("invalid keyring master key length".into()))?;
                Ok(Some(MasterKey::from_bytes(arr)))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(CoreError::Crypto(format!("keyring read failed: {e}"))),
        }
    }

    fn save_master_key(&self, account: &str, key: &MasterKey) -> Result<(), CoreError> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD as BASE64;
        let entry = keyring::Entry::new(KEYRING_SERVICE, account)
            .map_err(|e| CoreError::Crypto(format!("keyring init failed: {e}")))?;
        entry
            .set_password(&BASE64.encode(key.as_bytes()))
            .map_err(|e| CoreError::Crypto(format!("keyring write failed: {e}")))?;
        Ok(())
    }

    fn delete_master_key(&self, account: &str) -> Result<(), CoreError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, account)
            .map_err(|e| CoreError::Crypto(format!("keyring init failed: {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(CoreError::Crypto(format!("keyring delete failed: {e}"))),
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
impl KeyStoreBackend for OsKeyStore {
    fn load_master_key(&self, _account: &str) -> Result<Option<MasterKey>, CoreError> {
        Err(CoreError::Crypto(
            "OS keyring unavailable on this platform".into(),
        ))
    }

    fn save_master_key(&self, _account: &str, _key: &MasterKey) -> Result<(), CoreError> {
        Err(CoreError::Crypto(
            "OS keyring unavailable on this platform".into(),
        ))
    }

    fn delete_master_key(&self, _account: &str) -> Result<(), CoreError> {
        Ok(())
    }
}

/// Local restricted key file backend (`0o600` on Unix) used on headless Linux or when OS keyring is unavailable.
#[derive(Debug, Clone)]
pub struct FileKeyStore {
    key_path: PathBuf,
}

impl FileKeyStore {
    pub fn new(key_path: impl Into<PathBuf>) -> Self {
        Self {
            key_path: key_path.into(),
        }
    }

    pub fn key_path(&self) -> &Path {
        &self.key_path
    }
}

impl KeyStoreBackend for FileKeyStore {
    fn load_master_key(&self, _account: &str) -> Result<Option<MasterKey>, CoreError> {
        if !self.key_path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&self.key_path)?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| CoreError::Crypto("invalid master key length on disk".into()))?;
        Ok(Some(MasterKey::from_bytes(arr)))
    }

    fn save_master_key(&self, _account: &str, key: &MasterKey) -> Result<(), CoreError> {
        if let Some(parent) = self.key_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.key_path.with_extension("tmp");
        write_restricted_file(&tmp, key.as_bytes())?;
        if let Err(err) = fs::rename(&tmp, &self.key_path) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
        Ok(())
    }

    fn delete_master_key(&self, _account: &str) -> Result<(), CoreError> {
        if self.key_path.exists() {
            fs::remove_file(&self.key_path)?;
        }
        Ok(())
    }
}

pub fn load_or_create_master_key(store: &dyn KeyStoreBackend) -> Result<MasterKey, CoreError> {
    if let Some(existing) = store.load_master_key(DEFAULT_KEY_ACCOUNT)? {
        return Ok(existing);
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| CoreError::Crypto(format!("rng failed: {e}")))?;
    let key = MasterKey::from_bytes(raw);
    store.save_master_key(DEFAULT_KEY_ACCOUNT, &key)?;
    Ok(key)
}

pub fn is_password_locked(paths: &AppPaths) -> bool {
    paths.enc_key_path.exists()
}

pub fn load_platform_master_key(paths: &AppPaths) -> Result<MasterKeyLoadState, CoreError> {
    if is_password_locked(paths) {
        return Ok(MasterKeyLoadState::LockedByPassword);
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        let os_ks = OsKeyStore;
        if let Ok(Some(key)) = os_ks.load_master_key(DEFAULT_KEY_ACCOUNT) {
            return Ok(MasterKeyLoadState::Unlocked {
                key,
                mode: KeyStoreMode::OsKeyring,
            });
        }
        let file_ks = FileKeyStore::new(&paths.key_path);
        if let Ok(Some(legacy)) = file_ks.load_master_key(DEFAULT_KEY_ACCOUNT)
            && os_ks.save_master_key(DEFAULT_KEY_ACCOUNT, &legacy).is_ok()
        {
            let _ = file_ks.delete_master_key(DEFAULT_KEY_ACCOUNT);
            return Ok(MasterKeyLoadState::Unlocked {
                key: legacy,
                mode: KeyStoreMode::OsKeyring,
            });
        }
        if let Ok(key) = load_or_create_master_key(&os_ks) {
            return Ok(MasterKeyLoadState::Unlocked {
                key,
                mode: KeyStoreMode::OsKeyring,
            });
        }
    }
    let file_ks = FileKeyStore::new(&paths.key_path);
    let key = load_or_create_master_key(&file_ks)?;
    Ok(MasterKeyLoadState::Unlocked {
        key,
        mode: KeyStoreMode::LocalFile0600,
    })
}

pub fn unlock_with_master_password(
    paths: &AppPaths,
    password: &str,
) -> Result<MasterKey, CoreError> {
    let raw = fs::read_to_string(&paths.enc_key_path)?;
    let env: VaultEnvelope = serde_json::from_str(&raw)
        .map_err(|e| CoreError::Crypto(format!("invalid encrypted master key: {e}")))?;
    let bytes = decrypt_with_password(password, &env)?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| CoreError::Crypto("invalid decrypted master key length".into()))?;
    Ok(MasterKey::from_bytes(arr))
}

pub fn enable_master_password(
    paths: &AppPaths,
    key: &MasterKey,
    password: &str,
) -> Result<(), CoreError> {
    if password.trim().len() < 6 {
        return Err(CoreError::InvalidInput("主密码长度至少需要 6 位".into()));
    }
    let env = encrypt_with_password(password, key.as_bytes())?;
    let json = serde_json::to_string(&env)
        .map_err(|e| CoreError::Crypto(format!("serialize encrypted master key: {e}")))?;
    let tmp = paths.enc_key_path.with_extension("enc.tmp");
    write_restricted_file(&tmp, json.as_bytes())?;
    if let Err(err) = fs::rename(&tmp, &paths.enc_key_path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    // Remove plaintext local key & OS keyring entry once wrapped by master password.
    let _ = FileKeyStore::new(&paths.key_path).delete_master_key(DEFAULT_KEY_ACCOUNT);
    let _ = OsKeyStore.delete_master_key(DEFAULT_KEY_ACCOUNT);
    Ok(())
}

pub fn disable_master_password(
    paths: &AppPaths,
    key: &MasterKey,
) -> Result<KeyStoreMode, CoreError> {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let mode = if OsKeyStore.save_master_key(DEFAULT_KEY_ACCOUNT, key).is_ok() {
        KeyStoreMode::OsKeyring
    } else {
        FileKeyStore::new(&paths.key_path).save_master_key(DEFAULT_KEY_ACCOUNT, key)?;
        KeyStoreMode::LocalFile0600
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mode = {
        FileKeyStore::new(&paths.key_path).save_master_key(DEFAULT_KEY_ACCOUNT, key)?;
        KeyStoreMode::LocalFile0600
    };
    if paths.enc_key_path.exists() {
        fs::remove_file(&paths.enc_key_path)?;
    }
    Ok(mode)
}

#[cfg(unix)]
fn write_restricted_file(path: &Path, data: &[u8]) -> Result<(), CoreError> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn write_restricted_file(path: &Path, data: &[u8]) -> Result<(), CoreError> {
    fs::write(path, data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_keystore_roundtrip_and_unix_mode() {
        let dir = std::env::temp_dir().join(format!("rustmail-storage-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::from_data_dir(&dir).unwrap();
        assert!(paths.blobs_dir.is_dir());

        let ks = FileKeyStore::new(&paths.key_path);
        assert!(ks.load_master_key(DEFAULT_KEY_ACCOUNT).unwrap().is_none());

        let k1 = load_or_create_master_key(&ks).unwrap();
        let k2 = load_or_create_master_key(&ks).unwrap();
        assert_eq!(k1.as_bytes(), k2.as_bytes());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&paths.key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        ks.delete_master_key(DEFAULT_KEY_ACCOUNT).unwrap();
        assert!(ks.load_master_key(DEFAULT_KEY_ACCOUNT).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn password_protected_keystore_wraps_unwraps_and_rejects_wrong_password() {
        let dir = std::env::temp_dir().join(format!("rustmail-pwks-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::from_data_dir(&dir).unwrap();
        let key = MasterKey::from_bytes([0x33u8; 32]);
        FileKeyStore::new(&paths.key_path)
            .save_master_key(DEFAULT_KEY_ACCOUNT, &key)
            .unwrap();

        assert!(!is_password_locked(&paths));
        enable_master_password(&paths, &key, "strong-master-pw").unwrap();
        assert!(is_password_locked(&paths));
        assert!(!paths.key_path.exists());
        assert!(matches!(
            load_platform_master_key(&paths).unwrap(),
            MasterKeyLoadState::LockedByPassword
        ));

        assert!(unlock_with_master_password(&paths, "wrong-password").is_err());
        let unlocked = unlock_with_master_password(&paths, "strong-master-pw").unwrap();
        assert_eq!(unlocked.as_bytes(), key.as_bytes());

        let restored_mode = disable_master_password(&paths, &unlocked).unwrap();
        assert!(!is_password_locked(&paths));
        assert!(matches!(
            restored_mode,
            KeyStoreMode::OsKeyring | KeyStoreMode::LocalFile0600
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
