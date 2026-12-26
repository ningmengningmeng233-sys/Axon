// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// 网页套餐额度自动识别雷达与单站绑定无感同步桥
// 安全边界：
// 1. 零第三方依赖、零 Cookie/Token/Header 落盘或打印；
// 2. 仅在已打开的控制台页面登录态上下文内执行只读探测；
// 3. 所有推送载荷经 api.js 单一清洗真源 sanitizePlanPushPayload 校验脱敏。

import { createPlanBindingStore } from "./plan_binding_store.js";
import {
  ackPlanRevocation,
  clampPlanPercent as clampPercent,
  getDashboard,
  normalizePlanHost as normalizeHost,
  parsePlanTimestampUnix as parseTimestampUnix,
  pushPlanQuota,
  sanitizeConsoleUrl,
  sanitizePlanPushPayload,
} from "./api.js";

export { sanitizeConsoleUrl, sanitizePlanPushPayload };

export const BOUND_PLAN_SITES_KEY = "bound_plan_sites";
export const MAX_BOUND_PLAN_SITES = 16;
export const PLAN_SYNC_ALARM_NAME = "plan-radar-periodic-sync";
export const PLAN_SYNC_PERIOD_MINUTES = 5;
export const PLAN_TAB_THROTTLE_MS = 30_000;

/**
 * @typedef {Object} PlanQuotaWindow
 * @property {string} label
 * @property {number} used_percent
 * @property {number} [reset_at_unix]
 * @property {number} [window_secs]
 * @property {string} [display_value]
 */

/**
 * @typedef {Object} PlanSyncPushPayload
 * @property {string} provider_id
 * @property {string} label
 * @property {string} source_host
 * @property {string} [console_url]
 * @property {string} [plan_label]
 * @property {"subscription" | "payg"} [billing_mode]
 * @property {PlanQuotaWindow[]} windows
 * @property {number} [native_balance]
 * @property {"USD" | "CNY"} [native_currency]
 */

/**
 * @typedef {Object} PlanSyncResult
 * @property {boolean} ok
 * @property {string} provider_id
 * @property {string} label
 * @property {string | null} plan_label
 * @property {PlanQuotaWindow[]} windows
 * @property {number | null} native_balance
 * @property {"USD" | "CNY" | null} native_currency
 * @property {string | null} console_url
 * @property {string} adapter_hint
 * @property {string} origin
 * @property {number} updated_at_ms
 * @property {string} summary
 */

/**
 * @typedef {Object} BoundPlanSite
 * @property {string} id
 * @property {string} origin
 * @property {string} consoleUrl
 * @property {string} label
 * @property {string} adapterHint
 * @property {number | null} lastSyncedAt
 * @property {string} lastSummary
 * @property {string} lastError
 */

function capitalizeWord(text) {
  const s = String(text ?? "").trim();
  if (!s) return "";
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function buildProviderSlug(host) {
  const cleaned = normalizeHost(host)
    .replace(/^(?:www|console|dash|dashboard|platform|app)\./, "")
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^[-_]+|[-_]+$/g, "");
  const slug = cleaned || "custom";
  return `webplan-${slug}`.slice(0, 48);
}

function cleanConsoleTitle(title, fallbackHost) {
  const cleaned = String(title ?? "")
    .replace(/\s*[-–|·]\s*(?:控制台|Console|Dashboard|Billing|Usage|阿里云|火山引擎|首页|Home).*$/i, "")
    .trim();
  return (cleaned || fallbackHost || "Console").slice(0, 80);
}

function sanitizeSafeErrorText(err) {
  const raw = typeof err === "string" ? err : err?.message ?? String(err ?? "同步失败");
  return String(raw)
    .replace(/(?:bearer|token|cookie|authorization|password|secret|sk-[a-z0-9_-]{8,})\s*[:=]?\s*\S+/gi, "[redacted]")
    .trim()
    .slice(0, 160);
}

function parseSafeOrigin(rawUrlOrOrigin) {
  const safeUrl = sanitizeConsoleUrl(rawUrlOrOrigin);
  if (!safeUrl) return null;
  try {
    return new URL(safeUrl).origin;
  } catch {
    return null;
  }
}

/**
 * 识别器 ①：解析 OpenDesign Cloud (`open-design.ai`) `/billing/snapshot` JSON 响应。
 * @param {Record<string, unknown>} json
 * @param {string} [sourceHost="open-design.ai"]
 * @param {string} [consoleUrl=""]
 * @returns {PlanSyncPushPayload}
 */
export function parseOpenDesignSnapshot(json, sourceHost = "open-design.ai", consoleUrl = "") {
  if (!json || typeof json !== "object" || Array.isArray(json)) {
    throw new Error("OpenDesign 响应格式无效");
  }
  const data = /** @type {Record<string, unknown>} */ (
    json.data && typeof json.data === "object" && !Array.isArray(json.data) ? json.data : json
  );

  const host = normalizeHost(sourceHost) || "open-design.ai";
  const safeConsoleUrl = sanitizeConsoleUrl(consoleUrl) || sanitizeConsoleUrl(`https://${host}/`);
  const planObj =
    data.plan && typeof data.plan === "object" && !Array.isArray(data.plan)
      ? /** @type {Record<string, unknown>} */ (data.plan)
      : null;
  const planLabel = planObj && typeof planObj.tier === "string" ? capitalizeWord(planObj.tier) : "";

  /** @type {PlanQuotaWindow[]} */
  const windows = [];
  const rawWindows = Array.isArray(data.designPlanWindows) ? data.designPlanWindows : [];

  for (const rawWin of rawWindows) {
    if (!rawWin || typeof rawWin !== "object" || Array.isArray(rawWin)) continue;
    const win = /** @type {Record<string, unknown>} */ (rawWin);
    const kind = typeof win.kind === "string" ? win.kind.trim().toLowerCase() : "";
    const limit = Number(win.limitCredits);
    const remaining = Number(win.remainingCredits);
    if (!Number.isFinite(limit) || limit <= 0 || !Number.isFinite(remaining)) continue;

    const usedPercent = clampPercent(((limit - remaining) / limit) * 100);
    if (!Number.isFinite(usedPercent)) continue;

    const label =
      kind === "7d" ? "7天窗口" : kind === "5h" ? "5h 窗口" : kind ? `${kind} 窗口` : "套餐窗口";

    /** @type {PlanQuotaWindow} */
    const parsedWin = {
      label,
      used_percent: usedPercent,
    };

    const resetUnix = parseTimestampUnix(win.resetsAt);
    if (resetUnix !== null) {
      parsedWin.reset_at_unix = resetUnix;
    }

    const startUnix = parseTimestampUnix(win.windowStart);
    if (startUnix !== null && resetUnix !== null && resetUnix > startUnix) {
      parsedWin.window_secs = resetUnix - startUnix;
    } else if (kind === "7d") {
      parsedWin.window_secs = 7 * 86400;
    } else if (kind === "5h") {
      parsedWin.window_secs = 5 * 3600;
    }

    windows.push(parsedWin);
  }

  const hasPlanWindows = windows.length > 0;
  const walletObj =
    data.apiWallet && typeof data.apiWallet === "object" && !Array.isArray(data.apiWallet)
      ? /** @type {Record<string, unknown>} */ (data.apiWallet)
      : null;

  /** @type {number | undefined} */
  let nativeBalance;
  /** @type {"USD" | undefined} */
  let nativeCurrency;

  if (walletObj && walletObj.balanceUsd !== undefined && walletObj.balanceUsd !== null && walletObj.balanceUsd !== "") {
    const balance = Number(walletObj.balanceUsd);
    if (Number.isFinite(balance) && balance >= 0) {
      nativeBalance = Math.round(balance * 10000) / 10000;
      nativeCurrency = "USD";
      windows.push({
        label: "API 钱包",
        used_percent: 0,
        display_value: `$${balance.toFixed(2)}`,
      });
    }
  }

  if (windows.length === 0) {
    throw new Error("未在 OpenDesign 响应中找到有效的套餐额度或钱包余额");
  }

  return sanitizePlanPushPayload({
    provider_id: "webplan-opendesign",
    label: "OpenDesign Cloud",
    source_host: host,
    ...(safeConsoleUrl ? { console_url: safeConsoleUrl } : {}),
    ...(planLabel ? { plan_label: planLabel } : {}),
    billing_mode: hasPlanWindows ? "subscription" : "payg",
    windows,
    ...(nativeBalance !== undefined ? { native_balance: nativeBalance, native_currency: nativeCurrency } : {}),
  });
}

/**
 * 识别器 ②：解析 New-API / One-API / Veloera / VoAPI 通用中转站 `/api/status` + `/api/user/self` 响应。
 * 按站点真实 `quota_per_unit`（默认 500000）换算剩余美元余额、累计已用美元、已用百分比与用户分组。
 * @param {Record<string, unknown> | null} statusJson
 * @param {Record<string, unknown> | null} selfJson
 * @param {string} pageUrl
 * @param {string} [pageTitle=""]
 * @returns {PlanSyncPushPayload}
 */
export function parseNewApiSnapshot(statusJson, selfJson, pageUrl, pageTitle = "") {
  const safeConsoleUrl = sanitizeConsoleUrl(pageUrl);
  const host = normalizeHost(pageUrl);
  if (!host) {
    throw new Error("中转站页面网址无效");
  }
  if (!selfJson || typeof selfJson !== "object" || Array.isArray(selfJson)) {
    throw new Error("New-API /api/user/self 响应格式无效");
  }
  if (selfJson.success === false) {
    throw new Error("中转站未登录或无权访问 /api/user/self");
  }

  const selfData = /** @type {Record<string, unknown>} */ (
    selfJson.data && typeof selfJson.data === "object" && !Array.isArray(selfJson.data)
      ? selfJson.data
      : selfJson
  );

  const hasQuota = selfData.quota !== undefined && selfData.quota !== null && Number.isFinite(Number(selfData.quota));
  const hasUsedQuota =
    selfData.used_quota !== undefined && selfData.used_quota !== null && Number.isFinite(Number(selfData.used_quota));
  if (!hasQuota && !hasUsedQuota) {
    throw new Error("未在 New-API 响应中找到有效 quota / used_quota 字段");
  }

  const statusObj =
    statusJson && typeof statusJson === "object" && !Array.isArray(statusJson)
      ? /** @type {Record<string, unknown>} */ (
          statusJson.data && typeof statusJson.data === "object" && !Array.isArray(statusJson.data)
            ? statusJson.data
            : statusJson
        )
      : {};

  const rawUnit = Number(statusObj.quota_per_unit);
  const quotaPerUnit = Number.isFinite(rawUnit) && rawUnit > 0 ? rawUnit : 500000;

  const remainingQuota = hasQuota ? Math.max(0, Number(selfData.quota)) : 0;
  const usedQuota = hasUsedQuota ? Math.max(0, Number(selfData.used_quota)) : 0;

  const remainingUsd = Math.round((remainingQuota / quotaPerUnit) * 10000) / 10000;
  const usedUsd = Math.round((usedQuota / quotaPerUnit) * 10000) / 10000;
  const totalUsd = remainingUsd + usedUsd;
  const usedPercent = totalUsd > 0 ? clampPercent((usedUsd / totalUsd) * 100) : 0;

  const systemName = typeof statusObj.system_name === "string" ? statusObj.system_name.trim() : "";
  const label = (systemName || cleanConsoleTitle(pageTitle, host)).slice(0, 80);
  const rawGroup = typeof selfData.group === "string" ? selfData.group.trim() : "";
  const planLabel = rawGroup ? rawGroup.slice(0, 48) : "";

  /** @type {PlanQuotaWindow[]} */
  const windows = [];
  if (totalUsd > 0) {
    windows.push({
      label: "额度用量",
      used_percent: usedPercent,
      display_value: `已用 $${usedUsd.toFixed(2)} / $${totalUsd.toFixed(2)}`,
    });
  }
  windows.push({
    label: "账户余额",
    used_percent: 0,
    display_value: `$${remainingUsd.toFixed(2)}`,
  });

  return sanitizePlanPushPayload({
    provider_id: buildProviderSlug(host),
    label,
    source_host: host,
    ...(safeConsoleUrl ? { console_url: safeConsoleUrl } : {}),
    ...(planLabel ? { plan_label: planLabel } : {}),
    billing_mode: "payg",
    windows,
    native_balance: remainingUsd,
    native_currency: "USD",
  });
}

function pickFiniteNumber(obj, keys) {
  if (!obj || typeof obj !== "object") return null;
  for (const key of keys) {
    const raw = obj[key];
    if (raw === undefined || raw === null || raw === "") continue;
    const num = Number(raw);
    if (Number.isFinite(num)) return num;
  }
  return null;
}

function pickNonEmptyString(obj, keys) {
  if (!obj || typeof obj !== "object") return "";
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === "string" && val.trim()) {
      return val.trim();
    }
  }
  return "";
}

function normalizeSub2ApiWindowLabel(rawKindOrLabel, fallbackLabel) {
  const s = String(rawKindOrLabel ?? "").trim();
  const lower = s.toLowerCase();
  if (/\b5\s*h\b|five[_-]?hour|5\s*小时/.test(lower)) return { label: "5h 窗口", window_secs: 5 * 3600 };
  if (/\b(?:24\s*h|1\s*d)\b|daily|day|每日|今日/.test(lower)) return { label: "每日额度", window_secs: 86400 };
  if (/\b7\s*d\b|weekly|week|7\s*天|本周/.test(lower)) return { label: "7天窗口", window_secs: 7 * 86400 };
  if (/\b30\s*d\b|monthly|month|月度|本月/.test(lower)) return { label: "月度额度", window_secs: 30 * 86400 };
  return { label: (s || fallbackLabel).slice(0, 48), window_secs: undefined };
}

/**
 * 识别器 ③：解析 Sub2API / 通用中转订阅后台（`/api/v1/subscription`、`/api/v1/user/me`、`/api/usage/token/`）。
 * @param {Record<string, unknown> | null} subJson
 * @param {Record<string, unknown> | null} meJson
 * @param {string} pageUrl
 * @param {string} [pageTitle=""]
 * @returns {PlanSyncPushPayload}
 */
export function parseSub2ApiSnapshot(subJson, meJson, pageUrl, pageTitle = "") {
  const safeConsoleUrl = sanitizeConsoleUrl(pageUrl);
  const host = normalizeHost(pageUrl);
  if (!host) {
    throw new Error("订阅站页面网址无效");
  }

  const unwrap = (raw) => {
    if (!raw || typeof raw !== "object") return null;
    if (raw.data && typeof raw.data === "object") return raw.data;
    return raw;
  };

  let subRoot = unwrap(subJson);
  if (Array.isArray(subRoot)) {
    subRoot =
      subRoot.find((item) => item && typeof item === "object" && String(item.status ?? "").toLowerCase() === "active") ??
      subRoot[0] ??
      null;
  } else if (subRoot && typeof subRoot === "object") {
    const arr = Array.isArray(subRoot.subscriptions)
      ? subRoot.subscriptions
      : Array.isArray(subRoot.items)
        ? subRoot.items
        : Array.isArray(subRoot.list)
          ? subRoot.list
          : null;
    if (arr && arr.length > 0) {
      subRoot =
        arr.find((item) => item && typeof item === "object" && String(item.status ?? "").toLowerCase() === "active") ??
        arr[0];
    } else if (subRoot.active_subscription && typeof subRoot.active_subscription === "object") {
      subRoot = subRoot.active_subscription;
    } else if (subRoot.subscription && typeof subRoot.subscription === "object") {
      subRoot = subRoot.subscription;
    }
  }

  const meRoot = unwrap(meJson);
  const subObj = subRoot && typeof subRoot === "object" && !Array.isArray(subRoot) ? subRoot : null;
  const meObj = meRoot && typeof meRoot === "object" && !Array.isArray(meRoot) ? meRoot : null;

  if (!subObj && !meObj) {
    throw new Error("Sub2API 响应格式无效");
  }

  const currencyHint = pickNonEmptyString(subObj, ["currency"]) || pickNonEmptyString(meObj, ["currency"]);
  const currency = currencyHint.toUpperCase() === "CNY" ? "CNY" : "USD";
  const curSym = currency === "CNY" ? "¥" : "$";

  /** @type {PlanQuotaWindow[]} */
  const windows = [];
  const seenLabels = new Set();

  const pushWindow = (label, usedPercent, extra = {}) => {
    const cleanLabel = String(label ?? "").trim().slice(0, 48);
    if (!cleanLabel || seenLabels.has(cleanLabel)) return;
    const pct = clampPercent(usedPercent);
    if (!Number.isFinite(pct)) return;
    seenLabels.add(cleanLabel);
    /** @type {PlanQuotaWindow} */
    const win = {
      label: cleanLabel,
      used_percent: pct,
    };
    if (extra.resetUnix !== null && extra.resetUnix !== undefined) {
      win.reset_at_unix = extra.resetUnix;
    }
    if (Number.isFinite(extra.windowSecs) && extra.windowSecs > 0) {
      win.window_secs = Math.floor(extra.windowSecs);
    }
    if (typeof extra.displayValue === "string" && extra.displayValue.trim()) {
      win.display_value = extra.displayValue.trim().slice(0, 48);
    }
    windows.push(win);
  };

  const addUsedLimitWindow = (label, used, limit, remaining, resetRaw, windowSecs, isMoney = true) => {
    if (limit !== null && limit > 0) {
      let actualUsed = used;
      if (actualUsed === null && remaining !== null) {
        actualUsed = Math.max(0, limit - remaining);
      }
      if (actualUsed !== null && actualUsed >= 0) {
        const pct = clampPercent((actualUsed / limit) * 100);
        const resetUnix = parseTimestampUnix(resetRaw);
        const displayValue = isMoney ? `${curSym}${actualUsed.toFixed(2)} / ${curSym}${limit.toFixed(2)}` : undefined;
        pushWindow(label, pct, { resetUnix, windowSecs, displayValue });
        return true;
      }
    }
    return false;
  };

  // 1) 数组型 windows / quotas
  const rawWinList = Array.isArray(subObj?.windows)
    ? subObj.windows
    : Array.isArray(subObj?.quotas)
      ? subObj.quotas
      : Array.isArray(meObj?.windows)
        ? meObj.windows
        : [];
  for (const item of rawWinList) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const meta = normalizeSub2ApiWindowLabel(item.label || item.kind || item.name, "订阅额度");
    const limit = pickFiniteNumber(item, ["limit_usd", "limit", "total_quota", "total", "limit_credits"]);
    const used = pickFiniteNumber(item, ["used_usd", "usage_usd", "used", "used_quota", "used_credits"]);
    const remaining = pickFiniteNumber(item, ["remaining_usd", "remaining", "remaining_quota", "remaining_credits"]);
    const resetRaw = item.reset_at ?? item.resets_at ?? item.reset_at_unix ?? item.expires_at;
    const added = addUsedLimitWindow(meta.label, used, limit, remaining, resetRaw, item.window_secs ?? meta.window_secs, true);
    if (!added) {
      const pct = pickFiniteNumber(item, ["used_percent", "usage_percent", "percent"]);
      if (pct !== null) {
        pushWindow(meta.label, pct, {
          resetUnix: parseTimestampUnix(resetRaw),
          windowSecs: item.window_secs ?? meta.window_secs,
        });
      }
    }
  }

  // 2) 扁平周期字段（Sub2API 典型结构：daily/weekly/monthly_usage_usd & limit_usd）
  const primary = subObj ?? meObj;
  const fallbackReset =
    primary?.reset_at ?? primary?.resets_at ?? primary?.current_period_end ?? primary?.expires_at ?? null;

  const periodSpecs = [
    {
      label: "5h 窗口",
      windowSecs: 5 * 3600,
      usedKeys: ["five_hour_usage_usd", "five_hour_used_usd", "five_hour_used", "usage_5h", "used_5h"],
      limitKeys: ["five_hour_limit_usd", "five_hour_limit", "limit_5h"],
      remKeys: ["five_hour_remaining_usd", "five_hour_remaining", "remaining_5h"],
      resetKeys: ["five_hour_reset_at", "five_hour_resets_at"],
    },
    {
      label: "每日额度",
      windowSecs: 86400,
      usedKeys: ["daily_usage_usd", "daily_used_usd", "daily_used", "today_used_usd", "today_used"],
      limitKeys: ["daily_limit_usd", "daily_limit", "daily_quota"],
      remKeys: ["daily_remaining_usd", "daily_remaining"],
      resetKeys: ["daily_reset_at", "daily_resets_at"],
    },
    {
      label: "7天窗口",
      windowSecs: 7 * 86400,
      usedKeys: ["weekly_usage_usd", "weekly_used_usd", "weekly_used"],
      limitKeys: ["weekly_limit_usd", "weekly_limit", "weekly_quota"],
      remKeys: ["weekly_remaining_usd", "weekly_remaining"],
      resetKeys: ["weekly_reset_at", "weekly_resets_at"],
    },
    {
      label: "月度额度",
      windowSecs: 30 * 86400,
      usedKeys: ["monthly_usage_usd", "monthly_used_usd", "monthly_used"],
      limitKeys: ["monthly_limit_usd", "monthly_limit", "monthly_quota"],
      remKeys: ["monthly_remaining_usd", "monthly_remaining"],
      resetKeys: ["monthly_reset_at", "monthly_resets_at", "current_period_end"],
    },
  ];

  for (const spec of periodSpecs) {
    const used = pickFiniteNumber(subObj, spec.usedKeys) ?? pickFiniteNumber(meObj, spec.usedKeys);
    const limit = pickFiniteNumber(subObj, spec.limitKeys) ?? pickFiniteNumber(meObj, spec.limitKeys);
    const rem = pickFiniteNumber(subObj, spec.remKeys) ?? pickFiniteNumber(meObj, spec.remKeys);
    let resetRaw = null;
    for (const rk of spec.resetKeys) {
      if (subObj?.[rk] !== undefined) {
        resetRaw = subObj[rk];
        break;
      }
      if (meObj?.[rk] !== undefined) {
        resetRaw = meObj[rk];
        break;
      }
    }
    addUsedLimitWindow(spec.label, used, limit, rem, resetRaw, spec.windowSecs, true);
  }

  // 3) 若未匹配到具体周期窗口，尝试通用总订阅额度（如 /api/usage/token/ 的 total_used/total_granted）
  if (windows.length === 0) {
    const used =
      pickFiniteNumber(subObj, ["used_usd", "usage_usd", "total_used", "used_quota", "used"]) ??
      pickFiniteNumber(meObj, ["used_usd", "usage_usd", "total_used", "used_quota", "used"]);
    const limit =
      pickFiniteNumber(subObj, ["limit_usd", "total_granted", "total_quota", "quota_limit", "limit"]) ??
      pickFiniteNumber(meObj, ["limit_usd", "total_granted", "total_quota", "quota_limit", "limit"]);
    const rem =
      pickFiniteNumber(subObj, ["remaining_usd", "total_available", "remaining_quota", "remaining"]) ??
      pickFiniteNumber(meObj, ["remaining_usd", "total_available", "remaining_quota", "remaining"]);
    const added = addUsedLimitWindow("订阅额度", used, limit, rem, fallbackReset, undefined, true);
    if (!added) {
      const pct =
        pickFiniteNumber(subObj, ["used_percent", "usage_percent"]) ??
        pickFiniteNumber(meObj, ["used_percent", "usage_percent"]);
      if (pct !== null) {
        pushWindow("订阅额度", pct, { resetUnix: parseTimestampUnix(fallbackReset) });
      }
    }
  }

  const hasSubWindows = windows.length > 0;

  // 4) 账户余额
  const balance =
    pickFiniteNumber(meObj, ["balance_usd", "balance", "credit_balance", "wallet_balance"]) ??
    pickFiniteNumber(subObj, ["balance_usd", "balance", "credit_balance", "wallet_balance"]);

  /** @type {number | undefined} */
  let nativeBalance;
  /** @type {"USD" | "CNY" | undefined} */
  let nativeCurrency;

  if (balance !== null && balance >= 0) {
    nativeBalance = Math.round(balance * 10000) / 10000;
    nativeCurrency = currency;
    pushWindow("账户余额", 0, { displayValue: `${curSym}${balance.toFixed(2)}` });
  }

  if (windows.length === 0) {
    throw new Error("未在 Sub2API 响应中找到有效的订阅额度或余额信息");
  }

  const rawPlanName =
    pickNonEmptyString(subObj, ["plan_name", "group_name", "tier", "name"]) ||
    (subObj?.plan && typeof subObj.plan === "object" ? pickNonEmptyString(subObj.plan, ["name", "tier"]) : "") ||
    pickNonEmptyString(meObj, ["plan_name", "group_name", "group", "tier"]);
  const planLabel = rawPlanName && !/@/.test(rawPlanName) ? rawPlanName.slice(0, 48) : "";

  const siteLabel =
    pickNonEmptyString(subObj, ["site_name", "system_name"]) ||
    pickNonEmptyString(meObj, ["site_name", "system_name"]) ||
    cleanConsoleTitle(pageTitle, host);

  return sanitizePlanPushPayload({
    provider_id: buildProviderSlug(host),
    label: siteLabel.slice(0, 80),
    source_host: host,
    ...(safeConsoleUrl ? { console_url: safeConsoleUrl } : {}),
    ...(planLabel ? { plan_label: planLabel } : {}),
    billing_mode: hasSubWindows ? "subscription" : "payg",
    windows,
    ...(nativeBalance !== undefined ? { native_balance: nativeBalance, native_currency: nativeCurrency } : {}),
  });
}

/**
 * 识别器 ④：解析硅基流动控制台（`cloud.siliconflow.cn` / `.com`）同源 `/user/info` JSON 响应。
 * @param {Record<string, unknown>} infoJson
 * @param {string} pageUrl
 * @param {string} [pageTitle=""]
 * @returns {PlanSyncPushPayload}
 */
export function parseSiliconFlowSnapshot(infoJson, pageUrl, pageTitle = "") {
  const safeConsoleUrl = sanitizeConsoleUrl(pageUrl);
  const host = normalizeHost(pageUrl) || "cloud.siliconflow.cn";
  if (!infoJson || typeof infoJson !== "object" || Array.isArray(infoJson)) {
    throw new Error("硅基流动响应格式无效");
  }
  const data = /** @type {Record<string, unknown>} */ (
    infoJson.data && typeof infoJson.data === "object" && !Array.isArray(infoJson.data) ? infoJson.data : infoJson
  );

  const totalBalance = pickFiniteNumber(data, ["totalBalance", "total_balance", "balance"]);
  const chargeBalance = pickFiniteNumber(data, ["chargeBalance", "charge_balance"]);
  const giftBalance = pickFiniteNumber(data, ["giftBalance", "gift_balance"]);

  const resolvedTotal =
    totalBalance !== null && totalBalance >= 0
      ? totalBalance
      : chargeBalance !== null && chargeBalance >= 0
        ? chargeBalance + Math.max(0, giftBalance ?? 0)
        : null;

  if (resolvedTotal === null) {
    throw new Error("未在硅基流动响应中找到有效余额字段");
  }

  const explicitCur = pickNonEmptyString(data, ["currency"]).toUpperCase();
  /** @type {"USD" | "CNY"} */
  const currency = explicitCur === "USD" || explicitCur === "CNY" ? explicitCur : host.endsWith(".com") ? "USD" : "CNY";
  const sym = currency === "USD" ? "$" : "¥";

  /** @type {PlanQuotaWindow[]} */
  const windows = [
    {
      label: "总余额",
      used_percent: 0,
      display_value: `${sym}${resolvedTotal.toFixed(2)}`,
    },
  ];
  if (giftBalance !== null && giftBalance > 0) {
    windows.push({
      label: "赠送余额",
      used_percent: 0,
      display_value: `${sym}${giftBalance.toFixed(2)}`,
    });
  }

  const category = pickNonEmptyString(data, ["category", "role", "tier"]);
  const planLabel = category && !/^(?:user|normal)$/i.test(category) ? capitalizeWord(category).slice(0, 48) : "";

  return sanitizePlanPushPayload({
    provider_id: "webplan-siliconflow",
    label: "硅基流动",
    source_host: host,
    ...(safeConsoleUrl ? { console_url: safeConsoleUrl } : {}),
    ...(planLabel ? { plan_label: planLabel } : {}),
    billing_mode: "payg",
    windows,
    native_balance: Math.round(resolvedTotal * 10000) / 10000,
    native_currency: currency,
  });
}

function detectSiteProfile(host, title, text) {
  const lowerHost = host.toLowerCase();
  const combined = `${lowerHost} ${String(title ?? "").toLowerCase()} ${String(text ?? "").slice(0, 800).toLowerCase()}`;

  if (lowerHost === "open-design.ai" || lowerHost.endsWith(".open-design.ai")) {
    return { provider_id: "webplan-opendesign", label: "OpenDesign Cloud", adapterHint: "opendesign" };
  }
  if (
    lowerHost.includes("bailian") ||
    lowerHost.includes("dashscope") ||
    lowerHost.includes("modelstudio") ||
    (lowerHost.includes("aliyun") && (combined.includes("百炼") || combined.includes("coding plan") || combined.includes("model studio")))
  ) {
    return { provider_id: "webplan-aliyun-bailian", label: "阿里云百炼", adapterHint: "bailian" };
  }
  if (
    lowerHost.includes("volcengine") ||
    lowerHost.includes("volces") ||
    combined.includes("火山方舟")
  ) {
    return { provider_id: "webplan-volcengine-ark", label: "火山方舟", adapterHint: "ark" };
  }
  if (lowerHost.includes("siliconflow")) {
    return { provider_id: "webplan-siliconflow", label: "硅基流动", adapterHint: "siliconflow" };
  }
  if (lowerHost.includes("deepseek")) {
    return { provider_id: "webplan-deepseek", label: "DeepSeek", adapterHint: "generic" };
  }

  const cleanedTitle = String(title ?? "")
    .replace(/\s*[-–|·]\s*(?:控制台|Console|Dashboard|Billing|Usage|阿里云|火山引擎).*$/i, "")
    .trim();
  return {
    provider_id: buildProviderSlug(host),
    label: (cleanedTitle || host).slice(0, 80),
    adapterHint: "generic",
  };
}

function parseDurationSeconds(snippet) {
  if (!snippet) return null;
  let total = 0;
  let matched = false;

  const dayMatch = snippet.match(/(\d+)\s*(?:天|days?|d)\b/i) || snippet.match(/(\d+)\s*天/);
  if (dayMatch) {
    total += Number(dayMatch[1]) * 86400;
    matched = true;
  }
  const hourMatch = snippet.match(/(\d+)\s*(?:小时|时|hours?|hrs?|h)/i);
  if (hourMatch) {
    total += Number(hourMatch[1]) * 3600;
    matched = true;
  }
  const minMatch = snippet.match(/(\d+)\s*(?:分钟|分|minutes?|mins?|m)\b/i) || snippet.match(/(\d+)\s*(?:分钟|分)/);
  if (minMatch) {
    total += Number(minMatch[1]) * 60;
    matched = true;
  }
  const secMatch = snippet.match(/(\d+)\s*(?:秒|seconds?|secs?|s)\b/i);
  if (secMatch) {
    total += Number(secMatch[1]);
    matched = true;
  }
  return matched && total > 0 ? total : null;
}

function inferWindowMeta(contextText, fallbackIndex) {
  const ctx = String(contextText ?? "").trim();
  const lower = ctx.toLowerCase();

  if (/\b5\s*h\b|5\s*小时/.test(lower)) {
    return { label: "5h 窗口", window_secs: 5 * 3600 };
  }
  if (/\b7\s*d\b|7\s*天|本周|周额度|weekly/.test(lower)) {
    return { label: "7天窗口", window_secs: 7 * 86400 };
  }
  if (/\b(?:24\s*h|1\s*d)\b|今日|每日|日额度|daily/.test(lower)) {
    return { label: "每日额度", window_secs: 86400 };
  }
  if (/\b30\s*d\b|本月|每月|月度|月额度|monthly/.test(lower)) {
    return { label: "月度额度", window_secs: 30 * 86400 };
  }
  if (/coding\s*plan/i.test(ctx)) {
    return { label: "Coding Plan 额度", window_secs: undefined };
  }
  if (/资源包|推理包/.test(ctx)) {
    return { label: "资源包额度", window_secs: undefined };
  }
  if (/\btokens?\b/i.test(ctx)) {
    return { label: "Token 额度", window_secs: undefined };
  }

  return { label: fallbackIndex === 0 ? "套餐额度" : `套餐额度 ${fallbackIndex + 1}`, window_secs: undefined };
}

function extractPlanLabel(normalizedText) {
  const explicit = normalizedText.match(
    /(?:当前套餐|套餐类型|订阅计划|当前计划|Current\s*Plan|Plan\s*Tier|Plan|Tier|Subscription)\s*[:：]\s*([^\n|·,，]{2,36})/i
  );
  if (explicit) {
    const candidate = explicit[1].trim();
    if (candidate && !/%|¥|\$|剩余|已用|remaining|used/i.test(candidate)) {
      return candidate.slice(0, 48);
    }
  }
  const codingPlan = normalizedText.match(/\b(Coding\s*Plan(?:\s+(?:Pro|Plus|Max|Lite|Team|Free))?)\b/i);
  if (codingPlan) return codingPlan[1].replace(/\s+/g, " ").trim();

  const tierLine = normalizedText.match(
    /(?:^|\n)\s*((?:Plus|Pro|Max|Team|Enterprise|Starter|Free)(?:\s+Plan)?|旗舰版|专业版|尊享版|标准版|基础版|个人版|体验版)\s*(?:\n|$)/im
  );
  if (tierLine) return capitalizeWord(tierLine[1].trim());

  return "";
}

function extractBalance(normalizedText) {
  const lines = normalizedText.split("\n");
  const balanceLineHintRe = /(?:余额|钱包|可用额度|代金券|赠送金额|充值余额|balance|wallet|credits?\s*balance|remaining\s*credits?)/i;

  for (const line of lines) {
    if (!balanceLineHintRe.test(line)) continue;
    const usdMatch =
      line.match(/\$\s*(\d+(?:,\d{3})*(?:\.\d{1,4})?)/) ||
      line.match(/\bUSD\s*[:：]?\s*(\d+(?:,\d{3})*(?:\.\d{1,4})?)/i);
    if (usdMatch) {
      const val = Number(usdMatch[1].replace(/,/g, ""));
      if (Number.isFinite(val) && val >= 0) {
        return { balance: val, currency: /** @type {"USD"} */ ("USD"), display: `$${val.toFixed(2)}` };
      }
    }
    const cnyMatch =
      line.match(/[¥￥]\s*(\d+(?:,\d{3})*(?:\.\d{1,4})?)/) ||
      line.match(/\bCNY\s*[:：]?\s*(\d+(?:,\d{3})*(?:\.\d{1,4})?)/i) ||
      line.match(/(\d+(?:,\d{3})*(?:\.\d{1,4})?)\s*元/);
    if (cnyMatch) {
      const val = Number(cnyMatch[1].replace(/,/g, ""));
      if (Number.isFinite(val) && val >= 0) {
        return { balance: val, currency: /** @type {"CNY"} */ ("CNY"), display: `¥${val.toFixed(2)}` };
      }
    }
  }
  return null;
}

/**
 * 识别器 ⑤ & ⑥：针对阿里云百炼、火山方舟、硅基流动降级、OpenDesign 降级及任意未知 AI 控制台页面，
 * 从页面可见文本提取套餐名、已用/剩余百分比、重置倒计时与账户余额，并附带脱敏 `console_url`。
 * @param {string} text
 * @param {string} [title=""]
 * @param {string} [url=""]
 * @param {{ nowMs?: number }} [options={}]
 * @returns {PlanSyncPushPayload}
 */
export function extractGenericConsoleQuotaFromText(text, title = "", url = "", options = {}) {
  let parsedUrl;
  try {
    parsedUrl = new URL(String(url ?? ""));
  } catch {
    throw new Error("当前页面网址无效，无法识别控制台来源");
  }
  if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
    throw new Error("当前页面不是网页控制台（仅支持 http/https 页面）");
  }

  const host = parsedUrl.hostname.toLowerCase();
  const safeConsoleUrl = sanitizeConsoleUrl(url);
  const normalized = String(text ?? "")
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t\f\v]+/g, " ")
    .replace(/\n{2,}/g, "\n")
    .trim();

  if (normalized.length < 4) {
    throw new Error("当前页面未检测到可读内容，请确认控制台已加载完成");
  }

  const nowMs = Number.isFinite(options?.nowMs) ? Number(options.nowMs) : Date.now();
  const nowSec = Math.floor(nowMs / 1000);
  const profile = detectSiteProfile(host, title, normalized);
  const planLabel = extractPlanLabel(normalized);

  /** @type {Array<{ start: number, end: number, usedPercent: number, prefix: string }>} */
  const rawMatches = [];
  const percentLinePatterns = [
    {
      re: /([^\n%]{0,48}?)(?:剩余额度|额度剩余|还剩|剩余)\s*[:：]?\s*(\d+(?:\.\d+)?)\s*%/gi,
      isRemaining: true,
      pctGroup: 2,
      prefixGroup: 1,
    },
    {
      re: /([^\n%]{0,48}?)(?:已使用|已消耗|已用额度|使用率|已用)\s*[:：]?\s*(\d+(?:\.\d+)?)\s*%/gi,
      isRemaining: false,
      pctGroup: 2,
      prefixGroup: 1,
    },
    {
      re: /([^\n%]{0,48}?)(?:Remaining|Left|Available)\s*[:：]?\s*(\d+(?:\.\d+)?)\s*%/gi,
      isRemaining: true,
      pctGroup: 2,
      prefixGroup: 1,
    },
    {
      re: /([^\n%]{0,48}?)(?:Used|Usage|Consumed)\s*[:：]?\s*(\d+(?:\.\d+)?)\s*%/gi,
      isRemaining: false,
      pctGroup: 2,
      prefixGroup: 1,
    },
    {
      re: /([^\n%]{0,48}?)(\d+(?:\.\d+)?)\s*%\s*(?:remaining|left|available|剩余)/gi,
      isRemaining: true,
      pctGroup: 2,
      prefixGroup: 1,
    },
    {
      re: /([^\n%]{0,48}?)(\d+(?:\.\d+)?)\s*%\s*(?:used|consumed|已用|已使用)/gi,
      isRemaining: false,
      pctGroup: 2,
      prefixGroup: 1,
    },
  ];

  for (const pat of percentLinePatterns) {
    pat.re.lastIndex = 0;
    let m;
    while ((m = pat.re.exec(normalized)) !== null) {
      const start = m.index;
      const end = pat.re.lastIndex;
      const rawPct = Number(m[pat.pctGroup]);
      if (!Number.isFinite(rawPct)) continue;
      const usedPercent = clampPercent(pat.isRemaining ? 100 - rawPct : rawPct);
      const overlaps = rawMatches.some((prev) => start < prev.end && end > prev.start);
      if (!overlaps) {
        rawMatches.push({
          start,
          end,
          usedPercent,
          prefix: String(m[pat.prefixGroup] ?? "").trim(),
        });
      }
    }
  }

  rawMatches.sort((a, b) => a.start - b.start);

  /** @type {PlanQuotaWindow[]} */
  const windows = [];
  const seenLabels = new Set();

  for (let i = 0; i < rawMatches.length; i++) {
    const cur = rawMatches[i];
    const nextStart = i + 1 < rawMatches.length ? rawMatches[i + 1].start : normalized.length;

    let contextForLabel = cur.prefix;
    if (!/\b(?:5h|7d|24h|1d|30d)\b|小时|天|周|月|日|coding|token|资源包/i.test(contextForLabel)) {
      const beforeChunk = normalized.slice(Math.max(0, cur.start - 64), cur.start);
      const prevLines = beforeChunk.split("\n").map((s) => s.trim()).filter(Boolean);
      const prevLine = prevLines[prevLines.length - 1] ?? "";
      if (prevLine && !/%|\$|¥|￥/.test(prevLine)) {
        contextForLabel = `${prevLine} ${contextForLabel}`.trim();
      }
    }

    const meta = inferWindowMeta(contextForLabel, windows.length);
    if (seenLabels.has(meta.label)) continue;
    seenLabels.add(meta.label);

    /** @type {PlanQuotaWindow} */
    const win = {
      label: meta.label,
      used_percent: cur.usedPercent,
      ...(meta.window_secs ? { window_secs: meta.window_secs } : {}),
    };

    const tailSlice = normalized.slice(cur.end, Math.min(nextStart, cur.end + 96));
    const resetLine = tailSlice.match(
      /([^\n]*(?:重置|刷新|倒计时|reset|resets|refresh)[^\n]*|[^\n]*\b\d+\s*[dh]\s*\d+\s*[hm]\b[^\n]*)/i
    );
    const secs = resetLine ? parseDurationSeconds(resetLine[1]) : null;
    if (secs !== null) {
      win.reset_at_unix = nowSec + secs;
    }

    windows.push(win);
    if (windows.length >= 5) break;
  }

  const balanceInfo = extractBalance(normalized);
  const hasUsageWindows = windows.length > 0;
  if (balanceInfo && windows.length < 6) {
    const walletLabel = profile.provider_id === "webplan-opendesign" ? "API 钱包" : "账户余额";
    windows.push({
      label: walletLabel,
      used_percent: 0,
      display_value: balanceInfo.display,
    });
  }

  if (windows.length === 0) {
    throw new Error("当前页面未识别到套餐额度、百分比或账户余额信息，请先打开套餐用量/账单页面后再同步。");
  }

  return sanitizePlanPushPayload({
    provider_id: profile.provider_id,
    label: profile.label,
    source_host: host,
    ...(safeConsoleUrl ? { console_url: safeConsoleUrl } : {}),
    ...(planLabel ? { plan_label: planLabel } : {}),
    billing_mode: hasUsageWindows ? "subscription" : "payg",
    windows,
    ...(balanceInfo
      ? { native_balance: balanceInfo.balance, native_currency: balanceInfo.currency }
      : {}),
  });
}

function invokeExtAsync(target, method, ...args) {
  const fn = target?.[method];
  if (typeof fn !== "function") return Promise.resolve(undefined);
  return new Promise((resolve, reject) => {
    let settled = false;
    const finish = (val) => {
      if (settled) return;
      settled = true;
      const lastErr = globalThis.chrome?.runtime?.lastError;
      if (lastErr) reject(new Error(lastErr.message || String(lastErr)));
      else resolve(val);
    };
    try {
      const ret = globalThis.browser ? fn.apply(target, args) : fn.apply(target, [...args, finish]);
      if (ret && typeof ret.then === "function") {
        ret.then(
          (val) => {
            if (!settled) {
              settled = true;
              resolve(val);
            }
          },
          (err) => {
            if (!settled) {
              settled = true;
              reject(err);
            }
          }
        );
      }
    } catch (err) {
      if (!settled) {
        settled = true;
        reject(err);
      }
    }
  });
}

/**
 * 注入到目标控制台页面执行的自包含只读 6 类识别采集器（严禁引用外部闭包、严禁导出任何 Cookie/Token）。
 * 1. OpenDesign Cloud (`/api/v1/workspaces/<ws>/billing/snapshot`)
 * 2. SiliconFlow (`cloud.siliconflow.cn`/`.com` `/api/v1/user/info`)
 * 3. 阿里云百炼 / 火山方舟（文本高精度解析）
 * 4. New-API / One-API / Veloera / VoAPI（同源 `/api/status` + `/api/user/self`）
 * 5. Sub2API / 通用中转订阅（同源 `/api/v1/subscription` + `/api/v1/user/me` + `/api/usage/token/`）
 * 6. 未知网站通用中英文文本提取兜底
 */
export async function collectConsoleQuotaInPage() {
  const getFallbackText = () => document.body?.innerText || document.body?.textContent || "";
  const pageTitle = document.title || "";
  const pageUrl = window.location.href;
  const host = (window.location.hostname || "").toLowerCase();

  const textFallback = () => ({
    kind: "page_text",
    text: getFallbackText(),
    title: pageTitle,
    url: pageUrl,
  });

  const fetchJsonSafe = async (url, extraHeaders = null, timeoutMs = 3500) => {
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    const timer = controller ? setTimeout(() => controller.abort(), timeoutMs) : null;
    try {
      const opts = {
        method: "GET",
        credentials: "include",
        headers: {
          Accept: "application/json",
          ...(extraHeaders || {}),
        },
        ...(controller ? { signal: controller.signal } : {}),
      };
      const res = await fetch(url, opts);
      if (!res.ok) return null;
      const ct = (res.headers?.get?.("content-type") || "").toLowerCase();
      if (ct && !ct.includes("json") && !ct.includes("text/plain")) return null;
      const data = await res.json();
      return data && typeof data === "object" ? data : null;
    } catch {
      return null;
    } finally {
      if (timer) clearTimeout(timer);
    }
  };

  // ① OpenDesign Cloud
  if (host === "open-design.ai" || host.endsWith(".open-design.ai")) {
    try {
      let wsId = "";
      const pathMatch = window.location.pathname.match(/\/workspaces\/([a-zA-Z0-9_-]+)/);
      if (pathMatch) {
        wsId = pathMatch[1];
      } else {
        const params = new URLSearchParams(window.location.search);
        wsId = params.get("workspaceId") || params.get("workspace") || "";
      }

      if (!wsId) {
        const wsJson = await fetchJsonSafe("https://amr-api.open-design.ai/api/v1/workspaces");
        if (wsJson) {
          const list = Array.isArray(wsJson)
            ? wsJson
            : Array.isArray(wsJson.workspaces)
              ? wsJson.workspaces
              : Array.isArray(wsJson.items)
                ? wsJson.items
                : Array.isArray(wsJson.data)
                  ? wsJson.data
                  : [];
          const first = list[0];
          if (first && typeof first.id === "string") wsId = first.id;
          else if (typeof wsJson.id === "string") wsId = wsJson.id;
          else if (typeof wsJson.workspace?.id === "string") wsId = wsJson.workspace.id;
          else if (typeof wsJson.currentWorkspaceId === "string") wsId = wsJson.currentWorkspaceId;
          else if (typeof wsJson.workspaceId === "string") wsId = wsJson.workspaceId;
        }
      }

      if (!wsId) return textFallback();
      const json = await fetchJsonSafe(
        `https://amr-api.open-design.ai/api/v1/workspaces/${encodeURIComponent(wsId)}/billing/snapshot`
      );
      if (!json) return textFallback();
      return {
        kind: "opendesign_json",
        json,
        fallbackText: getFallbackText(),
        title: pageTitle,
        url: pageUrl,
      };
    } catch {
      return textFallback();
    }
  }

  // ④ 硅基流动控制台
  if (host.includes("siliconflow")) {
    try {
      const infoJson =
        (await fetchJsonSafe("/api/v1/user/info")) ||
        (await fetchJsonSafe("/v1/user/info"));
      const d = infoJson?.data && typeof infoJson.data === "object" ? infoJson.data : infoJson;
      if (d && (d.totalBalance !== undefined || d.total_balance !== undefined || d.balance !== undefined)) {
        return {
          kind: "siliconflow_json",
          infoJson,
          fallbackText: getFallbackText(),
          title: pageTitle,
          url: pageUrl,
        };
      }
    } catch {}
    return textFallback();
  }

  // ⑤ 阿里云百炼 / 火山方舟（跳过中转站探测，直接精确解析页面文本）
  if (
    host.includes("bailian") ||
    host.includes("dashscope") ||
    host.includes("modelstudio") ||
    host.includes("aliyun") ||
    host.includes("volcengine") ||
    host.includes("volces")
  ) {
    return textFallback();
  }

  // ② New-API / One-API / Veloera / VoAPI 同源探测
  try {
    const statusJson = await fetchJsonSafe("/api/status");
    const statusData =
      statusJson && typeof statusJson.data === "object" && statusJson.data ? statusJson.data : statusJson;
    const looksLikeNewApi = Boolean(
      statusData &&
        (statusData.quota_per_unit !== undefined ||
          statusData.system_name !== undefined ||
          statusJson?.success === true)
    );
    if (looksLikeNewApi) {
      let selfJson = await fetchJsonSafe("/api/user/self");
      const selfOk = (j) => {
        if (!j || j.success === false) return false;
        const d = j.data && typeof j.data === "object" ? j.data : j;
        return d && (d.quota !== undefined || d.used_quota !== undefined);
      };
      if (!selfOk(selfJson)) {
        // 部分 New-API/Veloera 实例要求 New-Api-User 纯数字用户 ID 请求头；仅在页面内存读取数字 id，绝不外传
        let numericUserId = "";
        try {
          const rawUser = window.localStorage?.getItem?.("user");
          if (rawUser && rawUser.length < 4096) {
            const parsedUser = JSON.parse(rawUser);
            const idNum = Number(parsedUser?.id);
            if (Number.isInteger(idNum) && idNum > 0) {
              numericUserId = String(idNum);
            }
          }
        } catch {}
        if (numericUserId) {
          selfJson = await fetchJsonSafe("/api/user/self", { "New-Api-User": numericUserId });
        }
      }
      if (selfOk(selfJson)) {
        return {
          kind: "newapi_json",
          statusJson: {
            success: Boolean(statusJson?.success ?? true),
            data: {
              quota_per_unit: statusData?.quota_per_unit,
              system_name: typeof statusData?.system_name === "string" ? statusData.system_name : "",
            },
          },
          selfJson: {
            success: true,
            data: {
              quota: (selfJson.data ?? selfJson).quota,
              used_quota: (selfJson.data ?? selfJson).used_quota,
              group: typeof (selfJson.data ?? selfJson).group === "string" ? (selfJson.data ?? selfJson).group : "",
            },
          },
          fallbackText: getFallbackText(),
          title: pageTitle,
          url: pageUrl,
        };
      }
    }
  } catch {}

  // ③ Sub2API / 通用中转订阅探测
  try {
    const subJson = await fetchJsonSafe("/api/v1/subscription");
    const meJson = await fetchJsonSafe("/api/v1/user/me");
    const tokenUsageJson = !subJson && !meJson ? await fetchJsonSafe("/api/usage/token/") : null;

    const pickSafeSubFields = (obj) => {
      if (!obj || typeof obj !== "object") return null;
      const d = obj.data && typeof obj.data === "object" ? obj.data : obj;
      if (Array.isArray(d)) return d.length > 0 ? { data: d } : null;
      const hasQuotaSignal =
        Array.isArray(d.windows) ||
        Array.isArray(d.quotas) ||
        Array.isArray(d.subscriptions) ||
        d.active_subscription !== undefined ||
        d.subscription !== undefined ||
        d.daily_limit_usd !== undefined ||
        d.daily_limit !== undefined ||
        d.weekly_limit_usd !== undefined ||
        d.weekly_limit !== undefined ||
        d.monthly_limit_usd !== undefined ||
        d.monthly_limit !== undefined ||
        d.total_granted !== undefined ||
        d.total_quota !== undefined ||
        d.limit_usd !== undefined ||
        d.balance_usd !== undefined ||
        d.balance !== undefined ||
        d.used_percent !== undefined;
      return hasQuotaSignal ? obj : null;
    };

    const validSub = pickSafeSubFields(subJson) || pickSafeSubFields(tokenUsageJson);
    const validMe = pickSafeSubFields(meJson);
    if (validSub || validMe) {
      return {
        kind: "sub2api_json",
        subJson: validSub,
        meJson: validMe,
        fallbackText: getFallbackText(),
        title: pageTitle,
        url: pageUrl,
      };
    }
  } catch {}

  // ⑥ 未知网站通用中英文文本提取兜底
  return textFallback();
}

/**
 * 将页面采集结果统一解析为脱敏后的 `PlanSyncPushPayload`（失败自动回退到页面文本提取）。
 * @param {Record<string, unknown>} collected
 * @param {string} tabUrl
 * @param {string} [tabTitle=""]
 * @param {{ nowMs?: number }} [options={}]
 * @returns {{ payload: PlanSyncPushPayload, adapterHint: string }}
 */
export function resolveCollectedPlanPayload(collected, tabUrl, tabTitle = "", options = {}) {
  if (!collected || typeof collected !== "object") {
    throw new Error("未能从当前标签页获取内容，请刷新页面后重试");
  }

  const effectiveUrl = typeof collected.url === "string" && collected.url.trim() ? collected.url : tabUrl;
  const effectiveTitle = typeof collected.title === "string" && collected.title.trim() ? collected.title : tabTitle;
  const fallbackText =
    typeof collected.fallbackText === "string" && collected.fallbackText.trim()
      ? collected.fallbackText
      : typeof collected.text === "string"
        ? collected.text
        : "";

  const fallbackExtract = (errMsg) => {
    if (fallbackText.trim()) {
      const host = normalizeHost(effectiveUrl);
      const profile = detectSiteProfile(host, effectiveTitle, fallbackText);
      return {
        payload: extractGenericConsoleQuotaFromText(fallbackText, effectiveTitle, effectiveUrl, options),
        adapterHint: profile.adapterHint,
      };
    }
    throw new Error(errMsg);
  };

  if (collected.kind === "opendesign_json" && collected.json) {
    try {
      const host = normalizeHost(effectiveUrl) || "open-design.ai";
      return {
        payload: parseOpenDesignSnapshot(
          /** @type {Record<string, unknown>} */ (collected.json),
          host,
          effectiveUrl
        ),
        adapterHint: "opendesign",
      };
    } catch {
      return fallbackExtract("OpenDesign 账单接口返回异常，且页面文本未包含可识别的额度信息");
    }
  }

  if (collected.kind === "newapi_json" && collected.selfJson) {
    try {
      return {
        payload: parseNewApiSnapshot(
          /** @type {Record<string, unknown> | null} */ (collected.statusJson ?? null),
          /** @type {Record<string, unknown>} */ (collected.selfJson),
          effectiveUrl,
          effectiveTitle
        ),
        adapterHint: "newapi",
      };
    } catch {
      return fallbackExtract("New-API 额度接口返回异常，且页面文本未包含可识别的额度信息");
    }
  }

  if (collected.kind === "sub2api_json" && (collected.subJson || collected.meJson)) {
    try {
      return {
        payload: parseSub2ApiSnapshot(
          /** @type {Record<string, unknown> | null} */ (collected.subJson ?? null),
          /** @type {Record<string, unknown> | null} */ (collected.meJson ?? null),
          effectiveUrl,
          effectiveTitle
        ),
        adapterHint: "sub2api",
      };
    } catch {
      return fallbackExtract("中转订阅接口返回异常，且页面文本未包含可识别的额度信息");
    }
  }

  if (collected.kind === "siliconflow_json" && collected.infoJson) {
    try {
      return {
        payload: parseSiliconFlowSnapshot(
          /** @type {Record<string, unknown>} */ (collected.infoJson),
          effectiveUrl,
          effectiveTitle
        ),
        adapterHint: "siliconflow",
      };
    } catch {
      return fallbackExtract("硅基流动余额接口返回异常，且页面文本未包含可识别的额度信息");
    }
  }

  const host = normalizeHost(effectiveUrl);
  const profile = detectSiteProfile(host, effectiveTitle, fallbackText);
  return {
    payload: extractGenericConsoleQuotaFromText(fallbackText, effectiveTitle, effectiveUrl, options),
    adapterHint: profile.adapterHint,
  };
}

async function executeCollectorInTab(ext, tabId, func) {
  if (ext?.scripting?.executeScript) {
    const results = await invokeExtAsync(ext.scripting, "executeScript", {
      target: { tabId },
      func,
    });
    return Array.isArray(results) ? results[0]?.result : results?.result;
  }
  if (ext?.tabs?.executeScript) {
    const code = `(${func.toString()})()`;
    const results = await invokeExtAsync(ext.tabs, "executeScript", tabId, { code });
    return Array.isArray(results) ? results[0] : results;
  }
  throw new Error("当前浏览器环境不支持读取活动标签页（缺少 scripting 权限）");
}

function classifyScriptingError(err) {
  const raw = String(err?.message ?? err ?? "");
  const lower = raw.toLowerCase();
  if (
    lower.includes("cannot access contents of url") ||
    lower.includes("missing host permission") ||
    lower.includes("cannot access a chrome") ||
    lower.includes("extension manifest must request permission")
  ) {
    return new Error("浏览器权限限制：请先切到目标控制台标签页，再重新点击工具栏「智枢」图标后同步。");
  }
  return err instanceof Error ? err : new Error(raw || "读取当前页面额度失败");
}

/**
 * 格式化给侧栏展示的简短额度摘要。
 * @param {PlanSyncPushPayload} payload
 * @returns {string}
 */
export function formatPlanSyncSummary(payload) {
  const head = payload.plan_label ? `${payload.label} (${payload.plan_label})` : payload.label;
  const parts = payload.windows.map((w) =>
    w.display_value ? `${w.label} ${w.display_value}` : `${w.label} 已用 ${Math.round(w.used_percent)}%`
  );
  return `${head} · ${parts.join(" / ")}`;
}

/**
 * 校验并脱敏单条已绑定自动同步站点记录（仅保留白名单脱敏字段，严禁存入任何 Cookie/Token/Header）。
 * @param {unknown} raw
 * @returns {BoundPlanSite | null}
 */
export function sanitizeBoundPlanSite(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = /** @type {Record<string, unknown>} */ (raw);

  const safeConsoleUrl = sanitizeConsoleUrl(obj.consoleUrl) || sanitizeConsoleUrl(obj.origin);
  if (!safeConsoleUrl) return null;

  let origin;
  let host;
  try {
    const parsed = new URL(safeConsoleUrl);
    origin = parsed.origin;
    host = parsed.hostname.toLowerCase();
  } catch {
    return null;
  }

  const rawId = typeof obj.id === "string" ? obj.id.trim().toLowerCase() : "";
  const id = /^webplan-[a-z0-9_-]{1,40}$/.test(rawId) ? rawId : buildProviderSlug(host);
  const rawLabel = typeof obj.label === "string" ? obj.label.trim() : "";
  const label = (rawLabel || host).slice(0, 80);

  const allowedHints = new Set(["opendesign", "newapi", "sub2api", "siliconflow", "bailian", "ark", "generic"]);
  const rawHint = typeof obj.adapterHint === "string" ? obj.adapterHint.trim().toLowerCase() : "";
  const adapterHint = allowedHints.has(rawHint) ? rawHint : "generic";

  const lastSyncedAt =
    typeof obj.lastSyncedAt === "number" && Number.isFinite(obj.lastSyncedAt) && obj.lastSyncedAt > 0
      ? Math.floor(obj.lastSyncedAt)
      : null;
  const lastSummary = typeof obj.lastSummary === "string" ? obj.lastSummary.trim().slice(0, 160) : "";
  const lastError = typeof obj.lastError === "string" ? sanitizeSafeErrorText(obj.lastError) : "";

  const rawBindingId =
    typeof obj.bindingId === "string"
      ? obj.bindingId.trim()
      : typeof obj.binding_id === "string"
        ? obj.binding_id.trim()
        : "";
  const bindingId = /^[a-zA-Z0-9_-]{1,64}$/.test(rawBindingId) ? rawBindingId : "";

  const rawSeq = obj.syncSeq ?? obj.seq;
  const parsedSeq =
    rawSeq !== undefined && rawSeq !== null && rawSeq !== "" ? Number(rawSeq) : NaN;
  const syncSeq =
    Number.isInteger(parsedSeq) && parsedSeq > 0 && parsedSeq <= Number.MAX_SAFE_INTEGER
      ? parsedSeq
      : 0;

  return {
    id,
    origin,
    consoleUrl: safeConsoleUrl,
    label,
    adapterHint,
    lastSyncedAt,
    lastSummary,
    lastError,
    ...(bindingId ? { bindingId } : {}),
    ...(syncSeq > 0 ? { syncSeq } : {}),
  };
}

/**
 * 规范化绑定站点数组（按 origin 去重并截断至 maxSites）。
 * @param {unknown} rawList
 * @param {number} [maxSites=MAX_BOUND_PLAN_SITES]
 * @returns {BoundPlanSite[]}
 */
export function normalizeBoundPlanSites(rawList, maxSites = MAX_BOUND_PLAN_SITES) {
  if (!Array.isArray(rawList)) return [];
  /** @type {BoundPlanSite[]} */
  const out = [];
  const seenOrigins = new Set();
  for (const item of rawList) {
    const clean = sanitizeBoundPlanSite(item);
    if (!clean || seenOrigins.has(clean.origin)) continue;
    seenOrigins.add(clean.origin);
    out.push(clean);
    if (out.length >= maxSites) break;
  }
  return out;
}

/**
 * 新增或更新一条单站自动同步绑定记录：按 origin 去重，超上限（默认 16）拒绝。
 * @param {BoundPlanSite[]} currentList
 * @param {Record<string, unknown>} candidate
 * @param {number} [maxSites=MAX_BOUND_PLAN_SITES]
 * @returns {BoundPlanSite[]}
 */
export function upsertBoundPlanSite(currentList, candidate, maxSites = MAX_BOUND_PLAN_SITES) {
  const cleanCandidate = sanitizeBoundPlanSite(candidate);
  if (!cleanCandidate) {
    throw new Error("无效的控制台网址，仅支持 https:// 或本机回环站点绑定");
  }
  const normalized = normalizeBoundPlanSites(currentList, maxSites);
  const existingIdx = normalized.findIndex((item) => item.origin === cleanCandidate.origin);
  if (existingIdx >= 0) {
    const prev = normalized[existingIdx];
    const hasBindingIdProp =
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "bindingId") ||
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "binding_id");
    const hasSyncSeqProp =
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "syncSeq") ||
      Object.prototype.hasOwnProperty.call(candidate ?? {}, "seq");
    const nextBindingId = hasBindingIdProp ? cleanCandidate.bindingId : prev.bindingId;
    const nextSyncSeq = hasSyncSeqProp ? cleanCandidate.syncSeq : prev.syncSeq;
    const merged = {
      ...prev,
      ...cleanCandidate,
      lastSyncedAt: cleanCandidate.lastSyncedAt ?? prev.lastSyncedAt,
      lastSummary: cleanCandidate.lastSummary || prev.lastSummary,
      lastError:
        Object.prototype.hasOwnProperty.call(candidate ?? {}, "lastError")
          ? cleanCandidate.lastError
          : prev.lastError,
    };
    if (nextBindingId) {
      merged.bindingId = nextBindingId;
    } else {
      delete merged.bindingId;
    }
    if (nextSyncSeq && nextSyncSeq > 0) {
      merged.syncSeq = nextSyncSeq;
    } else {
      delete merged.syncSeq;
    }
    const next = [...normalized];
    next[existingIdx] = merged;
    return next;
  }
  if (normalized.length >= maxSites) {
    throw new Error(`最多支持绑定 ${maxSites} 个自动同步站点，请先解绑不常用站点后再试`);
  }
  return [...normalized, cleanCandidate];
}

/**
 * 按 origin 或 id 移除一条已绑定自动同步站点。
 * @param {BoundPlanSite[]} currentList
 * @param {string} originOrId
 * @returns {BoundPlanSite[]}
 */
export function removeBoundPlanSite(currentList, originOrId) {
  const target = String(originOrId ?? "").trim();
  const normalized = normalizeBoundPlanSites(currentList);
  if (!target) return normalized;
  const targetOrigin = parseSafeOrigin(target);
  return normalized.filter((item) => item.origin !== target && item.origin !== targetOrigin && item.id !== target);
}

/**
 * 创建按 key（如站点 origin）隔离的时间窗节流门控（默认 30 秒）。
 * @param {number} [windowMs=PLAN_TAB_THROTTLE_MS]
 */
export function createThrottleGate(windowMs = PLAN_TAB_THROTTLE_MS) {
  /** @type {Map<string, number>} */
  const lastRunByKey = new Map();
  const interval = Number.isFinite(windowMs) && windowMs >= 0 ? windowMs : PLAN_TAB_THROTTLE_MS;

  return {
    shouldRun(key, nowMs = Date.now()) {
      const k = String(key ?? "");
      if (!k) return false;
      const last = lastRunByKey.get(k);
      if (last === undefined) return true;
      return nowMs - last >= interval;
    },
    mark(key, nowMs = Date.now()) {
      const k = String(key ?? "");
      if (k) lastRunByKey.set(k, nowMs);
    },
    tryAcquire(key, nowMs = Date.now()) {
      const k = String(key ?? "");
      if (!k) return false;
      const last = lastRunByKey.get(k);
      if (last !== undefined && nowMs - last < interval) {
        return false;
      }
      lastRunByKey.set(k, nowMs);
      return true;
    },
    reset(key) {
      if (key === undefined) {
        lastRunByKey.clear();
      } else {
        lastRunByKey.delete(String(key));
      }
    },
  };
}

/**
 * 查询当前活动标签页的基础脱敏信息，供侧栏「自动同步此站」申请单站权限前调用。
 * @param {Record<string, unknown>} [customExt]
 * @returns {Promise<{ tabId: number, origin: string, consoleUrl: string, host: string, title: string, originPattern: string, isHttps: boolean }>}
 */
export async function inspectActiveTabForBinding(customExt) {
  const ext = /** @type {Record<string, unknown>} */ (customExt ?? globalThis.browser ?? globalThis.chrome);
  if (!ext?.tabs?.query) {
    throw new Error("当前环境无法查询浏览器标签页（缺少 tabs 接口）");
  }
  const tabs = await invokeExtAsync(ext.tabs, "query", { active: true, currentWindow: true });
  const activeTab = Array.isArray(tabs) ? tabs[0] : null;
  if (!activeTab || activeTab.id === undefined || activeTab.id === null) {
    throw new Error("未找到当前活动标签页，请先打开目标控制台页面");
  }
  const tabUrl = typeof activeTab.url === "string" ? activeTab.url.trim() : "";
  if (!tabUrl) {
    throw new Error("未获取到当前标签页权限或网址，请先切到目标控制台标签页，再重新点击工具栏「智枢」图标后操作。");
  }
  const safeConsoleUrl = sanitizeConsoleUrl(tabUrl);
  if (!safeConsoleUrl) {
    throw new Error("仅支持绑定 https:// 或本机回环控制台站点（不支持浏览器内置页或非安全链接）");
  }
  const parsed = new URL(safeConsoleUrl);
  return {
    tabId: Number(activeTab.id),
    origin: parsed.origin,
    consoleUrl: safeConsoleUrl,
    host: parsed.hostname.toLowerCase(),
    title: String(activeTab.title ?? ""),
    originPattern: `${parsed.origin}/*`,
    isHttps: parsed.protocol === "https:",
  };
}

/**
 * 仅对指定标签页执行只读采集、解析与脱敏校验，绝不调用 pushPlanQuota（零外部推送副作用）。
 * 供首次绑定流程“先只读预览 -> 再落盘绑定 -> 再推送”使用，避免落盘失败产生孤儿推送。
 * @param {{ ext: Record<string, unknown>, tabId: number, tabUrl: string, tabTitle?: string, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, nowMs?: number }} params
 */
export async function previewPlanQuotaFromTab(params) {
  const { ext, tabId, tabUrl, tabTitle = "", nowMs } = params;
  const execFn = params.executeCollector ?? executeCollectorInTab;

  let parsedUrl;
  try {
    parsedUrl = new URL(String(tabUrl ?? "").trim());
  } catch {
    throw new Error("无法识别当前标签页网址，请先切到已打开的 AI 控制台页面");
  }
  if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
    throw new Error("当前标签页不是普通网页，无法读取额度（请切换到 AI 控制台页面）");
  }

  let collected;
  try {
    collected = await execFn(ext, tabId, collectConsoleQuotaInPage);
  } catch (err) {
    throw classifyScriptingError(err);
  }

  const { payload, adapterHint } = resolveCollectedPlanPayload(
    /** @type {Record<string, unknown>} */ (collected),
    tabUrl,
    tabTitle,
    { nowMs }
  );

  const sanitized = sanitizePlanPushPayload(payload);
  return {
    ok: true,
    payload: sanitized,
    provider_id: sanitized.provider_id,
    label: sanitized.label,
    plan_label: sanitized.plan_label ?? null,
    windows: sanitized.windows,
    native_balance: sanitized.native_balance ?? null,
    native_currency: sanitized.native_currency ?? null,
    console_url: sanitized.console_url ?? null,
    adapter_hint: adapterHint,
    origin: parsedUrl.origin,
    collected_at_ms: Number.isFinite(nowMs) ? Number(nowMs) : Date.now(),
    summary: formatPlanSyncSummary(sanitized),
  };
}

/**
 * 对指定标签页执行一次静默采集、脱敏校验与 `plan_sync.push` 推送。
 * @param {{ ext: Record<string, unknown>, tabId: number, tabUrl: string, tabTitle?: string, pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, nowMs?: number, bindingId?: string, seq?: number, explicitBind?: boolean }} params
 * @returns {Promise<PlanSyncResult>}
 */
export async function syncPlanQuotaFromTab(params) {
  const pushFn = params.pushPlanQuota ?? pushPlanQuota;
  const preview = await previewPlanQuotaFromTab(params);
  const pushPayload = sanitizePlanPushPayload({
    ...preview.payload,
    ...(params.bindingId ? { binding_id: params.bindingId } : {}),
    ...(Number.isInteger(params.seq) && params.seq >= 0 ? { seq: params.seq } : {}),
    ...(typeof params.explicitBind === "boolean" ? { explicit_bind: params.explicitBind } : {}),
  });
  const pushResp = await pushFn(pushPayload);

  return {
    ok: true,
    provider_id: preview.provider_id,
    binding_id:
      typeof pushResp?.binding_id === "string" && pushResp.binding_id.trim()
        ? pushResp.binding_id.trim()
        : (pushPayload.binding_id ?? null),
    label: preview.label,
    plan_label: preview.plan_label,
    windows: preview.windows,
    native_balance: preview.native_balance,
    native_currency: preview.native_currency,
    console_url: preview.console_url,
    adapter_hint: preview.adapter_hint,
    origin: preview.origin,
    updated_at_ms: Number(pushResp?.updated_at_ms) || preview.collected_at_ms,
    summary: preview.summary,
  };
}

/**
 * 采集当前活动标签页的套餐额度，脱敏校验后通过 `plan_sync.push` 推送至本机智枢。
 * @param {{ ext?: Record<string, unknown>, pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, nowMs?: number }} [deps={}]
 * @returns {Promise<PlanSyncResult>}
 */
export async function syncActiveTabPlanQuota(deps = {}) {
  const ext = /** @type {Record<string, unknown>} */ (deps.ext ?? globalThis.browser ?? globalThis.chrome);

  if (!ext?.tabs?.query) {
    throw new Error("当前环境无法查询浏览器标签页（缺少 tabs 接口）");
  }

  const tabs = await invokeExtAsync(ext.tabs, "query", { active: true, currentWindow: true });
  const activeTab = Array.isArray(tabs) ? tabs[0] : null;
  if (!activeTab || activeTab.id === undefined || activeTab.id === null) {
    throw new Error("未找到当前活动标签页，请先打开目标控制台页面");
  }

  const tabUrl = typeof activeTab.url === "string" ? activeTab.url.trim() : "";
  if (!tabUrl) {
    throw new Error("未获取到当前标签页权限或网址，请先切到目标控制台标签页，再重新点击工具栏「智枢」图标后同步。");
  }

  return syncPlanQuotaFromTab({
    ext,
    tabId: activeTab.id,
    tabUrl,
    tabTitle: String(activeTab.title ?? ""),
    pushPlanQuota: deps.pushPlanQuota,
    executeCollector: deps.executeCollector,
    nowMs: deps.nowMs,
  });
}

/**
 * 后台无感同步雷达控制器（挂在 background.js）：
 * - 管理 `storage.local.bound_plan_sites`（纯脱敏元数据，上限 16 个）
 * - 注册 5 分钟周期 `alarms` 与 `tabs.onUpdated`（对已绑定站点 30 秒节流防抖）
 * - 仅在已打开对应控制台标签页时静默采集并推送；无打开标签页时优雅跳过，绝不弹窗或抢焦点
 * @param {Record<string, unknown>} ext
 * @param {{ pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, executeCollector?: (ext: Record<string, unknown>, tabId: number, func: Function) => Promise<unknown>, now?: () => number, throttleMs?: number }} [deps={}]
 */
function isSharedRequiredHostOrigin(origin) {
  if (!origin) return false;
  try {
    const host = new URL(origin).hostname.toLowerCase();
    return host === "gemini.google.com" || host === "google.com" || host.endsWith(".google.com");
  } catch {
    return false;
  }
}

export function initPlanRadarSync(ext, deps = {}) {
  const hasNativeTransport = () =>
    Boolean(globalThis.browser?.runtime?.sendNativeMessage || globalThis.chrome?.runtime?.sendNativeMessage);
  const pushFn = deps.pushPlanQuota ?? pushPlanQuota;
  const getDashboardFn = deps.getDashboard ?? (hasNativeTransport() ? getDashboard : null);
  const ackRevokeFn = deps.ackPlanRevocation ?? (hasNativeTransport() ? ackPlanRevocation : null);
  const execFn = deps.executeCollector ?? executeCollectorInTab;
  const nowFn = deps.now ?? (() => Date.now());
  const throttle = createThrottleGate(deps.throttleMs ?? PLAN_TAB_THROTTLE_MS);
  const pending = new Map();

  const store = createPlanBindingStore({
    normalize: normalizeBoundPlanSites,
    upsert: upsertBoundPlanSite,
    remove: removeBoundPlanSite,
    cleanSite: sanitizeBoundPlanSite,
    alignAlarm: ensureAlarmForSites,
    load: async () => {
      try {
        if (typeof ext?.storage?.local?.get !== "function") throw new Error();
        const res = await invokeExtAsync(ext.storage.local, "get", [BOUND_PLAN_SITES_KEY]);
        if (!res || typeof res !== "object" || Array.isArray(res)) throw new Error();
        return res[BOUND_PLAN_SITES_KEY];
      } catch {
        throw Object.assign(new Error("读取绑定站点失败，未改写原有记录"), { code: "storage_io_error" });
      }
    },
    save: async (sites) => {
      try {
        if (typeof ext?.storage?.local?.set !== "function") throw new Error();
        await invokeExtAsync(ext.storage.local, "set", { [BOUND_PLAN_SITES_KEY]: sites });
      } catch {
        throw Object.assign(new Error("保存绑定站点失败，请重试"), { code: "storage_io_error" });
      }
    },
  });
  const readBoundSites = store.list;

  async function ensureAlarmForSites(sites) {
    const alarmsApi = ext?.alarms;
    if (!sites.length) {
      if (typeof alarmsApi?.clear !== "function") throw new Error("无法确认同步闹钟状态");
      await invokeExtAsync(alarmsApi, "clear", PLAN_SYNC_ALARM_NAME);
      return;
    }
    // An unknown alarm state must not reset an existing 5-minute timer.
    if (typeof alarmsApi?.get !== "function") throw new Error("无法读取同步闹钟");
    const existing = await invokeExtAsync(alarmsApi, "get", PLAN_SYNC_ALARM_NAME);
    if (existing && Number(existing.periodInMinutes) === PLAN_SYNC_PERIOD_MINUTES) return;
    if (typeof alarmsApi.create !== "function") throw new Error("无法创建同步闹钟");
    await alarmsApi.create(PLAN_SYNC_ALARM_NAME, {
      delayInMinutes: PLAN_SYNC_PERIOD_MINUTES,
      periodInMinutes: PLAN_SYNC_PERIOD_MINUTES,
    });
  }

  async function listBoundSites() {
    return readBoundSites();
  }

  async function bindSite(candidate) {
    const result = await store.bind(candidate);
    if (result.site) throttle.mark(result.site.origin, nowFn());
    return result;
  }

  async function unbindSite(originOrId) {
    const result = await store.unbind(originOrId);
    if (result.removed) throttle.reset(result.removed.origin);
    return result;
  }

  async function previewRepair() {
    return store.previewRepair();
  }

  async function applyRepair(options) {
    const result = await store.applyRepair(options);
    throttle.reset();
    return result;
  }

  async function hasOriginPermission(origin) {
    const perms = ext?.permissions;
    if (!perms?.contains) return false;
    try {
      return Boolean(await invokeExtAsync(perms, "contains", { origins: [`${origin}/*`] }));
    } catch {
      return false;
    }
  }

  async function cleanupPermissionAfterRevocation(origin, activeOrigins = new Set()) {
    if (!origin) return "unknown";
    if (activeOrigins.has(origin) || isSharedRequiredHostOrigin(origin)) {
      return "shared";
    }
    const grantedBefore = await hasOriginPermission(origin);
    if (!grantedBefore) {
      return "removed";
    }
    if (typeof ext?.permissions?.remove !== "function") {
      return "retained";
    }
    let apiRemoved = false;
    try {
      apiRemoved = Boolean(await invokeExtAsync(ext.permissions, "remove", { origins: [`${origin}/*`] }));
    } catch {
      apiRemoved = false;
    }
    const stillGranted = await hasOriginPermission(origin);
    if (!stillGranted) {
      return "removed";
    }
    return apiRemoved ? "remove_failed" : "retained";
  }

  async function sendRevocationAckSafe(ack) {
    if (typeof ackRevokeFn !== "function") return false;
    try {
      await ackRevokeFn(ack);
      return true;
    } catch {
      return false;
    }
  }

  async function reconcileRevocations(dashboardOverride = null) {
    let dash = dashboardOverride;
    if (!dash) {
      if (typeof getDashboardFn !== "function") {
        return { supported: false, processed: 0, acknowledged: 0, stoppedOrigins: [] };
      }
      try {
        dash = await getDashboardFn();
      } catch {
        return { supported: false, offline: true, processed: 0, acknowledged: 0, stoppedOrigins: [] };
      }
    }
    if (!dash?.capabilities?.plan_sync_v2) {
      return { supported: false, processed: 0, acknowledged: 0, stoppedOrigins: [] };
    }
    const revocations = Array.isArray(dash.plan_revocations) ? dash.plan_revocations : [];
    if (revocations.length === 0) {
      return { supported: true, processed: 0, acknowledged: 0, stoppedOrigins: [] };
    }

    let processed = 0;
    let acknowledged = 0;
    const stoppedOrigins = [];
    let latestSites = null;

    for (const rev of revocations) {
      if (!rev || typeof rev !== "object") continue;
      const bindingId = typeof rev.binding_id === "string" ? rev.binding_id.trim() : "";
      const providerId = typeof rev.provider_id === "string" ? rev.provider_id.trim().toLowerCase() : "";
      const origin = rev.origin ? parseSafeOrigin(rev.origin) : null;
      const revVer = Number(rev.revocation_version);
      if (!Number.isInteger(revVer) || revVer < 0) continue;
      if (!bindingId && !providerId && !origin) continue;

      const matcher = (site) => {
        if (bindingId) {
          if (site.bindingId) return site.bindingId === bindingId;
          // Legacy local binding without bindingId: match by exact origin or providerId
          if (origin) return site.origin === origin;
          if (providerId) return site.id === providerId;
          return false;
        }
        if (origin) return site.origin === origin;
        if (providerId) return site.id === providerId;
        return false;
      };

      let revokeRes;
      try {
        revokeRes = await store.revokeMatches(matcher);
      } catch {
        // Storage corrupted or I/O error: do NOT overwrite storage or falsely claim stopped=true
        continue;
      }

      latestSites = revokeRes.sites;
      for (const removedSite of revokeRes.removed) {
        throttle.reset(removedSite.origin);
        stoppedOrigins.push(removedSite.origin);
      }

      const activeOrigins = new Set(revokeRes.sites.map((s) => s.origin));
      const targetOrigin = origin || revokeRes.removed[0]?.origin || "";
      const permissionState = await cleanupPermissionAfterRevocation(targetOrigin, activeOrigins);
      processed += 1;

      const acked = await sendRevocationAckSafe({
        ...(bindingId ? { binding_id: bindingId } : {}),
        ...(providerId ? { provider_id: providerId } : {}),
        ...(targetOrigin ? { origin: targetOrigin } : {}),
        revocation_version: revVer,
        stopped: true,
        permission_state: permissionState,
      });
      if (acked) acknowledged += 1;
    }

    return {
      supported: true,
      processed,
      acknowledged,
      stoppedOrigins,
      ...(latestSites ? { sites: latestSites } : {}),
    };
  }

  async function findOpenTabForOrigin(origin, preferredTabId = null) {
    if (!ext?.tabs?.query) return null;
    try {
      const matchedTabs = await invokeExtAsync(ext.tabs, "query", { url: `${origin}/*` });
      const list = Array.isArray(matchedTabs) ? matchedTabs.filter((t) => t && t.id !== undefined && t.id !== null) : [];
      if (list.length === 0) return null;
      if (preferredTabId !== null && preferredTabId !== undefined) {
        const hit = list.find((t) => t.id === preferredTabId);
        if (hit) return hit;
      }
      return list.find((t) => t.active) ?? list[0];
    } catch {
      return null;
    }
  }

  async function handlePushRevoked(site, ticket, err) {
    if (!store.isCurrent(site, ticket)) {
      return { ok: false, skipped: true, reason: "unbound_during_sync", sites: await readBoundSites() };
    }
    let revokeRes;
    try {
      revokeRes = await store.revokeMatches(
        (s) => s.origin === site.origin && (!site.bindingId || !s.bindingId || s.bindingId === site.bindingId)
      );
    } catch {
      return { ok: false, skipped: true, reason: "binding_revoked" };
    }
    for (const removedSite of revokeRes.removed) {
      throttle.reset(removedSite.origin);
    }
    const activeOrigins = new Set(revokeRes.sites.map((s) => s.origin));
    const permissionState = await cleanupPermissionAfterRevocation(site.origin, activeOrigins);
    const revVer =
      Number.isInteger(err?.revocation_version) && err.revocation_version >= 0
        ? err.revocation_version
        : 0;
    const effectiveBindingId = err?.binding_id || site.bindingId || "";
    await sendRevocationAckSafe({
      ...(effectiveBindingId ? { binding_id: effectiveBindingId } : {}),
      provider_id: site.id,
      origin: site.origin,
      revocation_version: revVer,
      stopped: true,
      permission_state: permissionState,
    });
    return {
      ok: false,
      skipped: true,
      reason: "binding_revoked",
      permissionState,
      sites: revokeRes.sites,
      schedulePending: revokeRes.schedulePending,
    };
  }

  /**
   * 对已落盘绑定站点推送预先只读采集好的脱敏载荷（用于首次绑定“先预览 -> 再落盘 -> 再推送”）。
   * @param {string} originOrId
   * @param {Record<string, unknown>} rawPayload
   * @param {{ explicitBind?: boolean }} [options={}]
   */
  async function pushBoundSitePayload(originOrId, rawPayload, options = {}) {
    const explicitBind = options.explicitBind !== false;
    const targetOrigin = parseSafeOrigin(originOrId);
    const { sites, site, ticket } = await store.open(
      (s) => s.origin === originOrId || s.origin === targetOrigin || s.id === originOrId
    );
    if (!site) return { ok: false, skipped: true, reason: "not_bound", sites };
    const current = () => store.isCurrent(site, ticket);
    const stale = (latest) => ({ ok: false, skipped: true, reason: "unbound_during_sync", sites: latest });

    const permitted = await hasOriginPermission(site.origin);
    if (!permitted) {
      const state = await store.update(site, ticket, {
        lastError: "无法确认站点权限，请检查浏览器授权",
      });
      if (state.stale) return stale(state.sites);
      return { ...state, ok: false, skipped: true, reason: "permission_revoked" };
    }
    if (!current()) return stale(await readBoundSites());

    const nextSeq = (site.syncSeq || 0) + 1;
    const sanitized = sanitizePlanPushPayload({
      ...rawPayload,
      ...(!explicitBind && site.bindingId ? { binding_id: site.bindingId } : {}),
      seq: nextSeq,
      explicit_bind: explicitBind,
    });
    if (sanitized.console_url && parseSafeOrigin(sanitized.console_url) !== site.origin) {
      throw new Error("站点已变化，请重新确认");
    }

    let pushResp;
    try {
      if (!current() || !(await hasOriginPermission(site.origin)) || !current()) {
        throw new Error("站点未绑定或授权已变更");
      }
      pushResp = await pushFn(sanitized);
    } catch (err) {
      if (err?.code === "binding_revoked" && !explicitBind) {
        return handlePushRevoked(site, ticket, err);
      }
      const error = sanitizeSafeErrorText(err);
      const state = await store.update(site, ticket, { lastError: error });
      if (state.stale) return stale(state.sites);
      return { ...state, ok: false, skipped: false, error };
    }

    const updatedAtMs = Number(pushResp?.updated_at_ms) || nowFn();
    const summary = formatPlanSyncSummary(sanitized);
    const nextBindingId =
      typeof pushResp?.binding_id === "string" && pushResp.binding_id.trim()
        ? pushResp.binding_id.trim()
        : (site.bindingId || "");
    const state = await store.update(site, ticket, {
      id: sanitized.provider_id,
      label: sanitized.label || site.label,
      consoleUrl: sanitized.console_url || site.consoleUrl,
      ...(nextBindingId ? { bindingId: nextBindingId } : {}),
      syncSeq: nextSeq,
      lastSyncedAt: updatedAtMs,
      lastSummary: summary,
      lastError: "",
    });
    if (state.stale) return stale(state.sites);
    throttle.mark(site.origin, nowFn());
    return {
      ...state,
      ok: true,
      skipped: false,
      binding_id: nextBindingId || null,
      updated_at_ms: updatedAtMs,
      summary,
    };
  }

  async function syncBoundSiteByOrigin(originOrId, options = {}) {
    const { reason = "manual", tabId = null, force = false } = options;
    const targetOrigin = parseSafeOrigin(originOrId);
    const { sites, site, ticket } = await store.open(
      (s) => s.origin === originOrId || s.origin === targetOrigin || s.id === originOrId
    );
    if (!site) return { ok: false, skipped: true, reason: "not_bound", sites };
    if (pending.has(ticket)) return pending.get(ticket);
    const current = () => store.isCurrent(site, ticket);
    const stale = (latest) => ({ ok: false, skipped: true, reason: "unbound_during_sync", sites: latest });

    if (!force && !throttle.tryAcquire(site.origin, nowFn())) {
      return { ok: true, skipped: true, reason: "throttled", site, sites };
    }

    const task = (async () => {
      if (force) {
        throttle.mark(site.origin, nowFn());
      }

      const permitted = await hasOriginPermission(site.origin);
      if (!permitted) {
        const state = await store.update(site, ticket, {
          lastError: "无法确认站点权限，请检查浏览器授权",
        });
        if (state.stale) return stale(state.sites);
        return { ...state, ok: false, skipped: true, reason: "permission_revoked" };
      }
      if (!current()) return stale(await readBoundSites());
      const openTab = await findOpenTabForOrigin(site.origin, tabId);
      if (!openTab) {
        // 无已打开的控制台标签页时静默跳过，绝不弹窗、绝不新建标签页、绝不覆写既有摘要
        return { ok: true, skipped: true, reason: "no_open_tab", site, sites };
      }

      if (!current()) return stale(await readBoundSites());
      if (!openTab.url || parseSafeOrigin(openTab.url) !== site.origin) {
        return { ok: false, skipped: true, reason: "tab_changed", sites: await readBoundSites() };
      }
      const nextSeq = (site.syncSeq || 0) + 1;
      let result;
      try {
        result = await syncPlanQuotaFromTab({
          ext,
          tabId: openTab.id,
          tabUrl: openTab.url,
          tabTitle: String(openTab.title ?? site.label),
          bindingId: site.bindingId || undefined,
          seq: nextSeq,
          pushPlanQuota: async (payload) => {
            if (!current() || !(await hasOriginPermission(site.origin)) || !current()) {
              throw new Error("站点未绑定或授权已变更");
            }
            if (payload.console_url && parseSafeOrigin(payload.console_url) !== site.origin) {
              throw new Error("站点已变化，请重新确认");
            }
            return pushFn(payload);
          },
          executeCollector: execFn,
          nowMs: nowFn(),
        });
      } catch (err) {
        if (err?.code === "binding_revoked") {
          return handlePushRevoked(site, ticket, err);
        }
        const error = sanitizeSafeErrorText(err);
        const state = await store.update(site, ticket, { lastError: error });
        if (state.stale) return stale(state.sites);
        return { ...state, ok: false, skipped: false, reason, error };
      }
      const nextBindingId = result.binding_id || site.bindingId || "";
      const state = await store.update(site, ticket, {
        id: result.provider_id,
        label: result.label || site.label,
        consoleUrl: result.console_url || site.consoleUrl,
        adapterHint: result.adapter_hint || site.adapterHint,
        ...(nextBindingId ? { bindingId: nextBindingId } : {}),
        syncSeq: nextSeq,
        lastSyncedAt: result.updated_at_ms,
        lastSummary: result.summary,
        lastError: "",
      });
      if (state.stale) return stale(state.sites);
      return { ...state, ok: true, skipped: false, reason, result };
    })();

    pending.set(ticket, task);
    try {
      return await task;
    } finally {
      pending.delete(ticket);
    }
  }

  async function syncAllBoundSites(reason = "periodic") {
    await reconcileRevocations().catch(() => null);
    const sites = await readBoundSites();
    const results = [];
    for (const site of sites) {
      const res = await syncBoundSiteByOrigin(site.origin, {
        reason,
        force: reason === "manual",
      });
      results.push({ origin: site.origin, ok: res.ok, skipped: Boolean(res.skipped), reason: res.reason });
    }
    const latest = await readBoundSites();
    return { ok: true, reason, results, sites: latest };
  }

  const reschedule = store.reschedule;

  ext?.runtime?.onInstalled?.addListener?.(() => {
    reschedule().catch(() => {});
    reconcileRevocations().catch(() => {});
  });
  ext?.runtime?.onStartup?.addListener?.(() => {
    reschedule().catch(() => {});
    reconcileRevocations().catch(() => {});
  });
  ext?.alarms?.onAlarm?.addListener?.((alarm) => {
    if (alarm?.name === PLAN_SYNC_ALARM_NAME) {
      syncAllBoundSites("periodic").catch(() => {});
    }
  });
  ext?.tabs?.onUpdated?.addListener?.((tabId, changeInfo, tab) => {
    if (changeInfo?.status !== "complete") return;
    const tabUrl = typeof tab?.url === "string" ? tab.url : "";
    const origin = parseSafeOrigin(tabUrl);
    if (!origin) return;
    readBoundSites()
      .then((sites) => {
        if (!sites.some((s) => s.origin === origin)) return null;
        return syncBoundSiteByOrigin(origin, { reason: "tab_updated", tabId, force: false });
      })
      .catch(() => {});
  });

  // Service worker 唤醒时对齐 5 分钟闹钟状态
  reschedule().catch(() => {});

  return {
    listBoundSites,
    bindSite,
    unbindSite,
    previewRepair,
    applyRepair,
    pushBoundSitePayload,
    reconcileRevocations,
    syncBoundSiteByOrigin,
    syncAllBoundSites,
    reschedule,
  };
}
