import { expect, test } from "bun:test";
import { permissionButtons, SettingsModel } from "./form";
import { DEFAULT_SETTINGS, type Settings } from "./ipc";

/** A backend whose stored settings another window can change behind the model's back. */
function backend(): { stored: Settings; sent: Settings[]; api: ConstructorParameters<typeof SettingsModel>[0] } {
  const state = { stored: structuredClone(DEFAULT_SETTINGS) as Settings, sent: [] as Settings[] };
  return Object.assign(state, {
    api: {
      getSettings: () => Promise.resolve(structuredClone(state.stored)),
      setSettings: (next: Settings) => {
        state.sent.push(next);
        if (next.hotkeyHistory.endsWith("+X")) return Promise.reject("hotkeyHistory: Already in use");
        state.stored = structuredClone(next);
        return Promise.resolve(structuredClone(next));
      },
    },
  });
}

test("a save keeps fields another window changed since this one loaded", async () => {
  const b = backend();
  const model = new SettingsModel(b.api, structuredClone(b.stored));
  b.stored = { ...b.stored, hotkeyHistory: "CmdOrCtrl+Shift+H" };

  expect(await model.save({ launchAtLogin: true })).toBeNull();
  expect(b.stored.hotkeyHistory).toBe("CmdOrCtrl+Shift+H");
  expect(b.stored.launchAtLogin).toBe(true);
  expect(model.current).toEqual(b.stored);
});

test("a function patch is computed from the fresh snapshot", async () => {
  const b = backend();
  const model = new SettingsModel(b.api, structuredClone(b.stored));
  b.stored = { ...b.stored, ignoredApps: ["Vault"] };

  await model.save((fresh) => ({ ignoredApps: [...fresh.ignoredApps, "Keeper"] }));
  expect(b.stored.ignoredApps).toEqual(["Vault", "Keeper"]);
});

test("replace notifies subscribers only on a real change", () => {
  const b = backend();
  const model = new SettingsModel(b.api, structuredClone(b.stored));
  const seen: boolean[] = [];
  model.subscribe((s) => seen.push(s.launchAtLogin));

  model.replace(structuredClone(b.stored));
  model.replace({ ...b.stored, launchAtLogin: true });
  expect(seen).toEqual([true]);
  expect(model.current.launchAtLogin).toBe(true);
});

test("a rejected save resolves to the backend message and stores nothing", async () => {
  const b = backend();
  const model = new SettingsModel(b.api, structuredClone(b.stored));
  expect(await model.save({ hotkeyHistory: "CmdOrCtrl+Shift+X" })).toBe("hotkeyHistory: Already in use");
  expect(model.current.hotkeyHistory).toBe(DEFAULT_SETTINGS.hotkeyHistory);
});

test("only accessibility gets the recheck buttons, and only while not granted", () => {
  expect(permissionButtons("accessibility", "notGranted")).toEqual(["primary", "checkAgain", "reset", "restart"]);
  expect(permissionButtons("accessibility", "granted")).toEqual([]);
  expect(permissionButtons("accessibility", "notNeeded")).toEqual([]);
  expect(permissionButtons("keychain", "notGranted")).toEqual(["primary"]);
  expect(permissionButtons("keychain", "granted")).toEqual([]);
});
