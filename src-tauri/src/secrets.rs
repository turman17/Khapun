use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecretError {
    #[error("secret was not found in secure storage")]
    NotFound,
    #[error("could not access secure storage")]
    StorageUnavailable,
}

pub trait SecretStore {
    fn put(&self, key: &str, value: &str) -> Result<(), SecretError>;
    fn get(&self, key: &str) -> Result<String, SecretError>;
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

pub struct KeyringStore;

impl KeyringStore {
    fn entry(key: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new("khapun", key).map_err(|_| SecretError::StorageUnavailable)
    }
}

impl SecretStore for KeyringStore {
    fn put(&self, key: &str, value: &str) -> Result<(), SecretError> {
        Self::entry(key)?
            .set_password(value)
            .map_err(|_| SecretError::StorageUnavailable)
    }

    fn get(&self, key: &str) -> Result<String, SecretError> {
        Self::entry(key)?
            .get_password()
            .map_err(|error| match error {
                keyring::Error::NoEntry => SecretError::NotFound,
                _ => SecretError::StorageUnavailable,
            })
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        Self::entry(key)?
            .delete_credential()
            .map_err(|error| match error {
                keyring::Error::NoEntry => SecretError::NotFound,
                _ => SecretError::StorageUnavailable,
            })
    }
}

#[derive(Default)]
pub struct InMemorySecretStore {
    values: Mutex<HashMap<String, String>>,
}

#[cfg(test)]
impl InMemorySecretStore {
    /// How many items are stored.
    pub fn values_len(&self) -> usize {
        self.values.lock().map_or(0, |values| values.len())
    }
}

impl SecretStore for InMemorySecretStore {
    fn put(&self, key: &str, value: &str) -> Result<(), SecretError> {
        self.values
            .lock()
            .map_err(|_| SecretError::StorageUnavailable)?
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get(&self, key: &str) -> Result<String, SecretError> {
        self.values
            .lock()
            .map_err(|_| SecretError::StorageUnavailable)?
            .get(key)
            .cloned()
            .ok_or(SecretError::NotFound)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.values
            .lock()
            .map_err(|_| SecretError::StorageUnavailable)?
            .remove(key)
            .map(|_| ())
            .ok_or(SecretError::NotFound)
    }
}

pub fn secret_key(entry_id: i64) -> String {
    format!("entry-{entry_id}")
}

/// A keychain account for a secret stored before its row exists.
pub fn new_secret_key() -> String {
    format!("copy-{:032x}", rand::random::<u128>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_store_puts_gets_and_deletes_without_keychain() {
        let store = InMemorySecretStore::default();
        store.put("entry-7", "private text").unwrap();
        assert_eq!(store.get("entry-7").unwrap(), "private text");
        store.delete("entry-7").unwrap();
        assert_eq!(store.get("entry-7"), Err(SecretError::NotFound));
    }

    #[test]
    fn secret_key_uses_entry_id() {
        assert_eq!(secret_key(42), "entry-42");
    }
}
