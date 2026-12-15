//! Tray icon and menu: (Update to X…,) Open History, Open Favorites,
//! Settings…, Welcome tour, Pause capture, Launch at login, Quit.

use std::sync::atomic::Ordering;
use std::sync::Mutex;

use tauri::{
    image::Image,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Manager, Wry,
};
use tauri_plugin_autostart::ManagerExt;

use crate::commands::{self, AppState};
use crate::ipc::WindowLabel;
use crate::{show_window, updater, FAVORITES_WINDOW, HISTORY_WINDOW};

const TRAY_ID: &str = "main";

/// The "Pause capture" item, kept so `set_paused` from the UI can update it.
struct PauseItem(CheckMenuItem<Wry>);

/// The "Launch at login" item, kept so Settings can update it.
struct LaunchItem(CheckMenuItem<Wry>);

/// The "Update to X…" item and its separator, at the top of the menu only
/// while an update is available (menu items cannot be hidden).
struct UpdateItem {
    menu: Menu<Wry>,
    item: MenuItem<Wry>,
    separator: PredefinedMenuItem<Wry>,
    shown: Mutex<bool>,
}

/// Show "Update to `version`…" at the top of the menu, or remove it (`None`).
pub fn set_update(app: &AppHandle, version: Option<&str>) {
    let Some(update) = app.try_state::<UpdateItem>() else {
        return;
    };
    let mut shown = update.shown.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(version) = version {
        let _ = update.item.set_text(format!("Update to {version}…"));
    }
    match (version.is_some(), *shown) {
        (true, false) => {
            *shown = update
                .menu
                .insert_items(&[&update.item, &update.separator], 0)
                .is_ok();
        }
        (false, true) => {
            let _ = update.menu.remove(&update.item);
            let _ = update.menu.remove(&update.separator);
            *shown = false;
        }
        _ => {}
    }
}

/// Reflect the launch-at-login state changed from Settings.
pub fn set_launch_at_login(app: &AppHandle, enabled: bool) {
    if let Some(item) = app.try_state::<LaunchItem>() {
        let _ = item.0.set_checked(enabled);
    }
}

/// The normal tray icon and its dimmed "paused" variant.
struct TrayIcons {
    normal: Image<'static>,
    paused: Image<'static>,
}

/// RGBA pixels with alpha halved: the same icon, visibly faded.
fn dim(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .flat_map(|px| [px[0], px[1], px[2], px[3] / 2])
        .collect()
}

/// The tray icon bitmap: a monochrome template on macOS (adapts to light/dark
/// menu bars), the colour app icon elsewhere (template icons are macOS only).
#[cfg(target_os = "macos")]
fn tray_icon() -> Image<'static> {
    tauri::include_image!("icons/tray.png")
}

#[cfg(not(target_os = "macos"))]
fn tray_icon() -> Image<'static> {
    tauri::include_image!("icons/32x32.png")
}

/// Pause or resume capture and reflect it in the tray (icon, tooltip, title, check).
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
        if let Some(icons) = app.try_state::<TrayIcons>() {
            let icon = if paused { &icons.paused } else { &icons.normal };
            let _ = tray.set_icon_templated(Some(icon.clone()));
        }
        let _ = tray.set_tooltip(Some(tooltip));
        let _ = tray.set_title(title);
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let open_history = MenuItem::with_id(app, "open-history", "Open History", true, None::<&str>)?;
    let open_favorites =
        MenuItem::with_id(app, "open-favorites", "Open Favorites", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "open-settings", "Settings…", true, None::<&str>)?;
    let welcome = MenuItem::with_id(app, "open-welcome", "Welcome tour", true, None::<&str>)?;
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
            &settings,
            &welcome,
            &PredefinedMenuItem::separator(app)?,
            &pause,
            &launch_at_login,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    app.manage(UpdateItem {
        menu: menu.clone(),
        item: MenuItem::with_id(app, "install-update", "Update…", true, None::<&str>)?,
        separator: PredefinedMenuItem::separator(app)?,
        shown: Mutex::new(false),
    });
    app.manage(PauseItem(pause.clone()));
    app.manage(LaunchItem(launch_at_login.clone()));

    let icon = tray_icon();
    let paused_icon = Image::new_owned(dim(icon.rgba()), icon.width(), icon.height());
    app.manage(TrayIcons {
        normal: icon.clone(),
        paused: paused_icon,
    });

    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(icon)
        .tooltip("Khapun")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "install-update" => {
                if let Err(err) = updater::install(app) {
                    eprintln!("khapun: update not installed: {err}");
                }
            }
            "open-history" => show_window(app, HISTORY_WINDOW),
            "open-favorites" => show_window(app, FAVORITES_WINDOW),
            "open-settings" => commands::open(app, WindowLabel::Settings),
            "open-welcome" => commands::open(app, WindowLabel::Welcome),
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
                commands::launch_at_login_changed(app, actual);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dim_halves_alpha_only() {
        assert_eq!(
            dim(&[10, 20, 30, 255, 1, 2, 3, 0]),
            [10, 20, 30, 127, 1, 2, 3, 0]
        );
    }
}
