//! IPC contract between the Rust core and the WebView UI.
//! Keep in sync with `src/ipc.ts` (same field names via `rename_all = "camelCase"`).
//!
//! Commands (`#[tauri::command]` in `commands.rs`, registered in `lib.rs`):
//!   list_entries(query: ListQuery) -> Vec<Entry>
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
//! Events (Rust -> UI):
//!   `history-changed` (no payload): the list changed, the UI re-queries.

use serde::{Deserialize, Serialize};

/// Name of the event emitted whenever the history or favorites change.
pub const HISTORY_CHANGED: &str = "history-changed";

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
}
