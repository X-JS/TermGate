//! Master-key storage and AES-256-GCM encryption for SSH credentials.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use thiserror::Error;
use zeroize::Zeroize;

const KEYRING_SERVICE: &str = "TermGate";
const KEYRING_ACCOUNT: &str = "master-key-v1";
const NONCE_BYTES: usize = 12;

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("系统钥匙串错误: {0}")]
    Keyring(String),
    #[error("密钥格式错误")]
    InvalidKey,
    #[error("加密失败")]
    Encrypt,
    #[error("解密失败，可能是主密钥已变化或数据被篡改")]
    Decrypt,
}

pub struct SecretVault {
    key: [u8; 32],
}

impl SecretVault {
    /// Load the master key from the OS keychain, creating it on first use.
    pub fn from_keyring() -> Result<Self, SecretError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            .map_err(|error| SecretError::Keyring(error.to_string()))?;
        let encoded = match entry.get_password() {
            Ok(encoded) => encoded,
            Err(keyring::Error::NoEntry) => {
                let key: [u8; 32] = rand::random();
                let encoded = STANDARD.encode(key);
                entry
                    .set_password(&encoded)
                    .map_err(|error| SecretError::Keyring(error.to_string()))?;
                return Ok(Self { key });
            }
            Err(error) => return Err(SecretError::Keyring(error.to_string())),
        };
        let bytes = STANDARD
            .decode(encoded.trim())
            .map_err(|_| SecretError::InvalidKey)?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| SecretError::InvalidKey)?;
        Ok(Self { key })
    }

    pub fn with_key(key: [u8; 32]) -> Self {
        Self { key }
    }

    pub fn encrypt(&self, context: &str, plaintext: &str) -> Result<Vec<u8>, SecretError> {
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| SecretError::InvalidKey)?;
        let nonce: [u8; NONCE_BYTES] = rand::random();
        let ciphertext = cipher
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plaintext.as_bytes(),
                    aad: context.as_bytes(),
                },
            )
            .map_err(|_| SecretError::Encrypt)?;
        let mut blob = Vec::with_capacity(NONCE_BYTES + ciphertext.len());
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ciphertext);
        Ok(blob)
    }

    pub fn decrypt(&self, context: &str, blob: &[u8]) -> Result<String, SecretError> {
        if blob.len() <= NONCE_BYTES {
            return Err(SecretError::Decrypt);
        }
        let (nonce, ciphertext) = blob.split_at(NONCE_BYTES);
        let nonce: [u8; NONCE_BYTES] = nonce.try_into().map_err(|_| SecretError::Decrypt)?;
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| SecretError::InvalidKey)?;
        let plaintext = cipher
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: ciphertext,
                    aad: context.as_bytes(),
                },
            )
            .map_err(|_| SecretError::Decrypt)?;
        String::from_utf8(plaintext).map_err(|_| SecretError::Decrypt)
    }
}

impl Drop for SecretVault {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_binds_context() {
        let vault = SecretVault::with_key([7u8; 32]);
        let blob = vault.encrypt("host:1:password", "s3cret").unwrap();
        assert_eq!(vault.decrypt("host:1:password", &blob).unwrap(), "s3cret");
        assert!(vault.decrypt("host:2:password", &blob).is_err());
    }

    #[test]
    fn tampering_is_detected() {
        let vault = SecretVault::with_key([9u8; 32]);
        let mut blob = vault.encrypt("host:1:password", "s3cret").unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0xff;
        assert!(vault.decrypt("host:1:password", &blob).is_err());
    }

    #[test]
    fn same_plaintext_uses_a_fresh_nonce() {
        let vault = SecretVault::with_key([3u8; 32]);
        let a = vault.encrypt("ctx", "same").unwrap();
        let b = vault.encrypt("ctx", "same").unwrap();
        assert_ne!(a, b);
    }
}
