import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ALLOWED_NATIVE_OPS, pushPlanQuota } from "../src/api.js";
import {
  extractGenericConsoleQuotaFromText,
  parseOpenDesignSnapshot,
  sanitizePlanPushPayload,
  syncActiveTabPlanQuota,
} from "../src/plan_sync.js";

const EXT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

test("parseOpenDesignSnapshot parses real OpenDesign Cloud billing snapshot structure", () => {
  const sample = {
    plan: {
      tier: "plus",
      interval: "month",
      currentPeriodEnd: "2027-01-15T00:00:00Z",
    },
    designPlanWindows: [
      {
        kind: "7d",
        windowStart: "2026-12-20T00:00:00Z",
        resetsAt: "2026-12-27T00:00:00Z",
        remainingCredits: "0",
        limitCredits: "200000",
      },
      {
        kind: "5h",
        windowStart: "2026-12-26T00:00:00Z",
        resetsAt: "2026-12-26T05:00:00Z",
        remainingCredits: "8000",
        limitCredits: "20000",
      },
    ],
    apiWallet: {
      balanceUsd: "6.7478",
      memberGrantBalanceUsd: "0",
    },
    cookie: "should-be-stripped",
    accessToken: "secret-token-should-be-stripped",
  };

  const parsed = parseOpenDesignSnapshot(sample, "open-design.ai");
  assert.equal(parsed.provider_id, "webplan-opendesign");
  assert.equal(parsed.label, "OpenDesign Cloud");
  assert.equal(parsed.source_host, "open-design.ai");
  assert.equal(parsed.plan_label, "Plus");
  assert.equal(parsed.billing_mode, "subscription");
  assert.equal(parsed.native_balance, 6.7478);
  assert.equal(parsed.native_currency, "USD");
  assert.equal(parsed.windows.length, 3);

  assert.deepEqual(parsed.windows[0], {
    label: "7天窗口",
    used_percent: 100,
    reset_at_unix: Math.floor(Date.parse("2026-12-27T00:00:00Z") / 1000),
    window_secs: 7 * 86400,
  });
  assert.deepEqual(parsed.windows[1], {
    label: "5h 窗口",
    used_percent: 60,
    reset_at_unix: Math.floor(Date.parse("2026-12-26T05:00:00Z") / 1000),
    window_secs: 5 * 3600,
  });
  assert.deepEqual(parsed.windows[2], {
    label: "API 钱包",
    used_percent: 0,
    display_value: "$6.75",
  });
  assert.equal("cookie" in parsed, false);
  assert.equal("accessToken" in parsed, false);
});

test("parseOpenDesignSnapshot handles payg wallet-only snapshot and rejects empty payload", () => {
  const walletOnly = parseOpenDesignSnapshot({
    designPlanWindows: [],
    apiWallet: { balanceUsd: "12.3" },
  });
  assert.equal(walletOnly.billing_mode, "payg");
  assert.equal(walletOnly.native_balance, 12.3);
  assert.equal(walletOnly.native_currency, "USD");
  assert.deepEqual(walletOnly.windows, [
    { label: "API 钱包", used_percent: 0, display_value: "$12.30" },
  ]);

  assert.throws(() => parseOpenDesignSnapshot({}), /未在 OpenDesign/);
  assert.throws(() => parseOpenDesignSnapshot(null), /响应格式无效/);
});

test("extractGenericConsoleQuotaFromText table-driven Chinese/English console extraction", () => {
  const fixedNowMs = Date.UTC(2026, 11, 26, 12, 0, 0);
  const nowSec = Math.floor(fixedNowMs / 1000);

  const cases = [
    {
      name: "阿里云百炼 Coding Plan 中文页面",
      url: "https://bailian.console.aliyun.com/cn-beijing/?tab=coding-plan",
      title: "百炼控制台 - 阿里云",
      text: [
        "Coding Plan Pro",
        "5h 剩余 40%",
        "2 小时 15 分后重置",
        "7 天额度剩余 0%",
        "2 天 3 小时 52 分后重置",
        "账户余额 ¥88.88",
      ].join("\n"),
      expected: {
        provider_id: "webplan-aliyun-bailian",
        label: "阿里云百炼",
        plan_label: "Coding Plan Pro",
        billing_mode: "subscription",
        native_balance: 88.88,
        native_currency: "CNY",
        windows: [
          {
            label: "5h 窗口",
            used_percent: 60,
            window_secs: 18000,
            reset_at_unix: nowSec + 2 * 3600 + 15 * 60,
          },
          {
            label: "7天窗口",
            used_percent: 100,
            window_secs: 604800,
            reset_at_unix: nowSec + 2 * 86400 + 3 * 3600 + 52 * 60,
          },
          {
            label: "账户余额",
            used_percent: 0,
            display_value: "¥88.88",
          },
        ],
      },
    },
    {
      name: "火山方舟中文页面",
      url: "https://console.volcengine.com/ark/region:ark+cn-beijing/billing",
      title: "火山方舟大模型服务平台",
      text: [
        "套餐类型：火山方舟 Coding Plan",
        "本月额度 已用 65%（3h 20m 后重置）",
        "可用余额：128.50 元",
      ].join("\n"),
      expected: {
        provider_id: "webplan-volcengine-ark",
        label: "火山方舟",
        plan_label: "火山方舟 Coding Plan",
        billing_mode: "subscription",
        native_balance: 128.5,
        native_currency: "CNY",
        windows: [
          {
            label: "月度额度",
            used_percent: 65,
            window_secs: 30 * 86400,
            reset_at_unix: nowSec + 3 * 3600 + 20 * 60,
          },
          {
            label: "账户余额",
            used_percent: 0,
            display_value: "¥128.50",
          },
        ],
      },
    },
    {
      name: "通用英文 AI 控制台页面",
      url: "https://console.acme-ai.dev/billing",
      title: "Usage & Billing - Acme AI",
      text: [
        "Current Plan: Team Pro",
        "5h window: Remaining 35% (resets in 3h 20m)",
        "Weekly quota: 65% used (resets in 2d 4h)",
        "Credit Balance: $6.75",
      ].join("\n"),
      expected: {
        provider_id: "webplan-acme-ai-dev",
        label: "Usage & Billing - Acme AI",
        plan_label: "Team Pro",
        billing_mode: "subscription",
        native_balance: 6.75,
        native_currency: "USD",
        windows: [
          {
            label: "5h 窗口",
            used_percent: 65,
            window_secs: 18000,
            reset_at_unix: nowSec + 3 * 3600 + 20 * 60,
          },
          {
            label: "7天窗口",
            used_percent: 65,
            window_secs: 604800,
            reset_at_unix: nowSec + 2 * 86400 + 4 * 3600,
          },
          {
            label: "账户余额",
            used_percent: 0,
            display_value: "$6.75",
          },
        ],
      },
    },
    {
      name: "两行卡片布局（周期标题与百分比分行）",
      url: "https://platform.example.org/quota",
      title: "Example AI - Console",
      text: ["5h 额度", "剩余 25%", "7 天额度", "已用 80%"].join("\n"),
      expected: {
        provider_id: "webplan-example-org",
        label: "Example AI",
        plan_label: undefined,
        billing_mode: "subscription",
        native_balance: undefined,
        native_currency: undefined,
        windows: [
          { label: "5h 窗口", used_percent: 75, window_secs: 18000 },
          { label: "7天窗口", used_percent: 80, window_secs: 604800 },
        ],
      },
    },
  ];

  for (const tc of cases) {
    const out = extractGenericConsoleQuotaFromText(tc.text, tc.title, tc.url, { nowMs: fixedNowMs });
    assert.equal(out.provider_id, tc.expected.provider_id, `${tc.name}: provider_id`);
    assert.equal(out.label, tc.expected.label, `${tc.name}: label`);
    assert.equal(out.plan_label, tc.expected.plan_label, `${tc.name}: plan_label`);
    assert.equal(out.billing_mode, tc.expected.billing_mode, `${tc.name}: billing_mode`);
    assert.equal(out.native_balance, tc.expected.native_balance, `${tc.name}: native_balance`);
    assert.equal(out.native_currency, tc.expected.native_currency, `${tc.name}: native_currency`);
    assert.deepEqual(out.windows, tc.expected.windows, `${tc.name}: windows`);
  }
});

test("extractGenericConsoleQuotaFromText returns clear errors on invalid or non-quota pages", () => {
  const invalidCases = [
    {
      text: "Welcome to our docs and tutorials.",
      title: "Docs",
      url: "https://example.com/docs",
      pattern: /未识别到套餐额度/,
    },
    {
      text: "   ",
      title: "Empty",
      url: "https://example.com/empty",
      pattern: /未检测到可读内容/,
    },
    {
      text: "剩余 50%",
      title: "Settings",
      url: "chrome://settings",
      pattern: /仅支持 http\/https/,
    },
    {
      text: "剩余 50%",
      title: "Bad URL",
      url: "not-a-url",
      pattern: /网址无效/,
    },
  ];

  for (const tc of invalidCases) {
    assert.throws(
      () => extractGenericConsoleQuotaFromText(tc.text, tc.title, tc.url),
      tc.pattern
    );
  }
});

test("sanitizePlanPushPayload validates webplan- prefix, clamps percentages, and strips sensitive fields", () => {
  const dirty = {
    provider_id: "webplan-test-site",
    label: "Test Site",
    source_host: "test.example.com",
    plan_label: "Pro",
    billing_mode: "subscription",
    cookie: "SESSION=secret",
    cookies: [{ name: "sid", value: "abc" }],
    token: "Bearer xyz",
    authorization: "secret",
    rawHtml: "<html>secret</html>",
    windows: [
      {
        label: "5h 窗口",
        used_percent: 142.5,
        reset_at_unix: 1800000000,
        window_secs: 18000,
        secretToken: "must-not-exist",
      },
      {
        label: "7天窗口",
        used_percent: -10,
        extraSecret: "leak",
      },
      {
        label: "无效百分比",
        used_percent: "not-a-number",
      },
    ],
    native_balance: 9.5,
    native_currency: "usd",
  };

  const clean = sanitizePlanPushPayload(dirty);
  assert.deepEqual(Object.keys(clean).sort(), [
    "billing_mode",
    "label",
    "native_balance",
    "native_currency",
    "plan_label",
    "provider_id",
    "source_host",
    "windows",
  ]);
  assert.equal(clean.native_currency, "USD");
  assert.deepEqual(clean.windows, [
    { label: "5h 窗口", used_percent: 100, reset_at_unix: 1800000000, window_secs: 18000 },
    { label: "7天窗口", used_percent: 0 },
  ]);

  for (const badId of ["", "gemini", "plan-custom", "webplan-", "webplan-bad$id", `webplan-${"a".repeat(45)}`]) {
    assert.throws(
      () =>
        sanitizePlanPushPayload({
          provider_id: badId,
          label: "Bad",
          source_host: "example.com",
          windows: [{ label: "5h", used_percent: 10 }],
        }),
      /webplan-/,
      `expected rejection for provider_id=${badId}`
    );
  }
});

test("api.js whitelists plan_sync.push and pushPlanQuota strips unexpected sensitive fields", async () => {
  assert.equal(ALLOWED_NATIVE_OPS.has("plan_sync.push"), true);

  const sentPayloads = [];
  const prevChrome = globalThis.chrome;
  const prevBrowser = globalThis.browser;
  globalThis.browser = undefined;
  globalThis.chrome = {
    runtime: {
      lastError: null,
      sendNativeMessage(_host, payload, cb) {
        sentPayloads.push(payload);
        cb({ v: 1, ok: true, data: { provider_id: payload.provider_id, updated_at_ms: 1735200000000 } });
      },
    },
  };

  try {
    const res = await pushPlanQuota({
      provider_id: "webplan-opendesign",
      label: "OpenDesign Cloud",
      source_host: "open-design.ai",
      windows: [
        {
          label: "5h 窗口",
          used_percent: 120,
          reset_at_unix: 1735200000123,
          secret: "drop-me",
        },
      ],
      native_balance: 6.74789,
      native_currency: "usd",
      cookie: "drop-me",
      token: "drop-me",
    });
    assert.equal(res.provider_id, "webplan-opendesign");
    assert.equal(sentPayloads.length, 1);
    assert.equal(sentPayloads[0].op, "plan_sync.push");
    assert.equal("cookie" in sentPayloads[0], false);
    assert.equal("token" in sentPayloads[0], false);
    assert.equal(sentPayloads[0].native_balance, 6.7479);
    assert.equal(sentPayloads[0].native_currency, "USD");
    assert.deepEqual(sentPayloads[0].windows, [
      { label: "5h 窗口", used_percent: 100, reset_at_unix: 1735200000 },
    ]);

    await assert.rejects(
      () =>
        pushPlanQuota({
          provider_id: "plan-not-webplan",
          label: "Invalid",
          source_host: "example.com",
          windows: [{ label: "5h", used_percent: 10 }],
        }),
      /webplan-/
    );
  } finally {
    globalThis.chrome = prevChrome;
    globalThis.browser = prevBrowser;
  }
});

test("syncActiveTabPlanQuota orchestrates OpenDesign JSON fetch, fallback text, and generic consoles", async () => {
  const pushed = [];
  const fakeExt = (tabUrl, scriptResult) => ({
    tabs: {
      async query() {
        return [{ id: 7, url: tabUrl, title: "Console" }];
      },
    },
    scripting: {
      async executeScript() {
        return [{ result: scriptResult }];
      },
    },
  });

  // 1. OpenDesign 精准 JSON 路径
  const odResult = await syncActiveTabPlanQuota({
    ext: fakeExt("https://open-design.ai/billing", {
      kind: "opendesign_json",
      json: {
        plan: { tier: "plus" },
        designPlanWindows: [{ kind: "5h", remainingCredits: "40", limitCredits: "100" }],
        apiWallet: { balanceUsd: "5.25" },
      },
    }),
    pushPlanQuota: async (p) => {
      pushed.push(p);
      return { provider_id: p.provider_id, updated_at_ms: 1001 };
    },
  });
  assert.equal(odResult.ok, true);
  assert.equal(odResult.provider_id, "webplan-opendesign");
  assert.equal(odResult.plan_label, "Plus");
  assert.ok(odResult.summary.includes("5h 窗口 已用 60%"));
  assert.ok(odResult.summary.includes("$5.25"));

  // 2. OpenDesign 接口不可用时优雅降级到页面文本提取
  const odFallback = await syncActiveTabPlanQuota({
    ext: fakeExt("https://open-design.ai/billing", {
      kind: "page_text",
      text: "Plus\n7d window Remaining 20%\nAPI Wallet $3.50",
      title: "OpenDesign Billing",
      url: "https://open-design.ai/billing",
    }),
    pushPlanQuota: async (p) => {
      pushed.push(p);
      return { provider_id: p.provider_id, updated_at_ms: 1002 };
    },
  });
  assert.equal(odFallback.provider_id, "webplan-opendesign");
  assert.equal(odFallback.windows[0].used_percent, 80);

  // 3. 阿里云百炼通用控制台
  const bailian = await syncActiveTabPlanQuota({
    ext: fakeExt("https://bailian.console.aliyun.com/", {
      kind: "page_text",
      text: "Coding Plan\n5h 剩余 75%\n账户余额 ¥50.00",
      title: "阿里云百炼",
      url: "https://bailian.console.aliyun.com/",
    }),
    pushPlanQuota: async (p) => {
      pushed.push(p);
      return { provider_id: p.provider_id, updated_at_ms: 1003 };
    },
  });
  assert.equal(bailian.provider_id, "webplan-aliyun-bailian");
  assert.equal(bailian.windows[0].used_percent, 25);
  assert.equal(pushed.length, 3);

  // 4. 非网页标签页拒绝执行
  await assert.rejects(
    () =>
      syncActiveTabPlanQuota({
        ext: fakeExt("chrome://extensions", null),
        pushPlanQuota: async () => ({}),
      }),
    /不是普通网页/
  );

  // 5. 未授权 activeTab 导致 tab.url 为空时提示重新点击工具栏图标
  await assert.rejects(
    () =>
      syncActiveTabPlanQuota({
        ext: fakeExt("", null),
        pushPlanQuota: async () => ({}),
      }),
    /重新点击工具栏「智枢」图标/
  );
});

test("manifests declare activeTab + scripting without adding <all_urls> or extra host_permissions", () => {
  for (const name of ["manifest.chromium.json", "manifest.firefox.json"]) {
    const manifest = JSON.parse(fs.readFileSync(path.join(EXT_DIR, name), "utf8"));
    assert.ok(manifest.permissions.includes("activeTab"), `${name} missing activeTab`);
    assert.ok(manifest.permissions.includes("scripting"), `${name} missing scripting`);
    assert.equal(manifest.permissions.includes("<all_urls>"), false, `${name} must not request <all_urls>`);
    assert.deepEqual(
      manifest.host_permissions,
      ["https://gemini.google.com/*", "https://*.google.com/*"],
      `${name} must not expand host_permissions`
    );
  }
});
