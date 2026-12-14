//! Khapun core: tray, windows, global hotkeys and the IPC surface.
//! The WebView UI (`src/`) is a thin list view; everything stateful lives here.

pub mod classify;
pub mod clipboard_meta;
pub mod commands;
pub mod crypto;
pub mod frontmost;
pub mod hotkeys;
pub mod ipc;
#[cfg(target_os = "macos")]
mod macos;
pub mod media;
pub mod paste;
pub mod permissions;
pub mod secrets;
pub mod settings;
pub mod store;
pub mod tray;
pub mod watcher;
#[cfg(target_os = "linux")]
mod x11;

use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;

use commands::AppState;
use ipc::{Settings, WindowLabel};
use secrets::SecretStore;
use store::Store;
use watcher::WatcherFlags;

/// How often expired entries are dropped when a retention period is set.
const RETENTION_INTERVAL: Duration = Duration::from_secs(60 * 60);

pub const HISTORY_WINDOW: &str = "history";
pub const FAVORITES_WINDOW: &str = "favorites";
pub const SETTINGS_WINDOW: &str = "settings";
pub const WELCOME_WINDOW: &str = "welcome";

pub(crate) fn show_window(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        center_on_cursor_monitor(app, &window);
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Centre `window` in the work area of the monitor under the mouse cursor,
/// so it opens on the display the user is looking at.
fn center_on_cursor_monitor(app: &AppHandle, window: &tauri::WebviewWindow) {
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let Ok(Some(monitor)) = app.monitor_from_point(cursor.x, cursor.y) else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let area = monitor.work_area();
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let y = area.position.y + (area.size.height as i32 - size.height as i32) / 2;
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

/// Hide the window when it is the active one, otherwise bring it up.
pub(crate) fn toggle_window(app: &AppHandle, label: &str) {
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

/// Register the hotkeys from settings and return the settings with the
/// hotkeys actually in effect. If the OS refuses them (another app took
/// one), fall back to the defaults so History can still be opened; the
/// settings file is left alone, Settings shows what is active.
fn register_hotkeys(app: &AppHandle, settings: Settings) -> Settings {
    let Err(err) = hotkeys::apply(app, &settings) else {
        return settings;
    };
    eprintln!("khapun: hotkeys from settings not registered: {err}");
    let defaults = Settings::default();
    let effective = Settings {
        hotkey_history: defaults.hotkey_history,
        hotkey_favorites: defaults.hotkey_favorites,
        hotkey_paste_last: defaults.hotkey_paste_last,
        ..settings
    };
    if let Err(err) = hotkeys::apply(app, &effective) {
        eprintln!("khapun: default hotkeys not registered: {err}");
    }
    effective
}

/// Open the history database in `dir` (creating the dir) with the History cap
/// and encryption from `settings`. Before onboarding the keychain is left
/// alone (its prompt belongs to the Permissions step) unless rows are
/// already encrypted. A refused key leaves new History unencrypted (the
/// setting stays on); a missing or wrong key for encrypted rows locks it.
fn open_store(
    dir: &Path,
    settings: &Settings,
    secrets: &dyn SecretStore,
) -> Result<Store, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let mut store = Store::open(dir.join("khapun.db"))?;
    store.set_media_dir(dir.join("media"));
    std::fs::create_dir_all(dir.join("media"))?;
    store.set_cap(settings.history_cap as usize);
    if settings.onboarded || store.has_encrypted_rows()? {
        // Also encrypts rows from before encryption existed, or decrypts
        // rows left from when it was on.
        if let Err(err) = commands::unlock_and_apply(&mut store, secrets, settings.encrypt_history)
        {
            eprintln!("khapun: history encryption setting not applied: {err}");
        }
    }
    Ok(store)
}

/// Record each new clipboard text (as a secret when the watcher says so),
/// trim History to the cap, and notify windows.
fn start_watcher(app: &AppHandle, flags: Arc<WatcherFlags>) {
    let app = app.clone();
    watcher::spawn_with_new_text(flags, move |new| {
        let state = app.state::<AppState>();
        let Ok(mut store) = state.store.lock() else {
            eprintln!("khapun: copy not recorded: the history database is unavailable");
            return;
        };
        let cap = state.settings().history_cap as usize;
        let recorded = commands::record_copy(&mut store, state.secrets.as_ref(), new, cap);
        drop(store);
        match recorded {
            Ok(()) => commands::notify_changed(&app),
            Err(err) => eprintln!("khapun: copy not recorded: {err}"),
        }
    });
}

/// Drop expired entries now and then every [`RETENTION_INTERVAL`].
fn start_retention(app: &AppHandle) {
    let app = app.clone();
    thread::Builder::new()
        .name("khapun-retention".into())
        .spawn(move || loop {
            commands::apply_retention(&app);
            thread::sleep(RETENTION_INTERVAL);
        })
        .expect("failed to start the retention thread");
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
            commands::get_settings,
            commands::set_settings,
            commands::permission_status,
            commands::open_permission,
            commands::complete_onboarding,
            commands::clear_history,
            commands::reset_history,
            commands::security_stats,
            commands::set_encryption,
            commands::paste_last,
            commands::open_window,
            commands::open_entry,
            commands::reveal_entry,
            commands::media_stats,
            commands::clear_images,
        ])
        .setup(|app| {
            // Tray-only app: no Dock icon, no app menu.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle();
            let data_dir = handle.path().app_data_dir()?;
            let settings = settings::load(&data_dir);
            let flags = Arc::new(WatcherFlags::default());
            flags.update_config(commands::watcher_config(&settings));
            let secrets = secrets::KeyringStore;
            let store = open_store(&data_dir, &settings, &secrets)?;
            let settings = register_hotkeys(handle, settings);
            app.manage(AppState {
                store: Mutex::new(store),
                secrets: Box::new(secrets),
                flags: flags.clone(),
                settings: RwLock::new(settings.clone()),
                data_dir,
            });
            // Setup runs on the main thread, as AppKit requires.
            #[cfg(target_os = "macos")]
            macos::configure_windows(handle);
            tray::build(handle)?;
            start_watcher(handle, flags);
            start_retention(handle);
            if !settings.onboarded {
                commands::open(handle, WindowLabel::Welcome);
            }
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
