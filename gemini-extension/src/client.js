// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 前端侧栏通信适配层（兼容 Firefox moz-extension:、Chrome/Edge chrome-extension:）
// - 真实扩展内严格只走 ./api.js 本机通信，绝不静默回退到演示假数据；
// - 仅普通网页本地预览（http/file）动态加载 ./mock_fixtures.js，正式扩展包无需打包假数据。

import * as realApi from "./api.js";
import {
  inspectActiveTabForBinding,
  previewPlanQuotaFromTab,
  removeBoundPlanSite,
  syncActiveTabPlanQuota as syncPlanFromActiveTab,
  syncPlanQuotaFromTab,
  upsertBoundPlanSite,
} from "./plan_sync.js";

const PROTO = globalThis.location?.protocol ?? "";
export const IS_EXTENSION = PROTO === "moz-extension:" || PROTO === "chrome-extension:";
export const IS_DESKTOP = false;
export const IS_LIVE = IS_EXTENSION;

let mockPromise = null;
let mockInstance = null;
let previewScenarios = [];

async function ensureMock() {
  if (mockInstance) return mockInstance;
  if (!mockPromise) {
    mockPromise = import("./mock_fixtures.js").then((mod) => {
      previewScenarios = mod.SCENARIOS ?? [];
      mockInstance = new mod.MockWorkbenchBackend("pending");
      return mockInstance;
    });
  }
  return mockPromise;
}

export async function getPreviewScenarios() {
  if (IS_LIVE) return [];
  await ensureMock();
  return previewScenarios;
}

export function getPreviewScenario() {
  return mockInstance ? mockInstance.scenarioId : "pending";
}

export async function setPreviewScenario(scenarioId) {
  if (IS_LIVE) return;
  const mock = await ensureMock();
  mock.setScenario(scenarioId);
}

function normalizeDashboard(raw) {
  return {
    service: raw?.service ?? { state: "offline" },
    registry: raw?.registry ?? "unavailable",
    capabilities: raw?.capabilities ?? {},
    projects: Array.isArray(raw?.projects) ? raw.projects : [],
    plugins: Array.isArray(raw?.plugins) ? raw.plugins : [],
    enforcement: raw?.enforcement === "active" ? "active" : "not_installed",
    connections: Array.isArray(raw?.connections) ? raw.connections : [],
    policies: Array.isArray(raw?.policies) ? raw.policies : [],
    pendingCount: Number.isFinite(raw?.pendingCount) ? raw.pendingCount : 0,
    activeCalls: Array.isArray(raw?.activeCalls) ? raw.activeCalls : [],
    lastToolCall: raw?.lastToolCall ?? null,
    ownerNotes: Array.isArray(raw?.ownerNotes) ? raw.ownerNotes : [],
    chatSessions: Array.isArray(raw?.chatSessions) ? raw.chatSessions : [],
    plan_revocations: Array.isArray(raw?.plan_revocations) ? raw.plan_revocations : [],
    uiLanguage: raw?.uiLanguage && typeof raw.uiLanguage === "object" ? raw.uiLanguage : null,
    mode: raw?.mode ?? (IS_LIVE ? "local" : "preview"),
  };
}

export async function getDashboard() {
  if (!IS_LIVE) return normalizeDashboard(await (await ensureMock()).getDashboard());
  return normalizeDashboard(await realApi.getDashboard());
}

export async function revealPath(path, projectId = null) {
  return realApi.revealPath(path, projectId);
}

export async function addWorkspace(path, name = "", makeDefault = false) {
  if (!IS_LIVE) return (await ensureMock()).addWorkspace(path, name, makeDefault);
  return realApi.addWorkspace(path, name, makeDefault);
}

export async function removeWorkspace(projectId) {
  if (!IS_LIVE) return (await ensureMock()).removeWorkspace(projectId);
  return realApi.removeWorkspace(projectId);
}

export async function saveProjectPolicy(projectId, policy, revision) {
  if (!IS_LIVE) return (await ensureMock()).saveProjectPolicy(projectId, policy, revision);
  return realApi.saveProjectPolicy(projectId, policy, revision);
}

export async function listApprovals() {
  if (!IS_LIVE) return (await ensureMock()).listApprovals();
  const res = await realApi.listApprovals();
  return { items: Array.isArray(res?.items) ? res.items : [] };
}

export async function decideApproval(id, decision) {
  if (!IS_LIVE) return (await ensureMock()).decideApproval(id, decision);
  return realApi.decideApproval(id, decision);
}

export async function stopCall(id) {
  if (!IS_LIVE) return { ok: true };
  return realApi.stopCall(id);
}

export async function enqueueNote(text, mode = "note", cid = "*", options = {}) {
  if (!IS_LIVE) return (await ensureMock()).enqueueNote(text, mode, cid);
  return realApi.enqueueNote(text, mode, cid, options);
}

export async function cancelNote(id) {
  if (!IS_LIVE) return (await ensureMock()).cancelNote(id);
  return realApi.cancelNote(id);
}

export async function setSessionMode(cid, path, mode) {
  if (!IS_LIVE) return (await ensureMock()).setSessionMode(cid, path, mode);
  return realApi.setSessionMode(cid, path, mode);
}

export async function setLanguage(lang) {
  return {
    uiLanguage: {
      pref: String(lang ?? "auto"),
      effective: lang === "en" ? "en" : lang === "zh-CN" ? "zh-CN" : "en",
      supported: ["en", "zh-CN"],
    },
  };
}

export async function listActivity(cursor = null) {
  if (!IS_LIVE) return (await ensureMock()).listActivity(cursor);
  try {
    const res = await realApi.listActivity(cursor);
    return {
      items: Array.isArray(res?.items) ? res.items : [],
      nextCursor: res?.nextCursor ?? null,
    };
  } catch (err) {
    if (err?.code === "unsupported") {
      return { items: [], nextCursor: null, unsupported: true };
    }
    throw err;
  }
}

export async function getDesktopInfo() { return null; }
export async function approveLink() { return { ok: false, error: "unsupported" }; }
export async function pickFolderAndAdd() { return { ok: false, cancelled: true }; }
export async function copyDesktopText() { return { ok: false }; }
export async function setAlwaysOnTop() { return { ok: false }; }
export async function openSkillFolder() { return { ok: false }; }
export async function startDesktopService() { return { ok: false, error: "unsupported" }; }
export async function stopDesktopService() { return { ok: false, error: "unsupported" }; }
export async function restartDesktopService() { return { ok: false, error: "unsupported" }; }
export async function rotateSecretUrl() { return { ok: false, error: "unsupported" }; }

const BG_CHANNEL = "axon-web-bridge-v1";
let previewSyncState = {
  enabled: false,
  accounts: [0],
  syncing: false,
  ok: null,
  lastSyncAt: null,
  reason: null,
  error: null,
  warning: null,
  items: [],
};

async function sendBackgroundSyncOp(op, fields = {}) {
  const payload = { channel: BG_CHANNEL, op, ...fields };
  let reply;
  if (globalThis.browser?.runtime?.sendMessage) {
    reply = await globalThis.browser.runtime.sendMessage(payload);
  } else if (globalThis.chrome?.runtime?.sendMessage) {
    reply = await new Promise((resolve, reject) => {
      try {
        globalThis.chrome.runtime.sendMessage(payload, (resp) => {
          const lastErr = globalThis.chrome?.runtime?.lastError;
          if (lastErr) {
            reject(Object.assign(new Error(lastErr.message || "扩展后台通信失败"), { code: "transport" }));
            return;
          }
          resolve(resp);
        });
      } catch (err) {
        reject(err);
      }
    });
  } else {
    throw Object.assign(new Error("当前环境不支持扩展后台通信"), { code: "unavailable" });
  }
  if (!reply?.ok) {
    throw Object.assign(new Error(reply?.error?.message ?? "扩展后台操作失败"), {
      code: reply?.error?.code ?? "transport",
    });
  }
  return reply.data;
}

export async function getWebQuotaSyncState() {
  if (!IS_LIVE) return structuredClone(previewSyncState);
  return sendBackgroundSyncOp("webquota.sync_get_state");
}

export async function setWebQuotaSyncConfig(patch = {}) {
  if (!IS_LIVE) {
    if (Object.prototype.hasOwnProperty.call(patch, "enabled")) {
      previewSyncState.enabled = Boolean(patch.enabled);
    }
    if (Array.isArray(patch.accounts)) {
      const cleaned = [...new Set(patch.accounts.map(Number).filter((n) => Number.isInteger(n) && n >= 0 && n <= 99))];
      previewSyncState.accounts = cleaned.length > 0 ? cleaned : [0];
    }
    return structuredClone(previewSyncState);
  }
  return sendBackgroundSyncOp("webquota.sync_set_config", patch);
}

export async function syncWebQuotaNow() {
  if (!IS_LIVE) {
    previewSyncState = {
      ...previewSyncState,
      ok: true,
      lastSyncAt: Date.now(),
      reason: "manual",
      error: null,
      warning: null,
      items: previewSyncState.accounts.map((authuser) => ({
        authuser,
        label: authuser === 0 ? "默认账号" : `账号 ${authuser}`,
        ok: true,
        action: "updated",
        message: "预览模式已模拟同步",
      })),
    };
    return structuredClone(previewSyncState);
  }
  return sendBackgroundSyncOp("webquota.sync_now");
}

let previewBoundPlanSites = [];

export async function syncActiveTabPlanQuota() {
  if (!IS_LIVE) {
    return {
      ok: true,
      provider_id: "webplan-opendesign",
      label: "OpenDesign Cloud",
      plan_label: "Plus",
      windows: [
        { label: "7天窗口", used_percent: 100 },
        { label: "5h 窗口", used_percent: 60 },
        { label: "API 钱包", used_percent: 0, display_value: "$6.75" },
      ],
      native_balance: 6.75,
      native_currency: "USD",
      console_url: "https://open-design.ai/billing",
      adapter_hint: "opendesign",
      origin: "https://open-design.ai",
      updated_at_ms: Date.now(),
      summary: "OpenDesign Cloud (Plus) · 7天窗口 已用 100% / 5h 窗口 已用 60% / API 钱包 $6.75",
    };
  }
  return syncPlanFromActiveTab();
}

export async function previewPlanQuotaForTab(tabInfo) {
  if (!IS_LIVE) {
    const sample = await syncActiveTabPlanQuota();
    return {
      ok: true,
      payload: {
        provider_id: sample.provider_id,
        label: sample.label,
        source_host: "open-design.ai",
        console_url: sample.console_url,
        plan_label: sample.plan_label,
        billing_mode: "subscription",
        windows: sample.windows,
        native_balance: sample.native_balance,
        native_currency: sample.native_currency,
      },
      provider_id: sample.provider_id,
      label: sample.label,
      plan_label: sample.plan_label,
      windows: sample.windows,
      native_balance: sample.native_balance,
      native_currency: sample.native_currency,
      console_url: sample.console_url,
      adapter_hint: sample.adapter_hint,
      origin: sample.origin,
      collected_at_ms: sample.updated_at_ms,
      summary: sample.summary,
    };
  }
  const ext = globalThis.browser ?? globalThis.chrome;
  return previewPlanQuotaFromTab({
    ext,
    tabId: tabInfo.tabId,
    tabUrl: tabInfo.consoleUrl,
    tabTitle: tabInfo.title ?? "",
  });
}

export async function pushBoundPlanSitePayload(origin, payload, options = {}) {
  if (!IS_LIVE) {
    const now = Date.now();
    const found = previewBoundPlanSites.find((s) => s.origin === origin);
    if (!found) {
      return { ok: false, skipped: true, reason: "not_bound", sites: structuredClone(previewBoundPlanSites) };
    }
    const summary = payload?.label ? `${payload.label} · 预览模式已同步` : "预览模式已同步";
    previewBoundPlanSites = upsertBoundPlanSite(previewBoundPlanSites, {
      ...found,
      lastSyncedAt: now,
      lastSummary: summary,
      lastError: "",
    });
    return {
      ok: true,
      skipped: false,
      site: structuredClone(previewBoundPlanSites.find((s) => s.origin === origin)),
      sites: structuredClone(previewBoundPlanSites),
      updated_at_ms: now,
      summary,
    };
  }
  return sendBackgroundSyncOp("plan.bound_push_initial", {
    origin,
    payload,
    explicitBind: options.explicitBind !== false,
  });
}

export async function previewBoundPlanSitesRepair() {
  if (!IS_LIVE) {
    return {
      version: "preview-0",
      validSites: structuredClone(previewBoundPlanSites),
      droppedCount: 0,
      duplicateCount: 0,
      corrupted: false,
    };
  }
  return sendBackgroundSyncOp("plan.bound_preview_repair");
}

export async function applyBoundPlanSitesRepair({ version, mode } = {}) {
  if (!IS_LIVE) {
    if (mode === "reset_all") {
      previewBoundPlanSites = [];
    }
    return {
      sites: structuredClone(previewBoundPlanSites),
      mode,
      droppedCount: 0,
      duplicateCount: 0,
      schedulePending: false,
    };
  }
  return sendBackgroundSyncOp("plan.bound_apply_repair", { version, mode });
}

export async function reconcilePlanRevocations(dashboard = null) {
  if (!IS_LIVE) {
    return { supported: false, processed: 0, acknowledged: 0, stoppedOrigins: [] };
  }
  return sendBackgroundSyncOp("plan.reconcile_revocations", { dashboard });
}

export async function syncPlanQuotaForTab(tabInfo) {
  if (!IS_LIVE) {
    return syncActiveTabPlanQuota();
  }
  const ext = globalThis.browser ?? globalThis.chrome;
  return syncPlanQuotaFromTab({
    ext,
    tabId: tabInfo.tabId,
    tabUrl: tabInfo.consoleUrl,
    tabTitle: tabInfo.title ?? "",
  });
}

export async function getActiveTabForPlanBind() {
  if (!IS_LIVE) {
    return {
      tabId: 1,
      origin: "https://open-design.ai",
      consoleUrl: "https://open-design.ai/billing",
      host: "open-design.ai",
      title: "OpenDesign Cloud",
      originPattern: "https://open-design.ai/*",
      isHttps: true,
    };
  }
  return inspectActiveTabForBinding();
}

export async function listBoundPlanSites() {
  if (!IS_LIVE) return structuredClone(previewBoundPlanSites);
  const res = await sendBackgroundSyncOp("plan.bound_list");
  return Array.isArray(res?.sites) ? res.sites : [];
}

export async function bindPlanSite(site) {
  if (!IS_LIVE) {
    previewBoundPlanSites = upsertBoundPlanSite(previewBoundPlanSites, site);
    return { sites: structuredClone(previewBoundPlanSites) };
  }
  return sendBackgroundSyncOp("plan.bound_bind", { site });
}

export async function unbindPlanSite(origin) {
  if (!IS_LIVE) {
    previewBoundPlanSites = removeBoundPlanSite(previewBoundPlanSites, origin);
    return { sites: structuredClone(previewBoundPlanSites) };
  }
  return sendBackgroundSyncOp("plan.bound_unbind", { origin });
}

export async function syncBoundPlanSite(origin) {
  if (!IS_LIVE) {
    const found = previewBoundPlanSites.find((s) => s.origin === origin);
    if (!found) return { ok: false, skipped: true, reason: "not_bound", sites: structuredClone(previewBoundPlanSites) };
    const now = Date.now();
    previewBoundPlanSites = upsertBoundPlanSite(previewBoundPlanSites, {
      ...found,
      lastSyncedAt: now,
      lastSummary: found.lastSummary || "预览模式已同步",
      lastError: "",
    });
    return {
      ok: true,
      skipped: false,
      site: structuredClone(previewBoundPlanSites.find((s) => s.origin === origin)),
      sites: structuredClone(previewBoundPlanSites),
    };
  }
  return sendBackgroundSyncOp("plan.bound_sync_one", { origin });
}

let previewWorkflowState = {
  progress: null,
  choices: [],
};

export async function getWorkflowState() {
  if (!IS_LIVE) {
    return structuredClone(previewWorkflowState);
  }
  return realApi.getWorkflowState();
}

export async function answerWorkflowChoice({ choiceId, version, selectedValues = [], customText = "" } = {}) {
  const clean = realApi.sanitizeWorkflowAnswerPayload({
    choiceId,
    version,
    selectedValues,
    ...(customText ? { customText } : {}),
  });
  if (!IS_LIVE) {
    const idx = previewWorkflowState.choices.findIndex(
      (c) => (c.choiceId ?? c.id) === clean.choiceId
    );
    if (idx >= 0) {
      previewWorkflowState.choices[idx] = {
        ...previewWorkflowState.choices[idx],
        status: "answered",
        selectedValues: clean.selectedValues,
        ...(clean.customText ? { customText: clean.customText } : {}),
      };
    }
    return { ok: true, status: "answered", ...clean };
  }
  return realApi.answerWorkflowChoice(clean);
}

export async function cancelWorkflowChoice(choiceId) {
  const clean = realApi.sanitizeWorkflowCancelPayload(choiceId);
  if (!IS_LIVE) {
    const idx = previewWorkflowState.choices.findIndex(
      (c) => (c.choiceId ?? c.id) === clean.choiceId
    );
    if (idx >= 0) {
      previewWorkflowState.choices[idx] = {
        ...previewWorkflowState.choices[idx],
        status: "cancelled",
      };
    }
    return { ok: true, status: "cancelled", ...clean };
  }
  return realApi.cancelWorkflowChoice(clean);
}
