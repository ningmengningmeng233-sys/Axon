// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 智枢侧栏主控逻辑（Firefox sidebar_action 与 Chrome/Edge sidePanel 通用）

import {
  IS_DESKTOP,
  IS_LIVE,
  getDashboard,
  getDesktopInfo,
  getPreviewScenario,
  getPreviewScenarios,
  listActivity,
  listApprovals,
  reconcilePlanRevocations,
  setLanguage,
  setPreviewScenario,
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
import { createDesktopBarController } from "./panel/panel_desktop.js";
import { createEnhancementsController } from "./panel/panel_enhancements.js";
import { createPanelHandlers } from "./panel/panel_handlers.js";
import { $, normalizePolicy, supportsCommandPolicy } from "./panel/panel_helpers.js";
import { createPlanRadarController } from "./panel/panel_plan_radar.js";
import { createWebQuotaController } from "./panel/panel_webquota.js";
import {
  formatRemaining,
  renderActivityPanel,
  renderApprovalsPanel,
  renderOverviewPanel,
  renderPermissionsPanel,
} from "./renderers.js";

const TABS = ["approvals", "permissions", "overview", "activity"];
const THEME_CYCLE = ["auto", "light", "dark"];
const LANG_CYCLE = ["auto", "en", "zh-CN"];

function renderLangButton() {
  const btn = $("lang-toggle");
  const label = $("lang-label");
  if (!btn || !label) return;
  const pref = getLangPref();
  const shortText = t(`lang.short.${pref}`);
  const currentName =
    pref === "auto"
      ? `${t("lang.auto")} (${t(`lang.short.${getLang()}`)})`
      : pref === "en"
        ? "English"
        : "简体中文";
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
  enhancementsConfig: {
    projectDockEnabled: false,
    autoTaskModeEnabled: false,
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

const desktopBar = createDesktopBarController({
  state,
  showToast,
  refreshAll: (...args) => refreshAll(...args),
  setActiveTab: (...args) => setActiveTab(...args),
});
const webQuota = createWebQuotaController({ state, showToast });
const planRadar = createPlanRadarController({ state, showToast });
const enhancements = createEnhancementsController({ state, showToast });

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
    localStorage.setItem("axon_web_bridge_theme", theme);
  } catch {}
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

const handlers = createPanelHandlers({
  state,
  showToast,
  syncPolicySelection,
  updateDirtyFlag,
  setActiveTab,
  ensureRunningPoll,
  renderAll: () => renderAll(),
  refreshAll: (...args) => refreshAll(...args),
});

function renderAll() {
  const activeEl = document.activeElement;
  const keepNoteFocus = activeEl?.dataset?.noteInput === "1";
  const selStart = keepNoteFocus ? activeEl.selectionStart : null;
  const selEnd = keepNoteFocus ? activeEl.selectionEnd : null;

  updateHeaderAndBanners();
  desktopBar.renderDesktopBar();
  webQuota.renderWebQuotaSyncCard();
  planRadar.renderPlanSyncCard();
  enhancements.renderEnhancementsCard();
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
      webQuota.refreshWebQuotaSyncState().catch(() => null),
      planRadar.refreshBoundPlanSites().catch(() => null),
    ]);
    if (deskInfo) {
      state.desktopInfo = deskInfo;
      if (typeof deskInfo.alwaysOnTop === "boolean") state.alwaysOnTop = deskInfo.alwaysOnTop;
      desktopBar.syncDesktopFormFromInfo(deskInfo, false);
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
    planRadar.prewarmActiveTabForPlanBind().catch(() => null);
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
    const stored = localStorage.getItem("axon_web_bridge_theme");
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

  webQuota.setupWebQuotaControls();
  planRadar.setupPlanSyncControls();
  enhancements.setupEnhancementsControls();
  desktopBar.setupDesktopControls();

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
