import { expect, test } from "bun:test";
import { isHistoryLocked, splitFieldError, statsLocked } from "./ipc-ext";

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

test("stats without `locked` (older core) are not locked", () => {
  expect(statsLocked({ blockedCopies: 0, encrypted: true, locked: false })).toBe(false);
  expect(statsLocked({ blockedCopies: 0, encrypted: true, locked: true } as Parameters<typeof statsLocked>[0])).toBe(true);
});
