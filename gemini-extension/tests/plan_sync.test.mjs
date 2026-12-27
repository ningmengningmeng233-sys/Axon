import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  ALLOWED_NATIVE_OPS,
  ackPlanRevocation,
  pushPlanQuota,
  sanitizeConsoleUrl,
  sanitizePlanRevocationAck,
} from "../src/api.js";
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
  previewPlanQuotaFromTab,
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

test("sanitizePlanPushPayload validates plan-/webplan- prefix (<=48 chars), clamps percentages, and strips sensitive fields", () => {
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

  const maxPlanId = `plan-${"a".repeat(43)}`;
  const maxWebPlanId = `webplan-${"b".repeat(40)}`;
  assert.equal(maxPlanId.length, 48);
  assert.equal(maxWebPlanId.length, 48);
  for (const goodId of ["plan-custom", "PLAN-Local-Relay", maxPlanId, maxWebPlanId]) {
    const out = sanitizePlanPushPayload({
      provider_id: goodId,
      label: "Good",
      source_host: "example.com",
      windows: [{ label: "5h", used_percent: 10 }],
    });
    assert.equal(out.provider_id, goodId.toLowerCase(), `expected acceptance for provider_id=${goodId}`);
  }

  for (const badId of [
    "",
    "gemini",
    "custom-prefix",
    "plan-",
    "plan-bad$id",
    `plan-${"a".repeat(44)}`,
    "webplan-",
    "webplan-bad$id",
    `webplan-${"a".repeat(41)}`,
    `webplan-${"a".repeat(45)}`,
  ]) {
    assert.throws(
      () =>
        sanitizePlanPushPayload({
          provider_id: badId,
          label: "Bad",
          source_host: "example.com",
          windows: [{ label: "5h", used_percent: 10 }],
        }),
      /plan- 或 webplan-/,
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
          provider_id: `plan-${"x".repeat(44)}`,
          label: "Invalid",
          source_host: "example.com",
          windows: [{ label: "5h", used_percent: 10 }],
        }),
      /plan- 或 webplan-/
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
    { channel: "axon-web-bridge-v1", op: "plan.bound_list" },
    { id: "ext-test-id", url: "chrome-extension://ext-test-id/index.html", frameId: 0 }
  );
  assert.equal(okInternal.ok, true);
  assert.equal(okInternal.data.sites.length, 1);

  const blockedContent = await invokeBg(
    { channel: "axon-web-bridge-v1", op: "plan.bound_list" },
    { id: "ext-test-id", url: "https://gemini.google.com/app", frameId: 0 }
  );
  assert.equal(blockedContent.ok, false);
  assert.equal(blockedContent.error.code, "forbidden_origin");

  // 解绑最后一个站点 -> 清除 5 分钟 alarm
  await radar.unbindSite("https://relay.example.com");
  assert.equal(alarmsMap.has(PLAN_SYNC_ALARM_NAME), false);
});

test("corrupted store repair flow: distinguishes I/O vs corruption, hides raw secrets, rejects stale version, repairs cleanly", async () => {
  const secretToken = "sk-raw-corrupted-secret-never-leak";
  let rawRows = [
    {
      origin: "https://valid-a.example.org",
      consoleUrl: "https://valid-a.example.org/panel?token=dropme",
      label: "Valid A",
      adapterHint: "newapi",
      cookie: secretToken,
    },
    null,
    { origin: "javascript:alert(1)", rawSecret: secretToken },
    {
      origin: "https://valid-a.example.org",
      consoleUrl: "https://valid-a.example.org/dup",
      label: "Duplicate A",
    },
    {
      origin: "https://valid-b.example.org",
      consoleUrl: "https://valid-b.example.org/panel",
      label: "Valid B",
      adapterHint: "sub2api",
    },
  ];
  let failRead = false;
  let alarmScheduled = false;
  const ext = {
    runtime: {
      id: "ext-repair-id",
      getURL: (rel = "") => `chrome-extension://ext-repair-id/${rel}`,
    },
    storage: {
      local: {
        async get() {
          if (failRead) throw new Error("disk busy");
          return { [BOUND_PLAN_SITES_KEY]: structuredClone(rawRows) };
        },
        async set(obj) {
          rawRows = structuredClone(obj[BOUND_PLAN_SITES_KEY]);
        },
      },
    },
    permissions: { async contains() { return true; } },
    tabs: { async query() { return []; } },
    alarms: {
      async get() { return alarmScheduled ? { periodInMinutes: 5 } : undefined; },
      create() { alarmScheduled = true; },
      async clear() { alarmScheduled = false; return true; },
    },
  };

  const radar = initPlanRadarSync(ext, { now: () => 1720000000000 });
  await radar.reschedule().catch(() => {});

  // 1. 短暂 I/O 失败返回 storage_io_error（不是 corrupted_store）
  failRead = true;
  await assert.rejects(() => radar.listBoundSites(), (err) => err?.code === "storage_io_error");
  failRead = false;

  // 2. 持续结构损坏返回 corrupted_store，普通 unbind 仍拒绝不写盘
  await assert.rejects(() => radar.listBoundSites(), (err) => err?.code === "corrupted_store");
  await assert.rejects(() => radar.unbindSite("https://valid-a.example.org"), (err) => err?.code === "corrupted_store");

  // 3. previewRepair 仅返回已清洗有效项与统计，绝不暴露原始坏记录或密钥
  const preview = await radar.previewRepair();
  assert.equal(preview.corrupted, true);
  assert.equal(preview.validSites.length, 2);
  assert.equal(preview.droppedCount, 2);
  assert.equal(preview.duplicateCount, 1);
  assert.equal(typeof preview.version, "string");
  assert.ok(preview.version.length > 0);
  const previewJson = JSON.stringify(preview);
  assert.equal(previewJson.includes(secretToken), false, "previewRepair must never leak raw corrupted record secrets");
  assert.equal(previewJson.includes("dropme"), false);

  // 4. 存储期间发生变化 -> applyRepair 必须抛 code="repair_stale" 且不覆盖
  rawRows.push({ broken: "mutated-during-preview" });
  await assert.rejects(
    () => radar.applyRepair({ version: preview.version, mode: "keep_valid" }),
    (err) => err?.code === "repair_stale"
  );

  // 5. 重新预览并执行 keep_valid 修复 -> 保留 2 条有效项、重排闹钟、修复后可正常解绑
  const freshPreview = await radar.previewRepair();
  assert.notEqual(freshPreview.version, preview.version);
  assert.equal(freshPreview.droppedCount, 3);
  const repaired = await radar.applyRepair({ version: freshPreview.version, mode: "keep_valid" });
  assert.equal(repaired.sites.length, 2);
  assert.equal(repaired.schedulePending, false);
  assert.equal(alarmScheduled, true);
  const afterList = await radar.listBoundSites();
  assert.deepEqual(afterList.map((s) => s.origin), ["https://valid-a.example.org", "https://valid-b.example.org"]);

  // 修复后普通 unbind 正常工作
  await radar.unbindSite("https://valid-a.example.org");
  assert.deepEqual((await radar.listBoundSites()).map((s) => s.origin), ["https://valid-b.example.org"]);

  // 6. reset_all 清空并清除闹钟
  const previewBeforeReset = await radar.previewRepair();
  const resetRes = await radar.applyRepair({ version: previewBeforeReset.version, mode: "reset_all" });
  assert.equal(resetRes.sites.length, 0);
  assert.equal(alarmScheduled, false);

  // 7. background.js 严格仅放行扩展内部 UI 调用修复与撤销对账操作
  const handler = createMessageHandler(ext, {}, radar);
  const invokeBg = (msg, sender) =>
    new Promise((resolve) => {
      handler(msg, sender, (resp) => resolve(resp));
    });
  for (const op of ["plan.bound_preview_repair", "plan.bound_apply_repair", "plan.bound_push_initial", "plan.reconcile_revocations"]) {
    const blocked = await invokeBg(
      { channel: "axon-web-bridge-v1", op },
      { id: "ext-repair-id", url: "https://gemini.google.com/app", frameId: 0 }
    );
    assert.equal(blocked.ok, false, `${op} must reject content script`);
    assert.equal(blocked.error.code, "forbidden_origin");
  }
  const okPreview = await invokeBg(
    { channel: "axon-web-bridge-v1", op: "plan.bound_preview_repair" },
    { id: "ext-repair-id", url: "chrome-extension://ext-repair-id/index.html", frameId: 0 }
  );
  assert.equal(okPreview.ok, true);
  assert.equal(okPreview.data.corrupted, false);
});

test("first-time bind splits preview from bind and push: zero orphan push when storage fails, explicit_bind + seq on push", async () => {
  let rows = [];
  let failSet = true;
  const pushes = [];
  const ext = {
    storage: {
      local: {
        async get() { return { [BOUND_PLAN_SITES_KEY]: structuredClone(rows) }; },
        async set(obj) {
          if (failSet) throw new Error("storage quota exceeded");
          rows = structuredClone(obj[BOUND_PLAN_SITES_KEY]);
        },
      },
    },
    permissions: { async contains() { return true; } },
    tabs: {
      async query() {
        return [{ id: 9, active: true, url: "https://relay-bind.example.org/panel", title: "Relay Bind" }];
      },
    },
    scripting: {
      async executeScript() {
        return [{
          result: {
            kind: "newapi_json",
            statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "Relay Bind" } },
            selfJson: { success: true, data: { quota: 20000000, used_quota: 5000000, group: "pro" } },
            url: "https://relay-bind.example.org/panel",
            title: "Relay Bind",
          },
        }];
      },
    },
    alarms: {
      async get() { return undefined; },
      create() {},
      async clear() { return true; },
    },
  };

  // 1. 只读预览采集绝不触发任何推送
  const preview = await previewPlanQuotaFromTab({
    ext,
    tabId: 9,
    tabUrl: "https://relay-bind.example.org/panel",
    tabTitle: "Relay Bind",
    nowMs: 1720000100000,
  });
  assert.equal(preview.ok, true);
  assert.equal(preview.provider_id, "webplan-relay-bind-example-org");
  assert.equal(pushes.length, 0);

  const radar = initPlanRadarSync(ext, {
    now: () => 1720000100000,
    executeCollector: async () => ({
      kind: "newapi_json",
      statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "Relay Bind" } },
      selfJson: { success: true, data: { quota: 20000000, used_quota: 5000000, group: "pro" } },
      url: "https://relay-bind.example.org/panel",
      title: "Relay Bind",
    }),
    pushPlanQuota: async (p) => {
      pushes.push(p);
      return { provider_id: p.provider_id, binding_id: "bind_desktop_001", updated_at_ms: 1720000100000 };
    },
  });

  // 2. bindSite 落盘失败 -> 零孤儿推送
  await assert.rejects(() =>
    radar.bindSite({
      id: preview.provider_id,
      origin: preview.origin,
      consoleUrl: preview.console_url,
      label: preview.label,
      adapterHint: preview.adapter_hint,
    })
  );
  assert.equal(pushes.length, 0, "failed bindSite must never produce an orphan desktop push");

  // 3. 落盘成功后再推送 -> 携带 explicit_bind: true 与 seq: 1，并落盘 desktop 签发的 binding_id
  failSet = false;
  await radar.bindSite({
    id: preview.provider_id,
    origin: preview.origin,
    consoleUrl: preview.console_url,
    label: preview.label,
    adapterHint: preview.adapter_hint,
  });
  const initPush = await radar.pushBoundSitePayload(preview.origin, preview.payload, { explicitBind: true });
  assert.equal(initPush.ok, true);
  assert.equal(pushes.length, 1);
  assert.equal(pushes[0].explicit_bind, true);
  assert.equal(pushes[0].seq, 1);
  assert.equal(initPush.binding_id, "bind_desktop_001");

  // 4. 后续常规同步自动携带 binding_id 与单调递增 seq: 2（不带 explicit_bind）
  const nextSync = await radar.syncBoundSiteByOrigin(preview.origin, { force: true, reason: "manual" });
  assert.equal(nextSync.ok, true);
  assert.equal(pushes.length, 2);
  assert.equal(pushes[1].binding_id, "bind_desktop_001");
  assert.equal(pushes[1].seq, 2);
  assert.equal("explicit_bind" in pushes[1], false);
});

test("bidirectional revocation negotiation, permission verification, old-desktop compatibility, and rebind isolation", async () => {
  // 1. api.js 协议白名单与 ackPlanRevocation / pushPlanQuota 校验
  assert.equal(ALLOWED_NATIVE_OPS.has("plan_sync.ack_revoke"), true);
  const cleanAck = sanitizePlanRevocationAck({
    binding_id: "bind_abc_1",
    provider_id: "webplan-relay-a",
    origin: "https://relay-a.example.org/billing?token=secret",
    revocation_version: 3,
    stopped: true,
    permission_state: "removed",
    cookie: "must-strip",
  });
  assert.deepEqual(cleanAck, {
    binding_id: "bind_abc_1",
    provider_id: "webplan-relay-a",
    origin: "https://relay-a.example.org",
    revocation_version: 3,
    stopped: true,
    permission_state: "removed",
  });

  const sentNative = [];
  const prevChrome = globalThis.chrome;
  const prevBrowser = globalThis.browser;
  globalThis.browser = undefined;
  globalThis.chrome = {
    runtime: {
      lastError: null,
      sendNativeMessage(_host, payload, cb) {
        sentNative.push(payload);
        cb({ v: 1, ok: true, data: { acknowledged: true } });
      },
    },
  };
  try {
    await ackPlanRevocation({
      binding_id: "bind_abc_1",
      provider_id: "webplan-relay-a",
      origin: "https://relay-a.example.org",
      revocation_version: 3,
      stopped: true,
      permission_state: "removed",
    });
    assert.equal(sentNative.length, 1);
    assert.equal(sentNative[0].op, "plan_sync.ack_revoke");
    assert.equal(sentNative[0].revocation_version, 3);
  } finally {
    globalThis.chrome = prevChrome;
    globalThis.browser = prevBrowser;
  }

  // 2. 扩展后台对账：旧桌面（无 plan_sync_v2）完全兼容不误删；新桌面停采+撤权复核+回执；重绑新 binding_id 不受旧撤销影响
  let rows = [
    {
      id: "webplan-relay-a",
      origin: "https://relay-a.example.org",
      consoleUrl: "https://relay-a.example.org/panel",
      label: "Relay A",
      adapterHint: "newapi",
      bindingId: "bind_old_a",
      syncSeq: 4,
    },
    {
      id: "webplan-relay-b",
      origin: "https://relay-b.example.org",
      consoleUrl: "https://relay-b.example.org/panel",
      label: "Relay B",
      adapterHint: "newapi",
      bindingId: "bind_new_b",
      syncSeq: 2,
    },
    {
      id: "webplan-relay-c",
      origin: "https://relay-c.example.org",
      consoleUrl: "https://relay-c.example.org/panel",
      label: "Relay C",
      adapterHint: "newapi",
      bindingId: "bind_old_c",
      syncSeq: 1,
    },
  ];
  const grantedOrigins = new Set([
    "https://relay-a.example.org/*",
    "https://relay-b.example.org/*",
    "https://relay-c.example.org/*",
  ]);
  const acks = [];
  let alarmActive = true;

  const ext = {
    storage: {
      local: {
        async get() { return { [BOUND_PLAN_SITES_KEY]: structuredClone(rows) }; },
        async set(obj) { rows = structuredClone(obj[BOUND_PLAN_SITES_KEY]); },
      },
    },
    permissions: {
      async contains({ origins }) {
        return origins.every((o) => grantedOrigins.has(o));
      },
      async remove({ origins }) {
        // relay-a: 撤权成功；relay-c: 模拟浏览器返回 false 仍保留权限
        for (const o of origins) {
          if (o === "https://relay-c.example.org/*") return false;
          grantedOrigins.delete(o);
        }
        return true;
      },
    },
    tabs: {
      async query() {
        return [{ id: 55, active: true, url: "https://relay-b.example.org/panel", title: "Relay B" }];
      },
    },
    alarms: {
      async get() { return alarmActive ? { periodInMinutes: 5 } : undefined; },
      create() { alarmActive = true; },
      async clear() { alarmActive = false; return true; },
    },
  };

  let dashPayload = { capabilities: {}, plan_revocations: [{ binding_id: "bind_old_a", origin: "https://relay-a.example.org", revocation_version: 1 }] };
  let pushShouldRevoke = false;

  const radar = initPlanRadarSync(ext, {
    now: () => 1720000200000,
    getDashboard: async () => dashPayload,
    ackPlanRevocation: async (ack) => {
      acks.push(ack);
      return { ok: true };
    },
    executeCollector: async () => ({
      kind: "newapi_json",
      statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "Relay B" } },
      selfJson: { success: true, data: { quota: 10000000, used_quota: 5000000, group: "pro" } },
      url: "https://relay-b.example.org/panel",
      title: "Relay B",
    }),
    pushPlanQuota: async () => {
      if (pushShouldRevoke) {
        throw Object.assign(new Error("该绑定已被桌面端撤销"), {
          code: "binding_revoked",
          revocation_version: 9,
          binding_id: "bind_new_b",
        });
      }
      return { provider_id: "webplan-relay-b", binding_id: "bind_new_b", updated_at_ms: 1720000200000 };
    },
  });

  // 2A. 旧桌面无 capabilities.plan_sync_v2 -> 保持兼容，不删除也不回执
  const legacyRes = await radar.reconcileRevocations();
  assert.equal(legacyRes.supported, false);
  assert.equal(rows.length, 3);
  assert.equal(acks.length, 0);

  // 2B. 新桌面下发 3 条撤销：relay-a 命中且撤权成功；relay-b 为旧 binding_id 不得误伤新绑定；relay-c 命中但撤权失败需诚实报告 retained
  dashPayload = {
    capabilities: { plan_sync_v2: true },
    plan_revocations: [
      { binding_id: "bind_old_a", provider_id: "webplan-relay-a", origin: "https://relay-a.example.org", revocation_version: 5 },
      { binding_id: "bind_stale_b", provider_id: "webplan-relay-b", origin: "https://relay-b.example.org", revocation_version: 6 },
      { binding_id: "bind_old_c", provider_id: "webplan-relay-c", origin: "https://relay-c.example.org", revocation_version: 7 },
    ],
  };
  const v2Res = await radar.reconcileRevocations();
  assert.equal(v2Res.supported, true);
  assert.equal(v2Res.processed, 3);
  assert.equal(v2Res.acknowledged, 3);
  assert.deepEqual(rows.map((r) => r.origin), ["https://relay-b.example.org"]);
  assert.equal(grantedOrigins.has("https://relay-a.example.org/*"), false);
  assert.equal(grantedOrigins.has("https://relay-b.example.org/*"), true, "active rebound site must keep permission");
  assert.equal(grantedOrigins.has("https://relay-c.example.org/*"), true);

  assert.equal(acks[0].binding_id, "bind_old_a");
  assert.equal(acks[0].stopped, true);
  assert.equal(acks[0].permission_state, "removed");
  assert.equal(acks[1].binding_id, "bind_stale_b");
  assert.equal(acks[1].stopped, true);
  assert.equal(acks[1].permission_state, "shared");
  assert.equal(acks[2].binding_id, "bind_old_c");
  assert.equal(acks[2].stopped, true);
  assert.equal(acks[2].permission_state, "retained");

  // 2C. 推送收到 code="binding_revoked" 时立即本地停采、移除记录、清闹钟、撤权并回执
  pushShouldRevoke = true;
  const revokedPush = await radar.syncBoundSiteByOrigin("https://relay-b.example.org", { force: true, reason: "manual" });
  assert.equal(revokedPush.ok, false);
  assert.equal(revokedPush.reason, "binding_revoked");
  assert.equal(revokedPush.permissionState, "removed");
  assert.equal(rows.length, 0);
  assert.equal(alarmActive, false);
  assert.equal(acks.length, 4);
  assert.equal(acks[3].binding_id, "bind_new_b");
  assert.equal(acks[3].revocation_version, 9);
  assert.equal(acks[3].stopped, true);
  assert.equal(acks[3].permission_state, "removed");
});

test("applyRepair invalidates in-flight tickets and revocation reports remove_failed & shared Google host accurately", async () => {
  // 1. applyRepair 使进行中的旧同步票据全部失效，防止迟到采集结果覆盖修复后记录
  let rows = [
    {
      id: "webplan-alpha",
      origin: "https://alpha.example.org",
      consoleUrl: "https://alpha.example.org/panel",
      label: "Alpha",
      adapterHint: "newapi",
    },
  ];
  let enterCollect, releaseCollect;
  const collectEntered = new Promise((r) => { enterCollect = r; });
  const collectDone = new Promise((r) => { releaseCollect = r; });
  let pushCount = 0;

  const ext = {
    storage: {
      local: {
        async get() { return { [BOUND_PLAN_SITES_KEY]: structuredClone(rows) }; },
        async set(obj) { rows = structuredClone(obj[BOUND_PLAN_SITES_KEY]); },
      },
    },
    permissions: {
      async contains() { return true; },
      async remove() { return true; }, // 返回 true 但 contains 仍返回 true -> remove_failed
    },
    tabs: {
      async query() {
        return [{ id: 1, active: true, url: "https://alpha.example.org/panel", title: "Alpha" }];
      },
    },
    alarms: {
      async get() { return { periodInMinutes: 5 }; },
      create() {},
      async clear() { return true; },
    },
  };

  const acks = [];
  const radar = initPlanRadarSync(ext, {
    now: () => 1720000300000,
    ackPlanRevocation: async (ack) => {
      acks.push(ack);
      return { ok: true };
    },
    executeCollector: async () => {
      enterCollect();
      await collectDone;
      return {
        kind: "newapi_json",
        statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "Alpha" } },
        selfJson: { success: true, data: { quota: 10000000, used_quota: 1000000, group: "pro" } },
        url: "https://alpha.example.org/panel",
        title: "Alpha",
      };
    },
    pushPlanQuota: async (p) => {
      pushCount += 1;
      return { provider_id: p.provider_id, updated_at_ms: 1720000300000 };
    },
  });

  const inFlight = radar.syncBoundSiteByOrigin("https://alpha.example.org", { force: true, reason: "manual" });
  await collectEntered;
  const preview = await radar.previewRepair();
  await radar.applyRepair({ version: preview.version, mode: "keep_valid" });
  releaseCollect();
  const inFlightRes = await inFlight;
  assert.equal(pushCount, 0, "in-flight sync ticket must be invalidated by applyRepair before push");
  assert.equal(inFlightRes.reason, "unbound_during_sync");

  // 2. remove 返回 true 但 contains 仍为 true -> remove_failed；共用 Google 宿主权限 -> shared（绝不误删）
  const revRes = await radar.reconcileRevocations({
    capabilities: { plan_sync_v2: true },
    plan_revocations: [
      { provider_id: "webplan-alpha", origin: "https://alpha.example.org", revocation_version: 1 },
      { provider_id: "webplan-google", origin: "https://gemini.google.com", revocation_version: 2 },
    ],
  });
  assert.equal(revRes.processed, 2);
  assert.equal(acks.length, 2);
  assert.equal(acks[0].permission_state, "remove_failed");
  assert.equal(acks[1].permission_state, "shared");
});

test("plan-local-relay supports 48-char boundary and full bind -> push -> revoke lifecycle", async () => {
  const exact48 = `plan-${"r".repeat(43)}`;
  const over49 = `plan-${"r".repeat(44)}`;
  assert.equal(exact48.length, 48);
  assert.equal(over49.length, 49);

  // sanitizeBoundPlanSite 保留合法 plan-（含 48 字符上限）并拒绝越界 49 字符
  const kept48 = sanitizeBoundPlanSite({
    id: exact48,
    origin: "https://relay-48.example.org",
    consoleUrl: "https://relay-48.example.org/panel",
    label: "Relay 48",
    bindingId: "bind_48",
    syncSeq: 5,
  });
  assert.equal(kept48.id, exact48);
  assert.equal(kept48.bindingId, "bind_48");
  assert.equal(kept48.syncSeq, 5);

  const fallback49 = sanitizeBoundPlanSite({
    id: over49,
    origin: "https://relay-49.example.org",
    consoleUrl: "https://relay-49.example.org/panel",
    label: "Relay 49",
  });
  assert.notEqual(fallback49.id, over49);

  // plan-local-relay 完整生命周期：绑定 -> 首次推送 -> 增量同步（保留 binding_id 与单调 seq）-> 撤销停采回执
  let rows = [];
  const grantedOrigins = new Set(["http://127.0.0.1:8787/*"]);
  const pushes = [];
  const acks = [];
  let alarmActive = false;

  const ext = {
    storage: {
      local: {
        async get() { return { [BOUND_PLAN_SITES_KEY]: structuredClone(rows) }; },
        async set(obj) { rows = structuredClone(obj[BOUND_PLAN_SITES_KEY]); },
      },
    },
    permissions: {
      async contains({ origins }) { return origins.every((o) => grantedOrigins.has(o)); },
      async remove({ origins }) {
        for (const o of origins) grantedOrigins.delete(o);
        return true;
      },
    },
    tabs: {
      async query() {
        return [{ id: 101, active: true, url: "http://127.0.0.1:8787/console", title: "Local Relay" }];
      },
    },
    alarms: {
      async get() { return alarmActive ? { periodInMinutes: 5 } : undefined; },
      create() { alarmActive = true; },
      async clear() { alarmActive = false; return true; },
    },
  };

  const radar = initPlanRadarSync(ext, {
    now: () => 1720000400000,
    ackPlanRevocation: async (rawAck) => {
      const cleanAck = sanitizePlanRevocationAck(rawAck);
      acks.push(cleanAck);
      return { ok: true };
    },
    executeCollector: async () => ({
      kind: "newapi_json",
      statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "Local Relay" } },
      selfJson: { success: true, data: { quota: 15000000, used_quota: 5000000, group: "dev" } },
      url: "http://127.0.0.1:8787/console",
      title: "Local Relay",
    }),
    pushPlanQuota: async (rawPayload) => {
      const cleanPayload = sanitizePlanPushPayload(rawPayload);
      pushes.push(cleanPayload);
      return {
        provider_id: cleanPayload.provider_id,
        binding_id: "bind_local_relay_1",
        updated_at_ms: 1720000400000,
      };
    },
  });

  // 1. 绑定
  const bound = await radar.bindSite({
    id: "plan-local-relay",
    origin: "http://127.0.0.1:8787",
    consoleUrl: "http://127.0.0.1:8787/console",
    label: "Local Relay",
    adapterHint: "newapi",
  });
  assert.equal(bound.site.id, "plan-local-relay");
  assert.equal(rows[0].id, "plan-local-relay");

  // 2. 首次推送 -> seq: 1, explicit_bind: true
  const initPayload = sanitizePlanPushPayload({
    provider_id: "plan-local-relay",
    label: "Local Relay",
    source_host: "127.0.0.1",
    console_url: "http://127.0.0.1:8787/console",
    windows: [{ label: "5h 窗口", used_percent: 25 }],
  });
  const initRes = await radar.pushBoundSitePayload("http://127.0.0.1:8787", initPayload, { explicitBind: true });
  assert.equal(initRes.ok, true);
  assert.equal(initRes.binding_id, "bind_local_relay_1");
  assert.equal(pushes.length, 1);
  assert.equal(pushes[0].provider_id, "plan-local-relay");
  assert.equal(pushes[0].explicit_bind, true);
  assert.equal(pushes[0].seq, 1);

  // 3. 常规增量推送 -> 保留 plan-local-relay、binding_id、单调递增 seq: 2
  const nextPayload = sanitizePlanPushPayload({
    provider_id: "plan-local-relay",
    label: "Local Relay",
    source_host: "127.0.0.1",
    console_url: "http://127.0.0.1:8787/console",
    windows: [{ label: "5h 窗口", used_percent: 40 }],
  });
  const syncRes = await radar.pushBoundSitePayload("http://127.0.0.1:8787", nextPayload, { explicitBind: false });
  assert.equal(syncRes.ok, true);
  assert.equal(pushes.length, 2);
  assert.equal(pushes[1].provider_id, "plan-local-relay");
  assert.equal(pushes[1].binding_id, "bind_local_relay_1");
  assert.equal(pushes[1].seq, 2);
  assert.equal(pushes[1].explicit_bind, false);

  // 4. 撤销 -> 移除绑定、关闭闹钟、撤权并发送携带 plan-local-relay 的回执
  const revRes = await radar.reconcileRevocations({
    capabilities: { plan_sync_v2: true },
    plan_revocations: [
      {
        binding_id: "bind_local_relay_1",
        provider_id: "plan-local-relay",
        origin: "http://127.0.0.1:8787",
        revocation_version: 2,
      },
    ],
  });
  assert.equal(revRes.processed, 1);
  assert.equal(revRes.acknowledged, 1);
  assert.equal(rows.length, 0);
  assert.equal(alarmActive, false);
  assert.deepEqual(acks, [
    {
      binding_id: "bind_local_relay_1",
      provider_id: "plan-local-relay",
      origin: "http://127.0.0.1:8787",
      revocation_version: 2,
      stopped: true,
      permission_state: "removed",
    },
  ]);
});
