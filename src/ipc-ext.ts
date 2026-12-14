// Additions to the IPC contract in ./ipc.ts, kept apart while the Rust side
// lands them; fold into ipc.ts (and src-tauri/src/ipc.rs) together later.
//
// Commands:
//   reset_history()                 (drops the unreadable history, starts a fresh one)
// list_entries and security_stats reject with HISTORY_LOCKED while the history
// cannot be decrypted; SecurityStats gains `locked: boolean`.
// set_settings rejects per field as "<settingsKey>: <message>".
// Events (Rust -> UI):
//   settings-changed (payload: Settings): another window or the tray saved.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { DEFAULT_SETTINGS, type SecurityStats, type Settings } from "./ipc";

export const HISTORY_LOCKED = "history-locked";
export const SETTINGS_CHANGED = "settings-changed";

/** Tauri rejects with the bare string, the mock with an Error. */
export function isHistoryLocked(error: unknown): boolean {
  return (error instanceof Error ? error.message : String(error)) === HISTORY_LOCKED;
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

export function resetHistory(): Promise<void> {
  return invoke("reset_history");
}

export function onSettingsChanged(handler: (settings: Settings) => void): Promise<UnlistenFn> {
  return listen<Settings>(SETTINGS_CHANGED, ({ payload }) => handler(payload));
}

export async function appVersion(): Promise<string> {
  const { getVersion } = await import("@tauri-apps/api/app");
  return getVersion();
}

/** The extra backend calls the pages use; the mock implements the same. */
export interface ExtApi {
  resetHistory: typeof resetHistory;
  onSettingsChanged: typeof onSettingsChanged;
  appVersion: typeof appVersion;
}

export const extApi: ExtApi = { resetHistory, onSettingsChanged, appVersion };
