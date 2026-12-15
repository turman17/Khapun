// Settings window: left nav with Hotkeys, General, Security, Permissions, About.
// Every control saves on change; a backend error shows under the field and the
// control reverts to the last accepted value. Saves from other windows arrive
// as `settings-changed` and update the controls in place.
import { DEFAULT_SETTINGS, SEPARATORS, isHistoryLocked, isHistoryNewer, splitFieldError, statsLocked, updateStatusText, type Separator, type Settings, type UpdateState } from "./ipc";
import { acceleratorFromKey, formatAccelerator } from "./hotkey";
import {
  SettingsModel,
  currentOs,
  el,
  errorText,
  fieldRow,
  keyCapsEl,
  loadBackend,
  permissionCards,
  setSwitch,
  showError,
  switchEl,
  type SettingsPatch,
} from "./form";
import { lockedPanel, type LockedKind } from "./locked";
import { showToast } from "./toast";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const { api } = await loadBackend();
const os = currentOs();
const mac = os === "mac";
const model = new SettingsModel(api, await api.getSettings().catch(() => structuredClone(DEFAULT_SETTINGS)));
const cards = permissionCards(api);
void api.onSettingsChanged((settings) => model.replace(settings));

type PageId = "hotkeys" | "general" | "security" | "permissions" | "about";

/** Run when a section is opened / left (polling, fresh counters). */
const onShow = new Map<PageId, () => void>([["permissions", () => cards.start()]]);
const onHide = new Map<PageId, () => void>([["permissions", () => cards.stop()]]);

/** Error lines of fields the backend may name in "field: message". */
const fieldErrors = new Map<keyof Settings, HTMLElement>();

/** Save a patch; show the outcome under the field the backend names, else this one. Resolves to whether it was accepted. */
async function save(patch: SettingsPatch, error: HTMLElement): Promise<boolean> {
  const message = await model.save(patch);
  showError(error, null);
  if (message === null) return true;
  const { field, text } = splitFieldError(message);
  showError((field && fieldErrors.get(field)) || error, text);
  return false;
}

function toggleRow(title: string, hint: string, key: "launchAtLogin" | "honourConcealed" | "ignoredAsSecret" | "autoUpdate"): HTMLElement {
  let error: HTMLElement | null = null;
  const toggle = switchEl(title, model.current[key], (on) => (error ? save({ [key]: on }, error) : Promise.resolve(false)));
  // A save in flight settles the switch itself.
  model.subscribe((settings) => {
    if (!toggle.disabled) setSwitch(toggle, settings[key]);
  });
  const field = fieldRow(title, hint, toggle);
  error = field.error;
  fieldErrors.set(key, error);
  return field.row;
}

function section(heading: string, ...children: HTMLElement[]): HTMLElement {
  const box = el("div", "group-box");
  box.append(...children);
  const wrap = el("div", "section");
  wrap.append(el("h2", "section-heading", heading), box);
  return wrap;
}

// ---- Hotkeys ----

type HotkeyKey = "hotkeyHistory" | "hotkeyFavorites" | "hotkeyPasteLast";

const HOTKEY_NAMES: Record<HotkeyKey, string> = {
  hotkeyHistory: "History",
  hotkeyFavorites: "Favorites",
  hotkeyPasteLast: "Paste last entry",
};

function recorder(key: HotkeyKey, hint: string, optional: boolean): HTMLElement {
  const field = el("button", "recorder");
  field.type = "button";
  const controls = el("div", "recorder-wrap");
  controls.append(field);
  const row = fieldRow(HOTKEY_NAMES[key], hint, controls);
  fieldErrors.set(key, row.error);
  let recording = false;

  const render = (): void => {
    const value = model.current[key];
    field.classList.toggle("recording", recording);
    if (recording) {
      field.replaceChildren(el("span", "recorder-prompt", "Type shortcut…"));
      field.setAttribute("aria-label", `${HOTKEY_NAMES[key]}: recording, press Esc to cancel`);
    } else if (value) {
      field.replaceChildren(keyCapsEl(value, mac));
      field.setAttribute("aria-label", `${HOTKEY_NAMES[key]}: ${formatAccelerator(value, mac)}, click to change`);
    } else {
      field.replaceChildren(el("span", "recorder-prompt", "Record shortcut"));
      field.setAttribute("aria-label", `${HOTKEY_NAMES[key]}: none, click to record`);
    }
    if (clear) clear.hidden = recording || !value;
  };

  const commit = (value: string | null): void => {
    recording = false;
    field.disabled = true;
    render();
    void save({ [key]: value }, row.error).finally(() => {
      field.disabled = false;
      render();
    });
  };

  let clear: HTMLButtonElement | null = null;
  if (optional) {
    clear = el("button", "button", "Clear");
    clear.type = "button";
    clear.addEventListener("click", () => commit(null));
    controls.append(clear);
  }

  field.addEventListener("click", () => {
    recording = !recording;
    showError(row.error, null);
    render();
    // WebKit does not focus buttons on click, so keydown would never reach the field.
    if (recording) field.focus();
  });
  field.addEventListener("blur", () => {
    recording = false;
    render();
  });
  field.addEventListener("keydown", (e) => {
    if (!recording) return;
    // Plain Tab still moves focus (and blur stops recording).
    if (e.code === "Tab" && !e.metaKey && !e.ctrlKey && !e.altKey) return;
    e.preventDefault();
    e.stopPropagation();
    const result = acceleratorFromKey(e, mac);
    switch (result.kind) {
      case "pending":
        return;
      case "cancel":
        recording = false;
        render();
        return;
      case "clear":
        if (optional) commit(null);
        else showError(row.error, `${HOTKEY_NAMES[key]} needs a shortcut`);
        return;
      case "invalid":
        showError(row.error, result.reason);
        return;
      case "accelerator": {
        const taken = (Object.keys(HOTKEY_NAMES) as HotkeyKey[]).find((k) => k !== key && model.current[k] === result.value);
        if (taken) {
          showError(row.error, `Already used for ${HOTKEY_NAMES[taken]}`);
          return;
        }
        commit(result.value);
      }
    }
  });

  model.subscribe(() => {
    if (!recording && !field.disabled) render();
  });
  render();
  return row.row;
}

function hotkeysPage(): HTMLElement {
  return section(
    "Hotkeys",
    recorder("hotkeyHistory", "Opens the clipboard history.", false),
    recorder("hotkeyFavorites", "Opens the Favorites window.", false),
    recorder("hotkeyPasteLast", "Pastes entry 1 without opening a window. Optional.", true),
  );
}

// ---- General ----

const RETENTION: { label: string; days: number | null }[] = [
  { label: "Forever", days: null },
  { label: "7 days", days: 7 },
  { label: "30 days", days: 30 },
  { label: "90 days", days: 90 },
];

const SEPARATOR_LABELS: Record<Separator, string> = {
  newline: "New line",
  blankLine: "Blank line",
  space: "Space",
  none: "None",
};

function selectRow<T>(
  title: string,
  hint: string,
  options: { label: string; value: T }[],
  read: (settings: Settings) => T,
  patch: (value: T) => Partial<Settings>,
): HTMLElement {
  const box = el("select", "select");
  box.setAttribute("aria-label", title);
  options.forEach((o, i) => {
    const opt = el("option", "", o.label);
    opt.value = String(i);
    opt.selected = o.value === read(model.current);
    box.append(opt);
  });
  const row = fieldRow(title, hint, box);
  let last = box.value;
  model.subscribe((settings) => {
    const i = options.findIndex((o) => o.value === read(settings));
    if (i >= 0) box.value = last = String(i);
  });
  box.addEventListener("change", () => {
    const picked = options[Number(box.value)];
    if (!picked) return;
    void save(patch(picked.value), row.error).then((ok) => {
      if (ok) last = box.value;
      else box.value = last;
    });
  });
  return row.row;
}

function historySizeRow(): HTMLElement {
  const input = el("input", "number");
  input.type = "number";
  input.min = "100";
  input.max = "2000";
  input.step = "100";
  input.value = String(model.current.historyCap);
  const row = fieldRow("History size", "Entries kept, from 100 to 2000.", input);
  fieldErrors.set("historyCap", row.error);
  model.subscribe((settings) => {
    if (document.activeElement !== input) input.value = String(settings.historyCap);
  });
  input.addEventListener("change", () => {
    const n = Number(input.value);
    if (!Number.isInteger(n) || n < 100 || n > 2000) {
      showError(row.error, "Enter a whole number from 100 to 2000");
      input.value = String(model.current.historyCap);
      return;
    }
    void save({ historyCap: n }, row.error).then(() => (input.value = String(model.current.historyCap)));
  });
  return row.row;
}

function clearHistoryRow(): HTMLElement {
  const start = el("button", "button danger", "Clear history…");
  start.type = "button";
  const confirm = el("div", "confirm");
  const cancel = el("button", "button small", "Cancel");
  const go = el("button", "button small danger-fill", "Clear");
  cancel.type = "button";
  go.type = "button";
  confirm.append(el("span", "confirm-text", "Delete every entry except favorites?"), cancel, go);
  confirm.hidden = true;
  const row = fieldRow("Clear history", "Favorites are kept.", start);
  row.row.append(confirm);

  const reset = (): void => {
    start.disabled = false;
    confirm.hidden = true;
  };
  start.addEventListener("click", () => {
    start.disabled = true;
    confirm.hidden = false;
    showError(row.error, null);
    cancel.focus();
  });
  cancel.addEventListener("click", reset);
  go.addEventListener("click", () => {
    go.disabled = true;
    api
      .clearHistory()
      .then(() => {
        reset();
        showToast("History cleared");
      })
      .catch((e: unknown) => showError(row.error, errorText(e)))
      .finally(() => (go.disabled = false));
  });
  return row.row;
}

/** "18 MB", or "840 KB" under 1 MB. */
function formatMediaSize(bytes: number): string {
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${Math.round(bytes / (1024 * 1024))} MB`;
}

function mediaRow(): { row: HTMLElement; refresh(): void } {
  const start = el("button", "button danger", "Clear images…");
  start.type = "button";
  const confirm = el("div", "confirm");
  const cancel = el("button", "button small", "Cancel");
  const go = el("button", "button small danger-fill", "Clear");
  cancel.type = "button";
  go.type = "button";
  confirm.append(el("span", "confirm-text", "Delete every image entry and its file?"), cancel, go);
  confirm.hidden = true;
  const row = fieldRow("Media", "Images: …", start);
  row.row.append(confirm);
  start.disabled = true;

  const reset = (): void => {
    start.disabled = false;
    confirm.hidden = true;
  };
  const refresh = (): void => {
    api
      .mediaStats()
      .then((stats) => {
        row.hint.textContent = `Images: ${stats.images} (${formatMediaSize(stats.bytes)})`;
        start.disabled = stats.images === 0;
      })
      .catch((e: unknown) => showError(row.error, errorText(e)));
  };
  start.addEventListener("click", () => {
    start.disabled = true;
    confirm.hidden = false;
    showError(row.error, null);
    cancel.focus();
  });
  cancel.addEventListener("click", reset);
  go.addEventListener("click", () => {
    go.disabled = true;
    api
      .clearImages()
      .then(() => {
        reset();
        refresh();
        showToast("Images cleared");
      })
      .catch((e: unknown) => showError(row.error, errorText(e)))
      .finally(() => (go.disabled = false));
  });
  return { row: row.row, refresh };
}

function generalPage(): HTMLElement {
  const media = mediaRow();
  onShow.set("general", media.refresh);
  return section(
    "General",
    toggleRow("Launch at login", "Start Khapun when you log in.", "launchAtLogin"),
    toggleRow("Check for updates automatically", "Looks for a new version on GitHub at launch and every 6 hours.", "autoUpdate"),
    historySizeRow(),
    selectRow(
      "Keep history for",
      "Older entries that aren't favorites are removed.",
      RETENTION.map((r) => ({ label: r.label, value: r.days })),
      (s) => s.retentionDays,
      (days) => ({ retentionDays: days }),
    ),
    selectRow(
      "Default separator",
      "Put between entries when several are pasted.",
      SEPARATORS.map((sep) => ({ label: SEPARATOR_LABELS[sep], value: sep })),
      (s) => s.defaultSeparator,
      (sep) => ({ defaultSeparator: sep }),
    ),
    clearHistoryRow(),
    media.row,
  );
}

// ---- Security ----

const KEY_LOCATIONS: Record<typeof os, string> = {
  mac: "Key in macOS Keychain.",
  windows: "Key in Windows Credential Manager.",
  linux: "Key in Secret Service.",
};

function encryptionRow(): HTMLElement {
  const confirm = el("div", "confirm");
  const cancel = el("button", "button small", "Cancel");
  const go = el("button", "button small danger-fill", "Turn off");
  cancel.type = "button";
  go.type = "button";
  confirm.append(el("span", "confirm-text", "Rewrite history as plain text?"), cancel, go);
  confirm.hidden = true;

  let row: ReturnType<typeof fieldRow> | null = null;
  let pending: ((ok: boolean) => void) | null = null;

  const apply = async (on: boolean): Promise<boolean> => {
    try {
      const stats = await api.setEncryption(on);
      model.replace({ ...model.current, encryptHistory: stats.encrypted });
      if (row) showError(row.error, null);
      return stats.encrypted === on;
    } catch (e) {
      if (row) showError(row.error, errorText(e));
      return false;
    }
  };

  const toggle = switchEl("Encrypt history", model.current.encryptHistory, (on) => {
    if (on) return apply(true);
    // Turning off asks first; the switch waits for the answer.
    confirm.hidden = false;
    cancel.focus();
    return new Promise<boolean>((resolve) => (pending = resolve));
  });
  const answer = (yes: boolean): void => {
    confirm.hidden = true;
    const done = pending;
    pending = null;
    if (!done) return;
    if (yes) void apply(false).then(done);
    else done(false);
  };
  cancel.addEventListener("click", () => answer(false));
  go.addEventListener("click", () => answer(true));
  model.subscribe((settings) => {
    if (!toggle.disabled && pending === null) setSwitch(toggle, settings.encryptHistory);
  });

  row = fieldRow("Encrypt history", `History on disk is AES-256 encrypted. ${KEY_LOCATIONS[os]}`, toggle);
  row.row.append(confirm);
  return row.row;
}

function ignoredAppsRow(): HTMLElement {
  const chips = el("div", "chips");
  const input = el("input", "text");
  input.type = "text";
  input.placeholder = "App name";
  input.setAttribute("aria-label", "App to ignore");
  const add = el("button", "button", "Add");
  add.type = "button";
  const adder = el("div", "chip-adder");
  adder.append(input, add);

  const box = el("div", "field field-block");
  const error = el("div", "field-error");
  error.setAttribute("role", "alert");
  error.hidden = true;
  const text = el("div", "field-text");
  text.append(el("div", "field-title", "Ignore copies from these apps"), el("div", "field-hint", "Matches the app name as a whole word, case-insensitive."));
  box.append(text, chips, adder, error);

  const render = (): void => {
    chips.replaceChildren(
      ...model.current.ignoredApps.map((app) => {
        const chip = el("span", "chip-app");
        const remove = el("button", "chip-remove", "×");
        remove.type = "button";
        remove.setAttribute("aria-label", `Remove ${app}`);
        remove.addEventListener("click", () => {
          void save((fresh) => ({ ignoredApps: fresh.ignoredApps.filter((a) => a !== app) }), error).then(render);
        });
        chip.append(el("span", "", app), remove);
        return chip;
      }),
    );
    if (model.current.ignoredApps.length === 0) chips.append(el("span", "field-hint", "No apps ignored."));
  };

  const addApp = (): void => {
    const name = input.value.trim();
    if (name === "") return;
    if (model.current.ignoredApps.some((a) => a.toLowerCase() === name.toLowerCase())) {
      showError(error, `${name} is already in the list`);
      return;
    }
    const same = (a: string): boolean => a.toLowerCase() === name.toLowerCase();
    void save((fresh) => ({ ignoredApps: fresh.ignoredApps.some(same) ? fresh.ignoredApps : [...fresh.ignoredApps, name] }), error).then((ok) => {
      if (ok) input.value = "";
      render();
    });
  };
  add.addEventListener("click", addApp);
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") addApp();
  });

  model.subscribe(render);
  fieldErrors.set("ignoredApps", error);
  render();
  return box;
}

/** The blocked counter, and the "can't be unlocked" / "newer" panel while the
 * history can't be read. */
function securityStatus(): { line: HTMLElement; locked: HTMLElement } {
  const line = el("p", "note");
  const locked = el("div", "group-box locked-box");
  locked.hidden = true;
  let shown: LockedKind | null = null;
  const showLocked = (kind: LockedKind | null): void => {
    if (kind && kind !== shown) {
      locked.replaceChildren(
        lockedPanel({
          kind,
          reset: () => api.resetHistory().then(refresh),
          // No key to retry for a newer-schema history.
          tryAgain: kind === "locked" ? () => api.openPermission("keychain").then(refresh) : undefined,
        }),
      );
    }
    if (!kind) locked.replaceChildren();
    locked.hidden = !kind;
    shown = kind;
  };
  const refresh = (): void => {
    api
      .securityStats()
      .then((stats) => {
        const n = stats.blockedCopies;
        line.textContent = `Blocked ${n} ${n === 1 ? "copy" : "copies"} from password managers.`;
        showLocked(statsLocked(stats) ? "locked" : null);
      })
      .catch((e: unknown) => {
        const kind: LockedKind | null = isHistoryLocked(e) ? "locked" : isHistoryNewer(e) ? "newer" : null;
        line.textContent = kind ? "" : `Could not read the blocked count: ${errorText(e)}`;
        showLocked(kind);
      });
  };
  onShow.set("security", refresh);
  return { line, locked };
}

function securityPage(): HTMLElement {
  const status = securityStatus();
  const page = section(
    "Security",
    encryptionRow(),
    toggleRow("Honour concealed clipboard flags", "Skip copies that password managers mark as concealed or transient.", "honourConcealed"),
    ignoredAppsRow(),
    toggleRow("Store as Secret instead of ignoring", "Keep copies from ignored apps, but as secrets in the keychain.", "ignoredAsSecret"),
  );
  page.append(status.line);
  // Under the heading, above the controls.
  page.insertBefore(status.locked, page.children[1] ?? null);
  if (os === "linux") page.insertBefore(el("p", "platform-note", "On Linux, password-manager detection is limited; see README."), status.locked);
  return page;
}

// ---- Permissions ----

function permissionsPage(): HTMLElement {
  const tour = el("button", "button", "Show welcome tour");
  tour.type = "button";
  const row = fieldRow("Welcome tour", "The first-run walkthrough, again.", tour);
  tour.addEventListener("click", () => void api.openWindow("welcome").catch((e: unknown) => showError(row.error, errorText(e))));
  const page = el("div", "section");
  const box = el("div", "group-box");
  box.append(row.row);
  page.append(el("h2", "section-heading", "Permissions"), cards.root, box);
  return page;
}

// ---- About ----

/** "Check for updates", the status line, and the available version with its
 * notes, Install button and download progress. Follows `update-state`. */
function updatesBox(): HTMLElement {
  const check = el("button", "button", "Check for updates");
  check.type = "button";
  const row = fieldRow("Updates", "", check);

  const detail = el("div", "update-detail");
  const title = el("div", "field-title");
  const date = el("div", "field-hint");
  const notes = el("p", "update-notes selectable");
  const progress = el("progress", "update-progress");
  progress.max = 100;
  const install = el("button", "button primary", "Install update");
  install.type = "button";
  const actions = el("div", "update-actions");
  actions.append(progress, install);
  detail.append(title, date, notes, actions);

  const box = el("div", "group-box");
  box.append(row.row, detail);

  const render = (state: UpdateState): void => {
    const busy = state.status === "downloading" || state.status === "ready";
    row.hint.textContent = updateStatusText(state);
    row.hint.hidden = false;
    check.disabled = busy || state.status === "checking" || state.status === "unavailable";
    detail.hidden = !(state.version && (state.status === "available" || state.status === "error" || busy));
    title.textContent = `Khapun ${state.version ?? ""}`;
    date.textContent = state.date ? `Released ${new Date(state.date).toLocaleDateString()}` : "";
    date.hidden = !state.date;
    notes.textContent = state.notes ?? "";
    notes.hidden = !state.notes;
    progress.hidden = !busy;
    progress.value = state.progress ?? 0;
    install.disabled = busy;
    install.textContent = state.status === "error" ? "Try again" : "Install update";
  };

  check.addEventListener("click", () => {
    showError(row.error, null);
    api.updates
      .checkUpdate()
      .then(render)
      .catch((e: unknown) => showError(row.error, errorText(e)));
  });
  install.addEventListener("click", () => {
    showError(row.error, null);
    install.disabled = true;
    api.updates.installUpdate().catch((e: unknown) => {
      install.disabled = false;
      showError(row.error, errorText(e));
    });
  });
  void api.updates.onUpdateState(render);
  api.updates
    .updateState()
    .then(render)
    .catch((e: unknown) => showError(row.error, errorText(e)));
  return box;
}

function aboutPage(): HTMLElement {
  const page = el("div", "section about");
  const repo = el("p", "selectable", "https://github.com/turman17/khapun");
  const version = el("p", "about-version", "Version");
  void api
    .appVersion()
    .then((v) => (version.textContent = `Version ${v}`))
    .catch((e: unknown) => console.error("Could not read the version", e));
  page.append(
    el("h2", "section-heading", "Khapun"),
    version,
    el("p", "", "Copy many snippets, pick several by number, paste them all at once. Named after хапун, the Ukrainian grabber spirit."),
    el("p", "field-hint", "Licensed under GPL-3.0. No telemetry; the only network use is the update check."),
    repo,
    updatesBox(),
  );
  return page;
}

// ---- shell ----

const PAGES: { id: PageId; label: string; build: () => HTMLElement }[] = [
  { id: "hotkeys", label: "Hotkeys", build: hotkeysPage },
  { id: "general", label: "General", build: generalPage },
  { id: "security", label: "Security", build: securityPage },
  { id: "permissions", label: "Permissions", build: permissionsPage },
  { id: "about", label: "About", build: aboutPage },
];

const nav = el("nav", "side-nav");
nav.setAttribute("aria-label", "Settings sections");
const main = el("div", "settings-main");
const built = new Map<PageId, HTMLElement>();
let active: PageId | null = null;

function open(id: PageId): void {
  if (active) onHide.get(active)?.();
  active = id;
  for (const button of nav.querySelectorAll<HTMLButtonElement>("button")) {
    const on = button.dataset.page === id;
    button.classList.toggle("on", on);
    button.setAttribute("aria-current", on ? "page" : "false");
  }
  let page = built.get(id);
  if (!page) {
    page = PAGES.find((p) => p.id === id)?.build() ?? el("div");
    built.set(id, page);
  }
  main.replaceChildren(page);
  main.scrollTop = 0;
  onShow.get(id)?.();
}

for (const p of PAGES) {
  const button = el("button", "nav-item", p.label);
  button.type = "button";
  button.dataset.page = p.id;
  button.addEventListener("click", () => open(p.id));
  nav.append(button);
}

root.replaceChildren(nav, main);
open("hotkeys");
