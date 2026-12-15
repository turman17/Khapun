//! macOS window behaviour: History and Favorites are non-activating panels,
//! so they show up over full-screen apps on the active Space and take key
//! focus without activating Khapun (the app underneath stays frontmost).

use objc2_app_kit::{
    NSFloatingWindowLevel, NSPopUpMenuWindowLevel, NSRunningApplication,
    NSWindowCollectionBehavior, NSWindowLevel, NSWindowStyleMask,
};
use tauri::{AppHandle, Manager};
use tauri_nspanel::{tauri_panel, WebviewWindowExt};

use crate::{FAVORITES_WINDOW, HISTORY_WINDOW};

tauri_panel! {
    panel!(KhapunPanel {
        config: {
            // Typing in the filter box needs key focus.
            can_become_key_window: true,
            is_floating_panel: true
        }
    })
}

/// Whether `label` is one of the windows turned into a panel.
pub fn is_panel(label: &str) -> bool {
    label == HISTORY_WINDOW || label == FAVORITES_WINDOW
}

/// Whether Khapun is the active app (a normal window such as Settings has
/// focus), as opposed to a panel being key over another app.
pub fn is_active() -> bool {
    NSRunningApplication::currentApplication().isActive()
}

/// Turn History and Favorites into panels. Must run on the main thread.
pub fn configure_windows(app: &AppHandle) {
    // The popup sits above everything, like a menu, on every Space.
    // `CanJoinAllSpaces` and `MoveToActiveSpace` are mutually exclusive
    // (AppKit throws when both are set).
    configure(
        app,
        HISTORY_WINDOW,
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
        NSPopUpMenuWindowLevel,
    );
    // Favorites stays open while the user works, so it follows them to the
    // active Space instead of sitting on every Space.
    configure(
        app,
        FAVORITES_WINDOW,
        NSWindowCollectionBehavior::MoveToActiveSpace
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
        NSFloatingWindowLevel,
    );
}

fn configure(
    app: &AppHandle,
    label: &str,
    behavior: NSWindowCollectionBehavior,
    level: NSWindowLevel,
) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let panel = match window.to_panel::<KhapunPanel>() {
        Ok(panel) => panel,
        Err(err) => {
            eprintln!("khapun: {label} window not converted to a panel: {err}");
            return;
        }
    };
    if let Err(err) = panel.add_style_mask(NSWindowStyleMask::NonactivatingPanel) {
        eprintln!("khapun: {label} panel stays activating: {err}");
    }
    panel.set_collection_behavior(behavior);
    panel.set_level(level as i64);
    panel.set_hides_on_deactivate(false);
    panel.set_becomes_key_only_if_needed(false);
}
