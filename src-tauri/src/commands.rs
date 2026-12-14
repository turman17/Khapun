//! `#[tauri::command]` handlers: the IPC surface listed in `ipc.rs`.
//! Each one locks the store, does one thing, and tells every window to
//! re-query when the list changed. Errors become user-explainable strings here.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, MutexGuard, RwLock};

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;

use crate::crypto::Cipher;
use crate::ipc::{
    Entry, ListQuery, MoveDirection, PasteOutcome, PermissionKind, PermissionStatus, SecurityStats,
    Separator, Settings, WindowLabel, HISTORY_CHANGED,
};
use crate::paste::{self, ArboardClipboard, Clipboard, EnigoKeystrokes, Keystrokes, PasteError};
use crate::secrets::{secret_key, SecretError, SecretStore};
use crate::store::{Store, StoreError};
use crate::watcher::{NewText, WatcherConfig, WatcherFlags};
use crate::{
    hotkeys, permissions, settings, show_window, tray, FAVORITES_WINDOW, HISTORY_WINDOW,
    SETTINGS_WINDOW, WELCOME_WINDOW,
};

/// Managed app state shared by commands, the tray and the watcher thread.
pub struct AppState {
    pub store: Mutex<Store>,
    pub secrets: Box<dyn SecretStore + Send + Sync>,
    pub flags: Arc<WatcherFlags>,
    pub settings: RwLock<Settings>,
    /// Where `settings.json` lives (the app data dir).
    pub data_dir: PathBuf,
}

impl AppState {
    pub fn store(&self) -> Result<MutexGuard<'_, Store>, String> {
        self.store
            .lock()
            .map_err(|_| "history database is unavailable; restart Khapun".to_string())
    }

    /// A copy of the current settings (a poisoned lock still holds valid data).
    pub fn settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Persist `next`, then make it the current settings.
    fn save_settings(&self, next: Settings) -> Result<(), String> {
        settings::save(&self.data_dir, &next).map_err(|err| err.to_string())?;
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }
}

/// Tell every window that the history or favorites changed.
pub fn notify_changed(app: &AppHandle) {
    let _ = app.emit(HISTORY_CHANGED, ());
}

fn to_ipc(err: StoreError) -> String {
    err.to_string()
}

fn secret_to_ipc(err: SecretError) -> String {
    err.to_string()
}

/// The text an entry stands for: its content, or the keychain value for secrets.
fn entry_text(store: &Store, secrets: &dyn SecretStore, id: i64) -> Result<String, String> {
    let entry = store.get(id).map_err(to_ipc)?;
    if !entry.is_secret {
        return Ok(entry.content);
    }
    let key = store
        .keychain_ref(id)
        .map_err(to_ipc)?
        .unwrap_or_else(|| secret_key(id));
    secrets.get(&key).map_err(secret_to_ipc)
}

/// The entries' texts (secrets resolved) joined in the given order.
fn joined_text(
    store: &Store,
    secrets: &dyn SecretStore,
    ids: &[i64],
    separator: Separator,
) -> Result<String, String> {
    let texts = ids
        .iter()
        .map(|&id| entry_text(store, secrets, id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(paste::join(&texts, separator))
}

/// Write our own text to the clipboard without the watcher recording it.
fn copy_text(
    text: &str,
    clipboard: &mut dyn Clipboard,
    flags: &WatcherFlags,
) -> Result<(), String> {
    flags.expect_own_write(text);
    clipboard.set_text(text).map_err(|err| {
        // Nothing reached the clipboard, so there is nothing to skip.
        flags.clear_own_write();
        err.to_string()
    })
}

/// Move the content into the keychain, then blank it in the database.
fn make_secret(store: &mut Store, secrets: &dyn SecretStore, id: i64) -> Result<Entry, String> {
    let entry = store.get(id).map_err(to_ipc)?;
    if entry.is_secret {
        return Ok(entry);
    }
    let key = secret_key(id);
    secrets.put(&key, &entry.content).map_err(secret_to_ipc)?;
    store.set_secret_ref(id, Some(key.clone())).map_err(|err| {
        let _ = secrets.delete(&key);
        to_ipc(err)
    })
}

/// Restore the content from the keychain into the database, then drop the keychain item.
fn make_plain(store: &mut Store, secrets: &dyn SecretStore, id: i64) -> Result<Entry, String> {
    let entry = store.get(id).map_err(to_ipc)?;
    if !entry.is_secret {
        return Ok(entry);
    }
    let key = store
        .keychain_ref(id)
        .map_err(to_ipc)?
        .unwrap_or_else(|| secret_key(id));
    let content = secrets.get(&key).map_err(secret_to_ipc)?;
    let entry = store.restore_plain(id, &content).map_err(to_ipc)?;
    // The entry is plain now; a leftover keychain item is harmless.
    let _ = secrets.delete(&key);
    Ok(entry)
}

/// Delete a secret's keychain item, then the row. The row goes even when the
/// keychain refuses, so the UI never shows an entry the user removed.
fn delete_with_secret(store: &mut Store, secrets: &dyn SecretStore, id: i64) -> Result<(), String> {
    if let Some(key) = store.keychain_ref(id).map_err(to_ipc)? {
        let _ = secrets.delete(&key);
    }
    store.delete(id).map_err(to_ipc)
}

/// Sends the paste shortcut from the main thread: macOS keyboard-layout
/// lookups used by enigo must not run on a worker thread.
struct MainThreadKeystrokes(AppHandle);

impl Keystrokes for MainThreadKeystrokes {
    fn paste_shortcut(&mut self) -> Result<(), PasteError> {
        let (tx, rx) = mpsc::channel();
        self.0
            .run_on_main_thread(move || {
                let _ = tx.send(EnigoKeystrokes.paste_shortcut());
            })
            .map_err(|_| PasteError::Keystrokes)?;
        rx.recv().map_err(|_| PasteError::Keystrokes)?
    }
}

/// Delete every non-favorite entry (and the keychain items of secret ones).
fn clear_non_favorites(store: &mut Store, secrets: &dyn SecretStore) -> Result<(), String> {
    let all = ListQuery {
        filter: String::new(),
        favorites_only: false,
    };
    for entry in store.list(&all).map_err(to_ipc)? {
        if !entry.is_favorite && entry.is_secret {
            delete_with_secret(store, secrets, entry.id)?;
        }
    }
    store.evict(0).map_err(to_ipc)?;
    Ok(())
}

/// Store a new clipboard copy, move it to the keychain when the watcher says
/// so (an ignored app with "record as secret"), and trim History to `cap`.
/// If the keychain refuses, a newly created row is dropped rather than kept
/// in plain text.
pub fn record_copy(
    store: &mut Store,
    secrets: &dyn SecretStore,
    new: NewText,
    cap: usize,
) -> Result<(), String> {
    let entry = store
        .record_with_source_app(&new.text, new.source_app.as_deref())
        .map_err(to_ipc)?;
    if new.as_secret {
        if let Err(err) = make_secret(store, secrets, entry.id) {
            if entry.created_at == entry.last_used_at {
                let _ = store.delete(entry.id);
            }
            return Err(err);
        }
    }
    store.evict(cap).map_err(to_ipc)?;
    Ok(())
}

/// Bring the rows in line with `on`: encrypt plain rows or decrypt old ones.
/// The key comes from the keychain (created on first use); it is only fetched
/// when there is something to do, so "off" never touches the keychain.
pub fn apply_encryption(
    store: &mut Store,
    secrets: &dyn SecretStore,
    on: bool,
) -> Result<(), String> {
    if !on && !store.encrypted() && !store.has_encrypted_rows().map_err(to_ipc)? {
        return Ok(());
    }
    let cipher = Cipher::from_secret_store(secrets).map_err(|err| err.to_string())?;
    store.set_encryption(on, cipher).map_err(to_ipc)
}

/// What the watcher needs to know from the settings.
pub fn watcher_config(settings: &Settings) -> WatcherConfig {
    WatcherConfig {
        honour_concealed: settings.honour_concealed,
        ignored_apps: settings.ignored_apps.clone(),
        ignored_as_secret: settings.ignored_as_secret,
    }
}

/// Drop non-favorite entries past the retention period, if one is set.
pub fn apply_retention(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Some(days) = state.settings().retention_days else {
        return;
    };
    let evicted = state
        .store()
        .and_then(|mut store| store.evict_older_than(days).map_err(to_ipc));
    match evicted {
        Ok(0) => {}
        Ok(_) => notify_changed(app),
        Err(err) => eprintln!("khapun: retention cleanup failed: {err}"),
    }
}

/// Hide every visible window and return the labels of those hidden.
fn hide_windows(app: &AppHandle) -> Vec<&'static str> {
    let mut hidden = Vec::new();
    for label in [HISTORY_WINDOW, FAVORITES_WINDOW] {
        if let Some(window) = app.get_webview_window(label) {
            if window.is_visible().unwrap_or(false) {
                hidden.push(label);
            }
            let _ = window.hide();
        }
    }
    // Hiding a window alone leaves macOS focus on some other app (often
    // Finder); hiding the app hands it back to the one we were opened over.
    #[cfg(target_os = "macos")]
    let _ = app.hide();
    hidden
}

fn favorites_query() -> ListQuery {
    ListQuery {
        filter: String::new(),
        favorites_only: true,
    }
}

#[tauri::command]
pub fn list_entries(state: State<'_, AppState>, query: ListQuery) -> Result<Vec<Entry>, String> {
    state.store()?.list(&query).map_err(to_ipc)
}

#[tauri::command]
pub fn toggle_favorite(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> Result<Entry, String> {
    let entry = state.store()?.toggle_favorite(id).map_err(to_ipc)?;
    notify_changed(&app);
    Ok(entry)
}

#[tauri::command]
pub fn set_label(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    label: Option<String>,
) -> Result<Entry, String> {
    let entry = state
        .store()?
        .set_label(id, label.as_deref())
        .map_err(to_ipc)?;
    notify_changed(&app);
    Ok(entry)
}

/// Returns the re-listed favorites so the caller can redraw in one round trip.
#[tauri::command]
pub fn move_entry(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    direction: MoveDirection,
) -> Result<Vec<Entry>, String> {
    let favorites = {
        let mut store = state.store()?;
        store.move_entry(id, direction).map_err(to_ipc)?;
        store.list(&favorites_query()).map_err(to_ipc)?
    };
    notify_changed(&app);
    Ok(favorites)
}

#[tauri::command]
pub fn delete_entry(app: AppHandle, state: State<'_, AppState>, id: i64) -> Result<(), String> {
    delete_with_secret(&mut *state.store()?, state.secrets.as_ref(), id)?;
    notify_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn set_paused(app: AppHandle, paused: bool) {
    tray::set_paused(&app, paused);
}

#[tauri::command]
pub fn set_secret(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    secret: bool,
) -> Result<Entry, String> {
    let entry = {
        let mut store = state.store()?;
        if secret {
            make_secret(&mut store, state.secrets.as_ref(), id)?
        } else {
            make_plain(&mut store, state.secrets.as_ref(), id)?
        }
    };
    notify_changed(&app);
    Ok(entry)
}

#[tauri::command]
pub fn reveal_secret(state: State<'_, AppState>, id: i64) -> Result<String, String> {
    entry_text(&*state.store()?, state.secrets.as_ref(), id)
}

/// Put the joined entries on the clipboard and, when allowed, hide Khapun and
/// press Cmd/Ctrl+V into the app underneath. Runs off the main thread so the
/// windows actually hide (and focus returns) before the shortcut is sent.
#[tauri::command(async)]
pub fn paste_entries(
    app: AppHandle,
    ids: Vec<i64>,
    separator: Separator,
) -> Result<PasteOutcome, String> {
    paste_ids(&app, &ids, separator)
}

/// The paste path shared by `paste_entries` and "Paste last entry". Must not
/// run on the main thread: it waits for the main thread to send the keys.
fn paste_ids(app: &AppHandle, ids: &[i64], separator: Separator) -> Result<PasteOutcome, String> {
    let state = app.state::<AppState>();
    let text = joined_text(&*state.store()?, state.secrets.as_ref(), ids, separator)?;

    // Our own clipboard write must not come back as a new history entry.
    state.flags.expect_own_write(&text);
    let hidden = Cell::new(Vec::new());
    let outcome = ArboardClipboard::new()
        .and_then(|mut clipboard| {
            paste::paste(
                &text,
                &mut clipboard,
                &mut MainThreadKeystrokes(app.clone()),
                || hidden.set(hide_windows(app)),
            )
        })
        .map_err(|err| {
            // Nothing reached the clipboard, so there is nothing to skip.
            state.flags.clear_own_write();
            err.to_string()
        })?;

    // The shortcut failed after we hid: bring the windows back so the
    // "copied, press Cmd+V" hint is visible.
    let hidden = hidden.take();
    if outcome == PasteOutcome::CopiedOnly && !hidden.is_empty() {
        #[cfg(target_os = "macos")]
        let _ = app.show();
        for label in hidden {
            show_window(app, label);
        }
    }

    if outcome == PasteOutcome::Pasted {
        {
            let mut store = state.store()?;
            for &id in ids {
                store.touch(id).map_err(to_ipc)?;
            }
        }
        notify_changed(app);
    }
    Ok(outcome)
}

/// Put the joined entries on the clipboard only: no hiding, no keystrokes.
/// The UI calls it whenever the ticked set changes, so Cmd/Ctrl+V works anywhere.
#[tauri::command]
pub fn copy_entries(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    separator: Separator,
) -> Result<(), String> {
    let text = joined_text(&*state.store()?, state.secrets.as_ref(), &ids, separator)?;
    let mut clipboard = ArboardClipboard::new().map_err(|err| err.to_string())?;
    copy_text(&text, &mut clipboard, &state.flags)
}

#[tauri::command]
pub fn open_accessibility_settings() {
    paste::open_accessibility_settings();
}

/// Paste History entry 1 into the frontmost app without showing a window.
/// `None` when History is empty.
pub fn paste_last_entry(app: &AppHandle) -> Result<Option<PasteOutcome>, String> {
    let state = app.state::<AppState>();
    let all = ListQuery {
        filter: String::new(),
        favorites_only: false,
    };
    let first = state
        .store()?
        .list(&all)
        .map_err(to_ipc)?
        .first()
        .map(|e| e.id);
    let Some(id) = first else {
        return Ok(None);
    };
    paste_ids(app, &[id], state.settings().default_separator).map(Some)
}

#[tauri::command(async)]
pub fn paste_last(app: AppHandle) -> Result<(), String> {
    paste_last_entry(&app).map(|_| ())
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

/// Validate, register the new hotkeys (the old ones stay if that fails),
/// persist, then apply the rest. Returns the normalized settings. Async so
/// hotkey registration can wait on the main thread without blocking it.
#[tauri::command(async)]
pub fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    let next = settings::validate(settings).map_err(|err| err.to_string())?;
    let previous = state.settings();

    // First, so a keychain refusal leaves every setting as it was.
    if next.encrypt_history != previous.encrypt_history {
        apply_encryption(
            &mut *state.store()?,
            state.secrets.as_ref(),
            next.encrypt_history,
        )?;
    }

    let hotkeys_changed = settings::hotkey_fields(&next) != settings::hotkey_fields(&previous);
    if hotkeys_changed {
        hotkeys::apply(&app, &next).map_err(|err| err.to_string())?;
    }
    if let Err(err) = state.save_settings(next.clone()) {
        if hotkeys_changed {
            let _ = hotkeys::apply(&app, &previous);
        }
        return Err(err);
    }

    if next.launch_at_login != previous.launch_at_login {
        set_autostart(&app, next.launch_at_login)?;
    }
    state.flags.update_config(watcher_config(&next));
    if next.history_cap != previous.history_cap {
        let evicted = {
            let mut store = state.store()?;
            store.set_cap(next.history_cap as usize);
            store.evict(next.history_cap as usize).map_err(to_ipc)?
        };
        if evicted > 0 {
            notify_changed(&app);
        }
    }
    if next.retention_days != previous.retention_days {
        apply_retention(&app);
    }
    Ok(next)
}

/// Turn launch at login on or off and keep the tray check in step.
fn set_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    tray::set_launch_at_login(app, manager.is_enabled().unwrap_or(false));
    result.map_err(|_| "could not change launch at login".to_string())
}

/// The tray toggled launch at login: remember it like a Settings change.
pub fn launch_at_login_changed(app: &AppHandle, enabled: bool) {
    let state = app.state::<AppState>();
    let next = Settings {
        launch_at_login: enabled,
        ..state.settings()
    };
    let _ = state.save_settings(next);
}

#[tauri::command]
pub fn permission_status(state: State<'_, AppState>) -> Vec<PermissionStatus> {
    permissions::statuses(state.secrets.as_ref())
}

#[tauri::command]
pub fn open_permission(kind: PermissionKind) {
    permissions::open(kind);
}

#[tauri::command]
pub fn complete_onboarding(state: State<'_, AppState>) -> Result<(), String> {
    let next = Settings {
        onboarded: true,
        ..state.settings()
    };
    state.save_settings(next)
}

/// Delete every History entry except favorites.
#[tauri::command]
pub fn clear_history(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    clear_non_favorites(&mut *state.store()?, state.secrets.as_ref())?;
    notify_changed(&app);
    Ok(())
}

/// `encrypted` is what the store actually does, so a refused keychain at
/// launch shows as "off" even when the setting is on.
#[tauri::command]
pub fn security_stats(state: State<'_, AppState>) -> SecurityStats {
    SecurityStats {
        blocked_copies: state.flags.blocked_count(),
        encrypted: state.store().is_ok_and(|store| store.encrypted()),
    }
}

/// Rewrite the history encrypted or plain, then remember the choice. Async:
/// the keychain may show a prompt.
#[tauri::command(async)]
pub fn set_encryption(state: State<'_, AppState>, enabled: bool) -> Result<SecurityStats, String> {
    apply_encryption(&mut *state.store()?, state.secrets.as_ref(), enabled)?;
    state.save_settings(Settings {
        encrypt_history: enabled,
        ..state.settings()
    })?;
    Ok(security_stats(state))
}

pub fn window_label(label: WindowLabel) -> &'static str {
    match label {
        WindowLabel::History => HISTORY_WINDOW,
        WindowLabel::Favorites => FAVORITES_WINDOW,
        WindowLabel::Settings => SETTINGS_WINDOW,
        WindowLabel::Welcome => WELCOME_WINDOW,
    }
}

/// Show and focus a window (after a paste the app itself may be hidden).
pub fn open(app: &AppHandle, label: WindowLabel) {
    #[cfg(target_os = "macos")]
    let _ = app.show();
    show_window(app, window_label(label));
}

#[tauri::command]
pub fn open_window(app: AppHandle, label: WindowLabel) {
    open(&app, label);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::InMemorySecretStore;
    use crate::watcher::{ClipboardSource, Watcher};

    fn setup(content: &str) -> (Store, InMemorySecretStore, i64) {
        let mut store = Store::open_in_memory().unwrap();
        let id = store.record(content).unwrap().id;
        (store, InMemorySecretStore::default(), id)
    }

    #[test]
    fn make_secret_moves_content_to_keychain_and_back() {
        let (mut store, secrets, id) = setup("hunter2");

        let entry = make_secret(&mut store, &secrets, id).unwrap();
        assert!(entry.is_secret);
        assert_eq!(entry.content, "");
        assert_eq!(secrets.get(&secret_key(id)).unwrap(), "hunter2");
        assert_eq!(entry_text(&store, &secrets, id).unwrap(), "hunter2");

        let entry = make_plain(&mut store, &secrets, id).unwrap();
        assert!(!entry.is_secret);
        assert_eq!(entry.content, "hunter2");
        assert_eq!(secrets.get(&secret_key(id)), Err(SecretError::NotFound));
    }

    #[test]
    fn make_secret_twice_keeps_the_keychain_value() {
        let (mut store, secrets, id) = setup("hunter2");
        make_secret(&mut store, &secrets, id).unwrap();
        make_secret(&mut store, &secrets, id).unwrap();
        assert_eq!(secrets.get(&secret_key(id)).unwrap(), "hunter2");
    }

    #[test]
    fn deleting_a_secret_entry_removes_its_keychain_item() {
        let (mut store, secrets, id) = setup("hunter2");
        make_secret(&mut store, &secrets, id).unwrap();

        delete_with_secret(&mut store, &secrets, id).unwrap();
        assert!(store.get(id).is_err());
        assert_eq!(secrets.get(&secret_key(id)), Err(SecretError::NotFound));
    }

    #[test]
    fn make_plain_merges_a_colliding_plain_row() {
        let (mut store, secrets, id) = setup("hunter2");
        make_secret(&mut store, &secrets, id).unwrap();
        let copy = store.record("hunter2").unwrap();

        let entry = make_plain(&mut store, &secrets, id).unwrap();
        assert_eq!(entry.id, id);
        assert!(!entry.is_secret);
        assert_eq!(entry.content, "hunter2");
        assert!(store.get(copy.id).is_err());
        assert_eq!(secrets.get(&secret_key(id)), Err(SecretError::NotFound));
    }

    #[test]
    fn make_plain_with_a_favorite_duplicate_keeps_the_secret() {
        let (mut store, secrets, id) = setup("hunter2");
        make_secret(&mut store, &secrets, id).unwrap();
        let copy = store.record("hunter2").unwrap();
        store.toggle_favorite(copy.id).unwrap();

        assert!(make_plain(&mut store, &secrets, id).is_err());
        let entry = store.get(id).unwrap();
        assert!(entry.is_secret);
        assert_eq!(entry_text(&store, &secrets, id).unwrap(), "hunter2");
        assert!(store.get(copy.id).unwrap().is_favorite);
    }

    #[test]
    fn delete_removes_the_row_even_if_the_keychain_refuses() {
        let (mut store, _, id) = setup("hunter2");
        make_secret(&mut store, &InMemorySecretStore::default(), id).unwrap();

        delete_with_secret(&mut store, &BrokenSecretStore, id).unwrap();
        assert!(store.get(id).is_err());
    }

    struct BrokenSecretStore;

    impl SecretStore for BrokenSecretStore {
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
    fn joined_text_resolves_secrets_in_order() {
        let (mut store, secrets, id) = setup("hunter2");
        make_secret(&mut store, &secrets, id).unwrap();
        let plain = store.record("login").unwrap().id;

        let text = joined_text(&store, &secrets, &[plain, id], Separator::Newline).unwrap();
        assert_eq!(text, "login\nhunter2");
        assert!(joined_text(&store, &secrets, &[999], Separator::Space).is_err());
    }

    #[derive(Default)]
    struct FakeClipboard {
        text: Option<String>,
        broken: bool,
    }

    impl Clipboard for FakeClipboard {
        fn set_text(&mut self, s: &str) -> Result<(), PasteError> {
            if self.broken {
                return Err(PasteError::Clipboard);
            }
            self.text = Some(s.to_string());
            Ok(())
        }
    }

    /// A system clipboard that always holds the same text.
    struct Fixed(String);

    impl ClipboardSource for Fixed {
        fn read_text(&mut self) -> Option<String> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn copy_text_writes_and_marks_it_as_our_own() {
        let flags = Arc::new(WatcherFlags::default());
        let mut clipboard = FakeClipboard::default();
        copy_text("a\nb", &mut clipboard, &flags).unwrap();
        assert_eq!(clipboard.text.as_deref(), Some("a\nb"));

        let mut watcher = Watcher::new(flags);
        let mut last = None;
        assert_eq!(
            watcher.poll_once(&mut Fixed("a\nb".into()), &mut last),
            None
        );
    }

    #[test]
    fn copy_text_failure_drops_the_marker() {
        let flags = Arc::new(WatcherFlags::default());
        let mut clipboard = FakeClipboard {
            broken: true,
            ..Default::default()
        };
        assert!(copy_text("x", &mut clipboard, &flags).is_err());

        // The user copying the same text later is still recorded.
        let mut watcher = Watcher::new(flags);
        let mut last = None;
        assert_eq!(
            watcher.poll_once(&mut Fixed("x".into()), &mut last),
            Some("x".into())
        );
    }

    #[test]
    fn clear_non_favorites_keeps_favorites_and_drops_secret_items() {
        let (mut store, secrets, secret) = setup("hunter2");
        make_secret(&mut store, &secrets, secret).unwrap();
        let plain = store.record("plain").unwrap().id;
        let fav = store.record("keep me").unwrap().id;
        store.toggle_favorite(fav).unwrap();

        clear_non_favorites(&mut store, &secrets).unwrap();
        assert!(store.get(secret).is_err());
        assert!(store.get(plain).is_err());
        assert!(store.get(fav).unwrap().is_favorite);
        assert_eq!(secrets.get(&secret_key(secret)), Err(SecretError::NotFound));
    }

    fn copied(text: &str, as_secret: bool) -> NewText {
        NewText {
            text: text.into(),
            source_app: Some("Bitwarden".into()),
            as_secret,
        }
    }

    fn history(store: &Store) -> Vec<Entry> {
        let all = ListQuery {
            filter: String::new(),
            favorites_only: false,
        };
        store.list(&all).unwrap()
    }

    #[test]
    fn record_copy_as_secret_keeps_the_text_out_of_the_database() {
        let mut store = Store::open_in_memory().unwrap();
        let secrets = InMemorySecretStore::default();
        record_copy(&mut store, &secrets, copied("hunter2", true), 10).unwrap();

        let entry = &history(&store)[0];
        assert!(entry.is_secret);
        assert_eq!(entry.content, "");
        assert_eq!(entry_text(&store, &secrets, entry.id).unwrap(), "hunter2");
    }

    #[test]
    fn record_copy_as_secret_drops_the_row_when_the_keychain_refuses() {
        let mut store = Store::open_in_memory().unwrap();
        assert!(record_copy(&mut store, &BrokenSecretStore, copied("hunter2", true), 10).is_err());
        assert!(history(&store).is_empty());
    }

    #[test]
    fn history_cap_limits_the_list_and_the_kept_rows() {
        let mut store = Store::open_in_memory().unwrap();
        let secrets = InMemorySecretStore::default();
        store.set_cap(3);
        for i in 0..5 {
            record_copy(&mut store, &secrets, copied(&format!("item {i}"), false), 4).unwrap();
        }
        let list = history(&store);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].content, "item 4");

        // Raising the cap shows the fourth row the watcher kept.
        store.set_cap(10);
        assert_eq!(history(&store).len(), 4);
    }

    #[test]
    fn apply_encryption_rewrites_rows_both_ways() {
        let (mut store, secrets, id) = setup("plain text");

        apply_encryption(&mut store, &secrets, true).unwrap();
        assert!(store.encrypted());
        assert!(store.has_encrypted_rows().unwrap());
        assert_eq!(store.get(id).unwrap().content, "plain text");

        apply_encryption(&mut store, &secrets, false).unwrap();
        assert!(!store.encrypted());
        assert!(!store.has_encrypted_rows().unwrap());
        assert_eq!(store.get(id).unwrap().content, "plain text");
    }

    #[test]
    fn apply_encryption_without_a_keychain_stays_plain() {
        let (mut store, _, id) = setup("plain text");
        assert!(apply_encryption(&mut store, &BrokenSecretStore, true).is_err());
        assert!(!store.encrypted());
        assert_eq!(store.get(id).unwrap().content, "plain text");
        // Off with nothing encrypted never asks the keychain.
        apply_encryption(&mut store, &BrokenSecretStore, false).unwrap();
    }

    #[test]
    fn watcher_config_follows_settings() {
        let settings = Settings {
            honour_concealed: false,
            ignored_apps: vec!["Vault".into()],
            ignored_as_secret: true,
            ..Settings::default()
        };
        let config = watcher_config(&settings);
        assert!(!config.honour_concealed);
        assert_eq!(config.ignored_apps, ["Vault"]);
        assert!(config.ignored_as_secret);
    }

    #[test]
    fn entry_text_returns_plain_content() {
        let (store, secrets, id) = setup("plain");
        assert_eq!(entry_text(&store, &secrets, id).unwrap(), "plain");
    }
}
