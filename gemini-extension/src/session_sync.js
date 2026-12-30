// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 网页额度登录状态同步控制器（默认关闭，开启后定时与 cookie 轮转时经 nativeMessaging 推送）
// 安全规则：绝不把任何 cookie 值写入 storage 或打印到 console。

import { syncWebQuotaSession } from "./api.js";

const GEMINI_URL = "https://gemini.google.com/";
const ALARM_PERIODIC = "webquota-periodic-sync";
const ALARM_SOON = "webquota-sync-soon";
const PERIODIC_MINUTES = 10;
const DEBOUNCE_MINUTES = 0.5;
const CONFIG_KEY = "axon_webquota_sync_config_v1";
const STATUS_KEY = "axon_webquota_sync_status_v1";
const WATCHED_COOKIES = new Set([
  "OSID",
  "__Secure-1PSID",
  "__Secure-1PSIDTS",
  "__Secure-1PSIDCC",
  "__Secure-3PSID",
  "__Secure-3PSIDTS",
  "__Secure-3PSIDCC",
  "SAPISID",
  "__Secure-1PAPISID",
]);

const DEFAULT_CONFIG = Object.freeze({
  enabled: false,
  accounts: [0],
});

function isGoogleDomain(rawDomain) {
  if (typeof rawDomain !== "string") return false;
  const cleaned = rawDomain.trim().replace(/^\.+/, "").toLowerCase();
  return cleaned === "google.com" || cleaned.endsWith(".google.com");
}

export function pickGoogleCookies(list) {
  if (!Array.isArray(list)) return [];
  const out = [];
  for (const item of list) {
    if (!item || typeof item !== "object") continue;
    const name = typeof item.name === "string" ? item.name.trim() : "";
    const value = typeof item.value === "string" ? item.value : "";
    const domain = typeof item.domain === "string" ? item.domain.trim() : "";
    if (!name || !isGoogleDomain(domain)) continue;
    out.push({
      name,
      value,
      domain,
      path: typeof item.path === "string" && item.path ? item.path : "/",
    });
  }
  return out;
}

export function hasPrimarySession(cookies) {
  if (!Array.isArray(cookies)) return false;
  return cookies.some(
    (c) => c && c.name === "__Secure-1PSID" && typeof c.value === "string" && c.value.length > 0
  );
}

export function shouldResyncOn(changeInfo) {
  if (!changeInfo || changeInfo.removed) return false;
  const cookie = changeInfo.cookie;
  if (!cookie || typeof cookie.name !== "string") return false;
  if (!WATCHED_COOKIES.has(cookie.name)) return false;
  return isGoogleDomain(cookie.domain);
}

function normalizeAccounts(rawAccounts) {
  if (!Array.isArray(rawAccounts)) return [0];
  const seen = new Set();
  const out = [];
  for (const item of rawAccounts) {
    const num = Number(item);
    if (!Number.isInteger(num) || num < 0 || num > 99) continue;
    if (seen.has(num)) continue;
    seen.add(num);
    out.push(num);
  }
  return out.length > 0 ? out : [0];
}

function normalizeConfig(raw) {
  return {
    enabled: Boolean(raw?.enabled),
    accounts: normalizeAccounts(raw?.accounts),
  };
}

function sanitizeMessage(err) {
  const raw = typeof err === "string" ? err : err?.message ?? String(err ?? "同步失败");
  // 防御性清洗，避免异常消息意外带入长串凭证片段
  return String(raw).slice(0, 240);
}

function invokeAsync(target, method, ...args) {
  const fn = target?.[method];
  if (typeof fn !== "function") return Promise.resolve(undefined);
  return new Promise((resolve, reject) => {
    let settled = false;
    const finish = (val) => {
      if (settled) return;
      settled = true;
      const lastErr = globalThis.chrome?.runtime?.lastError;
      if (lastErr) reject(new Error(lastErr.message || String(lastErr)));
      else resolve(val);
    };
    try {
      const ret = globalThis.browser ? fn.apply(target, args) : fn.apply(target, [...args, finish]);
      if (ret && typeof ret.then === "function") {
        ret.then(
          (val) => {
            if (!settled) {
              settled = true;
              resolve(val);
            }
          },
          (err) => {
            if (!settled) {
              settled = true;
              reject(err);
            }
          }
        );
      }
    } catch (err) {
      if (!settled) {
        settled = true;
        reject(err);
      }
    }
  });
}

function normalizeStatus(rawStatus, cfg) {
  const base = rawStatus && typeof rawStatus === "object" ? rawStatus : {};
  return {
    enabled: cfg.enabled,
    accounts: [...cfg.accounts],
    syncing: Boolean(base.syncing),
    ok: typeof base.ok === "boolean" ? base.ok : null,
    lastSyncAt: Number.isFinite(base.lastSyncAt) ? base.lastSyncAt : null,
    reason: typeof base.reason === "string" ? base.reason : null,
    error: typeof base.error === "string" && base.error ? base.error : null,
    warning: typeof base.warning === "string" && base.warning ? base.warning : null,
    items: Array.isArray(base.items)
      ? base.items.map((it) => ({
          authuser: Number(it?.authuser) || 0,
          label: String(it?.label ?? ""),
          ok: Boolean(it?.ok),
          action: String(it?.action ?? ""),
          message: String(it?.message ?? ""),
        }))
      : [],
  };
}

export function initSessionSync(ext, deps = {}) {
  const syncSession = deps.syncSession ?? syncWebQuotaSession;
  let inFlight = null;

  async function readConfig() {
    const area = ext?.storage?.local;
    if (!area) return { ...DEFAULT_CONFIG, accounts: [...DEFAULT_CONFIG.accounts] };
    try {
      const res = await invokeAsync(area, "get", [CONFIG_KEY]);
      return normalizeConfig(res?.[CONFIG_KEY]);
    } catch {
      return { ...DEFAULT_CONFIG, accounts: [...DEFAULT_CONFIG.accounts] };
    }
  }

  async function writeConfig(cfg) {
    const area = ext?.storage?.local;
    if (!area) return;
    await invokeAsync(area, "set", { [CONFIG_KEY]: { enabled: cfg.enabled, accounts: [...cfg.accounts] } });
  }

  async function readRawStatus() {
    const area = ext?.storage?.local;
    if (!area) return null;
    try {
      const res = await invokeAsync(area, "get", [STATUS_KEY]);
      return res?.[STATUS_KEY] ?? null;
    } catch {
      return null;
    }
  }

  async function writeStatus(status) {
    const area = ext?.storage?.local;
    if (!area) return;
    // 只持久化状态摘要与账号序号，绝不写入任何 cookie 值
    const safeStatus = {
      ok: status.ok,
      lastSyncAt: status.lastSyncAt,
      reason: status.reason,
      error: status.error,
      warning: status.warning,
      items: status.items,
    };
    await invokeAsync(area, "set", { [STATUS_KEY]: safeStatus });
  }

  async function applyAlarms(cfg) {
    const alarmsApi = ext?.alarms;
    if (!alarmsApi) return;
    try {
      await invokeAsync(alarmsApi, "clear", ALARM_PERIODIC);
      await invokeAsync(alarmsApi, "clear", ALARM_SOON);
    } catch {}
    if (cfg.enabled && typeof alarmsApi.create === "function") {
      alarmsApi.create(ALARM_PERIODIC, {
        delayInMinutes: 0.5,
        periodInMinutes: PERIODIC_MINUTES,
      });
    }
  }

  async function getState() {
    const cfg = await readConfig();
    const rawStatus = await readRawStatus();
    const state = normalizeStatus(rawStatus, cfg);
    state.syncing = Boolean(inFlight);
    return state;
  }

  async function syncNow(reason = "manual") {
    if (inFlight) return inFlight;
    inFlight = (async () => {
      const cfg = await readConfig();
      const startedAt = Date.now();
      const result = normalizeStatus(null, cfg);
      result.lastSyncAt = startedAt;
      result.reason = String(reason || "manual");
      result.syncing = false;

      if (!cfg.enabled && reason !== "manual") {
        return getState();
      }

      try {
        if (!ext?.cookies?.getAll) {
          throw new Error("当前浏览器环境未授予 cookies 权限。");
        }
        const rawList = await invokeAsync(ext.cookies, "getAll", { url: GEMINI_URL });
        const cookies = pickGoogleCookies(rawList);
        if (!hasPrimarySession(cookies)) {
          throw new Error("浏览器里没有谷歌登录状态，请先登录 gemini.google.com");
        }
        const missingOsid = !cookies.some((c) => c.name === "OSID" && typeof c.value === "string" && c.value.length > 0);
        const items = [];
        for (const authuser of cfg.accounts) {
          const label = authuser === 0 ? "默认账号" : `账号 ${authuser}`;
          try {
            const resp = await syncSession({ authuser, label, cookies });
            const ok = resp?.ok !== false;
            items.push({
              authuser,
              label,
              ok,
              action: String(resp?.action ?? (ok ? "synced" : "failed")),
              message: String(resp?.message ?? (ok ? "已同步" : "同步失败")),
            });
          } catch (err) {
            items.push({
              authuser,
              label,
              ok: false,
              action: "error",
              message: sanitizeMessage(err),
            });
          }
        }
        result.items = items;
        result.ok = items.length > 0 && items.every((it) => it.ok);
        if (!result.ok) {
          const firstErr = items.find((it) => !it.ok)?.message;
          result.error = firstErr || "同步到本机智枢失败";
        }
        if (missingOsid) {
          result.warning = "缺少 OSID，请先在浏览器打开一次 gemini.google.com";
        }
      } catch (err) {
        result.ok = false;
        result.error = sanitizeMessage(err);
      }

      await writeStatus(result);
      return result;
    })();

    try {
      return await inFlight;
    } finally {
      inFlight = null;
    }
  }

  async function setConfig(patch = {}) {
    const prev = await readConfig();
    const next = normalizeConfig({
      enabled: Object.prototype.hasOwnProperty.call(patch, "enabled") ? patch.enabled : prev.enabled,
      accounts: Object.prototype.hasOwnProperty.call(patch, "accounts") ? patch.accounts : prev.accounts,
    });
    await writeConfig(next);
    await applyAlarms(next);
    return getState();
  }

  const reschedule = async () => {
    const cfg = await readConfig();
    await applyAlarms(cfg);
  };

  ext?.runtime?.onInstalled?.addListener?.(() => {
    reschedule().catch(() => {});
  });
  ext?.runtime?.onStartup?.addListener?.(() => {
    reschedule().catch(() => {});
  });
  ext?.alarms?.onAlarm?.addListener?.((alarm) => {
    if (!alarm) return;
    if (alarm.name === ALARM_PERIODIC || alarm.name === ALARM_SOON) {
      readConfig()
        .then((cfg) => {
          if (!cfg.enabled) return null;
          return syncNow(alarm.name === ALARM_SOON ? "cookie" : "periodic");
        })
        .catch(() => {});
    }
  });
  ext?.cookies?.onChanged?.addListener?.((changeInfo) => {
    if (!shouldResyncOn(changeInfo)) return;
    readConfig()
      .then((cfg) => {
        if (!cfg.enabled) return;
        ext?.alarms?.create?.(ALARM_SOON, { delayInMinutes: DEBOUNCE_MINUTES });
      })
      .catch(() => {});
  });

  // Service worker 唤醒时确保闹钟与持久化配置保持一致
  reschedule().catch(() => {});

  return {
    getState,
    setConfig,
    syncNow,
  };
}

export async function triggerManualSync(controller) {
  if (!controller || typeof controller.syncNow !== "function") {
    throw new Error("session sync controller unavailable");
  }
  return controller.syncNow("manual");
}
