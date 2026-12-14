//! What the OS has granted Khapun, for the Welcome and Settings pages:
//! Accessibility (macOS, to paste for you) and the keychain (secrets and the
//! history key). Polled by the UI every few seconds, so every check is cheap.

use crate::ipc::{PermissionKind, PermissionState, PermissionStatus};
use crate::paste;
use crate::secrets::SecretStore;

/// Keychain account used only to check that we can write and read an item.
const PROBE_KEY: &str = "probe";

#[cfg(target_os = "macos")]
const KEYCHAIN_NAME: &str = "macOS Keychain";
#[cfg(target_os = "windows")]
const KEYCHAIN_NAME: &str = "Windows Credential Manager";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const KEYCHAIN_NAME: &str = "Secret Service";

pub fn statuses(secrets: &dyn SecretStore) -> Vec<PermissionStatus> {
    vec![accessibility(), keychain(secrets)]
}

/// Bring up whatever the user has to change for `kind`.
pub fn open(kind: PermissionKind) {
    match kind {
        PermissionKind::Accessibility => paste::open_accessibility_settings(),
        // The keychain asks by itself when an item is first stored.
        PermissionKind::Keychain => {}
    }
}

fn status(kind: PermissionKind, state: PermissionState, detail: &str) -> PermissionStatus {
    PermissionStatus {
        kind,
        state,
        detail: detail.into(),
    }
}

fn accessibility() -> PermissionStatus {
    #[cfg(target_os = "macos")]
    {
        accessibility_mac(paste::can_synthesize())
    }
    #[cfg(target_os = "linux")]
    {
        accessibility_linux(std::env::var_os("WAYLAND_DISPLAY").is_some())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        status(
            PermissionKind::Accessibility,
            PermissionState::NotNeeded,
            "Nothing to grant.",
        )
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn accessibility_mac(trusted: bool) -> PermissionStatus {
    if trusted {
        status(
            PermissionKind::Accessibility,
            PermissionState::Granted,
            "Khapun can paste into the app you were using.",
        )
    } else {
        status(
            PermissionKind::Accessibility,
            PermissionState::NotGranted,
            "Needed to paste for you. Without it Khapun copies the text and you press ⌘V.",
        )
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn accessibility_linux(wayland: bool) -> PermissionStatus {
    let detail = if wayland {
        "Wayland does not let apps type for you: Khapun copies the text and you press Ctrl+V."
    } else {
        "Nothing to grant."
    };
    status(
        PermissionKind::Accessibility,
        PermissionState::NotNeeded,
        detail,
    )
}

/// Granted when a dummy item can be written, read back and removed.
fn keychain(secrets: &dyn SecretStore) -> PermissionStatus {
    let works = secrets
        .put(PROBE_KEY, PROBE_KEY)
        .and_then(|()| secrets.get(PROBE_KEY))
        .is_ok_and(|value| value == PROBE_KEY);
    let _ = secrets.delete(PROBE_KEY);
    if works {
        status(
            PermissionKind::Keychain,
            PermissionState::Granted,
            &format!("Secrets and the history key are kept in {KEYCHAIN_NAME}."),
        )
    } else {
        status(
            PermissionKind::Keychain,
            PermissionState::NotGranted,
            &format!("Khapun cannot use {KEYCHAIN_NAME}, so secrets and encryption are off."),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{InMemorySecretStore, SecretError};

    struct LockedKeychain;

    impl SecretStore for LockedKeychain {
        fn put(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Err(SecretError::StorageUnavailable)
        }
        fn get(&self, _: &str) -> Result<String, SecretError> {
            Err(SecretError::StorageUnavailable)
        }
        fn delete(&self, _: &str) -> Result<(), SecretError> {
            Err(SecretError::StorageUnavailable)
        }
    }

    #[test]
    fn keychain_probe_reports_granted_and_cleans_up() {
        let secrets = InMemorySecretStore::default();
        let s = keychain(&secrets);
        assert_eq!(s.kind, PermissionKind::Keychain);
        assert_eq!(s.state, PermissionState::Granted);
        assert_eq!(secrets.get(PROBE_KEY), Err(SecretError::NotFound));
    }

    #[test]
    fn keychain_probe_reports_not_granted_when_refused() {
        assert_eq!(keychain(&LockedKeychain).state, PermissionState::NotGranted);
    }

    #[test]
    fn accessibility_states_per_platform() {
        assert_eq!(accessibility_mac(true).state, PermissionState::Granted);
        let denied = accessibility_mac(false);
        assert_eq!(denied.state, PermissionState::NotGranted);
        assert!(denied.detail.contains("copies"));
        assert_eq!(accessibility_linux(false).state, PermissionState::NotNeeded);
        assert!(accessibility_linux(true).detail.contains("Wayland"));
    }

    #[test]
    fn statuses_lists_accessibility_then_keychain() {
        let kinds: Vec<_> = statuses(&InMemorySecretStore::default())
            .iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(
            kinds,
            [PermissionKind::Accessibility, PermissionKind::Keychain]
        );
    }
}
