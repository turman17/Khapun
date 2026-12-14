//! Khapun core: tray, windows, global hotkeys and the IPC surface.
//! The WebView UI (`src/`) is a thin list view; everything stateful lives here.

pub mod commands; // A6: full #[tauri::command] set
pub mod ipc;
pub mod paste; // A4: join + synthesized paste
pub mod secrets; // A5: keychain-backed content
pub mod store; // A2: SQLite entries
pub mod tray;
pub mod watcher; // A3: clipboard polling // A6: tray menu incl. Pause capture / Launch at login

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager, RunEvent, WindowEvent,
};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use ipc::{Entry, ListQuery};

pub const HISTORY_WINDOW: &str = "history";
pub const FAVORITES_WINDOW: &str = "favorites";

/// "CmdOrCtrl": Command on macOS, Control elsewhere.
#[cfg(target_os = "macos")]
const PRIMARY: Modifiers = Modifiers::SUPER;
#[cfg(not(target_os = "macos"))]
const PRIMARY: Modifiers = Modifiers::CONTROL;

/// Placeholder so the IPC round trip works end to end; A6 replaces it with
/// the store-backed implementation in `commands.rs`.
#[tauri::command]
fn list_entries(query: ListQuery) -> Vec<Entry> {
    let _ = query;
    Vec::new()
}

fn show_window(app: &AppHandle, label: &str) {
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

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open_history = MenuItem::with_id(app, "open-history", "Open History", true, None::<&str>)?;
    let open_favorites =
        MenuItem::with_id(app, "open-favorites", "Open Favorites", true, None::<&str>)?;
    // TODO(A6): "Pause capture" (checkbox, reflected in the icon) and "Launch at login".
    let quit = MenuItem::with_id(app, "quit", "Quit Khapun", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open_history,
            &open_favorites,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let icon = app
        .default_window_icon()
        .cloned()
        .expect("bundle.icon is set in tauri.conf.json");

    TrayIconBuilder::with_id("main")
        .icon(icon)
        .tooltip("Khapun")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open-history" => show_window(app, HISTORY_WINDOW),
            "open-favorites" => show_window(app, FAVORITES_WINDOW),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![list_entries])
        .setup(|app| {
            // Tray-only app: no Dock icon, no app menu.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle();
            register_shortcuts(handle)?;
            build_tray(handle)?;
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
