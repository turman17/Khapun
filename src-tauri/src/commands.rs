//! `#[tauri::command]` handlers: the IPC surface listed in `ipc.rs`.
//! Each one locks the store, does one thing, and tells every window to
//! re-query when the list changed. Errors become user-explainable strings here.

use std::sync::{Arc, Mutex, MutexGuard};

use tauri::{AppHandle, Emitter, State};

use crate::ipc::{Entry, ListQuery, MoveDirection, PasteOutcome, Separator, HISTORY_CHANGED};
use crate::store::{Store, StoreError};
use crate::tray;
use crate::watcher::WatcherFlags;

/// Managed app state shared by commands, the tray and the watcher thread.
pub struct AppState {
    pub store: Mutex<Store>,
    pub flags: Arc<WatcherFlags>,
}

impl AppState {
    pub fn store(&self) -> Result<MutexGuard<'_, Store>, String> {
        self.store
            .lock()
            .map_err(|_| "history database is unavailable; restart Khapun".to_string())
    }
}

/// Tell every window that the history or favorites changed.
pub fn notify_changed(app: &AppHandle) {
    let _ = app.emit(HISTORY_CHANGED, ());
}

fn to_ipc(err: StoreError) -> String {
    err.to_string()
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
    state.store()?.delete(id).map_err(to_ipc)?;
    notify_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn set_paused(app: AppHandle, paused: bool) {
    tray::set_paused(&app, paused);
}

// TODO(A6 part 2): wire to secrets.rs once A5 lands.
#[tauri::command]
pub fn set_secret(id: i64, secret: bool) -> Result<Entry, String> {
    let _ = (id, secret);
    Err("set_secret is not wired yet".into())
}

// TODO(A6 part 2): wire to secrets.rs once A5 lands.
#[tauri::command]
pub fn reveal_secret(id: i64) -> Result<String, String> {
    let _ = id;
    Err("reveal_secret is not wired yet".into())
}

// TODO(A6 part 2): wire to paste.rs once A4 lands.
#[tauri::command]
pub fn paste_entries(ids: Vec<i64>, separator: Separator) -> Result<PasteOutcome, String> {
    let _ = (ids, separator);
    Err("paste_entries is not wired yet".into())
}

// TODO(A6 part 2): wire to paste.rs once A4 lands.
#[tauri::command]
pub fn open_accessibility_settings() -> Result<(), String> {
    Err("open_accessibility_settings is not wired yet".into())
}
