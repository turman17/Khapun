//! User preferences: `settings.json` in the app data dir, loaded once at start
//! into `AppState` and rewritten by `set_settings`. A missing or unreadable
//! file falls back to defaults; a broken one is kept aside as `settings.json.bad`.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::{fs, io};

use tauri_plugin_global_shortcut::Shortcut;

use crate::ipc::Settings;

pub const FILE_NAME: &str = "settings.json";
pub const HISTORY_CAP_RANGE: std::ops::RangeInclusive<u32> = 100..=2000;
pub const RETENTION_DAYS_RANGE: std::ops::RangeInclusive<u32> = 1..=3650;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// `field` is the camelCase name the UI knows (e.g. `hotkeyHistory`).
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },
    #[error("could not save settings: {0}")]
    Io(#[from] io::Error),
    #[error("could not save settings: {0}")]
    Json(#[from] serde_json::Error),
}

fn invalid(field: &'static str, reason: impl Into<String>) -> SettingsError {
    SettingsError::Invalid {
        field,
        reason: reason.into(),
    }
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// Settings from `dir`, or defaults when the file is missing or broken.
/// A file that does not parse or validate is renamed to `settings.json.bad`
/// so the next save does not silently destroy what the user had.
pub fn load(dir: &Path) -> Settings {
    let file = path(dir);
    let Ok(text) = fs::read_to_string(&file) else {
        return Settings::default();
    };
    let parsed = serde_json::from_str::<Settings>(&text)
        .ok()
        .and_then(|settings| validate(settings).ok());
    match parsed {
        Some(settings) => settings,
        None => {
            let _ = fs::rename(&file, dir.join(format!("{FILE_NAME}.bad")));
            Settings::default()
        }
    }
}

/// Write atomically: a crash mid-write leaves the old file, not half a file.
pub fn save(dir: &Path, settings: &Settings) -> Result<(), SettingsError> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE_NAME}.tmp"));
    fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    fs::rename(&tmp, path(dir))?;
    Ok(())
}

/// A global shortcut from an accelerator string; it must have a modifier,
/// or it would swallow a plain key everywhere.
pub fn parse_hotkey(field: &'static str, accelerator: &str) -> Result<Shortcut, SettingsError> {
    let shortcut = Shortcut::from_str(accelerator.trim())
        .map_err(|_| invalid(field, format!("\"{accelerator}\" is not a valid shortcut")))?;
    if shortcut.mods.is_empty() {
        return Err(invalid(field, "a shortcut needs a modifier key"));
    }
    Ok(shortcut)
}

/// Check every field and return the normalized settings (trimmed strings,
/// empty optional hotkey as `None`, blank ignored apps dropped).
pub fn validate(mut settings: Settings) -> Result<Settings, SettingsError> {
    if !HISTORY_CAP_RANGE.contains(&settings.history_cap) {
        return Err(invalid(
            "historyCap",
            format!(
                "must be between {} and {}",
                HISTORY_CAP_RANGE.start(),
                HISTORY_CAP_RANGE.end()
            ),
        ));
    }
    if let Some(days) = settings.retention_days {
        if !RETENTION_DAYS_RANGE.contains(&days) {
            return Err(invalid(
                "retentionDays",
                format!(
                    "must be between {} and {} days",
                    RETENTION_DAYS_RANGE.start(),
                    RETENTION_DAYS_RANGE.end()
                ),
            ));
        }
    }

    settings.hotkey_history = settings.hotkey_history.trim().to_string();
    settings.hotkey_favorites = settings.hotkey_favorites.trim().to_string();
    settings.hotkey_paste_last = settings
        .hotkey_paste_last
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut seen: Vec<(&'static str, Shortcut)> = Vec::new();
    for (field, accelerator) in hotkey_fields(&settings) {
        let shortcut = parse_hotkey(field, accelerator)?;
        if let Some((other, _)) = seen.iter().find(|(_, s)| s.id() == shortcut.id()) {
            return Err(invalid(field, format!("same shortcut as {other}")));
        }
        seen.push((field, shortcut));
    }

    settings.ignored_apps = settings
        .ignored_apps
        .iter()
        .map(|app| app.trim())
        .filter(|app| !app.is_empty())
        .map(String::from)
        .collect();
    Ok(settings)
}

/// The configured hotkeys with their camelCase field names, in a fixed order.
pub fn hotkey_fields(settings: &Settings) -> Vec<(&'static str, &str)> {
    let mut fields = vec![
        ("hotkeyHistory", settings.hotkey_history.as_str()),
        ("hotkeyFavorites", settings.hotkey_favorites.as_str()),
    ];
    if let Some(paste_last) = settings.hotkey_paste_last.as_deref() {
        fields.push(("hotkeyPasteLast", paste_last));
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "khapun-settings-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new("missing");
        assert_eq!(load(&dir.0), Settings::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = TempDir::new("roundtrip");
        let settings = Settings {
            onboarded: true,
            hotkey_history: "CmdOrCtrl+Shift+H".into(),
            history_cap: 900,
            retention_days: Some(30),
            ..Settings::default()
        };
        save(&dir.0, &settings).unwrap();
        assert_eq!(load(&dir.0), settings);
        assert!(!dir.0.join(format!("{FILE_NAME}.tmp")).exists());
    }

    #[test]
    fn broken_file_gives_defaults_and_is_kept_aside() {
        let dir = TempDir::new("broken");
        fs::write(path(&dir.0), "{ not json").unwrap();
        assert_eq!(load(&dir.0), Settings::default());
        assert!(!path(&dir.0).exists());
        assert_eq!(
            fs::read_to_string(dir.0.join("settings.json.bad")).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn invalid_values_in_file_are_treated_as_broken() {
        let dir = TempDir::new("invalid");
        fs::write(path(&dir.0), r#"{ "historyCap": 5 }"#).unwrap();
        assert_eq!(load(&dir.0), Settings::default());
        assert!(dir.0.join("settings.json.bad").exists());
    }

    fn field_of(result: Result<Settings, SettingsError>) -> &'static str {
        match result {
            Err(SettingsError::Invalid { field, .. }) => field,
            other => panic!("expected an invalid field, got {other:?}"),
        }
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(validate(Settings::default()).unwrap(), Settings::default());
    }

    #[test]
    fn history_cap_and_retention_are_range_checked() {
        for cap in [99, 2001] {
            let s = Settings {
                history_cap: cap,
                ..Settings::default()
            };
            assert_eq!(field_of(validate(s)), "historyCap");
        }
        for cap in [100, 2000] {
            let s = Settings {
                history_cap: cap,
                ..Settings::default()
            };
            assert!(validate(s).is_ok());
        }
        for days in [0, 3651] {
            let s = Settings {
                retention_days: Some(days),
                ..Settings::default()
            };
            assert_eq!(field_of(validate(s)), "retentionDays");
        }
        let s = Settings {
            retention_days: Some(3650),
            ..Settings::default()
        };
        assert!(validate(s).is_ok());
    }

    #[test]
    fn hotkeys_must_parse_have_a_modifier_and_be_distinct() {
        let s = Settings {
            hotkey_history: "CmdOrCtrl+Shift+Nope".into(),
            ..Settings::default()
        };
        assert_eq!(field_of(validate(s)), "hotkeyHistory");

        let s = Settings {
            hotkey_favorites: "F".into(),
            ..Settings::default()
        };
        assert_eq!(field_of(validate(s)), "hotkeyFavorites");

        let s = Settings {
            hotkey_paste_last: Some("cmdorctrl+shift+v".into()),
            ..Settings::default()
        };
        assert_eq!(field_of(validate(s)), "hotkeyPasteLast");
    }

    #[test]
    fn validate_normalizes_strings() {
        let s = Settings {
            hotkey_history: "  CmdOrCtrl+Shift+H ".into(),
            hotkey_paste_last: Some("  ".into()),
            ignored_apps: vec![" 1Password ".into(), "".into(), "   ".into()],
            ..Settings::default()
        };
        let s = validate(s).unwrap();
        assert_eq!(s.hotkey_history, "CmdOrCtrl+Shift+H");
        assert_eq!(s.hotkey_paste_last, None);
        assert_eq!(s.ignored_apps, ["1Password"]);
    }
}
