import { expect, test } from "bun:test";
import {
  DEFAULT_SETTINGS,
  HISTORY_LOCKED,
  HISTORY_NEWER,
  PERMISSION_KINDS,
  PERMISSION_STATES,
  SEPARATORS,
  SETTINGS_CHANGED,
  WINDOW_LABELS,
  isHistoryLocked,
  isHistoryNewer,
  splitFieldError,
  statsLocked,
} from "./ipc";

test("separator list matches the Rust enum", () => {
  expect([...SEPARATORS]).toEqual(["newline", "blankLine", "space", "none"]);
});

test("settings and permission unions match the Rust enums", () => {
  expect([...PERMISSION_KINDS]).toEqual(["accessibility", "keychain"]);
  expect([...PERMISSION_STATES]).toEqual(["granted", "notGranted", "notNeeded"]);
  expect([...WINDOW_LABELS]).toEqual(["history", "favorites", "settings", "welcome"]);
  expect(DEFAULT_SETTINGS.hotkeyHistory).toBe("CmdOrCtrl+Shift+V");
  expect(DEFAULT_SETTINGS.ignoredApps).toHaveLength(10);
});

test("locked error and settings event match the Rust constants", () => {
  expect(HISTORY_LOCKED).toBe("history-locked");
  expect(HISTORY_NEWER).toBe("history-newer");
  expect(SETTINGS_CHANGED).toBe("settings-changed");
});

test("hotkey errors name their field", () => {
  expect(splitFieldError("hotkeyHistory: Already in use")).toEqual({ field: "hotkeyHistory", text: "Already in use" });
  expect(splitFieldError("hotkeyPasteLast:Already in use")).toEqual({ field: "hotkeyPasteLast", text: "Already in use" });
});

test("messages without a known settings key keep their text", () => {
  expect(splitFieldError("History size must be between 100 and 2000")).toEqual({ field: null, text: "History size must be between 100 and 2000" });
  expect(splitFieldError("keychain: access denied")).toEqual({ field: null, text: "keychain: access denied" });
});

test("history-locked is recognised from Tauri strings and mock Errors", () => {
  expect(isHistoryLocked("history-locked")).toBe(true);
  expect(isHistoryLocked(new Error("history-locked"))).toBe(true);
  expect(isHistoryLocked("encrypted history value is invalid")).toBe(false);
});

test("history-newer is recognised from Tauri strings and mock Errors", () => {
  expect(isHistoryNewer("history-newer")).toBe(true);
  expect(isHistoryNewer(new Error("history-newer"))).toBe(true);
  expect(isHistoryNewer("history-locked")).toBe(false);
});

test("stats without `locked` (older core) are not locked", () => {
  expect(statsLocked({ blockedCopies: 0, encrypted: true, locked: false })).toBe(false);
  expect(statsLocked({ blockedCopies: 0, encrypted: true, locked: true } as Parameters<typeof statsLocked>[0])).toBe(true);
});
