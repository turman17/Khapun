// History window: every captured snippet, newest first, grouped by day.
import { kindActions, loadApi, mountList, reportError } from "./list";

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
