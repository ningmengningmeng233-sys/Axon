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
  "plan_sync.push",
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

const PLAN_PROVIDER_ID_RE = /^webplan-[a-z0-9_-]{1,40}$/;

/**
 * 将百分比数值限制在 `0..=100` 并保留最多两位小数；无效值返回 `NaN`。
 * @param {unknown} value
 * @returns {number}
 */
export function clampPlanPercent(value) {
  const num = Number(value);
  if (!Number.isFinite(num)) return NaN;
  const clamped = Math.min(100, Math.max(0, num));
  return Math.round(clamped * 100) / 100;
}

/**
 * 将秒级/毫秒级时间戳或 ISO 日期字符串解析为秒级 Unix 时间戳。
 * @param {unknown} rawValue
 * @returns {number | null}
 */
export function parsePlanTimestampUnix(rawValue) {
  if (typeof rawValue === "number" && Number.isFinite(rawValue) && rawValue > 0) {
    return rawValue > 1e12 ? Math.floor(rawValue / 1000) : Math.floor(rawValue);
  }
  if (typeof rawValue === "string" && rawValue.trim()) {
    const trimmed = rawValue.trim();
    if (/^\d{10,13}$/.test(trimmed)) {
      const n = Number(trimmed);
      return trimmed.length === 13 ? Math.floor(n / 1000) : Math.floor(n);
    }
    const ms = Date.parse(trimmed);
    if (Number.isFinite(ms) && ms > 0) {
      return Math.floor(ms / 1000);
    }
  }
  return null;
}

/**
 * 规范化主机名为小写 hostname（去除协议、端口与路径）。
 * @param {unknown} rawHost
 * @returns {string}
 */
export function normalizePlanHost(rawHost) {
  const trimmed = String(rawHost ?? "").trim().toLowerCase();
  if (!trimmed) return "";
  try {
    if (trimmed.includes("://")) {
      return new URL(trimmed).hostname.toLowerCase();
    }
  } catch {}
  return trimmed.replace(/\/.*$/, "").replace(/:\d+$/, "");
}

/**
 * @typedef {Object} SanitizedPlanWindow
 * @property {string} label
 * @property {number} used_percent
 * @property {number} [reset_at_unix]
 * @property {number} [window_secs]
 * @property {string} [display_value]
 */

/**
 * @typedef {Object} SanitizedPlanPayload
 * @property {string} provider_id
 * @property {string} label
 * @property {string} source_host
 * @property {string} [plan_label]
 * @property {"subscription" | "payg"} [billing_mode]
 * @property {SanitizedPlanWindow[]} windows
 * @property {number} [native_balance]
 * @property {"USD" | "CNY"} [native_currency]
 */

/**
 * 单一真源：防御性校验并脱敏 `plan_sync.push` 载荷。
 * - `provider_id` 必须以 `webplan-` 开头且仅含 `[a-z0-9_-]`（<= 48 字符）
 * - `used_percent` 有限且钳制 `0..=100`
 * - 严格剥离一切非白名单字段（Cookie/Token/Headers/原文等）
 * @param {Record<string, unknown>} raw
 * @returns {SanitizedPlanPayload}
 */
export function sanitizePlanPushPayload(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw Object.assign(new Error("无效的套餐额度载荷对象"), { code: "invalid_payload" });
  }

  const providerId = typeof raw.provider_id === "string" ? raw.provider_id.trim().toLowerCase() : "";
  if (!PLAN_PROVIDER_ID_RE.test(providerId)) {
    throw Object.assign(
      new Error("provider_id 必须以 webplan- 开头且仅包含 [a-z0-9_-]（不超过 48 字符）"),
      { code: "invalid_payload" }
    );
  }

  const sourceHost = normalizePlanHost(typeof raw.source_host === "string" ? raw.source_host : "");
  if (!sourceHost || sourceHost.length > 128) {
    throw Object.assign(new Error("缺少有效的 source_host"), { code: "invalid_payload" });
  }

  const rawLabel = typeof raw.label === "string" ? raw.label.trim() : "";
  const label = (rawLabel || sourceHost).slice(0, 80);

  if (!Array.isArray(raw.windows)) {
    throw Object.assign(new Error("windows 必须为数组"), { code: "invalid_payload" });
  }

  /** @type {SanitizedPlanWindow[]} */
  const windows = [];
  for (const item of raw.windows) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const itemObj = /** @type {Record<string, unknown>} */ (item);
    const winLabel = typeof itemObj.label === "string" ? itemObj.label.trim().slice(0, 48) : "";
    if (!winLabel) continue;
    const pct = clampPlanPercent(itemObj.used_percent);
    if (!Number.isFinite(pct)) continue;

    /** @type {SanitizedPlanWindow} */
    const cleanWin = {
      label: winLabel,
      used_percent: pct,
    };

    const resetUnix = parsePlanTimestampUnix(itemObj.reset_at_unix);
    if (resetUnix !== null) {
      cleanWin.reset_at_unix = resetUnix;
    }

    if (itemObj.window_secs !== undefined && itemObj.window_secs !== null) {
      const winSecs = Number(itemObj.window_secs);
      if (Number.isFinite(winSecs) && winSecs > 0) {
        cleanWin.window_secs = Math.floor(winSecs);
      }
    }

    if (typeof itemObj.display_value === "string" && itemObj.display_value.trim()) {
      cleanWin.display_value = itemObj.display_value.trim().slice(0, 48);
    }

    windows.push(cleanWin);
    if (windows.length >= 6) break;
  }

  if (windows.length === 0) {
    throw Object.assign(new Error("至少需要 1 个有效的额度窗口"), { code: "invalid_payload" });
  }

  /** @type {SanitizedPlanPayload} */
  const clean = {
    provider_id: providerId,
    label,
    source_host: sourceHost,
    windows,
  };

  if (typeof raw.plan_label === "string" && raw.plan_label.trim()) {
    clean.plan_label = raw.plan_label.trim().slice(0, 48);
  }

  if (raw.billing_mode === "subscription" || raw.billing_mode === "payg") {
    clean.billing_mode = raw.billing_mode;
  }

  if (raw.native_balance !== undefined && raw.native_balance !== null && raw.native_balance !== "") {
    const bal = Number(raw.native_balance);
    if (Number.isFinite(bal) && bal >= 0) {
      clean.native_balance = Math.round(bal * 10000) / 10000;
    }
  }

  if (typeof raw.native_currency === "string") {
    const cur = raw.native_currency.trim().toUpperCase();
    if (cur === "USD" || cur === "CNY") {
      clean.native_currency = cur;
    }
  }

  return clean;
}

/**
 * 严格校验并推送脱敏后的网页套餐额度快照（绝不发送任何 Cookie/Token/敏感字段）。
 * @param {Record<string, unknown>} snapshot
 * @returns {Promise<Record<string, unknown>>}
 */
export const pushPlanQuota = async (snapshot = {}) => {
  const cleanPayload = sanitizePlanPushPayload(snapshot);
  return request("plan_sync.push", cleanPayload);
};

// 以下远程写策略/增删目录/路径定位/会话与语言修改接口在智枢首版强制收口为 unsupported
export const saveProjectPolicy = () => Promise.reject(unsupportedOpError("policy.save"));
export const addWorkspace = () => Promise.reject(unsupportedOpError("projects.add"));
export const removeWorkspace = () => Promise.reject(unsupportedOpError("projects.remove"));
export const revealPath = () => Promise.reject(unsupportedOpError("path.reveal"));
export const chatTicket = () => Promise.reject(unsupportedOpError("session.ticket"));
export const setSessionMode = () => Promise.reject(unsupportedOpError("session.mode"));
export const setLanguage = () => Promise.reject(unsupportedOpError("prefs.setLanguage"));
export const listActivity = () => Promise.reject(unsupportedOpError("activity.list"));
