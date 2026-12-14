//! AES-256-GCM encryption for history fields.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::random;

use crate::secrets::{SecretError, SecretStore};

const KEY_ACCOUNT: &str = "history-key";
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("history encryption key is unavailable")]
    SecretStore,
    #[error("history encryption key is invalid")]
    InvalidKey,
    #[error("encrypted history value is invalid")]
    InvalidCiphertext,
}

#[derive(Clone)]
pub struct Cipher(Aes256Gcm);

impl Cipher {
    /// The saved key, or a new one stored in the keychain when there is none.
    /// Only safe when no row is encrypted under a key that may come back.
    pub fn from_secret_store(store: &dyn SecretStore) -> Result<Self, CryptoError> {
        match Self::load(store)? {
            Some(cipher) => Ok(cipher),
            None => Self::create(store),
        }
    }

    /// The saved key; `None` when the keychain has none. Never writes one.
    pub fn load(store: &dyn SecretStore) -> Result<Option<Self>, CryptoError> {
        match store.get(KEY_ACCOUNT) {
            Ok(value) => Self::from_encoded(&value).map(Some),
            Err(SecretError::NotFound) => Ok(None),
            Err(SecretError::StorageUnavailable) => Err(CryptoError::SecretStore),
        }
    }

    /// A new random key, replacing any saved one.
    pub fn create(store: &dyn SecretStore) -> Result<Self, CryptoError> {
        let key: [u8; KEY_BYTES] = random();
        let value = STANDARD.encode(key);
        store
            .put(KEY_ACCOUNT, &value)
            .map_err(|_| CryptoError::SecretStore)?;
        Self::from_encoded(&value)
    }

    fn from_encoded(value: &str) -> Result<Self, CryptoError> {
        let key = STANDARD
            .decode(value)
            .map_err(|_| CryptoError::InvalidKey)?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| CryptoError::InvalidKey)?;
        Ok(Self(cipher))
    }

    pub fn encrypt(&self, value: &str) -> String {
        let nonce_bytes: [u8; NONCE_BYTES] = random();
        let nonce = Nonce::try_from(&nonce_bytes[..]).expect("12-byte nonce");
        let mut encrypted = nonce_bytes.to_vec();
        encrypted.extend(
            self.0
                .encrypt(&nonce, value.as_bytes())
                .expect("AES-GCM encryption failed"),
        );
        format!("v1:{}", STANDARD.encode(encrypted))
    }

    pub fn decrypt(&self, value: &str) -> Result<String, CryptoError> {
        let encoded = value
            .strip_prefix("v1:")
            .ok_or(CryptoError::InvalidCiphertext)?;
        let data = STANDARD
            .decode(encoded)
            .map_err(|_| CryptoError::InvalidCiphertext)?;
        if data.len() < NONCE_BYTES {
            return Err(CryptoError::InvalidCiphertext);
        }
        let (nonce, ciphertext) = data.split_at(NONCE_BYTES);
        let nonce = Nonce::try_from(nonce).map_err(|_| CryptoError::InvalidCiphertext)?;
        let plaintext = self
            .0
            .decrypt(&nonce, ciphertext)
            .map_err(|_| CryptoError::InvalidCiphertext)?;
        String::from_utf8(plaintext).map_err(|_| CryptoError::InvalidCiphertext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::InMemorySecretStore;

    #[test]
    fn cipher_round_trips_and_reuses_secret_store_key() {
        let store = InMemorySecretStore::default();
        let cipher = Cipher::from_secret_store(&store).unwrap();
        let encrypted = cipher.encrypt("private history");
        assert!(encrypted.starts_with("v1:"));
        assert_ne!(encrypted, cipher.encrypt("private history"));
        assert_eq!(cipher.decrypt(&encrypted).unwrap(), "private history");
        assert_eq!(
            Cipher::from_secret_store(&store)
                .unwrap()
                .decrypt(&encrypted)
                .unwrap(),
            "private history"
        );
    }

    #[test]
    fn load_never_creates_a_key_and_create_replaces_it() {
        let store = InMemorySecretStore::default();
        assert!(Cipher::load(&store).unwrap().is_none());
        assert_eq!(store.get(KEY_ACCOUNT), Err(SecretError::NotFound));

        let first = Cipher::create(&store).unwrap();
        let encrypted = first.encrypt("old");
        let loaded = Cipher::load(&store).unwrap().unwrap();
        assert_eq!(loaded.decrypt(&encrypted).unwrap(), "old");

        Cipher::create(&store).unwrap();
        let replaced = Cipher::load(&store).unwrap().unwrap();
        assert_eq!(
            replaced.decrypt(&encrypted),
            Err(CryptoError::InvalidCiphertext)
        );
    }

    #[test]
    fn wrong_key_fails_cleanly() {
        let first = Cipher::from_secret_store(&InMemorySecretStore::default()).unwrap();
        let second = Cipher::from_secret_store(&InMemorySecretStore::default()).unwrap();
        assert_eq!(
            second.decrypt(&first.encrypt("private history")),
            Err(CryptoError::InvalidCiphertext)
        );
    }
}
