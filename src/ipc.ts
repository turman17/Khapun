// IPC contract between the WebView UI and the Rust core.
// Keep in sync with src-tauri/src/ipc.rs (serde `rename_all = "camelCase"`).
//
// Commands (Rust `#[tauri::command]` in src-tauri/src/commands.rs, invoked by
// the wrappers below):
//   list_entries(query: ListQuery) -> Entry[]      (rejects "history-locked", see below)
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
//   get_settings() -> Settings
//   set_settings(settings: Settings) -> Settings   (validated, persisted, applied)
//   permission_status() -> PermissionStatus[]
//   open_permission(kind: PermissionKind)          (keychain: reads or creates the
//                                                   history key, then encrypts if on)
//   complete_onboarding()
//   clear_history()                                (favorites kept)
//   reset_history()                                (every row incl. favorites and their
//                                                   keychain items; new key; unlocked)
//   security_stats() -> SecurityStats              (rejects "history-locked", see below)
//   set_encryption(enabled: boolean) -> SecurityStats
//   paste_last()                                   (pastes entry 1, no window)
//   open_window(label: WindowLabel)
//   open_entry(id)                                 (link: default browser; file: open)
//   reveal_entry(id)                                (file/image: show in Finder/Explorer)
//   media_stats() -> MediaStats
//   clear_images()                                  (deletes every image entry's file)
// Errors: list_entries, security_stats, copy_entries and paste_entries reject
// with exactly HISTORY_LOCKED while encrypted rows cannot be read (key missing
// or wrong), or exactly HISTORY_NEWER while the file was written by a newer
// Khapun; reset_history is the way out of either. set_settings never changes
// encryptHistory (the saved value wins); only set_encryption does. Hotkey
// errors read "<field>: Already in use".
// Events (Rust -> UI):
//   history-changed (no payload): the list changed, call list_entries again.
//   settings-changed (payload: Settings): after every successful set_settings,
//   set_encryption, complete_onboarding and tray toggle.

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
  /** Defaults to "text" for rows recorded before this field existed. */
  kind: EntryKind;
  /** Asset-protocol URL for an image entry's PNG file; null otherwise. */
  mediaUrl: string | null;
  /** Pixel width of an image entry; null otherwise. */
  width: number | null;
  /** Pixel height of an image entry; null otherwise. */
  height: number | null;
}

export const ENTRY_KINDS = ["text", "link", "file", "image"] as const;
export type EntryKind = (typeof ENTRY_KINDS)[number];

/** `media_stats()`: the media directory's footprint. */
export interface MediaStats {
  bytes: number;
  images: number;
}

export const SEPARATORS = ["newline", "blankLine", "space", "none"] as const;
export type Separator = (typeof SEPARATORS)[number];

export type PasteOutcome = "pasted" | "copiedOnly";

export type MoveDirection = "up" | "down";

export interface ListQuery {
  filter: string;
  favoritesOnly: boolean;
}

/** User preferences, persisted by Rust as `settings.json`. */
export interface Settings {
  onboarded: boolean;
  /** Tauri accelerator string, e.g. "CmdOrCtrl+Shift+V". */
  hotkeyHistory: string;
  hotkeyFavorites: string;
  hotkeyPasteLast: string | null;
  launchAtLogin: boolean;
  historyCap: number;
  /** null keeps history forever. */
  retentionDays: number | null;
  defaultSeparator: Separator;
  encryptHistory: boolean;
  honourConcealed: boolean;
  ignoredApps: string[];
  /** Record copies from ignored apps as Secret instead of dropping them. */
  ignoredAsSecret: boolean;
}

export const DEFAULT_SETTINGS: Readonly<Settings> = Object.freeze({
  onboarded: false,
  hotkeyHistory: "CmdOrCtrl+Shift+V",
  hotkeyFavorites: "CmdOrCtrl+Shift+F",
  hotkeyPasteLast: null,
  launchAtLogin: false,
  historyCap: 500,
  retentionDays: null,
  defaultSeparator: "newline",
  encryptHistory: true,
  honourConcealed: true,
  ignoredApps: [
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
  ],
  ignoredAsSecret: false,
});

export const PERMISSION_KINDS = ["accessibility", "keychain"] as const;
export type PermissionKind = (typeof PERMISSION_KINDS)[number];

export const PERMISSION_STATES = ["granted", "notGranted", "notNeeded"] as const;
export type PermissionState = (typeof PERMISSION_STATES)[number];

export interface PermissionStatus {
  kind: PermissionKind;
  state: PermissionState;
  /** One user-facing line, e.g. the copy-only fallback note. */
  detail: string;
}

export interface SecurityStats {
  /** Copies dropped because of concealed flags or the ignore list. */
  blockedCopies: number;
  encrypted: boolean;
  /** Encrypted rows cannot be read (key missing or wrong). */
  locked: boolean;
}

export const WINDOW_LABELS = ["history", "favorites", "settings", "welcome"] as const;
export type WindowLabel = (typeof WINDOW_LABELS)[number];

export const HISTORY_CHANGED = "history-changed";
export const SETTINGS_CHANGED = "settings-changed";
/** Rejection text of list_entries and security_stats while history is locked. */
export const HISTORY_LOCKED = "history-locked";
/** Rejection text while the history file was written by a newer Khapun. */
export const HISTORY_NEWER = "history-newer";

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

export function getSettings(): Promise<Settings> {
  return invoke("get_settings");
}

/** Rejects with a user-facing message when validation or hotkey registration fails. */
export function setSettings(settings: Settings): Promise<Settings> {
  return invoke("set_settings", { settings });
}

export function permissionStatus(): Promise<PermissionStatus[]> {
  return invoke("permission_status");
}

export function openPermission(kind: PermissionKind): Promise<void> {
  return invoke("open_permission", { kind });
}

export function completeOnboarding(): Promise<void> {
  return invoke("complete_onboarding");
}

/** Deletes every non-favorite entry. */
export function clearHistory(): Promise<void> {
  return invoke("clear_history");
}

/** "Start a fresh history": deletes every entry, favorites included. */
export function resetHistory(): Promise<void> {
  return invoke("reset_history");
}

export function onSettingsChanged(handler: (settings: Settings) => void): Promise<UnlistenFn> {
  return listen<Settings>(SETTINGS_CHANGED, (event) => handler(event.payload));
}

export function securityStats(): Promise<SecurityStats> {
  return invoke("security_stats");
}

export function setEncryption(enabled: boolean): Promise<SecurityStats> {
  return invoke("set_encryption", { enabled });
}

export function pasteLast(): Promise<void> {
  return invoke("paste_last");
}

export function openWindow(label: WindowLabel): Promise<void> {
  return invoke("open_window", { label });
}

/** Link entry: opens in the default browser. File entry: opens with the OS default app. */
export function openEntry(id: number): Promise<void> {
  return invoke("open_entry", { id });
}

/** File or image entry: shows it in Finder/Explorer. */
export function revealEntry(id: number): Promise<void> {
  return invoke("reveal_entry", { id });
}

export function mediaStats(): Promise<MediaStats> {
  return invoke("media_stats");
}

/** Deletes every image entry and its PNG file. */
export function clearImages(): Promise<void> {
  return invoke("clear_images");
}

/** Tauri rejects with the bare string, the mock with an Error. */
export function isHistoryLocked(error: unknown): boolean {
  return (error instanceof Error ? error.message : String(error)) === HISTORY_LOCKED;
}

/** Tauri rejects with the bare string, the mock with an Error. */
export function isHistoryNewer(error: unknown): boolean {
  return (error instanceof Error ? error.message : String(error)) === HISTORY_NEWER;
}

/** `locked` is new in SecurityStats; absent means an older core, so not locked. */
export function statsLocked(stats: SecurityStats): boolean {
  return (stats as SecurityStats & { locked?: boolean }).locked === true;
}

/** "hotkeyHistory: Already in use" -> field and message; anything else has no field. */
export function splitFieldError(message: string): { field: keyof Settings | null; text: string } {
  const match = /^([a-z][A-Za-z]*):\s*(.+)$/s.exec(message);
  const field = match?.[1];
  if (!field || !match[2] || !Object.hasOwn(DEFAULT_SETTINGS, field)) return { field: null, text: message };
  return { field: field as keyof Settings, text: match[2] };
}

export async function appVersion(): Promise<string> {
  const { getVersion } = await import("@tauri-apps/api/app");
  return getVersion();
}

/** Backend for the Welcome and Settings pages: these wrappers, or `mockSettingsApi()`. */
export interface SettingsApi {
  getSettings: typeof getSettings;
  setSettings: typeof setSettings;
  permissionStatus: typeof permissionStatus;
  openPermission: typeof openPermission;
  completeOnboarding: typeof completeOnboarding;
  clearHistory: typeof clearHistory;
  resetHistory: typeof resetHistory;
  onSettingsChanged: typeof onSettingsChanged;
  securityStats: typeof securityStats;
  setEncryption: typeof setEncryption;
  pasteLast: typeof pasteLast;
  openWindow: typeof openWindow;
  appVersion: typeof appVersion;
  mediaStats: typeof mediaStats;
  clearImages: typeof clearImages;
}

export const settingsApi: SettingsApi = {
  getSettings,
  setSettings,
  permissionStatus,
  openPermission,
  completeOnboarding,
  clearHistory,
  resetHistory,
  onSettingsChanged,
  securityStats,
  setEncryption,
  pasteLast,
  openWindow,
  appVersion,
  mediaStats,
  clearImages,
};
