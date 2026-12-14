import { test, expect } from "bun:test";
import { acceleratorFromKey, formatAccelerator, isMacPlatform, keyCaps, keyFromCode, type KeyPress } from "./hotkey";

const press = (code: string, mods: Partial<Omit<KeyPress, "code">> = {}): KeyPress => ({
  code,
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  ...mods,
});

test("cmd+shift+V on macOS becomes CmdOrCtrl+Shift+V", () => {
  expect(acceleratorFromKey(press("KeyV", { metaKey: true, shiftKey: true }), true)).toEqual({
    kind: "accelerator",
    value: "CmdOrCtrl+Shift+V",
  });
});

test("ctrl+shift+V elsewhere becomes CmdOrCtrl+Shift+V", () => {
  expect(acceleratorFromKey(press("KeyV", { ctrlKey: true, shiftKey: true }), false)).toEqual({
    kind: "accelerator",
    value: "CmdOrCtrl+Shift+V",
  });
});

test("modifiers come out in a fixed order", () => {
  const all = press("KeyK", { metaKey: true, ctrlKey: true, altKey: true, shiftKey: true });
  expect(acceleratorFromKey(all, true)).toEqual({ kind: "accelerator", value: "CmdOrCtrl+Ctrl+Alt+Shift+K" });
  expect(acceleratorFromKey(all, false)).toEqual({ kind: "accelerator", value: "CmdOrCtrl+Super+Alt+Shift+K" });
});

test("key names come from the physical code, not the typed character", () => {
  expect(acceleratorFromKey(press("Digit1", { altKey: true }), true)).toEqual({ kind: "accelerator", value: "Alt+1" });
  expect(acceleratorFromKey(press("F5", { ctrlKey: true }), false)).toEqual({ kind: "accelerator", value: "CmdOrCtrl+F5" });
  expect(acceleratorFromKey(press("Space", { altKey: true }), false)).toEqual({ kind: "accelerator", value: "Alt+Space" });
  expect(acceleratorFromKey(press("ArrowUp", { metaKey: true }), true)).toEqual({ kind: "accelerator", value: "CmdOrCtrl+ArrowUp" });
});

test("keyFromCode maps letters, digits, F-keys and named keys", () => {
  expect(keyFromCode("KeyA")).toBe("A");
  expect(keyFromCode("Digit0")).toBe("0");
  expect(keyFromCode("F12")).toBe("F12");
  expect(keyFromCode("F24")).toBe("F24");
  expect(keyFromCode("Numpad7")).toBe("Numpad7");
  expect(keyFromCode("Slash")).toBe("Slash");
  expect(keyFromCode("F25")).toBeNull();
  expect(keyFromCode("IntlBackslash")).toBeNull();
});

test("a key without a modifier is rejected", () => {
  expect(acceleratorFromKey(press("KeyV"), true).kind).toBe("invalid");
  expect(acceleratorFromKey(press("F5"), false).kind).toBe("invalid");
});

test("Shift alone is not enough (it would hijack typing)", () => {
  expect(acceleratorFromKey(press("KeyV", { shiftKey: true }), true).kind).toBe("invalid");
});

test("modifier-only presses keep recording", () => {
  expect(acceleratorFromKey(press("MetaLeft", { metaKey: true }), true)).toEqual({ kind: "pending" });
  expect(acceleratorFromKey(press("ShiftRight", { shiftKey: true }), false)).toEqual({ kind: "pending" });
  expect(acceleratorFromKey(press("ControlLeft", { ctrlKey: true }), false)).toEqual({ kind: "pending" });
});

test("bare Esc cancels, bare Backspace or Delete clears", () => {
  expect(acceleratorFromKey(press("Escape"), true)).toEqual({ kind: "cancel" });
  expect(acceleratorFromKey(press("Backspace"), false)).toEqual({ kind: "clear" });
  expect(acceleratorFromKey(press("Delete"), true)).toEqual({ kind: "clear" });
});

test("Backspace with a modifier is a shortcut, not a clear", () => {
  expect(acceleratorFromKey(press("Backspace", { metaKey: true }), true)).toEqual({
    kind: "accelerator",
    value: "CmdOrCtrl+Backspace",
  });
});

test("unknown keys are rejected", () => {
  expect(acceleratorFromKey(press("IntlRo", { metaKey: true }), true).kind).toBe("invalid");
});

test("formatAccelerator uses symbols on macOS", () => {
  expect(formatAccelerator("CmdOrCtrl+Shift+V", true)).toBe("⌘⇧V");
  expect(formatAccelerator("CmdOrCtrl+Alt+Shift+V", true)).toBe("⌘⌥⇧V");
  expect(formatAccelerator("Ctrl+ArrowUp", true)).toBe("⌃↑");
});

test("formatAccelerator uses words elsewhere", () => {
  expect(formatAccelerator("CmdOrCtrl+Alt+Shift+V", false)).toBe("Ctrl+Alt+Shift+V");
  expect(formatAccelerator("Super+ArrowUp", false)).toBe("Win+Up");
  expect(formatAccelerator("CmdOrCtrl+1", false)).toBe("Ctrl+1");
});

test("formatting accepts aliases and normalises order", () => {
  expect(formatAccelerator("shift+CommandOrControl+v", true)).toBe("⌘⇧V");
  expect(formatAccelerator("Option+Digit2", true)).toBe("⌥2");
  expect(formatAccelerator("Control+KeyK", false)).toBe("Ctrl+K");
});

test("keyCaps splits a shortcut into caps", () => {
  expect(keyCaps("CmdOrCtrl+Shift+V", true)).toEqual(["⌘", "⇧", "V"]);
  expect(keyCaps("CmdOrCtrl+Shift+V", false)).toEqual(["Ctrl", "Shift", "V"]);
  expect(keyCaps("CmdOrCtrl+Slash", false)).toEqual(["Ctrl", "/"]);
});

test("recorded shortcuts round-trip through the formatter", () => {
  const r = acceleratorFromKey(press("KeyH", { metaKey: true, shiftKey: true }), true);
  expect(r.kind === "accelerator" && formatAccelerator(r.value, true)).toBe("⌘⇧H");
});

test("isMacPlatform", () => {
  expect(isMacPlatform("MacIntel")).toBe(true);
  expect(isMacPlatform("macOS")).toBe(true);
  expect(isMacPlatform("Win32")).toBe(false);
  expect(isMacPlatform("Linux x86_64")).toBe(false);
});
