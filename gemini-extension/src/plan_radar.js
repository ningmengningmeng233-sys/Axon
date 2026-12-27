// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 网页套餐额度雷达核心：站点识别、通用文本提取、脱敏工具、节流门控与扩展异步桥接

import {
  clampPlanPercent as clampPercent,
  normalizePlanHost as normalizeHost,
  sanitizeConsoleUrl,
  sanitizePlanPushPayload,
} from "./api.js";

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
 * @property {string | null} [binding_id]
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
 * @property {string} [bindingId]
 * @property {number} [syncSeq]
 */

export function capitalizeWord(text) {
  const s = String(text ?? "").trim();
  if (!s) return "";
  return s.charAt(0).toUpperCase() + s.slice(1);
}

export function buildProviderSlug(host) {
  const cleaned = normalizeHost(host)
    .replace(/^(?:www|console|dash|dashboard|platform|app)\./, "")
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^[-_]+|[-_]+$/g, "");
  const slug = cleaned || "custom";
  return `webplan-${slug}`.slice(0, 48);
}

export function cleanConsoleTitle(title, fallbackHost) {
  const cleaned = String(title ?? "")
    .replace(/\s*[-–|·]\s*(?:控制台|Console|Dashboard|Billing|Usage|阿里云|火山引擎|首页|Home).*$/i, "")
    .trim();
  return (cleaned || fallbackHost || "Console").slice(0, 80);
}

export function sanitizeSafeErrorText(err) {
  const raw = typeof err === "string" ? err : err?.message ?? String(err ?? "同步失败");
  return String(raw)
    .replace(/(?:bearer|token|cookie|authorization|password|secret|sk-[a-z0-9_-]{8,})\s*[:=]?\s*\S+/gi, "[redacted]")
    .trim()
    .slice(0, 160);
}

export function parseSafeOrigin(rawUrlOrOrigin) {
  const safeUrl = sanitizeConsoleUrl(rawUrlOrOrigin);
  if (!safeUrl) return null;
  try {
    return new URL(safeUrl).origin;
  } catch {
    return null;
  }
}

export function isSharedRequiredHostOrigin(origin) {
  if (!origin) return false;
  try {
    const host = new URL(origin).hostname.toLowerCase();
    return host === "gemini.google.com" || host === "google.com" || host.endsWith(".google.com");
  } catch {
    return false;
  }
}

export function invokeExtAsync(target, method, ...args) {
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
 * 根据域名、页面标题与正文特征识别 6 类 AI 控制台站点画像。
 * @param {string} host
 * @param {string} title
 * @param {string} text
 * @returns {{ provider_id: string, label: string, adapterHint: string }}
 */
export function detectSiteProfile(host, title, text) {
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
