//! Self-update from GitHub Releases through `tauri-plugin-updater`: a check
//! 10 s after launch and every 6 hours while `auto_update` is on, manual
//! checks, and download + install + relaunch on request.
//!
//! The state machine (`UpdateState` transitions) is plain functions over the
//! state, tested with a fake [`Checker`]; the network side lives in
//! [`PluginChecker`] and [`install`]. Network work runs on its own thread so
//! commands return at once; every change is emitted as `update-state` and
//! mirrored in the tray.

use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};
use time::format_description::well_known::Rfc3339;

use crate::commands::AppState;
use crate::ipc::{UpdateState, UpdateStatus, UPDATE_STATE};
use crate::tray;

/// First automatic check after launch, so startup stays quiet.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(10);
/// Between automatic checks.
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// A release newer than the running build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: Option<String>,
    /// RFC 3339.
    pub date: Option<String>,
}

/// Asks the update endpoint whether a newer release exists.
pub trait Checker {
    /// `Ok(None)` when the running build is the newest.
    fn check(&self) -> Result<Option<Release>, String>;
}

/// Start a check unless one is running, an install is under way, or this
/// build cannot update. Returns whether the check should go ahead.
pub fn begin_check(state: &mut UpdateState) -> bool {
    match state.status {
        UpdateStatus::Checking
        | UpdateStatus::Downloading
        | UpdateStatus::Ready
        | UpdateStatus::Unavailable => false,
        UpdateStatus::Idle
        | UpdateStatus::Available
        | UpdateStatus::UpToDate
        | UpdateStatus::Error => {
            state.status = UpdateStatus::Checking;
            state.error = None;
            state.progress = None;
            true
        }
    }
}

/// Record a finished check.
pub fn finish_check(state: &mut UpdateState, result: Result<Option<Release>, String>) {
    *state = match result {
        Ok(Some(release)) => UpdateState {
            status: UpdateStatus::Available,
            version: Some(release.version),
            notes: release.notes,
            date: release.date,
            ..UpdateState::default()
        },
        Ok(None) => UpdateState {
            status: UpdateStatus::UpToDate,
            ..UpdateState::default()
        },
        Err(error) => UpdateState {
            status: UpdateStatus::Error,
            error: Some(error),
            ..UpdateState::default()
        },
    };
}

/// Start downloading the available update. An install that failed can be
/// retried while the version is still known.
pub fn begin_install(state: &mut UpdateState) -> bool {
    let retry = state.status == UpdateStatus::Error && state.version.is_some();
    if state.status != UpdateStatus::Available && !retry {
        return false;
    }
    state.status = UpdateStatus::Downloading;
    state.progress = Some(0);
    state.error = None;
    true
}

/// Add `chunk` bytes to the download. Returns whether the shown percentage
/// changed (so the UI is not flooded with one event per chunk).
pub fn add_progress(
    state: &mut UpdateState,
    downloaded: &mut u64,
    chunk: u64,
    total: Option<u64>,
) -> bool {
    *downloaded += chunk;
    let pct = match total {
        Some(total) if total > 0 => (*downloaded * 100 / total).min(100) as u8,
        _ => return false,
    };
    if state.progress == Some(pct) {
        return false;
    }
    state.progress = Some(pct);
    true
}

/// The install failed: say why, keep the version so it can be retried.
pub fn fail_install(state: &mut UpdateState, error: String) {
    state.status = UpdateStatus::Error;
    state.progress = None;
    state.error = Some(error);
}

fn lock(state: &Mutex<UpdateState>) -> MutexGuard<'_, UpdateState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Managed updater state: what the UI sees, plus the plugin's handle on the
/// announced update (needed to download it).
pub struct Updates {
    state: Mutex<UpdateState>,
    pending: Mutex<Option<Update>>,
}

impl Updates {
    pub fn new(available: bool) -> Self {
        let status = if available {
            UpdateStatus::Idle
        } else {
            UpdateStatus::Unavailable
        };
        Self {
            state: Mutex::new(UpdateState {
                status,
                ..UpdateState::default()
            }),
            pending: Mutex::new(None),
        }
    }

    pub fn state(&self) -> UpdateState {
        lock(&self.state).clone()
    }
}

/// Whether this build has an update public key and endpoint. Builds without
/// them (a local build with the updater config removed) report `Unavailable`.
pub fn configured(app: &AppHandle) -> bool {
    let Some(config) = app.config().plugins.0.get("updater") else {
        return false;
    };
    let pubkey = config.get("pubkey").and_then(|v| v.as_str()).unwrap_or("");
    let endpoints = config
        .get("endpoints")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    !pubkey.trim().is_empty() && endpoints
}

/// Send the state to every window and to the tray's "Update to X…" item.
fn emit(app: &AppHandle, state: &UpdateState) {
    let _ = app.emit(UPDATE_STATE, state);
    let version = match state.status {
        UpdateStatus::Available => state.version.as_deref(),
        _ => None,
    };
    tray::set_update(app, version);
}

/// The real checker: the plugin's `check` against the configured endpoint.
/// Keeps the plugin's `Update` for [`install`].
struct PluginChecker<'a> {
    app: &'a AppHandle,
    pending: &'a Mutex<Option<Update>>,
}

impl Checker for PluginChecker<'_> {
    fn check(&self) -> Result<Option<Release>, String> {
        let updater = self
            .app
            .updater()
            .map_err(|e| format!("updater not set up: {e}"))?;
        let found = tauri::async_runtime::block_on(updater.check())
            .map_err(|e| format!("could not check: {e}"))?;
        let release = found.as_ref().map(|update| Release {
            version: update.version.clone(),
            notes: update.body.clone().filter(|b| !b.trim().is_empty()),
            date: update.date.and_then(|d| d.format(&Rfc3339).ok()),
        });
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = found;
        Ok(release)
    }
}

/// Check now, on a background thread. Returns the state right after the
/// check started (or the unchanged state when it could not start).
pub fn check(app: &AppHandle) -> UpdateState {
    let updates = app.state::<Updates>();
    let (started, current) = {
        let mut s = lock(&updates.state);
        (begin_check(&mut s), s.clone())
    };
    if !started {
        return current;
    }
    emit(app, &current);
    let handle = app.clone();
    spawn("khapun-update-check", move || {
        let updates = handle.state::<Updates>();
        let checker = PluginChecker {
            app: &handle,
            pending: &updates.pending,
        };
        let result = checker.check();
        let next = {
            let mut s = lock(&updates.state);
            finish_check(&mut s, result);
            s.clone()
        };
        emit(&handle, &next);
    });
    current
}

/// Why this install cannot replace itself, if it cannot: Linux `.deb`
/// installs are updated by downloading the new package.
#[cfg(target_os = "linux")]
fn install_blocker(app: &AppHandle) -> Option<String> {
    if app.env().appimage.is_none() {
        return Some(
            "Installed from a package: download the new version from \
             github.com/turman17/Khapun/releases"
                .into(),
        );
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn install_blocker(_app: &AppHandle) -> Option<String> {
    None
}

/// Download the available update with progress, install it and relaunch.
pub fn install(app: &AppHandle) -> Result<(), String> {
    let updates = app.state::<Updates>();
    let update = updates
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or("no update to install; check for updates first")?;
    {
        let mut s = lock(&updates.state);
        if let Some(reason) = install_blocker(app) {
            fail_install(&mut s, reason.clone());
            let next = s.clone();
            drop(s);
            emit(app, &next);
            return Err(reason);
        }
        if !begin_install(&mut s) {
            return Err("an update is already being installed".into());
        }
        let next = s.clone();
        drop(s);
        emit(app, &next);
    }
    let handle = app.clone();
    spawn("khapun-update-install", move || {
        let updates = handle.state::<Updates>();
        let mut downloaded = 0u64;
        let bytes = tauri::async_runtime::block_on(update.download(
            |chunk, total| {
                let mut s = lock(&updates.state);
                if add_progress(&mut s, &mut downloaded, chunk as u64, total) {
                    let next = s.clone();
                    drop(s);
                    emit(&handle, &next);
                }
            },
            || {},
        ));
        let installed = bytes
            .map_err(|e| format!("download failed: {e}"))
            .and_then(|bytes| {
                let ready = {
                    let mut s = lock(&updates.state);
                    s.status = UpdateStatus::Ready;
                    s.progress = Some(100);
                    s.clone()
                };
                emit(&handle, &ready);
                // On Windows the installer takes over and exits Khapun here.
                update
                    .install(bytes)
                    .map_err(|e| format!("install failed: {e}"))
            });
        match installed {
            Ok(()) => handle.request_restart(),
            Err(err) => {
                eprintln!("khapun: update not installed: {err}");
                let mut s = lock(&updates.state);
                fail_install(&mut s, err);
                let next = s.clone();
                drop(s);
                emit(&handle, &next);
            }
        }
    });
    Ok(())
}

/// Check after [`FIRST_CHECK_DELAY`], then every [`CHECK_INTERVAL`], while
/// `auto_update` is on (read each time, so the Settings switch takes effect
/// at the next tick).
pub fn start_schedule(app: &AppHandle) {
    if app.state::<Updates>().state().status == UpdateStatus::Unavailable {
        return;
    }
    let app = app.clone();
    spawn("khapun-update-schedule", move || {
        thread::sleep(FIRST_CHECK_DELAY);
        loop {
            if app.state::<AppState>().settings().auto_update {
                check(&app);
            }
            thread::sleep(CHECK_INTERVAL);
        }
    });
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(err) = thread::Builder::new().name(name.into()).spawn(f) {
        eprintln!("khapun: {name} thread not started: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Answers with a fixed result and counts calls; no network.
    struct FakeChecker {
        result: Result<Option<Release>, String>,
        calls: Cell<u32>,
    }

    impl FakeChecker {
        fn new(result: Result<Option<Release>, String>) -> Self {
            Self {
                result,
                calls: Cell::new(0),
            }
        }
    }

    impl Checker for FakeChecker {
        fn check(&self) -> Result<Option<Release>, String> {
            self.calls.set(self.calls.get() + 1);
            self.result.clone()
        }
    }

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            notes: Some("Fixes".into()),
            date: Some("2026-12-15T10:00:00Z".into()),
        }
    }

    fn with_status(status: UpdateStatus) -> Mutex<UpdateState> {
        Mutex::new(UpdateState {
            status,
            ..UpdateState::default()
        })
    }

    /// What `check` does, minus the thread: begin, ask, finish. Returns
    /// whether it ran and the statuses it would have emitted.
    fn statuses(state: &Mutex<UpdateState>, checker: &dyn Checker) -> (bool, Vec<UpdateStatus>) {
        let mut s = state.lock().unwrap();
        if !begin_check(&mut s) {
            return (false, Vec::new());
        }
        let checking = s.status;
        finish_check(&mut s, checker.check());
        (true, vec![checking, s.status])
    }

    #[test]
    fn check_finds_a_newer_version() {
        let state = with_status(UpdateStatus::Idle);
        let checker = FakeChecker::new(Ok(Some(release("0.1.3"))));
        let (ran, seen) = statuses(&state, &checker);
        assert!(ran);
        assert_eq!(seen, [UpdateStatus::Checking, UpdateStatus::Available]);
        let s = state.into_inner().unwrap();
        assert_eq!(s.version.as_deref(), Some("0.1.3"));
        assert_eq!(s.notes.as_deref(), Some("Fixes"));
        assert_eq!(s.date.as_deref(), Some("2026-12-15T10:00:00Z"));
    }

    #[test]
    fn check_reports_up_to_date_and_clears_an_old_version() {
        let state = Mutex::new(UpdateState {
            status: UpdateStatus::Available,
            version: Some("0.1.3".into()),
            ..UpdateState::default()
        });
        let (ran, seen) = statuses(&state, &FakeChecker::new(Ok(None)));
        assert!(ran);
        assert_eq!(seen, [UpdateStatus::Checking, UpdateStatus::UpToDate]);
        assert_eq!(state.into_inner().unwrap().version, None);
    }

    #[test]
    fn check_failure_is_an_error_with_the_reason() {
        let state = with_status(UpdateStatus::UpToDate);
        let checker = FakeChecker::new(Err("could not check: offline".into()));
        let (_, seen) = statuses(&state, &checker);
        assert_eq!(seen, [UpdateStatus::Checking, UpdateStatus::Error]);
        let s = state.into_inner().unwrap();
        assert_eq!(s.error.as_deref(), Some("could not check: offline"));
        // The next check clears the error.
        let state = Mutex::new(s);
        let (ran, _) = statuses(&state, &FakeChecker::new(Ok(None)));
        assert!(ran);
        assert_eq!(state.into_inner().unwrap().error, None);
    }

    #[test]
    fn no_check_while_busy_or_unavailable() {
        for status in [
            UpdateStatus::Checking,
            UpdateStatus::Downloading,
            UpdateStatus::Ready,
            UpdateStatus::Unavailable,
        ] {
            let state = with_status(status);
            let checker = FakeChecker::new(Ok(Some(release("9.9.9"))));
            let (ran, seen) = statuses(&state, &checker);
            assert!(!ran, "{status:?}");
            assert!(seen.is_empty());
            assert_eq!(checker.calls.get(), 0);
            assert_eq!(state.into_inner().unwrap().status, status);
        }
    }

    #[test]
    fn install_starts_only_from_available_or_a_failed_install() {
        let mut s = UpdateState {
            status: UpdateStatus::Available,
            version: Some("0.1.3".into()),
            ..UpdateState::default()
        };
        assert!(begin_install(&mut s));
        assert_eq!(s.status, UpdateStatus::Downloading);
        assert_eq!(s.progress, Some(0));
        // Already downloading.
        assert!(!begin_install(&mut s));

        fail_install(&mut s, "download failed: reset".into());
        assert_eq!(s.status, UpdateStatus::Error);
        assert_eq!(s.version.as_deref(), Some("0.1.3"));
        assert_eq!(s.progress, None);
        assert!(begin_install(&mut s), "retry after a failed install");

        for status in [
            UpdateStatus::Idle,
            UpdateStatus::UpToDate,
            UpdateStatus::Unavailable,
        ] {
            assert!(!begin_install(&mut UpdateState {
                status,
                ..UpdateState::default()
            }));
        }
        // A failed check has no version to install.
        assert!(!begin_install(&mut UpdateState {
            status: UpdateStatus::Error,
            ..UpdateState::default()
        }));
    }

    #[test]
    fn progress_reports_whole_percent_changes_only() {
        let mut s = UpdateState {
            status: UpdateStatus::Downloading,
            progress: Some(0),
            ..UpdateState::default()
        };
        let mut downloaded = 0;
        assert!(!add_progress(&mut s, &mut downloaded, 5, Some(1000)));
        assert!(add_progress(&mut s, &mut downloaded, 5, Some(1000)));
        assert_eq!(s.progress, Some(1));
        assert!(!add_progress(&mut s, &mut downloaded, 1, Some(1000)));
        assert!(add_progress(&mut s, &mut downloaded, 989, Some(1000)));
        assert_eq!(s.progress, Some(100));
        // Unknown length: no percentage.
        let mut downloaded = 0;
        assert!(!add_progress(&mut s, &mut downloaded, 10, None));
    }

    #[test]
    fn new_state_is_idle_or_unavailable() {
        assert_eq!(Updates::new(true).state().status, UpdateStatus::Idle);
        assert_eq!(
            Updates::new(false).state().status,
            UpdateStatus::Unavailable
        );
    }
}
