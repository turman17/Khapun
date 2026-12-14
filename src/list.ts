/// <reference types="vite/client" />
// Shared list view for the History and Favorites windows: search box, numbered
// rows with selection badges, keyboard/mouse multi-select and the paste footer.
// Pure helpers at the top (unit tested); DOM code below stays thin.

import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import * as ipc from "./ipc";
import { SEPARATORS, type Entry, type Separator } from "./ipc";
import { Selection, type Clock, type SelectionState } from "./selection";
import { showToast } from "./toast";

// ---- pure helpers ----

export const MASK = "••••••";

/** One-line preview: whitespace collapsed, cut at `max` chars with an ellipsis. */
export function preview(text: string, max = 300): string {
  const line = text.replace(/\s+/g, " ").trim();
  return line.length > max ? `${line.slice(0, max)}…` : line;
}

/** Selection order as a circled number: ①..㊿, then "(n)". */
export function circled(n: number): string {
  if (n >= 1 && n <= 20) return String.fromCodePoint(0x2460 + n - 1);
  if (n >= 21 && n <= 35) return String.fromCodePoint(0x3251 + n - 21);
  if (n >= 36 && n <= 50) return String.fromCodePoint(0x32b1 + n - 36);
  return `(${n})`;
}

export function parseSeparator(value: string | null): Separator {
  return SEPARATORS.find((s) => s === value) ?? "newline";
}

/** Favorites search: label always, content only for non-secret entries. */
export function matchesFavorite(entry: Entry, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (q === "") return true;
  if (entry.label?.toLowerCase().includes(q)) return true;
  return !entry.isSecret && entry.content.toLowerCase().includes(q);
}

// ---- backend: Tauri, or the in-memory mock in a plain browser dev session ----

export interface Api {
  listEntries: typeof ipc.listEntries;
  toggleFavorite: typeof ipc.toggleFavorite;
  setLabel: typeof ipc.setLabel;
  moveEntry: typeof ipc.moveEntry;
  deleteEntry: typeof ipc.deleteEntry;
  setSecret: typeof ipc.setSecret;
  revealSecret: typeof ipc.revealSecret;
  pasteEntries: typeof ipc.pasteEntries;
  onHistoryChanged: typeof ipc.onHistoryChanged;
  openAccessibilitySettings(): Promise<void>;
  hideWindow(): Promise<void>;
  onFocusChanged(handler: (focused: boolean) => void): Promise<UnlistenFn>;
}

function tauriApi(): Api {
  const win = getCurrentWindow();
  return {
    listEntries: ipc.listEntries,
    toggleFavorite: ipc.toggleFavorite,
    setLabel: ipc.setLabel,
    moveEntry: ipc.moveEntry,
    deleteEntry: ipc.deleteEntry,
    setSecret: ipc.setSecret,
    revealSecret: ipc.revealSecret,
    pasteEntries: ipc.pasteEntries,
    onHistoryChanged: ipc.onHistoryChanged,
    openAccessibilitySettings: () => invoke("open_accessibility_settings"),
    hideWindow: () => win.hide(),
    onFocusChanged: (handler) => win.onFocusChanged(({ payload }) => handler(payload)),
  };
}

export async function loadApi(): Promise<Api> {
  // `import.meta.env.DEV` is false in production builds, so the mock is dropped there.
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { mockApi } = await import("./mock");
    return mockApi();
  }
  return tauriApi();
}

// ---- DOM ----

const ICONS = {
  star: '<path d="M8 1.5l1.9 4 4.4.5-3.3 3 .9 4.3L8 11.1l-3.9 2.2.9-4.3-3.3-3 4.4-.5z"/>',
  pencil: '<path d="M11 2.5l2.5 2.5L6 12.5 3 13l.5-3z"/>',
  eye: '<path d="M1.5 8s2.5-4.5 6.5-4.5S14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/>',
  lock: '<rect x="3.5" y="7" width="9" height="6.5" rx="1"/><path d="M5.5 7V5a2.5 2.5 0 015 0v2"/>',
  up: '<path d="M8 13V3M4 7l4-4 4 4"/>',
  down: '<path d="M8 3v10M4 9l4 4 4-4"/>',
  trash: '<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.7 9h5.6l.7-9"/>',
} as const;

export type IconName = keyof typeof ICONS;

/** A row button; its click never toggles the row's selection. */
export function iconButton(icon: IconName, title: string, onClick: () => void): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = `icon icon-${icon}`;
  button.title = title;
  button.setAttribute("aria-label", title);
  button.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true">${ICONS[icon]}</svg>`;
  button.addEventListener("click", (e) => {
    e.stopPropagation();
    onClick();
  });
  return button;
}

/** Label (if any) and the masked or previewed content. */
export function entryBody(entry: Entry): { body: HTMLElement; label: HTMLElement; text: HTMLElement } {
  const body = document.createElement("span");
  body.className = "body";
  const label = document.createElement("span");
  label.className = "label";
  label.textContent = entry.label ?? "";
  const text = document.createElement("span");
  text.className = entry.isSecret ? "text masked" : "text";
  text.textContent = entry.isSecret ? MASK : preview(entry.content);
  body.append(label, text);
  return { body, label, text };
}

export function reportError(what: string, error: unknown): void {
  console.error(what, error);
  showToast(`${what}: ${String(error)}`);
}

export interface ListConfig {
  api: Api;
  root: HTMLElement;
  emptyText: string;
  load(filter: string): Promise<Entry[]>;
  /** Fills a row after the number and badge (body, action buttons). */
  renderRow(entry: Entry, row: HTMLElement, index: number, count: number): void;
  /** While true (e.g. an inline editor is open) refreshes are skipped; call refresh() after. */
  busy?(): boolean;
}

export interface ListView {
  refresh(): Promise<void>;
}

const SEPARATOR_KEY = "khapun.separator";
const SEPARATOR_LABELS: Record<Separator, string> = {
  newline: "Newline",
  blankLine: "Blank line",
  space: "Space",
  none: "Nothing",
};

const realClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => window.setTimeout(fn, ms),
  clearTimeout: (handle) => window.clearTimeout(handle as number),
};

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  return node;
}

export function mountList(cfg: ListConfig): ListView {
  const { api, root } = cfg;

  const header = el("header", "search");
  const search = el("input", "search-input");
  search.type = "search";
  search.placeholder = "Search";
  search.spellcheck = false;
  search.autocomplete = "off";
  const chip = el("span", "chip");
  chip.hidden = true;
  header.append(search, chip);

  const list = el("ul", "list");
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-multiselectable", "true");
  const empty = el("p", "empty");

  const footer = el("footer", "footer");
  const pasteButton = el("button", "primary");
  pasteButton.type = "button";
  const separator = el("select", "separator");
  separator.title = "Separator between pasted entries";
  for (const s of SEPARATORS) separator.add(new Option(SEPARATOR_LABELS[s], s));
  separator.value = parseSeparator(localStorage.getItem(SEPARATOR_KEY));
  separator.addEventListener("change", () => localStorage.setItem(SEPARATOR_KEY, separator.value));
  const selectAll = el("button", "");
  selectAll.type = "button";
  selectAll.textContent = "Select all";
  const clear = el("button", "");
  clear.type = "button";
  clear.textContent = "Clear";
  const spacer = el("span", "spacer");
  footer.append(selectAll, clear, spacer, separator, pasteButton);

  root.replaceChildren(header, list, empty, footer);

  let rows = new Map<number, HTMLElement>();
  let lastHighlighted: number | null = null;
  const selection = new Selection(realClock, paint);

  function paint(state: SelectionState): void {
    for (const [id, row] of rows) {
      const order = selection.selectionBadge(id);
      row.classList.toggle("selected", order !== null);
      row.setAttribute("aria-selected", String(order !== null));
      const badge = row.querySelector<HTMLElement>(".badge");
      if (badge) badge.textContent = order === null ? "" : circled(order);
      row.classList.toggle("highlighted", id === state.highlighted);
    }
    if (state.highlighted !== lastHighlighted && state.highlighted !== null) {
      rows.get(state.highlighted)?.scrollIntoView({ block: "nearest" });
    }
    lastHighlighted = state.highlighted;
    chip.hidden = state.pendingDigits === "";
    chip.textContent = `#${state.pendingDigits === "0" ? "10" : state.pendingDigits}`;
    const n = state.selected.length;
    pasteButton.textContent = n > 0 ? `Paste ${n}` : "Paste";
    pasteButton.disabled = state.visibleIds.length === 0;
  }

  function render(entries: Entry[]): void {
    rows = new Map();
    const items = entries.map((entry, index) => {
      const row = el("li", "row");
      row.dataset.id = String(entry.id);
      row.setAttribute("role", "option");
      const num = el("span", "num");
      num.textContent = String(index + 1);
      const badge = el("span", "badge");
      row.append(num, badge);
      cfg.renderRow(entry, row, index, entries.length);
      rows.set(entry.id, row);
      return row;
    });
    list.replaceChildren(...items);
    empty.textContent = entries.length === 0 ? (search.value.trim() ? "No matches" : cfg.emptyText) : "";
    empty.hidden = entries.length > 0;
    selection.setVisible(entries.map((e) => e.id));
  }

  let seq = 0;
  async function refresh(): Promise<void> {
    if (cfg.busy?.()) return;
    const mine = ++seq;
    try {
      const entries = await cfg.load(search.value);
      if (mine === seq && !cfg.busy?.()) render(entries);
    } catch (error) {
      if (mine === seq) reportError("Could not load entries", error);
    }
  }

  async function paste(): Promise<void> {
    // Enter right after Shift+digit: count the number still being typed.
    if (selection.state().pendingDigits !== "") {
      selection.keyUp({ code: "ShiftLeft", key: "Shift", shiftKey: false, metaKey: false, ctrlKey: false });
    }
    const state = selection.state();
    const ids = state.selected.length > 0 ? selection.orderedSelectedIds() : state.highlighted === null ? [] : [state.highlighted];
    if (ids.length === 0) return;
    try {
      const outcome = await api.pasteEntries(ids, parseSeparator(separator.value));
      selection.clear();
      if (outcome === "copiedOnly") {
        showToast("Copied. Press Cmd+V / Ctrl+V to paste", {
          durationMs: 10000,
          action: {
            label: "Open settings",
            onClick: () => void api.openAccessibilitySettings().catch((e: unknown) => reportError("Could not open settings", e)),
          },
        });
      }
    } catch (error) {
      reportError("Paste failed", error);
    }
  }

  // Keep keyboard focus in the search box when clicking rows and buttons.
  const keepFocus = (e: MouseEvent): void => {
    if (!(e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement)) e.preventDefault();
  };
  list.addEventListener("mousedown", keepFocus);
  footer.addEventListener("mousedown", keepFocus);

  list.addEventListener("click", (e) => {
    if (!(e.target instanceof Element) || e.target.closest("button, input")) return;
    const id = Number(e.target.closest<HTMLElement>(".row")?.dataset.id);
    if (!Number.isFinite(id)) return;
    if (e.shiftKey) selection.shiftClick(id);
    else selection.click(id);
  });
  pasteButton.addEventListener("click", () => void paste());
  selectAll.addEventListener("click", () => selection.selectAll());
  clear.addEventListener("click", () => selection.clear());
  search.addEventListener("input", () => void refresh());

  window.addEventListener("keydown", (e) => {
    const t = e.target;
    // Inline editors and the separator <select> keep their own keys.
    if ((t instanceof HTMLInputElement && t !== search) || t instanceof HTMLSelectElement) return;
    if (e.key === "Enter") {
      if (e.isComposing || t instanceof HTMLButtonElement) return;
      e.preventDefault();
      void paste();
      return;
    }
    if (selection.keyDown(e)) {
      e.preventDefault();
      return;
    }
    if (e.code === "Escape") {
      e.preventDefault();
      void api.hideWindow().catch((error: unknown) => reportError("Could not hide window", error));
    }
  });
  window.addEventListener("keyup", (e) => selection.keyUp(e));

  void api.onFocusChanged((focused) => {
    if (focused) {
      search.focus();
      void refresh();
    } else {
      selection.reset();
    }
  });
  void api.onHistoryChanged(() => void refresh());

  search.focus();
  paint(selection.state());
  void refresh();

  return { refresh };
}
