// Welcome window: four-step first-run tour. Onboarding completes only on Finish;
// closing the window early shows the tour again next launch.
import { DEFAULT_SETTINGS } from "./ipc";
import { SettingsModel, currentOs, el, errorText, fieldRow, keyCapsEl, loadBackend, permissionCards, showError, switchEl } from "./form";
import { splitFieldError } from "./ipc-ext";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const { api, ext, hideWindow } = await loadBackend();
const mac = currentOs() === "mac";
const model = new SettingsModel(api, await api.getSettings().catch(() => structuredClone(DEFAULT_SETTINGS)));
const cards = permissionCards(api);
void ext.onSettingsChanged((settings) => model.replace(settings));

interface Step {
  title: string;
  render(body: HTMLElement): void;
  /** Re-render when another window changes settings while this step is shown. */
  showsSettings?: boolean;
  onShow?(): void;
  onHide?(): void;
}

function hotkeyLine(text: string, accelerator: string): HTMLElement {
  const line = el("div", "hotkey-line");
  line.append(keyCapsEl(accelerator, mac), el("span", "", text));
  return line;
}

const steps: Step[] = [
  {
    title: "Khapun grabs what you copy",
    render(body) {
      const list = el("ul", "points");
      for (const point of [
        "Everything you copy lands in a history, newest first.",
        "Open it with a hotkey, tick several entries, paste them all at once.",
        "Star the snippets you reuse; mark passwords as secret to keep them in the keychain.",
      ]) {
        list.append(el("li", "", point));
      }
      body.append(
        list,
        hotkeyLine("History", DEFAULT_SETTINGS.hotkeyHistory),
        hotkeyLine("Favorites", DEFAULT_SETTINGS.hotkeyFavorites),
      );
    },
  },
  {
    title: "Permissions",
    render(body) {
      body.append(el("p", "lead", "Khapun pastes for you by pressing the paste shortcut in the app you were in. Grant what your system asks for here."), cards.root);
    },
    onShow: () => cards.start(),
    onHide: () => cards.stop(),
  },
  {
    title: "Options",
    showsSettings: true,
    render(body) {
      const s = model.current;
      const rows = [
        option("Launch at login", "Start Khapun when you log in.", s.launchAtLogin, (on) => model.save({ launchAtLogin: on })),
        option("Encrypt history", "History on disk is unreadable without the key in your keychain.", s.encryptHistory, async (on) => {
          try {
            const stats = await api.setEncryption(on);
            model.replace({ ...model.current, encryptHistory: stats.encrypted });
            return null;
          } catch (e) {
            return errorText(e);
          }
        }),
        option(
          "Ignore password managers",
          "Skip copies marked as concealed and copies from 1Password, Bitwarden and similar apps.",
          s.honourConcealed && s.ignoredApps.length > 0,
          (on) =>
            model.save((fresh) =>
              on
                ? { honourConcealed: true, ignoredApps: fresh.ignoredApps.length > 0 ? fresh.ignoredApps : [...DEFAULT_SETTINGS.ignoredApps] }
                : { honourConcealed: false, ignoredApps: [] },
            ),
        ),
      ];
      const group = el("div", "group-box");
      group.append(...rows);
      body.append(group, el("p", "note", "You can change all of this later in Settings."));
    },
  },
  {
    title: "You're all set",
    showsSettings: true,
    render(body) {
      const line = el("p", "done-line");
      line.append("Press ", keyCapsEl(model.current.hotkeyHistory, mac), " to open your history.");
      body.append(line, el("p", "note", `Khapun lives in the ${mac ? "menu bar" : "system tray"}; Settings and this tour are in its menu.`));
    },
  },
];

function option(title: string, hint: string, on: boolean, save: (on: boolean) => Promise<string | null>): HTMLElement {
  let error: HTMLElement | null = null;
  const toggle = switchEl(title, on, async (value) => {
    const message = await save(value);
    if (error) showError(error, message === null ? null : splitFieldError(message).text);
    return message === null;
  });
  const field = fieldRow(title, hint, toggle);
  error = field.error;
  return field.row;
}

// ---- shell ----

let index = 0;
const title = el("h1", "page-title");
const body = el("section", "step-body");
const dots = el("div", "dots");
const back = el("button", "button", "Back");
const next = el("button", "button primary", "Next");
back.type = "button";
next.type = "button";
const stepError = el("div", "field-error");
stepError.hidden = true;

const column = el("div", "welcome-column");
column.append(title, body);
const content = el("div", "welcome-content");
content.append(column);
const footer = el("footer", "welcome-footer");
const buttons = el("div", "welcome-buttons");
buttons.append(back, next);
footer.append(dots, stepError, buttons);
root.replaceChildren(content, footer);

function show(i: number): void {
  steps[index]?.onHide?.();
  index = i;
  const step = steps[i];
  if (!step) return;
  title.textContent = step.title;
  body.replaceChildren();
  step.render(body);
  step.onShow?.();
  dots.replaceChildren(
    ...steps.map((_, j) => {
      const dot = el("span", j === i ? "dot on" : "dot");
      dot.setAttribute("aria-hidden", "true");
      return dot;
    }),
  );
  dots.setAttribute("aria-label", `Step ${i + 1} of ${steps.length}`);
  back.hidden = i === 0;
  next.textContent = i === steps.length - 1 ? "Finish" : "Next";
  showError(stepError, null);
  next.focus();
}

model.subscribe(() => {
  const step = steps[index];
  // Skip while a switch is saving; its own result settles the row.
  if (!step?.showsSettings || body.querySelector("button:disabled")) return;
  body.replaceChildren();
  step.render(body);
});

back.addEventListener("click", () => show(Math.max(0, index - 1)));
next.addEventListener("click", () => {
  if (index < steps.length - 1) {
    show(index + 1);
    return;
  }
  next.disabled = true;
  api
    .completeOnboarding()
    .then(() => hideWindow())
    // Reopened later from the tray, the tour starts over.
    .then(() => show(0))
    .catch((e: unknown) => showError(stepError, `Could not finish: ${errorText(e)}`))
    .finally(() => (next.disabled = false));
});

show(0);
