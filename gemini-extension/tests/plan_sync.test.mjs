import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { ALLOWED_NATIVE_OPS, pushPlanQuota, sanitizeConsoleUrl } from "../src/api.js";
import { createMessageHandler } from "../src/background.js";
import {
  BOUND_PLAN_SITES_KEY,
  MAX_BOUND_PLAN_SITES,
  PLAN_SYNC_ALARM_NAME,
  PLAN_SYNC_PERIOD_MINUTES,
  createThrottleGate,
  extractGenericConsoleQuotaFromText,
  initPlanRadarSync,
  parseNewApiSnapshot,
  parseOpenDesignSnapshot,
  parseSiliconFlowSnapshot,
  parseSub2ApiSnapshot,
  removeBoundPlanSite,
  sanitizeBoundPlanSite,
  sanitizePlanPushPayload,
  syncActiveTabPlanQuota,
  upsertBoundPlanSite,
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

test("manifests declare activeTab + scripting + optional_host_permissions without adding <all_urls> or expanding host_permissions", () => {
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
    assert.deepEqual(
      manifest.optional_host_permissions,
      ["https://*/*", "http://127.0.0.1/*", "http://localhost/*"],
      `${name} must declare optional_host_permissions for https and loopback`
    );
  }
});

test("sanitizeConsoleUrl strips sensitive query/hash params, keeps workspaceId, and rejects unsafe schemes", () => {
  const validCases = [
    {
      name: "保留 workspaceId 与 tab，剥离 token/key/secret/code/auth/password/pass/session 及无分隔符变体",
      input:
        "https://open-design.ai/billing?workspaceId=ws_123&tab=plan&token=t1&accesstoken=at1&refreshtoken=rt1&clientsecret=cs1&pass=p0&api_key=k1&apiKey=k2&secret=s1&code=c1&auth=a1&password=p1&session=ses1&session_id=sid1&ticket=tk1",
      expected: "https://open-design.ai/billing?workspaceId=ws_123&tab=plan",
    },
    {
      name: "剥离 OAuth hash fragment token 但保留普通 SPA hash 路由",
      input: "https://relay.example.com/#/topup",
      expected: "https://relay.example.com/#/topup",
    },
    {
      name: "清空含 access_token 的 hash fragment",
      input: "https://relay.example.com/callback#access_token=secret123&token_type=bearer",
      expected: "https://relay.example.com/callback",
    },
    {
      name: "允许明确本机回环 http://127.0.0.1 与 http://localhost",
      input: "http://127.0.0.1:3000/panel?workspaceId=local_1&token=dropme",
      expected: "http://127.0.0.1:3000/panel?workspaceId=local_1",
    },
    {
      name: "允许 http://localhost",
      input: "http://localhost:8080/console?key=dropme&view=quota",
      expected: "http://localhost:8080/console?view=quota",
    },
  ];

  for (const tc of validCases) {
    assert.equal(sanitizeConsoleUrl(tc.input), tc.expected, tc.name);
  }

  const rejectedCases = [
    "javascript:alert(1)",
    "JAVASCRIPT:void(0)",
    "file:///etc/passwd",
    "data:text/html,<script>alert(1)</script>",
    "chrome://extensions",
    "http://relay.example.com/panel",
    "http://[::1]:3000/panel",
    "https://user:pass@relay.example.com/panel",
    `https://relay.example.com/${"a".repeat(520)}`,
    "",
    null,
  ];
  for (const bad of rejectedCases) {
    assert.equal(sanitizeConsoleUrl(bad), null, `expected null for ${String(bad).slice(0, 64)}`);
  }

  // sanitizePlanPushPayload 增量校验 console_url：合法保留并脱敏，非法静默丢弃
  const cleanWithUrl = sanitizePlanPushPayload({
    provider_id: "webplan-relay",
    label: "Relay",
    source_host: "relay.example.com",
    console_url: "https://relay.example.com/panel?workspaceId=w1&token=leak&secret=leak",
    windows: [{ label: "余额", used_percent: 20 }],
  });
  assert.equal(cleanWithUrl.console_url, "https://relay.example.com/panel?workspaceId=w1");

  const cleanWithEvilUrl = sanitizePlanPushPayload({
    provider_id: "webplan-relay",
    label: "Relay",
    source_host: "relay.example.com",
    console_url: "javascript:alert(1)",
    windows: [{ label: "余额", used_percent: 20 }],
  });
  assert.equal("console_url" in cleanWithEvilUrl, false);
});

test("parseNewApiSnapshot table-driven conversion with real quota_per_unit and group", () => {
  const cases = [
    {
      name: "标准 New-API quota_per_unit=500000 换算余额与已用百分比",
      status: {
        success: true,
        data: { quota_per_unit: 500000, system_name: "星辰中转 API" },
      },
      self: {
        success: true,
        data: {
          quota: 37500000, // $75.00
          used_quota: 12500000, // $25.00
          group: "vip",
          access_token: "sk-must-be-stripped",
          password: "must-be-stripped",
        },
      },
      url: "https://api.star-relay.example/console/topup?workspaceId=w9&token=secret",
      title: "控制台",
      expected: {
        provider_id: "webplan-api-star-relay-example",
        label: "星辰中转 API",
        plan_label: "vip",
        native_balance: 75,
        native_currency: "USD",
        used_percent: 25,
        console_url: "https://api.star-relay.example/console/topup?workspaceId=w9",
      },
    },
    {
      name: "自定义 quota_per_unit=1000000（Veloera / VoAPI）",
      status: {
        success: true,
        data: { quota_per_unit: 1000000, system_name: "Veloera Hub" },
      },
      self: {
        success: true,
        data: {
          quota: 4000000, // $4.00
          used_quota: 16000000, // $16.00
          group: "claude-pro",
        },
      },
      url: "https://hub.veloera.test/panel",
      title: "Veloera",
      expected: {
        provider_id: "webplan-hub-veloera-test",
        label: "Veloera Hub",
        plan_label: "claude-pro",
        native_balance: 4,
        native_currency: "USD",
        used_percent: 80,
        console_url: "https://hub.veloera.test/panel",
      },
    },
    {
      name: "缺省 statusJson 回退 500000 且零总额不产生 NaN",
      status: null,
      self: {
        success: true,
        data: { quota: 0, used_quota: 0, group: "default" },
      },
      url: "https://relay.local.example/dashboard",
      title: "My Relay - Console",
      expected: {
        provider_id: "webplan-relay-local-example",
        label: "My Relay",
        plan_label: "default",
        native_balance: 0,
        native_currency: "USD",
        used_percent: 0,
        console_url: "https://relay.local.example/dashboard",
      },
    },
  ];

  for (const tc of cases) {
    const out = parseNewApiSnapshot(tc.status, tc.self, tc.url, tc.title);
    assert.equal(out.provider_id, tc.expected.provider_id, tc.name);
    assert.equal(out.label, tc.expected.label, tc.name);
    assert.equal(out.plan_label, tc.expected.plan_label, tc.name);
    assert.equal(out.native_balance, tc.expected.native_balance, tc.name);
    assert.equal(out.native_currency, tc.expected.native_currency, tc.name);
    assert.equal(out.windows[0].used_percent, tc.expected.used_percent, tc.name);
    assert.equal(out.console_url, tc.expected.console_url, tc.name);
    assert.equal("access_token" in out, false, tc.name);
    assert.equal("password" in out, false, tc.name);
  }

  assert.throws(
    () => parseNewApiSnapshot({}, { success: false, message: "unauthorized" }, "https://r.example/"),
    /未登录/
  );
});

test("parseSub2ApiSnapshot and parseSiliconFlowSnapshot parse structured quotas and attach sanitized console_url", () => {
  // Sub2API 典型多周期订阅 + 余额
  const sub = parseSub2ApiSnapshot(
    {
      data: {
        active_subscription: {
          plan_name: "Claude Max Sub",
          daily_usage_usd: 6,
          daily_limit_usd: 20,
          daily_reset_at: "2026-12-27T00:00:00Z",
          weekly_usage_usd: 45,
          weekly_limit_usd: 100,
          monthly_usage_usd: 120,
          monthly_limit_usd: 300,
        },
      },
    },
    {
      data: {
        balance_usd: 18.5,
        api_key: "sk-secret-must-not-leak",
      },
    },
    "https://sub.example.ai/dashboard?tab=sub&key=dropme",
    "Sub2API - Dashboard"
  );

  assert.equal(sub.provider_id, "webplan-sub-example-ai");
  assert.equal(sub.label, "Sub2API");
  assert.equal(sub.plan_label, "Claude Max Sub");
  assert.equal(sub.billing_mode, "subscription");
  assert.equal(sub.native_balance, 18.5);
  assert.equal(sub.native_currency, "USD");
  assert.equal(sub.console_url, "https://sub.example.ai/dashboard?tab=sub");
  assert.equal(sub.windows.length, 4);
  assert.equal(sub.windows[0].label, "每日额度");
  assert.equal(sub.windows[0].used_percent, 30);
  assert.equal(sub.windows[1].label, "7天窗口");
  assert.equal(sub.windows[1].used_percent, 45);
  assert.equal(sub.windows[2].label, "月度额度");
  assert.equal(sub.windows[2].used_percent, 40);
  assert.equal(sub.windows[3].label, "账户余额");
  assert.equal(sub.windows[3].display_value, "$18.50");
  assert.equal("api_key" in sub, false);

  // /api/usage/token/ 形态
  const tokenUsage = parseSub2ApiSnapshot(
    { data: { total_used: 25, total_granted: 100, expires_at: 1800000000 } },
    null,
    "https://token-sub.example.ai/usage",
    "TokenSub"
  );
  assert.equal(tokenUsage.windows[0].label, "订阅额度");
  assert.equal(tokenUsage.windows[0].used_percent, 25);
  assert.equal(tokenUsage.windows[0].reset_at_unix, 1800000000);

  // 硅基流动 .cn 与 .com
  const sfCn = parseSiliconFlowSnapshot(
    { status: true, data: { totalBalance: "42.50", giftBalance: "12.00", category: "pro" } },
    "https://cloud.siliconflow.cn/account/ak?token=drop",
    "SiliconFlow"
  );
  assert.equal(sfCn.provider_id, "webplan-siliconflow");
  assert.equal(sfCn.native_balance, 42.5);
  assert.equal(sfCn.native_currency, "CNY");
  assert.equal(sfCn.console_url, "https://cloud.siliconflow.cn/account/ak");
  assert.equal(sfCn.windows[0].display_value, "¥42.50");
  assert.equal(sfCn.windows[1].display_value, "¥12.00");

  const sfCom = parseSiliconFlowSnapshot(
    { data: { totalBalance: "15.00" } },
    "https://cloud.siliconflow.com/billing",
    "SiliconFlow"
  );
  assert.equal(sfCom.native_currency, "USD");
  assert.equal(sfCom.windows[0].display_value, "$15.00");
});

test("bound_plan_sites enforces 16-site cap, origin deduplication, sanitization, and removal", () => {
  assert.equal(MAX_BOUND_PLAN_SITES, 16);

  // 剥离敏感字段并拒收非安全 URL
  assert.equal(sanitizeBoundPlanSite({ origin: "javascript:alert(1)" }), null);
  assert.equal(sanitizeBoundPlanSite({ origin: "file:///etc/passwd" }), null);
  assert.equal(sanitizeBoundPlanSite({ origin: "http://plain.example.com" }), null);

  const cleanOne = sanitizeBoundPlanSite({
    origin: "https://relay-0.example.com",
    consoleUrl: "https://relay-0.example.com/panel?workspaceId=ws1&token=secret",
    label: "Relay 0",
    adapterHint: "newapi",
    cookie: "must-strip",
    authorization: "Bearer must-strip",
  });
  assert.equal(cleanOne.consoleUrl, "https://relay-0.example.com/panel?workspaceId=ws1");
  assert.equal("cookie" in cleanOne, false);
  assert.equal("authorization" in cleanOne, false);

  // 绑满 16 个不同 origin
  let sites = [];
  for (let i = 0; i < 16; i++) {
    sites = upsertBoundPlanSite(sites, {
      origin: `https://relay-${i}.example.com`,
      consoleUrl: `https://relay-${i}.example.com/panel`,
      label: `Relay ${i}`,
      adapterHint: "newapi",
      lastSummary: `Summary ${i}`,
    });
  }
  assert.equal(sites.length, 16);

  // 同 origin 去重更新：不触发上限报错，且保持总数 16
  sites = upsertBoundPlanSite(sites, {
    origin: "https://relay-3.example.com",
    consoleUrl: "https://relay-3.example.com/billing?workspaceId=ws3&secret=drop",
    label: "Relay 3 Updated",
    adapterHint: "sub2api",
  });
  assert.equal(sites.length, 16);
  const updated3 = sites.find((s) => s.origin === "https://relay-3.example.com");
  assert.equal(updated3.label, "Relay 3 Updated");
  assert.equal(updated3.consoleUrl, "https://relay-3.example.com/billing?workspaceId=ws3");
  assert.equal(updated3.lastSummary, "Summary 3");

  // 第 17 个不同 origin 必须拒绝
  assert.throws(
    () =>
      upsertBoundPlanSite(sites, {
        origin: "https://relay-16.example.com",
        consoleUrl: "https://relay-16.example.com/panel",
        label: "Relay 16",
      }),
    /最多支持绑定 16 个/
  );

  // 解绑后可再绑定新站点
  sites = removeBoundPlanSite(sites, "https://relay-0.example.com");
  assert.equal(sites.length, 15);
  sites = upsertBoundPlanSite(sites, {
    origin: "https://relay-16.example.com",
    consoleUrl: "https://relay-16.example.com/panel",
    label: "Relay 16",
  });
  assert.equal(sites.length, 16);
});

test("createThrottleGate and initPlanRadarSync enforce 30s debounce, 5m alarm, silent skip without tab, and zero secret storage", async () => {
  // 1. 纯节流门控单元测试
  const gate = createThrottleGate(30_000);
  assert.equal(gate.tryAcquire("https://a.example", 100_000), true);
  assert.equal(gate.tryAcquire("https://a.example", 110_000), false);
  assert.equal(gate.tryAcquire("https://a.example", 129_999), false);
  assert.equal(gate.tryAcquire("https://b.example", 110_000), true); // 不同 origin 互不阻塞
  assert.equal(gate.tryAcquire("https://a.example", 130_000), true);
  gate.reset("https://a.example");
  assert.equal(gate.tryAcquire("https://a.example", 130_001), true);

  // 2. initPlanRadarSync 完整后台生命周期测试
  let currentNow = 1_700_000_000_000;
  const storageMap = new Map();
  const alarmsMap = new Map();
  const alarmListeners = [];
  const tabUpdatedListeners = [];
  const installedListeners = [];
  const startupListeners = [];
  let alarmCreateCalls = 0;
  let openTabs = [
    { id: 42, active: true, url: "https://relay.example.com/panel?workspaceId=w1&token=topsecret", title: "My Relay" },
  ];
  const pushed = [];
  let execCalls = 0;

  const mockExt = {
    runtime: {
      id: "ext-test-id",
      getURL: (rel = "") => `chrome-extension://ext-test-id/${rel}`,
      onInstalled: { addListener: (fn) => installedListeners.push(fn) },
      onStartup: { addListener: (fn) => startupListeners.push(fn) },
    },
    storage: {
      local: {
        async get(keys) {
          const out = {};
          for (const k of Array.isArray(keys) ? keys : [keys]) {
            if (storageMap.has(k)) out[k] = structuredClone(storageMap.get(k));
          }
          return out;
        },
        async set(obj) {
          for (const [k, v] of Object.entries(obj)) {
            storageMap.set(k, structuredClone(v));
          }
        },
      },
    },
    alarms: {
      async get(name) {
        return alarmsMap.has(name) ? { name, ...alarmsMap.get(name) } : undefined;
      },
      create(name, info) {
        alarmCreateCalls += 1;
        alarmsMap.set(name, info);
      },
      async clear(name) {
        alarmsMap.delete(name);
      },
      onAlarm: { addListener: (fn) => alarmListeners.push(fn) },
    },
    permissions: {
      async contains() {
        return true;
      },
    },
    tabs: {
      async query(queryInfo) {
        if (queryInfo?.url) {
          const prefix = queryInfo.url.replace(/\*$/, "");
          return openTabs.filter((t) => t.url.startsWith(prefix));
        }
        return openTabs;
      },
      onUpdated: { addListener: (fn) => tabUpdatedListeners.push(fn) },
    },
  };

  const radar = initPlanRadarSync(mockExt, {
    now: () => currentNow,
    throttleMs: 30_000,
    executeCollector: async () => {
      execCalls += 1;
      return {
        kind: "newapi_json",
        statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "测试中转站" } },
        selfJson: { success: true, data: { quota: 25000000, used_quota: 25000000, group: "svip" } },
        title: "测试中转站",
        url: "https://relay.example.com/panel?workspaceId=w1&token=topsecret",
      };
    },
    pushPlanQuota: async (payload) => {
      pushed.push(payload);
      return { provider_id: payload.provider_id, updated_at_ms: currentNow };
    },
  });

  // 绑定站点 -> 注册 5 分钟周期 alarm
  await radar.bindSite({
    origin: "https://relay.example.com",
    consoleUrl: "https://relay.example.com/panel?workspaceId=w1&token=topsecret",
    label: "测试中转站",
    adapterHint: "newapi",
  });
  assert.equal(alarmsMap.get(PLAN_SYNC_ALARM_NAME)?.periodInMinutes, PLAN_SYNC_PERIOD_MINUTES);
  assert.equal(alarmCreateCalls, 1);

  // SW 唤醒重复 reschedule / onStartup / onInstalled 不得重置已有 5 分钟闹钟
  await radar.reschedule();
  await radar.reschedule();
  for (const fn of startupListeners) fn();
  for (const fn of installedListeners) fn();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(alarmCreateCalls, 1, "已存在同周期闹钟时重复 reschedule 不应重新 create");

  // 若已有闹钟周期漂移则自动修复重建
  alarmsMap.set(PLAN_SYNC_ALARM_NAME, { delayInMinutes: 10, periodInMinutes: 10 });
  await radar.reschedule();
  assert.equal(alarmCreateCalls, 2);
  assert.equal(alarmsMap.get(PLAN_SYNC_ALARM_NAME)?.periodInMinutes, PLAN_SYNC_PERIOD_MINUTES);

  // 10s 后 tabs.onUpdated 触发 -> 被 30s 节流拦截
  currentNow += 10_000;
  for (const fn of tabUpdatedListeners) {
    fn(42, { status: "complete" }, openTabs[0]);
  }
  await new Promise((r) => setImmediate(r));
  assert.equal(execCalls, 0, "10s 内 tabs.onUpdated 应被 30s 节流忽略");

  // 再过 25s（累计 35s >= 30s）触发 tabs.onUpdated -> 静默采集并推送
  currentNow += 25_000;
  for (const fn of tabUpdatedListeners) {
    fn(42, { status: "complete" }, openTabs[0]);
  }
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(execCalls, 1);
  assert.equal(pushed.length, 1);
  assert.equal(pushed[0].native_balance, 50);
  assert.equal(pushed[0].windows[0].used_percent, 50);
  assert.equal(pushed[0].console_url, "https://relay.example.com/panel?workspaceId=w1");

  // 关闭所有标签页后，5 分钟 alarm 触发 -> 静默跳过，不弹窗、不覆写既有摘要、不调用采集器
  openTabs = [];
  currentNow += 5 * 60_000;
  await Promise.all(alarmListeners.map((fn) => fn({ name: PLAN_SYNC_ALARM_NAME })));
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(execCalls, 1, "无打开标签页时应静默跳过");
  const storedSites = storageMap.get(BOUND_PLAN_SITES_KEY);
  assert.equal(storedSites.length, 1);
  assert.equal(storedSites[0].lastError, "");
  assert.ok(storedSites[0].lastSummary.includes("测试中转站"));

  // 存储中绝不能包含任何敏感 token
  const serialized = JSON.stringify([...storageMap.entries()]);
  assert.equal(serialized.includes("topsecret"), false, "sensitive query token must never enter storage");

  // background.js 权限校验：仅本扩展 UI 允许调用 plan.bound_list，内容脚本被拒
  const handler = createMessageHandler(mockExt, {}, radar);
  const invokeBg = (msg, sender) =>
    new Promise((resolve) => {
      handler(msg, sender, (resp) => resolve(resp));
    });
  const okInternal = await invokeBg(
    { channel: "lingohub-gemini-v1", op: "plan.bound_list" },
    { id: "ext-test-id", url: "chrome-extension://ext-test-id/index.html", frameId: 0 }
  );
  assert.equal(okInternal.ok, true);
  assert.equal(okInternal.data.sites.length, 1);

  const blockedContent = await invokeBg(
    { channel: "lingohub-gemini-v1", op: "plan.bound_list" },
    { id: "ext-test-id", url: "https://gemini.google.com/app", frameId: 0 }
  );
  assert.equal(blockedContent.ok, false);
  assert.equal(blockedContent.error.code, "forbidden_origin");

  // 解绑最后一个站点 -> 清除 5 分钟 alarm
  await radar.unbindSite("https://relay.example.com");
  assert.equal(alarmsMap.has(PLAN_SYNC_ALARM_NAME), false);
});
