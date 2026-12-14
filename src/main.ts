// History window: every captured snippet, newest first.
import { entryBody, iconButton, loadApi, mountList, reportError } from "./list";

const root = document.getElementById("app");
if (!root) throw new Error("#app missing");

const api = await loadApi();

const view = mountList({
  api,
  root,
  emptyText: "Nothing copied yet",
  load: (filter) => api.listEntries({ filter, favoritesOnly: false }),
  renderRow(entry, row) {
    const star = iconButton("star", entry.isFavorite ? "Remove from Favorites" : "Add to Favorites", () => {
      api
        .toggleFavorite(entry.id)
        .then(() => view.refresh())
        .catch((e: unknown) => reportError("Could not update Favorites", e));
    });
    star.classList.toggle("on", entry.isFavorite);
    const actions = document.createElement("span");
    actions.className = "actions";
    actions.append(star);
    row.append(entryBody(entry).body, actions);
  },
});
