// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 网页套餐只读采集器：注入页面自包含探测、采集结果统一解析与零副作用预览

import { normalizePlanHost as normalizeHost, sanitizePlanPushPayload } from "./api.js";
import {
  parseNewApiSnapshot,
  parseOpenDesignSnapshot,
  parseSiliconFlowSnapshot,
  parseSub2ApiSnapshot,
} from "./plan_parsers.js";
import {
  detectSiteProfile,
  extractGenericConsoleQuotaFromText,
  formatPlanSyncSummary,
  invokeExtAsync,
} from "./plan_radar.js";

/**
 * @typedef {import("./plan_radar.js").PlanSyncPushPayload} PlanSyncPushPayload
 */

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

export async function executeCollectorInTab(ext, tabId, func) {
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
