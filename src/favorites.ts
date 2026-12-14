// Favorites window: starred snippets with labels, manual order and secrets.
import type { Entry } from "./ipc";
import { MASK, entryBody, iconButton, loadApi, matchesFavorite, mountList, preview, reportError } from "./list";
import { showToast } from "./toast";

const UNDO_MS = 5000;

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const api = await loadApi();

/** Rows hidden while their undo toast runs; the backend call happens on expiry. */
const pendingRemoval = new Set<number>();
let editing = false;
/** Whether the last load had a search filter; reordering needs none. */
let filtering = false;

const view = mountList({
  api,
  root,
  emptyText: "No favorites yet. Star an entry in History.",
  // Search runs here, not in Rust, so labels match too and secret content never does.
  load: async (filter) => {
    filtering = filter.trim() !== "";
    const entries = await api.listEntries({ filter: "", favoritesOnly: true });
    return entries.filter((e) => !pendingRemoval.has(e.id) && matchesFavorite(e, filter));
  },
  busy: () => editing,
  renderRow(entry, row, index, count) {
    const { body, label, text } = entryBody(entry);
    label.classList.toggle("placeholder", !entry.label);
    if (!entry.label) label.textContent = "Add label";
    label.addEventListener("click", (e) => {
      e.stopPropagation();
      editLabel(entry, label);
    });

    const actions = document.createElement("span");
    actions.className = "actions";
    if (entry.isSecret) actions.append(revealButton(entry.id, text));
    const lock = iconButton("lock", entry.isSecret ? "Stop keeping as secret" : "Keep as secret", () =>
      call(api.setSecret(entry.id, !entry.isSecret), "Could not change secret"),
    );
    lock.classList.toggle("on", entry.isSecret);
    // Hidden rows would make a move jump past them, so reorder only unfiltered.
    const moveTitle = (title: string): string => (filtering ? "Clear search to reorder" : title);
    const up = iconButton("up", moveTitle("Move up"), () => call(api.moveEntry(entry.id, "up"), "Could not move"));
    up.disabled = filtering || index === 0;
    const down = iconButton("down", moveTitle("Move down"), () => call(api.moveEntry(entry.id, "down"), "Could not move"));
    down.disabled = filtering || index === count - 1;
    const unstar = iconButton("star", "Remove from Favorites", () =>
      removeLater(entry.id, "Removed from Favorites", () => unstarIfFavorite(entry.id)),
    );
    unstar.classList.add("on");
    actions.append(
      iconButton("pencil", "Edit label", () => editLabel(entry, label)),
      lock,
      up,
      down,
      unstar,
      iconButton("trash", "Delete", () => removeLater(entry.id, "Deleted", () => api.deleteEntry(entry.id))),
    );
    row.append(body, actions);
  },
});

function call(action: Promise<unknown>, what: string): void {
  action.then(() => view.refresh()).catch((e: unknown) => reportError(what, e));
}

/** Unstar on undo expiry only if still starred (it may have been re-starred meanwhile). */
async function unstarIfFavorite(id: number): Promise<void> {
  const favorites = await api.listEntries({ filter: "", favoritesOnly: true });
  if (favorites.some((e) => e.id === id)) await api.toggleFavorite(id);
}

function removeLater(id: number, message: string, commit: () => Promise<unknown>): void {
  pendingRemoval.add(id);
  void view.refresh();
  showToast(message, {
    durationMs: UNDO_MS,
    action: {
      label: "Undo",
      onClick: () => {
        pendingRemoval.delete(id);
        void view.refresh();
      },
    },
    onExpire: () => {
      commit()
        .catch((e: unknown) => reportError("Could not remove", e))
        .finally(() => {
          pendingRemoval.delete(id);
          void view.refresh();
        });
    },
  });
}

function editLabel(entry: Entry, labelEl: HTMLElement): void {
  if (editing) return;
  editing = true;
  const input = document.createElement("input");
  input.className = "label-input";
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
      void view.refresh();
    }
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
  });
  input.addEventListener("click", (e) => e.stopPropagation());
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
  const button = iconButton("eye", "Hold to reveal", () => {});
  button.addEventListener("pointerdown", (e) => {
    e.stopPropagation();
    button.setPointerCapture(e.pointerId);
    holding = true;
    concealRevealed?.();
    concealRevealed = conceal;
    const mine = ++attempt;
    api
      .revealSecret(id)
      .then((secret) => {
        if (!holding || mine !== attempt) return;
        textEl.textContent = preview(secret);
        textEl.classList.remove("masked");
      })
      .catch((err: unknown) => reportError("Could not reveal", err));
  });
  button.addEventListener("pointerup", conceal);
  button.addEventListener("pointercancel", conceal);
  button.addEventListener("lostpointercapture", conceal);
  return button;
}
