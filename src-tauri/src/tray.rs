//! Tray icon and menu: Open History, Open Favorites, Pause capture,
//! Launch at login, Quit.

use std::sync::atomic::Ordering;

use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager, Wry,
};
use tauri_plugin_autostart::ManagerExt;

use crate::commands::AppState;
use crate::{show_window, FAVORITES_WINDOW, HISTORY_WINDOW};

const TRAY_ID: &str = "main";

/// The "Pause capture" item, kept so `set_paused` from the UI can update it.
struct PauseItem(CheckMenuItem<Wry>);

/// Pause or resume capture and reflect it in the tray (tooltip, title, check).
pub fn set_paused(app: &AppHandle, paused: bool) {
    app.state::<AppState>()
        .flags
        .paused
        .store(paused, Ordering::SeqCst);
    if let Some(item) = app.try_state::<PauseItem>() {
        let _ = item.0.set_checked(paused);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let (tooltip, title) = if paused {
            ("Khapun (capture paused)", Some("paused"))
        } else {
            ("Khapun", None)
        };
        let _ = tray.set_tooltip(Some(tooltip));
        let _ = tray.set_title(title);
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let open_history = MenuItem::with_id(app, "open-history", "Open History", true, None::<&str>)?;
    let open_favorites =
        MenuItem::with_id(app, "open-favorites", "Open Favorites", true, None::<&str>)?;
    let pause = CheckMenuItem::with_id(
        app,
        "pause-capture",
        "Pause capture",
        true,
        false,
        None::<&str>,
    )?;
    let autostart_on = app.autolaunch().is_enabled().unwrap_or(false);
    let launch_at_login = CheckMenuItem::with_id(
        app,
        "launch-at-login",
        "Launch at login",
        true,
        autostart_on,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit Khapun", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open_history,
            &open_favorites,
            &PredefinedMenuItem::separator(app)?,
            &pause,
            &launch_at_login,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    app.manage(PauseItem(pause.clone()));

    let icon = app
        .default_window_icon()
        .cloned()
        .expect("bundle.icon is set in tauri.conf.json");

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Khapun")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open-history" => show_window(app, HISTORY_WINDOW),
            "open-favorites" => show_window(app, FAVORITES_WINDOW),
            // The check item has already toggled itself; follow its state.
            "pause-capture" => set_paused(app, pause.is_checked().unwrap_or(false)),
            "launch-at-login" => {
                let manager = app.autolaunch();
                let want = launch_at_login.is_checked().unwrap_or(false);
                let result = if want {
                    manager.enable()
                } else {
                    manager.disable()
                };
                // Show the real state if the OS refused the change.
                let actual = manager.is_enabled().unwrap_or(false);
                if result.is_err() || actual != want {
                    let _ = launch_at_login.set_checked(actual);
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}
