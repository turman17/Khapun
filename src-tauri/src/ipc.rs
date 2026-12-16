//! IPC contract between the Rust core and the WebView UI.
//! Keep in sync with `src/ipc.ts` (same field names via `rename_all = "camelCase"`).
//!
//! Commands (`#[tauri::command]` in `commands.rs`, registered in `lib.rs`):
//!   list_entries(query: ListQuery) -> Vec<Entry>  (Err "history-locked", see below)
//!   toggle_favorite(id) -> Entry
//!   set_label(id, label) -> Entry
//!   move_entry(id, direction: MoveDirection) -> Vec<Entry>
//!   delete_entry(id)
//!   set_secret(id, secret: bool) -> Entry
//!   reveal_secret(id) -> String
//!   paste_entries(ids: Vec<i64>, separator: Separator) -> PasteOutcome
//!   copy_entries(ids: Vec<i64>, separator: Separator)
//!   set_paused(paused: bool)
//!   open_accessibility_settings()
//!   get_settings() -> Settings
//!   set_settings(settings: Settings) -> Settings   (validated, persisted, applied)
//!   permission_status() -> Vec<PermissionStatus>
//!   open_permission(kind: PermissionKind)          (keychain: reads or creates the
//!                                                   history key, then encrypts if on)
//!   reset_accessibility()                           (macOS: tccutil resets the stale
//!                                                   TCC entry, then re-prompts; other
//!                                                   platforms: no-op)
//!   restart_app()                                   (relaunches Khapun)
//!   complete_onboarding()
//!   clear_history()                                (favorites kept)
//!   reset_history()                                (every row incl. favorites and their
//!                                                   keychain items; new key; unlocked)
//!   security_stats() -> SecurityStats              (Err "history-locked", see below)
//!   set_encryption(enabled: bool) -> SecurityStats
//!   paste_last()                                   (pastes entry 1, no window)
//!   open_window(label: WindowLabel)
//!   open_entry(id)                                 (link: default browser; file: open)
//!   reveal_entry(id)                                (file/image: show in Finder/Explorer)
//!   media_stats() -> MediaStats
//!   clear_images()                                  (deletes every image entry's file)
//!   update_state() -> UpdateState
//!   check_update() -> UpdateState                   (starts a check, returns at once;
//!                                                   the outcome arrives as `update-state`)
//!   install_update()                                (downloads the available update,
//!                                                   installs it and relaunches Khapun)
//! Errors: `list_entries`, `security_stats`, `copy_entries` and
//! `paste_entries` fail with exactly [`HISTORY_LOCKED`] while encrypted rows
//! cannot be read (key missing or wrong), or exactly [`HISTORY_NEWER`] while
//! the file was written by a newer Khapun; `reset_history` is the way out of
//! either.
//! `set_settings` never changes `encrypt_history` (the saved value wins); only
//! `set_encryption` does. Hotkey errors read "<field>: Already in use".
//! Events (Rust -> UI):
//!   `history-changed` (no payload): the list changed, the UI re-queries.
//!   `settings-changed` (payload: Settings): after every successful
//!   set_settings, set_encryption, complete_onboarding and tray toggle.
//!   `update-state` (payload: UpdateState): on every updater state change
//!   (checks on launch after 10 s and every 6 h while `auto_update` is on,
//!   manual checks, download progress).

use serde::{Deserialize, Serialize};

/// Name of the event emitted whenever the history or favorites change.
pub const HISTORY_CHANGED: &str = "history-changed";

/// Name of the event emitted with the full `Settings` after they change.
pub const SETTINGS_CHANGED: &str = "settings-changed";

/// Name of the event emitted with the full `UpdateState` after it changes.
pub const UPDATE_STATE: &str = "update-state";

/// Error text of commands that cannot read the encrypted history.
pub const HISTORY_LOCKED: &str = "history-locked";

/// Error text of commands that cannot read a history written by a newer
/// Khapun (a higher schema version than this build understands).
pub const HISTORY_NEWER: &str = "history-newer";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: i64,
    /// Empty when `is_secret` is true (content lives in the OS keychain).
    pub content: String,
    /// RFC 3339.
    pub created_at: String,
    /// RFC 3339.
    pub last_used_at: String,
    pub is_favorite: bool,
    pub label: Option<String>,
    /// Manual order among favorites; `None` for non-favorites.
    pub position: Option<i64>,
    pub is_secret: bool,
    /// Name of the app the text was copied from, when known.
    #[serde(default)]
    pub source_app: Option<String>,
    /// Defaults to `Text` for rows recorded before this field existed.
    #[serde(default)]
    pub kind: EntryKind,
    /// Asset-protocol URL for an image entry's PNG file; `None` otherwise.
    #[serde(default)]
    pub media_url: Option<String>,
    /// Pixel width of an image entry; `None` otherwise.
    #[serde(default)]
    pub width: Option<u32>,
    /// Pixel height of an image entry; `None` otherwise.
    #[serde(default)]
    pub height: Option<u32>,
}

/// What an entry holds: plain text, a single-URL link, a file list, or an image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    #[default]
    Text,
    Link,
    File,
    Image,
}

/// `media_stats()`: the media directory's footprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaStats {
    pub bytes: u64,
    pub images: u64,
}

/// How selected entries are joined before pasting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Separator {
    Newline,
    BlankLine,
    Space,
    None,
}

/// Result of `paste_entries`: either the keystroke was synthesized or the text
/// was only placed on the clipboard (no permission / no portal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PasteOutcome {
    Pasted,
    CopiedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoveDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub filter: String,
    pub favorites_only: bool,
}

/// User preferences, persisted as `settings.json` in the app data dir.
/// Container-level `serde(default)`: any field missing from an older file
/// takes its value from `Settings::default()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub onboarded: bool,
    /// Tauri accelerator string, e.g. "CmdOrCtrl+Shift+V".
    pub hotkey_history: String,
    pub hotkey_favorites: String,
    pub hotkey_paste_last: Option<String>,
    pub launch_at_login: bool,
    pub history_cap: u32,
    /// `None` keeps history forever.
    pub retention_days: Option<u32>,
    pub default_separator: Separator,
    pub encrypt_history: bool,
    pub honour_concealed: bool,
    pub ignored_apps: Vec<String>,
    /// Record copies from ignored apps as Secret instead of dropping them.
    pub ignored_as_secret: bool,
    /// Check GitHub Releases for a newer Khapun on launch and every 6 hours.
    pub auto_update: bool,
}

/// Password managers whose copies are ignored by default.
pub const DEFAULT_IGNORED_APPS: [&str; 10] = [
    "1Password",
    "Bitwarden",
    "KeePassXC",
    "Dashlane",
    "LastPass",
    "NordPass",
    "Proton Pass",
    "Enpass",
    "Keychain Access",
    "Passwords",
];

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarded: false,
            hotkey_history: "CmdOrCtrl+Shift+V".into(),
            hotkey_favorites: "CmdOrCtrl+Shift+F".into(),
            hotkey_paste_last: None,
            launch_at_login: false,
            history_cap: 500,
            retention_days: None,
            default_separator: Separator::Newline,
            encrypt_history: true,
            honour_concealed: true,
            ignored_apps: DEFAULT_IGNORED_APPS.map(String::from).to_vec(),
            ignored_as_secret: false,
            auto_update: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionKind {
    Accessibility,
    Keychain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionState {
    Granted,
    NotGranted,
    /// The platform has nothing to grant (Windows, Linux).
    NotNeeded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub kind: PermissionKind,
    pub state: PermissionState,
    /// One user-facing line, e.g. the copy-only fallback note.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityStats {
    /// Copies dropped because of concealed flags or the ignore list.
    pub blocked_copies: u64,
    pub encrypted: bool,
    /// Encrypted rows cannot be read (key missing or wrong).
    pub locked: bool,
}

/// Windows that `open_window` can bring up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowLabel {
    History,
    Favorites,
    Settings,
    Welcome,
}

/// Where the updater is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStatus {
    /// No check has finished yet.
    #[default]
    Idle,
    Checking,
    /// A newer version is announced; `version`, `notes`, `date` say which.
    Available,
    /// `progress` is the percentage downloaded.
    Downloading,
    /// Downloaded and verified; installing, then relaunching.
    Ready,
    UpToDate,
    /// `error` says what failed (check, download or install).
    Error,
    /// This build has no updater configuration (no public key or endpoint).
    Unavailable,
}

/// `update_state()` and the `update-state` event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    pub status: UpdateStatus,
    /// The announced version, while one is available (or downloading, or
    /// failed to install).
    pub version: Option<String>,
    /// Release notes of that version.
    pub notes: Option<String>,
    /// Release date of that version, RFC 3339.
    pub date: Option<String>,
    /// 0-100 while downloading.
    pub progress: Option<u8>,
    /// One user-facing line when `status` is `Error`.
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn entry_serializes_camel_case() {
        let entry = Entry {
            id: 1,
            content: "hi".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            last_used_at: "2026-01-01T00:00:00Z".into(),
            is_favorite: false,
            label: None,
            position: None,
            is_secret: false,
            source_app: None,
            kind: EntryKind::Text,
            media_url: None,
            width: None,
            height: None,
        };
        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            json!({
                "id": 1,
                "content": "hi",
                "createdAt": "2026-01-01T00:00:00Z",
                "lastUsedAt": "2026-01-01T00:00:00Z",
                "isFavorite": false,
                "label": null,
                "position": null,
                "isSecret": false,
                "sourceApp": null,
                "kind": "text",
                "mediaUrl": null,
                "width": null,
                "height": null,
            })
        );
    }

    #[test]
    fn enums_match_ts_string_unions() {
        let separators: Vec<Separator> =
            serde_json::from_value(json!(["newline", "blankLine", "space", "none"])).unwrap();
        assert_eq!(
            separators,
            [
                Separator::Newline,
                Separator::BlankLine,
                Separator::Space,
                Separator::None
            ]
        );
        assert_eq!(
            serde_json::to_value(PasteOutcome::CopiedOnly).unwrap(),
            json!("copiedOnly")
        );
        let dir: MoveDirection = serde_json::from_value(json!("up")).unwrap();
        assert_eq!(dir, MoveDirection::Up);
    }

    #[test]
    fn list_query_deserializes_camel_case() {
        let query: ListQuery =
            serde_json::from_value(json!({ "filter": "a", "favoritesOnly": true })).unwrap();
        assert_eq!(
            query,
            ListQuery {
                filter: "a".into(),
                favorites_only: true
            }
        );
    }

    #[test]
    fn settings_default_round_trips_through_json() {
        let settings = Settings::default();
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["hotkeyHistory"], json!("CmdOrCtrl+Shift+V"));
        assert_eq!(value["hotkeyPasteLast"], json!(null));
        assert_eq!(value["defaultSeparator"], json!("newline"));
        assert_eq!(value["ignoredApps"].as_array().unwrap().len(), 10);
        let back: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn settings_missing_fields_take_defaults() {
        let partial: Settings =
            serde_json::from_value(json!({ "onboarded": true, "historyCap": 900 })).unwrap();
        assert_eq!(
            partial,
            Settings {
                onboarded: true,
                history_cap: 900,
                ..Settings::default()
            }
        );
        let empty: Settings = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty, Settings::default());
    }

    #[test]
    fn new_enums_match_ts_string_unions() {
        let kinds: Vec<PermissionKind> =
            serde_json::from_value(json!(["accessibility", "keychain"])).unwrap();
        assert_eq!(
            kinds,
            [PermissionKind::Accessibility, PermissionKind::Keychain]
        );
        let states: Vec<PermissionState> =
            serde_json::from_value(json!(["granted", "notGranted", "notNeeded"])).unwrap();
        assert_eq!(
            states,
            [
                PermissionState::Granted,
                PermissionState::NotGranted,
                PermissionState::NotNeeded
            ]
        );
        let labels: Vec<WindowLabel> =
            serde_json::from_value(json!(["history", "favorites", "settings", "welcome"])).unwrap();
        assert_eq!(
            labels,
            [
                WindowLabel::History,
                WindowLabel::Favorites,
                WindowLabel::Settings,
                WindowLabel::Welcome
            ]
        );
        assert_eq!(
            serde_json::to_value(SecurityStats {
                blocked_copies: 3,
                encrypted: true,
                locked: false,
            })
            .unwrap(),
            json!({ "blockedCopies": 3, "encrypted": true, "locked": false })
        );
    }

    #[test]
    fn entry_kind_matches_ts_string_union_and_defaults_to_text() {
        let kinds: Vec<EntryKind> =
            serde_json::from_value(json!(["text", "link", "file", "image"])).unwrap();
        assert_eq!(
            kinds,
            [
                EntryKind::Text,
                EntryKind::Link,
                EntryKind::File,
                EntryKind::Image
            ]
        );
        assert_eq!(EntryKind::default(), EntryKind::Text);
        let entry: Entry = serde_json::from_value(json!({
            "id": 1,
            "content": "hi",
            "createdAt": "2026-01-01T00:00:00Z",
            "lastUsedAt": "2026-01-01T00:00:00Z",
            "isFavorite": false,
            "label": null,
            "position": null,
            "isSecret": false,
        }))
        .unwrap();
        assert_eq!(entry.kind, EntryKind::Text);
        assert_eq!(entry.media_url, None);
    }

    #[test]
    fn update_state_matches_ts_shape() {
        let statuses: Vec<UpdateStatus> = serde_json::from_value(json!([
            "idle",
            "checking",
            "available",
            "downloading",
            "ready",
            "upToDate",
            "error",
            "unavailable"
        ]))
        .unwrap();
        assert_eq!(statuses.len(), 8);
        assert_eq!(statuses[5], UpdateStatus::UpToDate);
        assert_eq!(
            serde_json::to_value(UpdateState {
                status: UpdateStatus::Downloading,
                version: Some("0.1.3".into()),
                progress: Some(40),
                ..UpdateState::default()
            })
            .unwrap(),
            json!({
                "status": "downloading",
                "version": "0.1.3",
                "notes": null,
                "date": null,
                "progress": 40,
                "error": null,
            })
        );
        assert_eq!(
            serde_json::to_value(Settings::default()).unwrap()["autoUpdate"],
            json!(true)
        );
    }

    #[test]
    fn media_stats_serializes_camel_case() {
        assert_eq!(
            serde_json::to_value(MediaStats {
                bytes: 42,
                images: 3
            })
            .unwrap(),
            json!({ "bytes": 42, "images": 3 })
        );
    }
}
