//! `#[tauri::command]` handlers: the IPC surface listed in `ipc.rs`.
//! Each one locks the store, does one thing, and tells every window to
//! re-query when the list changed. Errors become user-explainable strings here.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;

pub(crate) mod thumbs;

use crate::crypto::Cipher;
use crate::ipc::{
    Entry, EntryKind, ListQuery, MediaStats, MoveDirection, PasteOutcome, PermissionKind,
    PermissionStatus, SecurityStats, Separator, Settings, UpdateState, WindowLabel,
    HISTORY_CHANGED, SETTINGS_CHANGED,
};
use crate::paste::{
    self, ArboardClipboard, Clipboard, EnigoKeystrokes, Keystrokes, PasteError, Written,
};
use crate::secrets::{new_secret_key, secret_key, SecretError, SecretStore};
use crate::store::{Store, StoreError};
use crate::updater::{self, Updates};
use crate::watcher::{NewClip, WatcherConfig, WatcherFlags};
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

/// The app handle, captured the first time [`notify_changed`] runs (which
/// happens right after every recorded copy): lets the thumbnail worker
/// (`thumbs.rs`), running on its own thread well after that call returns,
/// reach the store and emit `history-changed` on its own.
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Tell every window that the history or favorites changed.
pub fn notify_changed(app: &AppHandle) {
    let _ = APP_HANDLE.get_or_init(|| app.clone());
    let _ = app.emit(HISTORY_CHANGED, ());
}

/// Called by the thumbnail worker once a `File` entry's thumbnail is ready:
/// saves it on the row and tells the windows to re-query. A no-op if the app
/// handle has not been captured yet (vanishingly unlikely: `record_copy`
/// enqueues the job, and the watcher calls `notify_changed` right after) or
/// the row is gone or was recopied as something other than a file meanwhile.
pub(crate) fn thumbnail_ready(id: i64, thumb: thumbs::GeneratedThumb) {
    let Some(app) = APP_HANDLE.get() else {
        return;
    };
    let state = app.state::<AppState>();
    let result: Result<(), String> = state.store().and_then(|mut store| {
        store
            .set_thumbnail(id, &thumb.path, thumb.width, thumb.height)
            .map(|_| ())
            .map_err(to_ipc)
    });
    match result {
        Ok(()) => notify_changed(app),
        Err(err) => eprintln!("khapun: thumbnail not saved: {err}"),
    }
}

/// Tell every window the settings changed, with the full new settings.
fn settings_changed(app: &AppHandle, settings: &Settings) {
    let _ = app.emit(SETTINGS_CHANGED, settings);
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
#[cfg(test)]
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

/// Each entry paired with the original file its image was copied from (an
/// image-file entry), so [`paste::plan`] can write both it and the bitmap.
fn planned_entries(
    store: &Store,
    secrets: &dyn SecretStore,
    ids: &[i64],
) -> Result<Vec<(Entry, Option<PathBuf>)>, String> {
    ids.iter()
        .map(|id| {
            let mut entry = store.get(*id).map_err(to_ipc)?;
            if entry.is_secret {
                entry.content = entry_text(store, secrets, *id)?;
            }
            let source_path = if entry.kind == EntryKind::Image {
                store.source_path(*id).map_err(to_ipc)?
            } else {
                None
            };
            Ok((entry, source_path))
        })
        .collect()
}

/// Write one paste step to the clipboard without the watcher recording it.
fn copy_step(
    step: &paste::Step,
    clipboard: &mut dyn Clipboard,
    flags: &WatcherFlags,
) -> Result<(), String> {
    paste::write_step(step, clipboard, &mut |written| {
        mark_own_write(flags, written)
    })
    .map_err(|err| {
        // Nothing reached the clipboard, so there is nothing to skip.
        flags.clear_own_write();
        err.to_string()
    })
}

/// Tell the watcher about each of our own clipboard writes.
fn mark_own_write(flags: &WatcherFlags, written: Written<'_>) {
    match written {
        Written::Text(text) => flags.expect_own_write(text),
        Written::Image => flags.expect_own_image(),
    }
}

/// Move the content into the keychain, then blank it in the database.
/// Text only: an image's pixels stay in its PNG, so "secret" would protect nothing.
fn make_secret(store: &mut Store, secrets: &dyn SecretStore, id: i64) -> Result<Entry, String> {
    let entry = store.get(id).map_err(to_ipc)?;
    if entry.is_secret {
        return Ok(entry);
    }
    if entry.kind == EntryKind::Image {
        return Err("images cannot be kept as secret".into());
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

/// Delete the keychain items of rows that are gone. A failure only leaves an
/// orphaned item behind, so it is logged rather than returned.
fn forget_secrets(secrets: &dyn SecretStore, keychain_refs: &[String]) {
    for key in keychain_refs {
        match secrets.delete(key) {
            Ok(()) | Err(SecretError::NotFound) => {}
            Err(err) => eprintln!("khapun: a deleted secret stayed in the keychain: {err}"),
        }
    }
}

/// Delete every non-favorite entry (and the keychain items of secret ones).
fn clear_non_favorites(store: &mut Store, secrets: &dyn SecretStore) -> Result<(), String> {
    let evicted = store.evict(0).map_err(to_ipc)?;
    forget_secrets(secrets, &evicted.keychain_refs);
    Ok(())
}

/// An image copy already encoded to its PNG in the media directory.
pub struct SavedImage {
    path: PathBuf,
    width: u32,
    height: u32,
    hash: String,
}

/// Encode an image copy to `<media_dir>/<id>.png`. Runs before the store is
/// locked: encoding a large screenshot takes a while and every window waits
/// on that lock. `None` for anything that is not an image to keep.
pub fn save_image(media_dir: &Path, new: &NewClip) -> Result<Option<SavedImage>, String> {
    if new.kind != EntryKind::Image || new.as_secret {
        return Ok(None);
    }
    let image = new
        .image
        .as_ref()
        .ok_or_else(|| "clipboard image is unavailable".to_string())?;
    let media = crate::media::MediaStore::new(media_dir).map_err(|e| e.to_string())?;
    let (path, _) = media
        .save_png(&image.rgba, image.width, image.height)
        .map_err(|e| e.to_string())?;
    Ok(Some(SavedImage {
        path,
        width: image.width,
        height: image.height,
        hash: image.hash.clone(),
    }))
}

/// Store a new clipboard copy (as a secret when the watcher says so: an
/// ignored app with "record as secret") and trim History to `cap`. An image
/// copy needs its PNG from [`save_image`]; it is deleted if the row is not
/// written.
pub fn record_copy(
    store: &mut Store,
    secrets: &dyn SecretStore,
    new: NewClip,
    saved: Option<SavedImage>,
    cap: usize,
) -> Result<(), String> {
    if new.kind == EntryKind::Image {
        if new.as_secret {
            return Ok(());
        }
        let saved = saved.ok_or_else(|| "clipboard image is unavailable".to_string())?;
        if let Err(err) = store.record_image(
            &saved.hash,
            &saved.path,
            saved.width,
            saved.height,
            new.source_app.as_deref(),
            new.source_path.as_deref(),
        ) {
            let _ = std::fs::remove_file(&saved.path);
            return Err(to_ipc(err));
        }
    } else if new.as_secret {
        record_secret_copy(store, secrets, &new)?;
    } else {
        let entry = store
            .record_typed_with_source_app(&new.text, new.source_app.as_deref(), new.kind)
            .map_err(to_ipc)?;
        enqueue_thumbnail_if_needed(store, &entry);
    }
    let evicted = store.evict(cap).map_err(to_ipc)?;
    forget_secrets(secrets, &evicted.keychain_refs);
    Ok(())
}

/// Ask the OS for a thumbnail of a freshly recorded `File` entry that names
/// exactly one existing file and has none yet (also covers an image file
/// the `image` crate could not decode, e.g. HEIC/RAW: that too is recorded
/// as a `File` entry). Runs off-thread (`thumbs.rs`) so recording the copy
/// is never delayed; a no-op for a multi-file selection, an entry that
/// already has a thumbnail, or a store with no media directory (tests).
fn enqueue_thumbnail_if_needed(store: &Store, entry: &Entry) {
    if entry.kind != EntryKind::File || entry.media_url.is_some() {
        return;
    }
    let Some(media_dir) = store.media_dir() else {
        return;
    };
    let Some(path) = thumbs::single_file_path(&entry.content) else {
        return;
    };
    thumbs::enqueue(entry.id, path, media_dir.to_path_buf());
}

/// How long after launch the thumbnail backfill starts: long enough that it
/// never competes with anything happening right at startup.
const BACKFILL_DELAY: Duration = Duration::from_secs(5);

/// Entries recorded before thumbnails existed, or an `Image` entry whose
/// saved file has since vanished from disk (see
/// `Store::thumbnail_backfill_candidates`), never get one on their own;
/// enqueue a backfill job for each at low priority, so none of them ever
/// delays the thumbnail a fresh copy needs. Called once from
/// `lib.rs::run`, after the store and the thumbnail worker exist. A no-op
/// if the store has no media directory (tests) or cannot be read.
pub fn schedule_thumbnail_backfill(app: AppHandle) {
    thread::Builder::new()
        .name("khapun-thumb-backfill".into())
        .spawn(move || {
            thread::sleep(BACKFILL_DELAY);
            let state = app.state::<AppState>();
            let Ok(store) = state.store() else { return };
            let Some(media_dir) = store.media_dir().map(Path::to_path_buf) else {
                return;
            };
            let Ok(candidates) = store.thumbnail_backfill_candidates() else {
                return;
            };
            drop(store);
            for candidate in candidates {
                let app = app.clone();
                thumbs::enqueue_backfill(
                    candidate.id,
                    candidate.path,
                    media_dir.clone(),
                    move || still_backfill_candidate(&app, candidate.id, candidate.kind),
                );
            }
        })
        .expect("failed to start the thumbnail backfill thread");
}

/// Re-checked by the thumbnail worker right before generating a backfill
/// job's thumbnail: the entry may have been deleted, or stopped
/// qualifying as a backfill candidate (recopied as something else, or its
/// `Image` file restored), while queued behind other jobs.
fn still_backfill_candidate(app: &AppHandle, id: i64, kind: EntryKind) -> bool {
    let state = app.state::<AppState>();
    let Ok(store) = state.store() else {
        return false;
    };
    store
        .thumbnail_backfill_candidates()
        .map(|candidates| candidates.iter().any(|c| c.id == id && c.kind == kind))
        .unwrap_or(false)
}

#[tauri::command]
pub fn media_stats(state: State<'_, AppState>) -> Result<MediaStats, String> {
    let dir = state.data_dir.join("media");
    crate::media::MediaStore::new(dir)
        .and_then(|media| media.stats())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_images(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let removed = state.store()?.clear_images().map_err(to_ipc)?;
    forget_secrets(state.secrets.as_ref(), &removed.keychain_refs);
    if removed.rows > 0 {
        notify_changed(&app);
    }
    Ok(())
}

/// Open a Link entry in the default browser or mail app. Files are never
/// opened (that could run them); they only get Reveal.
#[tauri::command]
pub fn open_entry(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let entry = state.store()?.get(id).map_err(to_ipc)?;
    if entry.kind != EntryKind::Link {
        return Err("only links can be opened".into());
    }
    open_url(openable_url(&entry.content)?)
}

#[tauri::command]
pub fn reveal_entry(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let store = state.store()?;
    let entry = store.get(id).map_err(to_ipc)?;
    let target = match entry.kind {
        EntryKind::Image => store.image_path(id).map_err(to_ipc)?,
        EntryKind::File => entry
            .content
            .lines()
            .find(|line| !line.trim().is_empty())
            .and_then(crate::classify::file_path)
            .ok_or_else(|| "entry has no path".to_string())?,
        _ => return Err("entry has no file to reveal".into()),
    };
    drop(store);
    reveal_path(&target)
}

/// `content` if it is a single http(s) or mailto URL that can go to the OS
/// as one argument: no whitespace, control characters or quotes.
fn openable_url(content: &str) -> Result<&str, String> {
    let url = content.trim();
    let lower = url.to_ascii_lowercase();
    let scheme_ok = ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme));
    let plain = !url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '"');
    if scheme_ok && plain {
        Ok(url)
    } else {
        Err("only web and mail links can be opened".into())
    }
}

/// Hand `url` to the OS as a single argument; no shell parses it.
fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "linux")]
    let program = "xdg-open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    std::process::Command::new(program)
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn reveal_path(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let (program, args) = (
        "open",
        vec!["-R".to_string(), path.to_string_lossy().into_owned()],
    );
    #[cfg(target_os = "linux")]
    let (program, args) = (
        "xdg-open",
        vec![path.parent().unwrap_or(path).to_string_lossy().into_owned()],
    );
    #[cfg(target_os = "windows")]
    let (program, args) = ("explorer", vec![format!("/select,{}", path.display())]);
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The keychain item first, then a row that is blank from the start, so the
/// text never touches the database. No row without its keychain item.
fn record_secret_copy(
    store: &mut Store,
    secrets: &dyn SecretStore,
    new: &NewClip,
) -> Result<(), String> {
    if store.locked() {
        return Err(to_ipc(StoreError::Locked));
    }
    let key = new_secret_key();
    secrets.put(&key, &new.text).map_err(secret_to_ipc)?;
    if let Err(err) = store.record_secret(new.source_app.as_deref(), &key) {
        let _ = secrets.delete(&key);
        return Err(to_ipc(err));
    }
    Ok(())
}

/// Bring the rows in line with `on`: encrypt plain rows or decrypt old ones.
/// Uses the store's key, else the keychain's (created on first use; safe
/// because no row is encrypted then). "Off" with nothing encrypted never
/// touches the keychain.
pub fn apply_encryption(
    store: &mut Store,
    secrets: &dyn SecretStore,
    on: bool,
) -> Result<(), String> {
    if store.locked() {
        return Err(to_ipc(StoreError::Locked));
    }
    if !on && !store.encrypted() && !store.has_encrypted_rows().map_err(to_ipc)? {
        return Ok(());
    }
    let cipher = match store.cipher() {
        Some(cipher) => cipher.clone(),
        None => Cipher::from_secret_store(secrets).map_err(|err| err.to_string())?,
    };
    store.set_encryption(on, cipher).map_err(to_ipc)
}

/// Open the encrypted rows with the saved key, then apply `on`. Never makes
/// a new key while rows are encrypted (that would strand them): a missing,
/// refused or wrong key locks the store instead ("history-locked").
pub fn unlock_and_apply(
    store: &mut Store,
    secrets: &dyn SecretStore,
    on: bool,
) -> Result<(), String> {
    if store.has_encrypted_rows().map_err(to_ipc)? {
        let unlocked = match Cipher::load(secrets) {
            Ok(Some(cipher)) => store.unlock(cipher).map_err(to_ipc)?,
            Ok(None) | Err(_) => {
                store.lock();
                false
            }
        };
        if !unlocked {
            return Err(to_ipc(StoreError::Locked));
        }
    }
    apply_encryption(store, secrets, on)
}

/// The Keychain permission step: read or create the history key (this is
/// where the OS prompt appears), then encrypt if `on`. A locked store only
/// retries the saved key.
fn keychain_step(store: &mut Store, secrets: &dyn SecretStore, on: bool) -> Result<(), String> {
    if store.locked() || store.has_encrypted_rows().map_err(to_ipc)? {
        return unlock_and_apply(store, secrets, on);
    }
    let cipher = match store.cipher() {
        Some(cipher) => cipher.clone(),
        None => Cipher::from_secret_store(secrets).map_err(|err| err.to_string())?,
    };
    if on {
        store.set_encryption(true, cipher).map_err(to_ipc)?;
    }
    Ok(())
}

/// "Start a fresh history": delete every row, favorites included, and their
/// keychain items; continue unlocked, under a new key when `encrypt`.
fn reset_store(store: &mut Store, secrets: &dyn SecretStore, encrypt: bool) -> Result<(), String> {
    let evicted = store.reset().map_err(to_ipc)?;
    forget_secrets(secrets, &evicted.keychain_refs);
    if encrypt {
        match Cipher::create(secrets) {
            Ok(cipher) => store.set_encryption(true, cipher).map_err(to_ipc)?,
            // Like a refused keychain at launch: history continues unencrypted.
            Err(err) => eprintln!("khapun: history continues unencrypted: {err}"),
        }
    }
    Ok(())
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
        Ok(evicted) => {
            forget_secrets(state.secrets.as_ref(), &evicted.keychain_refs);
            if evicted.rows > 0 {
                notify_changed(app);
            }
        }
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
    // The panels never activate Khapun, so ordering them out returns focus
    // to the app underneath. If Khapun is active anyway (Settings had focus),
    // hiding a window alone leaves focus on some other app (often Finder);
    // hiding the app hands it back to the one we were opened over.
    #[cfg(target_os = "macos")]
    if crate::macos::is_active() {
        let _ = app.hide();
    }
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
    let entries = planned_entries(&*state.store()?, state.secrets.as_ref(), ids)?;
    let steps = paste::plan(&entries, separator);
    if steps.is_empty() {
        return Ok(PasteOutcome::CopiedOnly);
    }
    let hidden = Cell::new(Vec::new());
    let outcome = ArboardClipboard::new()
        .and_then(|mut clipboard| {
            paste::execute_steps(
                &steps,
                &mut clipboard,
                &mut MainThreadKeystrokes(app.clone()),
                || hidden.set(hide_windows(app)),
                |written| mark_own_write(&state.flags, written),
                paste::can_synthesize(),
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
    // After the windows are back, so the system dialog lands on top.
    if outcome == PasteOutcome::CopiedOnly {
        permissions::prompt_accessibility_once();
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
/// Async: decoding an image's PNG must not hold up the main thread.
#[tauri::command(async)]
pub fn copy_entries(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    separator: Separator,
) -> Result<(), String> {
    let entries = planned_entries(&*state.store()?, state.secrets.as_ref(), &ids)?;
    let steps = paste::plan(&entries, separator);
    let Some(last) = steps.last() else {
        return Ok(());
    };
    let mut clipboard = ArboardClipboard::new().map_err(|err| err.to_string())?;
    copy_step(last, &mut clipboard, &state.flags)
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

/// The steps of saving settings that can fail, in the order
/// [`commit_settings`] runs them; behind a trait so the order is testable.
trait SettingsSteps {
    /// Make `settings`' hotkeys the active ones; on failure the active ones
    /// are unchanged.
    fn hotkeys(&mut self, settings: &Settings) -> Result<(), String>;
    fn autostart(&mut self, enabled: bool) -> Result<(), String>;
    fn save(&mut self, settings: &Settings) -> Result<(), String>;
}

struct AppSteps<'a> {
    app: &'a AppHandle,
    state: &'a AppState,
}

impl SettingsSteps for AppSteps<'_> {
    fn hotkeys(&mut self, settings: &Settings) -> Result<(), String> {
        hotkeys::apply(self.app, settings).map_err(|err| err.to_string())
    }
    fn autostart(&mut self, enabled: bool) -> Result<(), String> {
        set_autostart(self.app, enabled)
    }
    fn save(&mut self, settings: &Settings) -> Result<(), String> {
        self.state.save_settings(settings.clone())
    }
}

fn log_rollback(what: &str, result: Result<(), String>) {
    if let Err(err) = result {
        eprintln!("khapun: could not restore {what}: {err}");
    }
}

/// Validate → hotkeys → launch at login → save; a failing step undoes the
/// earlier ones, so nothing is saved that is not in effect. The encryption
/// setting is kept as saved: only `set_encryption` rewrites the rows.
fn commit_settings(
    steps: &mut dyn SettingsSteps,
    previous: &Settings,
    requested: Settings,
) -> Result<Settings, String> {
    let mut next = settings::validate(requested).map_err(|err| err.to_string())?;
    next.encrypt_history = previous.encrypt_history;
    steps.hotkeys(&next)?;
    let autostart_changed = next.launch_at_login != previous.launch_at_login;
    if autostart_changed {
        if let Err(err) = steps.autostart(next.launch_at_login) {
            log_rollback("hotkeys", steps.hotkeys(previous));
            return Err(err);
        }
    }
    if let Err(err) = steps.save(&next) {
        if autostart_changed {
            log_rollback("launch at login", steps.autostart(previous.launch_at_login));
        }
        log_rollback("hotkeys", steps.hotkeys(previous));
        return Err(err);
    }
    Ok(next)
}

/// Save and apply settings (see [`commit_settings`]), then the parts that
/// cannot fail the change: watcher, History size, retention, and the
/// `settings-changed` event. Returns the normalized settings. Async so
/// hotkey registration can wait on the main thread without blocking it.
#[tauri::command(async)]
pub fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    let previous = state.settings();
    let mut steps = AppSteps {
        app: &app,
        state: state.inner(),
    };
    let next = commit_settings(&mut steps, &previous, settings)?;

    state.flags.update_config(watcher_config(&next));
    if next.history_cap != previous.history_cap {
        let cap = next.history_cap as usize;
        let evicted = state.store().and_then(|mut store| {
            store.set_cap(cap);
            store.evict(cap).map_err(to_ipc)
        });
        match evicted {
            Ok(evicted) => {
                forget_secrets(state.secrets.as_ref(), &evicted.keychain_refs);
                if evicted.rows > 0 {
                    notify_changed(&app);
                }
            }
            Err(err) => eprintln!("khapun: history not trimmed to the new size: {err}"),
        }
    }
    if next.retention_days != previous.retention_days {
        apply_retention(&app);
    }
    settings_changed(&app, &next);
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
    match state.save_settings(next.clone()) {
        Ok(()) => settings_changed(app, &next),
        Err(err) => eprintln!("khapun: launch at login not saved: {err}"),
    }
}

#[tauri::command]
pub fn permission_status(state: State<'_, AppState>) -> Vec<PermissionStatus> {
    permissions::statuses(state.secrets.as_ref())
}

/// Accessibility opens System Settings. Keychain reads or creates the history
/// key, so the OS prompt appears on the Permissions step, then encrypts if
/// the setting is on; a refusal leaves History unencrypted and the setting
/// unchanged. Async: the keychain may show a prompt.
#[tauri::command(async)]
pub fn open_permission(app: AppHandle, state: State<'_, AppState>, kind: PermissionKind) {
    if kind == PermissionKind::Accessibility {
        permissions::open(kind);
        return;
    }
    let on = state.settings().encrypt_history;
    let result = state
        .store()
        .and_then(|mut store| keychain_step(&mut store, state.secrets.as_ref(), on));
    if let Err(err) = result {
        eprintln!("khapun: keychain step: {err}");
    }
    permissions::forget_keychain_probe();
    // A locked history may have just been unlocked.
    notify_changed(&app);
}

/// Drop the Accessibility row left by an older build's code identity (a
/// stale TCC entry: System Settings shows the switch on, Khapun still sees
/// "Not granted"), then ask again so a fresh row is added. Other platforms:
/// nothing to reset. Async: tccutil is a subprocess.
#[tauri::command(async)]
pub fn reset_accessibility(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let bundle_id = app.config().identifier.clone();
        std::process::Command::new("/usr/bin/tccutil")
            .args(permissions::tccutil_reset_args(&bundle_id))
            .output()
            .map_err(|e| e.to_string())?;
        permissions::prompt_accessibility();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
    }
    Ok(())
}

/// Relaunch Khapun, e.g. after resetting Accessibility.
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.request_restart();
}

/// Mark onboarding done, then apply encryption if the Keychain step was
/// skipped (the key is created here then). Async: the keychain may prompt.
#[tauri::command(async)]
pub fn complete_onboarding(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let next = Settings {
        onboarded: true,
        ..state.settings()
    };
    state.save_settings(next.clone())?;
    let applied = state.store().and_then(|mut store| {
        apply_encryption(&mut store, state.secrets.as_ref(), next.encrypt_history)
    });
    if let Err(err) = applied {
        eprintln!("khapun: history encryption setting not applied: {err}");
    }
    settings_changed(&app, &next);
    Ok(())
}

/// Delete every History entry except favorites.
#[tauri::command]
pub fn clear_history(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    clear_non_favorites(&mut *state.store()?, state.secrets.as_ref())?;
    notify_changed(&app);
    Ok(())
}

/// "Start a fresh history": every row goes, favorites included (see
/// [`reset_store`]). The way out of "history-locked".
#[tauri::command(async)]
pub fn reset_history(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let encrypt = state.settings().encrypt_history;
    reset_store(&mut *state.store()?, state.secrets.as_ref(), encrypt)?;
    notify_changed(&app);
    Ok(())
}

/// `encrypted` is what the store actually does, so a refused keychain shows
/// as "off" even when the setting is on. "history-locked" while locked.
fn stats(state: &AppState) -> Result<SecurityStats, String> {
    let store = state.store()?;
    if store.newer() {
        return Err(to_ipc(StoreError::Newer));
    }
    if store.locked() {
        return Err(to_ipc(StoreError::Locked));
    }
    Ok(SecurityStats {
        blocked_copies: state.flags.blocked_count(),
        encrypted: store.encrypted(),
        locked: store.locked(),
    })
}

#[tauri::command]
pub fn security_stats(state: State<'_, AppState>) -> Result<SecurityStats, String> {
    stats(&state)
}

/// Rewrite the history encrypted or plain, then remember the choice. Async:
/// the keychain may show a prompt.
#[tauri::command(async)]
pub fn set_encryption(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<SecurityStats, String> {
    apply_encryption(&mut *state.store()?, state.secrets.as_ref(), enabled)?;
    let next = Settings {
        encrypt_history: enabled,
        ..state.settings()
    };
    state.save_settings(next.clone())?;
    settings_changed(&app, &next);
    stats(&state)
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

#[tauri::command]
pub fn update_state(updates: State<'_, Updates>) -> UpdateState {
    updates.state()
}

#[tauri::command]
pub fn check_update(app: AppHandle) -> UpdateState {
    updater::check(&app)
}

#[tauri::command]
pub fn install_update(app: AppHandle) -> Result<(), String> {
    updater::install(&app)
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
        fn set_image(&mut self, _: &crate::watcher::ImageData) -> Result<(), PasteError> {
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
    fn copy_step_writes_and_marks_it_as_our_own() {
        let flags = Arc::new(WatcherFlags::default());
        let mut clipboard = FakeClipboard::default();
        copy_step(&paste::Step::Text("a\nb".into()), &mut clipboard, &flags).unwrap();
        assert_eq!(clipboard.text.as_deref(), Some("a\nb"));

        let mut watcher = Watcher::new(flags);
        let mut last = None;
        assert_eq!(
            watcher.poll_once(&mut Fixed("a\nb".into()), &mut last),
            None
        );
    }

    #[test]
    fn copy_step_failure_drops_the_marker() {
        let flags = Arc::new(WatcherFlags::default());
        let mut clipboard = FakeClipboard {
            broken: true,
            ..Default::default()
        };
        assert!(copy_step(&paste::Step::Text("x".into()), &mut clipboard, &flags).is_err());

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

    fn copied(text: &str, as_secret: bool) -> NewClip {
        NewClip {
            kind: EntryKind::Text,
            text: text.into(),
            image: None,
            source_app: Some("Bitwarden".into()),
            as_secret,
            source_path: None,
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
        record_copy(&mut store, &secrets, copied("hunter2", true), None, 10).unwrap();

        let entry = &history(&store)[0];
        assert!(entry.is_secret);
        assert_eq!(entry.content, "");
        assert_eq!(entry_text(&store, &secrets, entry.id).unwrap(), "hunter2");
    }

    #[test]
    fn record_copy_as_secret_drops_the_row_when_the_keychain_refuses() {
        let mut store = Store::open_in_memory().unwrap();
        assert!(record_copy(
            &mut store,
            &BrokenSecretStore,
            copied("hunter2", true),
            None,
            10
        )
        .is_err());
        assert!(history(&store).is_empty());
    }

    #[test]
    fn history_cap_limits_the_list_and_the_kept_rows() {
        let mut store = Store::open_in_memory().unwrap();
        let secrets = InMemorySecretStore::default();
        store.set_cap(3);
        for i in 0..5 {
            record_copy(
                &mut store,
                &secrets,
                copied(&format!("item {i}"), false),
                None,
                4,
            )
            .unwrap();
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
    fn only_web_and_mail_links_open_as_one_argument() {
        assert_eq!(
            openable_url(" https://x.com/?a=1&calc "),
            Ok("https://x.com/?a=1&calc")
        );
        assert!(openable_url("mailto:a@b.c").is_ok());
        assert!(openable_url("HTTP://EXAMPLE.COM").is_ok());
        assert!(openable_url("/Applications/Calculator.app").is_err());
        assert!(openable_url("file:///tmp/run.command").is_err());
        assert!(openable_url("javascript:alert(1)").is_err());
        assert!(openable_url("https://x.com/\" & calc").is_err());
        assert!(openable_url("https://x.com/a\nb").is_err());
    }

    #[test]
    fn images_cannot_be_made_secret() {
        let mut store = Store::open_in_memory().unwrap();
        let secrets = InMemorySecretStore::default();
        let id = store
            .record_image("hash", Path::new("/tmp/x.png"), 1, 1, None, None)
            .unwrap()
            .id;
        assert!(make_secret(&mut store, &secrets, id).is_err());
        assert!(!store.get(id).unwrap().is_secret);
        assert_eq!(secrets.values_len(), 0);
    }

    #[test]
    fn image_copy_is_saved_before_the_store_and_recorded_encrypted() {
        let dir = std::env::temp_dir().join(format!("khapun-cmd-media-{}", rand::random::<u64>()));
        let (mut store, secrets, _) = setup("text");
        store.set_media_dir(&dir);
        apply_encryption(&mut store, &secrets, true).unwrap();
        let rgba = vec![9, 8, 7, 255];
        let new = NewClip {
            kind: EntryKind::Image,
            text: String::new(),
            image: Some(crate::watcher::ImageData {
                hash: crate::media::image_hash(&rgba),
                rgba,
                width: 1,
                height: 1,
            }),
            source_app: Some("Preview".into()),
            as_secret: false,
            source_path: None,
        };
        let saved = save_image(&dir, &new).unwrap();
        record_copy(&mut store, &secrets, new, saved, 10).unwrap();
        let entry = history(&store)[0].clone();
        assert_eq!(entry.kind, EntryKind::Image);
        assert_eq!(entry.label.as_deref(), Some("Image 1×1"));
        let path = store.image_path(entry.id).unwrap();
        assert_eq!(crate::media::read_png(&path).unwrap().rgba, [9, 8, 7, 255]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn entry_text_returns_plain_content() {
        let (store, secrets, id) = setup("plain");
        assert_eq!(entry_text(&store, &secrets, id).unwrap(), "plain");
    }

    /// An encrypted store with a favorite secret, closed and reopened plain
    /// (as at launch, before the key is read).
    fn encrypted_then_reopened(secrets: &InMemorySecretStore) -> (Store, i64) {
        let (mut store, _, id) = setup("private");
        let fav = store.record("favorite").unwrap().id;
        store.toggle_favorite(fav).unwrap();
        make_secret(&mut store, secrets, fav).unwrap();
        apply_encryption(&mut store, secrets, true).unwrap();
        assert!(store.has_encrypted_rows().unwrap());
        store.lock();
        (store, id)
    }

    #[test]
    fn missing_key_locks_the_history_without_making_a_new_one() {
        let secrets = InMemorySecretStore::default();
        let (mut store, _) = encrypted_then_reopened(&secrets);
        secrets.delete("history-key").unwrap();

        let err = unlock_and_apply(&mut store, &secrets, true).unwrap_err();
        assert_eq!(err, crate::ipc::HISTORY_LOCKED);
        assert!(store.locked());
        assert_eq!(secrets.get("history-key"), Err(SecretError::NotFound));
        assert_eq!(
            store.list(&favorites_query()).unwrap_err().to_string(),
            "history-locked"
        );
        // New copies are refused rather than written under another key.
        assert!(record_copy(&mut store, &secrets, copied("new", false), None, 10).is_err());
        assert!(record_copy(&mut store, &secrets, copied("new", true), None, 10).is_err());
        // Retrying the keychain step does not create a key either.
        assert!(keychain_step(&mut store, &secrets, true).is_err());
        assert_eq!(secrets.get("history-key"), Err(SecretError::NotFound));
    }

    #[test]
    fn refused_or_wrong_key_locks_and_the_right_one_unlocks() {
        let secrets = InMemorySecretStore::default();
        let (mut store, id) = encrypted_then_reopened(&secrets);
        assert!(unlock_and_apply(&mut store, &BrokenSecretStore, true).is_err());
        assert!(store.locked());

        let other = InMemorySecretStore::default();
        Cipher::create(&other).unwrap();
        assert!(unlock_and_apply(&mut store, &other, true).is_err());
        assert!(store.locked());

        unlock_and_apply(&mut store, &secrets, true).unwrap();
        assert!(!store.locked());
        assert_eq!(store.get(id).unwrap().content, "private");
    }

    #[test]
    fn reset_deletes_everything_and_continues_under_a_new_key() {
        let secrets = InMemorySecretStore::default();
        let (mut store, _) = encrypted_then_reopened(&secrets);
        let old_key = secrets.get("history-key").unwrap();
        assert_eq!(secrets.values_len(), 2);

        reset_store(&mut store, &secrets, true).unwrap();
        assert!(!store.locked());
        assert!(store.encrypted());
        assert!(history(&store).is_empty());
        assert!(store.list(&favorites_query()).unwrap().is_empty());
        assert_ne!(secrets.get("history-key").unwrap(), old_key);
        // Only the new history key is left in the keychain.
        assert_eq!(secrets.values_len(), 1);
        record_copy(&mut store, &secrets, copied("fresh", false), None, 10).unwrap();
        assert_eq!(history(&store)[0].content, "fresh");
    }

    #[test]
    fn reset_with_a_refusing_keychain_continues_unencrypted() {
        let secrets = InMemorySecretStore::default();
        let (mut store, _) = encrypted_then_reopened(&secrets);
        reset_store(&mut store, &BrokenSecretStore, true).unwrap();
        assert!(!store.locked());
        assert!(!store.encrypted());
    }

    /// A connection whose `schema_version` is past what this Khapun knows,
    /// as if opened against a file from a newer release. `entries` is left
    /// minimal (unlike the real columns) since the `Newer` state must never
    /// query it.
    fn newer_schema_connection() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_version (version INTEGER NOT NULL);
             INSERT INTO schema_version (version) VALUES (999);
             CREATE TABLE entries (id INTEGER PRIMARY KEY);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn opening_a_newer_schema_refuses_reads_and_writes_with_history_newer() {
        let mut store = Store::from_connection(newer_schema_connection()).unwrap();
        assert!(store.newer());
        assert_eq!(
            store.list(&favorites_query()).unwrap_err().to_string(),
            crate::ipc::HISTORY_NEWER
        );
        assert_eq!(
            store.get(1).unwrap_err().to_string(),
            crate::ipc::HISTORY_NEWER
        );
        assert_eq!(
            record_copy(
                &mut store,
                &InMemorySecretStore::default(),
                copied("new", false),
                None,
                10
            )
            .unwrap_err(),
            crate::ipc::HISTORY_NEWER
        );
    }

    #[test]
    fn security_stats_reports_history_newer() {
        let store = Store::from_connection(newer_schema_connection()).unwrap();
        let state = AppState {
            store: Mutex::new(store),
            secrets: Box::new(InMemorySecretStore::default()),
            flags: Arc::new(WatcherFlags::default()),
            settings: RwLock::new(Settings::default()),
            data_dir: std::env::temp_dir(),
        };
        assert_eq!(stats(&state).unwrap_err(), crate::ipc::HISTORY_NEWER);
    }

    #[test]
    fn reset_recovers_from_a_newer_schema() {
        let mut store = Store::from_connection(newer_schema_connection()).unwrap();
        reset_store(&mut store, &InMemorySecretStore::default(), false).unwrap();

        assert!(!store.newer());
        assert!(history(&store).is_empty());
        let id = store.record("fresh").unwrap().id;
        assert_eq!(history(&store)[0].content, "fresh");
        assert_eq!(history(&store)[0].id, id);
    }

    #[test]
    fn keychain_step_creates_the_key_and_encrypts_when_on() {
        let (mut store, secrets, id) = setup("plain text");
        keychain_step(&mut store, &secrets, false).unwrap();
        assert!(secrets.get("history-key").is_ok());
        assert!(!store.encrypted());

        keychain_step(&mut store, &secrets, true).unwrap();
        assert!(store.encrypted());
        assert!(store.has_encrypted_rows().unwrap());
        assert_eq!(store.get(id).unwrap().content, "plain text");
    }

    #[test]
    fn keychain_refusal_leaves_history_plain_and_unlocked() {
        let (mut store, _, id) = setup("plain text");
        assert!(keychain_step(&mut store, &BrokenSecretStore, true).is_err());
        assert!(!store.encrypted());
        assert!(!store.locked());
        assert_eq!(store.get(id).unwrap().content, "plain text");
    }

    #[test]
    fn evicted_secrets_leave_the_keychain() {
        let mut store = Store::open_in_memory().unwrap();
        let secrets = InMemorySecretStore::default();
        record_copy(&mut store, &secrets, copied("hunter2", true), None, 10).unwrap();
        assert_eq!(secrets.values_len(), 1);
        record_copy(&mut store, &secrets, copied("next", false), None, 1).unwrap();
        assert_eq!(history(&store).len(), 1);
        assert_eq!(secrets.values_len(), 0);
    }

    /// A store whose triggers log every content and hash ever written.
    fn store_logging_writes() -> (Store, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "khapun-secret-copy-{}-{}.db",
            std::process::id(),
            rand::random::<u64>()
        ));
        drop(Store::open(&path).unwrap());
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE written (value TEXT);
                 CREATE TRIGGER log_insert AFTER INSERT ON entries BEGIN
                     INSERT INTO written VALUES (new.content), (new.content_hash);
                 END;
                 CREATE TRIGGER log_update AFTER UPDATE ON entries BEGIN
                     INSERT INTO written VALUES (new.content), (new.content_hash);
                 END;",
            )
            .unwrap();
        (Store::open(&path).unwrap(), path)
    }

    fn written(path: &std::path::Path, value: &str) -> bool {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM written WHERE value = ?1)",
                [value],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn secret_copies_never_reach_the_database() {
        let (mut store, path) = store_logging_writes();
        let secrets = InMemorySecretStore::default();
        record_copy(&mut store, &secrets, copied("hunter2", true), None, 10).unwrap();
        record_copy(&mut store, &secrets, copied("plain copy", false), None, 10).unwrap();
        let entry = history(&store)[1].clone();
        assert!(entry.is_secret);
        assert_eq!(entry_text(&store, &secrets, entry.id).unwrap(), "hunter2");
        drop(store);

        assert!(written(&path, "plain copy"), "the triggers log writes");
        assert!(!written(&path, "hunter2"));
        assert!(!written(&path, &crate::store::content_hash("hunter2")));
        std::fs::remove_file(path).unwrap();
    }

    /// Records each step; the ones listed in `refuse` fail.
    #[derive(Default)]
    struct FakeSteps {
        refuse: Vec<&'static str>,
        calls: Vec<String>,
        saved: Option<Settings>,
    }

    impl FakeSteps {
        fn step(&mut self, call: String) -> Result<(), String> {
            let refused = self.refuse.contains(&call.as_str());
            self.calls.push(call);
            if refused {
                Err("refused".into())
            } else {
                Ok(())
            }
        }
    }

    impl SettingsSteps for FakeSteps {
        fn hotkeys(&mut self, settings: &Settings) -> Result<(), String> {
            self.step(format!("hotkeys {}", settings.hotkey_history))
        }
        fn autostart(&mut self, enabled: bool) -> Result<(), String> {
            self.step(format!("autostart {enabled}"))
        }
        fn save(&mut self, settings: &Settings) -> Result<(), String> {
            self.saved = Some(settings.clone());
            self.step("save".into())
        }
    }

    fn requested() -> Settings {
        Settings {
            hotkey_history: "CmdOrCtrl+Shift+H".into(),
            launch_at_login: true,
            encrypt_history: false,
            ..Settings::default()
        }
    }

    #[test]
    fn settings_apply_hotkeys_then_autostart_then_save_and_keep_encryption() {
        let mut steps = FakeSteps::default();
        let next = commit_settings(&mut steps, &Settings::default(), requested()).unwrap();
        assert_eq!(
            steps.calls,
            ["hotkeys CmdOrCtrl+Shift+H", "autostart true", "save"]
        );
        assert!(next.encrypt_history);
        assert!(steps.saved.unwrap().encrypt_history);
    }

    #[test]
    fn refused_hotkey_stops_before_autostart_and_save() {
        let mut steps = FakeSteps {
            refuse: vec!["hotkeys CmdOrCtrl+Shift+H"],
            ..Default::default()
        };
        assert!(commit_settings(&mut steps, &Settings::default(), requested()).is_err());
        assert_eq!(steps.calls, ["hotkeys CmdOrCtrl+Shift+H"]);
    }

    #[test]
    fn refused_autostart_restores_hotkeys_and_saves_nothing() {
        let mut steps = FakeSteps {
            refuse: vec!["autostart true"],
            ..Default::default()
        };
        assert!(commit_settings(&mut steps, &Settings::default(), requested()).is_err());
        assert_eq!(
            steps.calls,
            [
                "hotkeys CmdOrCtrl+Shift+H",
                "autostart true",
                "hotkeys CmdOrCtrl+Shift+V"
            ]
        );
        assert!(steps.saved.is_none());
    }

    #[test]
    fn failed_save_undoes_autostart_and_hotkeys() {
        let mut steps = FakeSteps {
            refuse: vec!["save"],
            ..Default::default()
        };
        assert!(commit_settings(&mut steps, &Settings::default(), requested()).is_err());
        assert_eq!(
            steps.calls,
            [
                "hotkeys CmdOrCtrl+Shift+H",
                "autostart true",
                "save",
                "autostart false",
                "hotkeys CmdOrCtrl+Shift+V"
            ]
        );
    }

    #[test]
    fn invalid_settings_touch_nothing() {
        let mut steps = FakeSteps::default();
        let bad = Settings {
            history_cap: 5,
            ..requested()
        };
        assert!(commit_settings(&mut steps, &Settings::default(), bad).is_err());
        assert!(steps.calls.is_empty());
    }
}
