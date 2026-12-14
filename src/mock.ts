// In-memory stand-in for the Rust core, used only by `bun run dev` in a plain
// browser (no Tauri). `?n=12` sets the entry count (default 45); `?paste=copied`
// makes paste report "copiedOnly". Not shared between the two pages.
// `mockSettingsApi()` backs the Welcome and Settings pages the same way;
// `?ax=denied` reports Accessibility as not granted. `?locked=1` makes the
// history locked (list and security stats reject with "history-locked").
import {
  DEFAULT_SETTINGS,
  HISTORY_LOCKED,
  type Entry,
  type PermissionStatus,
  type Separator,
  type Settings,
  type SettingsApi,
} from "./ipc";
import { joinTexts, type Api } from "./list";

const SAMPLES = [
  "git status",
  "https://github.com/turman17/khapun",
  "SELECT id, content\n  FROM entries\n WHERE is_favorite = 1\n ORDER BY position;",
  "Thanks, I'll take a look tomorrow morning.",
  "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris.",
  "cargo clippy --all-targets -- -D warnings",
  "Хапун хапає все, що ви копіюєте",
  "   indented\twith\ttabs   ",
  "{\"id\": 42, \"ok\": true}",
];

const SOURCES = ["Safari", "Terminal", "Visual Studio Code", null, "Slack"];

export function mockApi(): Api {
  const params = new URLSearchParams(location.search);
  const count = Number(params.get("n")) || 45;
  const now = Date.now();
  const secrets = new Map<number, string>();
  const listeners = new Set<() => void>();

  // Newest first: entry 1 has the highest id. Gaps grow so the list spans several days.
  let entries: Entry[] = Array.from({ length: count }, (_, i) => {
    const id = count - i;
    const at = new Date(now - i * i * 6 * 60_000).toISOString();
    return {
      id,
      content: `${i + 1}: ${SAMPLES[i % SAMPLES.length] ?? ""}`,
      createdAt: at,
      lastUsedAt: at,
      isFavorite: false,
      label: null,
      position: null,
      isSecret: false,
      sourceApp: SOURCES[i % SOURCES.length] ?? null,
    };
  });
  let nextPosition = 0;
  const favorite = (index: number, label: string | null): void => {
    const e = entries[index];
    if (!e) return;
    e.isFavorite = true;
    e.label = label;
    e.position = nextPosition++;
  };
  favorite(1, "Repo");
  favorite(2, "Favorites query");
  favorite(5, null);
  favorite(8, "Bank PIN");
  const pin = entries[8];
  if (pin) {
    secrets.set(pin.id, "1234");
    pin.content = "";
    pin.isSecret = true;
  }

  const find = (id: number): Entry => {
    const e = entries.find((x) => x.id === id);
    if (!e) throw new Error(`no entry ${id}`);
    return e;
  };
  const favorites = (): Entry[] =>
    entries.filter((e) => e.isFavorite).sort((a, b) => (a.position ?? 0) - (b.position ?? 0));
  const joined = (ids: number[], separator: Separator): string =>
    joinTexts(
      ids.map((id) => secrets.get(id) ?? find(id).content),
      separator,
    );
  const changed = (): void => listeners.forEach((h) => h());
  const copy = <T>(v: T): Promise<T> => Promise.resolve(structuredClone(v));

  return {
    listEntries({ filter, favoritesOnly }) {
      // Tauri rejects with the command's error string.
      if (params.get("locked") === "1") return Promise.reject(HISTORY_LOCKED);
      const q = filter.trim().toLowerCase();
      const base = favoritesOnly ? favorites() : entries;
      return copy(base.filter((e) => q === "" || (!e.isSecret && e.content.toLowerCase().includes(q))));
    },
    toggleFavorite(id) {
      const e = find(id);
      e.isFavorite = !e.isFavorite;
      e.position = e.isFavorite ? nextPosition++ : null;
      changed();
      return copy(e);
    },
    setLabel(id, label) {
      const e = find(id);
      e.label = label;
      changed();
      return copy(e);
    },
    moveEntry(id, direction) {
      const list = favorites();
      const i = list.findIndex((e) => e.id === id);
      const other = list[direction === "up" ? i - 1 : i + 1];
      const self = list[i];
      if (self && other) [self.position, other.position] = [other.position, self.position];
      changed();
      return copy(favorites());
    },
    deleteEntry(id) {
      entries = entries.filter((e) => e.id !== id);
      secrets.delete(id);
      changed();
      return Promise.resolve();
    },
    setSecret(id, secret) {
      const e = find(id);
      if (secret && !e.isSecret) {
        secrets.set(id, e.content);
        e.content = "";
      } else if (!secret && e.isSecret) {
        e.content = secrets.get(id) ?? "";
        secrets.delete(id);
      }
      e.isSecret = secret;
      changed();
      return copy(e);
    },
    revealSecret(id) {
      return Promise.resolve(secrets.get(id) ?? "");
    },
    pasteEntries(ids, separator) {
      const text = joined(ids, separator);
      console.info("[mock] paste", ids, JSON.stringify(text));
      return Promise.resolve(params.get("paste") === "copied" ? "copiedOnly" : "pasted");
    },
    copyEntries(ids, separator) {
      const text = joined(ids, separator);
      console.info("[mock] copy", ids, JSON.stringify(text));
      return Promise.resolve();
    },
    onHistoryChanged(handler) {
      listeners.add(handler);
      return Promise.resolve(() => listeners.delete(handler));
    },
    openAccessibilitySettings() {
      console.info("[mock] open accessibility settings");
      return Promise.resolve();
    },
    hideWindow() {
      console.info("[mock] hide window");
      return Promise.resolve();
    },
    showHistory() {
      location.href = "/index.html";
      return Promise.resolve();
    },
    persistSize() {
      return Promise.resolve();
    },
    onFocusChanged(handler) {
      const focus = (): void => handler(true);
      const blur = (): void => handler(false);
      window.addEventListener("focus", focus);
      window.addEventListener("blur", blur);
      return Promise.resolve(() => {
        window.removeEventListener("focus", focus);
        window.removeEventListener("blur", blur);
      });
    },
  };
}

export function mockSettingsApi(): SettingsApi {
  const params = new URLSearchParams(location.search);
  let settings: Settings = structuredClone(DEFAULT_SETTINGS);
  const stats = { blockedCopies: 12, encrypted: settings.encryptHistory, locked: params.get("locked") === "1" };
  const settingsListeners = new Set<(s: Settings) => void>();
  const settingsChanged = (): void => settingsListeners.forEach((h) => h(structuredClone(settings)));
  const permissions: PermissionStatus[] = [
    {
      kind: "accessibility",
      state: params.get("ax") === "denied" ? "notGranted" : "granted",
      detail: "Needed to paste for you; without it Khapun only copies.",
    },
    { kind: "keychain", state: "notNeeded", detail: "The encryption key is stored on first use." },
  ];
  const copy = <T>(v: T): Promise<T> => Promise.resolve(structuredClone(v));
  const log = (what: string, ...args: unknown[]): Promise<void> => {
    console.info(`[mock] ${what}`, ...args);
    return Promise.resolve();
  };

  return {
    getSettings: () => copy(settings),
    setSettings(next) {
      if (next.historyCap < 100 || next.historyCap > 2000) {
        return Promise.reject(new Error("History size must be between 100 and 2000"));
      }
      // Like Rust: only setEncryption changes encryptHistory.
      settings = { ...structuredClone(next), encryptHistory: settings.encryptHistory };
      settingsChanged();
      return copy(settings);
    },
    permissionStatus: () => copy(permissions),
    openPermission(kind) {
      const p = permissions.find((x) => x.kind === kind);
      if (p) p.state = "granted";
      return log("open permission", kind);
    },
    completeOnboarding() {
      settings.onboarded = true;
      settingsChanged();
      return log("complete onboarding");
    },
    clearHistory: () => log("clear history"),
    resetHistory() {
      stats.locked = false;
      stats.encrypted = settings.encryptHistory;
      return log("reset history");
    },
    onSettingsChanged(handler) {
      settingsListeners.add(handler);
      return Promise.resolve(() => settingsListeners.delete(handler));
    },
    securityStats: () => (stats.locked ? Promise.reject(HISTORY_LOCKED) : copy(stats)),
    setEncryption(enabled) {
      if (stats.locked) return Promise.reject(HISTORY_LOCKED);
      settings.encryptHistory = enabled;
      stats.encrypted = enabled;
      settingsChanged();
      return copy(stats);
    },
    pasteLast: () => log("paste last"),
    openWindow(label) {
      location.href = label === "history" ? "/index.html" : `/${label}.html`;
      return Promise.resolve();
    },
  };
}
