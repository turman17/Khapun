// Favorites window. Stub: B3 replaces this with the real list UI.
import { listEntries } from "./ipc";

console.log("favorites");

listEntries({ filter: "", favoritesOnly: true })
  .then((entries) => console.log("list_entries ->", entries))
  .catch((error: unknown) => console.error("list_entries failed", error));
