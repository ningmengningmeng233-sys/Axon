// @ts-check
/// <reference path="./overlay.d.ts" />
// 权限策略规范化、预设构造、策略保存与工作区增删控制器

import { t as tr } from "../i18n.js";

/**
 * 清洗命令白名单前缀数组。
 * @param {unknown} list
 * @returns {string[]}
 */
export function sanitizeCommandPrefixes(list) {
  if (!Array.isArray(list)) return [];
  const seen = new Set();
  /** @type {string[]} */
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

/**
 * 判断当前服务端或策略对象是否支持命令执行权限项。
 * @param {OverlayDashboard | null | undefined} dash
 * @param {Partial<OverlayPolicy> | null | undefined} [rawPolicy]
 * @returns {boolean}
 */
export function supportsCommandPolicy(dash, rawPolicy = null) {
  return Boolean(
    dash?.capabilities?.command ||
      (rawPolicy && typeof rawPolicy === "object" && Object.prototype.hasOwnProperty.call(rawPolicy, "command"))
  );
}

/**
 * 生成默认全拒绝策略对象。
 * @param {string} connectionId
 * @param {OverlayProject | null | undefined} project
 * @param {OverlayPlugin[]} [installedPlugins]
 * @param {boolean} [withCommand]
 * @returns {OverlayPolicy}
 */
export function defaultPolicy(connectionId, project, installedPlugins = [], withCommand = false) {
  /** @type {Record<string, string>} */
  const tasks = {};
  for (const t of project?.tasks ?? []) tasks[t] = "deny";
  /** @type {Record<string, string>} */
  const plugins = {};
  for (const pl of installedPlugins) {
    if (pl?.permissionKey) plugins[pl.permissionKey] = "deny";
  }
  /** @type {OverlayPolicy} */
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

/**
 * 规范化后端返回的策略结构。
 * @param {Partial<OverlayPolicy> | null | undefined} raw
 * @param {string} connectionId
 * @param {OverlayProject | null | undefined} project
 * @param {OverlayPlugin[]} [installedPlugins]
 * @param {boolean} [withCommand]
 * @returns {OverlayPolicy}
 */
export function normalizePolicy(raw, connectionId, project, installedPlugins = [], withCommand = false) {
  const includeCommand = withCommand || Boolean(raw && Object.prototype.hasOwnProperty.call(raw, "command"));
  const base = defaultPolicy(connectionId, project, installedPlugins, includeCommand);
  if (!raw) return base;
  /** @param {unknown} v */
  const pick = (v) => (v === "allow" || v === "ask" || v === "deny" ? v : "deny");
  const allowed = new Set(project?.tasks ?? []);
  const tasks = { ...base.tasks };
  if (raw.tasks && typeof raw.tasks === "object") {
    for (const [k, v] of Object.entries(raw.tasks)) {
      if (allowed.has(k)) tasks[k] = pick(v);
    }
  }
  const allowedPlugins = new Set(installedPlugins.map((pl) => pl?.permissionKey).filter(Boolean));
  const plugins = { ...base.plugins };
  if (raw.plugins && typeof raw.plugins === "object") {
    for (const [k, v] of Object.entries(raw.plugins)) {
      if (allowedPlugins.has(k)) plugins[k] = pick(v);
    }
  }
  /** @type {OverlayPolicy} */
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

/**
 * 构造预设模式策略：审批（读放行其余询问）或自动放行。
 * @param {"approve" | "auto"} mode
 * @param {string} connectionId
 * @param {OverlayProject | null | undefined} project
 * @param {OverlayPlugin[]} [installedPlugins]
 * @param {boolean} [withCommand]
 * @returns {OverlayPolicy}
 */
export function buildPresetPolicy(mode, connectionId, project, installedPlugins = [], withCommand = false) {
  const val = mode === "auto" ? "allow" : "ask";
  /** @type {Record<string, string>} */
  const tasks = {};
  for (const t of project?.tasks ?? []) tasks[t] = val;
  /** @type {Record<string, string>} */
  const plugins = {};
  for (const pl of installedPlugins) {
    if (pl?.permissionKey) plugins[pl.permissionKey] = val;
  }
  /** @type {OverlayPolicy} */
  const policy = {
    connectionId,
    read: "allow",
    write: val,
    delete: val,
    push: val,
    power: val,
    tasks,
    plugins,
  };
  if (withCommand) {
    policy.command = val;
    policy.commandAllowPrefixes = [];
  }
  return policy;
}

/**
 * 创建策略与工作区管理控制器。
 * @param {OverlayContext} ctx
 */
export function createPolicyController(ctx) {
  const { state, transport } = ctx;

  /** @param {boolean} [forceReset] */
  function syncPolicySelection(forceReset = false) {
    const dash = state.dashboard;
    if (!dash) return;
    if (dash.connections.length === 0) {
      state.selectedConnectionId = dash.enforcement === "active" ? "" : "preview";
    } else if (!dash.connections.some((/** @type {OverlayConnection} */ c) => c.id === state.selectedConnectionId)) {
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
    if (!dash.projects.some((/** @type {OverlayProject} */ p) => p.id === state.selectedProjectId)) {
      const def = dash.projects.find((/** @type {OverlayProject} */ p) => p.isDefault) ?? dash.projects[0];
      state.selectedProjectId = def.id;
    }
    const project = dash.projects.find((/** @type {OverlayProject} */ p) => p.id === state.selectedProjectId);
    const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
    const matched = dash.policies.find(
      (/** @type {OverlayPolicyEntry} */ entry) =>
        entry.projectId === state.selectedProjectId &&
        entry.policy?.connectionId === state.selectedConnectionId
    );
    const withCommand = supportsCommandPolicy(dash, matched?.policy);
    const serverPolicy = normalizePolicy(
      matched?.policy,
      state.selectedConnectionId,
      project,
      installedPlugins,
      withCommand
    );
    const serverRevision = matched?.revision ?? 0;
    if (forceReset || !state.policyDirty || !state.policyDraft) {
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

  /** @param {OverlayDashboard | null | undefined} [dash] */
  function canEditPolicy(dash = state.dashboard) {
    return Boolean(dash?.capabilities?.policySave === true) && typeof transport.saveProjectPolicy === "function";
  }

  /** @param {OverlayDashboard | null | undefined} [dash] */
  function canAddWorkspace(dash = state.dashboard) {
    return Boolean(dash?.capabilities?.workspaceAdd) && typeof transport.addWorkspace === "function";
  }

  /** @param {OverlayDashboard | null | undefined} [dash] */
  function canRemoveWorkspace(dash = state.dashboard) {
    return Boolean(dash?.capabilities?.workspaceRemove) && typeof transport.removeWorkspace === "function";
  }

  function openWorkspaceAddForm() {
    const dash = state.dashboard;
    if (!canAddWorkspace(dash)) return;
    state.drawerTab = "settings";
    state.projectMenuOpen = false;
    state.riskConfirm = null;
    state.removingProjectConfirmId = null;
    state.workspaceAddForm = {
      path: "",
      name: "",
      makeDefault: (dash?.projects?.length ?? 0) === 0,
      submitting: false,
      error: "",
    };
    ctx.renderAll();
  }

  async function submitWorkspaceAdd() {
    const form = state.workspaceAddForm;
    if (!form || form.submitting) return;
    if (typeof transport.addWorkspace !== "function") {
      form.error = tr("overlay.wsAddUnsupported");
      ctx.renderTop();
      return;
    }
    const rawPath = String(form.path ?? "").trim();
    const rawName = String(form.name ?? "").trim();
    const makeDefault = Boolean(form.makeDefault);
    if (!rawPath) {
      form.error = tr("overlay.wsPathRequired");
      ctx.renderTop();
      return;
    }
    form.submitting = true;
    form.error = "";
    ctx.renderTop();
    try {
      const added = await transport.addWorkspace(rawPath, rawName, makeDefault);
      if (ctx.isDestroyed()) return;
      const nextId = typeof added?.id === "string" && added.id ? added.id : "";
      if (nextId) state.selectedProjectId = nextId;
      state.workspaceAddForm = null;
      state.projectMenuOpen = false;
      state.riskConfirm = null;
      await ctx.refreshAll(true, false);
      if (ctx.isDestroyed()) return;
      if (nextId && state.dashboard?.projects?.some((/** @type {OverlayProject} */ p) => p.id === nextId)) {
        state.selectedProjectId = nextId;
        syncPolicySelection(true);
        ctx.renderAll();
      }
      ctx.showToast(
        added?.isDefault
          ? tr("overlay.wsReadyDefault", { name: nextId || rawPath })
          : tr("overlay.wsAddedSelected", { name: nextId || rawPath })
      );
    } catch (caught) {
      const err = /** @type {Error & { message?: string, code?: string }} */ (caught);
      if (ctx.isDestroyed()) return;
      if (state.workspaceAddForm) {
        state.workspaceAddForm.submitting = false;
        state.workspaceAddForm.error = err?.message || tr("overlay.wsAddFailed");
        ctx.renderTop();
      }
    }
  }

  /** @param {string} projectId */
  async function confirmRemoveWorkspace(projectId) {
    const targetId = String(projectId ?? "").trim();
    if (!targetId || state.removingProjectId || !canRemoveWorkspace(state.dashboard)) return;
    state.removingProjectId = targetId;
    ctx.renderTop();
    try {
      const res = await transport.removeWorkspace(targetId);
      if (ctx.isDestroyed()) return;
      state.removingProjectConfirmId = null;
      state.removingProjectId = null;
      state.projectMenuOpen = false;
      state.riskConfirm = null;
      if (state.selectedProjectId === targetId) {
        const nextDefault = typeof res?.defaultProjectId === "string" && res.defaultProjectId ? res.defaultProjectId : "";
        state.selectedProjectId = nextDefault;
      }
      await ctx.refreshAll(true, false);
      if (ctx.isDestroyed()) return;
      const remaining = state.dashboard?.projects ?? [];
      if (!remaining.some((/** @type {OverlayProject} */ p) => p.id === state.selectedProjectId)) {
        state.selectedProjectId = remaining.find((/** @type {OverlayProject} */ p) => p.isDefault)?.id || remaining[0]?.id || "";
      }
      syncPolicySelection(true);
      ctx.renderAll();
      ctx.showToast(tr("overlay.wsRemoved", { id: targetId }));
    } catch (caught) {
      const err = /** @type {Error & { message?: string, code?: string }} */ (caught);
      if (ctx.isDestroyed()) return;
      state.removingProjectId = null;
      ctx.renderTop();
      ctx.showToast(err?.message || tr("overlay.wsRemoveFailed"), "error");
    }
  }

  /** @param {OverlayPolicy | null} policyObj */
  async function savePolicyObject(policyObj) {
    if (!policyObj || !state.selectedProjectId) return false;
    state.policySaveState = "saving";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    ctx.renderAll();
    try {
      const saved = await transport.saveProjectPolicy(
        state.selectedProjectId,
        policyObj,
        state.policyRevision
      );
      state.policyRevision = saved?.revision ?? state.policyRevision + 1;
      state.policyBaseline = JSON.stringify(saved?.policy ?? policyObj);
      state.policyDraft = JSON.parse(state.policyBaseline);
      state.policyDirty = false;
      state.policySaveState = "saved";
      await ctx.refreshAll(true, true);
      state.policySaveState = "saved";
      return true;
    } catch (caught) {
      const error = /** @type {Error & { message?: string, code?: string }} */ (caught);
      state.policySaveState = "error";
      state.policySaveCode = error?.code ?? null;
      state.policySaveMessage =
        error?.code === "revision_conflict"
          ? tr("overlay.errPolicyConflict")
          : tr("overlay.errSaveFailed", { msg: error?.message || tr("overlay.errUnknown") });
      ctx.showToast(state.policySaveMessage, "error");
      return false;
    } finally {
      ctx.renderAll();
    }
  }

  async function applyApproveMode() {
    const dash = state.dashboard;
    if (!dash || !state.selectedProjectId) return;
    const project = dash.projects.find((/** @type {OverlayProject} */ p) => p.id === state.selectedProjectId);
    const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
    const withCommand = supportsCommandPolicy(dash, state.policyDraft);
    const nextPolicy = buildPresetPolicy("approve", state.selectedConnectionId, project, installedPlugins, withCommand);
    state.policyDraft = nextPolicy;
    state.policyDirty = JSON.stringify(nextPolicy) !== state.policyBaseline;
    if (dash.enforcement !== "active") {
      ctx.setSkipWebConsent(false);
      ctx.renderAll();
      return;
    }
    const ok = await savePolicyObject(nextPolicy);
    if (ok) {
      ctx.setSkipWebConsent(false);
      ctx.renderAll();
    }
  }

  async function executeRiskConfirm() {
    const req = state.riskConfirm;
    if (!req || !req.checked) return;
    state.riskConfirm = null;

    if (req.kind === "skip_web") {
      ctx.setSkipWebConsent(true);
      ctx.renderAll();
      return;
    }

    if (req.kind === "auto_all") {
      const dash = state.dashboard;
      if (!dash || !state.selectedProjectId) return;
      const project = dash.projects.find((/** @type {OverlayProject} */ p) => p.id === state.selectedProjectId);
      const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
      const withCommand = supportsCommandPolicy(dash, state.policyDraft);
      const nextPolicy = buildPresetPolicy("auto", state.selectedConnectionId, project, installedPlugins, withCommand);
      state.policyDraft = nextPolicy;
      state.policyDirty = JSON.stringify(nextPolicy) !== state.policyBaseline;
      if (dash.enforcement !== "active") {
        ctx.setSkipWebConsent(true);
        ctx.renderAll();
        return;
      }
      const ok = await savePolicyObject(nextPolicy);
      if (ok) {
        ctx.setSkipWebConsent(true);
        ctx.renderAll();
      }
    }
  }

  return {
    syncPolicySelection,
    canEditPolicy,
    canAddWorkspace,
    canRemoveWorkspace,
    openWorkspaceAddForm,
    submitWorkspaceAdd,
    confirmRemoveWorkspace,
    savePolicyObject,
    applyApproveMode,
    executeRiskConfirm,
  };
}
