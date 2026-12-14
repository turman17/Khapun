// A panel replacing the list when the history can't be used at all: either
// "can't be unlocked" (the encryption key is gone from the keychain) or
// "newer" (the file was written by a newer Khapun, HISTORY_NEWER). Used by
// History, Favorites and Settings › Security. DOM only.
import { svg } from "./icons";

export const LOCKED_TITLE = "History can't be unlocked";
export const LOCKED_TEXT = "The encryption key is missing from your keychain, so the saved history can't be read.";

export const NEWER_TITLE = "This history was saved by a newer Khapun";
export const NEWER_TEXT = "Update Khapun to read it, or start a fresh history.";

export type LockedKind = "locked" | "newer";

function make<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = text;
  return node;
}

function makeButton(className: string, text: string): HTMLButtonElement {
  const b = make("button", className, text);
  b.type = "button";
  return b;
}

export interface LockedOptions {
  /** Which variant to show; defaults to "locked". */
  kind?: LockedKind;
  /** Calls reset_history; the caller reloads what it shows after. */
  reset(): Promise<void>;
  /** Calls open_permission("keychain") to retry the saved key. Omit for "newer": there is no key to retry. */
  tryAgain?(): Promise<void>;
  /** History and Favorites offer Quit, which only closes the window. */
  quit?(): void;
}

/** Title, explanation, "Start a fresh history" with an inline confirmation, and
 * Quit; "locked" also offers "Try again" when `tryAgain` is given. */
export function lockedPanel(opts: LockedOptions): HTMLElement {
  const kind = opts.kind ?? "locked";
  const panel = make("div", "locked");
  panel.setAttribute("role", "alert");
  const actions = make("div", "locked-actions");
  const retry = opts.tryAgain;
  const tryAgain = retry ? makeButton("button", "Try again") : null;
  const fresh = makeButton("button primary", "Start a fresh history");
  if (tryAgain) actions.append(tryAgain);
  actions.append(fresh);
  if (opts.quit) {
    const quit = makeButton("button", "Quit");
    quit.addEventListener("click", () => opts.quit?.());
    actions.append(quit);
  }

  const confirm = make("div", "confirm locked-confirm");
  const cancel = makeButton("button small", "Cancel");
  const go = makeButton("button small danger-fill", "Delete and start fresh");
  confirm.append(make("span", "confirm-text", "Delete the unreadable history and start over?"), cancel, go);
  confirm.hidden = true;
  const error = make("div", "field-error");
  error.hidden = true;

  tryAgain?.addEventListener("click", () => {
    tryAgain.disabled = true;
    error.hidden = true;
    retry?.()
      .catch((e: unknown) => {
        error.textContent = `Could not unlock: ${e instanceof Error ? e.message : String(e)}`;
        error.hidden = false;
      })
      .finally(() => {
        tryAgain.disabled = false;
      });
  });

  fresh.addEventListener("click", () => {
    actions.hidden = true;
    confirm.hidden = false;
    error.hidden = true;
    cancel.focus();
  });
  cancel.addEventListener("click", () => {
    confirm.hidden = true;
    actions.hidden = false;
    fresh.focus();
  });
  go.addEventListener("click", () => {
    go.disabled = true;
    cancel.disabled = true;
    opts
      .reset()
      .catch((e: unknown) => {
        error.textContent = `Could not start a fresh history: ${e instanceof Error ? e.message : String(e)}`;
        error.hidden = false;
      })
      .finally(() => {
        go.disabled = false;
        cancel.disabled = false;
      });
  });

  const icon = make("span", "locked-icon");
  icon.innerHTML = svg("lock");
  const title = kind === "newer" ? NEWER_TITLE : LOCKED_TITLE;
  const text = kind === "newer" ? NEWER_TEXT : LOCKED_TEXT;
  panel.append(icon, make("h2", "locked-title", title), make("p", "locked-text", text), actions, confirm, error);
  return panel;
}
