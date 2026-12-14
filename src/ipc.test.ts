import { expect, test } from "bun:test";
import { DEFAULT_SETTINGS, PERMISSION_KINDS, PERMISSION_STATES, SEPARATORS, WINDOW_LABELS } from "./ipc";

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
