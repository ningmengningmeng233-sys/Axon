// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// 网页套餐额度同步桥（零第三方依赖、零 Cookie 落盘/打印、按需 activeTab + scripting 只读采集）

import {
  clampPlanPercent as clampPercent,
  normalizePlanHost as normalizeHost,
  parsePlanTimestampUnix as parseTimestampUnix,
  pushPlanQuota,
  sanitizePlanPushPayload,
} from "./api.js";

export { sanitizePlanPushPayload };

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
 * @property {number} updated_at_ms
 * @property {string} summary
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

/**
 * 解析 OpenDesign Cloud (`open-design.ai`) `/billing/snapshot` JSON 响应。
 * @param {Record<string, unknown>} json
 * @param {string} [sourceHost="open-design.ai"]
 * @returns {PlanSyncPushPayload}
 */
export function parseOpenDesignSnapshot(json, sourceHost = "open-design.ai") {
  if (!json || typeof json !== "object" || Array.isArray(json)) {
    throw new Error("OpenDesign 响应格式无效");
  }
  const data = /** @type {Record<string, unknown>} */ (
    json.data && typeof json.data === "object" && !Array.isArray(json.data) ? json.data : json
  );

  const host = normalizeHost(sourceHost) || "open-design.ai";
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
    ...(planLabel ? { plan_label: planLabel } : {}),
    billing_mode: hasPlanWindows ? "subscription" : "payg",
    windows,
    ...(nativeBalance !== undefined ? { native_balance: nativeBalance, native_currency: nativeCurrency } : {}),
  });
}

function detectSiteProfile(host, title, text) {
  const lowerHost = host.toLowerCase();
  const combined = `${lowerHost} ${String(title ?? "").toLowerCase()} ${String(text ?? "").slice(0, 800).toLowerCase()}`;

  if (lowerHost === "open-design.ai" || lowerHost.endsWith(".open-design.ai")) {
    return { provider_id: "webplan-opendesign", label: "OpenDesign Cloud" };
  }
  if (
    lowerHost.includes("bailian") ||
    lowerHost.includes("dashscope") ||
    lowerHost.includes("modelstudio") ||
    (lowerHost.includes("aliyun") && (combined.includes("百炼") || combined.includes("coding plan") || combined.includes("model studio")))
  ) {
    return { provider_id: "webplan-aliyun-bailian", label: "阿里云百炼" };
  }
  if (
    lowerHost.includes("volcengine") ||
    lowerHost.includes("volces") ||
    combined.includes("火山方舟")
  ) {
    return { provider_id: "webplan-volcengine-ark", label: "火山方舟" };
  }
  if (lowerHost.includes("siliconflow")) {
    return { provider_id: "webplan-siliconflow", label: "硅基流动" };
  }
  if (lowerHost.includes("deepseek")) {
    return { provider_id: "webplan-deepseek", label: "DeepSeek" };
  }

  const cleanedTitle = String(title ?? "")
    .replace(/\s*[-–|·]\s*(?:控制台|Console|Dashboard|Billing|Usage|阿里云|火山引擎).*$/i, "")
    .trim();
  return {
    provider_id: buildProviderSlug(host),
    label: (cleanedTitle || host).slice(0, 80),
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
  const balanceLineHintRe = /(?:余额|钱包|可用额度|代金券|balance|wallet|credits?\s*balance|remaining\s*credits?)/i;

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
 * 针对阿里云百炼、火山方舟、OpenDesign 降级及任意未知 AI 控制台页面，
 * 从页面可见文本提取套餐名、已用/剩余百分比、重置倒计时与账户余额。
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

    // 若当前行前缀不含窗口周期信息，向前看上一行补充上下文（适配卡片上下两行 DOM 布局）
    let contextForLabel = cur.prefix;
    if (!/\b(?:5h|7d|24h|1d|30d)\b|小时|天|周|月|日|coding|token/i.test(contextForLabel)) {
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
 * 注入到 OpenDesign 页面上下文执行的自包含只读采集函数（严禁引用外部闭包）。
 */
async function collectOpenDesignInPage() {
  const fallback = () => ({
    kind: "page_text",
    text: document.body?.innerText || document.body?.textContent || "",
    title: document.title || "",
    url: window.location.href,
  });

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
      const wsRes = await fetch("https://amr-api.open-design.ai/api/v1/workspaces", {
        credentials: "include",
      });
      if (wsRes.ok) {
        const wsJson = await wsRes.json();
        const list = Array.isArray(wsJson)
          ? wsJson
          : Array.isArray(wsJson?.workspaces)
            ? wsJson.workspaces
            : Array.isArray(wsJson?.items)
              ? wsJson.items
              : Array.isArray(wsJson?.data)
                ? wsJson.data
                : [];
        const first = list[0];
        if (first && typeof first.id === "string") wsId = first.id;
        else if (wsJson && typeof wsJson.id === "string") wsId = wsJson.id;
        else if (typeof wsJson?.workspace?.id === "string") wsId = wsJson.workspace.id;
        else if (typeof wsJson?.currentWorkspaceId === "string") wsId = wsJson.currentWorkspaceId;
        else if (typeof wsJson?.workspaceId === "string") wsId = wsJson.workspaceId;
      }
    }

    if (!wsId) return fallback();

    const snapRes = await fetch(
      `https://amr-api.open-design.ai/api/v1/workspaces/${encodeURIComponent(wsId)}/billing/snapshot`,
      { credentials: "include" }
    );
    if (!snapRes.ok) return fallback();
    const json = await snapRes.json();
    return {
      kind: "opendesign_json",
      json,
      fallbackText: document.body?.innerText || document.body?.textContent || "",
      title: document.title || "",
      url: window.location.href,
    };
  } catch {
    return fallback();
  }
}

/**
 * 注入到通用 AI 控制台页面执行的自包含只读文本采集函数。
 */
function collectGenericPageTextInPage() {
  return {
    kind: "page_text",
    text: document.body?.innerText || document.body?.textContent || "",
    title: document.title || "",
    url: window.location.href,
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
 * 采集当前活动标签页的套餐额度，脱敏校验后通过 `plan_sync.push` 推送至本机智枢。
 * @param {{ ext?: Record<string, unknown>, pushPlanQuota?: (payload: PlanSyncPushPayload) => Promise<Record<string, unknown>>, nowMs?: number }} [deps={}]
 * @returns {Promise<PlanSyncResult>}
 */
export async function syncActiveTabPlanQuota(deps = {}) {
  const ext = /** @type {Record<string, unknown>} */ (deps.ext ?? globalThis.browser ?? globalThis.chrome);
  const pushFn = deps.pushPlanQuota ?? pushPlanQuota;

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
  let parsedUrl;
  try {
    parsedUrl = new URL(tabUrl);
  } catch {
    throw new Error("无法识别当前标签页网址，请先切到已打开的 AI 控制台页面");
  }
  if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") {
    throw new Error("当前标签页不是普通网页，无法读取额度（请切换到 AI 控制台页面）");
  }

  const isOpenDesign =
    parsedUrl.hostname === "open-design.ai" || parsedUrl.hostname.endsWith(".open-design.ai");

  let collected;
  try {
    collected = await executeCollectorInTab(
      ext,
      activeTab.id,
      isOpenDesign ? collectOpenDesignInPage : collectGenericPageTextInPage
    );
  } catch (err) {
    throw classifyScriptingError(err);
  }

  if (!collected || typeof collected !== "object") {
    throw new Error("未能从当前标签页获取内容，请刷新页面后重试");
  }

  /** @type {PlanSyncPushPayload | null} */
  let payload = null;
  if (collected.kind === "opendesign_json" && collected.json) {
    try {
      payload = parseOpenDesignSnapshot(collected.json, parsedUrl.hostname);
    } catch {
      if (typeof collected.fallbackText === "string" && collected.fallbackText.trim()) {
        payload = extractGenericConsoleQuotaFromText(
          collected.fallbackText,
          collected.title || activeTab.title || "",
          collected.url || tabUrl,
          { nowMs: deps.nowMs }
        );
      } else {
        throw new Error("OpenDesign 账单接口返回异常，且页面文本未包含可识别的额度信息");
      }
    }
  } else {
    payload = extractGenericConsoleQuotaFromText(
      String(collected.text ?? ""),
      String(collected.title ?? activeTab.title ?? ""),
      String(collected.url ?? tabUrl),
      { nowMs: deps.nowMs }
    );
  }

  const sanitized = sanitizePlanPushPayload(payload);
  const pushResp = await pushFn(sanitized);

  return {
    ok: true,
    provider_id: sanitized.provider_id,
    label: sanitized.label,
    plan_label: sanitized.plan_label ?? null,
    windows: sanitized.windows,
    native_balance: sanitized.native_balance ?? null,
    native_currency: sanitized.native_currency ?? null,
    updated_at_ms: Number(pushResp?.updated_at_ms) || Date.now(),
    summary: formatPlanSyncSummary(sanitized),
  };
}
