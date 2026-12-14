//! Khapun core: tray, windows, global hotkeys and the IPC surface.
//! The WebView UI (`src/`) is a thin list view; everything stateful lives here.

pub mod clipboard_meta;
pub mod commands;
pub mod crypto;
pub mod frontmost;
pub mod hotkeys;
pub mod ipc;
pub mod paste;
pub mod permissions;
pub mod secrets;
pub mod settings;
pub mod store;
pub mod tray;
pub mod watcher;

use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use commands::AppState;
use store::{Store, HISTORY_CAP};
use watcher::WatcherFlags;

pub const HISTORY_WINDOW: &str = "history";
pub const FAVORITES_WINDOW: &str = "favorites";

/// "CmdOrCtrl": Command on macOS, Control elsewhere.
#[cfg(target_os = "macos")]
const PRIMARY: Modifiers = Modifiers::SUPER;
#[cfg(not(target_os = "macos"))]
const PRIMARY: Modifiers = Modifiers::CONTROL;

pub(crate) fn show_window(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Hide the window when it is the active one, otherwise bring it up.
fn toggle_window(app: &AppHandle, label: &str) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let visible = window.is_visible().unwrap_or(false);
    let focused = window.is_focused().unwrap_or(false);
    if visible && focused {
        let _ = window.hide();
    } else {
        show_window(app, label);
    }
}

fn register_shortcuts(app: &AppHandle) -> Result<(), tauri_plugin_global_shortcut::Error> {
    let shortcuts = app.global_shortcut();
    let history = Shortcut::new(Some(PRIMARY | Modifiers::SHIFT), Code::KeyV);
    let favorites = Shortcut::new(Some(PRIMARY | Modifiers::SHIFT), Code::KeyF);
    shortcuts.on_shortcut(history, |app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            toggle_window(app, HISTORY_WINDOW);
        }
    })?;
    shortcuts.on_shortcut(favorites, |app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            toggle_window(app, FAVORITES_WINDOW);
        }
    })?;
    Ok(())
}

/// Open the history database under the app data dir, creating the dir.
fn open_store(app: &AppHandle) -> Result<Store, Box<dyn std::error::Error>> {
    let dir = app.path().app_data_dir()?;
    std::fs::create_dir_all(&dir)?;
    Ok(Store::open(dir.join("khapun.db"))?)
}

/// Record each new clipboard text, trim History to the cap, and notify windows.
fn start_watcher(app: &AppHandle, flags: Arc<WatcherFlags>) {
    let app = app.clone();
    watcher::spawn(flags, move |text, source_app| {
        let state = app.state::<AppState>();
        let Ok(mut store) = state.store.lock() else {
            return;
        };
        let recorded = store
            .record_with_source_app(&text, source_app.as_deref())
            .and_then(|_| store.evict(HISTORY_CAP));
        drop(store);
        if recorded.is_ok() {
            commands::notify_changed(&app);
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            commands::list_entries,
            commands::toggle_favorite,
            commands::set_label,
            commands::move_entry,
            commands::delete_entry,
            commands::set_paused,
            commands::set_secret,
            commands::reveal_secret,
            commands::paste_entries,
            commands::copy_entries,
            commands::open_accessibility_settings,
        ])
        .setup(|app| {
            // Tray-only app: no Dock icon, no app menu.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle();
            let flags = Arc::new(WatcherFlags::default());
            app.manage(AppState {
                store: Mutex::new(open_store(handle)?),
                secrets: Box::new(secrets::KeyringStore),
                flags: flags.clone(),
            });
            register_shortcuts(handle)?;
            tray::build(handle)?;
            start_watcher(handle, flags);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // The history popup disappears as soon as it loses focus.
            WindowEvent::Focused(false) if window.label() == HISTORY_WINDOW => {
                let _ = window.hide();
            }
            // Closing a window only hides it; the tray and hotkeys bring it back.
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while building Khapun")
        .run(|_app, event| {
            // Keep running with every window hidden; only Quit exits.
            if let RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}
