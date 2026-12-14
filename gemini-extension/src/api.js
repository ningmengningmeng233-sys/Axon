// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// 跨浏览器 Native Messaging v1 客户端（兼容 Firefox browser.* 与 Chrome / Edge / Brave chrome.*）
// 安全收敛：仅开放 6 项核心只读/审批/便签/暂停安全 op，高危远程策略/目录操作一律返回 unsupported。

export const HOST = "com.lingohub.gemini_host";

export const ALLOWED_NATIVE_OPS = new Set([
  "dashboard.get",
  "approvals.list",
  "approvals.decide",
  "calls.stop",
  "notes.enqueue",
  "notes.cancel",
  "webquota.sync_session",
]);

function unsupportedOpError(op) {
  return Object.assign(new Error(`当前智枢扩展首版不支持远程操作：${String(op)}`), {
    code: "unsupported",
  });
}

export function isDesktopApp() {
  return false;
}

function classifyNativeError(rawMessage) {
  const text = String(rawMessage ?? "");
  const lower = text.toLowerCase();
  if (
    lower.includes("specified native messaging host not found") ||
    lower.includes("no such native application") ||
    lower.includes("native host has exited") ||
    lower.includes("access to the specified native messaging host is forbidden")
  ) {
    return {
      code: "host_not_installed",
      message: "未检测到本机智枢通信助手（请在智枢「连接 Gemini」向导中填入扩展 ID 一键注册）。",
    };
  }
  return {
    code: "native_disconnected",
    message: text || "无法连接到本机智枢助手。",
  };
}

async function sendNativeRaw(host, payload) {
  if (globalThis.browser?.runtime?.sendNativeMessage) {
    return globalThis.browser.runtime.sendNativeMessage(host, payload).catch((err) => {
      const info = classifyNativeError(err?.message ?? err);
      throw Object.assign(new Error(info.message), { code: info.code });
    });
  }
  if (globalThis.chrome?.runtime?.sendNativeMessage) {
    return new Promise((resolve, reject) => {
      try {
        globalThis.chrome.runtime.sendNativeMessage(host, payload, (reply) => {
          const lastErr = globalThis.chrome.runtime.lastError;
          if (lastErr) {
            const info = classifyNativeError(lastErr.message);
            reject(Object.assign(new Error(info.message), { code: info.code }));
            return;
          }
          resolve(reply);
        });
      } catch (err) {
        const info = classifyNativeError(err?.message ?? err);
        reject(Object.assign(new Error(info.message), { code: info.code }));
      }
    });
  }
  return Promise.reject(
    Object.assign(new Error("当前浏览器环境未提供本机通信接口（nativeMessaging）。"), {
      code: "unavailable",
    })
  );
}

async function request(op, fields = {}) {
  if (!ALLOWED_NATIVE_OPS.has(op)) {
    throw unsupportedOpError(op);
  }
  const reply = await sendNativeRaw(HOST, { v: 1, op, ...fields });
  if (reply?.v !== 1 || reply.ok !== true) {
    throw Object.assign(new Error(reply?.error?.message ?? "本机消息协议不匹配"), {
      code: reply?.error?.code ?? "protocol",
    });
  }
  return reply.data;
}

export const getDashboard = () => request("dashboard.get");

export async function listApprovals() {
  const items = [];
  let cursor = null;
  do {
    const page = await request("approvals.list", cursor ? { cursor } : {});
    items.push(...(page?.items ?? []));
    cursor = page?.nextCursor ?? null;
  } while (cursor);
  return { items };
}

export const decideApproval = (id, decision) => request("approvals.decide", { id, decision });

export const stopCall = (id) => request("calls.stop", { id });

export const enqueueNote = (text, mode = "note", cid = "*", options = {}) =>
  request("notes.enqueue", {
    text,
    mode,
    cid,
    ...(options?.sessionPath ? { sessionPath: options.sessionPath } : {}),
    ...(options?.scope ? { scope: options.scope } : {}),
    ...(options?.from ? { from: options.from } : {}),
  });

export const cancelNote = (id) => request("notes.cancel", { id });

export const syncWebQuotaSession = (payload = {}) =>
  request("webquota.sync_session", {
    authuser:
      Number.isInteger(Number(payload?.authuser)) && Number(payload.authuser) >= 0
        ? Number(payload.authuser)
        : 0,
    label: typeof payload?.label === "string" ? payload.label : String(payload?.label ?? ""),
    cookies: Array.isArray(payload?.cookies) ? payload.cookies : [],
  });

// 以下远程写策略/增删目录/路径定位/会话与语言修改接口在智枢首版强制收口为 unsupported
export const saveProjectPolicy = () => Promise.reject(unsupportedOpError("policy.save"));
export const addWorkspace = () => Promise.reject(unsupportedOpError("projects.add"));
export const removeWorkspace = () => Promise.reject(unsupportedOpError("projects.remove"));
export const revealPath = () => Promise.reject(unsupportedOpError("path.reveal"));
export const chatTicket = () => Promise.reject(unsupportedOpError("session.ticket"));
export const setSessionMode = () => Promise.reject(unsupportedOpError("session.mode"));
export const setLanguage = () => Promise.reject(unsupportedOpError("prefs.setLanguage"));
export const listActivity = () => Promise.reject(unsupportedOpError("activity.list"));
