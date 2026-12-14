// Favorites window: starred snippets with labels, manual order and secrets.
import { svg } from "./icons";
import type { Entry } from "./ipc";
import { MASK, kindActions, loadApi, matchesFavorite, mountList, reportError } from "./list";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const api = await loadApi();

let editing = false;
/** Whether the last load had a search filter; reordering needs none. */
let filtering = false;
/** The Label value in the Information panel of the highlighted entry. */
let labelValue: { entry: Entry; el: HTMLElement } | null = null;

const view = mountList({
  api,
  root,
  placeholder: "Search favorites",
  empty: { icon: "star", title: "No favorites yet", hint: "Star an entry in History to keep it here." },
  heading: "Favorites",
  onBack: () => void api.showHistory().catch((e: unknown) => reportError("Could not open History", e)),
  // Search runs here, not in Rust, so labels match too and secret content never does.
  load: async (filter) => {
    filtering = filter.trim() !== "";
    const entries = await api.listEntries({ filter: "", favoritesOnly: true });
    return entries.filter((e) => matchesFavorite(e, filter));
  },
  busy: () => editing,
  rowLabel: (entry) => entry.label,
  actions(entry, index, count) {
    // Hidden rows would make a move jump past them, so reorder only unfiltered.
    const moveLabel = (label: string): string => (filtering ? `${label} (clear filter first)` : label);
    return [
      ...kindActions(entry),
      { kind: "item", label: "Edit label", run: () => editLabel(entry) },
      // Secret is text-only: an image's pixels stay in its file.
      ...(entry.kind === "image"
        ? []
        : [
            {
              kind: "item" as const,
              label: entry.isSecret ? "Stop keeping as secret" : "Keep as secret",
              run: () => call(api.setSecret(entry.id, !entry.isSecret), "Could not change secret"),
            },
          ]),
      { kind: "item", label: moveLabel("Move up"), disabled: filtering || index <= 0, run: () => call(api.moveEntry(entry.id, "up"), "Could not move") },
      {
        kind: "item",
        label: moveLabel("Move down"),
        disabled: filtering || index >= count - 1,
        run: () => call(api.moveEntry(entry.id, "down"), "Could not move"),
      },
      { kind: "item", label: "Remove from Favorites", run: () => view.removeLater(entry.id, "Removed from Favorites", () => unstarIfFavorite(entry.id)) },
      { kind: "item", label: "Delete", danger: true, run: () => view.removeLater(entry.id, "Deleted", () => api.deleteEntry(entry.id)) },
    ];
  },
  infoRows(entry) {
    const label = document.createElement("button");
    label.type = "button";
    label.className = entry.label ? "inline-edit" : "inline-edit placeholder";
    label.textContent = entry.label ?? "Add label";
    label.title = "Edit label";
    label.addEventListener("click", () => editLabel(entry));
    labelValue = { entry, el: label };

    const secret = document.createElement("button");
    secret.type = "button";
    secret.className = "switch";
    secret.setAttribute("role", "switch");
    secret.setAttribute("aria-checked", String(entry.isSecret));
    secret.setAttribute("aria-label", "Keep as secret");
    secret.addEventListener("mousedown", (e) => e.preventDefault());
    secret.addEventListener("click", () => call(api.setSecret(entry.id, !entry.isSecret), "Could not change secret"));
    if (entry.kind === "image") return [{ label: "Label", value: label }];
    return [
      { label: "Label", value: label },
      { label: "Secret", value: secret },
    ];
  },
  previewTools: (entry, text) => (entry.isSecret ? [revealButton(entry.id, text)] : []),
});

function call(action: Promise<unknown>, what: string): void {
  action.then(() => view.refresh()).catch((e: unknown) => reportError(what, e));
}

/** Unstar on undo expiry only if still starred (it may have been re-starred meanwhile). */
async function unstarIfFavorite(id: number): Promise<void> {
  const favorites = await api.listEntries({ filter: "", favoritesOnly: true });
  if (favorites.some((e) => e.id === id)) await api.toggleFavorite(id);
}

function editLabel(entry: Entry): void {
  if (editing || labelValue?.entry.id !== entry.id) return;
  const labelEl = labelValue.el;
  editing = true;
  const input = document.createElement("input");
  input.className = "text label-input";
  input.value = entry.label ?? "";
  input.placeholder = "Label";
  labelEl.replaceWith(input);
  input.focus();
  input.select();

  let finished = false;
  const finish = (save: boolean): void => {
    if (finished) return;
    finished = true;
    editing = false;
    const value = input.value.trim();
    if (save && value !== (entry.label ?? "")) {
      call(api.setLabel(entry.id, value === "" ? null : value), "Could not save label");
    } else {
      input.replaceWith(labelEl);
      void view.refresh();
    }
    document.querySelector<HTMLInputElement>(".filter")?.focus();
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("blur", () => finish(true));
}

/** Conceals the secret currently shown, if any. */
let concealRevealed: (() => void) | null = null;
window.addEventListener("blur", () => concealRevealed?.());
document.addEventListener("visibilitychange", () => {
  if (document.hidden) concealRevealed?.();
});

/** Shows the secret only while the button is held; the text is dropped on release. */
function revealButton(id: number, textEl: HTMLElement): HTMLButtonElement {
  let attempt = 0;
  let holding = false;
  const conceal = (): void => {
    if (concealRevealed === conceal) concealRevealed = null;
    holding = false;
    attempt++;
    textEl.textContent = MASK;
    textEl.classList.add("masked");
  };
  const button = document.createElement("button");
  button.type = "button";
  button.className = "button small tool";
  button.title = "Hold to reveal";
  button.setAttribute("aria-label", "Hold to reveal");
  button.innerHTML = `${svg("eye")}<span>Hold to reveal</span>`;
  button.addEventListener("mousedown", (e) => e.preventDefault());
  button.addEventListener("pointerdown", (e) => {
    button.setPointerCapture(e.pointerId);
    holding = true;
    concealRevealed?.();
    concealRevealed = conceal;
    const mine = ++attempt;
    api
      .revealSecret(id)
      .then((secret) => {
        if (!holding || mine !== attempt) return;
        textEl.textContent = secret;
        textEl.classList.remove("masked");
      })
      .catch((err: unknown) => reportError("Could not reveal", err));
  });
  button.addEventListener("pointerup", conceal);
  button.addEventListener("pointercancel", conceal);
  button.addEventListener("lostpointercapture", conceal);
  return button;
}
