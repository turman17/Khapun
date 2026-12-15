// History window: every captured snippet, newest first, grouped by day.
import { updateApi, versionToAnnounce, type UpdateApi, type UpdateState } from "./ipc";
import { kindActions, loadApi, mountList, reportError } from "./list";
import { showToast } from "./toast";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const api = await loadApi();

const view = mountList({
  api,
  root,
  placeholder: "Search history",
  empty: { icon: "clipboard", title: "Nothing copied yet", hint: "Copy something and it shows up here." },
  load: (filter) => api.listEntries({ filter, favoritesOnly: false }),
  actions: (entry) => [
    ...kindActions(entry),
    {
      kind: "item",
      label: entry.isFavorite ? "Remove from Favorites" : "Add to Favorites",
      run: () => {
        api
          .toggleFavorite(entry.id)
          .then(() => view.refresh())
          .catch((e: unknown) => reportError("Could not update Favorites", e));
      },
    },
    { kind: "item", label: "Delete", danger: true, run: () => view.removeLater(entry.id, "Deleted", () => api.deleteEntry(entry.id)) },
  ],
});

// ---- update toast: once per available version, when the popup is in front ----

const ANNOUNCED_KEY = "khapun.update.announced";

async function loadUpdates(): Promise<UpdateApi> {
  // `import.meta.env.DEV` is false in production builds, so the mock is dropped there.
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { mockUpdateApi } = await import("./mock");
    return mockUpdateApi();
  }
  return updateApi;
}

function announced(): string | null {
  try {
    return localStorage.getItem(ANNOUNCED_KEY);
  } catch {
    return null;
  }
}

const updates = await loadUpdates();
let latest: UpdateState | null = null;

const announce = (): void => {
  if (!latest || !document.hasFocus()) return;
  const version = versionToAnnounce(latest, announced());
  if (!version) return;
  try {
    localStorage.setItem(ANNOUNCED_KEY, version);
  } catch {
    // Without storage the toast may show again next time; harmless.
  }
  showToast(`Khapun ${version} is available`, {
    durationMs: 10_000,
    action: { label: "Install", onClick: () => void updates.installUpdate().catch((e: unknown) => reportError("Could not install the update", e)) },
  });
};

void updates.onUpdateState((state) => {
  latest = state;
  announce();
});
void api.onFocusChanged((focused) => {
  if (focused) announce();
});
updates
  .updateState()
  .then((state) => {
    latest = state;
    announce();
  })
  .catch((e: unknown) => console.error("Could not read the update state", e));
