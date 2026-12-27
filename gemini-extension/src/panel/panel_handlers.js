// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 侧栏审批、权限策略、活动日志、便签插话与工作区事件处理子模块

import {
  cancelNote,
  decideApproval,
  enqueueNote,
  getDashboard,
  listActivity,
  listApprovals,
  removeWorkspace,
  saveProjectPolicy,
} from "../client.js";
import { t } from "../i18n.js";
import {
  renderActivityPanel,
  renderApprovalsPanel,
  renderOverviewPanel,
  renderPermissionsPanel,
} from "../renderers.js";
import {
  $,
  focusCheckedRadio,
  sanitizeCommandPrefixes,
  supportsCommandPolicy,
} from "./panel_helpers.js";

export function createPanelHandlers({
  state,
  showToast,
  syncPolicySelection,
  updateDirtyFlag,
  setActiveTab,
  ensureRunningPoll,
  renderAll,
  refreshAll,
}) {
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
          listActivity(null).catch((err) => ({
            items: state.activities,
            nextCursor: state.activityNextCursor,
            error: err,
          })),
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
      for (const taskName of project?.tasks ?? []) tasks[taskName] = "allow";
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
      for (const taskName of project?.tasks ?? []) tasks[taskName] = "ask";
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
        const saved = await saveProjectPolicy(state.selectedProjectId, state.policyDraft, state.policyRevision);
        state.policyRevision = saved?.revision ?? state.policyRevision + 1;
        const savedPolicy = saved?.policy ?? state.policyDraft;
        state.policyBaseline = JSON.stringify(savedPolicy);
        state.policyDraft = JSON.parse(state.policyBaseline);
        state.policyDirty = false;
        state.policySaveState = "saved";

        const [dash, appRes, actRes] = await Promise.all([
          getDashboard(),
          listApprovals().catch((err) => ({ items: state.approvals, error: err })),
          listActivity(null).catch((err) => ({
            items: state.activities,
            nextCursor: state.activityNextCursor,
            error: err,
          })),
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
          state.policySaveMessage = t("panel.savePolicyFailed", {
            reason: error?.message || t("panel.unknownError"),
          });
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

  return handlers;
}
