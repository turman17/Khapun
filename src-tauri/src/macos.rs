//! macOS window behaviour: History and Favorites show up on the active Space,
//! including over full-screen apps, instead of switching back to the desktop.

use objc2_app_kit::{
    NSFloatingWindowLevel, NSPopUpMenuWindowLevel, NSWindow, NSWindowCollectionBehavior,
    NSWindowLevel,
};
use tauri::{AppHandle, Manager};

use crate::{FAVORITES_WINDOW, HISTORY_WINDOW};

/// Let the popups join full-screen Spaces. Must run on the main thread.
pub fn configure_windows(app: &AppHandle) {
    // The popup sits above everything, like a menu, on every Space.
    // `CanJoinAllSpaces` and `MoveToActiveSpace` are mutually exclusive
    // (AppKit throws when both are set).
    configure(
        app,
        HISTORY_WINDOW,
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
        NSPopUpMenuWindowLevel,
    );
    // Favorites stays a normal window but follows the user to the active Space.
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
    let Some(ptr) = app
        .get_webview_window(label)
        .and_then(|window| window.ns_window().ok())
    else {
        return;
    };
    // SAFETY: Tauri returns the window's live NSWindow, which the webview
    // window keeps alive; we are on the main thread (see the caller).
    let window = unsafe { &*ptr.cast::<NSWindow>() };
    window.setCollectionBehavior(behavior);
    window.setLevel(level);
    window.setHidesOnDeactivate(false);
}
