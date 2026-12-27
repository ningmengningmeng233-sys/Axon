// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 网页套餐结构化 JSON 解析器：OpenDesign、New-API/One-API、Sub2API、硅基流动
// 所有返回值统一经 api.js 单一清洗真源 sanitizePlanPushPayload 校验脱敏。

import {
  clampPlanPercent as clampPercent,
  normalizePlanHost as normalizeHost,
  parsePlanTimestampUnix as parseTimestampUnix,
  sanitizeConsoleUrl,
  sanitizePlanPushPayload,
} from "./api.js";
import { buildProviderSlug, capitalizeWord, cleanConsoleTitle } from "./plan_radar.js";

/**
 * @typedef {import("./plan_radar.js").PlanQuotaWindow} PlanQuotaWindow
 * @typedef {import("./plan_radar.js").PlanSyncPushPayload} PlanSyncPushPayload
 */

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
