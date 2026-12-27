// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 网页套餐额度自动识别雷达与单站绑定无感同步桥（调度门面）
// 安全边界：
// 1. 零第三方依赖、零 Cookie/Token/Header 落盘或打印；
// 2. 仅在已打开的控制台页面登录态上下文内执行只读探测；
// 3. 所有推送载荷经 api.js 单一清洗真源 sanitizePlanPushPayload 校验脱敏。

import { sanitizeConsoleUrl, sanitizePlanPushPayload } from "./api.js";
import { createPlanBindingStore } from "./plan_binding_store.js";
import {
  collectConsoleQuotaInPage,
  previewPlanQuotaFromTab,
  resolveCollectedPlanPayload,
} from "./plan_collector.js";
import {
  parseNewApiSnapshot,
  parseOpenDesignSnapshot,
  parseSiliconFlowSnapshot,
  parseSub2ApiSnapshot,
} from "./plan_parsers.js";
import {
  BOUND_PLAN_SITES_KEY,
  MAX_BOUND_PLAN_SITES,
  PLAN_SYNC_ALARM_NAME,
  PLAN_SYNC_PERIOD_MINUTES,
  PLAN_TAB_THROTTLE_MS,
  buildProviderSlug,
  createThrottleGate,
  extractGenericConsoleQuotaFromText,
  formatPlanSyncSummary,
  invokeExtAsync,
  parseSafeOrigin,
  sanitizeSafeErrorText,
} from "./plan_radar.js";
import {
  createPlanTransport,
  inspectActiveTabForBinding,
  syncActiveTabPlanQuota,
  syncPlanQuotaFromTab,
} from "./plan_transport.js";

export {
  BOUND_PLAN_SITES_KEY,
  MAX_BOUND_PLAN_SITES,
  PLAN_SYNC_ALARM_NAME,
  PLAN_SYNC_PERIOD_MINUTES,
  PLAN_TAB_THROTTLE_MS,
  collectConsoleQuotaInPage,
  createThrottleGate,
  extractGenericConsoleQuotaFromText,
  formatPlanSyncSummary,
  inspectActiveTabForBinding,
  parseNewApiSnapshot,
  parseOpenDesignSnapshot,
  parseSiliconFlowSnapshot,
  parseSub2ApiSnapshot,
  previewPlanQuotaFromTab,
  resolveCollectedPlanPayload,
  sanitizeConsoleUrl,
  sanitizePlanPushPayload,
  syncActiveTabPlanQuota,
  syncPlanQuotaFromTab,
};

/**
 * @typedef {import("./plan_radar.js").PlanQuotaWindow} PlanQuotaWindow
 * @typedef {import("./plan_radar.js").PlanSyncPushPayload} PlanSyncPushPayload
 * @typedef {import("./plan_radar.js").PlanSyncResult} PlanSyncResult
 * @typedef {import("./plan_radar.js").BoundPlanSite} BoundPlanSite
 */

/**
 * 校验并脱敏单条已绑定自动同步站点记录（仅保留白名单脱敏字段，严禁存入任何 Cookie/Token/Header）。
 * @param {unknown} raw
 * @returns {BoundPlanSite | null}
 */
export function sanitizeBoundPlanSite(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = /** @type {Record<string, unknown>} */ (raw);

  const safeConsoleUrl = sanitizeConsoleUrl(obj.consoleUrl) || sanitizeConsoleUrl(obj.origin);
  if (!safeConsoleUrl) return null;

  let origin;
  let host;
  try {
    const parsed = new URL(safeConsoleUrl);
    origin = parsed.origin;
    host = parsed.hostname.toLowerCase();
  } catch {
    return null;
  }

  const rawId = typeof obj.id === "string" ? obj.id.trim().toLowerCase() : "";
  const id = /^webplan-[a-z0-9_-]{1,40}$/.test(rawId) ? rawId : buildProviderSlug(host);
  const rawLabel = typeof obj.label === "string" ? obj.label.trim() : "";
  const label = (rawLabel || host).slice(0, 80);

  const allowedHints = new Set(["opendesign", "newapi", "sub2api", "siliconflow", "bailian", "ark", "generic"]);
  const rawHint = typeof obj.adapterHint === "string" ? obj.adapterHint.trim().toLowerCase() : "";
  const adapterHint = allowedHints.has(rawHint) ? rawHint : "generic";

  const lastSyncedAt =
    typeof obj.lastSyncedAt === "number" && Number.isFinite(obj.lastSyncedAt) && obj.lastSyncedAt > 0
      ? Math.floor(obj.lastSyncedAt)
      : null;
  const lastSummary = typeof obj.lastSummary === "string" ? obj.lastSummary.trim().slice(0, 160) : "";
  const lastError = typeof obj.lastError === "string" ? sanitizeSafeErrorText(obj.lastError) : "";

  const rawBindingId =
    typeof obj.bindingId === "string"
      ? obj.bindingId.trim()
      : typeof obj.binding_id === "string"
        ? obj.binding_id.trim()
        : "";
  const bindingId = /^[a-zA-Z0-9_-]{1,64}$/.test(rawBindingId) ? rawBindingId : "";

  const rawSeq = obj.syncSeq ?? obj.seq;
  const parsedSeq =
    rawSeq !== undefined && rawSeq !== null && rawSeq !== "" ? Number(rawSeq) : NaN;
  const syncSeq =
    Number.isInteger(parsedSeq) && parsedSeq > 0 && parsedSeq <= Number.MAX_SAFE_INTEGER
      ? parsedSeq
      : 0;

  return {
    id,
    origin,
    consoleUrl: safeConsoleUrl,
    label,
    adapterHint,
    lastSyncedAt,
    lastSummary,
    lastError,
    ...(bindingId ? { bindingId } : {}),
    ...(syncSeq > 0 ? { syncSeq } : {}),
  };
}

/**
 * 规范化绑定站点数组（按 origin 去重并截断至 maxSites）。
 * @param {unknown} rawList
 * @param {number} [maxSites=MAX_BOUND_PLAN_SITES]
 * @returns {BoundPlanSite[]}
 */
export function normalizeBoundPlanSites(rawList, maxSites = MAX_BOUND_PLAN_SITES) {
  if (!Array.isArray(rawList)) return [];
  /** @type {BoundPlanSite[]} */
  const out = [];
  const seenOrigins = new Set();
  for (const item of rawList) {
    const clean = sanitizeBoundPlanSite(item);
    if (!clean || seenOrigins.has(clean.origin)) continue;
    seenOrigins.add(clean.origin);
    out.push(clean);
    if (out.length >= maxSites) break;
  }
  return out;
}

/**
 * 新增或更新一条单站自动同步绑定记录：按 origin 去重，超上限（默认 16）拒绝。
 * @param {BoundPlanSite[]} currentList
 * @param {Record<string, unknown>} candidate
 * @param {number} [maxSites=MAX_BOUND_PLAN_SITES]
 * @returns {BoundPlanSite[]}
 */
export function upsertBoundPlanSite(currentList, candidate, maxSites = MAX_BOUND_PLAN_SITES) {
  const cleanCandidate = sanitizeBoundPlanSite(candidate);
  if (!cleanCandidate) {
    throw new Error("无效的控制台网址，仅支持 https:// 或本机回环站点绑定");
  }
  const normalized = normalizeBoundPlanSites(currentList, maxSites);
  const existingIdx = normalized.findIndex((item) => item.origin === cleanCandidate.origin);
  if (existingIdx >= 0) {
    const prev = normalized[existingIdx];
    const hasBindingIdProp =
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "bindingId") ||
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "binding_id");
    const hasSyncSeqProp =
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "syncSeq") ||
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "seq");
    const nextBindingId = hasBindingIdProp ? cleanCandidate.bindingId : prev.bindingId;
    const nextSyncSeq = hasSyncSeqProp ? cleanCandidate.syncSeq : prev.syncSeq;
    const merged = {
      ...prev,
      ...cleanCandidate,
      lastSyncedAt: cleanCandidate.lastSyncedAt ?? prev.lastSyncedAt,
      lastSummary: cleanCandidate.lastSummary || prev.lastSummary,
      lastError:
        Object.prototype.hasOwnProperty.call(candidate ?? {}, "lastError")
          ? cleanCandidate.lastError
          : prev.lastError,
    };
    if (nextBindingId) {
      merged.bindingId = nextBindingId;
    } else {
      delete merged.bindingId;
    }
    if (nextSyncSeq && nextSyncSeq > 0) {
      merged.syncSeq = nextSyncSeq;
    } else {
      delete merged.syncSeq;
    }
    const next = [...normalized];
    next[existingIdx] = merged;
    return next;
  }
  if (normalized.length >= maxSites) {
    throw new Error(`最多支持绑定 ${maxSites} 个自动同步站点，请先解绑不常用站点后再试`);
  }
  return [...normalized, cleanCandidate];
}

/**
 * 按 origin 或 id 移除一条已绑定自动同步站点。
 * @param {BoundPlanSite[]} currentList
 * @param {string} originOrId
 * @returns {BoundPlanSite[]}
 */
export function removeBoundPlanSite(currentList, originOrId) {
  const target = String(originOrId ?? "").trim();
  const normalized = normalizeBoundPlanSites(currentList);
  if (!target) return normalized;
  const targetOrigin = parseSafeOrigin(target);
  return normalized.filter((item) => item.origin !== target && item.origin !== targetOrigin && item.id !== target);
}

/**
 * 后台无感同步雷达控制器（挂在 background.js）：
 * - 管理 `storage.local.bound_plan_sites`（纯脱敏元数据，上限 16 个）
 * - 注册 5 分钟周期 `alarms` 与 `tabs.onUpdated`（对已绑定站点 30 秒节流防抖）
 * - 仅在已打开对应控制台标签页时静默采集并推送；无打开标签页时优雅跳过，绝不弹窗或抢焦点
 * @param {Record<string, unknown>} ext
 * @param {{ pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, now?: () => number, throttleMs?: number }} [deps={}]
 */
export function initPlanRadarSync(ext, deps = {}) {
  const nowFn = deps.now ?? (() => Date.now());
  const throttle = createThrottleGate(deps.throttleMs ?? PLAN_TAB_THROTTLE_MS);

  async function ensureAlarmForSites(sites) {
    const alarmsApi = ext?.alarms;
    if (!sites.length) {
      if (typeof alarmsApi?.clear !== "function") throw new Error("无法确认同步闹钟状态");
      await invokeExtAsync(alarmsApi, "clear", PLAN_SYNC_ALARM_NAME);
      return;
    }
    // An unknown alarm state must not reset an existing 5-minute timer.
    if (typeof alarmsApi?.get !== "function") throw new Error("无法读取同步闹钟");
    const existing = await invokeExtAsync(alarmsApi, "get", PLAN_SYNC_ALARM_NAME);
    if (existing && Number(existing.periodInMinutes) === PLAN_SYNC_PERIOD_MINUTES) return;
    if (typeof alarmsApi.create !== "function") throw new Error("无法创建同步闹钟");
    await alarmsApi.create(PLAN_SYNC_ALARM_NAME, {
      delayInMinutes: PLAN_SYNC_PERIOD_MINUTES,
      periodInMinutes: PLAN_SYNC_PERIOD_MINUTES,
    });
  }

  const store = createPlanBindingStore({
    normalize: normalizeBoundPlanSites,
    upsert: upsertBoundPlanSite,
    remove: removeBoundPlanSite,
    cleanSite: sanitizeBoundPlanSite,
    alignAlarm: ensureAlarmForSites,
    load: async () => {
      try {
        if (typeof ext?.storage?.local?.get !== "function") throw new Error();
        const res = await invokeExtAsync(ext.storage.local, "get", [BOUND_PLAN_SITES_KEY]);
        if (!res || typeof res !== "object" || Array.isArray(res)) throw new Error();
        return res[BOUND_PLAN_SITES_KEY];
      } catch {
        throw Object.assign(new Error("读取绑定站点失败，未改写原有记录"), { code: "storage_io_error" });
      }
    },
    save: async (sites) => {
      try {
        if (typeof ext?.storage?.local?.set !== "function") throw new Error();
        await invokeExtAsync(ext.storage.local, "set", { [BOUND_PLAN_SITES_KEY]: sites });
      } catch {
        throw Object.assign(new Error("保存绑定站点失败，请重试"), { code: "storage_io_error" });
      }
    },
  });
  const readBoundSites = store.list;
  const transport = createPlanTransport({ ext, store, throttle, deps, readBoundSites, nowFn });

  async function listBoundSites() {
    return readBoundSites();
  }

  async function bindSite(candidate) {
    const result = await store.bind(candidate);
    if (result.site) throttle.mark(result.site.origin, nowFn());
    return result;
  }

  async function unbindSite(originOrId) {
    const result = await store.unbind(originOrId);
    if (result.removed) throttle.reset(result.removed.origin);
    return result;
  }

  async function previewRepair() {
    return store.previewRepair();
  }

  async function applyRepair(options) {
    const result = await store.applyRepair(options);
    throttle.reset();
    return result;
  }

  const reschedule = store.reschedule;

  ext?.runtime?.onInstalled?.addListener?.(() => {
    reschedule().catch(() => {});
    transport.reconcileRevocations().catch(() => {});
  });
  ext?.runtime?.onStartup?.addListener?.(() => {
    reschedule().catch(() => {});
    transport.reconcileRevocations().catch(() => {});
  });
  ext?.alarms?.onAlarm?.addListener?.((alarm) => {
    if (alarm?.name === PLAN_SYNC_ALARM_NAME) {
      transport.syncAllBoundSites("periodic").catch(() => {});
    }
  });
  ext?.tabs?.onUpdated?.addListener?.((tabId, changeInfo, tab) => {
    if (changeInfo?.status !== "complete") return;
    const tabUrl = typeof tab?.url === "string" ? tab.url : "";
    const origin = parseSafeOrigin(tabUrl);
    if (!origin) return;
    readBoundSites()
      .then((sites) => {
        if (!sites.some((s) => s.origin === origin)) return null;
        return transport.syncBoundSiteByOrigin(origin, { reason: "tab_updated", tabId, force: false });
      })
      .catch(() => {});
  });

  // Service worker 唤醒时对齐 5 分钟闹钟状态
  reschedule().catch(() => {});

  return {
    listBoundSites,
    bindSite,
    unbindSite,
    previewRepair,
    applyRepair,
    pushBoundSitePayload: transport.pushBoundSitePayload,
    reconcileRevocations: transport.reconcileRevocations,
    syncBoundSiteByOrigin: transport.syncBoundSiteByOrigin,
    syncAllBoundSites: transport.syncAllBoundSites,
    reschedule,
  };
}
