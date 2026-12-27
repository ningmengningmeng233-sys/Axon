// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 跨浏览器 Native Messaging v1 客户端（兼容 Firefox browser.* 与 Chrome / Edge / Brave chrome.*）
// 安全收敛：仅开放 12 项核心只读/审批/便签/暂停/额度同步/非审批工作流安全 op，高危远程策略/目录操作一律返回 unsupported。

export const HOST = "com.axon.web_bridge";

export const ALLOWED_NATIVE_OPS = new Set([
  "dashboard.get",
  "approvals.list",
  "approvals.decide",
  "calls.stop",
  "notes.enqueue",
  "notes.cancel",
  "webquota.sync_session",
  "plan_sync.push",
  "plan_sync.ack_revoke",
  "workflow.get",
  "workflow.answer",
  "workflow.cancel",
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
      message: "未检测到智枢桌面端本机通信（请在智枢「连接 Gemini」向导中填入扩展 ID 一键注册）。",
    };
  }
  return {
    code: "native_disconnected",
    message: text || "无法连接到智枢桌面端。",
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
    const err = Object.assign(new Error(reply?.error?.message ?? "本机消息协议不匹配"), {
      code: reply?.error?.code ?? "protocol",
    });
    const revVerRaw = reply?.error?.revocation_version ?? reply?.data?.revocation_version;
    if (revVerRaw !== undefined && revVerRaw !== null) {
      const revVer = Number(revVerRaw);
      if (Number.isInteger(revVer) && revVer >= 0) {
        err.revocation_version = revVer;
      }
    }
    const errBindingId = reply?.error?.binding_id ?? reply?.data?.binding_id;
    if (typeof errBindingId === "string" && PLAN_BINDING_ID_RE.test(errBindingId.trim())) {
      err.binding_id = errBindingId.trim();
    }
    throw err;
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

export const MAX_PLAN_PROVIDER_ID_LEN = 48;
export const PLAN_PROVIDER_ID_RE = /^(?:plan-[a-z0-9_-]{1,43}|webplan-[a-z0-9_-]{1,40})$/;

/**
 * 规范化并校验自定义或网页推送的套餐 provider_id（对齐后端 subconfigs.rs）。
 * 允许 `plan-`（最多 43 字符后缀）或 `webplan-`（最多 40 字符后缀），总长 <= 48，仅含 `[a-z0-9_-]`。
 * @param {unknown} raw
 * @returns {string}
 */
export function normalizePlanProviderId(raw) {
  if (typeof raw !== "string") return "";
  const norm = raw.trim().toLowerCase();
  return norm.length <= MAX_PLAN_PROVIDER_ID_LEN && PLAN_PROVIDER_ID_RE.test(norm) ? norm : "";
}
const PLAN_BINDING_ID_RE = /^[a-zA-Z0-9_-]{1,64}$/;
const PLAN_ACK_PERMISSION_STATES = new Set([
  "removed",
  "retained",
  "shared",
  "unknown",
  "remove_failed",
  "not_applicable",
]);
const MAX_CONSOLE_URL_LEN = 512;
const SENSITIVE_QUERY_WORDS = new Set([
  "token",
  "key",
  "apikey",
  "accesskey",
  "secret",
  "code",
  "auth",
  "authorization",
  "password",
  "passwd",
  "pass",
  "pwd",
  "session",
  "sessionid",
  "sid",
  "jwt",
  "cookie",
  "credential",
  "credentials",
  "sig",
  "signature",
  "bearer",
  "oauth",
  "ticket",
]);

const SENSITIVE_QUERY_SUBSTRINGS = [
  "token",
  "secret",
  "password",
  "passwd",
  "session",
  "apikey",
  "accesskey",
  "auth",
  "cookie",
  "credential",
  "jwt",
];

function isSensitiveQueryKey(rawKey) {
  const str = String(rawKey ?? "").trim();
  if (!str) return false;
  const compact = str.replace(/[_-]+/g, "").toLowerCase();
  if (SENSITIVE_QUERY_WORDS.has(compact)) return true;
  if (SENSITIVE_QUERY_SUBSTRINGS.some((sub) => compact.includes(sub))) return true;
  const words = str
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter(Boolean);
  return words.some((w) => SENSITIVE_QUERY_WORDS.has(w));
}

function isLocalLoopbackHost(hostname) {
  const h = String(hostname ?? "").toLowerCase();
  return h === "127.0.0.1" || h === "localhost";
}

/**
 * 严格校验并脱敏控制台 URL：
 * - 仅允许 `https://`（不含 userinfo、非空 host）或明确 `http://127.0.0.1` / `http://localhost`
 * - 拒绝 `javascript:` / `data:` / `file:` 等非安全协议
 * - 剥离 `token`/`key`/`secret`/`code`/`auth`/`password`/`pass`/`session` 等敏感 query 参数，保留 `workspaceId` 等无害定位参数
 * - 清洗后长度不超过 512 字符
 * @param {unknown} rawUrl
 * @returns {string | null}
 */
export function sanitizeConsoleUrl(rawUrl) {
  if (typeof rawUrl !== "string") return null;
  const trimmed = rawUrl.trim();
  if (!trimmed || trimmed.length > 2048) return null;

  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }

  if (parsed.username || parsed.password) return null;
  const hostname = parsed.hostname.toLowerCase();
  if (!hostname) return null;

  if (parsed.protocol === "https:") {
    // 允许合法 https 站点
  } else if (parsed.protocol === "http:" && isLocalLoopbackHost(hostname)) {
    // 仅允许明确本机回环 http
  } else {
    return null;
  }

  const keysToDelete = [];
  for (const key of parsed.searchParams.keys()) {
    if (isSensitiveQueryKey(key)) {
      keysToDelete.push(key);
    }
  }
  for (const key of keysToDelete) {
    parsed.searchParams.delete(key);
  }

  // 若 hash 片段疑似携带 OAuth token/code/key 等敏感参数则清空 hash
  if (parsed.hash) {
    const hashBody = parsed.hash.slice(1);
    const hashParamsLike = hashBody.includes("=");
    if (hashParamsLike) {
      const pairs = hashBody.split(/[&?]/);
      const hasSensitiveHash = pairs.some((part) => {
        const eqIdx = part.indexOf("=");
        return eqIdx > 0 && isSensitiveQueryKey(part.slice(0, eqIdx));
      });
      if (hasSensitiveHash) {
        parsed.hash = "";
      }
    }
  }

  const cleaned = parsed.toString();
  if (!cleaned || cleaned.length > MAX_CONSOLE_URL_LEN) return null;
  return cleaned;
}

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
 * @property {string} [console_url]
 * @property {string} [plan_label]
 * @property {"subscription" | "payg"} [billing_mode]
 * @property {SanitizedPlanWindow[]} windows
 * @property {number} [native_balance]
 * @property {"USD" | "CNY"} [native_currency]
 */

/**
 * 单一真源：防御性校验并脱敏 `plan_sync.push` 载荷。
 * - `provider_id` 必须以 `plan-` 或 `webplan-` 开头、后缀非空且仅含 `[a-z0-9_-]`（总长 <= 48 字符）
 * - `used_percent` 有限且钳制 `0..=100`
 * - 严格剥离一切非白名单字段（Cookie/Token/Headers/原文等）
 * @param {Record<string, unknown>} raw
 * @returns {SanitizedPlanPayload}
 */
export function sanitizePlanPushPayload(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw Object.assign(new Error("无效的套餐额度载荷对象"), { code: "invalid_payload" });
  }

  const providerId = normalizePlanProviderId(raw.provider_id);
  if (!providerId) {
    throw Object.assign(
      new Error("provider_id 必须以 plan- 或 webplan- 开头且仅包含 [a-z0-9_-]（不超过 48 字符）"),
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

  if (typeof raw.console_url === "string" && raw.console_url.trim()) {
    const safeUrl = sanitizeConsoleUrl(raw.console_url);
    if (safeUrl) {
      clean.console_url = safeUrl;
    }
  }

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

  if (typeof raw.binding_id === "string") {
    const bid = raw.binding_id.trim();
    if (PLAN_BINDING_ID_RE.test(bid)) {
      clean.binding_id = bid;
    }
  }

  if (raw.seq !== undefined && raw.seq !== null && raw.seq !== "") {
    const seqNum = Number(raw.seq);
    if (Number.isInteger(seqNum) && seqNum >= 0 && seqNum <= Number.MAX_SAFE_INTEGER) {
      clean.seq = seqNum;
    }
  }

  if (typeof raw.explicit_bind === "boolean") {
    clean.explicit_bind = raw.explicit_bind;
  }

  return clean;
}

/**
 * 校验并脱敏 `plan_sync.ack_revoke` 撤销回执载荷。
 * @param {Record<string, unknown>} raw
 * @returns {{ binding_id?: string, provider_id?: string, origin?: string, revocation_version: number, stopped: boolean, permission_state: string }}
 */
export function sanitizePlanRevocationAck(raw = {}) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw Object.assign(new Error("无效的撤销回执对象"), { code: "invalid_payload" });
  }
  /** @type {Record<string, unknown>} */
  const clean = {};
  if (typeof raw.binding_id === "string") {
    const bid = raw.binding_id.trim();
    if (PLAN_BINDING_ID_RE.test(bid)) {
      clean.binding_id = bid;
    }
  }
  if (typeof raw.provider_id === "string") {
    const pid = normalizePlanProviderId(raw.provider_id);
    if (pid) {
      clean.provider_id = pid;
    }
  }
  if (typeof raw.origin === "string" && raw.origin.trim()) {
    const safeOriginUrl = sanitizeConsoleUrl(raw.origin);
    if (safeOriginUrl) {
      try {
        clean.origin = new URL(safeOriginUrl).origin;
      } catch {}
    }
  }
  if (!clean.binding_id && !clean.provider_id && !clean.origin) {
    throw Object.assign(new Error("撤销回执缺少有效的绑定标识"), { code: "invalid_payload" });
  }
  const revVer = Number(raw.revocation_version);
  if (!Number.isInteger(revVer) || revVer < 0 || revVer > Number.MAX_SAFE_INTEGER) {
    throw Object.assign(new Error("撤销回执缺少有效的 revocation_version"), { code: "invalid_payload" });
  }
  clean.revocation_version = revVer;
  clean.stopped = Boolean(raw.stopped);
  const permRaw = typeof raw.permission_state === "string" ? raw.permission_state.trim().toLowerCase() : "";
  clean.permission_state = PLAN_ACK_PERMISSION_STATES.has(permRaw) ? permRaw : "unknown";
  return /** @type {{ binding_id?: string, provider_id?: string, origin?: string, revocation_version: number, stopped: boolean, permission_state: string }} */ (clean);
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

/**
 * 向桌面端发送撤销停采回执（plan_sync.ack_revoke）。
 * @param {{ binding_id?: string, provider_id?: string, origin?: string, revocation_version: number, stopped: boolean, permission_state?: string }} ack
 * @returns {Promise<Record<string, unknown>>}
 */
export const ackPlanRevocation = async (ack = {}) => {
  const cleanAck = sanitizePlanRevocationAck(ack);
  return request("plan_sync.ack_revoke", cleanAck);
};

export const WORKFLOW_CHOICE_ID_RE = /^[a-zA-Z0-9_-]{1,128}$/;
export const MAX_WORKFLOW_SELECTED_VALUES = 16;
export const MAX_WORKFLOW_OPTION_LEN = 240;
export const MAX_WORKFLOW_CUSTOM_TEXT_LEN = 1000;

const FORBIDDEN_WORKFLOW_APPROVAL_KEYS = new Set([
  "decision",
  "approvalId",
  "approval_id",
  "approve",
  "allow_once",
  "allow_similar",
  "allow_all",
  "bypassApproval",
  "bypass_approval",
  "grantScope",
  "grant_scope",
  "workspaceGrant",
  "workspace_grant",
  "grantWorkspace",
  "grant_workspace",
  "autoApprove",
  "auto_approve",
  "approvalReceipt",
  "approval_receipt",
  "receipt",
  "policy",
  "override",
]);

function assertNoForbiddenWorkflowFields(obj) {
  for (const key of Object.keys(obj)) {
    if (FORBIDDEN_WORKFLOW_APPROVAL_KEYS.has(key)) {
      throw Object.assign(new Error(`工作流偏好应答禁止携带审批绕过字段：${key}`), {
        code: "forbidden_field",
      });
    }
  }
}

/**
 * 严格校验并清洗 `workflow.answer` 载荷（仅允许非审批偏好选择字段）。
 * @param {Record<string, unknown>} raw
 * @returns {{ choiceId: string, version: number, selectedValues: string[], customText?: string }}
 */
export function sanitizeWorkflowAnswerPayload(raw = {}) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw Object.assign(new Error("无效的工作流应答载荷对象"), { code: "invalid_payload" });
  }
  assertNoForbiddenWorkflowFields(raw);

  const rawChoiceId = raw.choiceId ?? raw.choice_id;
  if (typeof rawChoiceId !== "string") {
    throw Object.assign(new Error("choiceId 必须为非空字符串"), { code: "invalid_payload" });
  }
  const choiceId = rawChoiceId.trim();
  if (!choiceId || !WORKFLOW_CHOICE_ID_RE.test(choiceId)) {
    throw Object.assign(new Error("choiceId 格式无效或超过长度上限"), { code: "invalid_payload" });
  }

  const version = Number(raw.version);
  if (
    raw.version === undefined ||
    raw.version === null ||
    raw.version === "" ||
    typeof raw.version === "boolean" ||
    !Number.isInteger(version) ||
    version < 0 ||
    version > Number.MAX_SAFE_INTEGER
  ) {
    throw Object.assign(new Error("version 必须为非负整数"), { code: "invalid_payload" });
  }

  const rawSelected = raw.selectedValues ?? raw.selected_values;
  /** @type {string[]} */
  const selectedValues = [];
  if (rawSelected !== undefined && rawSelected !== null) {
    if (!Array.isArray(rawSelected)) {
      throw Object.assign(new Error("selectedValues 必须为字符串数组"), { code: "invalid_payload" });
    }
    if (rawSelected.length > MAX_WORKFLOW_SELECTED_VALUES) {
      throw Object.assign(
        new Error(`selectedValues 最多允许 ${MAX_WORKFLOW_SELECTED_VALUES} 项`),
        { code: "invalid_payload" }
      );
    }
    const seen = new Set();
    for (const item of rawSelected) {
      if (typeof item !== "string") {
        throw Object.assign(new Error("selectedValues 每项必须为非空字符串"), { code: "invalid_payload" });
      }
      const trimmed = item.trim();
      if (!trimmed) {
        throw Object.assign(new Error("selectedValues 不允许包含空字符串"), { code: "invalid_payload" });
      }
      if (trimmed.length > MAX_WORKFLOW_OPTION_LEN) {
        throw Object.assign(
          new Error(`单个选项长度不得超过 ${MAX_WORKFLOW_OPTION_LEN} 字符`),
          { code: "invalid_payload" }
        );
      }
      if (!seen.has(trimmed)) {
        seen.add(trimmed);
        selectedValues.push(trimmed);
      }
    }
  }

  const rawCustom = raw.customText ?? raw.custom_text;
  let customText = "";
  if (rawCustom !== undefined && rawCustom !== null) {
    if (typeof rawCustom !== "string") {
      throw Object.assign(new Error("customText 必须为字符串"), { code: "invalid_payload" });
    }
    customText = rawCustom.trim();
    if (customText.length > MAX_WORKFLOW_CUSTOM_TEXT_LEN) {
      throw Object.assign(
        new Error(`customText 长度不得超过 ${MAX_WORKFLOW_CUSTOM_TEXT_LEN} 字符`),
        { code: "invalid_payload" }
      );
    }
  }

  if (selectedValues.length === 0 && !customText) {
    throw Object.assign(new Error("请至少选择一项偏好或填写自定义说明"), { code: "invalid_payload" });
  }

  return {
    choiceId,
    version,
    selectedValues,
    ...(customText ? { customText } : {}),
  };
}

/**
 * 严格校验并清洗 `workflow.cancel` 载荷。
 * @param {string | Record<string, unknown>} raw
 * @returns {{ choiceId: string, version?: number }}
 */
export function sanitizeWorkflowCancelPayload(raw) {
  if (typeof raw === "string") {
    const choiceId = raw.trim();
    if (!choiceId || !WORKFLOW_CHOICE_ID_RE.test(choiceId)) {
      throw Object.assign(new Error("choiceId 格式无效或超过长度上限"), { code: "invalid_payload" });
    }
    return { choiceId };
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw Object.assign(new Error("无效的工作流取消参数"), { code: "invalid_payload" });
  }
  assertNoForbiddenWorkflowFields(raw);

  const rawChoiceId = raw.choiceId ?? raw.choice_id;
  if (typeof rawChoiceId !== "string") {
    throw Object.assign(new Error("choiceId 必须为非空字符串"), { code: "invalid_payload" });
  }
  const choiceId = rawChoiceId.trim();
  if (!choiceId || !WORKFLOW_CHOICE_ID_RE.test(choiceId)) {
    throw Object.assign(new Error("choiceId 格式无效或超过长度上限"), { code: "invalid_payload" });
  }

  if (raw.version !== undefined && raw.version !== null && raw.version !== "") {
    const version = Number(raw.version);
    if (
      typeof raw.version === "boolean" ||
      !Number.isInteger(version) ||
      version < 0 ||
      version > Number.MAX_SAFE_INTEGER
    ) {
      throw Object.assign(new Error("version 必须为非负整数"), { code: "invalid_payload" });
    }
    return { choiceId, version };
  }

  return { choiceId };
}

/**
 * 读取当前工作流进度与非审批偏好选择状态（workflow.get）。
 * @returns {Promise<Record<string, unknown>>}
 */
export const getWorkflowState = () => request("workflow.get");

/**
 * 提交非审批偏好决策应答（workflow.answer）。
 * @param {{ choiceId: string, version: number, selectedValues?: string[], customText?: string }} payload
 * @returns {Promise<Record<string, unknown>>}
 */
export const answerWorkflowChoice = async (payload = {}) => {
  const clean = sanitizeWorkflowAnswerPayload(payload);
  return request("workflow.answer", clean);
};

/**
 * 取消待应答偏好决策卡（workflow.cancel）。
 * @param {string | { choiceId: string, version?: number }} choiceIdOrPayload
 * @returns {Promise<Record<string, unknown>>}
 */
export const cancelWorkflowChoice = async (choiceIdOrPayload) => {
  const clean = sanitizeWorkflowCancelPayload(choiceIdOrPayload);
  return request("workflow.cancel", clean);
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
