//! What the OS has granted Khapun, for the Welcome and Settings pages:
//! Accessibility (macOS, to paste for you) and the keychain (secrets and the
//! history key). Polled by the UI every few seconds, so every check is cheap:
//! the keychain probe writes an item, so its result is cached for a minute.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::ipc::{PermissionKind, PermissionState, PermissionStatus};
use crate::paste;
use crate::secrets::SecretStore;

/// Keychain account used only to check that we can write and read an item.
const PROBE_KEY: &str = "probe";

/// How long a keychain probe result is reused.
const PROBE_TTL: Duration = Duration::from_secs(60);

type ProbeCache = Mutex<Option<(Instant, PermissionStatus)>>;

static KEYCHAIN_PROBE: ProbeCache = Mutex::new(None);

/// Set once the Accessibility prompt has been shown in this launch.
static ACCESSIBILITY_PROMPTED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "macos")]
const KEYCHAIN_NAME: &str = "macOS Keychain";
#[cfg(target_os = "windows")]
const KEYCHAIN_NAME: &str = "Windows Credential Manager";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const KEYCHAIN_NAME: &str = "Secret Service";

pub fn statuses(secrets: &dyn SecretStore) -> Vec<PermissionStatus> {
    vec![
        accessibility(),
        cached_keychain(&KEYCHAIN_PROBE, secrets, Instant::now()),
    ]
}

/// Bring up whatever the user has to change for `kind`.
pub fn open(kind: PermissionKind) {
    match kind {
        PermissionKind::Accessibility => {
            // The system dialog adds Khapun to the list; the pane lets the user tick it.
            prompt_accessibility();
            paste::open_accessibility_settings();
        }
        // The keychain asks by itself when the history key is stored
        // (`commands::open_permission`).
        PermissionKind::Keychain => {}
    }
}

/// Ask macOS to show its "allow Khapun to control this computer" dialog, the
/// first time per launch. Elsewhere there is nothing to ask for.
pub fn prompt_accessibility_once() {
    if first_time(&ACCESSIBILITY_PROMPTED) {
        prompt_accessibility();
    }
}

/// True on the first call for `flag`, false afterwards.
fn first_time(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

#[cfg(target_os = "macos")]
pub(crate) fn prompt_accessibility() {
    use std::ffi::c_void;

    use objc2_foundation::{NSDictionary, NSNumber, NSString};

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        static kAXTrustedCheckOptionPrompt: *const NSString;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    }
    // SAFETY: the key is a constant CFString from ApplicationServices
    // (toll-free bridged to NSString); NSDictionary is bridged to the
    // CFDictionary the call expects and outlives it.
    unsafe {
        let key = &*kAXTrustedCheckOptionPrompt;
        let yes = NSNumber::numberWithBool(true);
        let options = NSDictionary::from_slices(&[key], &[&*yes]);
        AXIsProcessTrustedWithOptions(objc2::rc::Retained::as_ptr(&options).cast());
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn prompt_accessibility() {}

/// Argv for `/usr/bin/tccutil reset Accessibility <bundle_id>`: pure, so
/// `commands::reset_accessibility` is covered without actually running
/// tccutil.
pub(crate) fn tccutil_reset_args(bundle_id: &str) -> Vec<String> {
    vec!["reset".into(), "Accessibility".into(), bundle_id.into()]
}

/// Drop the cached keychain probe so the next poll shows a fresh answer.
pub fn forget_keychain_probe() {
    *KEYCHAIN_PROBE.lock().unwrap_or_else(|e| e.into_inner()) = None;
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

/// The last probe result if it is younger than [`PROBE_TTL`], else a new probe.
fn cached_keychain(
    cache: &ProbeCache,
    secrets: &dyn SecretStore,
    now: Instant,
) -> PermissionStatus {
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, status)) = cache.as_ref() {
        if now.duration_since(*at) < PROBE_TTL {
            return status.clone();
        }
    }
    let status = keychain(secrets);
    *cache = Some((now, status.clone()));
    status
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

    /// Counts writes so the test can see when the keychain was probed.
    #[derive(Default)]
    struct CountingStore {
        inner: InMemorySecretStore,
        puts: std::sync::atomic::AtomicUsize,
    }

    impl SecretStore for CountingStore {
        fn put(&self, key: &str, value: &str) -> Result<(), SecretError> {
            self.puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.put(key, value)
        }
        fn get(&self, key: &str) -> Result<String, SecretError> {
            self.inner.get(key)
        }
        fn delete(&self, key: &str) -> Result<(), SecretError> {
            self.inner.delete(key)
        }
    }

    #[test]
    fn keychain_probe_is_reused_for_a_minute() {
        let cache = ProbeCache::default();
        let secrets = CountingStore::default();
        let start = Instant::now();
        let puts = || secrets.puts.load(std::sync::atomic::Ordering::SeqCst);

        cached_keychain(&cache, &secrets, start);
        cached_keychain(&cache, &secrets, start + Duration::from_secs(2));
        cached_keychain(&cache, &secrets, start + Duration::from_secs(59));
        assert_eq!(puts(), 1);

        let s = cached_keychain(&cache, &secrets, start + PROBE_TTL);
        assert_eq!(puts(), 2);
        assert_eq!(s.state, PermissionState::Granted);
    }

    #[test]
    fn accessibility_prompt_is_asked_once() {
        let flag = AtomicBool::new(false);
        assert!(first_time(&flag));
        assert!(!first_time(&flag));
        assert!(!first_time(&flag));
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
    fn tccutil_reset_args_uses_the_bundle_identifier() {
        assert_eq!(
            tccutil_reset_args("dev.turman17.khapun"),
            vec!["reset", "Accessibility", "dev.turman17.khapun"]
        );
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
