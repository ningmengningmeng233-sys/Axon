// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// 跨浏览器 MV3 后台代理（Firefox background.scripts 与 Chrome/Edge service_worker 通用）
// 安全边界：严格校验消息来自本扩展在 https://gemini.google.com 顶层帧内的内容脚本，仅白名单转发 6 项核心安全 op 与侧栏打开操作。

import {
  cancelNote,
  decideApproval,
  enqueueNote,
  getDashboard,
  listApprovals,
  stopCall,
} from "./api.js";

const ext = globalThis.browser ?? globalThis.chrome;
const CHANNEL = "lingohub-gemini-v1";
const ALLOWED_ORIGIN = "https://gemini.google.com";

// Chrome / Edge：点击工具栏扩展图标时直接打开侧栏面板
try {
  ext?.sidePanel?.setPanelBehavior?.({ openPanelOnActionClick: true })?.catch?.(() => {});
} catch {}

function isAllowedSender(sender) {
  if (!sender || sender.id !== ext?.runtime?.id) return false;
  if (sender.frameId !== 0) return false;
  if (typeof sender.url !== "string") return false;
  try {
    return new URL(sender.url).origin === ALLOWED_ORIGIN;
  } catch {
    return false;
  }
}

export async function handleOperation(message, sender) {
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
    default:
      throw Object.assign(new Error(`当前版本暂不支持此操作：${String(op)}`), { code: "unsupported" });
  }
}

ext?.runtime?.onMessage?.addListener((message, sender, sendResponse) => {
  if (!message || message.channel !== CHANNEL) return false;
  if (!isAllowedSender(sender)) {
    sendResponse({
      ok: false,
      error: { code: "forbidden_origin", message: "仅允许在 Gemini 网页上下文调用智枢伴侣。" },
    });
    return false;
  }

  handleOperation(message, sender)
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
});
