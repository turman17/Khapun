//! Global hotkeys from the accelerator strings in `Settings`. `apply` swaps
//! the whole set at once and puts the previous set back when the OS refuses
//! one of the new shortcuts, so a failed change never leaves the user without
//! a way to open History.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::ipc::Settings;
use crate::settings::{self, SettingsError};
use crate::{commands, toggle_window, FAVORITES_WINDOW, HISTORY_WINDOW};

/// Some platforms report one key press twice; presses closer than this are one.
const DEBOUNCE: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    History,
    Favorites,
    PasteLast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub action: Action,
    /// camelCase settings field, used in error messages.
    pub field: &'static str,
    pub shortcut: Shortcut,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HotkeyError {
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },
    #[error("{0} already in use")]
    InUse(&'static str),
}

/// The bindings `settings` asks for, parsed.
pub fn bindings(settings: &Settings) -> Result<Vec<Binding>, HotkeyError> {
    settings::hotkey_fields(settings)
        .into_iter()
        .map(|(field, accelerator)| {
            let shortcut = settings::parse_hotkey(field, accelerator).map_err(|err| match err {
                SettingsError::Invalid { field, reason } => HotkeyError::Invalid { field, reason },
                other => HotkeyError::Invalid {
                    field,
                    reason: other.to_string(),
                },
            })?;
            let action = match field {
                "hotkeyHistory" => Action::History,
                "hotkeyFavorites" => Action::Favorites,
                _ => Action::PasteLast,
            };
            Ok(Binding {
                action,
                field,
                shortcut,
            })
        })
        .collect()
}

/// The OS side of registration, behind a trait so `swap` is testable.
pub trait Registrar {
    fn unregister_all(&mut self);
    /// `false` when the OS (or another app) refuses the shortcut.
    fn register(&mut self, binding: Binding) -> bool;
}

/// Replace `active` with `next`. On the first refusal, restore `active` and
/// name the field that failed.
pub fn swap(
    registrar: &mut dyn Registrar,
    active: &[Binding],
    next: &[Binding],
) -> Result<(), HotkeyError> {
    registrar.unregister_all();
    for binding in next {
        if !registrar.register(*binding) {
            registrar.unregister_all();
            for previous in active {
                let _ = registrar.register(*previous);
            }
            return Err(HotkeyError::InUse(binding.field));
        }
    }
    Ok(())
}

/// `true` when `action` may fire now; records the time when it does.
fn debounced(last_fired: &mut HashMap<Action, Instant>, action: Action, now: Instant) -> bool {
    match last_fired.get(&action) {
        Some(&last) if now.duration_since(last) < DEBOUNCE => false,
        _ => {
            last_fired.insert(action, now);
            true
        }
    }
}

/// Bindings currently registered with the OS and when each action last fired.
#[derive(Default)]
struct Active {
    bindings: Mutex<Vec<Binding>>,
    last_fired: Mutex<HashMap<Action, Instant>>,
}

struct PluginRegistrar<'a>(&'a AppHandle);

impl Registrar for PluginRegistrar<'_> {
    fn unregister_all(&mut self) {
        let _ = self.0.global_shortcut().unregister_all();
    }

    fn register(&mut self, binding: Binding) -> bool {
        let action = binding.action;
        self.0
            .global_shortcut()
            .on_shortcut(binding.shortcut, move |app, _shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    fire(app, action);
                }
            })
            .is_ok()
    }
}

fn fire(app: &AppHandle, action: Action) {
    let Some(active) = app.try_state::<Active>() else {
        return;
    };
    let mut last_fired = active.last_fired.lock().unwrap_or_else(|e| e.into_inner());
    if !debounced(&mut last_fired, action, Instant::now()) {
        return;
    }
    drop(last_fired);
    match action {
        Action::History => toggle_window(app, HISTORY_WINDOW),
        Action::Favorites => toggle_window(app, FAVORITES_WINDOW),
        // Handlers run on the main thread; pasting blocks on it, so go elsewhere.
        Action::PasteLast => {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let _ = commands::paste_last_entry(&app);
            });
        }
    }
}

/// Register the hotkeys from `settings`, replacing the current ones. On
/// failure the previous hotkeys stay active.
pub fn apply(app: &AppHandle, settings: &Settings) -> Result<(), HotkeyError> {
    let next = bindings(settings)?;
    if app.try_state::<Active>().is_none() {
        app.manage(Active::default());
    }
    let active = app.state::<Active>();
    let mut current = active.bindings.lock().unwrap_or_else(|e| e.into_inner());
    swap(&mut PluginRegistrar(app), &current, &next)?;
    *current = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers anything except the shortcuts listed as taken by other apps.
    #[derive(Default)]
    struct FakeRegistrar {
        taken: Vec<Shortcut>,
        registered: Vec<Binding>,
    }

    impl Registrar for FakeRegistrar {
        fn unregister_all(&mut self) {
            self.registered.clear();
        }
        fn register(&mut self, binding: Binding) -> bool {
            if self.taken.contains(&binding.shortcut) {
                return false;
            }
            self.registered.push(binding);
            true
        }
    }

    fn with_history(accelerator: &str) -> Settings {
        Settings {
            hotkey_history: accelerator.into(),
            ..Settings::default()
        }
    }

    #[test]
    fn bindings_follow_settings() {
        let settings = Settings {
            hotkey_paste_last: Some("CmdOrCtrl+Alt+V".into()),
            ..Settings::default()
        };
        let actions: Vec<_> = bindings(&settings)
            .unwrap()
            .iter()
            .map(|b| (b.action, b.field))
            .collect();
        assert_eq!(
            actions,
            [
                (Action::History, "hotkeyHistory"),
                (Action::Favorites, "hotkeyFavorites"),
                (Action::PasteLast, "hotkeyPasteLast"),
            ]
        );
        assert_eq!(bindings(&Settings::default()).unwrap().len(), 2);
    }

    #[test]
    fn invalid_accelerator_names_the_field() {
        assert!(matches!(
            bindings(&with_history("Shift+Bogus")),
            Err(HotkeyError::Invalid {
                field: "hotkeyHistory",
                ..
            })
        ));
    }

    #[test]
    fn swap_registers_the_new_set() {
        let old = bindings(&Settings::default()).unwrap();
        let new = bindings(&with_history("CmdOrCtrl+Shift+H")).unwrap();
        let mut registrar = FakeRegistrar::default();
        swap(&mut registrar, &[], &old).unwrap();

        swap(&mut registrar, &old, &new).unwrap();
        assert_eq!(registrar.registered, new);
    }

    #[test]
    fn refused_shortcut_restores_the_previous_set() {
        let old = bindings(&Settings::default()).unwrap();
        let new = bindings(&with_history("CmdOrCtrl+Shift+H")).unwrap();
        let mut registrar = FakeRegistrar {
            taken: vec![new[0].shortcut],
            ..Default::default()
        };
        swap(&mut registrar, &[], &old).unwrap();

        let err = swap(&mut registrar, &old, &new).unwrap_err();
        assert_eq!(err, HotkeyError::InUse("hotkeyHistory"));
        assert_eq!(err.to_string(), "hotkeyHistory already in use");
        assert_eq!(registrar.registered, old);
    }

    #[test]
    fn double_fire_within_debounce_is_dropped() {
        let mut last = HashMap::new();
        let t0 = Instant::now();
        assert!(debounced(&mut last, Action::History, t0));
        assert!(!debounced(
            &mut last,
            Action::History,
            t0 + Duration::from_millis(100)
        ));
        // Another action is independent.
        assert!(debounced(
            &mut last,
            Action::Favorites,
            t0 + Duration::from_millis(100)
        ));
        assert!(debounced(
            &mut last,
            Action::History,
            t0 + Duration::from_millis(200)
        ));
    }
}
