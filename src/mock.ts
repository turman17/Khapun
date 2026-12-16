// In-memory stand-in for the Rust core, used only by `bun run dev` in a plain
// browser (no Tauri). `?n=12` sets the entry count (default 45); `?paste=copied`
// makes paste report "copiedOnly". Not shared between the two pages.
// `mockSettingsApi()` backs the Welcome and Settings pages the same way;
// `?ax=denied` reports Accessibility as not granted. Settings are shared by
// every mock tab (localStorage + BroadcastChannel stand in for `settings-changed`);
// a shortcut ending in X is reported as "Already in use".
// `?locked=1` makes the history undecryptable until "Start a fresh history".
// `?newer=1` makes it look written by a newer Khapun, same way out.
// `?update=0.9.9` announces that version as available (checks find it, Install
// simulates the download); without it checks report up to date.
import { DEFAULT_SETTINGS, HISTORY_LOCKED, HISTORY_NEWER, type Entry, type MediaStats, type PermissionStatus, type SecurityStats, type Separator, type Settings, type SettingsApi, type UpdateApi, type UpdateState } from "./ipc";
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

// 1x1 transparent PNG, stand-in for a real screenshot/image file.
const TINY_PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

const RESET_KEY = "khapun.mock.reset";
const SETTINGS_KEY = "khapun.mock.settings";
const CHANNEL = "khapun.mock.settings-changed";

/** `?locked=1` until reset_history ran in this tab session. */
function mockLocked(): boolean {
  return new URLSearchParams(location.search).get("locked") === "1" && sessionStorage.getItem(RESET_KEY) === null;
}

/** `?newer=1` until reset_history ran in this tab session. */
function mockNewer(): boolean {
  return new URLSearchParams(location.search).get("newer") === "1" && sessionStorage.getItem(RESET_KEY) === null;
}

function mockReset(): Promise<void> {
  sessionStorage.setItem(RESET_KEY, "1");
  console.info("[mock] reset history");
  return Promise.resolve();
}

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
      kind: "text",
      mediaUrl: null,
      width: null,
      height: null,
    };
  });
  let nextPosition = 0;
  // One of each non-text kind, so the UI has something to render for all of them.
  const link = entries[0];
  if (link) {
    link.content = "https://github.com/turman17/khapun";
    link.kind = "link";
  }
  const file = entries[10];
  if (file) {
    file.content = "/Users/dev/Downloads/report.pdf\n/Users/dev/Downloads/invoice.xlsx";
    file.kind = "file";
  }
  const screenshot = entries[3];
  if (screenshot) {
    screenshot.content = "";
    screenshot.kind = "image";
    screenshot.mediaUrl = TINY_PNG;
    screenshot.width = 1280;
    screenshot.height = 800;
    screenshot.label = "Screenshot 2026-12-14 22:30";
    screenshot.sourceApp = "Screenshot";
  }
  const image = entries[13];
  if (image) {
    image.content = "";
    image.kind = "image";
    image.mediaUrl = TINY_PNG;
    image.width = 1280;
    image.height = 720;
    image.label = "Image 1280×720";
  }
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

  if (sessionStorage.getItem(RESET_KEY) !== null) entries = [];

  return {
    listEntries({ filter, favoritesOnly }) {
      // Tauri rejects with the bare string.
      if (mockLocked()) return Promise.reject(HISTORY_LOCKED);
      if (mockNewer()) return Promise.reject(HISTORY_NEWER);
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
    openPermission(kind) {
      console.info("[mock] open permission", kind);
      return Promise.resolve();
    },
    resetAccessibility() {
      console.info("[mock] reset accessibility");
      return Promise.resolve();
    },
    restartApp() {
      console.info("[mock] restart app");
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
    resetHistory: mockReset,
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

export function mockUpdateApi(): UpdateApi {
  const version = new URLSearchParams(location.search).get("update");
  const none = { version: null, notes: null, date: null, progress: null, error: null };
  const found: Omit<UpdateState, "status"> = version
    ? { ...none, version, notes: "Auto-updates.\nImage files copied in Finder show up as images.", date: "2026-12-15T10:00:00Z" }
    : none;
  let state: UpdateState = { status: version ? "available" : "idle", ...found };
  const listeners = new Set<(state: UpdateState) => void>();
  const set = (next: UpdateState): void => {
    state = next;
    listeners.forEach((h) => h(structuredClone(state)));
  };
  const copy = (): Promise<UpdateState> => Promise.resolve(structuredClone(state));

  return {
    updateState: copy,
    checkUpdate() {
      if (state.status === "checking" || state.status === "downloading" || state.status === "ready") return copy();
      set({ ...state, status: "checking", error: null });
      window.setTimeout(() => set(version ? { status: "available", ...found } : { status: "upToDate", ...none }), 800);
      return copy();
    },
    installUpdate() {
      if (state.status !== "available") return Promise.reject("no update to install; check for updates first");
      set({ ...state, status: "downloading", progress: 0 });
      const timer = window.setInterval(() => {
        const progress = Math.min(100, (state.progress ?? 0) + 10);
        if (progress < 100) {
          set({ ...state, progress });
          return;
        }
        window.clearInterval(timer);
        set({ ...state, status: "ready", progress: 100 });
        console.info("[mock] install and relaunch", version);
      }, 200);
      return Promise.resolve();
    },
    onUpdateState(handler) {
      listeners.add(handler);
      return Promise.resolve(() => listeners.delete(handler));
    },
  };
}

export function mockSettingsApi(): SettingsApi {
  const params = new URLSearchParams(location.search);
  const stored = localStorage.getItem(SETTINGS_KEY);
  let settings: Settings = stored ? (JSON.parse(stored) as Settings) : structuredClone(DEFAULT_SETTINGS);
  const stats = { blockedCopies: 12, encrypted: settings.encryptHistory, locked: false };
  const channel = new BroadcastChannel(CHANNEL);
  const publish = (): void => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
    channel.postMessage(settings);
  };
  // Pick up saves from other mock tabs.
  const latest = (): Settings => {
    const raw = localStorage.getItem(SETTINGS_KEY);
    return raw ? (JSON.parse(raw) as Settings) : settings;
  };
  const permissions: PermissionStatus[] = [
    {
      kind: "accessibility",
      state: params.get("ax") === "denied" ? "notGranted" : "granted",
      detail: "Needed to paste for you; without it Khapun only copies.",
    },
    { kind: "keychain", state: "notGranted", detail: "Holds the key that encrypts your history." },
  ];
  const copy = <T>(v: T): Promise<T> => Promise.resolve(structuredClone(v));
  const log = (what: string, ...args: unknown[]): Promise<void> => {
    console.info(`[mock] ${what}`, ...args);
    return Promise.resolve();
  };

  return {
    resetHistory: mockReset,
    onSettingsChanged(handler) {
      const channel = new BroadcastChannel(CHANNEL);
      channel.onmessage = (e: MessageEvent<Settings>) => handler(e.data);
      return Promise.resolve(() => channel.close());
    },
    appVersion: () => Promise.resolve("0.1.0"),
    getSettings: () => copy((settings = latest())),
    setSettings(next) {
      if (next.historyCap < 100 || next.historyCap > 2000) {
        return Promise.reject(new Error("History size must be between 100 and 2000"));
      }
      for (const key of ["hotkeyHistory", "hotkeyFavorites", "hotkeyPasteLast"] as const) {
        if (next[key]?.endsWith("+X")) return Promise.reject(`${key}: Already in use`);
      }
      settings = structuredClone(next);
      stats.encrypted = settings.encryptHistory;
      publish();
      return copy(settings);
    },
    permissionStatus: () => copy(permissions),
    openPermission(kind) {
      const p = permissions.find((x) => x.kind === kind);
      if (p) p.state = "granted";
      return log("open permission", kind);
    },
    // Mirrors the real command: drops the stale entry and re-prompts, but
    // does not itself grant anything (the dialog or System Settings does).
    resetAccessibility: () => log("reset accessibility"),
    restartApp: () => log("restart app"),
    completeOnboarding() {
      settings = { ...latest(), onboarded: true };
      publish();
      return log("complete onboarding");
    },
    clearHistory: () => log("clear history"),
    securityStats: () =>
      mockNewer() ? Promise.reject(HISTORY_NEWER) : copy<SecurityStats & { locked: boolean }>({ ...stats, locked: mockLocked() }),
    setEncryption(enabled) {
      settings = { ...latest(), encryptHistory: enabled };
      stats.encrypted = enabled;
      publish();
      return copy({ ...stats, locked: mockLocked() });
    },
    pasteLast: () => log("paste last"),
    mediaStats: () => copy<MediaStats>({ bytes: 2_458_112, images: 2 }),
    clearImages: () => log("clear images"),
    updates: mockUpdateApi(),
    openWindow(label) {
      location.href = label === "history" ? "/index.html" : `/${label}.html`;
      return Promise.resolve();
    },
  };
}
