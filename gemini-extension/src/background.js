// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 跨浏览器 MV3 后台代理（Firefox background.scripts 与 Chrome/Edge service_worker 通用）
// 安全边界：
// 1. 内容脚本消息严格校验来自本扩展在 https://gemini.google.com 顶层帧；
// 2. Gemini 额度中继与全站套餐同步控制消息仅允许本扩展自身 UI 页面调用。

import {
  answerWorkflowChoice,
  cancelNote,
  cancelWorkflowChoice,
  decideApproval,
  enqueueNote,
  getDashboard,
  getWorkflowState,
  listApprovals,
  stopCall,
} from "./api.js";
import { initPlanRadarSync } from "./plan_sync.js";
import { initSessionSync, triggerManualSync } from "./session_sync.js";

const ext = globalThis.browser ?? globalThis.chrome;
const CHANNEL = "axon-web-bridge-v1";
const ALLOWED_ORIGIN = "https://gemini.google.com";
const INTERNAL_SYNC_OPS = new Set([
  "webquota.sync_get_state",
  "webquota.sync_set_config",
  "webquota.sync_now",
  "plan.bound_list",
  "plan.bound_bind",
  "plan.bound_unbind",
  "plan.bound_sync_one",
  "plan.bound_sync_all",
  "plan.bound_preview_repair",
  "plan.bound_apply_repair",
  "plan.bound_push_initial",
  "plan.reconcile_revocations",
]);

const defaultSessionSync = initSessionSync(ext);
const defaultPlanRadar = initPlanRadarSync(ext);

// Chrome / Edge：点击工具栏扩展图标时直接打开侧栏面板
try {
  ext?.sidePanel?.setPanelBehavior?.({ openPanelOnActionClick: true })?.catch?.(() => {});
} catch {}

function isInternalExtensionSender(sender, runtime = ext?.runtime) {
  if (!sender || !runtime?.id || sender.id !== runtime.id) return false;
  if (typeof sender.url !== "string" || typeof runtime.getURL !== "function") return false;
  const baseUrl = runtime.getURL("");
  return Boolean(baseUrl) && sender.url.startsWith(baseUrl);
}

export function isAllowedSender(sender, message, runtime = ext?.runtime) {
  if (INTERNAL_SYNC_OPS.has(message?.op)) {
    return isInternalExtensionSender(sender, runtime);
  }
  if (!sender || sender.id !== runtime?.id) return false;
  if (sender.frameId !== 0) return false;
  if (typeof sender.url !== "string") return false;
  try {
    return new URL(sender.url).origin === ALLOWED_ORIGIN;
  } catch {
    return false;
  }
}

export async function handleOperation(
  message,
  sender,
  syncController = defaultSessionSync,
  planRadarController = defaultPlanRadar
) {
  const op = message?.op;
  switch (op) {
    case "dashboard.get":
      return getDashboard();
    case "approvals.list":
      return listApprovals();
    case "approvals.decide":
      return decideApproval(message.id, message.decision);
    case "calls.stop":
      return stopCall(message.id);
    case "notes.enqueue":
      return enqueueNote(message.text, message.mode ?? "note", message.cid ?? "*", {
        sessionPath: message.sessionPath,
        scope: message.scope,
        from: message.from,
      });
    case "notes.cancel":
      return cancelNote(message.id);
    case "workflow.get":
      return getWorkflowState();
    case "workflow.answer": {
      const payload = {
        choiceId: message?.choiceId ?? message?.choice_id,
        version: message?.version,
        selectedValues: message?.selectedValues ?? message?.selected_values,
        customText: message?.customText ?? message?.custom_text,
      };
      // 保留潜在非法审批字段以触发 api.js 显式拒收校验
      for (const key of Object.keys(message ?? {})) {
        if (key === "channel" || key === "op" || key in payload) continue;
        payload[key] = message[key];
      }
      return answerWorkflowChoice(payload);
    }
    case "workflow.cancel": {
      const payload = {
        choiceId: message?.choiceId ?? message?.choice_id,
        ...(message?.version !== undefined ? { version: message.version } : {}),
      };
      for (const key of Object.keys(message ?? {})) {
        if (key === "channel" || key === "op" || key in payload) continue;
        payload[key] = message[key];
      }
      return cancelWorkflowChoice(payload);
    }
    case "sidebar.open":
      if (ext?.sidebarAction?.open) {
        await ext.sidebarAction.open();
        return { opened: true };
      }
      if (ext?.sidePanel?.open && sender?.tab?.windowId !== undefined) {
        await ext.sidePanel.open({ windowId: sender.tab.windowId });
        return { opened: true };
      }
      return { opened: false };
    case "webquota.sync_get_state":
      return syncController.getState();
    case "webquota.sync_set_config": {
      const patch = {};
      if (Object.prototype.hasOwnProperty.call(message ?? {}, "enabled")) {
        patch.enabled = Boolean(message.enabled);
      }
      if (Object.prototype.hasOwnProperty.call(message ?? {}, "accounts")) {
        patch.accounts = message.accounts;
      }
      return syncController.setConfig(patch);
    }
    case "webquota.sync_now":
      return triggerManualSync(syncController);
    case "plan.bound_list":
      return { sites: await planRadarController.listBoundSites() };
    case "plan.bound_bind":
      return planRadarController.bindSite(message?.site ?? {});
    case "plan.bound_unbind":
      return planRadarController.unbindSite(message?.origin ?? message?.id ?? "");
    case "plan.bound_sync_one":
      return planRadarController.syncBoundSiteByOrigin(message?.origin ?? message?.id ?? "", {
        reason: "manual",
        force: true,
      });
    case "plan.bound_sync_all":
      return planRadarController.syncAllBoundSites("manual");
    case "plan.bound_preview_repair":
      return planRadarController.previewRepair();
    case "plan.bound_apply_repair":
      return planRadarController.applyRepair({
        version: message?.version,
        mode: message?.mode,
      });
    case "plan.bound_push_initial":
      return planRadarController.pushBoundSitePayload(
        message?.origin ?? "",
        message?.payload ?? {},
        { explicitBind: message?.explicitBind !== false }
      );
    case "plan.reconcile_revocations":
      return planRadarController.reconcileRevocations(message?.dashboard ?? null);
    default:
      throw Object.assign(new Error(`当前版本暂不支持此操作：${String(op)}`), { code: "unsupported" });
  }
}

export function createMessageHandler(
  customExt = ext,
  syncController = defaultSessionSync,
  planRadarController = defaultPlanRadar
) {
  return (message, sender, sendResponse) => {
    if (!message || message.channel !== CHANNEL) return false;
    if (!isAllowedSender(sender, message, customExt?.runtime)) {
      sendResponse({
        ok: false,
        error: { code: "forbidden_origin", message: "仅允许在 Gemini 网页上下文调用智枢 · 网页桥。" },
      });
      return false;
    }

    handleOperation(message, sender, syncController, planRadarController)
      .then((data) => sendResponse({ ok: true, data }))
      .catch((err) =>
        sendResponse({
          ok: false,
          error: {
            code: err?.code ?? "unknown",
            message: err?.message ?? String(err),
          },
        })
      );
    return true;
  };
}

ext?.runtime?.onMessage?.addListener(createMessageHandler(ext, defaultSessionSync, defaultPlanRadar));
