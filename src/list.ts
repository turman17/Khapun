/// <reference types="vite/client" />
// Shared two-pane shell for the History and Favorites windows: filter bar,
// day-grouped numbered list on the left, preview + Information on the right,
// footer with the live clipboard status, "Paste N" and the Actions menu.
// Ticked entries are copied to the clipboard as soon as the set changes.
// Pure helpers at the top (unit tested); DOM code below stays thin.

import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { LogicalSize } from "@tauri-apps/api/dpi";
import { WebviewWindow, getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { svg, type IconName } from "./icons";
import * as ipc from "./ipc";
import { lockedPanel } from "./locked";
import { SEPARATORS, isHistoryLocked, type Entry, type Separator } from "./ipc";
import { createMenu, type MenuItem } from "./menu";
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

const JOINERS: Record<Separator, string> = { newline: "\n", blankLine: "\n\n", space: " ", none: "" };

/** The text a paste of `texts` produces, mirroring the Rust join. */
export function joinTexts(texts: readonly string[], separator: Separator): string {
  return texts.join(JOINERS[separator]);
}

/** Footer status for the live clipboard: what Cmd/Ctrl+V pastes right now. */
export function clipboardStatus(ticked: number, mac: boolean): string {
  if (ticked === 0) return "Nothing selected";
  const what = ticked === 1 ? "1 entry" : `${ticked} entries`;
  return `${what} on clipboard · ${mac ? "⌘V" : "Ctrl+V"} anywhere`;
}

/** Favorites search: label always, content only for non-secret entries. */
export function matchesFavorite(entry: Entry, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (q === "") return true;
  if (entry.label?.toLowerCase().includes(q)) return true;
  return !entry.isSecret && entry.content.toLowerCase().includes(q);
}

/** Counts for the Information panel: characters are code points, words are runs of non-space. */
export function textStats(text: string): { characters: number; words: number } {
  return { characters: [...text].length, words: text.match(/\S+/g)?.length ?? 0 };
}

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAY_MS = 86_400_000;

/** "Today", "Yesterday", a weekday within the last week, else "3 Dec" (or "3 Dec 2025" in another year). */
export function dayLabel(date: Date, now: Date): string {
  const startOf = (d: Date): number => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  // Rounded: a DST change makes a calendar day 23 or 25 hours long.
  const days = Math.round((startOf(now) - startOf(date)) / DAY_MS);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days > 1 && days < 7) return WEEKDAYS[date.getDay()] ?? "";
  const dayMonth = `${date.getDate()} ${MONTHS[date.getMonth()] ?? ""}`;
  return date.getFullYear() === now.getFullYear() ? dayMonth : `${dayMonth} ${date.getFullYear()}`;
}

/** "Today at 15:55:23". */
export function copiedLabel(iso: string, now: Date): string {
  const d = new Date(iso);
  const two = (n: number): string => String(n).padStart(2, "0");
  return `${dayLabel(d, now)} at ${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}`;
}

export interface Group {
  title: string;
  entries: Entry[];
}

/** Consecutive entries (newest first) grouped under their last-used day; order is kept. */
export function groupByDay(entries: readonly Entry[], now: Date): Group[] {
  const groups: Group[] = [];
  for (const entry of entries) {
    const title = dayLabel(new Date(entry.lastUsedAt), now);
    const last = groups.at(-1);
    if (last?.title === title) last.entries.push(entry);
    else groups.push({ title, entries: [entry] });
  }
  return groups;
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
  copyEntries: typeof ipc.copyEntries;
  onHistoryChanged: typeof ipc.onHistoryChanged;
  openAccessibilitySettings(): Promise<void>;
  hideWindow(): Promise<void>;
  /** Favorites' back button: bring up History, hide this window. */
  showHistory(): Promise<void>;
  onFocusChanged(handler: (focused: boolean) => void): Promise<UnlistenFn>;
  /** Restore the last window size and save it on every resize. */
  persistSize(): Promise<void>;
  /** Drops a history that can no longer be decrypted. */
  resetHistory(): Promise<void>;
  /** Retries the saved keychain key; keychain only. */
  openPermission: typeof ipc.openPermission;
}

function tauriApi(): Api {
  const win = getCurrentWebviewWindow();
  const sizeKey = `khapun.size.${win.label}`;
  return {
    listEntries: ipc.listEntries,
    toggleFavorite: ipc.toggleFavorite,
    setLabel: ipc.setLabel,
    moveEntry: ipc.moveEntry,
    deleteEntry: ipc.deleteEntry,
    setSecret: ipc.setSecret,
    revealSecret: ipc.revealSecret,
    pasteEntries: ipc.pasteEntries,
    copyEntries: ipc.copyEntries,
    onHistoryChanged: ipc.onHistoryChanged,
    resetHistory: ipc.resetHistory,
    openPermission: ipc.openPermission,
    openAccessibilitySettings: () => invoke("open_accessibility_settings"),
    hideWindow: () => win.hide(),
    async showHistory() {
      const history = await WebviewWindow.getByLabel("history");
      await history?.show();
      await history?.setFocus();
      await win.hide();
    },
    onFocusChanged: (handler) => win.onFocusChanged(({ payload }) => handler(payload)),
    async persistSize() {
      const saved = parseSize(localStorage.getItem(sizeKey));
      if (saved) await win.setSize(new LogicalSize(saved.width, saved.height));
      await win.onResized(({ payload }) => {
        void win.scaleFactor().then((scale) => {
          const { width, height } = payload.toLogical(scale);
          localStorage.setItem(sizeKey, JSON.stringify({ width: Math.round(width), height: Math.round(height) }));
        });
      });
    },
  };
}

function parseSize(raw: string | null): { width: number; height: number } | null {
  try {
    const v: unknown = JSON.parse(raw ?? "null");
    if (typeof v !== "object" || v === null) return null;
    const { width, height } = v as Record<string, unknown>;
    return typeof width === "number" && typeof height === "number" ? { width, height } : null;
  } catch {
    return null;
  }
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

export function reportError(what: string, error: unknown): void {
  console.error(what, error);
  showToast(`${what}: ${String(error)}`);
}

export interface InfoRow {
  label: string;
  value: string | Node;
}

export interface EmptyState {
  icon: IconName;
  title: string;
  hint: string;
}

export interface ListConfig {
  api: Api;
  root: HTMLElement;
  /** Filter box placeholder. */
  placeholder: string;
  /** Shown when there is nothing to list (a search with no matches has its own). */
  empty: EmptyState;
  load(filter: string): Promise<Entry[]>;
  /** One list heading per day, or this single heading (Favorites keep a manual order). */
  heading?: string;
  /** Shows the back chevron. */
  onBack?(): void;
  /** Row text: favorites put their label first. */
  rowLabel?(entry: Entry): string | null;
  /** Window-specific actions on the highlighted entry, shown above the shared ones. */
  actions(entry: Entry, index: number, count: number): MenuItem[];
  /** Extra Information rows for the highlighted entry. */
  infoRows?(entry: Entry): InfoRow[];
  /** Controls next to the preview heading (e.g. hold-to-reveal for secrets). */
  previewTools?(entry: Entry, text: HTMLElement): Node[];
  /** While true (e.g. an inline editor is open) refreshes are skipped; call refresh() after. */
  busy?(): boolean;
}

export interface ListView {
  refresh(): Promise<void>;
  /** Hides the entry now and commits after the undo toast expires. */
  removeLater(id: number, message: string, commit: () => Promise<unknown>): void;
}

const SEPARATOR_KEY = "khapun.separator";
const SEPARATOR_LABELS: Record<Separator, string> = {
  newline: "Newline",
  blankLine: "Blank line",
  space: "Space",
  none: "Nothing",
};
const UNDO_MS = 5000;
const COPY_DEBOUNCE_MS = 150;
const IS_MAC = /Mac|iPhone|iPad/.test(navigator.userAgent);
const NO_MATCHES: EmptyState = { icon: "search", title: "No matches", hint: "Try a different search." };

const realClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => window.setTimeout(fn, ms),
  clearTimeout: (handle) => window.clearTimeout(handle as number),
};

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, html?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  if (html !== undefined) node.innerHTML = html;
  return node;
}

function button(className: string, html: string): HTMLButtonElement {
  const b = el("button", className, html);
  b.type = "button";
  return b;
}

export function mountList(cfg: ListConfig): ListView {
  const { api, root } = cfg;
  // Translucent over the window's vibrancy on macOS; solid elsewhere.
  document.documentElement.classList.toggle("vibrant", IS_MAC);

  // Top bar: back, filter, pending-number chip, type filter placeholder.
  const header = el("header", "topbar");
  header.dataset.tauriDragRegion = "";
  const back = button("icon-button back", svg("back"));
  back.title = "Back to History";
  back.setAttribute("aria-label", "Back to History");
  back.hidden = !cfg.onBack;
  const search = el("input", "filter");
  search.type = "search";
  search.placeholder = cfg.placeholder;
  search.spellcheck = false;
  search.autocomplete = "off";
  const chip = el("span", "chip");
  chip.hidden = true;
  const types = button("types", `${svg("list")}<span>All Types</span>${svg("chevronDown")}`);
  types.disabled = true;
  types.title = "Only text is captured for now";
  header.append(back, el("span", "search-icon", svg("search")), search, chip, types);

  // Body: list | detail.
  const body = el("div", "panes");
  const listPane = el("div", "list-pane");
  const list = el("ul", "list");
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-multiselectable", "true");
  const empty = el("div", "empty");
  listPane.append(list, empty);

  const detail = el("section", "detail");
  const previewHead = el("div", "preview-head");
  const previewText = el("pre", "preview");
  const info = el("div", "info");
  detail.append(previewHead, previewText, info);
  body.append(listPane, detail);

  // Footer: separator and live clipboard status | Paste N, Actions.
  const footer = el("footer", "footer");
  const status = el("div", "status");
  const statusText = el("span", "status-text");
  status.setAttribute("aria-live", "polite");
  const separatorButton = button("separator-indicator", "");
  separatorButton.title = "Separator between pasted entries (click to change)";
  const pasteButton = button("button primary", "");
  const kbd = IS_MAC ? "<kbd>⌘</kbd><kbd>K</kbd>" : "<kbd>Ctrl</kbd><kbd>K</kbd>";
  const actionsButton = button("button", `<span>Actions</span>${kbd}`);
  actionsButton.setAttribute("aria-haspopup", "menu");
  const menu = createMenu(() => actionsButton.setAttribute("aria-expanded", "false"));
  status.append(separatorButton, statusText);
  footer.append(status, el("span", "spacer"), pasteButton, actionsButton, menu.element);

  root.replaceChildren(header, body, footer);

  let entries: Entry[] = [];
  let byId = new Map<number, Entry>();
  let rows = new Map<number, HTMLElement>();
  let lastHighlighted: number | null = null;
  let renderVersion = 0;
  let detailKey = "";
  const pendingRemoval = new Set<number>();
  let separator = parseSeparator(localStorage.getItem(SEPARATOR_KEY));
  const selection = new Selection(realClock, paint);
  /** Ticked ids + separator last sent to the clipboard (or queued to be). */
  let copiedKey = "";
  let copyTimer: number | undefined;

  function setSeparator(s: Separator): void {
    separator = s;
    localStorage.setItem(SEPARATOR_KEY, s);
    separatorButton.innerHTML = `${svg("separator")}<span>${SEPARATOR_LABELS[s]}</span>`;
    paint(selection.state());
  }

  function paint(state: SelectionState): void {
    for (const [id, row] of rows) {
      const order = selection.selectionBadge(id);
      row.classList.toggle("selected", order !== null);
      row.setAttribute("aria-selected", String(order !== null));
      const tick = row.querySelector<HTMLElement>(".tick");
      if (tick) {
        tick.textContent = String(order ?? selection.displayNumber(id) ?? "");
        tick.classList.toggle("on", order !== null);
        tick.setAttribute("aria-checked", String(order !== null));
      }
      row.classList.toggle("highlighted", id === state.highlighted);
    }
    if (state.highlighted !== lastHighlighted && state.highlighted !== null) {
      rows.get(state.highlighted)?.scrollIntoView({ block: "nearest" });
    }
    lastHighlighted = state.highlighted;
    chip.hidden = state.pendingDigits === "";
    chip.textContent = `#${state.pendingDigits === "0" ? "10" : state.pendingDigits}`;
    const n = state.selected.length;
    pasteButton.innerHTML = `<span>${n > 0 ? `Paste ${n}` : "Paste"}</span><kbd>${svg("enter")}</kbd>`;
    pasteButton.disabled = state.visibleIds.length === 0;
    statusText.textContent = clipboardStatus(n, IS_MAC);
    status.classList.toggle("live", n > 0);
    syncClipboard(state.selected);
    paintDetail(state);
  }

  /** Keep the clipboard equal to the ticked entries; an empty set leaves it alone. */
  function syncClipboard(ids: readonly number[]): void {
    const key = ids.length === 0 ? "" : `${ids.join(",")}|${separator}`;
    if (key === copiedKey) return;
    copiedKey = key;
    window.clearTimeout(copyTimer);
    if (key === "") return;
    const picked = [...ids];
    copyTimer = window.setTimeout(() => {
      api.copyEntries(picked, separator).catch((e: unknown) => {
        copiedKey = "";
        reportError("Could not copy", e);
      });
    }, COPY_DEBOUNCE_MS);
  }

  function infoRow(row: InfoRow): HTMLElement {
    const line = el("div", "info-row");
    const label = el("span", "info-label");
    label.textContent = row.label;
    const value = el("span", "info-value");
    value.append(row.value);
    line.append(label, value);
    return line;
  }

  function paintDetail(state: SelectionState): void {
    const multi = state.selected.length > 1;
    const ids = multi ? state.selected : state.highlighted === null ? [] : [state.highlighted];
    const key = `${renderVersion}|${ids.join(",")}|${separator}`;
    if (key === detailKey || cfg.busy?.()) return;
    detailKey = key;

    const picked = ids.map((id) => byId.get(id)).filter((e): e is Entry => e !== undefined);
    const first = picked[0];
    detail.hidden = first === undefined;
    if (first === undefined) return;

    const now = new Date();
    const heading = el("h2", "section-title");
    const rowsOut: InfoRow[] = [];
    if (multi) {
      const text = joinTexts(
        picked.map((e) => (e.isSecret ? MASK : e.content)),
        separator,
      );
      heading.textContent = `${picked.length} entries, pasted in this order`;
      previewHead.replaceChildren(heading);
      previewText.textContent = text;
      rowsOut.push({ label: "Entries", value: String(picked.length) });
      rowsOut.push({ label: "Separator", value: SEPARATOR_LABELS[separator] });
      if (!picked.some((e) => e.isSecret)) {
        const stats = textStats(text);
        rowsOut.push({ label: "Characters", value: String(stats.characters) });
        rowsOut.push({ label: "Words", value: String(stats.words) });
      }
    } else {
      heading.textContent = first.label ?? "Preview";
      previewHead.replaceChildren(heading, ...(cfg.previewTools?.(first, previewText) ?? []));
      previewText.textContent = first.isSecret ? MASK : first.content;
      if (first.sourceApp) rowsOut.push({ label: "Source", value: first.sourceApp });
      rowsOut.push({ label: "Type", value: first.isSecret ? "Secret text" : "Text" });
      if (!first.isSecret) {
        const stats = textStats(first.content);
        rowsOut.push({ label: "Characters", value: String(stats.characters) });
        rowsOut.push({ label: "Words", value: String(stats.words) });
      }
      rowsOut.push({ label: "Copied", value: copiedLabel(first.lastUsedAt, now) });
      rowsOut.push(...(cfg.infoRows?.(first) ?? []));
    }
    previewText.classList.toggle("masked", !multi && first.isSecret);
    previewText.scrollTop = 0;
    const title = el("h2", "section-title");
    title.textContent = "Information";
    info.replaceChildren(title, ...rowsOut.map(infoRow));
  }

  function rowElement(entry: Entry, index: number): HTMLElement {
    const row = el("li", "row");
    row.dataset.id = String(entry.id);
    row.setAttribute("role", "option");
    const icon = entry.isSecret ? "lock" : entry.isFavorite && !cfg.heading ? "star" : "doc";
    const glyph = el("span", `glyph glyph-${icon}`, svg(icon));
    const text = el("span", "row-text");
    const label = cfg.rowLabel?.(entry);
    if (label) text.append(Object.assign(el("span", "row-label"), { textContent: label }));
    const content = el("span", entry.isSecret ? "row-content masked" : "row-content");
    content.textContent = entry.isSecret ? MASK : preview(entry.content);
    text.append(content);
    // Shows the entry number; hover turns it into an empty circle, ticked into a filled one with the paste order.
    const tick = el("span", "tick");
    tick.textContent = String(index + 1);
    tick.setAttribute("role", "checkbox");
    tick.setAttribute("aria-label", "Tick for paste");
    tick.title = "Tick (or Cmd/Ctrl+click the row)";
    row.append(glyph, text, tick);
    rows.set(entry.id, row);
    return row;
  }

  function render(loaded: Entry[]): void {
    entries = loaded;
    byId = new Map(loaded.map((e) => [e.id, e]));
    rows = new Map();
    renderVersion++;
    const groups = cfg.heading ? [{ title: cfg.heading, entries: loaded }] : groupByDay(loaded, new Date());
    let index = 0;
    const items: HTMLElement[] = [];
    for (const group of groups) {
      if (group.entries.length === 0) continue;
      const head = el("li", "group");
      head.setAttribute("role", "presentation");
      head.textContent = group.title;
      items.push(head, ...group.entries.map((e) => rowElement(e, index++)));
    }
    list.replaceChildren(...items);
    const state = search.value.trim() ? NO_MATCHES : cfg.empty;
    empty.replaceChildren();
    if (loaded.length === 0) {
      empty.innerHTML = svg(state.icon);
      empty.append(Object.assign(el("p", "empty-title"), { textContent: state.title }), Object.assign(el("p", "empty-hint"), { textContent: state.hint }));
    }
    empty.hidden = loaded.length > 0;
    selection.setVisible(loaded.map((e) => e.id));
  }

  /** The list was replaced by the "can't be unlocked" panel. */
  let locked = false;

  function showLocked(): void {
    locked = true;
    window.clearTimeout(copyTimer);
    selection.clear();
    menu.close();
    const panel = lockedPanel({
      reset: () => api.resetHistory().then(() => location.reload()),
      tryAgain: () => api.openPermission("keychain").then(() => location.reload()),
      // Closing only hides the window; nothing else is called.
      quit: () => void api.hideWindow().catch((e: unknown) => reportError("Could not close", e)),
    });
    panel.dataset.tauriDragRegion = "";
    root.replaceChildren(panel);
  }

  let seq = 0;
  async function refresh(): Promise<void> {
    if (cfg.busy?.()) return;
    const mine = ++seq;
    try {
      const loaded = (await cfg.load(search.value)).filter((e) => !pendingRemoval.has(e.id));
      // The key came back (or the history was reset elsewhere): rebuild the list.
      if (locked) location.reload();
      else if (mine === seq && !cfg.busy?.()) render(loaded);
    } catch (error) {
      if (mine !== seq) return;
      if (isHistoryLocked(error)) {
        if (!locked) showLocked();
      } else {
        reportError("Could not load entries", error);
      }
    }
  }

  function removeLater(id: number, message: string, commit: () => Promise<unknown>): void {
    pendingRemoval.add(id);
    void refresh();
    showToast(message, {
      durationMs: UNDO_MS,
      action: {
        label: "Undo",
        onClick: () => {
          pendingRemoval.delete(id);
          void refresh();
        },
      },
      onExpire: () => {
        commit()
          .catch((e: unknown) => reportError("Could not remove", e))
          .finally(() => {
            pendingRemoval.delete(id);
            void refresh();
          });
      },
    });
  }

  /** The ticked entries in order, or the highlighted one when nothing is ticked. */
  function targetIds(): number[] {
    // Enter right after Shift+digit: count the number still being typed.
    if (selection.state().pendingDigits !== "") {
      selection.keyUp({ code: "ShiftLeft", key: "Shift", shiftKey: false, metaKey: false, ctrlKey: false });
    }
    const state = selection.state();
    if (state.selected.length > 0) return selection.orderedSelectedIds();
    return state.highlighted === null ? [] : [state.highlighted];
  }

  /** Copy now (no debounce) and hide, so the user pastes with Cmd/Ctrl+V. */
  async function copyAndClose(): Promise<void> {
    const ids = targetIds();
    if (ids.length === 0) return;
    window.clearTimeout(copyTimer);
    try {
      await api.copyEntries(ids, separator);
      selection.clear();
      await api.hideWindow();
    } catch (error) {
      reportError("Could not copy", error);
    }
  }

  async function paste(): Promise<void> {
    const ids = targetIds();
    if (ids.length === 0) return;
    window.clearTimeout(copyTimer);
    try {
      const outcome = await api.pasteEntries(ids, separator);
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

  function openMenu(): void {
    const state = selection.state();
    const highlighted = state.highlighted === null ? undefined : byId.get(state.highlighted);
    const items: MenuItem[] = [];
    if (highlighted) {
      items.push(...cfg.actions(highlighted, entries.indexOf(highlighted), entries.length), { kind: "divider" });
    }
    items.push(
      { kind: "item", label: "Copy & close", run: () => void copyAndClose(), disabled: entries.length === 0 },
      { kind: "divider" },
      { kind: "item", label: "Select all", run: () => selection.selectAll(), disabled: entries.length === 0 },
      { kind: "item", label: "Clear selection", run: () => selection.clear(), disabled: state.selected.length === 0 },
      { kind: "divider" },
      { kind: "heading", label: "Separator" },
      ...SEPARATORS.map(
        (s): MenuItem => ({ kind: "item", label: SEPARATOR_LABELS[s], checked: s === separator, run: () => setSeparator(s) }),
      ),
    );
    menu.open(items);
    actionsButton.setAttribute("aria-expanded", "true");
  }

  const toggleMenu = (): void => (menu.isOpen() ? menu.close() : openMenu());

  // Keep keyboard focus in the filter box when clicking rows and buttons.
  const keepFocus = (e: MouseEvent): void => {
    if (!(e.target instanceof HTMLInputElement)) e.preventDefault();
  };
  list.addEventListener("mousedown", keepFocus);
  footer.addEventListener("mousedown", keepFocus);
  header.addEventListener("mousedown", (e) => {
    if (e.target instanceof Element && e.target.closest("button")) e.preventDefault();
  });

  list.addEventListener("click", (e) => {
    if (!(e.target instanceof Element)) return;
    const id = Number(e.target.closest<HTMLElement>(".row")?.dataset.id);
    if (!Number.isFinite(id)) return;
    if (e.shiftKey) selection.shiftClick(id);
    else if (e.metaKey || e.ctrlKey || e.target.closest(".tick")) selection.click(id);
    else selection.highlight(id);
  });
  pasteButton.addEventListener("click", () => void paste());
  actionsButton.addEventListener("click", toggleMenu);
  separatorButton.addEventListener("click", () => {
    setSeparator(SEPARATORS[(SEPARATORS.indexOf(separator) + 1) % SEPARATORS.length] ?? "newline");
  });
  back.addEventListener("click", () => cfg.onBack?.());
  search.addEventListener("input", () => void refresh());
  document.addEventListener("mousedown", (e) => {
    if (menu.isOpen() && e.target instanceof Node && !menu.element.contains(e.target) && !actionsButton.contains(e.target)) {
      menu.close();
    }
  });

  window.addEventListener("keydown", (e) => {
    // The locked panel has only its buttons; Escape still hides below.
    if (locked && e.code !== "Escape") return;
    const t = e.target;
    // Inline editors keep their own keys.
    if (t instanceof HTMLInputElement && t !== search) return;
    if (menu.keyDown(e)) {
      e.preventDefault();
      return;
    }
    if ((e.metaKey || e.ctrlKey) && e.code === "KeyK") {
      e.preventDefault();
      openMenu();
      return;
    }
    if (e.key === "Enter") {
      if (e.isComposing || t instanceof HTMLButtonElement) return;
      e.preventDefault();
      void (e.metaKey || e.ctrlKey ? copyAndClose() : paste());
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
      menu.close();
      selection.reset();
    }
  });
  void api.onHistoryChanged(() => void refresh());
  void api.persistSize().catch((e: unknown) => console.error("Could not restore window size", e));

  search.focus();
  setSeparator(separator);
  void refresh();

  return {
    refresh,
    removeLater,
  };
}
