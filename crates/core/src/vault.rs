use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::error::CoreError;

const VAULT_VERSION: u8 = 1;
const VAULT_VERSION_AAD: u8 = 2;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEnvelope {
    pub version: u8,
    pub kdf: String,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Clone)]
pub struct MasterKey([u8; 32]);

impl MasterKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for MasterKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

pub fn generate_salt() -> Result<[u8; SALT_LEN], CoreError> {
    let mut salt = [0u8; SALT_LEN];
    getrandom::fill(&mut salt).map_err(|e| CoreError::Crypto(format!("rng failed: {e}")))?;
    Ok(salt)
}

pub fn derive_key_from_password(
    password: &str,
    salt: &[u8; SALT_LEN],
) -> Result<MasterKey, CoreError> {
    let params = Params::new(19 * 1024, 2, 1, Some(32))
        .map_err(|e| CoreError::Crypto(format!("argon2 params failed: {e}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(password.as_bytes(), salt, out.as_mut())
        .map_err(|e| CoreError::Crypto(format!("argon2 derive failed: {e}")))?;
    Ok(MasterKey(*out))
}

pub fn hash_password_argon2(password: &str) -> Result<String, CoreError> {
    let salt = generate_salt()?;
    let derived = derive_key_from_password(password, &salt)?;
    Ok(format!(
        "$argon2id$v=19$m=19456,t=2,p=1${}${}",
        BASE64.encode(salt),
        BASE64.encode(derived.as_bytes())
    ))
}

pub fn verify_password_argon2(password: &str, encoded: &str) -> Result<bool, CoreError> {
    let mut parts = encoded.split('$');
    if parts.next() != Some("") || parts.next() != Some("argon2id") || parts.next() != Some("v=19")
    {
        return Err(CoreError::Crypto("unsupported password hash format".into()));
    }
    let Some(params_str) = parts.next() else {
        return Err(CoreError::Crypto("missing argon2 params".into()));
    };
    let Some(salt_b64) = parts.next() else {
        return Err(CoreError::Crypto("missing argon2 salt".into()));
    };
    let Some(hash_b64) = parts.next() else {
        return Err(CoreError::Crypto("missing argon2 hash".into()));
    };
    if parts.next().is_some() {
        return Err(CoreError::Crypto(
            "trailing segments in password hash".into(),
        ));
    }
    if params_str != "m=19456,t=2,p=1" {
        return Err(CoreError::Crypto("unsupported argon2 cost params".into()));
    }
    let salt_bytes = BASE64
        .decode(salt_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid salt base64: {e}")))?;
    let salt: [u8; SALT_LEN] = salt_bytes
        .try_into()
        .map_err(|_| CoreError::Crypto("invalid salt length".into()))?;
    let expected = BASE64
        .decode(hash_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid hash base64: {e}")))?;
    if expected.len() != 32 {
        return Err(CoreError::Crypto("invalid hash length".into()));
    }
    let derived = derive_key_from_password(password, &salt)?;
    let actual = derived.as_bytes();
    let mut diff = 0u8;
    for (a, b) in actual.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    Ok(diff == 0)
}

fn build_aad(kdf: &str, aad: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + kdf.len() + aad.len());
    out.extend_from_slice(b"v2|");
    out.extend_from_slice(kdf.as_bytes());
    out.push(b'|');
    out.extend_from_slice(aad);
    out
}

pub fn encrypt_secret(key: &MasterKey, plaintext: &[u8]) -> Result<VaultEnvelope, CoreError> {
    encrypt_secret_with_meta(key, plaintext, "direct", [0u8; SALT_LEN])
}

pub fn encrypt_secret_with_aad(
    key: &MasterKey,
    plaintext: &[u8],
    aad: &[u8],
) -> Result<VaultEnvelope, CoreError> {
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|e| CoreError::Crypto(format!("rng failed: {e}")))?;
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|_| CoreError::Crypto("invalid master key length".into()))?;
    let nonce = Nonce::from(nonce_bytes);
    let full_aad = build_aad("direct", aad);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad: &full_aad,
            },
        )
        .map_err(|_| CoreError::Crypto("encryption failed".into()))?;
    Ok(VaultEnvelope {
        version: VAULT_VERSION_AAD,
        kdf: "direct".to_owned(),
        salt_b64: BASE64.encode([0u8; SALT_LEN]),
        nonce_b64: BASE64.encode(nonce_bytes),
        ciphertext_b64: BASE64.encode(ciphertext),
    })
}

pub fn decrypt_secret(key: &MasterKey, env: &VaultEnvelope) -> Result<Vec<u8>, CoreError> {
    if env.version != VAULT_VERSION {
        return Err(CoreError::Crypto(format!(
            "unsupported vault version: {}",
            env.version
        )));
    }
    let nonce_bytes = BASE64
        .decode(&env.nonce_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid nonce base64: {e}")))?;
    let nonce_arr: [u8; NONCE_LEN] = nonce_bytes
        .try_into()
        .map_err(|_| CoreError::Crypto("invalid nonce length".into()))?;
    let ciphertext = BASE64
        .decode(&env.ciphertext_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid ciphertext base64: {e}")))?;

    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|_| CoreError::Crypto("invalid master key length".into()))?;
    let nonce = Nonce::from(nonce_arr);
    cipher
        .decrypt(&nonce, ciphertext.as_slice())
        .map_err(|_| CoreError::Crypto("decryption authentication failed".into()))
}

/// Decrypts a `direct` vault envelope bound to `aad`.
/// Accepts legacy `version == 1` envelopes without AAD so existing data migrates cleanly.
pub fn decrypt_secret_with_aad(
    key: &MasterKey,
    env: &VaultEnvelope,
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CoreError> {
    if env.kdf != "direct" {
        return Err(CoreError::Crypto(format!(
            "unexpected vault kdf: {}",
            env.kdf
        )));
    }
    if env.version == VAULT_VERSION {
        return decrypt_secret(key, env).map(Zeroizing::new);
    }
    if env.version != VAULT_VERSION_AAD {
        return Err(CoreError::Crypto(format!(
            "unsupported vault version: {}",
            env.version
        )));
    }
    let nonce_bytes = BASE64
        .decode(&env.nonce_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid nonce base64: {e}")))?;
    let nonce_arr: [u8; NONCE_LEN] = nonce_bytes
        .try_into()
        .map_err(|_| CoreError::Crypto("invalid nonce length".into()))?;
    let ciphertext = BASE64
        .decode(&env.ciphertext_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid ciphertext base64: {e}")))?;

    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|_| CoreError::Crypto("invalid master key length".into()))?;
    let nonce = Nonce::from(nonce_arr);
    let full_aad = build_aad("direct", aad);
    let plain = cipher
        .decrypt(
            &nonce,
            Payload {
                msg: ciphertext.as_slice(),
                aad: &full_aad,
            },
        )
        .map_err(|_| CoreError::Crypto("decryption authentication failed".into()))?;
    Ok(Zeroizing::new(plain))
}

pub fn encrypt_with_password(password: &str, plaintext: &[u8]) -> Result<VaultEnvelope, CoreError> {
    let salt = generate_salt()?;
    let key = derive_key_from_password(password, &salt)?;
    encrypt_secret_with_meta(&key, plaintext, "argon2id-v19", salt)
}

pub fn decrypt_with_password(password: &str, env: &VaultEnvelope) -> Result<Vec<u8>, CoreError> {
    if env.kdf != "argon2id-v19" {
        return Err(CoreError::Crypto(format!(
            "unexpected password kdf: {}",
            env.kdf
        )));
    }
    let salt_bytes = BASE64
        .decode(&env.salt_b64)
        .map_err(|e| CoreError::Crypto(format!("invalid salt base64: {e}")))?;
    let salt: [u8; SALT_LEN] = salt_bytes
        .try_into()
        .map_err(|_| CoreError::Crypto("invalid salt length".into()))?;
    let key = derive_key_from_password(password, &salt)?;
    decrypt_secret(&key, env)
}

fn encrypt_secret_with_meta(
    key: &MasterKey,
    plaintext: &[u8],
    kdf: &str,
    salt: [u8; SALT_LEN],
) -> Result<VaultEnvelope, CoreError> {
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce_bytes).map_err(|e| CoreError::Crypto(format!("rng failed: {e}")))?;
    let cipher = Aes256Gcm::new_from_slice(key.as_bytes())
        .map_err(|_| CoreError::Crypto("invalid master key length".into()))?;
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|_| CoreError::Crypto("encryption failed".into()))?;
    Ok(VaultEnvelope {
        version: VAULT_VERSION,
        kdf: kdf.to_owned(),
        salt_b64: BASE64.encode(salt),
        nonce_b64: BASE64.encode(nonce_bytes),
        ciphertext_b64: BASE64.encode(ciphertext),
    })
}

/// Abstracts OS credential storage (Windows Credential Manager / macOS Keychain)
/// that optionally wraps the vault master key.
pub trait KeyStoreBackend: Send + Sync {
    fn load_master_key(&self, account: &str) -> Result<Option<MasterKey>, CoreError>;
    fn save_master_key(&self, account: &str, key: &MasterKey) -> Result<(), CoreError>;
    fn delete_master_key(&self, account: &str) -> Result<(), CoreError>;
}

#[derive(Default)]
pub struct MemoryKeyStore {
    inner: std::sync::Mutex<std::collections::HashMap<String, MasterKey>>,
}

impl KeyStoreBackend for MemoryKeyStore {
    fn load_master_key(&self, account: &str) -> Result<Option<MasterKey>, CoreError> {
        let map = self
            .inner
            .lock()
            .map_err(|_| CoreError::Crypto("keystore lock poisoned".into()))?;
        Ok(map.get(account).cloned())
    }

    fn save_master_key(&self, account: &str, key: &MasterKey) -> Result<(), CoreError> {
        let mut map = self
            .inner
            .lock()
            .map_err(|_| CoreError::Crypto("keystore lock poisoned".into()))?;
        map.insert(account.to_owned(), key.clone());
        Ok(())
    }

    fn delete_master_key(&self, account: &str) -> Result<(), CoreError> {
        let mut map = self
            .inner
            .lock()
            .map_err(|_| CoreError::Crypto("keystore lock poisoned".into()))?;
        map.remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_and_master_key_roundtrip() {
        let env = encrypt_with_password("strong-pass-123", b"imap-auth-code").unwrap();
        assert_eq!(
            decrypt_with_password("strong-pass-123", &env).unwrap(),
            b"imap-auth-code"
        );
        assert!(decrypt_with_password("wrong-password", &env).is_err());

        let key = MasterKey::from_bytes([7u8; 32]);
        let direct = encrypt_secret(&key, b"oauth-refresh-token").unwrap();
        assert_eq!(
            decrypt_secret(&key, &direct).unwrap(),
            b"oauth-refresh-token"
        );

        let mut tampered_ct = direct.clone();
        let mut bytes = BASE64.decode(&tampered_ct.ciphertext_b64).unwrap();
        bytes[0] ^= 0xff;
        tampered_ct.ciphertext_b64 = BASE64.encode(bytes);
        assert!(decrypt_secret(&key, &tampered_ct).is_err());

        let mut tampered_nonce = direct;
        let mut nonce = BASE64.decode(&tampered_nonce.nonce_b64).unwrap();
        nonce[0] ^= 0x01;
        tampered_nonce.nonce_b64 = BASE64.encode(nonce);
        assert!(decrypt_secret(&key, &tampered_nonce).is_err());
    }

    #[test]
    fn memory_keystore_saves_loads_and_deletes() {
        let ks = MemoryKeyStore::default();
        assert!(ks.load_master_key("default").unwrap().is_none());
        let key = MasterKey::from_bytes([42u8; 32]);
        ks.save_master_key("default", &key).unwrap();
        assert_eq!(
            ks.load_master_key("default").unwrap().unwrap().as_bytes(),
            &[42u8; 32]
        );
        ks.delete_master_key("default").unwrap();
        assert!(ks.load_master_key("default").unwrap().is_none());
    }

    #[test]
    fn argon2_password_hash_and_verify() {
        let h1 = hash_password_argon2("CorrectHorse!9").unwrap();
        let h2 = hash_password_argon2("CorrectHorse!9").unwrap();
        assert_ne!(h1, h2);
        assert!(verify_password_argon2("CorrectHorse!9", &h1).unwrap());
        assert!(!verify_password_argon2("WrongPassword", &h1).unwrap());
        assert!(verify_password_argon2("x", "not-a-valid-hash").is_err());
        assert!(verify_password_argon2("x", "$argon2id$v=19$m=1,t=1,p=1$aa$bb").is_err());
    }
}
