// The "Actions" popover: a keyboard-driven list of commands above the footer pill.
import { svg } from "./icons";

export type MenuItem =
  | { kind: "item"; label: string; run: () => void; disabled?: boolean; checked?: boolean; danger?: boolean }
  | { kind: "heading"; label: string }
  | { kind: "divider" };

export interface Menu {
  readonly element: HTMLElement;
  isOpen(): boolean;
  open(items: MenuItem[]): void;
  close(): void;
  /** Handles a key while open; returns true when consumed. */
  keyDown(e: KeyboardEvent): boolean;
}

export function createMenu(onClose: () => void): Menu {
  const element = document.createElement("div");
  element.className = "menu";
  element.setAttribute("role", "menu");
  element.hidden = true;

  let buttons: { button: HTMLButtonElement; run: () => void }[] = [];
  let active = -1;

  const setActive = (i: number): void => {
    active = i;
    buttons.forEach(({ button }, j) => button.classList.toggle("active", j === i));
    buttons[i]?.button.scrollIntoView({ block: "nearest" });
  };

  const close = (): void => {
    if (element.hidden) return;
    element.hidden = true;
    element.replaceChildren();
    buttons = [];
    onClose();
  };

  const run = (i: number): void => {
    const target = buttons[i];
    if (!target) return;
    close();
    target.run();
  };

  // Keep focus in the filter box while clicking items.
  element.addEventListener("mousedown", (e) => e.preventDefault());

  return {
    element,
    isOpen: () => !element.hidden,
    close,
    open(items) {
      buttons = [];
      const nodes = items.map((item) => {
        if (item.kind === "divider") return Object.assign(document.createElement("hr"), { className: "menu-divider" });
        if (item.kind === "heading") {
          const h = document.createElement("div");
          h.className = "menu-heading";
          h.textContent = item.label;
          return h;
        }
        const button = document.createElement("button");
        button.type = "button";
        button.className = item.danger ? "menu-item danger" : "menu-item";
        button.setAttribute("role", item.checked === undefined ? "menuitem" : "menuitemradio");
        if (item.checked !== undefined) button.setAttribute("aria-checked", String(item.checked));
        button.disabled = item.disabled ?? false;
        const check = document.createElement("span");
        check.className = "menu-check";
        check.innerHTML = item.checked ? svg("check") : "";
        const label = document.createElement("span");
        label.textContent = item.label;
        button.append(check, label);
        if (!button.disabled) {
          const index = buttons.length;
          buttons.push({ button, run: item.run });
          button.addEventListener("click", () => run(index));
          button.addEventListener("mousemove", () => setActive(index));
        }
        return button;
      });
      element.replaceChildren(...nodes);
      element.hidden = false;
      setActive(0);
    },
    keyDown(e) {
      if (element.hidden) return false;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const n = buttons.length;
        if (n > 0) setActive((active + (e.key === "ArrowDown" ? 1 : n - 1)) % n);
      } else if (e.key === "Enter") {
        if (!e.isComposing) run(active);
      } else if (e.key === "Escape" || ((e.metaKey || e.ctrlKey) && e.code === "KeyK")) {
        close();
      }
      // Everything else is swallowed so list shortcuts don't fire behind the menu.
      return true;
    },
  };
}
