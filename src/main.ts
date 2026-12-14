// History window. Stub: B2 replaces this with the real list UI.
import { listEntries } from "./ipc";

console.log("history");

listEntries({ filter: "", favoritesOnly: false })
  .then((entries) => console.log("list_entries ->", entries))
  .catch((error: unknown) => console.error("list_entries failed", error));
