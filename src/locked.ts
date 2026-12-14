// "History can't be unlocked": shown when the encryption key is gone from the
// keychain. Used by History, Favorites and Settings › Security. DOM only.
import { svg } from "./icons";

export const LOCKED_TITLE = "History can't be unlocked";
export const LOCKED_TEXT = "The encryption key is missing from your keychain, so the saved history can't be read.";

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
  /** Calls reset_history; the caller reloads what it shows after. */
  reset(): Promise<void>;
  /** Calls open_permission("keychain") to retry the saved key; the caller reloads what it shows after. */
  tryAgain(): Promise<void>;
  /** History and Favorites offer Quit, which only closes the window. */
  quit?(): void;
}

/** Title, explanation, "Try again", "Start a fresh history" with an inline confirmation, and Quit. */
export function lockedPanel(opts: LockedOptions): HTMLElement {
  const panel = make("div", "locked");
  panel.setAttribute("role", "alert");
  const actions = make("div", "locked-actions");
  const tryAgain = makeButton("button", "Try again");
  const fresh = makeButton("button primary", "Start a fresh history");
  actions.append(tryAgain, fresh);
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

  tryAgain.addEventListener("click", () => {
    tryAgain.disabled = true;
    error.hidden = true;
    opts
      .tryAgain()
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
  panel.append(icon, make("h2", "locked-title", LOCKED_TITLE), make("p", "locked-text", LOCKED_TEXT), actions, confirm, error);
  return panel;
}
