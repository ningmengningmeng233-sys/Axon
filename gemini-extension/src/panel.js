// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// 智枢侧栏主控逻辑（Firefox sidebar_action 与 Chrome/Edge sidePanel 通用）

import {
  IS_DESKTOP,
  IS_LIVE,
  applyBoundPlanSitesRepair,
  approveLink,
  bindPlanSite,
  cancelNote,
  copyDesktopText,
  decideApproval,
  enqueueNote,
  getActiveTabForPlanBind,
  getDashboard,
  getDesktopInfo,
  getPreviewScenario,
  getPreviewScenarios,
  getWebQuotaSyncState,
  listActivity,
  listApprovals,
  listBoundPlanSites,
  openSkillFolder,
  pickFolderAndAdd,
  previewBoundPlanSitesRepair,
  previewPlanQuotaForTab,
  pushBoundPlanSitePayload,
  reconcilePlanRevocations,
  removeWorkspace,
  restartDesktopService,
  rotateSecretUrl,
  saveProjectPolicy,
  setAlwaysOnTop,
  setLanguage,
  setPreviewScenario,
  setWebQuotaSyncConfig,
  startDesktopService,
  stopCall,
  stopDesktopService,
  syncActiveTabPlanQuota,
  syncBoundPlanSite,
  syncWebQuotaNow,
  unbindPlanSite,
} from "./client.js";
import {
  applyDomI18n,
  getLang,
  getLangPref,
  loadCachedLangPref,
  onLangChange,
  setLangPref,
  syncLangFromDashboard,
  t,
} from "./i18n.js";
import {
  formatRemaining,
  renderActivityPanel,
  renderApprovalsPanel,
  renderOverviewPanel,
  renderPermissionsPanel,
} from "./renderers.js";

const $ = (id) => document.getElementById(id);

const TABS = ["approvals", "permissions", "overview", "activity"];
const THEME_CYCLE = ["auto", "light", "dark"];
const THEME_LABELS = { auto: "自动", light: "浅色", dark: "深色" };
const LANG_CYCLE = ["auto", "en", "zh-CN"];

function renderLangButton() {
  const btn = $("lang-toggle");
  const label = $("lang-label");
  if (!btn || !label) return;
  const pref = getLangPref();
  const shortText = t(`lang.short.${pref}`);
  const currentName = pref === "auto" ? `${t("lang.auto")} (${t(`lang.short.${getLang()}`)})` : pref === "en" ? "English" : "简体中文";
  label.textContent = shortText;
  btn.title = t("lang.toggleTitle", { current: currentName });
}

const state = {
  activeTab: "approvals",
  theme: "auto",
  loading: false,
  transportError: null,
  transportCode: null,
  dashboard: null,

  approvals: [],
  approvalsUnsupported: false,
  approvalsError: null,
  approvalFilter: "pending",
  decidingIds: new Set(),
  allowChoiceById: new Map(),
  allowMenuItemId: null,

  activities: [],
  activityNextCursor: null,
  activityUnsupported: false,
  activityError: null,
  loadingMoreActivity: false,
  expandedActivityIds: new Set(),

  selectedConnectionId: "",
  selectedProjectId: "",
  removingProjectConfirmId: null,
  removingProjectId: null,
  moreSettingsOpen: false,
  riskConfirm: null,
  policyDraft: null,
  policyBaseline: null,
  policyRevision: 0,
  policyDirty: false,
  policySaveState: "idle",
  policySaveMessage: "",
  policySaveCode: null,

  noteDraft: "",
  noteMode: "note",
  noteCid: "*",
  noteSubmitting: false,
  cancellingNoteIds: new Set(),

  desktopInfo: null,
  alwaysOnTop: false,
  desktopBarCollapsed: false,
  desktopFormInitialized: false,
  desktopFormDirty: false,
  desktopForm: {
    mode: "tunnel",
    authMode: "oauth",
    origin: "",
    tunnelToken: "",
    port: "",
  },
  desktopServiceBusy: false,

  webquotaSyncCollapsed: false,
  webquotaSyncBusy: false,
  webquotaSyncState: {
    enabled: false,
    accounts: [0],
    syncing: false,
    ok: null,
    lastSyncAt: null,
    reason: null,
    error: null,
    warning: null,
    items: [],
  },

  planSyncState: {
    status: "idle", // "idle" | "loading" | "success" | "error"
    summary: "",
    error: "",
    updatedAt: null,
  },
  planBindBusy: false,
  planBoundStatus: "loading", // "loading" | "ready" | "error" | "corrupted"
  planBoundError: "",
  planBoundSites: [],
  planBoundSyncingOrigins: new Set(),
  planBoundRepairPreview: null,
  planBoundRepairBusy: false,
  planBoundResetConfirm: false,
  planBindPrewarm: {
    tabInfo: null,
    hasPermission: null,
    updatedAt: 0,
  },
};

let pollTimer = null;
let liveSyncTimer = null;
let countdownTimer = null;
let toastTimer = null;

function showToast(message, tone = "info") {
  const toast = $("toast");
  toast.textContent = message;
  toast.dataset.tone = tone;
  toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    toast.hidden = true;
  }, 3200);
}

function applyTheme(theme) {
  state.theme = theme;
  if (theme === "auto") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", theme);
  }
  const label = t(`theme.${theme}`);
  const btn = $("theme-toggle");
  if (btn) {
    btn.title = t("topbar.themeTitle", { theme: label });
    btn.setAttribute("aria-label", t("topbar.themeTitle", { theme: label }));
  }
  const icon = $("theme-icon");
  if (icon) {
    icon.replaceChildren();
    const ns = "http://www.w3.org/2000/svg";
    const add = (tag, attrs) => {
      const node = document.createElementNS(ns, tag);
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
      icon.append(node);
    };
    if (theme === "dark") {
      add("path", { d: "M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z" });
    } else if (theme === "light") {
      add("circle", { cx: "12", cy: "12", r: "4" });
      add("path", {
        d: "M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41",
      });
    } else {
      add("circle", { cx: "12", cy: "12", r: "8" });
      add("path", { d: "M12 4a8 8 0 0 1 0 16Z", fill: "currentColor", stroke: "none" });
    }
  }
  try {
    localStorage.setItem("lingohub_gemini_theme", theme);
  } catch {}
}

function sanitizeCommandPrefixes(list) {
  if (!Array.isArray(list)) return [];
  const seen = new Set();
  const out = [];
  for (const item of list) {
    if (typeof item !== "string") continue;
    const cleaned = item.trim();
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
  }
  return out;
}

function supportsCommandPolicy(dash, raw = null) {
  return Boolean(
    dash?.capabilities?.command ||
      (raw && typeof raw === "object" && Object.prototype.hasOwnProperty.call(raw, "command"))
  );
}

function defaultPolicy(connectionId, project, installedPlugins = [], withCommand = false) {
  const tasks = {};
  for (const name of project?.tasks ?? []) {
    tasks[name] = "deny";
  }
  const plugins = {};
  for (const pl of installedPlugins) {
    if (pl?.permissionKey) plugins[pl.permissionKey] = "deny";
  }
  const base = {
    connectionId,
    read: "deny",
    write: "deny",
    delete: "deny",
    push: "deny",
    power: "deny",
    tasks,
    plugins,
  };
  if (withCommand) {
    base.command = "deny";
    base.commandAllowPrefixes = [];
  }
  return base;
}

function normalizePolicy(raw, connectionId, project, installedPlugins = [], withCommand = false) {
  const includeCommand = withCommand || Boolean(raw && Object.prototype.hasOwnProperty.call(raw, "command"));
  const base = defaultPolicy(connectionId, project, installedPlugins, includeCommand);
  if (!raw) return base;
  const pick = (v) => (v === "allow" || v === "ask" || v === "deny" ? v : "deny");
  const allowedTasks = new Set(project?.tasks ?? []);
  const tasks = { ...base.tasks };
  if (raw.tasks && typeof raw.tasks === "object") {
    for (const [k, v] of Object.entries(raw.tasks)) {
      if (allowedTasks.has(k)) tasks[k] = pick(v);
    }
  }
  const allowedPlugins = new Set(installedPlugins.map((pl) => pl?.permissionKey).filter(Boolean));
  const plugins = { ...base.plugins };
  if (raw.plugins && typeof raw.plugins === "object") {
    for (const [k, v] of Object.entries(raw.plugins)) {
      if (allowedPlugins.has(k)) plugins[k] = pick(v);
    }
  }
  const normalized = {
    connectionId: raw.connectionId || connectionId,
    read: pick(raw.read),
    write: pick(raw.write),
    delete: pick(raw.delete),
    push: pick(raw.push),
    power: pick(raw.power),
    tasks,
    plugins,
  };
  if (includeCommand) {
    normalized.command = pick(raw.command);
    normalized.commandAllowPrefixes = sanitizeCommandPrefixes(raw.commandAllowPrefixes);
  }
  return normalized;
}

function syncPolicySelection(forceResetDraft = false) {
  const dash = state.dashboard;
  if (!dash) return;
  const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];

  if (dash.connections.length === 0) {
    state.selectedConnectionId = dash.enforcement === "active" ? "" : "preview";
  } else if (!dash.connections.some((c) => c.id === state.selectedConnectionId)) {
    state.selectedConnectionId = dash.connections[0].id;
  }

  if (dash.projects.length === 0) {
    state.selectedProjectId = "";
    state.policyDraft = null;
    state.policyBaseline = null;
    state.policyRevision = 0;
    state.policyDirty = false;
    return;
  }

  if (!dash.projects.some((p) => p.id === state.selectedProjectId)) {
    const defProj = dash.projects.find((p) => p.isDefault) ?? dash.projects[0];
    state.selectedProjectId = defProj.id;
  }

  const project = dash.projects.find((p) => p.id === state.selectedProjectId);
  const matched = dash.policies.find(
    (entry) =>
      entry.projectId === state.selectedProjectId &&
      entry.policy?.connectionId === state.selectedConnectionId
  );

  const withCommand = supportsCommandPolicy(dash, matched?.policy);
  const serverPolicy = normalizePolicy(matched?.policy, state.selectedConnectionId, project, installedPlugins, withCommand);
  const serverRevision = matched?.revision ?? 0;

  if (forceResetDraft || !state.policyDirty || !state.policyDraft) {
    state.policyBaseline = JSON.stringify(serverPolicy);
    state.policyDraft = JSON.parse(state.policyBaseline);
    state.policyRevision = serverRevision;
    state.policyDirty = false;
    if (state.policySaveState === "error") {
      state.policySaveState = "idle";
      state.policySaveMessage = "";
      state.policySaveCode = null;
    }
  }
}

function updateDirtyFlag() {
  state.policyDirty = JSON.stringify(state.policyDraft) !== state.policyBaseline;
}

function updateHeaderAndBanners() {
  const pill = $("service-pill");
  const label = $("service-label");
  const banner = $("global-banner");
  const callout = $("pending-callout");
  const badge = $("badge-approvals");

  if (state.transportError) {
    pill.dataset.state = "error";
    label.textContent = t("panel.disconnected");
    banner.hidden = true;
    callout.hidden = true;
    badge.hidden = true;
    return;
  }

  if (!state.dashboard) {
    pill.dataset.state = "loading";
    label.textContent = t("topbar.checking");
    banner.hidden = true;
    callout.hidden = true;
    badge.hidden = true;
    return;
  }

  const ready = state.dashboard.service?.state === "ready";
  pill.dataset.state = ready ? "ready" : "offline";
  label.textContent = ready ? t("panel.online") : t("panel.offline");

  if (!ready) {
    banner.hidden = true;
  } else if (state.dashboard.enforcement === "not_installed") {
    banner.dataset.tone = "warn";
    banner.textContent = t("panel.readonlyBanner");
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }

  const livePending = state.approvalsUnsupported
    ? state.dashboard.pendingCount
    : state.approvals.filter((x) => x.status === "pending").length;
  const liveRunning = state.approvals.filter((x) => x.status === "running").length;

  if (livePending > 0) {
    badge.textContent = String(livePending);
    badge.hidden = false;
  } else {
    badge.hidden = true;
  }

  if (livePending > 0 && state.activeTab !== "approvals") {
    $("pending-callout-text").textContent = t("panel.calloutPendingCount", { count: livePending });
    callout.hidden = false;
  } else if (liveRunning > 0 && state.activeTab !== "approvals") {
    $("pending-callout-text").textContent = t("panel.calloutRunningCount", { count: liveRunning });
    callout.hidden = false;
  } else {
    callout.hidden = true;
  }
}

function setActiveTab(tabName, moveFocus = false) {
  if (!TABS.includes(tabName)) return;
  const prevTab = state.activeTab;
  state.activeTab = tabName;
  if (prevTab !== tabName && (prevTab === "permissions" || tabName === "permissions")) {
    state.moreSettingsOpen = false;
    state.riskConfirm = null;
  }
  for (const name of TABS) {
    const btn = $(`tab-${name}`);
    const panel = $(`panel-${name}`);
    const active = name === tabName;
    btn.setAttribute("aria-selected", String(active));
    btn.tabIndex = active ? 0 : -1;
    panel.hidden = !active;
    if (active && moveFocus) btn.focus();
  }
  if (tabName === "permissions") {
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  }
  updateHeaderAndBanners();
}

function ensureRunningPoll() {
  const hasRunning = state.approvals.some((item) => item.status === "running");
  if (hasRunning && !pollTimer) {
    pollTimer = setInterval(async () => {
      try {
        const [appRes, actRes, dash] = await Promise.all([
          listApprovals(),
          listActivity(null),
          getDashboard(),
        ]);
        state.dashboard = dash;
        state.approvals = appRes.items;
        state.approvalsUnsupported = Boolean(appRes.unsupported);
        state.activities = actRes.items;
        state.activityNextCursor = actRes.nextCursor;
        state.activityUnsupported = Boolean(actRes.unsupported);
        syncPolicySelection(false);
        renderAll();
        if (!state.approvals.some((item) => item.status === "running")) {
          clearInterval(pollTimer);
          pollTimer = null;
        }
      } catch {
        clearInterval(pollTimer);
        pollTimer = null;
      }
    }, 1200);
  } else if (!hasRunning && pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

function startCountdownTicker() {
  if (countdownTimer) return;
  countdownTimer = setInterval(() => {
    const nodes = document.querySelectorAll("[data-countdown-for]");
    for (const node of nodes) {
      const expiresAt = node.getAttribute("data-expires-at");
      if (expiresAt) node.textContent = formatRemaining(expiresAt);
    }
  }, 1000);
}

const handlers = {
  onFilterApprovals(filter) {
    state.approvalFilter = filter;
    renderApprovalsPanel($("panel-approvals"), state, handlers);
  },

  onToggleAllowMenu(id) {
    state.allowMenuItemId = state.allowMenuItemId === id ? null : id;
    renderApprovalsPanel($("panel-approvals"), state, handlers);
  },

  onPickAllowOption(id, decision) {
    state.allowChoiceById.set(id, decision);
    state.allowMenuItemId = null;
    renderApprovalsPanel($("panel-approvals"), state, handlers);
  },

  async onDecideApproval(id, decision) {
    if (state.decidingIds.has(id)) return;
    state.allowMenuItemId = null;
    state.decidingIds.add(id);
    renderApprovalsPanel($("panel-approvals"), state, handlers);
    try {
      const updated = await decideApproval(id, decision);
      const idx = state.approvals.findIndex((item) => item.id === id);
      if (idx >= 0 && updated) state.approvals[idx] = updated;

      const [dash, appRes, actRes] = await Promise.all([
        getDashboard(),
        listApprovals().catch((err) => ({ items: state.approvals, error: err })),
        listActivity(null).catch((err) => ({ items: state.activities, nextCursor: state.activityNextCursor, error: err })),
      ]);
      state.dashboard = dash;
      if (Array.isArray(appRes.items)) state.approvals = appRes.items;
      state.activities = actRes.items ?? [];
      state.activityNextCursor = actRes.nextCursor ?? null;
      syncPolicySelection(decision === "allow_all" || decision === "allow_similar");
      renderAll();
      ensureRunningPoll();
    } catch (error) {
      if (error?.code === "already_decided" || error?.code === "revision_conflict") {
        showToast(error?.message || t("panel.approvalConflict"), "error");
        await refreshAll(false);
      } else {
        showToast(error?.message || t("panel.approvalDecideFailed"), "error");
      }
    } finally {
      state.decidingIds.delete(id);
      renderApprovalsPanel($("panel-approvals"), state, handlers);
    }
  },

  onSelectConnection(connectionId) {
    state.selectedConnectionId = connectionId;
    state.riskConfirm = null;
    state.policySaveState = "idle";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    syncPolicySelection(true);
    renderPermissionsPanel($("panel-permissions"), state, handlers);
    renderOverviewPanel($("panel-overview"), state, handlers);
  },

  onSelectProject(projectId) {
    state.selectedProjectId = projectId;
    state.riskConfirm = null;
    state.policySaveState = "idle";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    syncPolicySelection(true);
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  onOpenProjectPermissions(projectId) {
    state.selectedProjectId = projectId;
    state.moreSettingsOpen = false;
    state.riskConfirm = null;
    state.policySaveState = "idle";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    syncPolicySelection(true);
    setActiveTab("permissions");
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  onChangePolicyField(field, value, refocus) {
    if (!state.policyDraft) return;
    state.policyDraft[field] = value;
    state.policySaveState = "idle";
    state.policySaveCode = null;
    updateDirtyFlag();
    renderPermissionsPanel($("panel-permissions"), state, handlers);
    if (refocus) focusCheckedRadio(field);
  },

  onChangeTaskPolicy(taskName, value, refocus) {
    if (!state.policyDraft) return;
    state.policyDraft.tasks = { ...(state.policyDraft.tasks ?? {}), [taskName]: value };
    state.policySaveState = "idle";
    state.policySaveCode = null;
    updateDirtyFlag();
    renderPermissionsPanel($("panel-permissions"), state, handlers);
    if (refocus) focusCheckedRadio(taskName);
  },

  onChangePluginPolicy(permissionKey, value, refocus) {
    if (!state.policyDraft) return;
    state.policyDraft.plugins = { ...(state.policyDraft.plugins ?? {}), [permissionKey]: value };
    state.policySaveState = "idle";
    state.policySaveCode = null;
    updateDirtyFlag();
    renderPermissionsPanel($("panel-permissions"), state, handlers);
    if (refocus) {
      const pl = (state.dashboard?.plugins ?? []).find((x) => x.permissionKey === permissionKey);
      focusCheckedRadio(pl?.name || permissionKey);
    }
  },

  onRemoveCommandPrefix(prefix) {
    if (!state.policyDraft) return;
    state.policyDraft.commandAllowPrefixes = sanitizeCommandPrefixes(
      (state.policyDraft.commandAllowPrefixes ?? []).filter((p) => p !== prefix)
    );
    state.policySaveState = "idle";
    state.policySaveCode = null;
    updateDirtyFlag();
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  onToggleMoreSettings() {
    state.moreSettingsOpen = !state.moreSettingsOpen;
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  onRequestAutoAll() {
    state.riskConfirm = { checked: false };
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  onCancelRiskConfirm() {
    state.riskConfirm = null;
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  onToggleRiskChecked(checked) {
    if (!state.riskConfirm) return;
    state.riskConfirm.checked = Boolean(checked);
  },

  async onConfirmAutoAll() {
    if (!state.riskConfirm?.checked) return;
    state.riskConfirm = null;
    const dash = state.dashboard;
    if (!dash || !state.selectedProjectId) return;
    const project = dash.projects.find((p) => p.id === state.selectedProjectId);
    const tasks = {};
    for (const t of project?.tasks ?? []) tasks[t] = "allow";
    const plugins = {};
    for (const pl of dash.plugins ?? []) {
      if (pl?.permissionKey) plugins[pl.permissionKey] = "allow";
    }
    const withCommand = supportsCommandPolicy(dash, state.policyDraft);
    state.policyDraft = {
      connectionId: state.selectedConnectionId,
      read: "allow",
      write: "allow",
      delete: "allow",
      push: "allow",
      power: "allow",
      ...(withCommand ? { command: "allow", commandAllowPrefixes: [] } : {}),
      tasks,
      plugins,
    };
    updateDirtyFlag();
    if (dash.enforcement !== "active") {
      showToast(t("panel.previewAutoAll"));
      renderPermissionsPanel($("panel-permissions"), state, handlers);
      return;
    }
    await handlers.onSavePolicy();
  },

  async onApplyApproveMode() {
    const dash = state.dashboard;
    if (!dash || !state.selectedProjectId) return;
    const project = dash.projects.find((p) => p.id === state.selectedProjectId);
    const tasks = {};
    for (const t of project?.tasks ?? []) tasks[t] = "ask";
    const plugins = {};
    for (const pl of dash.plugins ?? []) {
      if (pl?.permissionKey) plugins[pl.permissionKey] = "ask";
    }
    const withCommand = supportsCommandPolicy(dash, state.policyDraft);
    state.policyDraft = {
      connectionId: state.selectedConnectionId,
      read: "allow",
      write: "ask",
      delete: "ask",
      push: "ask",
      power: "ask",
      ...(withCommand ? { command: "ask", commandAllowPrefixes: [] } : {}),
      tasks,
      plugins,
    };
    updateDirtyFlag();
    if (dash.enforcement !== "active") {
      renderPermissionsPanel($("panel-permissions"), state, handlers);
      return;
    }
    await handlers.onSavePolicy();
  },

  onResetPolicyDraft() {
    if (!state.policyBaseline) return;
    state.policyDraft = JSON.parse(state.policyBaseline);
    state.policyDirty = false;
    state.policySaveState = "idle";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    renderPermissionsPanel($("panel-permissions"), state, handlers);
  },

  async onSavePolicy() {
    if (!state.policyDraft || !state.selectedProjectId) return;
    state.policySaveState = "saving";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    renderPermissionsPanel($("panel-permissions"), state, handlers);

    try {
      const saved = await saveProjectPolicy(
        state.selectedProjectId,
        state.policyDraft,
        state.policyRevision
      );
      state.policyRevision = saved?.revision ?? state.policyRevision + 1;
      const savedPolicy = saved?.policy ?? state.policyDraft;
      state.policyBaseline = JSON.stringify(savedPolicy);
      state.policyDraft = JSON.parse(state.policyBaseline);
      state.policyDirty = false;
      state.policySaveState = "saved";

      const [dash, appRes, actRes] = await Promise.all([
        getDashboard(),
        listApprovals().catch((err) => ({ items: state.approvals, error: err })),
        listActivity(null).catch((err) => ({ items: state.activities, nextCursor: state.activityNextCursor, error: err })),
      ]);
      state.dashboard = dash;
      state.approvals = appRes.items ?? [];
      state.approvalsError = appRes.error ? (appRes.error.message || t("panel.fetchApprovalsFailed")) : null;
      state.activities = actRes.items ?? [];
      state.activityNextCursor = actRes.nextCursor ?? null;
      state.activityError = actRes.error ? (actRes.error.message || t("panel.fetchActivityFailed")) : null;
      syncPolicySelection(true);
      state.policySaveState = "saved";
      renderAll();
    } catch (error) {
      state.policySaveState = "error";
      state.policySaveCode = error?.code ?? null;
      if (error?.code === "revision_conflict") {
        state.policySaveMessage = t("panel.savePolicyConflict");
      } else {
        state.policySaveMessage = t("panel.savePolicyFailed", { reason: error?.message || t("panel.unknownError") });
      }
      renderPermissionsPanel($("panel-permissions"), state, handlers);
      showToast(state.policySaveMessage, "error");
    }
  },

  onToggleActivityLog(id, isOpen) {
    if (isOpen) state.expandedActivityIds.add(id);
    else state.expandedActivityIds.delete(id);
  },

  async onLoadMoreActivity() {
    if (!state.activityNextCursor || state.loadingMoreActivity) return;
    state.loadingMoreActivity = true;
    renderActivityPanel($("panel-activity"), state, handlers);
    try {
      const res = await listActivity(state.activityNextCursor);
      const seen = new Set(state.activities.map((a) => a.id));
      for (const item of res.items) {
        if (!seen.has(item.id)) state.activities.push(item);
      }
      state.activityNextCursor = res.nextCursor;
    } catch (error) {
      showToast(error?.message || t("panel.loadMoreActivityFailed"), "error");
    } finally {
      state.loadingMoreActivity = false;
      renderActivityPanel($("panel-activity"), state, handlers);
    }
  },

  onRefreshAll() {
    refreshAll(true);
  },

  onNoteDraftChange(text) {
    state.noteDraft = text;
  },

  onNoteModeChange(mode) {
    state.noteMode = mode === "steer" ? "steer" : "note";
    renderApprovalsPanel($("panel-approvals"), state, handlers);
  },

  onNoteCidChange(cid) {
    state.noteCid = cid || "*";
  },

  async onEnqueueNote() {
    const text = (state.noteDraft ?? "").trim();
    if (!text || state.noteSubmitting) return;
    state.noteSubmitting = true;
    renderApprovalsPanel($("panel-approvals"), state, handlers);
    try {
      await enqueueNote(text, state.noteMode, state.noteCid || "*");
      state.noteDraft = "";
      showToast(state.noteMode === "steer" ? t("panel.noteSteerSent") : t("panel.noteQueued"));
      await refreshAll(false, true);
    } catch (error) {
      showToast(error?.message || t("panel.noteSendFailed"), "error");
    } finally {
      state.noteSubmitting = false;
      renderAll();
    }
  },

  async onCancelNote(noteId) {
    if (!noteId || state.cancellingNoteIds.has(noteId)) return;
    state.cancellingNoteIds.add(noteId);
    renderApprovalsPanel($("panel-approvals"), state, handlers);
    try {
      const res = await cancelNote(noteId);
      if (res?.note) {
        showToast(t("panel.noteCancelled"));
      } else {
        showToast(t("panel.noteAlreadyDelivered"));
      }
      await refreshAll(false, true);
    } catch (error) {
      showToast(error?.message || t("panel.noteCancelFailed"), "error");
    } finally {
      state.cancellingNoteIds.delete(noteId);
      renderAll();
    }
  },

  onRequestRemoveProject(projectId) {
    state.removingProjectConfirmId = projectId || null;
    renderOverviewPanel($("panel-overview"), state, handlers);
  },

  onCancelRemoveProject() {
    state.removingProjectConfirmId = null;
    renderOverviewPanel($("panel-overview"), state, handlers);
  },

  async onConfirmRemoveProject(projectId) {
    const targetId = String(projectId ?? "").trim();
    if (!targetId || state.removingProjectId) return;
    state.removingProjectId = targetId;
    renderOverviewPanel($("panel-overview"), state, handlers);
    try {
      const res = await removeWorkspace(targetId);
      state.removingProjectConfirmId = null;
      state.removingProjectId = null;
      if (state.selectedProjectId === targetId) {
        state.selectedProjectId = typeof res?.defaultProjectId === "string" ? res.defaultProjectId : "";
      }
      await refreshAll(true);
      showToast(t("panel.workspaceRemoved", { id: targetId }));
    } catch (error) {
      state.removingProjectId = null;
      renderOverviewPanel($("panel-overview"), state, handlers);
      showToast(error?.message || t("panel.workspaceRemoveFailed"), "error");
    }
  },
};

function focusCheckedRadio(key) {
  const labelMap = {
    read: t("perm.readName"),
    write: t("perm.writeName"),
    command: t("perm.cmdName"),
    delete: t("perm.deleteName"),
    push: t("perm.pushName"),
    power: t("perm.powerName"),
  };
  const aria = t("tri.aria", { label: labelMap[key] ?? key });
  const group = document.querySelector(`[role="radiogroup"][aria-label="${CSS.escape(aria)}"]`);
  const checked = group?.querySelector('[role="radio"][aria-checked="true"]');
  checked?.focus();
}

const LIFECYCLE_LABELS = {
  stopped: "已停止",
  starting: "启动中…",
  running: "运行中",
  stopping: "停止中…",
  error: "启动失败",
};

function syncDesktopFormFromInfo(info, force = false) {
  if (!info?.prefs) return;
  if (state.desktopFormInitialized && state.desktopFormDirty && !force) return;
  state.desktopForm = {
    mode: info.prefs.mode === "serve" ? "serve" : "tunnel",
    authMode: info.prefs.authMode === "secret-url" ? "secret-url" : "oauth",
    origin: info.prefs.origin || "",
    tunnelToken: info.prefs.tunnelToken || "",
    port: info.prefs.port ? String(info.prefs.port) : "",
  };
  state.desktopFormInitialized = true;
  state.desktopFormDirty = false;
  const originEl = $("desktop-origin-input");
  const tokenEl = $("desktop-token-input");
  const portEl = $("desktop-port-input");
  if (originEl && document.activeElement !== originEl) originEl.value = state.desktopForm.origin;
  if (tokenEl && document.activeElement !== tokenEl) tokenEl.value = state.desktopForm.tunnelToken;
  if (portEl && document.activeElement !== portEl) portEl.value = state.desktopForm.port;
}

function readDesktopFormConfig() {
  const origin = ($("desktop-origin-input")?.value ?? state.desktopForm.origin ?? "").trim();
  const tunnelToken = ($("desktop-token-input")?.value ?? state.desktopForm.tunnelToken ?? "").trim();
  const portText = ($("desktop-port-input")?.value ?? state.desktopForm.port ?? "").trim();
  const portNum = portText ? Number.parseInt(portText, 10) : null;
  return {
    mode: state.desktopForm.mode,
    authMode: state.desktopForm.authMode,
    origin,
    tunnelToken,
    port: Number.isFinite(portNum) ? portNum : null,
  };
}

function renderDesktopBar() {
  const bar = $("desktop-bar");
  const pinBtn = $("pin-toggle");
  if (!bar) return;
  if (!IS_DESKTOP) {
    bar.hidden = true;
    if (pinBtn) pinBtn.hidden = true;
    return;
  }
  bar.hidden = false;
  if (pinBtn) {
    pinBtn.hidden = false;
    pinBtn.setAttribute("aria-pressed", String(Boolean(state.alwaysOnTop)));
    pinBtn.title = state.alwaysOnTop ? t("desktop.pinOnTitle") : t("desktop.pinOffTitle");
  }
  const info = state.desktopInfo;
  const controlsEl = $("desktop-service-controls");
  const lifecycleEl = $("desktop-lifecycle-badge");
  const startBtn = $("desktop-service-start");
  const stopSvcBtn = $("desktop-service-stop");
  const compatCheck = $("desktop-compat-auth");
  const rotateBtn = $("desktop-rotate-secret");
  const compatNote = $("desktop-compat-note");
  const modeTunnelBtn = $("desktop-mode-tunnel");
  const modeServeBtn = $("desktop-mode-serve");
  const endpointEl = $("desktop-endpoint");
  const copyBtn = $("desktop-copy-endpoint");
  const pairForm = $("desktop-pair-form");
  const hintEl = $("desktop-pair-hint");
  const stopBtn = $("desktop-stop-call");
  const skillBtn = $("desktop-open-skill");
  const bodyEl = $("desktop-bar-body");
  const toggleBtn = $("desktop-bar-toggle");
  const toggleLabelEl = $("desktop-bar-toggle-label");
  const summaryEl = $("desktop-collapse-summary");
  const pendingBadgeEl = $("desktop-collapse-pending");
  const quickCopyBtn = $("desktop-quick-copy");

  const lifecycle = info?.lifecycle || (state.dashboard?.service?.state === "ready" ? "running" : "stopped");
  const activeAuth = info?.authMode || state.desktopForm.authMode || "oauth";
  const isRunningOrStarting = lifecycle === "running" || lifecycle === "starting";
  const isCompatSelected = info?.canControlService
    ? state.desktopForm.authMode === "secret-url"
    : activeAuth === "secret-url";

  const collapsed = Boolean(state.desktopBarCollapsed);
  bar.dataset.collapsed = String(collapsed);
  if (bodyEl) {
    bodyEl.hidden = collapsed;
  }
  if (toggleBtn) {
    toggleBtn.setAttribute("aria-expanded", String(!collapsed));
    toggleBtn.title = collapsed ? t("desktop.collapseTitleExpand") : t("desktop.collapseTitle");
  }
  if (toggleLabelEl) {
    toggleLabelEl.textContent = collapsed ? t("desktop.expand") : t("desktop.collapse");
  }

  if (controlsEl) {
    controlsEl.hidden = !info?.canControlService;
  }
  if (modeTunnelBtn && modeServeBtn) {
    modeTunnelBtn.setAttribute("aria-checked", String(state.desktopForm.mode === "tunnel"));
    modeServeBtn.setAttribute("aria-checked", String(state.desktopForm.mode === "serve"));
  }
  if (compatCheck) {
    compatCheck.checked = state.desktopForm.authMode === "secret-url";
  }
  if (rotateBtn) {
    rotateBtn.hidden = !isCompatSelected && activeAuth !== "secret-url";
    rotateBtn.disabled = state.desktopServiceBusy;
  }
  if (compatNote) {
    compatNote.hidden = !isCompatSelected;
    if (isCompatSelected) {
      compatNote.textContent =
        isRunningOrStarting && activeAuth !== "secret-url"
          ? t("desktop.compatPendingRestart")
          : t("desktop.compatNote");
    }
  }
  const modeTag = info?.mode ? " · " + info.mode : "";
  const lifecycleKey = `desktop.lifecycle.${lifecycle}`;
  const lifecycleLabel = t(lifecycleKey) !== lifecycleKey ? t(lifecycleKey) : lifecycle;
  const lifecycleText = lifecycleLabel + (isRunningOrStarting ? modeTag : "");
  if (lifecycleEl) {
    lifecycleEl.dataset.state = lifecycle;
    lifecycleEl.textContent = lifecycleText;
  }
  if (summaryEl) {
    summaryEl.dataset.state = lifecycle;
    summaryEl.textContent = lifecycleText;
  }
  if (startBtn && stopSvcBtn) {
    startBtn.disabled = state.desktopServiceBusy || lifecycle === "starting" || lifecycle === "stopping";
    stopSvcBtn.disabled = state.desktopServiceBusy || lifecycle === "stopping";
    if (lifecycle === "running") {
      startBtn.textContent = state.desktopFormDirty ? t("desktop.applyAndRestart") : t("desktop.restart");
      stopSvcBtn.hidden = false;
    } else if (lifecycle === "starting") {
      startBtn.textContent = t("desktop.starting");
      stopSvcBtn.hidden = false;
    } else {
      startBtn.textContent = t("desktop.startMode", { mode: state.desktopForm.mode });
      stopSvcBtn.hidden = true;
    }
  }

  const endpoint = info?.mcpEndpoint || (state.dashboard?.service?.origin ? state.dashboard.service.origin + (info?.mcpPath || "/mcp") : "");
  if (endpointEl && copyBtn) {
    if (endpoint && lifecycle === "running") {
      endpointEl.textContent = endpoint;
      endpointEl.title = endpoint;
      copyBtn.disabled = false;
    } else if (info?.startupError && lifecycle === "error") {
      endpointEl.textContent = t("desktop.startFailedPrefix", { error: info.startupError });
      endpointEl.title = info.startupError;
      copyBtn.disabled = true;
    } else if (lifecycle === "starting") {
      endpointEl.textContent = state.desktopForm.mode === "tunnel" ? t("desktop.startingTunnel") : t("desktop.startingLocal");
      endpointEl.title = "";
      copyBtn.disabled = true;
    } else if (endpoint) {
      endpointEl.textContent = endpoint;
      endpointEl.title = endpoint;
      copyBtn.disabled = false;
    } else {
      endpointEl.textContent = t("desktop.stoppedSelectMode");
      endpointEl.title = "";
      copyBtn.disabled = true;
    }
  }
  const hasValidEndpoint = Boolean(
    endpoint && endpoint.startsWith("http") && lifecycle !== "starting" && lifecycle !== "error"
  );
  if (quickCopyBtn) {
    quickCopyBtn.hidden = !collapsed || !hasValidEndpoint;
  }
  if (pairForm) {
    pairForm.hidden = isCompatSelected;
  }
  const pendingLinks = !isCompatSelected && activeAuth === "oauth" ? Number(info?.pendingLinks ?? 0) : 0;
  if (pendingBadgeEl) {
    pendingBadgeEl.hidden = pendingLinks <= 0;
    pendingBadgeEl.textContent = t("desktop.pendingPairBadge", { count: pendingLinks });
  }
  if (hintEl) {
    if (pendingLinks > 0) {
      hintEl.hidden = false;
      hintEl.textContent = t("desktop.pendingPairHint", { count: pendingLinks });
    } else {
      hintEl.hidden = true;
      hintEl.textContent = "";
    }
  }
  if (skillBtn) {
    skillBtn.hidden = !info?.skillDir;
  }
  if (stopBtn) {
    const activeCalls = state.dashboard?.activeCalls ?? [];
    const runningCall = activeCalls.find((c) => c?.id);
    if (runningCall) {
      stopBtn.hidden = false;
      stopBtn.dataset.callId = runningCall.id;
      stopBtn.textContent = t("desktop.stopCallCount", { count: activeCalls.length });
    } else {
      stopBtn.hidden = true;
      delete stopBtn.dataset.callId;
    }
  }
}

function formatSyncClock(ts) {
  if (!Number.isFinite(ts)) return "";
  try {
    return new Intl.DateTimeFormat(getLang(), {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    }).format(new Date(ts));
  } catch {
    return "";
  }
}

function renderWebQuotaSyncCard() {
  const card = $("webquota-sync-card");
  if (!card) return;
  const en = getLang() === "en";
  const st = state.webquotaSyncState ?? { enabled: false, accounts: [0] };
  const enabled = Boolean(st.enabled);
  const busy = Boolean(state.webquotaSyncBusy || st.syncing);
  const accounts = Array.isArray(st.accounts) && st.accounts.length > 0 ? st.accounts : [0];
  const collapsed = Boolean(state.webquotaSyncCollapsed);

  card.dataset.collapsed = String(collapsed);
  const bodyEl = $("webquota-sync-body");
  if (bodyEl) bodyEl.hidden = collapsed;
  const collapseBtn = $("webquota-sync-collapse");
  if (collapseBtn) collapseBtn.setAttribute("aria-expanded", String(!collapsed));
  const collapseLabel = $("webquota-sync-collapse-label");
  if (collapseLabel) collapseLabel.textContent = collapsed ? (en ? "Expand" : "展开") : (en ? "Collapse" : "收起");

  const titleEl = $("webquota-sync-title");
  if (titleEl) titleEl.textContent = en ? "Gemini Quota Relay" : "Gemini 额度中继";
  const toggleLabelEl = $("webquota-sync-toggle-label");
  if (toggleLabelEl) {
    toggleLabelEl.textContent = en
      ? "Enable Gemini Quota Relay Sync (off by default; syncs to LingoHub desktop only)"
      : "开启 Gemini 额度中继同步（默认关闭，仅同步至智枢桌面端）";
  }
  const accountsLabelEl = $("webquota-accounts-label");
  if (accountsLabelEl) accountsLabelEl.textContent = en ? "Authuser indices:" : "账号序号：";
  const authInput = $("webquota-authuser-input");
  if (authInput) {
    authInput.placeholder = en ? "Extra authuser (e.g. 1, 2)" : "添加额外账号序号（如 1、2）";
    authInput.disabled = busy;
  }
  const addBtn = $("webquota-authuser-add");
  if (addBtn) {
    addBtn.textContent = en ? "Add" : "添加";
    addBtn.disabled = busy;
  }

  const toggleEl = $("webquota-sync-toggle");
  if (toggleEl) {
    toggleEl.checked = enabled;
    toggleEl.disabled = busy;
  }
  const detailsEl = $("webquota-sync-details");
  if (detailsEl) {
    detailsEl.hidden = !enabled;
  }

  const quickBtn = $("webquota-sync-quick");
  const syncNowBtn = $("webquota-sync-now");
  if (quickBtn) {
    quickBtn.hidden = !collapsed || !enabled;
    quickBtn.disabled = busy;
    quickBtn.textContent = busy ? (en ? "Syncing..." : "同步中…") : (en ? "Sync now" : "立即同步");
  }
  if (syncNowBtn) {
    syncNowBtn.disabled = busy || !enabled;
    syncNowBtn.textContent = busy ? (en ? "Syncing..." : "同步中…") : (en ? "Sync now" : "立即同步");
  }

  const summaryEl = $("webquota-sync-summary");
  if (summaryEl) {
    if (!enabled) {
      summaryEl.dataset.state = "stopped";
      summaryEl.textContent = en ? "Off" : "已关闭";
    } else if (busy) {
      summaryEl.dataset.state = "starting";
      summaryEl.textContent = en ? "Syncing..." : "同步中…";
    } else if (st.ok === true) {
      summaryEl.dataset.state = "running";
      summaryEl.textContent = en ? "Synced" : "已同步";
    } else if (st.ok === false) {
      summaryEl.dataset.state = "error";
      summaryEl.textContent = en ? "Sync failed" : "同步异常";
    } else {
      summaryEl.dataset.state = "stopped";
      summaryEl.textContent = en ? "Enabled" : "已开启";
    }
  }

  const listEl = $("webquota-accounts-list");
  if (listEl) {
    listEl.replaceChildren();
    for (const idx of accounts) {
      const chip = document.createElement("span");
      chip.className = "prefix-chip";
      const textSpan = document.createElement("span");
      textSpan.textContent = idx === 0 ? (en ? "0 (default)" : "0（默认）") : String(idx);
      chip.append(textSpan);
      if (idx !== 0 || accounts.length > 1) {
        const delBtn = document.createElement("button");
        delBtn.type = "button";
        delBtn.className = "prefix-del";
        delBtn.disabled = busy;
        delBtn.textContent = "×";
        delBtn.setAttribute("aria-label", en ? `Remove authuser ${idx}` : `移除账号序号 ${idx}`);
        delBtn.addEventListener("click", async () => {
          if (state.webquotaSyncBusy) return;
          const remaining = accounts.filter((a) => a !== idx);
          state.webquotaSyncBusy = true;
          renderWebQuotaSyncCard();
          try {
            state.webquotaSyncState = await setWebQuotaSyncConfig({
              accounts: remaining.length > 0 ? remaining : [0],
            });
          } catch (err) {
            showToast(err?.message || (en ? "Failed to update accounts" : "更新账号序号失败"), "error");
          } finally {
            state.webquotaSyncBusy = false;
            renderWebQuotaSyncCard();
          }
        });
        chip.append(delBtn);
      }
      listEl.append(chip);
    }
  }

  const statusEl = $("webquota-sync-status");
  if (statusEl) {
    if (!enabled) {
      statusEl.textContent = en ? "Sync is turned off" : "同步已关闭";
    } else if (busy) {
      statusEl.textContent = en ? "Syncing session status..." : "正在同步登录状态…";
    } else if (st.lastSyncAt) {
      const clock = formatSyncClock(st.lastSyncAt);
      const okCount = Array.isArray(st.items) ? st.items.filter((i) => i.ok).length : 0;
      if (st.ok) {
        statusEl.textContent = en
          ? `Last synced at ${clock} · ${okCount} account(s)`
          : `上次同步 ${clock} · 成功 ${okCount}/${accounts.length} 个账号`;
      } else {
        statusEl.textContent = en
          ? `Last attempt at ${clock} failed`
          : `上次同步（${clock}）未成功`;
      }
    } else {
      statusEl.textContent = en ? "Not synced yet (10 min interval)" : "尚未同步（开启后每 10 分钟自动同步）";
    }
  }

  const hintEl = $("webquota-sync-hint");
  if (hintEl) {
    const hintText = st.error || st.warning || "";
    if (enabled && hintText) {
      hintEl.hidden = false;
      hintEl.textContent = hintText;
    } else {
      hintEl.hidden = true;
      hintEl.textContent = "";
    }
  }
}

async function hasSingleOriginPermission(originPattern) {
  const ext = globalThis.browser ?? globalThis.chrome;
  const perms = ext?.permissions;
  if (!perms?.contains) return false;
  try {
    if (globalThis.browser?.permissions?.contains) {
      return Boolean(await globalThis.browser.permissions.contains({ origins: [originPattern] }));
    }
    return await new Promise((resolve) => {
      try {
        globalThis.chrome.permissions.contains({ origins: [originPattern] }, (granted) => {
          resolve(Boolean(!globalThis.chrome?.runtime?.lastError && granted));
        });
      } catch {
        resolve(false);
      }
    });
  } catch {
    return false;
  }
}

async function requestSingleOriginPermission(originPattern) {
  const ext = globalThis.browser ?? globalThis.chrome;
  const perms = ext?.permissions;
  if (!perms?.request) return false;
  if (globalThis.browser?.permissions?.request) {
    return Boolean(await globalThis.browser.permissions.request({ origins: [originPattern] }));
  }
  return new Promise((resolve, reject) => {
    try {
      globalThis.chrome.permissions.request({ origins: [originPattern] }, (granted) => {
        const lastErr = globalThis.chrome?.runtime?.lastError;
        if (lastErr) reject(new Error(lastErr.message || String(lastErr)));
        else resolve(Boolean(granted));
      });
    } catch (err) {
      reject(err);
    }
  });
}

async function removeSingleOriginPermission(originPattern) {
  const ext = globalThis.browser ?? globalThis.chrome;
  const perms = ext?.permissions;
  if (!perms?.remove) return false;
  try {
    if (globalThis.browser?.permissions?.remove) {
      return Boolean(await globalThis.browser.permissions.remove({ origins: [originPattern] }));
    }
    return await new Promise((resolve) => {
      try {
        globalThis.chrome.permissions.remove({ origins: [originPattern] }, (removed) => {
          resolve(Boolean(!globalThis.chrome?.runtime?.lastError && removed));
        });
      } catch {
        resolve(false);
      }
    });
  } catch {
    return false;
  }
}

function isSharedRequiredOriginPattern(originPattern) {
  const cleaned = String(originPattern ?? "").replace(/\/\*$/, "");
  if (!cleaned) return false;
  try {
    const host = new URL(cleaned).hostname.toLowerCase();
    return host === "gemini.google.com" || host === "google.com" || host.endsWith(".google.com");
  } catch {
    return false;
  }
}

async function removeSingleOriginPermissionWithVerify(originPattern) {
  if (!IS_LIVE || !originPattern) {
    return { attempted: false, apiReturned: false, stillGranted: false, revoked: true, state: "not_applicable" };
  }
  if (isSharedRequiredOriginPattern(originPattern)) {
    return { attempted: false, apiReturned: false, stillGranted: true, revoked: false, state: "shared" };
  }
  const apiReturned = await removeSingleOriginPermission(originPattern);
  const stillGranted = await hasSingleOriginPermission(originPattern);
  if (!stillGranted) {
    return { attempted: true, apiReturned, stillGranted: false, revoked: true, state: "removed" };
  }
  return {
    attempted: true,
    apiReturned,
    stillGranted: true,
    revoked: false,
    state: apiReturned ? "remove_failed" : "retained",
  };
}

async function prewarmActiveTabForPlanBind() {
  try {
    const tabInfo = await getActiveTabForPlanBind();
    const hasPermission = IS_LIVE ? await hasSingleOriginPermission(tabInfo.originPattern) : true;
    state.planBindPrewarm = {
      tabInfo,
      hasPermission,
      updatedAt: Date.now(),
    };
  } catch {
    state.planBindPrewarm = {
      tabInfo: null,
      hasPermission: null,
      updatedAt: Date.now(),
    };
  }
  const bindBtnEl = $("plan-bind-site");
  if (bindBtnEl) {
    const host = state.planBindPrewarm?.tabInfo?.host;
    const en = getLang() === "en";
    bindBtnEl.title = host
      ? (en ? `Auto-sync ${host}` : `自动同步当前站点：${host}`)
      : (en ? "Bind active console site for 5-min auto-sync" : "绑定当前控制台站点，每 5 分钟自动静默同步");
  }
}

function formatUnbindPermissionToast(label, permResult, schedulePending, en) {
  const timerNote = schedulePending
    ? (en ? " (timer update pending)" : "（定时任务状态待确认）")
    : "";
  if (!IS_LIVE || permResult.state === "not_applicable") {
    return en
      ? `Stopped syncing ${label}${timerNote}`
      : `已停采「${label}」${timerNote}`;
  }
  if (permResult.state === "removed") {
    return en
      ? `Stopped syncing ${label} and revoked site permission${timerNote}`
      : `已停采「${label}」并已撤销站点权限${timerNote}`;
  }
  if (permResult.state === "shared") {
    return en
      ? `Stopped syncing ${label} (shared browser permission kept)${timerNote}`
      : `已停采「${label}」（该站点权限与其他功能共用，已保留）${timerNote}`;
  }
  return en
    ? `Stopped syncing ${label} (site permission still retained or revoke failed)${timerNote}`
    : `已停采「${label}」（站点权限仍保留或撤权失败）${timerNote}`;
}

function renderPlanSyncCard() {
  const card = $("plan-sync-card");
  if (!card) return;
  const en = getLang() === "en";
  const ps = state.planSyncState;
  const isLoading = ps.status === "loading";
  const bindBusy = Boolean(state.planBindBusy);
  const boundSites = Array.isArray(state.planBoundSites) ? state.planBoundSites : [];

  const titleEl = $("plan-sync-title");
  if (titleEl) titleEl.textContent = en ? "Site Plan Sync" : "全站套餐同步";

  const btnEl = $("plan-sync-now");
  if (btnEl) {
    btnEl.disabled = isLoading || bindBusy;
    btnEl.textContent = isLoading
      ? (en ? "Syncing…" : "同步中…")
      : (en ? "Sync Page" : "同步当前页");
  }

  const bindBtnEl = $("plan-bind-site");
  if (bindBtnEl) {
    bindBtnEl.disabled = isLoading || bindBusy;
    bindBtnEl.textContent = bindBusy
      ? (en ? "Binding…" : "绑定中…")
      : (en ? "Auto-Sync Site" : "自动同步此站");
  }

  const badgeEl = $("plan-sync-badge");
  if (badgeEl) {
    if (isLoading || bindBusy) {
      badgeEl.dataset.state = "starting";
      badgeEl.textContent = en ? "Syncing…" : "同步中…";
    } else if (ps.status === "success") {
      badgeEl.dataset.state = "running";
      badgeEl.textContent = en ? "Synced" : "已同步";
    } else if (ps.status === "error") {
      badgeEl.dataset.state = "error";
      badgeEl.textContent = en ? "Failed" : "同步失败";
    } else if (boundSites.length > 0) {
      badgeEl.dataset.state = "running";
      badgeEl.textContent = en ? `${boundSites.length} bound` : `已绑 ${boundSites.length} 站`;
    } else {
      badgeEl.dataset.state = "stopped";
      badgeEl.textContent = en ? "Ready" : "待同步";
    }
  }

  const resultEl = $("plan-sync-result");
  if (resultEl) {
    resultEl.dataset.state = ps.status;
    if (isLoading) {
      resultEl.textContent = en
        ? "Reading active tab quota and pushing to LingoHub…"
        : "正在读取当前页套餐额度并安全推送到智枢…";
    } else if (ps.status === "success") {
      const clock = ps.updatedAt ? formatSyncClock(ps.updatedAt) : "";
      const prefix = clock ? `[${clock}] ` : "";
      resultEl.textContent = `${prefix}${ps.summary}`;
    } else if (ps.status === "error") {
      resultEl.textContent = ps.error || (en ? "Failed to sync active tab quota." : "同步当前页套餐额度失败");
    } else {
      resultEl.textContent = en
        ? "Supports New-API, One-API, Sub2API, OpenDesign, SiliconFlow, Bailian, Ark (zero cookies stored)."
        : "支持 New-API / One-API / Sub2API / OpenDesign / 硅基流动 / 百炼 / 火山方舟（零 Cookie 落盘）";
    }
  }

  const boundSection = $("plan-bound-section");
  const boundTitle = $("plan-bound-title");
  const boundCount = $("plan-bound-count");
  const boundStateEl = $("plan-bound-state");
  const boundList = $("plan-bound-list");
  if (boundTitle) {
    boundTitle.textContent = en ? "Bound Auto-Sync Sites (5 min)" : "已绑定自动同步站点（每 5 分钟）";
  }
  if (boundCount) {
    boundCount.textContent = `${boundSites.length}/16`;
  }
  if (boundSection && boundList) {
    boundSection.hidden = false;
    const boundStatus = state.planBoundStatus || "ready";
    if (boundStateEl) {
      boundStateEl.replaceChildren();
      boundStateEl.removeAttribute("data-tone");
      if (boundStatus === "loading" && boundSites.length === 0) {
        boundStateEl.hidden = false;
        boundStateEl.textContent = en ? "Loading bound sites…" : "正在加载已绑定自动同步站点…";
      } else if (boundStatus === "corrupted") {
        boundStateEl.hidden = false;
        boundStateEl.dataset.tone = "error";
        const preview = state.planBoundRepairPreview;
        const repairBusy = Boolean(state.planBoundRepairBusy);
        const box = document.createElement("div");
        box.className = "plan-bound-repair-box";

        const titleLine = document.createElement("div");
        titleLine.className = "plan-bound-repair-title";
        if (preview) {
          const validCount = Array.isArray(preview.validSites) ? preview.validSites.length : 0;
          const droppedCount = Number(preview.droppedCount) || 0;
          const dupCount = Number(preview.duplicateCount) || 0;
          titleLine.textContent = en
            ? `Bound site store corrupted (auto-sync paused). Recoverable: ${validCount}, invalid: ${droppedCount}, duplicate: ${dupCount}.`
            : `检测到绑定记录损坏（已暂停自动采集）：可保留 ${validCount} 条有效站点，异常 ${droppedCount} 条，重复 ${dupCount} 条。`;
        } else {
          titleLine.textContent =
            state.planBoundError ||
            (en
              ? "Bound site store is corrupted. Auto-sync is paused."
              : "站点绑定记录已损坏，已暂停自动采集，请先修复。");
        }
        box.append(titleLine);

        if (preview && Array.isArray(preview.validSites) && preview.validSites.length > 0) {
          const previewList = document.createElement("div");
          previewList.className = "plan-bound-repair-list";
          const labels = preview.validSites.map((s) => s.label || s.origin).join("、");
          previewList.textContent = en ? `Valid sites: ${labels}` : `可保留有效站点：${labels}`;
          box.append(previewList);
        }

        const btnRow = document.createElement("div");
        btnRow.className = "plan-bound-repair-actions";

        const runRepair = async (mode) => {
          if (state.planBoundRepairBusy) return;
          const ver = state.planBoundRepairPreview?.version;
          if (!ver) {
            await refreshBoundPlanSites(true);
            return;
          }
          state.planBoundRepairBusy = true;
          renderPlanSyncCard();
          try {
            const resp = await applyBoundPlanSitesRepair({ version: ver, mode });
            state.planBoundSites = Array.isArray(resp?.sites) ? resp.sites : [];
            state.planBoundStatus = "ready";
            state.planBoundError = "";
            state.planBoundRepairPreview = null;
            state.planBoundResetConfirm = false;
            const timerNote = resp?.schedulePending
              ? (en ? " Timer update pending." : "（定时任务待恢复）")
              : "";
            showToast(
              mode === "reset_all"
                ? (en ? `Bound site list reset.${timerNote}` : `已清空并重置绑定站点列表${timerNote}`)
                : (en ? `Repaired bound sites (${state.planBoundSites.length} kept).${timerNote}` : `已保留 ${state.planBoundSites.length} 个有效站点并完成修复${timerNote}`)
            );
          } catch (err) {
            if (err?.code === "repair_stale") {
              state.planBoundResetConfirm = false;
              try {
                state.planBoundRepairPreview = await previewBoundPlanSitesRepair();
              } catch {}
              showToast(
                en
                  ? "Store changed during preview. Preview refreshed; please confirm again."
                  : "绑定记录已变化，已刷新修复预览，请重新确认",
                "error"
              );
            } else {
              showToast(err?.message || (en ? "Repair failed" : "修复失败"), "error");
            }
          } finally {
            state.planBoundRepairBusy = false;
            renderPlanSyncCard();
          }
        };

        const keepBtn = document.createElement("button");
        keepBtn.type = "button";
        keepBtn.className = "plan-bound-mini-btn";
        keepBtn.disabled = repairBusy || !preview;
        keepBtn.textContent = repairBusy ? "…" : (en ? "Keep Valid & Repair" : "保留有效项修复");
        keepBtn.addEventListener("click", () => runRepair("keep_valid"));
        btnRow.append(keepBtn);

        if (!state.planBoundResetConfirm) {
          const resetBtn = document.createElement("button");
          resetBtn.type = "button";
          resetBtn.className = "plan-bound-mini-btn danger";
          resetBtn.disabled = repairBusy || !preview;
          resetBtn.textContent = en ? "Reset All" : "全部清空重置";
          resetBtn.addEventListener("click", () => {
            state.planBoundResetConfirm = true;
            renderPlanSyncCard();
          });
          btnRow.append(resetBtn);
        } else {
          const confirmResetBtn = document.createElement("button");
          confirmResetBtn.type = "button";
          confirmResetBtn.className = "plan-bound-mini-btn danger";
          confirmResetBtn.disabled = repairBusy;
          confirmResetBtn.textContent = repairBusy
            ? "…"
            : (en ? "Confirm Reset All" : "确认全部清空重置");
          confirmResetBtn.addEventListener("click", () => runRepair("reset_all"));

          const cancelResetBtn = document.createElement("button");
          cancelResetBtn.type = "button";
          cancelResetBtn.className = "plan-bound-mini-btn";
          cancelResetBtn.disabled = repairBusy;
          cancelResetBtn.textContent = en ? "Cancel" : "取消";
          cancelResetBtn.addEventListener("click", () => {
            state.planBoundResetConfirm = false;
            renderPlanSyncCard();
          });
          btnRow.append(confirmResetBtn, cancelResetBtn);
        }

        box.append(btnRow);
        boundStateEl.append(box);
      } else if (boundStatus === "error") {
        boundStateEl.hidden = false;
        boundStateEl.dataset.tone = "error";
        const errSpan = document.createElement("span");
        errSpan.textContent =
          state.planBoundError || (en ? "Failed to load bound sites." : "加载已绑定站点失败");
        const retryBtn = document.createElement("button");
        retryBtn.type = "button";
        retryBtn.className = "plan-bound-mini-btn";
        retryBtn.textContent = en ? "Retry" : "重试";
        retryBtn.addEventListener("click", () => {
          refreshBoundPlanSites(true);
        });
        boundStateEl.append(errSpan, retryBtn);
      } else if (boundSites.length === 0) {
        boundStateEl.hidden = false;
        boundStateEl.textContent = en
          ? "No bound sites yet. Open a relay or console tab and click Auto-Sync Site for 5-min silent updates."
          : "尚未绑定自动同步站点；打开中转站或控制台后点「自动同步此站」，打开页面时每 5 分钟自动静默更新。";
      } else {
        boundStateEl.hidden = true;
      }
    }

    boundList.hidden = boundSites.length === 0 || boundStatus === "error" || boundStatus === "corrupted";
    boundList.replaceChildren();
    for (const site of boundSites) {
      const li = document.createElement("li");
      li.className = "plan-bound-item";

      const info = document.createElement("div");
      info.className = "plan-bound-info";

      const labelEl = document.createElement("span");
      labelEl.className = "plan-bound-label";
      labelEl.textContent = site.label || site.origin;
      labelEl.title = site.consoleUrl || site.origin;

      const metaEl = document.createElement("span");
      metaEl.className = "plan-bound-meta";
      const syncingThis = state.planBoundSyncingOrigins.has(site.origin);
      if (syncingThis) {
        metaEl.textContent = en ? "Syncing…" : "同步中…";
      } else if (site.lastError) {
        metaEl.dataset.tone = "error";
        metaEl.textContent = site.lastError;
      } else if (site.lastSummary) {
        metaEl.dataset.tone = "ok";
        const clock = site.lastSyncedAt ? `[${formatSyncClock(site.lastSyncedAt)}] ` : "";
        metaEl.textContent = `${clock}${site.lastSummary}`;
      } else {
        metaEl.textContent = en ? "Waiting for open console tab" : "已绑定，打开控制台页自动静默同步";
      }

      info.append(labelEl, metaEl);

      const actions = document.createElement("div");
      actions.className = "plan-bound-item-actions";

      const syncOneBtn = document.createElement("button");
      syncOneBtn.type = "button";
      syncOneBtn.className = "plan-bound-mini-btn";
      syncOneBtn.disabled = syncingThis || bindBusy;
      syncOneBtn.textContent = syncingThis ? "…" : (en ? "Sync" : "同步");
      syncOneBtn.addEventListener("click", async () => {
        if (state.planBoundSyncingOrigins.has(site.origin)) return;
        state.planBoundSyncingOrigins.add(site.origin);
        renderPlanSyncCard();
        try {
          const resp = await syncBoundPlanSite(site.origin);
          if (Array.isArray(resp?.sites)) {
            state.planBoundSites = resp.sites;
            state.planBoundStatus = "ready";
            state.planBoundError = "";
          }
          if (resp?.skipped && resp.reason === "no_open_tab") {
            showToast(
              en
                ? "No open tab for this console. It will sync automatically once opened."
                : "未检测到已打开的该站标签页，打开控制台后将自动静默同步"
            );
          } else if (resp?.skipped && resp.reason === "binding_revoked") {
            const permNote =
              resp.permissionState === "removed"
                ? (en ? " and revoked site permission" : "并已撤销站点权限")
                : (en ? " (site permission still retained)" : "（站点权限仍保留）");
            showToast(
              en
                ? `Desktop revoked ${site.label}; stopped syncing${permNote}.`
                : `桌面端已撤销「${site.label}」，已停止采集${permNote}`
            );
          } else if (resp?.ok) {
            showToast(en ? `Synced ${site.label}` : `已同步 ${site.label}`);
          } else {
            showToast(resp?.error || (en ? "Sync failed" : "同步失败"), "error");
          }
        } catch (err) {
          showToast(err?.message || (en ? "Sync failed" : "同步失败"), "error");
        } finally {
          state.planBoundSyncingOrigins.delete(site.origin);
          renderPlanSyncCard();
        }
      });

      const unbindBtn = document.createElement("button");
      unbindBtn.type = "button";
      unbindBtn.className = "plan-bound-mini-btn danger";
      unbindBtn.disabled = syncingThis || bindBusy;
      unbindBtn.textContent = en ? "Unbind" : "解绑";
      unbindBtn.addEventListener("click", async () => {
        if (state.planBoundSyncingOrigins.has(site.origin)) return;
        state.planBoundSyncingOrigins.add(site.origin);
        renderPlanSyncCard();
        try {
          const resp = await unbindPlanSite(site.origin);
          if (Array.isArray(resp?.sites)) {
            state.planBoundSites = resp.sites;
          } else {
            state.planBoundSites = state.planBoundSites.filter((s) => s.origin !== site.origin);
          }
          state.planBoundStatus = "ready";
          state.planBoundError = "";
          const permResult = await removeSingleOriginPermissionWithVerify(
            site.origin ? `${site.origin}/*` : ""
          );
          showToast(
            formatUnbindPermissionToast(site.label || site.origin, permResult, Boolean(resp?.schedulePending), en)
          );
          prewarmActiveTabForPlanBind().catch(() => null);
        } catch (err) {
          showToast(err?.message || (en ? "Unbind failed" : "解绑失败"), "error");
        } finally {
          state.planBoundSyncingOrigins.delete(site.origin);
          renderPlanSyncCard();
        }
      });

      actions.append(syncOneBtn, unbindBtn);
      li.append(info, actions);
      boundList.append(li);
    }
  }
}

async function refreshBoundPlanSites(showLoading = false) {
  if (showLoading || (state.planBoundStatus === "loading" && state.planBoundSites.length === 0)) {
    state.planBoundStatus = "loading";
    state.planBoundError = "";
    renderPlanSyncCard();
  }
  try {
    state.planBoundSites = await listBoundPlanSites();
    state.planBoundStatus = "ready";
    state.planBoundError = "";
    state.planBoundRepairPreview = null;
    state.planBoundResetConfirm = false;
  } catch (err) {
    if (err?.code === "corrupted_store") {
      state.planBoundStatus = "corrupted";
      state.planBoundError =
        err?.message || (getLang() === "en" ? "Bound site store is corrupted." : "站点绑定记录已损坏，请先修复");
      state.planBoundResetConfirm = false;
      try {
        state.planBoundRepairPreview = await previewBoundPlanSitesRepair();
      } catch {
        state.planBoundRepairPreview = null;
      }
    } else {
      state.planBoundStatus = "error";
      state.planBoundError =
        err?.message || (getLang() === "en" ? "Failed to load bound sites." : "加载已绑定站点失败");
      state.planBoundRepairPreview = null;
    }
  }
  renderPlanSyncCard();
}

async function refreshWebQuotaSyncState() {
  try {
    state.webquotaSyncState = await getWebQuotaSyncState();
  } catch {
    // Keep existing state if background is unreachable during transient wakeup
  }
  renderWebQuotaSyncCard();
}

function renderAll() {
  const activeEl = document.activeElement;
  const keepNoteFocus = activeEl?.dataset?.noteInput === "1";
  const selStart = keepNoteFocus ? activeEl.selectionStart : null;
  const selEnd = keepNoteFocus ? activeEl.selectionEnd : null;

  updateHeaderAndBanners();
  renderDesktopBar();
  renderWebQuotaSyncCard();
  renderPlanSyncCard();
  renderApprovalsPanel($("panel-approvals"), state, handlers);
  renderPermissionsPanel($("panel-permissions"), state, handlers);
  renderOverviewPanel($("panel-overview"), state, handlers);
  renderActivityPanel($("panel-activity"), state, handlers);

  if (keepNoteFocus) {
    const nextInput = document.querySelector('[data-note-input="1"]');
    if (nextInput && !nextInput.disabled) {
      nextInput.focus();
      if (selStart !== null && selEnd !== null) {
        try {
          nextInput.setSelectionRange(selStart, selEnd);
        } catch {}
      }
    }
  }
}

async function refreshAll(resetDraft = false, silent = false) {
  if (state.loading) return;
  state.loading = true;
  if (!silent) {
    $("refresh-btn").disabled = true;
    $("service-pill").dataset.state = "loading";
    $("service-label").textContent = t("topbar.refreshing");
  }

  try {
    const [dash, deskInfo] = await Promise.all([
      getDashboard(),
      IS_DESKTOP ? getDesktopInfo().catch(() => null) : Promise.resolve(null),
      refreshWebQuotaSyncState().catch(() => null),
      refreshBoundPlanSites().catch(() => null),
    ]);
    if (deskInfo) {
      state.desktopInfo = deskInfo;
      if (typeof deskInfo.alwaysOnTop === "boolean") state.alwaysOnTop = deskInfo.alwaysOnTop;
      syncDesktopFormFromInfo(deskInfo, false);
    }
    if (dash?.uiLanguage) {
      syncLangFromDashboard(dash.uiLanguage);
    }
    if (
      IS_LIVE &&
      dash?.capabilities?.plan_sync_v2 &&
      Array.isArray(dash?.plan_revocations) &&
      dash.plan_revocations.length > 0
    ) {
      const rec = await reconcilePlanRevocations(dash).catch(() => null);
      if (rec && Array.isArray(rec.sites)) {
        state.planBoundSites = rec.sites;
        state.planBoundStatus = "ready";
        state.planBoundError = "";
      }
    }
    prewarmActiveTabForPlanBind().catch(() => null);
    state.dashboard = dash;
    state.transportError = null;
    state.transportCode = null;

    const [appRes, actRes] = await Promise.all([
      listApprovals().catch((err) => ({ items: [], error: err })),
      listActivity(null).catch((err) => ({ items: [], nextCursor: null, error: err })),
    ]);

    state.approvals = appRes.items ?? [];
    state.approvalsUnsupported = Boolean(appRes.unsupported);
    state.approvalsError =
      appRes.error && dash.enforcement === "active"
        ? appRes.error.message || t("panel.fetchApprovalsFailed")
        : null;
    const freshActivities = actRes.items ?? [];
    if (silent && state.activities.length > freshActivities.length && state.activeTab === "activity") {
      const seen = new Set(freshActivities.map((a) => a.id));
      state.activities = [...freshActivities, ...state.activities.filter((a) => !seen.has(a.id))];
    } else {
      state.activities = freshActivities;
      state.activityNextCursor = actRes.nextCursor ?? null;
    }
    state.activityUnsupported = Boolean(actRes.unsupported);
    state.activityError =
      actRes.error && dash.enforcement === "active"
        ? actRes.error.message || t("panel.fetchActivityFailed")
        : null;

    syncPolicySelection(resetDraft);
    ensureRunningPoll();
  } catch (error) {
    state.transportError = error?.message || t("panel.transportError");
    state.transportCode = error?.code || "transport";
    state.dashboard = null;
    state.approvals = [];
    state.activities = [];
    state.activityNextCursor = null;
  } finally {
    state.loading = false;
    if (!silent) $("refresh-btn").disabled = false;
    renderAll();
  }
}

function startLiveSync() {
  if (!IS_LIVE || liveSyncTimer) return;
  liveSyncTimer = setInterval(() => {
    if (
      (!IS_DESKTOP && document.hidden) ||
      state.loading ||
      state.decidingIds.size > 0 ||
      state.policySaveState === "saving"
    ) {
      return;
    }
    refreshAll(false, true);
  }, IS_DESKTOP ? 1800 : 3000);
}

async function setupPreviewBar() {
  const bar = $("preview-bar");
  if (IS_LIVE) {
    bar.hidden = true;
    return;
  }
  const scenarios = await getPreviewScenarios();
  const select = $("scenario-select");
  const current = getPreviewScenario();
  for (const sc of scenarios) {
    const opt = document.createElement("option");
    opt.value = sc.id;
    opt.textContent = sc.label;
    if (sc.id === current) opt.selected = true;
    select.append(opt);
  }
  select.addEventListener("change", async () => {
    await setPreviewScenario(select.value);
    state.policySaveState = "idle";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    state.expandedActivityIds.clear();
    if (select.value === "denied" || select.value === "expired") {
      state.approvalFilter = "all";
      setActiveTab("approvals");
    } else if (select.value === "pending" || select.value === "with_godot_plugin") {
      state.approvalFilter = "pending";
      setActiveTab("approvals");
    } else if (select.value === "not_installed" || select.value === "conflict") {
      setActiveTab("permissions");
    } else if (select.value === "empty" || select.value === "offline" || select.value === "host_missing") {
      setActiveTab("overview");
    }
    await refreshAll(true);
  });
  bar.hidden = false;
}

function setupControls() {
  let savedTheme = "auto";
  try {
    const stored = localStorage.getItem("lingohub_gemini_theme");
    if (THEME_CYCLE.includes(stored)) savedTheme = stored;
  } catch {}
  applyTheme(savedTheme);

  $("theme-toggle").addEventListener("click", () => {
    const idx = THEME_CYCLE.indexOf(state.theme);
    const next = THEME_CYCLE[(idx + 1) % THEME_CYCLE.length];
    applyTheme(next);
  });

  $("lang-toggle")?.addEventListener("click", async () => {
    const idx = LANG_CYCLE.indexOf(getLangPref());
    const next = LANG_CYCLE[(idx + 1) % LANG_CYCLE.length];
    setLangPref(next);
    applyDomI18n();
    renderLangButton();
    renderAll();
    const currentName = next === "auto" ? t("lang.auto") : next === "en" ? "English" : "简体中文";
    try {
      const res = await setLanguage(next);
      if (res?.uiLanguage) syncLangFromDashboard(res.uiLanguage);
      applyDomI18n();
      renderLangButton();
      renderAll();
      showToast(t("lang.saved", { current: currentName }));
    } catch (err) {
      showToast(err?.message || t("lang.saveFailed"), "error");
    }
  });

  onLangChange(() => {
    applyDomI18n();
    renderLangButton();
    renderAll();
  });
  loadCachedLangPref().then(() => {
    applyDomI18n();
    renderLangButton();
  });

  $("refresh-btn").addEventListener("click", () => refreshAll(false));
  $("pending-callout").addEventListener("click", () => setActiveTab("approvals", true));

  try {
    state.webquotaSyncCollapsed = localStorage.getItem("lingohub_webquota_sync_collapsed") === "1";
  } catch {}

  const toggleSyncCardCollapse = () => {
    state.webquotaSyncCollapsed = !state.webquotaSyncCollapsed;
    try {
      localStorage.setItem("lingohub_webquota_sync_collapsed", state.webquotaSyncCollapsed ? "1" : "0");
    } catch {}
    renderWebQuotaSyncCard();
  };
  $("webquota-sync-collapse")?.addEventListener("click", toggleSyncCardCollapse);
  $("webquota-sync-collapse-label")?.addEventListener("click", toggleSyncCardCollapse);

  const runManualWebQuotaSync = async () => {
    if (state.webquotaSyncBusy) return;
    const en = getLang() === "en";
    state.webquotaSyncBusy = true;
    renderWebQuotaSyncCard();
    try {
      state.webquotaSyncState = await syncWebQuotaNow();
      if (state.webquotaSyncState?.ok) {
        showToast(en ? "Web quota session synced" : "网页额度登录状态已同步");
      } else if (state.webquotaSyncState?.error) {
        showToast(state.webquotaSyncState.error, "error");
      }
    } catch (err) {
      showToast(err?.message || (en ? "Sync failed" : "同步失败"), "error");
    } finally {
      state.webquotaSyncBusy = false;
      renderWebQuotaSyncCard();
    }
  };

  $("webquota-sync-toggle")?.addEventListener("change", async (event) => {
    const enabled = Boolean(event.target?.checked);
    const en = getLang() === "en";
    if (state.webquotaSyncBusy) return;
    state.webquotaSyncBusy = true;
    renderWebQuotaSyncCard();
    try {
      state.webquotaSyncState = await setWebQuotaSyncConfig({ enabled });
      if (enabled) {
        state.webquotaSyncState = await syncWebQuotaNow();
        if (state.webquotaSyncState?.ok) {
          showToast(en ? "Gemini quota relay sync enabled and synced" : "已开启 Gemini 额度中继并完成首次同步");
        }
      } else {
        showToast(en ? "Gemini quota relay sync disabled" : "已关闭 Gemini 额度中继同步");
      }
    } catch (err) {
      showToast(err?.message || (en ? "Failed to update sync setting" : "更新同步开关失败"), "error");
    } finally {
      state.webquotaSyncBusy = false;
      renderWebQuotaSyncCard();
    }
  });

  $("webquota-account-form")?.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (state.webquotaSyncBusy) return;
    const en = getLang() === "en";
    const input = $("webquota-authuser-input");
    const rawVal = String(input?.value ?? "").trim();
    const parsed = Number.parseInt(rawVal, 10);
    if (!Number.isInteger(parsed) || parsed < 0 || parsed > 99) {
      showToast(en ? "Enter an integer index between 0 and 99" : "请输入 0–99 的整数账号序号", "error");
      return;
    }
    const existing = Array.isArray(state.webquotaSyncState?.accounts) ? state.webquotaSyncState.accounts : [0];
    if (existing.includes(parsed)) {
      if (input) input.value = "";
      return;
    }
    state.webquotaSyncBusy = true;
    renderWebQuotaSyncCard();
    try {
      state.webquotaSyncState = await setWebQuotaSyncConfig({ accounts: [...existing, parsed] });
      if (input) input.value = "";
    } catch (err) {
      showToast(err?.message || (en ? "Failed to add account" : "添加账号序号失败"), "error");
    } finally {
      state.webquotaSyncBusy = false;
      renderWebQuotaSyncCard();
    }
  });

  $("webquota-sync-now")?.addEventListener("click", runManualWebQuotaSync);
  $("webquota-sync-quick")?.addEventListener("click", (event) => {
    event.stopPropagation();
    runManualWebQuotaSync();
  });

  $("plan-sync-now")?.addEventListener("click", async () => {
    if (state.planSyncState.status === "loading") return;
    const en = getLang() === "en";
    state.planSyncState = {
      status: "loading",
      summary: "",
      error: "",
      updatedAt: null,
    };
    renderPlanSyncCard();
    try {
      const res = await syncActiveTabPlanQuota();
      state.planSyncState = {
        status: "success",
        summary: res?.summary || (en ? "Synced to LingoHub" : "已同步到本机智枢"),
        error: "",
        updatedAt: res?.updated_at_ms || Date.now(),
      };
      showToast(en ? "Plan quota synced to LingoHub" : "套餐额度已同步到智枢");
    } catch (err) {
      const msg = err?.message || (en ? "Failed to sync current page quota" : "同步当前页套餐额度失败");
      state.planSyncState = {
        status: "error",
        summary: "",
        error: msg,
        updatedAt: null,
      };
      showToast(msg, "error");
    } finally {
      renderPlanSyncCard();
    }
  });

  const prewarmExt = globalThis.browser ?? globalThis.chrome;
  window.addEventListener("focus", () => {
    prewarmActiveTabForPlanBind().catch(() => null);
  });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) prewarmActiveTabForPlanBind().catch(() => null);
  });
  $("plan-bind-site")?.addEventListener("pointerenter", () => {
    prewarmActiveTabForPlanBind().catch(() => null);
  });
  $("plan-bind-site")?.addEventListener("focus", () => {
    prewarmActiveTabForPlanBind().catch(() => null);
  });
  try {
    prewarmExt?.tabs?.onActivated?.addListener?.(() => {
      prewarmActiveTabForPlanBind().catch(() => null);
    });
    prewarmExt?.tabs?.onUpdated?.addListener?.((_tabId, changeInfo, tab) => {
      if (changeInfo?.status === "complete" && tab?.active) {
        prewarmActiveTabForPlanBind().catch(() => null);
      }
    });
  } catch {}

  $("plan-bind-site")?.addEventListener("click", async () => {
    if (state.planBindBusy || state.planSyncState.status === "loading") return;
    const en = getLang() === "en";
    if (state.planBoundStatus === "corrupted") {
      showToast(
        en
          ? "Bound site store is corrupted. Repair it before adding new sites."
          : "绑定记录存在损坏，请先在下方完成修复后再绑定新站点",
        "error"
      );
      return;
    }

    // Firefox 用户手势约束：在任何 await 之前，基于预热缓存同步发起 permissions.request
    const prewarm = state.planBindPrewarm;
    const prewarmTab = prewarm?.tabInfo || null;
    const prewarmPattern = prewarmTab?.originPattern || "";
    const cachedSites = Array.isArray(state.planBoundSites) ? state.planBoundSites : [];
    const cachedAtCap =
      state.planBoundStatus === "ready" &&
      Boolean(prewarmTab?.origin) &&
      !cachedSites.some((s) => s.origin === prewarmTab.origin) &&
      cachedSites.length >= 16;
    if (cachedAtCap) {
      showToast(
        en
          ? "Maximum 16 bound auto-sync sites reached. Unbind an unused site first."
          : "最多支持绑定 16 个自动同步站点，请先解绑不常用站点后再试",
        "error"
      );
      return;
    }

    let requestedOriginPattern = "";
    let permissionRequestPromise = null;
    if (IS_LIVE && prewarmPattern && prewarm.hasPermission === false) {
      requestedOriginPattern = prewarmPattern;
      permissionRequestPromise = requestSingleOriginPermission(prewarmPattern);
    }

    state.planBindBusy = true;
    renderPlanSyncCard();
    let newlyGrantedOriginPattern = "";
    try {
      if (permissionRequestPromise) {
        const granted = await permissionRequestPromise;
        if (!granted) {
          throw new Error(
            en ? "Permission declined; auto-sync binding cancelled." : "未授予该站点权限，已取消自动同步绑定"
          );
        }
        newlyGrantedOriginPattern = requestedOriginPattern;
      }

      // 授权后（或预热缺失时）复核当前活动标签页与 origin，改站即停
      const tabInfo = await getActiveTabForPlanBind();
      if (requestedOriginPattern && tabInfo.originPattern !== requestedOriginPattern) {
        throw new Error(
          en
            ? "Active tab changed during permission prompt; binding cancelled."
            : "授权期间目标站点已变更，已取消自动同步绑定"
        );
      }

      // 复核绑定列表健康状态与 16 站上限
      const existingSites = await listBoundPlanSites();
      state.planBoundSites = existingSites;
      state.planBoundStatus = "ready";
      state.planBoundError = "";
      const alreadyBound = existingSites.some((s) => s.origin === tabInfo.origin);
      if (!alreadyBound && existingSites.length >= 16) {
        throw new Error(
          en
            ? "Maximum 16 bound auto-sync sites reached. Unbind an unused site first."
            : "最多支持绑定 16 个自动同步站点，请先解绑不常用站点后再试"
        );
      }

      if (IS_LIVE && !requestedOriginPattern) {
        const hadPermissionBefore = await hasSingleOriginPermission(tabInfo.originPattern);
        if (!hadPermissionBefore) {
          state.planBindPrewarm = { tabInfo, hasPermission: false, updatedAt: Date.now() };
          let granted = false;
          try {
            granted = await requestSingleOriginPermission(tabInfo.originPattern);
          } catch (permErr) {
            const msg = String(permErr?.message ?? permErr ?? "");
            if (/user input|gesture/i.test(msg)) {
              throw new Error(
                en
                  ? `Target site ${tabInfo.host} is ready. Click Auto-Sync Site once more to confirm permission.`
                  : `已定位目标站点「${tabInfo.host}」，请再次点击「自动同步此站」确认浏览器授权`
              );
            }
            throw permErr;
          }
          if (!granted) {
            throw new Error(
              en ? "Permission declined; auto-sync binding cancelled." : "未授予该站点权限，已取消自动同步绑定"
            );
          }
          newlyGrantedOriginPattern = tabInfo.originPattern;
          // 授权后再次复核活动标签页，改站即停
          const verifiedAfterGrant = await getActiveTabForPlanBind();
          if (verifiedAfterGrant.origin !== tabInfo.origin) {
            throw new Error(
              en
                ? "Active tab changed during permission prompt; binding cancelled."
                : "授权期间目标站点已变更，已取消自动同步绑定"
            );
          }
        }
      }

      // 拆分副作用：1) 只读预览采集（绝不提前向桌面推送）
      const previewRes = await previewPlanQuotaForTab(tabInfo);
      if (previewRes.origin && previewRes.origin !== tabInfo.origin) {
        throw new Error(
          en ? "Site origin changed during inspection; binding cancelled." : "采集期间页面来源已变化，已取消绑定"
        );
      }

      // 2) 先落盘绑定（落盘失败不会产生孤儿推送）
      const bindResp = await bindPlanSite({
        id: previewRes.provider_id,
        origin: previewRes.origin || tabInfo.origin,
        consoleUrl: previewRes.console_url || tabInfo.consoleUrl,
        label: previewRes.label || tabInfo.host,
        adapterHint: previewRes.adapter_hint || "generic",
        lastSyncedAt: null,
        lastSummary: "",
        lastError: "",
      });
      // A successful storage commit owns the permission even if scheduling or initial push fails.
      newlyGrantedOriginPattern = "";
      if (Array.isArray(bindResp?.sites)) {
        state.planBoundSites = bindResp.sites;
        state.planBoundStatus = "ready";
        state.planBoundError = "";
      }

      // 3) 再显式向桌面推送首次额度快照（explicit_bind: true）
      const pushResp = await pushBoundPlanSitePayload(
        previewRes.origin || tabInfo.origin,
        previewRes.payload,
        { explicitBind: true }
      );
      if (Array.isArray(pushResp?.sites)) {
        state.planBoundSites = pushResp.sites;
        state.planBoundStatus = "ready";
        state.planBoundError = "";
      }

      if (!pushResp?.ok) {
        const pushErr = pushResp?.error || (en ? "Desktop unreachable" : "桌面端暂不可达");
        const notice = bindResp?.schedulePending
          ? (en
              ? `Site saved. Initial desktop push failed (${pushErr}) and timer setup is pending.`
              : `站点已保存，但首次推送失败（${pushErr}），且定时任务待恢复`)
          : (en
              ? `Site saved. Initial desktop push failed (${pushErr}); will retry automatically.`
              : `站点已保存，但首次推送失败（${pushErr}），待桌面端在线后自动重试`);
        state.planSyncState = {
          status: "error",
          summary: "",
          error: notice,
          updatedAt: null,
        };
        showToast(notice, "error");
        return;
      }

      if (bindResp?.schedulePending) {
        const notice = en
          ? "Site saved and synced once. Timer setup pending."
          : "已绑定并同步一次，定时任务待恢复";
        state.planSyncState = {
          status: "success",
          summary: notice,
          error: "",
          updatedAt: pushResp?.updated_at_ms || previewRes?.collected_at_ms || Date.now(),
        };
        showToast(notice);
        return;
      }

      state.planSyncState = {
        status: "success",
        summary: pushResp?.summary || previewRes?.summary || (en ? "Bound & synced" : "已绑定并完成首次同步"),
        error: "",
        updatedAt: pushResp?.updated_at_ms || previewRes?.collected_at_ms || Date.now(),
      };
      showToast(
        en
          ? `Bound ${previewRes.label} for 5-min silent auto-sync`
          : `已绑定「${previewRes.label}」，打开控制台后每 5 分钟自动静默同步`
      );
    } catch (err) {
      if (err?.code === "corrupted_store") {
        refreshBoundPlanSites(false).catch(() => null);
      }
      let revokeNote = "";
      if (newlyGrantedOriginPattern) {
        const permRevoke = await removeSingleOriginPermissionWithVerify(newlyGrantedOriginPattern);
        if (!permRevoke.revoked && permRevoke.state !== "shared") {
          revokeNote = en
            ? " (site permission may still be retained in browser settings)"
            : "（浏览器站点权限可能仍保留，可在扩展权限中手动收回）";
        }
      }
      const msg = `${err?.message || (en ? "Failed to bind site for auto-sync" : "绑定自动同步失败")}${revokeNote}`;
      state.planSyncState = {
        status: "error",
        summary: "",
        error: msg,
        updatedAt: null,
      };
      showToast(msg, "error");
    } finally {
      state.planBindBusy = false;
      renderPlanSyncCard();
      prewarmActiveTabForPlanBind().catch(() => null);
    }
  });

  if (IS_DESKTOP) {
    try {
      state.desktopBarCollapsed = localStorage.getItem("lingohub_gemini_desktop_bar_collapsed") === "1";
    } catch {}

    const toggleDesktopBar = () => {
      state.desktopBarCollapsed = !state.desktopBarCollapsed;
      try {
        localStorage.setItem("lingohub_gemini_desktop_bar_collapsed", state.desktopBarCollapsed ? "1" : "0");
      } catch {}
      renderDesktopBar();
    };
    $("desktop-bar-toggle")?.addEventListener("click", toggleDesktopBar);
    $("desktop-bar-toggle-label")?.addEventListener("click", toggleDesktopBar);

    let pinBusy = false;
    $("pin-toggle")?.addEventListener("click", async () => {
      if (pinBusy) return;
      pinBusy = true;
      const next = !state.alwaysOnTop;
      try {
        const res = await setAlwaysOnTop(next);
        if (res?.ok !== false) {
          state.alwaysOnTop = Boolean(res?.alwaysOnTop ?? next);
          renderDesktopBar();
          showToast(state.alwaysOnTop ? t("desktop.pinEnabled") : t("desktop.pinDisabled"));
        } else {
          state.alwaysOnTop = Boolean(res?.alwaysOnTop ?? state.alwaysOnTop);
          renderDesktopBar();
          showToast(res?.error || t("desktop.pinFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.pinFailed"), "error");
      } finally {
        pinBusy = false;
      }
    });

    const selectMode = (mode) => {
      state.desktopForm.mode = mode;
      state.desktopFormDirty = true;
      renderDesktopBar();
    };
    $("desktop-mode-tunnel")?.addEventListener("click", () => selectMode("tunnel"));
    $("desktop-mode-serve")?.addEventListener("click", () => selectMode("serve"));

    $("desktop-compat-auth")?.addEventListener("change", (event) => {
      state.desktopForm.authMode = event.target.checked ? "secret-url" : "oauth";
      state.desktopFormDirty = true;
      renderDesktopBar();
    });

    for (const inputId of ["desktop-origin-input", "desktop-token-input", "desktop-port-input"]) {
      $(inputId)?.addEventListener("input", () => {
        state.desktopFormDirty = true;
        renderDesktopBar();
      });
    }

    $("desktop-service-start")?.addEventListener("click", async () => {
      if (state.desktopServiceBusy) return;
      const portText = ($("desktop-port-input")?.value ?? "").trim();
      if (portText) {
        const parsedPort = Number.parseInt(portText, 10);
        if (!Number.isFinite(parsedPort) || parsedPort < 1024 || parsedPort > 65535) {
          showToast(t("desktop.portRangeError"), "error");
          return;
        }
      }
      state.desktopServiceBusy = true;
      renderDesktopBar();
      try {
        const cfg = readDesktopFormConfig();
        const isRunning = state.desktopInfo?.lifecycle === "running" || state.desktopInfo?.lifecycle === "starting";
        const res = isRunning ? await restartDesktopService(cfg) : await startDesktopService(cfg);
        if (res?.ok) {
          state.desktopFormDirty = false;
          showToast(isRunning ? t("desktop.restartingService") : t("desktop.startingServiceMode", { mode: cfg.mode }));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.startServiceFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.startServiceFailed"), "error");
      } finally {
        state.desktopServiceBusy = false;
        renderDesktopBar();
      }
    });

    $("desktop-service-stop")?.addEventListener("click", async () => {
      if (state.desktopServiceBusy) return;
      state.desktopServiceBusy = true;
      renderDesktopBar();
      try {
        const res = await stopDesktopService();
        if (res?.ok) {
          showToast(t("desktop.serviceStopped"));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.stopServiceFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.stopServiceFailed"), "error");
      } finally {
        state.desktopServiceBusy = false;
        renderDesktopBar();
      }
    });

    $("desktop-rotate-secret")?.addEventListener("click", async () => {
      if (state.desktopServiceBusy) return;
      if (
        typeof globalThis.confirm === "function" &&
        !globalThis.confirm(t("desktop.rotateConfirm"))
      ) {
        return;
      }
      state.desktopServiceBusy = true;
      renderDesktopBar();
      try {
        const res = await rotateSecretUrl();
        if (res?.ok) {
          showToast(res.message || t("desktop.rotateDone"));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.rotateFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.rotateFailed"), "error");
      } finally {
        state.desktopServiceBusy = false;
        renderDesktopBar();
      }
    });

    const copyEndpointUrl = async () => {
      const endpoint = $("desktop-endpoint")?.textContent?.trim();
      if (!endpoint || !endpoint.startsWith("http")) return;
      const res = await copyDesktopText(endpoint);
      if (res?.ok) {
        showToast(t("desktop.copiedUrlGuide"));
      } else {
        try {
          await navigator.clipboard.writeText(endpoint);
          showToast(t("desktop.copiedUrl"));
        } catch {
          showToast(t("desktop.copyFailed"), "error");
        }
      }
    };
    $("desktop-copy-endpoint")?.addEventListener("click", copyEndpointUrl);
    $("desktop-quick-copy")?.addEventListener("click", (event) => {
      event.stopPropagation();
      copyEndpointUrl();
    });

    $("desktop-pair-form")?.addEventListener("submit", async (event) => {
      event.preventDefault();
      const input = $("desktop-pair-input");
      const raw = input?.value?.trim() ?? "";
      if (!raw) {
        showToast(t("desktop.pairEmpty"), "error");
        return;
      }
      const btn = $("desktop-pair-submit");
      if (btn) btn.disabled = true;
      try {
        const res = await approveLink(raw);
        if (res?.ok) {
          if (input) input.value = "";
          showToast(res.message || t("desktop.pairApproved"));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.pairInvalid"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.pairFailed"), "error");
      } finally {
        if (btn) btn.disabled = false;
      }
    });

    $("desktop-add-folder")?.addEventListener("click", async () => {
      const btn = $("desktop-add-folder");
      if (btn) btn.disabled = true;
      try {
        const res = await pickFolderAndAdd();
        if (res?.cancelled) return;
        if (res?.ok) {
          showToast(t("desktop.folderAdded", { target: res.projectId || res.path }));
          await refreshAll(true);
          setActiveTab("permissions");
        } else {
          showToast(res?.error || t("desktop.folderAddFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.folderAddFailed"), "error");
      } finally {
        if (btn) btn.disabled = false;
      }
    });

    $("desktop-open-skill")?.addEventListener("click", async () => {
      const res = await openSkillFolder();
      if (!res?.ok) {
        showToast(res?.error || t("desktop.openSkillFailed"), "error");
      }
    });

    $("desktop-stop-call")?.addEventListener("click", async () => {
      const callId = $("desktop-stop-call")?.dataset?.callId;
      if (!callId) return;
      try {
        await stopCall(callId);
        showToast(t("desktop.stopCallSent"));
        await refreshAll(false);
      } catch (err) {
        showToast(err?.message || t("desktop.stopCallFailed"), "error");
      }
    });

    globalThis.__lingohubDesktopFocusApprovals = () => {
      state.approvalFilter = "pending";
      setActiveTab("approvals");
      refreshAll(false, true);
    };

    globalThis.__lingohubDesktopSyncPin = (pinned) => {
      state.alwaysOnTop = Boolean(pinned);
      renderDesktopBar();
    };
  }

  for (const name of TABS) {
    const btn = $(`tab-${name}`);
    btn.addEventListener("click", () => setActiveTab(name));
    btn.addEventListener("keydown", (event) => {
      const idx = TABS.indexOf(name);
      if (event.key === "ArrowRight") {
        event.preventDefault();
        setActiveTab(TABS[(idx + 1) % TABS.length], true);
      } else if (event.key === "ArrowLeft") {
        event.preventDefault();
        setActiveTab(TABS[(idx - 1 + TABS.length) % TABS.length], true);
      } else if (event.key === "Home") {
        event.preventDefault();
        setActiveTab(TABS[0], true);
      } else if (event.key === "End") {
        event.preventDefault();
        setActiveTab(TABS[TABS.length - 1], true);
      }
    });
  }

  document.addEventListener("keydown", (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const tag = event.target?.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
    if (event.key === "r" || event.key === "R") {
      event.preventDefault();
      refreshAll(false);
    }
  });
}

setupControls();
setupPreviewBar().then(() => {
  startCountdownTicker();
  startLiveSync();
  refreshAll(true);
});
