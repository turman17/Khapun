// Small stacked toasts at the bottom of the window. DOM only.

export interface ToastOptions {
  action?: { label: string; onClick: () => void };
  durationMs?: number;
  /** Runs when the toast times out (not when the action dismissed it). */
  onExpire?: () => void;
}

export interface Toast {
  dismiss(): void;
}

function container(): HTMLElement {
  let el = document.getElementById("toasts");
  if (!el) {
    el = document.createElement("div");
    el.id = "toasts";
    el.setAttribute("role", "status");
    document.body.append(el);
  }
  return el;
}

export function showToast(message: string, opts: ToastOptions = {}): Toast {
  const el = document.createElement("div");
  el.className = "toast";
  const text = document.createElement("span");
  text.textContent = message;
  el.append(text);

  let done = false;
  const close = (): void => {
    if (done) return;
    done = true;
    window.clearTimeout(timer);
    el.remove();
  };

  if (opts.action) {
    const { label, onClick } = opts.action;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.addEventListener("click", () => {
      close();
      onClick();
    });
    el.append(button);
  }

  const timer = window.setTimeout(() => {
    if (done) return;
    close();
    opts.onExpire?.();
  }, opts.durationMs ?? 5000);

  container().append(el);
  return { dismiss: close };
}
