import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const EXT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("pickGoogleCookies drops other domains", async () => {
  const { pickGoogleCookies } = await import("../src/session_sync.js");
  const picked = pickGoogleCookies([
    { name: "__Secure-1PSID", value: "sid-val", domain: ".google.com", path: "/", secure: true, httpOnly: true },
    { name: "OSID", value: "osid-val", domain: "gemini.google.com", path: "/app" },
    { name: "SAPISID", value: "sap-val", domain: "google.com", path: "" },
    { name: "PREF", value: "pref-val", domain: "accounts.google.com", path: "/" },
    { name: "__Secure-1PSID", value: "evil-val", domain: "evilgoogle.com", path: "/" },
    { name: "session", value: "other-val", domain: "example.com", path: "/" },
    { name: "SID", value: "spoof-val", domain: ".google.com.attacker.test", path: "/" },
  ]);

  assert.deepEqual(picked, [
    { name: "__Secure-1PSID", value: "sid-val", domain: ".google.com", path: "/" },
    { name: "OSID", value: "osid-val", domain: "gemini.google.com", path: "/app" },
    { name: "SAPISID", value: "sap-val", domain: "google.com", path: "/" },
    { name: "PREF", value: "pref-val", domain: "accounts.google.com", path: "/" },
  ]);
});

test("hasPrimarySession false without 1PSID", async () => {
  const { hasPrimarySession } = await import("../src/session_sync.js");
  assert.equal(hasPrimarySession([]), false);
  assert.equal(hasPrimarySession(null), false);
  assert.equal(hasPrimarySession([{ name: "OSID", value: "osid-val" }]), false);
  assert.equal(hasPrimarySession([{ name: "__Secure-1PSID", value: "" }]), false);
  assert.equal(hasPrimarySession([{ name: "__Secure-1PSID", value: "real-sid" }]), true);
});

test("shouldResyncOn ignores removals and unrelated names", async () => {
  const { shouldResyncOn } = await import("../src/session_sync.js");
  assert.equal(shouldResyncOn(null), false);
  assert.equal(
    shouldResyncOn({ removed: true, cookie: { name: "__Secure-1PSID", domain: ".google.com" } }),
    false
  );
  assert.equal(
    shouldResyncOn({ removed: false, cookie: { name: "NID", domain: ".google.com" } }),
    false
  );
  assert.equal(
    shouldResyncOn({ removed: false, cookie: { name: "__Secure-1PSID", domain: "evilgoogle.com" } }),
    false
  );

  for (const name of [
    "OSID",
    "__Secure-1PSID",
    "__Secure-1PSIDTS",
    "__Secure-1PSIDCC",
    "__Secure-3PSID",
    "__Secure-3PSIDTS",
    "__Secure-3PSIDCC",
    "SAPISID",
    "__Secure-1PAPISID",
  ]) {
    assert.equal(
      shouldResyncOn({ removed: false, cookie: { name, domain: ".google.com" } }),
      true,
      `expected ${name} on .google.com to trigger resync`
    );
  }
  assert.equal(
    shouldResyncOn({ removed: false, cookie: { name: "OSID", domain: "gemini.google.com" } }),
    true
  );
});

test("manifest declares cookies alarms and google host", () => {
  const pkgVersion = JSON.parse(fs.readFileSync(path.join(EXT_DIR, "..", "package.json"), "utf8")).version;
  for (const name of ["manifest.chromium.json", "manifest.firefox.json"]) {
    const manifest = JSON.parse(fs.readFileSync(path.join(EXT_DIR, name), "utf8"));
    assert.equal(manifest.version, pkgVersion, `${name} version must match package.json (${pkgVersion})`);
    assert.ok(manifest.permissions.includes("cookies"), `${name} missing cookies permission`);
    assert.ok(manifest.permissions.includes("alarms"), `${name} missing alarms permission`);
    assert.ok(manifest.permissions.includes("storage"), `${name} missing storage permission`);
    assert.ok(manifest.permissions.includes("nativeMessaging"), `${name} missing nativeMessaging permission`);
    assert.ok(
      manifest.host_permissions.includes("https://gemini.google.com/*"),
      `${name} missing gemini host permission`
    );
    assert.ok(
      manifest.host_permissions.includes("https://*.google.com/*"),
      `${name} missing *.google.com host permission`
    );
  }
});

function createMockExt(initialCookies = []) {
  const storageData = new Map();
  const alarms = new Map();
  const alarmListeners = [];
  const cookieListeners = [];
  const installedListeners = [];
  const startupListeners = [];
  const messageListeners = [];

  return {
    storageData,
    alarms,
    triggerAlarm(name) {
      return Promise.all(alarmListeners.map((fn) => fn({ name })));
    },
    triggerCookieChange(changeInfo) {
      for (const fn of cookieListeners) fn(changeInfo);
    },
    async dispatchMessage(message, sender) {
      for (const fn of messageListeners) {
        let settled = false;
        const reply = await new Promise((resolve) => {
          const ret = fn(message, sender, (resp) => {
            settled = true;
            resolve(resp);
          });
          if (ret === false && !settled) {
            resolve(undefined);
          }
        });
        if (reply !== undefined) return reply;
      }
      return undefined;
    },
    ext: {
      runtime: {
        id: "test-extension-id",
        getURL: (rel = "") => `chrome-extension://test-extension-id/${String(rel).replace(/^\/+/, "")}`,
        onInstalled: { addListener: (fn) => installedListeners.push(fn) },
        onStartup: { addListener: (fn) => startupListeners.push(fn) },
        onMessage: { addListener: (fn) => messageListeners.push(fn) },
      },
      storage: {
        local: {
          async get(keys) {
            const list = Array.isArray(keys) ? keys : [keys];
            const out = {};
            for (const k of list) {
              if (storageData.has(k)) out[k] = structuredClone(storageData.get(k));
            }
            return out;
          },
          async set(obj) {
            for (const [k, v] of Object.entries(obj)) {
              storageData.set(k, structuredClone(v));
            }
          },
        },
      },
      cookies: {
        async getAll() {
          return structuredClone(initialCookies);
        },
        onChanged: { addListener: (fn) => cookieListeners.push(fn) },
      },
      alarms: {
        async clear(name) {
          alarms.delete(name);
          return true;
        },
        create(name, info) {
          alarms.set(name, info);
        },
        onAlarm: { addListener: (fn) => alarmListeners.push(fn) },
      },
    },
  };
}

test("initSessionSync defaults to disabled and never writes cookies to storage or console", async () => {
  const { initSessionSync, triggerManualSync } = await import("../src/session_sync.js");
  const secretValue = "secret-1psid-value-do-not-store";
  const mock = createMockExt([
    { name: "__Secure-1PSID", value: secretValue, domain: ".google.com", path: "/" },
    { name: "OSID", value: "secret-osid-value", domain: "gemini.google.com", path: "/" },
  ]);

  const syncedCalls = [];
  const consoleOutput = [];
  const origLog = console.log;
  const origWarn = console.warn;
  const origError = console.error;
  console.log = (...args) => consoleOutput.push(args.join(" "));
  console.warn = (...args) => consoleOutput.push(args.join(" "));
  console.error = (...args) => consoleOutput.push(args.join(" "));

  try {
    const controller = initSessionSync(mock.ext, {
      syncSession: async (payload) => {
        syncedCalls.push(payload);
        return { ok: true, action: "updated" };
      },
    });

    const initialState = await controller.getState();
    assert.equal(initialState.enabled, false);
    assert.deepEqual(initialState.accounts, [0]);

    // While disabled, alarms and cookie changes do nothing
    mock.triggerCookieChange({ removed: false, cookie: { name: "__Secure-1PSID", domain: ".google.com" } });
    assert.equal(mock.alarms.has("webquota-sync-soon"), false);
    await mock.triggerAlarm("webquota-periodic-sync");
    assert.equal(syncedCalls.length, 0);

    // Enable with extra authuser index 2
    const updated = await controller.setConfig({ enabled: true, accounts: [0, 2] });
    assert.equal(updated.enabled, true);
    assert.deepEqual(updated.accounts, [0, 2]);
    assert.equal(mock.alarms.get("webquota-periodic-sync")?.periodInMinutes, 10);

    // Cookie rotation schedules 30s (0.5m) debounce alarm
    mock.triggerCookieChange({ removed: false, cookie: { name: "__Secure-1PSIDTS", domain: ".google.com" } });
    await new Promise((r) => setImmediate(r));
    assert.equal(mock.alarms.get("webquota-sync-soon")?.delayInMinutes, 0.5);

    // Manual sync pushes for [0, 2]
    const syncRes = await triggerManualSync(controller);
    assert.equal(syncRes.ok, true);
    assert.equal(syncedCalls.length, 2);
    assert.deepEqual(
      syncedCalls.map((c) => c.authuser),
      [0, 2]
    );

    const serializedStorage = JSON.stringify([...mock.storageData.entries()]);
    assert.equal(serializedStorage.includes(secretValue), false, "cookie values must never enter storage");
    assert.equal(serializedStorage.includes("secret-osid-value"), false, "cookie values must never enter storage");
    assert.equal(consoleOutput.join("\n").includes(secretValue), false, "cookie values must never be logged");

    // Disabling clears alarms
    await controller.setConfig({ enabled: false });
    assert.equal(mock.alarms.has("webquota-periodic-sync"), false);
    assert.equal(mock.alarms.has("webquota-sync-soon"), false);
  } finally {
    console.log = origLog;
    console.warn = origWarn;
    console.error = origError;
  }
});

test("initSessionSync reports missing primary session without calling native host", async () => {
  const { initSessionSync } = await import("../src/session_sync.js");
  const mock = createMockExt([{ name: "PREF", value: "abc", domain: ".google.com", path: "/" }]);
  let calls = 0;
  const controller = initSessionSync(mock.ext, {
    syncSession: async () => {
      calls += 1;
      return { ok: true, action: "updated" };
    },
  });

  await controller.setConfig({ enabled: true, accounts: [0] });
  const state = await controller.syncNow("manual");
  assert.equal(calls, 0);
  assert.equal(state.ok, false);
  assert.ok(state.error && state.error.includes("gemini.google.com"));
});

test("background isAllowedSender allows internal UI pages only for whitelisted sync messages", async () => {
  const { createMessageHandler } = await import("../src/background.js");
  const mock = createMockExt([
    { name: "__Secure-1PSID", value: "sid-abc", domain: ".google.com", path: "/" },
  ]);
  const { initSessionSync } = await import("../src/session_sync.js");
  const syncController = initSessionSync(mock.ext, {
    syncSession: async () => ({ ok: true, action: "updated" }),
  });

  const listener = createMessageHandler(mock.ext, syncController);
  mock.ext.runtime.onMessage.addListener(listener);

  const internalSender = {
    id: mock.ext.runtime.id,
    url: mock.ext.runtime.getURL("index.html"),
    frameId: 0,
  };
  const contentSender = {
    id: mock.ext.runtime.id,
    url: "https://gemini.google.com/app",
    frameId: 0,
  };
  const evilSender = {
    id: mock.ext.runtime.id,
    url: "https://evil.example.com/",
    frameId: 0,
  };

  const stateRes = await mock.dispatchMessage(
    { channel: "axon-web-bridge-v1", op: "webquota.sync_get_state" },
    internalSender
  );
  assert.equal(stateRes?.ok, true);
  assert.equal(stateRes?.data?.enabled, false);

  const cfgRes = await mock.dispatchMessage(
    { channel: "axon-web-bridge-v1", op: "webquota.sync_set_config", enabled: true, accounts: [0, 1] },
    internalSender
  );
  assert.equal(cfgRes?.ok, true);
  assert.equal(cfgRes?.data?.enabled, true);
  assert.deepEqual(cfgRes?.data?.accounts, [0, 1]);

  const nowRes = await mock.dispatchMessage(
    { channel: "axon-web-bridge-v1", op: "webquota.sync_now" },
    internalSender
  );
  assert.equal(nowRes?.ok, true);

  // Content scripts on gemini.google.com must NOT invoke internal sync ops
  const contentBlocked = await mock.dispatchMessage(
    { channel: "axon-web-bridge-v1", op: "webquota.sync_now" },
    contentSender
  );
  assert.equal(contentBlocked?.ok, false);
  assert.equal(contentBlocked?.error?.code, "forbidden_origin");

  // External origins are always rejected
  const evilBlocked = await mock.dispatchMessage(
    { channel: "axon-web-bridge-v1", op: "webquota.sync_get_state" },
    evilSender
  );
  assert.equal(evilBlocked?.ok, false);
  assert.equal(evilBlocked?.error?.code, "forbidden_origin");

  // Internal UI page cannot invoke arbitrary non-sync ops via background channel
  const internalNonSync = await mock.dispatchMessage(
    { channel: "axon-web-bridge-v1", op: "approvals.decide", id: "x", decision: "allow_once" },
    internalSender
  );
  assert.equal(internalNonSync?.ok, false);
  assert.equal(internalNonSync?.error?.code, "forbidden_origin");
});
