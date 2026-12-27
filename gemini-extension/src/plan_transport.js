// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 网页套餐同步传输层：活动页检查、权限核验/撤权清理、双向撤销对账与推送协调

import {
  ackPlanRevocation,
  getDashboard,
  pushPlanQuota,
  sanitizeConsoleUrl,
  sanitizePlanPushPayload,
} from "./api.js";
import { executeCollectorInTab, previewPlanQuotaFromTab } from "./plan_collector.js";
import {
  formatPlanSyncSummary,
  invokeExtAsync,
  isSharedRequiredHostOrigin,
  parseSafeOrigin,
  sanitizeSafeErrorText,
} from "./plan_radar.js";

/**
 * @typedef {import("./plan_radar.js").PlanSyncPushPayload} PlanSyncPushPayload
 * @typedef {import("./plan_radar.js").PlanSyncResult} PlanSyncResult
 */

/**
 * 查询当前活动标签页的基础脱敏信息，供侧栏「自动同步此站」申请单站权限前调用。
 * @param {Record<string, unknown>} [customExt]
 * @returns {Promise<{ tabId: number, origin: string, consoleUrl: string, host: string, title: string, originPattern: string, isHttps: boolean }>}
 */
export async function inspectActiveTabForBinding(customExt) {
  const ext = /** @type {Record<string, unknown>} */ (customExt ?? globalThis.browser ?? globalThis.chrome);
  if (!ext?.tabs?.query) {
    throw new Error("当前环境无法查询浏览器标签页（缺少 tabs 接口）");
  }
  const tabs = await invokeExtAsync(ext.tabs, "query", { active: true, currentWindow: true });
  const activeTab = Array.isArray(tabs) ? tabs[0] : null;
  if (!activeTab || activeTab.id === undefined || activeTab.id === null) {
    throw new Error("未找到当前活动标签页，请先打开目标控制台页面");
  }
  const tabUrl = typeof activeTab.url === "string" ? activeTab.url.trim() : "";
  if (!tabUrl) {
    throw new Error("未获取到当前标签页权限或网址，请先切到目标控制台标签页，再重新点击工具栏「智枢」图标后操作。");
  }
  const safeConsoleUrl = sanitizeConsoleUrl(tabUrl);
  if (!safeConsoleUrl) {
    throw new Error("仅支持绑定 https:// 或本机回环控制台站点（不支持浏览器内置页或非安全链接）");
  }
  const parsed = new URL(safeConsoleUrl);
  return {
    tabId: Number(activeTab.id),
    origin: parsed.origin,
    consoleUrl: safeConsoleUrl,
    host: parsed.hostname.toLowerCase(),
    title: String(activeTab.title ?? ""),
    originPattern: `${parsed.origin}/*`,
    isHttps: parsed.protocol === "https:",
  };
}

/**
 * 对指定标签页执行一次静默采集、脱敏校验与 `plan_sync.push` 推送。
 * @param {{ ext: Record<string, unknown>, tabId: number, tabUrl: string, tabTitle?: string, pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, nowMs?: number, bindingId?: string, seq?: number, explicitBind?: boolean }} params
 * @returns {Promise<PlanSyncResult>}
 */
export async function syncPlanQuotaFromTab(params) {
  const pushFn = params.pushPlanQuota ?? pushPlanQuota;
  const preview = await previewPlanQuotaFromTab(params);
  const pushPayload = sanitizePlanPushPayload({
    ...preview.payload,
    ...(params.bindingId ? { binding_id: params.bindingId } : {}),
    ...(Number.isInteger(params.seq) && params.seq >= 0 ? { seq: params.seq } : {}),
    ...(typeof params.explicitBind === "boolean" ? { explicit_bind: params.explicitBind } : {}),
  });
  const pushResp = await pushFn(pushPayload);

  return {
    ok: true,
    provider_id: preview.provider_id,
    binding_id:
      typeof pushResp?.binding_id === "string" && pushResp.binding_id.trim()
        ? pushResp.binding_id.trim()
        : (pushPayload.binding_id ?? null),
    label: preview.label,
    plan_label: preview.plan_label,
    windows: preview.windows,
    native_balance: preview.native_balance,
    native_currency: preview.native_currency,
    console_url: preview.console_url,
    adapter_hint: preview.adapter_hint,
    origin: preview.origin,
    updated_at_ms: Number(pushResp?.updated_at_ms) || preview.collected_at_ms,
    summary: preview.summary,
  };
}

/**
 * 采集当前活动标签页的套餐额度，脱敏校验后通过 `plan_sync.push` 推送至本机智枢。
 * @param {{ ext?: Record<string, unknown>, pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, nowMs?: number }} [deps={}]
 * @returns {Promise<PlanSyncResult>}
 */
export async function syncActiveTabPlanQuota(deps = {}) {
  const ext = /** @type {Record<string, unknown>} */ (deps.ext ?? globalThis.browser ?? globalThis.chrome);

  if (!ext?.tabs?.query) {
    throw new Error("当前环境无法查询浏览器标签页（缺少 tabs 接口）");
  }

  const tabs = await invokeExtAsync(ext.tabs, "query", { active: true, currentWindow: true });
  const activeTab = Array.isArray(tabs) ? tabs[0] : null;
  if (!activeTab || activeTab.id === undefined || activeTab.id === null) {
    throw new Error("未找到当前活动标签页，请先打开目标控制台页面");
  }

  const tabUrl = typeof activeTab.url === "string" ? activeTab.url.trim() : "";
  if (!tabUrl) {
    throw new Error("未获取到当前标签页权限或网址，请先切到目标控制台标签页，再重新点击工具栏「智枢」图标后同步。");
  }

  return syncPlanQuotaFromTab({
    ext,
    tabId: activeTab.id,
    tabUrl,
    tabTitle: String(activeTab.title ?? ""),
    pushPlanQuota: deps.pushPlanQuota,
    executeCollector: deps.executeCollector,
    nowMs: deps.nowMs,
  });
}

/**
 * 创建与单个 `plan_binding_store` 协同工作的推送与撤销对账传输协调器。
 * @param {{ ext: Record<string, unknown>, store: Record<string, Function>, throttle: Record<string, Function>, deps?: Record<string, unknown>, readBoundSites: () => Promise<Array<Record<string, unknown>>>, nowFn: () => number }} params
 */
export function createPlanTransport({ ext, store, throttle, deps = {}, readBoundSites, nowFn }) {
  const hasNativeTransport = () =>
    Boolean(globalThis.browser?.runtime?.sendNativeMessage || globalThis.chrome?.runtime?.sendNativeMessage);
  const pushFn = deps.pushPlanQuota ?? pushPlanQuota;
  const getDashboardFn = deps.getDashboard ?? (hasNativeTransport() ? getDashboard : null);
  const ackRevokeFn = deps.ackPlanRevocation ?? (hasNativeTransport() ? ackPlanRevocation : null);
  const execFn = deps.executeCollector ?? executeCollectorInTab;
  const pending = new Map();

  async function hasOriginPermission(origin) {
    const perms = ext?.permissions;
    if (!perms?.contains) return false;
    try {
      return Boolean(await invokeExtAsync(perms, "contains", { origins: [`${origin}/*`] }));
    } catch {
      return false;
    }
  }

  async function cleanupPermissionAfterRevocation(origin, activeOrigins = new Set()) {
    if (!origin) return "unknown";
    if (activeOrigins.has(origin) || isSharedRequiredHostOrigin(origin)) {
      return "shared";
    }
    const grantedBefore = await hasOriginPermission(origin);
    if (!grantedBefore) {
      return "removed";
    }
    if (typeof ext?.permissions?.remove !== "function") {
      return "retained";
    }
    let apiRemoved = false;
    try {
      apiRemoved = Boolean(await invokeExtAsync(ext.permissions, "remove", { origins: [`${origin}/*`] }));
    } catch {
      apiRemoved = false;
    }
    const stillGranted = await hasOriginPermission(origin);
    if (!stillGranted) {
      return "removed";
    }
    return apiRemoved ? "remove_failed" : "retained";
  }

  async function sendRevocationAckSafe(ack) {
    if (typeof ackRevokeFn !== "function") return false;
    try {
      await ackRevokeFn(ack);
      return true;
    } catch {
      return false;
    }
  }

  async function reconcileRevocations(dashboardOverride = null) {
    let dash = dashboardOverride;
    if (!dash) {
      if (typeof getDashboardFn !== "function") {
        return { supported: false, processed: 0, acknowledged: 0, stoppedOrigins: [] };
      }
      try {
        dash = await getDashboardFn();
      } catch {
        return { supported: false, offline: true, processed: 0, acknowledged: 0, stoppedOrigins: [] };
      }
    }
    if (!dash?.capabilities?.plan_sync_v2) {
      return { supported: false, processed: 0, acknowledged: 0, stoppedOrigins: [] };
    }
    const revocations = Array.isArray(dash.plan_revocations) ? dash.plan_revocations : [];
    if (revocations.length === 0) {
      return { supported: true, processed: 0, acknowledged: 0, stoppedOrigins: [] };
    }

    let processed = 0;
    let acknowledged = 0;
    const stoppedOrigins = [];
    let latestSites = null;

    for (const rev of revocations) {
      if (!rev || typeof rev !== "object") continue;
      const bindingId = typeof rev.binding_id === "string" ? rev.binding_id.trim() : "";
      const providerId = typeof rev.provider_id === "string" ? rev.provider_id.trim().toLowerCase() : "";
      const origin = rev.origin ? parseSafeOrigin(rev.origin) : null;
      const revVer = Number(rev.revocation_version);
      if (!Number.isInteger(revVer) || revVer < 0) continue;
      if (!bindingId && !providerId && !origin) continue;

      const matcher = (site) => {
        if (bindingId) {
          if (site.bindingId) return site.bindingId === bindingId;
          // Legacy local binding without bindingId: match by exact origin or providerId
          if (origin) return site.origin === origin;
          if (providerId) return site.id === providerId;
          return false;
        }
        if (origin) return site.origin === origin;
        if (providerId) return site.id === providerId;
        return false;
      };

      let revokeRes;
      try {
        revokeRes = await store.revokeMatches(matcher);
      } catch {
        // Storage corrupted or I/O error: do NOT overwrite storage or falsely claim stopped=true
        continue;
      }

      latestSites = revokeRes.sites;
      for (const removedSite of revokeRes.removed) {
        throttle.reset(removedSite.origin);
        stoppedOrigins.push(removedSite.origin);
      }

      const activeOrigins = new Set(revokeRes.sites.map((s) => s.origin));
      const targetOrigin = origin || revokeRes.removed[0]?.origin || "";
      const permissionState = await cleanupPermissionAfterRevocation(targetOrigin, activeOrigins);
      processed += 1;

      const acked = await sendRevocationAckSafe({
        ...(bindingId ? { binding_id: bindingId } : {}),
        ...(providerId ? { provider_id: providerId } : {}),
        ...(targetOrigin ? { origin: targetOrigin } : {}),
        revocation_version: revVer,
        stopped: true,
        permission_state: permissionState,
      });
      if (acked) acknowledged += 1;
    }

    return {
      supported: true,
      processed,
      acknowledged,
      stoppedOrigins,
      ...(latestSites ? { sites: latestSites } : {}),
    };
  }

  async function findOpenTabForOrigin(origin, preferredTabId = null) {
    if (!ext?.tabs?.query) return null;
    try {
      const matchedTabs = await invokeExtAsync(ext.tabs, "query", { url: `${origin}/*` });
      const list = Array.isArray(matchedTabs) ? matchedTabs.filter((t) => t && t.id !== undefined && t.id !== null) : [];
      if (list.length === 0) return null;
      if (preferredTabId !== null && preferredTabId !== undefined) {
        const hit = list.find((t) => t.id === preferredTabId);
        if (hit) return hit;
      }
      return list.find((t) => t.active) ?? list[0];
    } catch {
      return null;
    }
  }

  async function handlePushRevoked(site, ticket, err) {
    if (!store.isCurrent(site, ticket)) {
      return { ok: false, skipped: true, reason: "unbound_during_sync", sites: await readBoundSites() };
    }
    let revokeRes;
    try {
      revokeRes = await store.revokeMatches(
        (s) => s.origin === site.origin && (!site.bindingId || !s.bindingId || s.bindingId === site.bindingId)
      );
    } catch {
      return { ok: false, skipped: true, reason: "binding_revoked" };
    }
    for (const removedSite of revokeRes.removed) {
      throttle.reset(removedSite.origin);
    }
    const activeOrigins = new Set(revokeRes.sites.map((s) => s.origin));
    const permissionState = await cleanupPermissionAfterRevocation(site.origin, activeOrigins);
    const revVer =
      Number.isInteger(err?.revocation_version) && err.revocation_version >= 0
        ? err.revocation_version
        : 0;
    const effectiveBindingId = err?.binding_id || site.bindingId || "";
    await sendRevocationAckSafe({
      ...(effectiveBindingId ? { binding_id: effectiveBindingId } : {}),
      provider_id: site.id,
      origin: site.origin,
      revocation_version: revVer,
      stopped: true,
      permission_state: permissionState,
    });
    return {
      ok: false,
      skipped: true,
      reason: "binding_revoked",
      permissionState,
      sites: revokeRes.sites,
      schedulePending: revokeRes.schedulePending,
    };
  }

  /**
   * 对已落盘绑定站点推送预先只读采集好的脱敏载荷（用于首次绑定“先预览 -> 再落盘 -> 再推送”）。
   * @param {string} originOrId
   * @param {Record<string, unknown>} rawPayload
   * @param {{ explicitBind?: boolean }} [options={}]
   */
  async function pushBoundSitePayload(originOrId, rawPayload, options = {}) {
    const explicitBind = options.explicitBind !== false;
    const targetOrigin = parseSafeOrigin(originOrId);
    const { sites, site, ticket } = await store.open(
      (s) => s.origin === originOrId || s.origin === targetOrigin || s.id === originOrId
    );
    if (!site) return { ok: false, skipped: true, reason: "not_bound", sites };
    const current = () => store.isCurrent(site, ticket);
    const stale = (latest) => ({ ok: false, skipped: true, reason: "unbound_during_sync", sites: latest });

    const permitted = await hasOriginPermission(site.origin);
    if (!permitted) {
      const state = await store.update(site, ticket, {
        lastError: "无法确认站点权限，请检查浏览器授权",
      });
      if (state.stale) return stale(state.sites);
      return { ...state, ok: false, skipped: true, reason: "permission_revoked" };
    }
    if (!current()) return stale(await readBoundSites());

    const nextSeq = (site.syncSeq || 0) + 1;
    const sanitized = sanitizePlanPushPayload({
      ...rawPayload,
      ...(!explicitBind && site.bindingId ? { binding_id: site.bindingId } : {}),
      seq: nextSeq,
      explicit_bind: explicitBind,
    });
    if (sanitized.console_url && parseSafeOrigin(sanitized.console_url) !== site.origin) {
      throw new Error("站点已变化，请重新确认");
    }

    let pushResp;
    try {
      if (!current() || !(await hasOriginPermission(site.origin)) || !current()) {
        throw new Error("站点未绑定或授权已变更");
      }
      pushResp = await pushFn(sanitized);
    } catch (err) {
      if (err?.code === "binding_revoked" && !explicitBind) {
        return handlePushRevoked(site, ticket, err);
      }
      const error = sanitizeSafeErrorText(err);
      const state = await store.update(site, ticket, { lastError: error });
      if (state.stale) return stale(state.sites);
      return { ...state, ok: false, skipped: false, error };
    }

    const updatedAtMs = Number(pushResp?.updated_at_ms) || nowFn();
    const summary = formatPlanSyncSummary(sanitized);
    const nextBindingId =
      typeof pushResp?.binding_id === "string" && pushResp.binding_id.trim()
        ? pushResp.binding_id.trim()
        : (site.bindingId || "");
    const state = await store.update(site, ticket, {
      id: sanitized.provider_id,
      label: sanitized.label || site.label,
      consoleUrl: sanitized.console_url || site.consoleUrl,
      ...(nextBindingId ? { bindingId: nextBindingId } : {}),
      syncSeq: nextSeq,
      lastSyncedAt: updatedAtMs,
      lastSummary: summary,
      lastError: "",
    });
    if (state.stale) return stale(state.sites);
    throttle.mark(site.origin, nowFn());
    return {
      ...state,
      ok: true,
      skipped: false,
      binding_id: nextBindingId || null,
      updated_at_ms: updatedAtMs,
      summary,
    };
  }

  async function syncBoundSiteByOrigin(originOrId, options = {}) {
    const { reason = "manual", tabId = null, force = false } = options;
    const targetOrigin = parseSafeOrigin(originOrId);
    const { sites, site, ticket } = await store.open(
      (s) => s.origin === originOrId || s.origin === targetOrigin || s.id === originOrId
    );
    if (!site) return { ok: false, skipped: true, reason: "not_bound", sites };
    if (pending.has(ticket)) return pending.get(ticket);
    const current = () => store.isCurrent(site, ticket);
    const stale = (latest) => ({ ok: false, skipped: true, reason: "unbound_during_sync", sites: latest });

    if (!force && !throttle.tryAcquire(site.origin, nowFn())) {
      return { ok: true, skipped: true, reason: "throttled", site, sites };
    }

    const task = (async () => {
      if (force) {
        throttle.mark(site.origin, nowFn());
      }

      const permitted = await hasOriginPermission(site.origin);
      if (!permitted) {
        const state = await store.update(site, ticket, {
          lastError: "无法确认站点权限，请检查浏览器授权",
        });
        if (state.stale) return stale(state.sites);
        return { ...state, ok: false, skipped: true, reason: "permission_revoked" };
      }
      if (!current()) return stale(await readBoundSites());
      const openTab = await findOpenTabForOrigin(site.origin, tabId);
      if (!openTab) {
        // 无已打开的控制台标签页时静默跳过，绝不弹窗、绝不新建标签页、绝不覆写既有摘要
        return { ok: true, skipped: true, reason: "no_open_tab", site, sites };
      }

      if (!current()) return stale(await readBoundSites());
      if (!openTab.url || parseSafeOrigin(openTab.url) !== site.origin) {
        return { ok: false, skipped: true, reason: "tab_changed", sites: await readBoundSites() };
      }
      const nextSeq = (site.syncSeq || 0) + 1;
      let result;
      try {
        result = await syncPlanQuotaFromTab({
          ext,
          tabId: openTab.id,
          tabUrl: openTab.url,
          tabTitle: String(openTab.title ?? site.label),
          bindingId: site.bindingId || undefined,
          seq: nextSeq,
          pushPlanQuota: async (payload) => {
            if (!current() || !(await hasOriginPermission(site.origin)) || !current()) {
              throw new Error("站点未绑定或授权已变更");
            }
            if (payload.console_url && parseSafeOrigin(payload.console_url) !== site.origin) {
              throw new Error("站点已变化，请重新确认");
            }
            return pushFn(payload);
          },
          executeCollector: execFn,
          nowMs: nowFn(),
        });
      } catch (err) {
        if (err?.code === "binding_revoked") {
          return handlePushRevoked(site, ticket, err);
        }
        const error = sanitizeSafeErrorText(err);
        const state = await store.update(site, ticket, { lastError: error });
        if (state.stale) return stale(state.sites);
        return { ...state, ok: false, skipped: false, reason, error };
      }
      const nextBindingId = result.binding_id || site.bindingId || "";
      const state = await store.update(site, ticket, {
        id: result.provider_id,
        label: result.label || site.label,
        consoleUrl: result.console_url || site.consoleUrl,
        adapterHint: result.adapter_hint || site.adapterHint,
        ...(nextBindingId ? { bindingId: nextBindingId } : {}),
        syncSeq: nextSeq,
        lastSyncedAt: result.updated_at_ms,
        lastSummary: result.summary,
        lastError: "",
      });
      if (state.stale) return stale(state.sites);
      return { ...state, ok: true, skipped: false, reason, result };
    })();

    pending.set(ticket, task);
    try {
      return await task;
    } finally {
      pending.delete(ticket);
    }
  }

  async function syncAllBoundSites(reason = "periodic") {
    await reconcileRevocations().catch(() => null);
    const sites = await readBoundSites();
    const results = [];
    for (const site of sites) {
      const res = await syncBoundSiteByOrigin(site.origin, {
        reason,
        force: reason === "manual",
      });
      results.push({ origin: site.origin, ok: res.ok, skipped: Boolean(res.skipped), reason: res.reason });
    }
    const latest = await readBoundSites();
    return { ok: true, reason, results, sites: latest };
  }

  return {
    pushBoundSitePayload,
    reconcileRevocations,
    syncBoundSiteByOrigin,
    syncAllBoundSites,
  };
}
