// IPC contract between the WebView UI and the Rust core.
// Keep in sync with src-tauri/src/ipc.rs (serde `rename_all = "camelCase"`).
//
// Commands (Rust `#[tauri::command]` in src-tauri/src/commands.rs, invoked by
// the wrappers below):
//   list_entries(query: ListQuery) -> Entry[]
//   toggle_favorite(id) -> Entry
//   set_label(id, label) -> Entry
//   move_entry(id, direction: "up" | "down") -> Entry[]
//   delete_entry(id)
//   set_secret(id, secret: boolean) -> Entry
//   reveal_secret(id) -> string
//   paste_entries(ids: number[], separator: Separator) -> PasteOutcome
//   copy_entries(ids: number[], separator: Separator)
//   set_paused(paused: boolean)
//   open_accessibility_settings()
// Events (Rust -> UI):
//   history-changed (no payload): the list changed, call list_entries again.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface Entry {
  id: number;
  content: string;
  /** RFC 3339 timestamp. */
  createdAt: string;
  /** RFC 3339 timestamp. */
  lastUsedAt: string;
  isFavorite: boolean;
  label: string | null;
  /** Manual order among favorites; null for non-favorites. */
  position: number | null;
  /** Content lives in the OS keychain; `content` is empty. */
  isSecret: boolean;
  /** Name of the app the text was copied from, when known. */
  sourceApp: string | null;
}

export const SEPARATORS = ["newline", "blankLine", "space", "none"] as const;
export type Separator = (typeof SEPARATORS)[number];

export type PasteOutcome = "pasted" | "copiedOnly";

export type MoveDirection = "up" | "down";

export interface ListQuery {
  filter: string;
  favoritesOnly: boolean;
}

export const HISTORY_CHANGED = "history-changed";

export function listEntries(query: ListQuery): Promise<Entry[]> {
  return invoke("list_entries", { query });
}

export function toggleFavorite(id: number): Promise<Entry> {
  return invoke("toggle_favorite", { id });
}

export function setLabel(id: number, label: string | null): Promise<Entry> {
  return invoke("set_label", { id, label });
}

export function moveEntry(id: number, direction: MoveDirection): Promise<Entry[]> {
  return invoke("move_entry", { id, direction });
}

export function deleteEntry(id: number): Promise<void> {
  return invoke("delete_entry", { id });
}

export function setSecret(id: number, secret: boolean): Promise<Entry> {
  return invoke("set_secret", { id, secret });
}

export function revealSecret(id: number): Promise<string> {
  return invoke("reveal_secret", { id });
}

export function pasteEntries(ids: number[], separator: Separator): Promise<PasteOutcome> {
  return invoke("paste_entries", { ids, separator });
}

/** Clipboard only: no hiding, no keystrokes, not recorded as a new entry. */
export function copyEntries(ids: number[], separator: Separator): Promise<void> {
  return invoke("copy_entries", { ids, separator });
}

export function setPaused(paused: boolean): Promise<void> {
  return invoke("set_paused", { paused });
}

export function onHistoryChanged(handler: () => void): Promise<UnlistenFn> {
  return listen(HISTORY_CHANGED, () => handler());
}
