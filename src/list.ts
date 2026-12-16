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
import { lockedPanel, type LockedKind } from "./locked";
import { SEPARATORS, isHistoryLocked, isHistoryNewer, type Entry, type EntryKind, type PermissionStatus, type Separator } from "./ipc";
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

/** Footer status for the live clipboard: what Cmd/Ctrl+V pastes right now.
 * When images are among the ticked entries, the paste happens entry by entry
 * in order instead of a single clipboard write, so the hint changes too. */
export function clipboardStatus(ticked: number, mac: boolean, images = 0): string {
  if (ticked === 0) return "Nothing selected";
  const what = ticked === 1 ? "1 entry" : `${ticked} entries`;
  if (images === 0) return `${what} on clipboard · ${mac ? "⌘V" : "Ctrl+V"} anywhere`;
  const whatImages = images === 1 ? "1 image" : `${images} images`;
  return `${what}, ${whatImages} · Enter pastes in order`;
}

/** Whether the "can't paste for you yet" banner should show: macOS only, and only
 * while Accessibility is reported not granted (a stale grant from an older,
 * differently-signed build looks the same as never granted). */
export function showAccessibilityBanner(mac: boolean, statuses: readonly PermissionStatus[]): boolean {
  return mac && statuses.some((s) => s.kind === "accessibility" && s.state === "notGranted");
}

export const ACCESSIBILITY_HINT = "Enter copies only until Accessibility is granted";

/** Footer status: the Accessibility hint takes over while the banner is shown. */
export function footerStatus(ticked: number, mac: boolean, images: number, bannerShown: boolean): string {
  return bannerShown ? ACCESSIBILITY_HINT : clipboardStatus(ticked, mac, images);
}

/** Favorites search: label always; content only for non-secret, non-image entries
 * (image entries have no text content, and the backend only matches their label). */
export function matchesFavorite(entry: Entry, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (q === "") return true;
  if (entry.label?.toLowerCase().includes(q)) return true;
  if (entry.kind === "image") return false;
  return !entry.isSecret && entry.content.toLowerCase().includes(q);
}

const KIND_ICONS: Record<EntryKind, IconName> = { text: "doc", link: "link", file: "file", image: "image" };
const TYPE_LABELS: Record<EntryKind, string> = { text: "Text", link: "Link", file: "File", image: "Image" };

/** Row/preview icon: secret and (outside Favorites) starred entries override the kind icon. */
export function kindIcon(entry: Entry, inFavorites: boolean): IconName {
  if (entry.isSecret) return "lock";
  if (entry.isFavorite && !inFavorites) return "star";
  return KIND_ICONS[entry.kind];
}

/** An image entry has no text content; this is its row/preview text. */
export function imageLabel(entry: Entry): string {
  if (entry.label) return entry.label;
  return entry.width && entry.height ? `Image ${entry.width}×${entry.height}` : "Image";
}

const VIDEO_EXTENSIONS = new Set(["mp4", "mov", "m4v", "avi", "mkv", "webm", "wmv", "flv", "mpg", "mpeg", "3gp"]);
const DOCUMENT_EXTENSIONS = new Set([
  "doc",
  "docx",
  "rtf",
  "odt",
  "pages",
  "txt",
  "md",
  "key",
  "ppt",
  "pptx",
  "odp",
  "xls",
  "xlsx",
  "numbers",
  "csv",
]);

/** A `File` entry's Information "Kind" row: "Video" / "PDF" / "Document" by the
 * first path's extension, else "File". `content` is one path per line. */
export function fileKindLabel(content: string): string {
  const firstLine = content
    .split("\n")
    .map((line) => line.trim())
    .find((line) => line !== "");
  if (!firstLine) return "File";
  const name = firstLine.split(/[/\\]/).pop() ?? firstLine;
  const ext = /\.([a-z0-9]+)$/i.exec(name)?.[1]?.toLowerCase();
  if (ext === "pdf") return "PDF";
  if (ext && VIDEO_EXTENSIONS.has(ext)) return "Video";
  if (ext && DOCUMENT_EXTENSIONS.has(ext)) return "Document";
  return "File";
}

/** The host of a link entry's URL, or null if it doesn't parse as one. */
export function linkHost(url: string): string | null {
  try {
    return new URL(url.trim()).host || null;
  } catch {
    return null;
  }
}

/** One line of a multi-selection preview: images are shown as a bracketed placeholder. */
export function multiPreviewLine(entry: Entry): string {
  if (entry.kind === "image") return `[${imageLabel(entry)}]`;
  return entry.isSecret ? MASK : entry.content;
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
  /** macOS: drops the stale TCC entry and re-prompts. */
  resetAccessibility: typeof ipc.resetAccessibility;
  restartApp: typeof ipc.restartApp;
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
    resetAccessibility: ipc.resetAccessibility,
    restartApp: ipc.restartApp,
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
export const IS_MAC = /Mac|iPhone|iPad/.test(navigator.userAgent);
const NO_MATCHES: EmptyState = { icon: "search", title: "No matches", hint: "Try a different search." };

const hasTauri = (): boolean => "__TAURI_INTERNALS__" in window;

/** Link or file entry: opens with the default browser / OS app. No-op outside Tauri (dev mock). */
export function openEntry(id: number): Promise<void> {
  return hasTauri() ? ipc.openEntry(id) : Promise.resolve(console.info("[dev] open entry", id));
}

/** File or image entry: shows it in Finder/Explorer. No-op outside Tauri (dev mock). */
export function revealEntry(id: number): Promise<void> {
  return hasTauri() ? ipc.revealEntry(id) : Promise.resolve(console.info("[dev] reveal entry", id));
}

/** Accessibility/keychain status for the banner poll. In the dev mock, `?ax=denied`
 * reports Accessibility as not granted (mirroring mockSettingsApi's Welcome/Settings check). */
export function permissionStatus(): Promise<PermissionStatus[]> {
  if (hasTauri()) return ipc.permissionStatus();
  const denied = new URLSearchParams(location.search).get("ax") === "denied";
  return Promise.resolve([
    { kind: "accessibility", state: denied ? "notGranted" : "granted", detail: "" },
    { kind: "keychain", state: "granted", detail: "" },
  ]);
}

/** Actions menu items for a link/file/image entry's kind, above the shared window-specific ones. */
export function kindActions(entry: Entry): MenuItem[] {
  const items: MenuItem[] = [];
  // Files only get Reveal: opening one could run it.
  if (entry.kind === "link") {
    items.push({ kind: "item", label: "Open", run: () => void openEntry(entry.id).catch((e: unknown) => reportError("Could not open", e)) });
  }
  if (entry.kind === "file" || entry.kind === "image") {
    items.push({
      kind: "item",
      label: IS_MAC ? "Reveal in Finder" : "Show in Explorer",
      run: () => void revealEntry(entry.id).catch((e: unknown) => reportError("Could not reveal", e)),
    });
  }
  return items;
}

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
  types.title = "Type filtering is coming soon";
  header.append(back, el("span", "search-icon", svg("search")), search, chip, types);

  // Accessibility banner: macOS only, shown while Accessibility isn't granted.
  const banner = el("div", "ax-banner");
  banner.hidden = true;
  banner.setAttribute("role", "status");
  const bannerText = el("div", "ax-banner-text");
  bannerText.append(
    el("p", "ax-banner-title", "Khapun can’t paste for you yet"),
    el(
      "p",
      "ax-banner-hint",
      "Already listed in System Settings? Remove Khapun there and add it again; each unsigned build has a new identity.",
    ),
  );
  const bannerButton = button("button primary", "Grant Accessibility");
  bannerButton.addEventListener("click", () => {
    void api.openPermission("accessibility").catch((e: unknown) => reportError("Could not open Accessibility settings", e));
  });

  // "Still not granted" (Check again) or the reset hint; cleared by the next poll that hides the banner.
  const bannerStatus = el("p", "permission-note");
  bannerStatus.hidden = true;
  let bannerStatusTimer: number | undefined;
  const showBannerStatus = (text: string, autoHideMs: number | null): void => {
    bannerStatus.textContent = text;
    bannerStatus.hidden = false;
    window.clearTimeout(bannerStatusTimer);
    if (autoHideMs !== null) bannerStatusTimer = window.setTimeout(() => (bannerStatus.hidden = true), autoHideMs);
  };

  const checkAgainButton = button("button", "Check again");
  checkAgainButton.addEventListener("click", () => {
    checkAgainButton.disabled = true;
    void permissionStatus()
      .then((statuses) => {
        if (showAccessibilityBanner(IS_MAC, statuses)) {
          showBannerStatus("Still not granted", 3000);
        } else {
          bannerShown = false;
          banner.hidden = true;
          paint(selection.state());
        }
      })
      .catch((e: unknown) => reportError("Could not check Accessibility", e))
      .finally(() => (checkAgainButton.disabled = false));
  });

  const resetButton = button("button", "Reset and ask again");
  resetButton.addEventListener("click", () => {
    resetButton.disabled = true;
    void api
      .resetAccessibility()
      .then(() => showBannerStatus("Turn Khapun on in the dialog or in System Settings, then press Check again.", null))
      .catch((e: unknown) => reportError("Could not reset Accessibility", e))
      .finally(() => (resetButton.disabled = false));
  });

  const restartButton = button("button plain", "Restart Khapun");
  restartButton.addEventListener("click", () => {
    restartButton.disabled = true;
    void api.restartApp().catch((e: unknown) => {
      reportError("Could not restart Khapun", e);
      restartButton.disabled = false;
    });
  });

  const bannerActions = el("div", "permission-actions");
  bannerActions.append(bannerButton, checkAgainButton, resetButton, restartButton);
  bannerText.append(
    bannerActions,
    el("p", "permission-note", "If the switch is on but this still says Not granted, reset or restart."),
    bannerStatus,
  );
  banner.append(el("span", "ax-banner-icon", svg("lock")), bannerText);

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
  const mediaPreview = el("div", "media-preview");
  mediaPreview.hidden = true;
  const info = el("div", "info");
  detail.append(previewHead, previewText, mediaPreview, info);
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

  root.replaceChildren(header, banner, body, footer);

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
  let bannerShown = false;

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
    const images = state.selected.filter((id) => byId.get(id)?.kind === "image").length;
    statusText.textContent = footerStatus(n, IS_MAC, images, bannerShown);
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
    const isImage = !multi && first.kind === "image";
    const hasFileThumb = !multi && first.kind === "file" && Boolean(first.mediaUrl);
    mediaPreview.hidden = !(isImage || hasFileThumb);
    previewText.hidden = isImage;
    if (multi) {
      const text = joinTexts(
        picked.map(multiPreviewLine),
        separator,
      );
      heading.textContent = `${picked.length} entries, pasted in this order`;
      previewHead.replaceChildren(heading);
      previewText.textContent = text;
      rowsOut.push({ label: "Entries", value: String(picked.length) });
      rowsOut.push({ label: "Separator", value: SEPARATOR_LABELS[separator] });
      if (!picked.some((e) => e.isSecret || e.kind === "image")) {
        const stats = textStats(text);
        rowsOut.push({ label: "Characters", value: String(stats.characters) });
        rowsOut.push({ label: "Words", value: String(stats.words) });
      }
    } else {
      heading.textContent = first.label ?? "Preview";
      const tools = cfg.previewTools?.(first, previewText) ?? [];
      if (first.kind === "link") {
        const open = button("button small", "Open");
        open.addEventListener("click", () => void openEntry(first.id).catch((e: unknown) => reportError("Could not open", e)));
        tools.push(open);
      }
      previewHead.replaceChildren(heading, ...tools);
      if (isImage || hasFileThumb) {
        mediaPreview.replaceChildren();
        const img = el("img", "media-image");
        img.src = first.mediaUrl ?? "";
        img.alt = first.label ?? "";
        mediaPreview.append(img);
        if (isImage && first.width && first.height) mediaPreview.append(el("p", "media-caption", `${first.width}×${first.height} px`));
      }
      // The path list stays visible under a File entry's thumbnail, unlike an image entry's empty content.
      if (!isImage) previewText.textContent = first.isSecret ? MASK : first.content;
      if (first.sourceApp) rowsOut.push({ label: "Source", value: first.sourceApp });
      rowsOut.push({ label: "Type", value: first.isSecret ? "Secret text" : TYPE_LABELS[first.kind] });
      if (first.kind === "file") rowsOut.push({ label: "Kind", value: fileKindLabel(first.content) });
      if (first.kind === "text" && !first.isSecret) {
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
    const icon = kindIcon(entry, Boolean(cfg.heading));
    let glyph: HTMLElement;
    if ((entry.kind === "image" || entry.kind === "file") && entry.mediaUrl) {
      const thumb = el("img", "glyph thumb");
      thumb.src = entry.mediaUrl;
      thumb.alt = "";
      glyph = thumb;
    } else {
      glyph = el("span", `glyph glyph-${icon}`, svg(icon));
    }
    const text = el("span", "row-text");
    const label = cfg.rowLabel?.(entry);
    if (label) text.append(Object.assign(el("span", "row-label"), { textContent: label }));
    const content = el("span", entry.isSecret ? "row-content masked" : "row-content");
    content.textContent = entry.isSecret ? MASK : entry.kind === "image" ? imageLabel(entry) : preview(entry.content);
    text.append(content);
    if (entry.kind === "link") {
      const host = linkHost(entry.content);
      if (host) text.append(Object.assign(el("span", "row-host"), { textContent: host }));
    }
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

  /** The list was replaced by the "can't be unlocked" / "newer" panel, and which. */
  let locked: LockedKind | null = null;

  function showLocked(kind: LockedKind): void {
    locked = kind;
    window.clearTimeout(copyTimer);
    selection.clear();
    menu.close();
    const panel = lockedPanel({
      kind,
      reset: () => api.resetHistory().then(() => location.reload()),
      // No key to retry for a newer-schema history.
      tryAgain: kind === "locked" ? () => api.openPermission("keychain").then(() => location.reload()) : undefined,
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
        if (!locked) showLocked("locked");
      } else if (isHistoryNewer(error)) {
        if (!locked) showLocked("newer");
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

  // Accessibility banner: polled only on macOS, only while the window is visible.
  function pollAccessibility(): void {
    if (document.hidden) return;
    permissionStatus()
      .then((statuses) => {
        const show = showAccessibilityBanner(IS_MAC, statuses);
        if (show === bannerShown) return;
        bannerShown = show;
        banner.hidden = !show;
        paint(selection.state());
      })
      .catch((e: unknown) => console.error("Could not read permission status", e));
  }
  if (IS_MAC) {
    pollAccessibility();
    window.setInterval(pollAccessibility, 2000);
    document.addEventListener("visibilitychange", pollAccessibility);
  }

  search.focus();
  setSeparator(separator);
  void refresh();

  return {
    refresh,
    removeLater,
  };
}
