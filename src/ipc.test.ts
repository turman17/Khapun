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
  UPDATE_STATE,
  UPDATE_STATUSES,
  splitFieldError,
  statsLocked,
  updateStatusText,
  versionToAnnounce,
  type UpdateState,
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

const IDLE: UpdateState = { status: "idle", version: null, notes: null, date: null, progress: null, error: null };

test("update statuses and event match the Rust enum", () => {
  expect([...UPDATE_STATUSES]).toEqual(["idle", "checking", "available", "downloading", "ready", "upToDate", "error", "unavailable"]);
  expect(UPDATE_STATE).toBe("update-state");
  expect(DEFAULT_SETTINGS.autoUpdate).toBe(true);
});

test("update status text", () => {
  expect(updateStatusText({ ...IDLE, status: "available", version: "0.1.3" })).toBe("Khapun 0.1.3 is available.");
  expect(updateStatusText({ ...IDLE, status: "downloading", version: "0.1.3", progress: 40 })).toBe("Downloading 0.1.3… 40%");
  expect(updateStatusText({ ...IDLE, status: "error", error: "could not check: offline" })).toBe("Could not check: offline");
  expect(updateStatusText({ ...IDLE, status: "unavailable" })).toBe("Updates are not available for this build.");
});

test("each available version is announced once", () => {
  const available: UpdateState = { ...IDLE, status: "available", version: "0.1.3" };
  expect(versionToAnnounce(available, null)).toBe("0.1.3");
  expect(versionToAnnounce(available, "0.1.3")).toBeNull();
  expect(versionToAnnounce({ ...available, version: "0.1.4" }, "0.1.3")).toBe("0.1.4");
  expect(versionToAnnounce({ ...available, status: "downloading" }, null)).toBeNull();
  expect(versionToAnnounce(IDLE, null)).toBeNull();
});
