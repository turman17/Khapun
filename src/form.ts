// Shared pieces of the Welcome and Settings pages: backend loading, a settings
// model that saves on change, and small DOM builders. DOM code stays thin.
import { settingsApi, type PermissionKind, type PermissionState, type PermissionStatus, type Settings, type SettingsApi } from "./ipc";
import { isMacPlatform, keyCaps } from "./hotkey";

export interface PageBackend {
  api: SettingsApi;
  hideWindow(): Promise<void>;
}

export async function loadBackend(): Promise<PageBackend> {
  // `import.meta.env.DEV` is false in production builds, so the mock is dropped there.
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { mockSettingsApi } = await import("./mock");
    return {
      api: mockSettingsApi(),
      hideWindow: () => {
        console.info("[mock] hide window");
        return Promise.resolve();
      },
    };
  }
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  return { api: settingsApi, hideWindow: () => getCurrentWindow().hide() };
}

export type Os = "mac" | "windows" | "linux";

export function currentOs(): Os {
  // Mock sessions can pretend: `?os=linux`.
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const forced = new URLSearchParams(location.search).get("os");
    if (forced === "mac" || forced === "windows" || forced === "linux") return forced;
  }
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = nav.userAgentData?.platform || nav.platform;
  if (isMacPlatform(platform)) return "mac";
  return /^win/i.test(platform) ? "windows" : "linux";
}

/** Tauri rejects with a string, the mock with an Error. */
export function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export type SettingsPatch = Partial<Settings> | ((fresh: Settings) => Partial<Settings>);

/**
 * The freshest settings this window knows. Saves run one at a time, in order,
 * and merge only the changed fields into a snapshot read just before, so a
 * stale window never reverts what another window or the tray saved.
 */
export class SettingsModel {
  private queue: Promise<unknown> = Promise.resolve();
  private readonly listeners = new Set<(settings: Settings) => void>();

  constructor(
    private readonly api: Pick<SettingsApi, "getSettings" | "setSettings">,
    public current: Settings,
  ) {}

  /** Runs on every change of `current` (own saves and `settings-changed`). */
  subscribe(listener: (settings: Settings) => void): void {
    this.listeners.add(listener);
  }

  replace(next: Settings): void {
    if (JSON.stringify(next) === JSON.stringify(this.current)) return;
    this.current = next;
    for (const listener of this.listeners) listener(next);
  }

  /**
   * A function patch sees the fresh snapshot (for edits like adding to a list).
   * Resolves to null on success, or the backend's message.
   */
  save(patch: SettingsPatch): Promise<string | null> {
    const run = async (): Promise<string | null> => {
      try {
        const fresh = await this.api.getSettings();
        this.replace(fresh);
        const changes = typeof patch === "function" ? patch(fresh) : patch;
        this.replace(await this.api.setSettings({ ...fresh, ...changes }));
        return null;
      } catch (e) {
        return errorText(e);
      }
    };
    const result = this.queue.then(run);
    this.queue = result;
    return result;
  }
}

// ---- DOM builders ----

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

export function keyCapsEl(accelerator: string, mac: boolean): HTMLElement {
  const wrap = el("span", "keycaps");
  for (const cap of keyCaps(accelerator, mac)) wrap.append(el("kbd", "", cap));
  return wrap;
}

export function setSwitch(button: HTMLButtonElement, on: boolean): void {
  button.setAttribute("aria-checked", String(on));
}

/** A switch (role="switch"); `onChange` returns false to flip it back. */
export function switchEl(label: string, checked: boolean, onChange: (on: boolean) => Promise<boolean>): HTMLButtonElement {
  const button = el("button", "switch");
  button.type = "button";
  button.setAttribute("role", "switch");
  button.setAttribute("aria-label", label);
  const set = (on: boolean): void => setSwitch(button, on);
  set(checked);
  button.addEventListener("click", () => {
    const on = button.getAttribute("aria-checked") !== "true";
    set(on);
    button.disabled = true;
    void onChange(on)
      .then((ok) => {
        if (!ok) set(!on);
      })
      .finally(() => (button.disabled = false));
  });
  return button;
}

/** A labelled row: title and optional hint on the left, control on the right, error line below. */
export function fieldRow(title: string, hint: string, control: HTMLElement): { row: HTMLElement; error: HTMLElement; hint: HTMLElement } {
  const row = el("div", "field");
  const text = el("div", "field-text");
  const hintEl = el("div", "field-hint", hint);
  hintEl.hidden = hint === "";
  text.append(el("div", "field-title", title), hintEl);
  const error = el("div", "field-error");
  error.setAttribute("role", "alert");
  error.hidden = true;
  const controlWrap = el("div", "field-control");
  controlWrap.append(control);
  row.append(text, controlWrap, error);
  return { row, error, hint: hintEl };
}

export function showError(error: HTMLElement, message: string | null): void {
  error.textContent = message ?? "";
  error.hidden = message === null;
}

// ---- permission cards (Welcome step 2, Settings › Permissions) ----

const PERMISSION_TITLES: Record<PermissionKind, string> = {
  accessibility: "Accessibility",
  keychain: "Keychain",
};

const PERMISSION_ACTIONS: Record<PermissionKind, string> = {
  accessibility: "Open System Settings",
  keychain: "Allow Keychain access",
};

const STATE_LABELS: Record<PermissionState, string> = {
  granted: "Granted",
  notGranted: "Not granted",
  notNeeded: "Not needed",
};

const POLL_MS = 2000;

/** How long "Check again" leaves "Still not granted" on screen when nothing changed. */
const STILL_NOT_GRANTED_MS = 3000;

export type PermissionButton = "primary" | "checkAgain" | "reset" | "restart";

/**
 * Buttons under a card/banner once its permission reads not granted: the one
 * action every permission gets, plus Accessibility's recheck controls — its
 * denial can be stale (an older, differently-signed build's TCC entry can
 * show as on in System Settings but still read "Not granted" here).
 * Granted and not-needed show none.
 */
export function permissionButtons(kind: PermissionKind, state: PermissionState): PermissionButton[] {
  if (state !== "notGranted") return [];
  return kind === "accessibility" ? ["primary", "checkAgain", "reset", "restart"] : ["primary"];
}

/** Cards for every permission; status is polled every 2 s between `start()` and `stop()`. */
export function permissionCards(api: SettingsApi): { root: HTMLElement; start(): void; stop(): void } {
  const root = el("div", "cards");
  let timer: number | undefined;
  let shown = "";

  function buildCard(s: PermissionStatus): HTMLElement {
    const card = el("div", "card");
    const head = el("div", "card-head");
    const pill = el("span", `state state-${s.state}`, STATE_LABELS[s.state]);
    head.append(el("div", "card-title", PERMISSION_TITLES[s.kind]), pill);
    card.append(head, el("p", "card-detail", s.detail));

    const buttons = permissionButtons(s.kind, s.state);
    if (buttons.length === 0) return card;

    const error = el("div", "field-error");
    error.hidden = true;
    const status = el("p", "permission-note");
    status.hidden = true;
    let statusTimer: number | undefined;
    const showStatus = (text: string, autoHide: boolean): void => {
      status.textContent = text;
      status.hidden = false;
      window.clearTimeout(statusTimer);
      if (autoHide) statusTimer = window.setTimeout(() => (status.hidden = true), STILL_NOT_GRANTED_MS);
    };

    const actions = el("div", "permission-actions");
    const primary = el("button", s.kind === "accessibility" ? "button primary" : "button", PERMISSION_ACTIONS[s.kind]);
    primary.type = "button";
    primary.addEventListener("click", () => {
      primary.disabled = true;
      showError(error, null);
      // The keychain prompt shows during this call; re-poll right after.
      void api
        .openPermission(s.kind)
        .then(refresh)
        .catch((e: unknown) => showError(error, errorText(e)))
        .finally(() => (primary.disabled = false));
    });
    actions.append(primary);

    if (buttons.includes("checkAgain")) {
      const checkAgain = el("button", "button", "Check again");
      checkAgain.type = "button";
      checkAgain.addEventListener("click", () => {
        checkAgain.disabled = true;
        showError(error, null);
        void api
          .permissionStatus()
          .then((fresh) => {
            const next = fresh.find((f) => f.kind === "accessibility")?.state;
            if (next === "notGranted") showStatus("Still not granted", true);
            else render(fresh);
          })
          .catch((e: unknown) => showError(error, errorText(e)))
          .finally(() => (checkAgain.disabled = false));
      });
      actions.append(checkAgain);
    }

    if (buttons.includes("reset")) {
      const reset = el("button", "button", "Reset and ask again");
      reset.type = "button";
      reset.addEventListener("click", () => {
        reset.disabled = true;
        showError(error, null);
        void api
          .resetAccessibility()
          .then(() => showStatus("Turn Khapun on in the dialog or in System Settings, then press Check again.", false))
          .catch((e: unknown) => showError(error, errorText(e)))
          .finally(() => (reset.disabled = false));
      });
      actions.append(reset);
    }

    if (buttons.includes("restart")) {
      const restart = el("button", "button plain", "Restart Khapun");
      restart.type = "button";
      restart.addEventListener("click", () => {
        restart.disabled = true;
        void api.restartApp().catch((e: unknown) => {
          showError(error, errorText(e));
          restart.disabled = false;
        });
      });
      actions.append(restart);
    }

    card.append(actions);
    if (buttons.includes("reset")) {
      card.append(el("p", "permission-note", "If the switch is on but this still says Not granted, reset or restart."));
    }
    card.append(status, error);
    return card;
  }

  // Re-render only on change, so polling doesn't reset focus or an error line.
  const render = (statuses: PermissionStatus[]): void => {
    const key = JSON.stringify(statuses);
    if (key === shown) return;
    shown = key;
    root.replaceChildren(...statuses.map(buildCard));
  };

  const refresh = (): Promise<void> =>
    api.permissionStatus().then(render, (e: unknown) => {
      shown = "";
      const card = el("div", "card");
      card.append(el("p", "field-error", `Could not read permissions: ${errorText(e)}`));
      root.replaceChildren(card);
    });

  return {
    root,
    start() {
      if (timer !== undefined) return;
      void refresh();
      timer = window.setInterval(() => void refresh(), POLL_MS);
    },
    stop() {
      window.clearInterval(timer);
      timer = undefined;
    },
  };
}
