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
pub mod updater;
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
        // A macOS panel becomes key on show without activating Khapun;
        // activating would pull the user out of a full-screen app's Space.
        #[cfg(target_os = "macos")]
        if macos::is_panel(label) {
            return;
        }
        let _ = window.set_focus();
    }
}

/// Centre `window` in the work area of the monitor under the mouse cursor,
/// so it opens on the display the user is looking at. The window's size is
/// taken in logical units (its current monitor may have another scale) and
/// laid out at the target monitor's scale.
fn center_on_cursor_monitor(app: &AppHandle, window: &tauri::WebviewWindow) {
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let Ok(Some(monitor)) = app.monitor_from_point(cursor.x, cursor.y) else {
        return;
    };
    let (Ok(size), Ok(window_scale)) = (window.outer_size(), window.scale_factor()) else {
        return;
    };
    let size = size.to_logical::<f64>(window_scale);
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let (x, y) = centered(
        (f64::from(area.position.x), f64::from(area.position.y)),
        (f64::from(area.size.width), f64::from(area.size.height)),
        (size.width, size.height),
        scale,
    );
    // macOS positions windows in points; a physical position would be
    // converted with the scale of the monitor the window is on now.
    #[cfg(target_os = "macos")]
    let _ = window.set_position(tauri::LogicalPosition::new(x / scale, y / scale));
    #[cfg(not(target_os = "macos"))]
    let _ = window.set_position(tauri::PhysicalPosition::new(
        x.round() as i32,
        y.round() as i32,
    ));
}

/// Top-left corner, in the monitor's physical pixels, of a window of
/// `logical` size centred in the work area at `scale`.
fn centered(position: (f64, f64), area: (f64, f64), logical: (f64, f64), scale: f64) -> (f64, f64) {
    (
        position.0 + (area.0 - logical.0 * scale) / 2.0,
        position.1 + (area.1 - logical.1 * scale) / 2.0,
    )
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
/// A file written by a newer Khapun opens in the `Newer` state instead of
/// failing; nothing else is read from or written to it.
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
    if store.newer() {
        // The file's structure is unknown; nothing else touches it until
        // `reset_history` recreates it at the current schema.
        return Ok(store);
    }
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
        // Encode an image before taking the store lock the windows wait on.
        let saved = match commands::save_image(&state.data_dir.join("media"), &new) {
            Ok(saved) => saved,
            Err(err) => {
                eprintln!("khapun: copy not recorded: {err}");
                return;
            }
        };
        let Ok(mut store) = state.store.lock() else {
            eprintln!("khapun: copy not recorded: the history database is unavailable");
            return;
        };
        let cap = state.settings().history_cap as usize;
        let recorded = commands::record_copy(&mut store, state.secrets.as_ref(), new, saved, cap);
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
    // Before any other thread exists (see `store::init_local_offset`).
    store::init_local_offset();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_nspanel::init());
    builder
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
            commands::reset_accessibility,
            commands::restart_app,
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
            commands::update_state,
            commands::check_update,
            commands::install_update,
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
            let newer = store.newer();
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
            app.manage(updater::Updates::new(updater::configured(handle)));
            tray::build(handle)?;
            start_watcher(handle, flags);
            start_retention(handle);
            updater::start_schedule(handle);
            if !newer {
                commands::schedule_thumbnail_backfill(handle.clone());
            }
            if newer {
                // Nothing works until the user resets; show History so they
                // see the panel explaining why instead of an empty tray app.
                commands::open(handle, WindowLabel::History);
            } else if !settings.onboarded {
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

#[cfg(test)]
mod tests {
    use super::centered;

    #[test]
    fn centres_at_the_target_monitors_scale() {
        // A 400x300 pt window on a 1x 1920x1080 display right of a 2x laptop.
        assert_eq!(
            centered((2880.0, 0.0), (1920.0, 1080.0), (400.0, 300.0), 1.0),
            (3640.0, 390.0)
        );
        // The same window on the 2x laptop (1440x900 pt work area).
        assert_eq!(
            centered((0.0, 0.0), (2880.0, 1800.0), (400.0, 300.0), 2.0),
            (1040.0, 600.0)
        );
    }
}
