//! Keystore-backed secret entries behind a testable backend trait.
//!
//! `keyring` and `android-keyring` are only linked on Android, and `keyring`
//! falls back to an in-memory mock on Android when no credential builder was
//! installed. Callers therefore only touch secrets through [`SecretStore`], and
//! the Android backend refuses to run until `init_keyring` confirmed that the
//! real Android builder is installed.

use std::fmt;
use std::sync::atomic::AtomicBool;
#[cfg(any(test, target_os = "android"))]
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

pub(crate) const DEVICE_KEY_ENTRY: &str = "device-key";
pub(crate) const SESSION_TOKEN_ENTRY: &str = "session-token";

/// Set by `init_keyring` after `android_keyring` accepted the builder.
pub(crate) static KEYRING_READY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SecretError {
    /// The entry is not present in the secure store.
    Missing,
    /// Stored bytes or ciphertext cannot be decoded/decrypted.
    Corrupted,
    /// The secure store itself failed or is unavailable.
    Unavailable(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("secret entry is missing"),
            Self::Corrupted => f.write_str("secret entry is corrupted"),
            Self::Unavailable(reason) => write!(f, "secure storage unavailable: {reason}"),
        }
    }
}

impl std::error::Error for SecretError {}

pub(crate) trait SecretStore: Send + Sync {
    /// `Ok(None)` means the entry does not exist; an unreadable entry is `Err`.
    fn get(&self, entry: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, entry: &str, value: &str) -> Result<(), SecretError>;
    fn delete(&self, entry: &str) -> Result<(), SecretError>;
}

/// The process-wide default backend (real Android Keystore on device, private
/// file fallback backend on host builds).
pub(crate) fn default_secret_store() -> Arc<dyn SecretStore> {
    static DEFAULT: OnceLock<Arc<dyn SecretStore>> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| {
        #[cfg(target_os = "android")]
        {
            Arc::new(AndroidSecretStore) as Arc<dyn SecretStore>
        }
        #[cfg(not(target_os = "android"))]
        {
            Arc::new(NoKeystoreSecretStore) as Arc<dyn SecretStore>
        }
    }))
}

/// Backend used on hosts and whenever Keystore is deliberately not injected:
/// `get` reports no entry and `set` fails so callers use private app files.
#[allow(dead_code)]
pub(crate) struct NoKeystoreSecretStore;

impl SecretStore for NoKeystoreSecretStore {
    fn get(&self, _entry: &str) -> Result<Option<String>, SecretError> {
        Ok(None)
    }

    fn set(&self, _entry: &str, _value: &str) -> Result<(), SecretError> {
        Err(SecretError::Unavailable(
            "keystore backend inactive".to_owned(),
        ))
    }

    fn delete(&self, _entry: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

#[cfg(target_os = "android")]
pub(crate) struct AndroidSecretStore;

#[cfg(target_os = "android")]
fn keyring_entry(entry: &str) -> Result<keyring::Entry, SecretError> {
    if !KEYRING_READY.load(Ordering::Relaxed) {
        return Err(SecretError::Unavailable(
            "Android keyring credential builder is not installed".to_owned(),
        ));
    }
    keyring::Entry::new(env!("ANDROID_PACKAGE"), entry)
        .map_err(|error| SecretError::Unavailable(error.to_string()))
}

#[cfg(target_os = "android")]
fn map_keyring_error(error: keyring::Error) -> SecretError {
    match error {
        keyring::Error::NoEntry => SecretError::Missing,
        keyring::Error::BadEncoding(_) => SecretError::Corrupted,
        other => SecretError::Unavailable(other.to_string()),
    }
}

#[cfg(target_os = "android")]
impl SecretStore for AndroidSecretStore {
    fn get(&self, entry: &str) -> Result<Option<String>, SecretError> {
        match keyring_entry(entry)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(keyring::Error::BadEncoding(_)) => Err(SecretError::Corrupted),
            Err(error) => Err(SecretError::Unavailable(error.to_string())),
        }
    }

    fn set(&self, entry: &str, value: &str) -> Result<(), SecretError> {
        keyring_entry(entry)?
            .set_password(value)
            .map_err(map_keyring_error)
    }

    fn delete(&self, entry: &str) -> Result<(), SecretError> {
        match keyring_entry(entry)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(map_keyring_error(error)),
        }
    }
}

/// Deterministic in-memory secure store for tests: simulates Keystore entries,
/// lost keys, decryption failures and write failures without JNI.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeSecretStore {
    values: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    pub(crate) fail_get: AtomicBool,
    pub(crate) fail_set: AtomicBool,
    pub(crate) fail_delete: AtomicBool,
}

#[cfg(test)]
impl FakeSecretStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Seed a value directly (e.g. an entry surviving in SharedPreferences).
    pub(crate) fn insert(&self, entry: &str, value: &str) {
        self.values
            .lock()
            .unwrap()
            .insert(entry.to_owned(), value.to_owned());
    }

    pub(crate) fn peek(&self, entry: &str) -> Option<String> {
        self.values.lock().unwrap().get(entry).cloned()
    }

    /// Remove an entry (simulating a lost or wiped Keystore entry).
    pub(crate) fn remove(&self, entry: &str) {
        self.values.lock().unwrap().remove(entry);
    }
}

#[cfg(test)]
impl SecretStore for FakeSecretStore {
    fn get(&self, entry: &str) -> Result<Option<String>, SecretError> {
        if self.fail_get.load(Ordering::Relaxed) {
            return Err(SecretError::Unavailable("injected read failure".to_owned()));
        }
        Ok(self.values.lock().unwrap().get(entry).cloned())
    }

    fn set(&self, entry: &str, value: &str) -> Result<(), SecretError> {
        if self.fail_set.load(Ordering::Relaxed) {
            return Err(SecretError::Unavailable(
                "injected write failure".to_owned(),
            ));
        }
        self.values
            .lock()
            .unwrap()
            .insert(entry.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, entry: &str) -> Result<(), SecretError> {
        if self.fail_delete.load(Ordering::Relaxed) {
            return Err(SecretError::Unavailable(
                "injected delete failure".to_owned(),
            ));
        }
        self.values.lock().unwrap().remove(entry);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_store_models_missing_read_and_write_failures() {
        let store = FakeSecretStore::new();
        assert_eq!(store.get(DEVICE_KEY_ENTRY).unwrap(), None);
        assert_eq!(store.set(DEVICE_KEY_ENTRY, "seed"), Ok(()));
        assert_eq!(
            store.get(DEVICE_KEY_ENTRY).unwrap().as_deref(),
            Some("seed")
        );
        store.fail_get.store(true, Ordering::Relaxed);
        assert!(store.get(DEVICE_KEY_ENTRY).is_err());
        store.fail_get.store(false, Ordering::Relaxed);
        store.fail_set.store(true, Ordering::Relaxed);
        assert!(store.set(DEVICE_KEY_ENTRY, "other").is_err());
        store.fail_set.store(false, Ordering::Relaxed);
        store.remove(DEVICE_KEY_ENTRY);
        assert_eq!(store.peek(DEVICE_KEY_ENTRY), None);
        store.delete(SESSION_TOKEN_ENTRY).unwrap();
    }
}
