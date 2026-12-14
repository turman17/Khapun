// Hotkey recorder logic: keydown -> Tauri accelerator string, and accelerator ->
// display text. Pure; the Settings page owns the DOM.
//
// Accelerators look like "CmdOrCtrl+Shift+V": modifiers in a fixed order
// (CmdOrCtrl, Ctrl | Super, Alt, Shift), then one key. CmdOrCtrl is the
// platform's primary modifier (⌘ on macOS, Ctrl elsewhere); the other one of
// Cmd/Ctrl is stored as "Ctrl" on macOS and "Super" elsewhere.

/** The fields of a KeyboardEvent the recorder reads. */
export interface KeyPress {
  code: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

export type RecordResult =
  | { kind: "accelerator"; value: string }
  /** Esc: leave the field as it was. */
  | { kind: "cancel" }
  /** Backspace / Delete: remove the shortcut. */
  | { kind: "clear" }
  /** Only modifiers so far: keep recording. */
  | { kind: "pending" }
  | { kind: "invalid"; reason: string };

const MODIFIER_CODES = new Set([
  "MetaLeft",
  "MetaRight",
  "OSLeft",
  "OSRight",
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "CapsLock",
  "Fn",
]);

/** Codes kept as-is in the accelerator (the global-shortcut parser knows them). */
const NAMED_CODES = new Set([
  "Space",
  "Enter",
  "Tab",
  "Backspace",
  "Delete",
  "Insert",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "Minus",
  "Equal",
  "BracketLeft",
  "BracketRight",
  "Backslash",
  "Semicolon",
  "Quote",
  "Backquote",
  "Comma",
  "Period",
  "Slash",
]);

/** Accelerator key name for a KeyboardEvent.code, or null when it can't be a hotkey key. */
export function keyFromCode(code: string): string | null {
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return letter[1] ?? null;
  const digit = /^Digit([0-9])$/.exec(code);
  if (digit) return digit[1] ?? null;
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  if (/^Numpad[0-9]$/.test(code)) return code;
  return NAMED_CODES.has(code) ? code : null;
}

export function acceleratorFromKey(e: KeyPress, mac: boolean): RecordResult {
  if (MODIFIER_CODES.has(e.code)) return { kind: "pending" };
  const primary = mac ? e.metaKey : e.ctrlKey;
  const secondary = mac ? e.ctrlKey : e.metaKey;
  const bare = !primary && !secondary && !e.altKey && !e.shiftKey;
  if (bare && e.code === "Escape") return { kind: "cancel" };
  if (bare && (e.code === "Backspace" || e.code === "Delete")) return { kind: "clear" };

  const key = keyFromCode(e.code);
  if (key === null) return { kind: "invalid", reason: "This key can't be used in a shortcut" };
  if (!primary && !secondary && !e.altKey) {
    const mods = mac ? "⌘, ⌃ or ⌥" : "Ctrl, Alt or Win";
    return { kind: "invalid", reason: `Add ${mods} to the shortcut` };
  }

  const parts: string[] = [];
  if (primary) parts.push("CmdOrCtrl");
  if (secondary) parts.push(mac ? "Ctrl" : "Super");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  parts.push(key);
  return { kind: "accelerator", value: parts.join("+") };
}

type Modifier = "primary" | "ctrl" | "super" | "alt" | "shift";

const MODIFIER_ALIASES: Record<string, Modifier> = {
  cmdorctrl: "primary",
  commandorcontrol: "primary",
  cmd: "primary",
  command: "primary",
  ctrl: "ctrl",
  control: "ctrl",
  super: "super",
  meta: "super",
  alt: "alt",
  option: "alt",
  shift: "shift",
};

const MODIFIER_ORDER: Modifier[] = ["primary", "ctrl", "super", "alt", "shift"];

const MAC_SYMBOLS: Record<Modifier, string> = { primary: "⌘", ctrl: "⌃", super: "⌘", alt: "⌥", shift: "⇧" };
const TEXT_NAMES: Record<Modifier, string> = { primary: "Ctrl", ctrl: "Ctrl", super: "Win", alt: "Alt", shift: "Shift" };

const KEY_LABELS: Record<string, string> = {
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Backquote: "`",
  Comma: ",",
  Period: ".",
  Slash: "/",
  PageUp: "Page Up",
  PageDown: "Page Down",
};

const MAC_KEY_LABELS: Record<string, string> = {
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  Enter: "↩",
  Tab: "⇥",
  Backspace: "⌫",
  Delete: "⌦",
  Space: "Space",
};

const TEXT_KEY_LABELS: Record<string, string> = {
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
};

function keyLabel(key: string, mac: boolean): string {
  const k = /^(?:Key|Digit)(.)$/.exec(key)?.[1] ?? key;
  const numpad = /^Numpad(\d)$/.exec(k);
  if (numpad) return `Num ${numpad[1] ?? ""}`;
  return (mac ? MAC_KEY_LABELS[k] : TEXT_KEY_LABELS[k]) ?? KEY_LABELS[k] ?? (k.length === 1 ? k.toUpperCase() : k);
}

/** One display string per key cap: ["⌘", "⇧", "V"] on macOS, ["Ctrl", "Shift", "V"] elsewhere. */
export function keyCaps(accelerator: string, mac: boolean): string[] {
  const mods = new Set<Modifier>();
  let key = "";
  for (const part of accelerator.split("+").map((p) => p.trim())) {
    const mod = MODIFIER_ALIASES[part.toLowerCase()];
    if (mod) mods.add(mod);
    else if (part !== "") key = part;
  }
  const names = mac ? MAC_SYMBOLS : TEXT_NAMES;
  const caps = MODIFIER_ORDER.filter((m) => mods.has(m)).map((m) => names[m]);
  if (key !== "") caps.push(keyLabel(key, mac));
  return [...new Set(caps)];
}

/** "⌘⇧V" on macOS, "Ctrl+Shift+V" elsewhere. */
export function formatAccelerator(accelerator: string, mac: boolean): string {
  return keyCaps(accelerator, mac).join(mac ? "" : "+");
}

/** macOS detection from navigator.userAgentData.platform or navigator.platform. */
export function isMacPlatform(platform: string): boolean {
  return /^mac/i.test(platform);
}
