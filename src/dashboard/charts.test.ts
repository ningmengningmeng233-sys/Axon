import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import {
  aggregateDailyEntries,
  areaTrendChart,
  areaTrendChartSvg,
  barsChartSvg,
  buildPatchedDailyEntries,
  candleChart,
  candleChartSvg,
  canonicalModelKey,
  clampDaily,
  computeHeatmapIntensities,
  contribHeatmap,
  dailyBarsChart,
  displayColor,
  heatmapSvg,
  mergeModelUsageItems,
  modelColor,
  movingAverageSeries,
  rollingYearHeatmap,
  statCardColumnWidths,
} from './charts.ts';
import type { DailyChartEntry } from './charts.ts';
import { createEmptyMonitorSnapshot, type FingerprintReport, type LimitProviderStatus, type SpeedTestReport, type BridgeQuizReport } from '../shared/ipc.ts';
import {
  buildStructuredVerifyChecks,
  copyClipboardText,
  createFingerprintController,
  formatSpeedComparisonMarkdown,
  isRankableSpeedReport,
  rankSpeedTestReports,
  renderStructuredChecksHtml,
  shouldPromoteSpeedResult,
  speedTimelineSvg,
} from './fingerprint_view.ts';
import {
  buildBridgeItemChecks,
  renderBridgeReportCard,
  resolveBridgeLimitationNote,
} from './bridge_fp_view.ts';
import {
  buildDashboardErrorBannerModel,
  buildLimitCardErrorHint,
} from './main.ts';

const SAMPLE_SERIES: DailyChartEntry[] = [
  {
    date: '2026-11-20',
    tokens: 12000,
    cost: 0.42,
    perClient: {
      claude: { tokens: 8000, cost: 0.3 },
      'antigravity-cli': { tokens: 4000, cost: 0.12 },
    },
    perModel: {
      'claude-sonnet-4-5': { tokens: 8000, cost: 0.3 },
      'gemini-2.5-pro': { tokens: 4000, cost: 0.12 },
    },
  },
  {
    date: '2026-11-21',
    tokens: 24000,
    cost: 0.96,
    perClient: {
      antigravity: { tokens: 16000, cost: 0.64 },
      codex: { tokens: 8000, cost: 0.32 },
    },
    perModel: {
      'gemini-2.5-pro': { tokens: 16000, cost: 0.64 },
      'gpt-5.1-codex': { tokens: 8000, cost: 0.32 },
    },
  },
  {
    date: '2026-11-22',
    tokens: 6000,
    cost: 0.18,
    perClient: {
      ollama: { tokens: 6000, cost: 0.18 },
    },
    perModel: {
      'qwen3:32b': { tokens: 6000, cost: 0.18 },
    },
  },
  {
    date: '2026-11-23',
    tokens: 32000,
    cost: 1.24,
    perClient: {
      claude: { tokens: 20000, cost: 0.8 },
      lingoball: { tokens: 12000, cost: 0.44 },
    },
    perModel: {
      'claude-sonnet-4-5': { tokens: 20000, cost: 0.8 },
      'deepseek-r1': { tokens: 12000, cost: 0.44 },
    },
  },
];

test('dailyBarsChart & barsChartSvg fold antigravity-cli alias and generate stacked bars with crosshair', () => {
  const model = dailyBarsChart(SAMPLE_SERIES, {
    width: 720,
    height: 260,
    stackBy: 'client',
    metric: 'tokens',
  });

  assert.equal(model.bars.length, 4);
  assert.equal(model.keys.includes('antigravity-cli'), false);
  assert.equal(model.keys.includes('antigravity'), true);
  assert.equal(model.bars[0].total, 12000);
  assert.equal(model.bars[3].total, 32000);

  const svg = barsChartSvg(model, { yTicks: 4 });
  assert.match(svg, /class="dash-chart"/);
  assert.match(svg, /class="bar-stack"/);
  assert.match(svg, /class="bar-seg"/);
  assert.match(svg, /class="bar-hover"/);
  assert.match(svg, /class="chart-crosshair"/);

  const modelStack = dailyBarsChart(SAMPLE_SERIES, { stackBy: 'model', metric: 'cost' });
  assert.equal(modelStack.keys.includes('claude-sonnet-4-5'), true);
  assert.ok(Math.abs(modelStack.bars[3].total - 1.24) < 1e-6);
});

test('candleChart & candleChartSvg aggregate OHLC buckets and render wicks and bodies', () => {
  const model = candleChart(SAMPLE_SERIES, {
    width: 720,
    height: 260,
    metric: 'tokens',
    bucketDays: 2,
  });

  assert.equal(model.candles.length, 2);
  const first = model.candles[0];
  const second = model.candles[1];
  assert.equal(first.open, 12000);
  assert.equal(first.close, 24000);
  assert.equal(first.high, 24000);
  assert.equal(first.low, 12000);
  assert.equal(first.up, true);

  assert.equal(second.open, 6000);
  assert.equal(second.close, 32000);
  assert.equal(second.up, true);

  const svg = candleChartSvg(model, { yTicks: 4 });
  assert.match(svg, /class="candle-stack"/);
  assert.match(svg, /class="candle-wick candle-wick-high candle-up"/);
  assert.match(svg, /class="candle-body candle-up"/);
  assert.match(svg, /class="chart-crosshair"/);
});

test('areaTrendChart computes MA7 trailing average and areaTrendChartSvg renders curve, gradient and peak', () => {
  const model = areaTrendChart(SAMPLE_SERIES, {
    width: 900,
    height: 320,
    metric: 'tokens',
    maWindow: 7,
  });

  assert.equal(model.points.length, 4);
  assert.equal(model.maPoints.length, 4);
  assert.deepEqual(
    movingAverageSeries([12000, 24000, 6000, 32000], 7),
    [12000, 18000, 14000, 18500],
  );
  assert.deepEqual(
    model.maPoints.map((p) => p.value),
    [12000, 18000, 14000, 18500],
  );
  assert.equal(model.peakIndex, 3);
  assert.equal(model.peak?.value, 32000);
  assert.match(model.linePath, /^M/);
  assert.match(model.linePath, /C/);
  assert.match(model.maPath, /^M/);
  assert.match(model.areaPath, /Z$/);

  const svg = areaTrendChartSvg(model, {
    yTicks: 4,
    formatTick: (v) => String(Math.round(v)),
  });
  assert.match(svg, /class="dash-chart dash-area-chart"/);
  assert.match(svg, /class="area-fill"/);
  assert.match(svg, /class="area-line"/);
  assert.match(svg, /class="area-ma-line"/);
  assert.match(svg, /class="area-peak"/);
  assert.match(svg, /每日走势/);
  assert.match(svg, /7 日均线/);
  assert.match(svg, /class="chart-crosshair"/);
});

test('areaTrendChart handles single-day and empty data without NaN', () => {
  const single = areaTrendChart([{ date: '2026-11-23', tokens: 5000, cost: 0.2 }], { metric: 'tokens' });
  assert.equal(single.points.length, 1);
  assert.equal(single.maPoints.length, 1);
  assert.equal(single.peak?.value, 5000);
  assert.ok(!Number.isNaN(single.points[0].x));
  assert.match(areaTrendChartSvg(single), /class="area-line"/);

  const empty = areaTrendChart([]);
  assert.equal(empty.points.length, 0);
  assert.equal(empty.linePath, '');
  assert.equal(empty.areaPath, '');
  assert.match(areaTrendChartSvg(empty), /dash-chart--empty/);
});

test('rollingYearHeatmap & heatmapSvg generate 370-day grid with spotlightMask and glow filter', () => {
  const heat = rollingYearHeatmap(SAMPLE_SERIES, {
    endDate: '2026-11-23',
    daysWindow: 370,
    cell: 11,
    gap: 3,
  });

  assert.ok(heat.cells.length >= 370);
  assert.ok(heat.weeks >= 52);
  assert.ok(heat.monthLabels.length >= 11);

  const peakCell = heat.cells.find((c) => c.date === '2026-11-23');
  if (!peakCell) throw new Error('expected peakCell for 2026-11-23');
  assert.equal(peakCell.intensity, 4);

  const svg = heatmapSvg(heat, {
    glowFilterId: 'dashHeatGlow',
    spotlightId: 'dashHeatmapSpotlight',
    spotlightRadius: 86,
  });
  assert.match(svg, /id="dashHeatGlow"/);
  assert.match(svg, /feDropShadow/);
  assert.match(svg, /id="dashHeatmapSpotlightGradient"/);
  assert.match(svg, /id="dashHeatmapSpotlightMask"/);
  assert.match(svg, /class="heat-bright-layer" mask="url\(#dashHeatmapSpotlightMask\)"/);
  assert.match(svg, /data-d="2026-11-23"/);
});

test('aggregateDailyEntries merges week/month buckets with summed tokens, cost, perClient and perModel', () => {
  const day = aggregateDailyEntries(SAMPLE_SERIES, 'day');
  assert.equal(day.length, 4);
  assert.equal(day[0].date, '2026-11-20');
  assert.notEqual(day, SAMPLE_SERIES);

  // 2026-11-20/22 (Fri/Sun) belong to the week starting Monday 2026-11-16,
  // 2026-11-23 (Mon) starts a fresh week 2026-11-23.
  const week = aggregateDailyEntries(SAMPLE_SERIES, 'week');
  assert.deepEqual(week.map((w) => w.date), ['2026-11-16', '2026-11-23']);
  assert.equal(week[0].tokens, 12000 + 24000 + 6000);
  assert.equal(week[1].tokens, 32000);
  assert.ok(Math.abs(week[0].cost - (0.42 + 0.96 + 0.18)) < 1e-9);

  assert.equal(week[0].perClient?.claude.tokens, 8000);
  assert.equal(week[0].perClient?.['antigravity-cli'].tokens, 4000);
  assert.equal(week[0].perClient?.antigravity.tokens, 16000);
  assert.equal(week[0].perClient?.codex.tokens, 8000);
  assert.equal(week[0].perClient?.ollama.tokens, 6000);
  assert.equal(week[0].perModel?.['gemini-2.5-pro'].tokens, 4000 + 16000);
  assert.equal(week[1].perClient?.lingoball.tokens, 12000);

  const month = aggregateDailyEntries(SAMPLE_SERIES, 'month');
  assert.deepEqual(month.map((m) => m.date), ['2026-11']);
  assert.equal(month[0].tokens, 74000);
  assert.ok(Math.abs(month[0].cost - 2.8) < 1e-9);
  assert.equal(month[0].perModel?.['claude-sonnet-4-5'].tokens, 8000 + 20000);
  assert.equal(month[0].perModel?.['deepseek-r1'].tokens, 12000);

  const shuffled = aggregateDailyEntries([...SAMPLE_SERIES].reverse(), 'week');
  assert.deepEqual(shuffled.map((w) => w.date), ['2026-11-16', '2026-11-23']);
});

test('empty state rendering and helpers behave safely without NaN or crashes', () => {
  const emptyBars = dailyBarsChart([]);
  const emptyBarsSvg = barsChartSvg(emptyBars);
  assert.match(emptyBarsSvg, /dash-chart--empty/);
  assert.match(emptyBarsSvg, /暂无该周期的用量趋势数据/);

  const emptyCandles = candleChart([]);
  const emptyCandlesSvg = candleChartSvg(emptyCandles);
  assert.match(emptyCandlesSvg, /dash-chart--empty/);

  const emptyHeat = contribHeatmap(computeHeatmapIntensities([]));
  const emptyHeatSvg = heatmapSvg(emptyHeat);
  assert.match(emptyHeatSvg, /dash-chart--empty/);
  assert.match(emptyHeatSvg, /暂无 370 天活跃热力数据/);

  assert.equal(clampDaily(SAMPLE_SERIES, 2).length, 2);
  assert.equal(clampDaily(SAMPLE_SERIES, 'all').length, 4);
  assert.match(displayColor('#000000'), /^rgb\(/);
  assert.match(modelColor('claude-sonnet-4-5'), /^#/);

  const widths = statCardColumnWidths([60, 80, 120, 70], { totalWidth: 400, minWidth: 70, safety: 8 });
  assert.equal(widths.length, 4);
  const sum = widths.reduce((a, b) => a + b, 0);
  assert.ok(Math.abs(sum - 400) < 0.2);
});

test('clampDaily filters strictly by calendar days rather than array slice', () => {
  const sparse: DailyChartEntry[] = [
    { date: '2026-10-01', tokens: 5000, cost: 0.2 },
    { date: '2026-11-20', tokens: 8000, cost: 0.3 },
    { date: '2026-11-23', tokens: 9000, cost: 0.4 },
  ];
  const last7 = clampDaily(sparse, 7, '2026-11-23');
  assert.deepEqual(
    last7.map((d) => d.date),
    ['2026-11-20', '2026-11-23'],
  );
  assert.deepEqual(clampDaily(sparse, 7, '2026-12-09'), []);
  assert.equal(clampDaily(sparse, 'all', '2026-12-09').length, 3);
});

test('buildPatchedDailyEntries patches live today tokens/cost and client breakdown into today bucket', () => {
  const snap = createEmptyMonitorSnapshot('CNY');
  snap.daily_history = [
    {
      date: '2026-12-07',
      weekday: 1,
      total_tokens: 1000,
      input_tokens: 800,
      output_tokens: 200,
      cache_read_tokens: 0,
      cost_usd: 0.1,
      message_count: 2,
      by_client: { claude: 1000 },
      by_client_cost: { claude: 0.1 },
    },
    {
      date: '2026-12-08',
      weekday: 2,
      total_tokens: 2000,
      input_tokens: 1500,
      output_tokens: 500,
      cache_read_tokens: 0,
      cost_usd: 0.2,
      message_count: 4,
      by_client: { claude: 2000 },
      by_client_cost: { claude: 0.2 },
    },
  ];
  snap.periods.today = {
    period: 'today',
    total_tokens: 5000,
    input_tokens: 3500,
    output_tokens: 1500,
    cache_read_tokens: 0,
    reasoning_tokens: 0,
    cost_usd: 0.55,
    message_count: 8,
    cache_hit_ratio: 0,
    clients: [
      {
        id: 'claude',
        label: 'Claude Code',
        input_tokens: 3500,
        output_tokens: 1500,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
        total_tokens: 5000,
        cost_usd: 0.55,
        message_count: 8,
        ms_per_1k_tokens: null,
        source: 'tokscale',
        models: [
          {
            model: 'claude-sonnet-4-5',
            provider: 'anthropic',
            client_id: 'claude',
            input_tokens: 3500,
            output_tokens: 1500,
            cache_read_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 5000,
            cost_usd: 0.55,
            message_count: 8,
            ms_per_1k_tokens: null,
          },
        ],
      },
    ],
    models: [],
  };

  const patched = buildPatchedDailyEntries(snap, '2026-12-08');
  assert.equal(patched.length, 2);
  assert.equal(patched[1].tokens, 5000);
  assert.ok(Math.abs(patched[1].cost - 0.55) < 1e-6);
  assert.equal(patched[1].perClient?.claude.tokens, 5000);

  const appended = buildPatchedDailyEntries(snap, '2026-12-09');
  assert.equal(appended.length, 3);
  assert.equal(appended[2].date, '2026-12-09');
  assert.equal(appended[2].tokens, 5000);
});

test('areaTrendChart & movingAverageSeries clamp >= 0 and never overshoot below baselineY', () => {
  const ma = movingAverageSeries([-50, 100, -10, 0], 3);
  assert.ok(ma.every((v) => v >= 0));

  const spiky: DailyChartEntry[] = [
    { date: '2026-11-20', tokens: 100000, cost: 2.0 },
    { date: '2026-11-21', tokens: 0, cost: 0 },
    { date: '2026-11-22', tokens: -250, cost: -0.5 },
    { date: '2026-11-23', tokens: 90000, cost: 1.8 },
    { date: '2026-11-24', tokens: 0, cost: 0 },
  ];
  const model = areaTrendChart(spiky, { width: 600, height: 220, metric: 'tokens' });
  const baselineY = model.plot.y + model.plot.h;

  for (const p of model.points) {
    assert.ok(p.value >= 0);
    assert.ok(p.y <= baselineY + 1e-6);
    assert.ok(p.y >= model.plot.y - 1e-6);
  }
  for (const p of model.maPoints) {
    assert.ok(p.value >= 0);
    assert.ok(p.y <= baselineY + 1e-6);
  }
  for (const pathStr of [model.linePath, model.maPath]) {
    const coords = [...pathStr.matchAll(/[MC]\s*([-\d.]+),([-\d.]+)|([-\d.]+),([-\d.]+)/g)];
    for (const m of coords) {
      const y = Number(m[2] ?? m[4]);
      assert.ok(y <= baselineY + 0.01, `SVG path Y ${y} dipped below baseline ${baselineY}`);
      assert.ok(y >= model.plot.y - 0.01, `SVG path Y ${y} exceeded top ${model.plot.y}`);
    }
  }
});

test('candleChart groups sparse entries by natural calendar days and areaTrendChartSvg syncs legend labels', () => {
  const sparse: DailyChartEntry[] = [
    { date: '2026-11-01', tokens: 1000, cost: 0.1 },
    { date: '2026-11-10', tokens: 2000, cost: 0.2 },
    { date: '2026-11-11', tokens: 4000, cost: 0.4 },
  ];
  const candles = candleChart(sparse, { bucketDays: 7, metric: 'tokens' });
  assert.equal(candles.candles.length, 2);
  assert.equal(candles.candles[0].key, '2026-11-01');
  assert.equal(candles.candles[1].key, '2026-11-10');
  assert.equal(candles.candles[1].endKey, '2026-11-11');

  const area = areaTrendChart(sparse, { metric: 'cost' });
  const svg = areaTrendChartSvg(area, { seriesLabel: '每周费用', maLabel: '7 周均值（费用）' });
  assert.match(svg, /每周费用/);
  assert.match(svg, /7 周均值（费用）/);
  assert.doesNotMatch(svg, /7 日均线/);

  const heatSvg = heatmapSvg(rollingYearHeatmap(sparse, { endDate: '2026-11-11' }));
  assert.match(heatSvg, /max-width:\s*100%/);
});

test('canonicalModelKey and mergeModelUsageItems normalize duplicate same-origin model names', () => {
  assert.equal(canonicalModelKey('zhipu/deepseek-flash', 'zhipu'), 'deepseek-flash');
  assert.equal(canonicalModelKey('zhipu:DeepSeek-Flash', 'zhipu'), 'deepseek-flash');
  assert.equal(canonicalModelKey('qwen3:32b', 'ollama'), 'qwen3:32b');

  const merged = mergeModelUsageItems([
    {
      model: 'zhipu/deepseek-flash',
      provider: 'zhipu',
      client_id: 'zcode',
      input_tokens: 1000,
      output_tokens: 200,
      cache_read_tokens: 100,
      reasoning_tokens: 0,
      total_tokens: 1300,
      cost_usd: 0.12,
      message_count: 3,
      ms_per_1k_tokens: 400,
    },
    {
      model: 'deepseek-flash',
      provider: 'zhipu',
      client_id: 'zcode',
      input_tokens: 2000,
      output_tokens: 400,
      cache_read_tokens: 300,
      reasoning_tokens: 0,
      total_tokens: 2700,
      cost_usd: 0.28,
      message_count: 5,
      ms_per_1k_tokens: 500,
    },
  ]);

  assert.equal(merged.length, 1);
  assert.equal(merged[0].model, 'deepseek-flash');
  assert.equal(merged[0].total_tokens, 4000);
  assert.ok(Math.abs(merged[0].cost_usd - 0.4) < 1e-6);
  assert.equal(merged[0].message_count, 8);
});

test('Track 2D dashboard contracts: Glisse, zero Emoji, units, range=all, cache hit rate, and relay ID isolation', () => {
  const root = new URL('../../', import.meta.url);
  const dashHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const dashCss = readFileSync(new URL('src/dashboard/dashboard.css', root), 'utf8');
  const dashMain = readdirSync(new URL('src/dashboard', root))
    .filter((n) => n.endsWith('.ts') && !n.endsWith('.test.ts'))
    .sort()
    .map((n) => readFileSync(new URL(`src/dashboard/${n}`, root), 'utf8'))
    .join('\n');
  const fpSrc = readFileSync(new URL('src/dashboard/fingerprint_view.ts', root), 'utf8');
  const bfpSrc = readFileSync(new URL('src/dashboard/bridge_fp_view.ts', root), 'utf8');

  const emojiRe = /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}\u{2B50}]/u;
  for (const [name, src] of [
    ['dashboard.html', dashHtml],
    ['dashboard/main.ts', dashMain],
    ['fingerprint_view.ts', fpSrc],
    ['bridge_fp_view.ts', bfpSrc],
  ] as const) {
    assert.equal(emojiRe.test(src), false, `${name} must not contain decorative/structural Emoji`);
    assert.doesNotMatch(src, /急停/, `${name} must not contain 急停`);
  }

  assert.match(dashHtml, /<title>智枢 试验版 · 使用仪表板<\/title>/);
  assert.match(
    dashHtml,
    /<link\s+rel="stylesheet"\s+href="\/src\/shared\/glisse\.css"\s*\/>\s*<link\s+rel="stylesheet"\s+href="\/src\/dashboard\/dashboard\.css"\s*\/>/,
  );
  assert.doesNotMatch(dashCss, /@import\s+["']\.\.\/shared\/glisse\.css["']/);
  assert.match(dashCss, /\.dash-pane\s*\{[^}]*max-width:\s*1380px;[^}]*margin-inline:\s*auto/);
  assert.doesNotMatch(dashCss, /html,\s*body\s*\{[^}]*user-select:\s*none/);
  assert.doesNotMatch(dashCss, /line-height:\s*20px/);
  assert.match(dashCss, /\.fp-gg\s*\{[^}]*repeat\(auto-fit/);
  assert.match(dashCss, /html\[data-surface-style="glass"\]\s+\.dash-shell\s*\{[^}]*border-radius:\s*8px/);
  assert.match(dashCss, /html\[data-surface-style="glass"\]\s+\.dash-shell\s*\{[^}]*backdrop-filter:\s*none/);

  assert.match(dashMain, /computePeriodComparison\([^)]*'all'/);
  assert.match(dashMain, /computeCacheHitRate\(/);
  assert.match(dashMain, /formatWorkspaceProjectName\(/);
  assert.match(dashMain, /middleEllipsisModel\(/);
  assert.match(dashMain, /initGlisseGlass\(/);
  assert.match(dashMain, /beforeunload/);
  assert.match(dashMain, /periods\.all\.cost_usd/);
  assert.match(dashMain, /usd_to_cny/);
  assert.match(dashMain, /智枢帮你省下[\s\S]{0,80}Tokens/);

  assert.match(fpSrc, /computeCacheHitRate\(/);
  assert.match(bfpSrc, /renderIconHtml\(/);
  assert.doesNotMatch(fpSrc, /as unknown as/);
  assert.match(bfpSrc, /if \(!ok\) \{\s*showToast/);

  // Verify fingerprint_view clears activeSavedRelayId on openOauthRelay, pickModel, fpModel input, and empty fpApiKey
  assert.match(fpSrc, /openOauthRelay[\s\S]{0,400}activeSavedRelayId\s*=\s*''/);
  assert.match(fpSrc, /pickModel[\s\S]{0,400}activeSavedRelayId\s*=\s*''/);
  assert.match(fpSrc, /'fpModel'[\s\S]{0,200}activeSavedRelayId\s*=\s*''/);
  assert.match(fpSrc, /'fpApiKey'[\s\S]{0,260}activeSavedRelayId\s*=\s*''/);
});

test('fingerprint controller clears active saved relay id across manual model/key/preset transitions', () => {
  type Listener = (ev: Record<string, unknown>) => void;
  const makeNode = (id: string) => {
    const listeners = new Map<string, Listener[]>();
    const classes = new Set<string>();
    const node = {
      id,
      value: '',
      placeholder: '',
      innerHTML: '',
      textContent: '',
      disabled: false,
      dataset: {} as Record<string, string>,
      classList: {
        add: (c: string) => classes.add(c),
        remove: (c: string) => classes.delete(c),
        toggle: (c: string, force?: boolean) => (force === undefined ? (classes.has(c) ? classes.delete(c) : classes.add(c)) : force ? classes.add(c) : classes.delete(c)),
        contains: (c: string) => classes.has(c),
      },
      addEventListener: (type: string, fn: Listener) => {
        const list = listeners.get(type) ?? [];
        list.push(fn);
        listeners.set(type, list);
      },
      dispatch: (type: string, ev: Record<string, unknown> = {}) => {
        for (const fn of listeners.get(type) ?? []) fn({ target: node, ...ev });
      },
      querySelectorAll: () => [],
      querySelector: () => null,
      scrollIntoView: () => {},
      focus: () => {},
    };
    return node;
  };

  const ids = [
    'fpAutoAllBtn',
    'fpManualToggle',
    'fpProtocol',
    'fpBaseUrl',
    'fpApiKey',
    'fpModel',
    'fpModelList',
    'fpFetchModelsBtn',
    'fpSaveRelayBtn',
    'fpRunBtn',
    'fpModelChips',
    'fpSavedRelaysBar',
    'fpRediscoverBtn',
    'fpChannelsBar',
    'fpReportHost',
    'fpArchiveFilter',
    'fpArchiveGrid',
    'fpBaselinesList',
    'fpWorkbench',
    'fpAutoSummary',
  ];
  const map = new Map(ids.map((id) => [id, makeNode(id)]));
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = {
    getElementById: (id: string) => map.get(id) ?? null,
    querySelector: () => null,
    querySelectorAll: () => [],
  };

  try {
    const ctrl = createFingerprintController(() => {});
    const snap = createEmptyMonitorSnapshot('CNY');
    snap.periods.all.models = [
      {
        model: 'claude-sonnet-4-5',
        provider: 'anthropic',
        client_id: 'claude',
        input_tokens: 100,
        output_tokens: 50,
        cache_read_tokens: 0,
        reasoning_tokens: 0,
        total_tokens: 150,
        cost_usd: 0.01,
        message_count: 1,
        ms_per_1k_tokens: null,
      },
    ];
    ctrl.render(snap);

    assert.equal(typeof ctrl.debugGetActiveSavedRelayId, 'function');
    ctrl.debugSetActiveSavedRelayId?.('relay-1');
    assert.equal(ctrl.debugGetActiveSavedRelayId?.(), 'relay-1');

    map.get('fpModel')!.value = 'gpt-5';
    map.get('fpModel')!.dispatch('input');
    assert.equal(ctrl.debugGetActiveSavedRelayId?.(), '');

    ctrl.debugSetActiveSavedRelayId?.('relay-2');
    map.get('fpApiKey')!.value = '   ';
    map.get('fpApiKey')!.dispatch('input');
    assert.equal(ctrl.debugGetActiveSavedRelayId?.(), '');

    ctrl.debugSetActiveSavedRelayId?.('relay-3');
    ctrl.prefillModel('claude-sonnet-4-5', 'anthropic');
    assert.equal(ctrl.debugGetActiveSavedRelayId?.(), '');
    ctrl.dispose?.();
  } finally {
    (globalThis as { document?: unknown }).document = prevDoc;
  }
});

test('calendar windows ignore impossible dates, stale peaks and Sunday padding', () => {
  const daily = [
    { date: '2024-02-18', cost: 2000, tokens: 9000 },
    { date: '2024-02-29', cost: 3, tokens: 90 },
    { date: '2024-02-30', cost: 8000, tokens: 80000 },
    { date: '2024-13-01', cost: 5000, tokens: 50000 },
  ];
  const heat = rollingYearHeatmap(daily, { endDate: '2024-03-01', daysWindow: 10 });
  assert.equal(heat.cells[0].date, '2024-02-18');
  assert.equal(heat.cells[0].cost, 0);
  assert.equal(heat.cells.find((cell) => cell.date === '2024-02-29')?.intensity, 4);
  assert.deepEqual(clampDaily(daily, 14).map((d) => d.date), ['2024-02-18', '2024-02-29']);
  assert.equal(contribHeatmap(computeHeatmapIntensities(daily.slice(2))).cells.length, 0);
});

test('structured verification checks render 3 columns (pass/issue/uncovered) and gracefully fall back', () => {
  const baseReport: FingerprintReport = {
    digest: 'fp-test-1234',
    probed_at_ms: 1700000000000,
    protocol: 'anthropic',
    host_hint: 'api.example.com',
    mode: 'quick',
    total_requests: 12,
    failed_requests: 0,
    verdict: 'drift',
    confidence_score: 78,
    headline: '回显一致但存在能力差异',
    findings: ['Tool Use 正常', 'Thinking 缺少加密签名'],
    elapsed_ms: 6420,
    metadata: {
      requested_model: 'claude-sonnet-4-5',
      returned_model: 'claude-sonnet-4-5',
      model_echo_match: true,
      system_fingerprint: null,
      response_id: 'msg_1',
      channel_hint: '中转代理',
      is_relay_suspected: true,
      ttft_ms: 320,
      avg_latency_ms: 610,
      tok_per_sec: 55,
      has_cache_usage: false,
      has_reasoning_usage: true,
      headers_observed: [],
      prompt_injection_suspected: false,
    },
    tokenizer: {
      hi_prompt_tokens: 11,
      calibration_prompt_tokens: 46,
      pure_delta_tokens: 35,
      family_hint: 'Claude 切词特征吻合',
    },
    capabilities: {
      tool_use: { status: 'pass', detail: '原生工具调用通过' },
      thinking: { status: 'present_unsigned', detail: '有思考输出但无加密签名' },
      prompt_cache: { status: 'not_applicable', detail: '快速模式未测缓存' },
    },
    behavioral: [],
    comparison: null,
  };

  // Fallback path (no explicit checks)
  const fallback = buildStructuredVerifyChecks(baseReport);
  assert.ok(fallback.pass.some((c) => c.id === 'model-echo'));
  assert.ok(fallback.issue.some((c) => c.id === 'cap-thinking'));
  assert.ok(fallback.uncovered.some((c) => c.id === 'baseline-cmp'));
  assert.ok(fallback.uncovered.some((c) => c.id === 'deep-coverage'));

  const htmlFallback = renderStructuredChecksHtml(baseReport);
  assert.match(htmlFallback, /fp-checks-grid/);
  assert.match(htmlFallback, /通过项（核验一致）/);
  assert.match(htmlFallback, /异常与扣分项（存在偏差）/);
  assert.match(htmlFallback, /未覆盖边界（诚实声明）/);

  // Explicit checks path
  const withChecks: FingerprintReport = {
    ...baseReport,
    checks: [
      { id: 'c1', group: 'pass', title: '显式通过项', expected: 'A', actual: 'A', impact: null, detail: '完全一致' },
      { id: 'c2', group: 'issue', title: '显式扣分项', expected: 'B', actual: 'C', impact: '-15分', detail: '签名缺失' },
      { id: 'c3', group: 'uncovered', title: '显式未测边界', expected: 'D', actual: '未测', impact: null, detail: '无官方基线' },
    ],
  };
  const explicitHtml = renderStructuredChecksHtml(withChecks);
  assert.match(explicitHtml, /显式通过项/);
  assert.match(explicitHtml, /-15分/);
  assert.match(explicitHtml, /显式未测边界/);
});

test('speedTimelineSvg renders responsive SVG curve and rankSpeedTestReports sorts by Decode TPS then TTFT', () => {
  const emptySvg = speedTimelineSvg([], { width: 520 });
  assert.match(emptySvg, /fp-speed-svg--empty/);
  assert.doesNotMatch(emptySvg, /NaN/);

  const singleSvg = speedTimelineSvg([{ sec: 0.5, tps: 42.5 }], { width: 520, avgTps: 42.5, peakTps: 42.5 });
  assert.match(singleSvg, /fp-speed-svg/);
  assert.doesNotMatch(singleSvg, /NaN/);

  const svg = speedTimelineSvg(
    [
      { sec: 0.5, tps: 38.2 },
      { sec: 1.0, tps: 64.5 },
      { sec: 1.5, tps: 72.1 },
      { sec: 2.0, tps: 58.0 },
    ],
    { width: 640, avgTps: 58.2, peakTps: 72.1 },
  );
  assert.match(svg, /class="fp-speed-line"/);
  assert.match(svg, /class="fp-speed-avg-line"/);
  assert.match(svg, /is-peak/);
  assert.match(svg, /1s 滑窗/);

  const makeSpeed = (host: string, tps: number, ttft: number, stutter = 120): SpeedTestReport => ({
    protocol: 'openai',
    host_hint: host,
    model: 'gpt-5',
    rounds_requested: 3,
    rounds_succeeded: 3,
    sample_kind: 'complete_stream',
    rankable: true,
    protocol_eof_observed: true,
    sample_count: 12,
    total_ms: ttft + 1000,
    ttft_p50_ms: ttft,
    ttft_p95_ms: ttft + 80,
    decode_tps_avg: tps,
    peak_tps: tps + 12,
    tpot_avg_ms: 1000 / tps,
    itl_jitter_ms: 14.5,
    max_stutter_ms: stutter,
    overall_tps: Math.max(1, tps - 5),
    smoothness_grade: '丝滑',
    unrated_reason: null,
    timeline: [],
    rounds: [],
    tested_at_ms: 1700000000000,
  });

  const sSlow = makeSpeed('slow.relay', 35.0, 200);
  const sFastLowTtft = makeSpeed('fast-a.relay', 82.0, 190);
  const sFastHighTtft = makeSpeed('fast-b.relay', 82.0, 410);
  const sNonStream: SpeedTestReport = {
    protocol: 'openai',
    host_hint: 'nonstream.relay',
    model: 'gpt-5',
    rounds_requested: 1,
    rounds_succeeded: 0,
    sample_kind: 'non_stream',
    rankable: false,
    protocol_eof_observed: true,
    sample_count: 0,
    total_ms: 5000,
    ttft_p50_ms: null,
    ttft_p95_ms: null,
    decode_tps_avg: null,
    peak_tps: null,
    tpot_avg_ms: null,
    itl_jitter_ms: null,
    max_stutter_ms: null,
    overall_tps: 20.0,
    smoothness_grade: null,
    unrated_reason: '非流式响应，不参与排行',
    timeline: [],
    rounds: [],
    tested_at_ms: 1700000000001,
  };
  const sPartial: SpeedTestReport = {
    ...sNonStream,
    host_hint: 'partial.relay',
    sample_kind: 'partial_stream',
    protocol_eof_observed: false,
    sample_count: 2,
    ttft_p50_ms: 210,
    ttft_p95_ms: 210,
    overall_tps: 12.0,
    unrated_reason: '未观察到协议结束信号',
  };
  const sSingleChunk: SpeedTestReport = {
    ...sNonStream,
    host_hint: 'single.relay',
    sample_kind: 'partial_stream',
    sample_count: 1,
    ttft_p50_ms: 180,
    ttft_p95_ms: 180,
  };
  const sLegacyIncomplete: SpeedTestReport = {
    protocol: 'openai',
    host_hint: 'legacy.relay',
    model: 'gpt-4o',
    rounds_requested: 1,
    rounds_succeeded: 1,
    ttft_p50_ms: 100,
    ttft_p95_ms: 100,
    decode_tps_avg: 120.0,
    peak_tps: 130.0,
    tpot_avg_ms: 8.3,
    itl_jitter_ms: 5.0,
    max_stutter_ms: 50,
    smoothness_grade: '丝滑',
    timeline: [],
    rounds: [],
    tested_at_ms: 1700000000002,
  };

  assert.equal(isRankableSpeedReport(sFastLowTtft), true);
  assert.equal(isRankableSpeedReport(sNonStream), false);
  assert.equal(isRankableSpeedReport(sPartial), false);
  assert.equal(isRankableSpeedReport(sSingleChunk), false);
  assert.equal(isRankableSpeedReport(sLegacyIncomplete), false);

  assert.equal(shouldPromoteSpeedResult(sFastLowTtft), true);
  assert.equal(shouldPromoteSpeedResult(sNonStream), false);
  assert.equal(shouldPromoteSpeedResult(sPartial), false);
  assert.equal(shouldPromoteSpeedResult(sLegacyIncomplete), false);

  const ranked = rankSpeedTestReports([
    sNonStream,
    sSlow,
    sPartial,
    sFastHighTtft,
    sSingleChunk,
    sLegacyIncomplete,
    sFastLowTtft,
  ]);
  assert.deepEqual(
    ranked.map((r) => r.host_hint),
    ['fast-a.relay', 'fast-b.relay', 'slow.relay'],
  );

  const md = formatSpeedComparisonMarkdown([sNonStream, ...ranked]);
  assert.match(md, /按输出块统计/);
  assert.match(md, /#1 \| fast-a\.relay/);
  assert.match(md, /#3 \| slow\.relay/);
  assert.doesNotMatch(md, /nonstream\.relay/);
});

test('M4 & m7: speed test blocks non-rankable promotion/overwrite and pauses/resumes timers off-tab', async () => {
  type Listener = (ev: Record<string, unknown>) => void;
  const makeNode = (id: string) => {
    const listeners = new Map<string, Listener[]>();
    const classes = new Set<string>();
    const attrs = new Map<string, string>();
    const node = {
      id,
      value: '',
      placeholder: '',
      innerHTML: '',
      textContent: '',
      hidden: false,
      disabled: false,
      clientWidth: 720,
      dataset: {} as Record<string, string>,
      classList: {
        add: (c: string) => classes.add(c),
        remove: (c: string) => classes.delete(c),
        toggle: (c: string, force?: boolean) => (force === undefined ? (classes.has(c) ? classes.delete(c) : classes.add(c)) : force ? classes.add(c) : classes.delete(c)),
        contains: (c: string) => classes.has(c),
      },
      setAttribute: (k: string, v: string) => attrs.set(k, v),
      getAttribute: (k: string) => attrs.get(k) ?? null,
      addEventListener: (type: string, fn: Listener) => {
        const list = listeners.get(type) ?? [];
        list.push(fn);
        listeners.set(type, list);
      },
      dispatch: (type: string, ev: Record<string, unknown> = {}) => {
        for (const fn of listeners.get(type) ?? []) fn({ target: node, ...ev });
      },
      querySelectorAll: () => [],
      querySelector: () => null,
      scrollIntoView: () => {
        scrollCalls += 1;
      },
      focus: () => {},
    };
    return node;
  };

  let scrollCalls = 0;
  const ids = [
    'fpAutoAllBtn', 'fpManualToggle', 'fpProtocol', 'fpBaseUrl', 'fpApiKey',
    'fpModel', 'fpModelList', 'fpFetchModelsBtn', 'fpSaveRelayBtn', 'fpSpeedBtn',
    'fpRunBtn', 'fpTaskHint', 'fpModelChips', 'fpSavedRelaysBar', 'fpRediscoverBtn',
    'fpChannelsBar', 'fpReportHost', 'fpSpeedHost', 'fpArchiveFilter', 'fpArchiveGrid',
    'fpBaselinesList', 'fpWorkbench', 'fpAutoSummary', 'fpSpeedElapsed',
  ];
  const map = new Map(ids.map((id) => [id, makeNode(id)]));
  const prevDoc = (globalThis as { document?: unknown }).document;
  const prevWin = (globalThis as { window?: unknown }).window;
  const prevNow = Date.now;
  const prevSetInterval = globalThis.setInterval;
  const prevClearInterval = globalThis.clearInterval;

  let nowMs = 10_000;
  let nextTimerId = 1;
  const activeTimers = new Map<number, () => void>();
  let resolvePendingSpeed: (val: SpeedTestReport) => void = () => {};
  let speedCallIdx = 0;

  const completeReport: SpeedTestReport = {
    protocol: 'openai',
    host_hint: 'ok.relay',
    model: 'gpt-5',
    rounds_requested: 1,
    rounds_succeeded: 1,
    sample_kind: 'complete_stream',
    rankable: true,
    protocol_eof_observed: true,
    sample_count: 4,
    total_ms: 2500,
    ttft_p50_ms: 2000,
    ttft_p95_ms: 2000,
    decode_tps_avg: 6.0,
    peak_tps: 6.0,
    tpot_avg_ms: 166.7,
    itl_jitter_ms: 202.1,
    max_stutter_ms: 400,
    overall_tps: 1.6,
    smoothness_grade: '平稳',
    unrated_reason: null,
    timeline: [{ sec: 0.5, tps: 6.0 }],
    rounds: [],
    tested_at_ms: 10_000,
  };
  const nonStreamReport: SpeedTestReport = {
    protocol: 'openai',
    host_hint: 'ok.relay',
    model: 'gpt-5',
    rounds_requested: 1,
    rounds_succeeded: 0,
    sample_kind: 'non_stream',
    rankable: false,
    protocol_eof_observed: true,
    sample_count: 0,
    total_ms: 5000,
    ttft_p50_ms: null,
    ttft_p95_ms: null,
    decode_tps_avg: null,
    peak_tps: null,
    tpot_avg_ms: null,
    itl_jitter_ms: null,
    max_stutter_ms: null,
    overall_tps: 20.0,
    smoothness_grade: null,
    unrated_reason: '服务端返回非流式整包响应，无分块时间戳',
    timeline: [],
    rounds: [],
    tested_at_ms: 20_000,
  };

  Date.now = () => nowMs;
  globalThis.setInterval = ((fn: () => void) => {
    const id = nextTimerId++;
    activeTimers.set(id, fn);
    return id as unknown as ReturnType<typeof setInterval>;
  }) as typeof setInterval;
  globalThis.clearInterval = ((id: ReturnType<typeof setInterval>) => {
    activeTimers.delete(id as unknown as number);
  }) as typeof clearInterval;

  (globalThis as { document?: unknown }).document = {
    getElementById: (id: string) => map.get(id) ?? null,
    querySelector: () => null,
    querySelectorAll: () => [],
  };
  (globalThis as { window?: unknown }).window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd: string) => {
        if (cmd === 'discover_fingerprint_endpoints') {
          return [{
            id: 'ep-dead-1',
            label: 'Test Relay',
            protocol: 'openai',
            base_url: 'https://ok.relay/v1',
            model_hint: 'gpt-5',
            has_key: true,
            key_masked: 'sk-***',
            source_label: '中转',
            available_models: ['gpt-5'],
            is_local: false,
            auth_header_mode: 'bearer',
            health_status: 'unreachable',
          }];
        }
        if (cmd === 'list_fingerprint_baselines') return [];
        if (cmd === 'list_saved_relays') return [];
        if (cmd === 'check_fingerprint_endpoints_health') return [];
        if (cmd === 'run_model_speed_test') {
          speedCallIdx += 1;
          if (speedCallIdx === 1) return completeReport;
          return await new Promise<SpeedTestReport>((resolve) => {
            resolvePendingSpeed = resolve;
          });
        }
        return null;
      },
    },
  };

  try {
    const ctrl = createFingerprintController(() => {});
    const snap = createEmptyMonitorSnapshot('CNY');
    ctrl.render(snap);
    await ctrl.ensureLoaded();
    ctrl.debugSetTask?.('speed');

    map.get('fpBaseUrl')!.value = 'https://ok.relay/v1';
    map.get('fpModel')!.value = 'gpt-5';

    // 1. Run valid complete_stream speed test -> populates leaderboard
    map.get('fpSpeedBtn')!.dispatch('click');
    await new Promise((r) => setTimeout(r, 15));
    assert.match(map.get('fpSpeedHost')!.innerHTML, /6\.0 tok\/s/);
    assert.match(map.get('fpSpeedHost')!.innerHTML, /按输出块统计/);
    assert.match(map.get('fpSpeedHost')!.innerHTML, /多站测速横向对比榜/);

    // 2. Start 2nd speed test (non_stream pending), then switch off-tab (setViewActive(false))
    map.get('fpSpeedBtn')!.dispatch('click');
    assert.equal(activeTimers.size, 1, 'timer starts while view is active');
    const scrollBeforeHide = scrollCalls;

    ctrl.setViewActive?.(false);
    assert.equal(activeTimers.size, 0, 'm7: timer must pause immediately on setViewActive(false)');

    // Advance clock 6s while off-tab and resolve non-stream response while hidden
    nowMs += 6_000;
    const htmlBeforeHiddenResolve = map.get('fpSpeedHost')!.innerHTML;
    resolvePendingSpeed(nonStreamReport);
    await new Promise((r) => setTimeout(r, 15));

    assert.equal(map.get('fpSpeedHost')!.innerHTML, htmlBeforeHiddenResolve, 'm7: hidden completion must not mutate DOM');
    assert.equal(scrollCalls, scrollBeforeHide, 'm7: hidden completion must not scrollIntoView');

    // 3. Switch back to fingerprint tab -> flushes latest non-stream result honestly
    ctrl.setViewActive?.(true);
    const flushedHtml = map.get('fpSpeedHost')!.innerHTML;
    assert.match(flushedHtml, /非流式响应/);
    assert.match(flushedHtml, /20\.0 tok\/s/);
    assert.match(flushedHtml, /未测/);
    assert.match(flushedHtml, /不参与排行/);
    // Previous valid leaderboard entry must NOT be overwritten by non_stream
    assert.match(flushedHtml, /多站测速横向对比榜/);
    assert.match(flushedHtml, /ok\.relay/);

    // 4. Test active timer resume preserving original start timestamp across pause/resume
    speedCallIdx = 1; // Next call stays pending
    nowMs = 30_000;
    map.get('fpSpeedBtn')!.dispatch('click');
    assert.equal(activeTimers.size, 1);
    assert.equal(map.get('fpSpeedElapsed')!.textContent, '0');
    ctrl.setViewActive?.(false);
    assert.equal(activeTimers.size, 0);
    nowMs = 36_400; // 6.4s elapsed while hidden
    ctrl.setViewActive?.(true);
    assert.equal(activeTimers.size, 1, 'm7: timer must resume on setViewActive(true)');
    assert.equal(map.get('fpSpeedElapsed')!.textContent, '6', 'm7: resumed elapsed must reflect original startMs');

    resolvePendingSpeed(nonStreamReport);
    await new Promise((r) => setTimeout(r, 15));
    ctrl.dispose?.();
    assert.equal(activeTimers.size, 0);

    // 5. copyClipboardText must strictly return false when Tauri clipboard returns false and navigator.clipboard is undefined
    assert.equal(await copyClipboardText('hello'), false);
  } finally {
    Date.now = prevNow;
    globalThis.setInterval = prevSetInterval;
    globalThis.clearInterval = prevClearInterval;
    (globalThis as { document?: unknown }).document = prevDoc;
    (globalThis as { window?: unknown }).window = prevWin;
  }
});

test('honest bridge evaluation rendering, restrained naming, and no-leakage contracts', () => {
  const root = new URL('../../', import.meta.url);
  const dashHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const dashMain = readdirSync(new URL('src/dashboard', root))
    .filter((n) => n.endsWith('.ts') && !n.endsWith('.test.ts'))
    .sort()
    .map((n) => readFileSync(new URL(`src/dashboard/${n}`, root), 'utf8'))
    .join('\n');
  const bfpSrc = readFileSync(new URL('src/dashboard/bridge_fp_view.ts', root), 'utf8');

  assert.match(dashHtml, /data-tab="fingerprint"[^>]*>模型验真</);
  assert.match(dashHtml, /data-tab="sessions"[^>]*>远端会话与评估</);
  assert.match(dashHtml, /快速 \(5~15s\)/);
  assert.match(dashHtml, /深度 \(15~35s\)/);
  assert.doesNotMatch(dashHtml, /~1s|~5s/);
  assert.match(dashHtml, /class="dash-guide-card"/);
  assert.match(dashHtml, /来访客户端识别（零消耗）/);
  assert.match(dashHtml, /远端 AI 能力摸底与防降智对比/);
  assert.match(dashHtml, /远程任务操作审计与撤回/);
  assert.match(dashHtml, /id="dashErrorBar"/);
  for (const [name, src] of [
    ['dashboard.html', dashHtml],
    ['dashboard/main.ts', dashMain],
    ['bridge_fp_view.ts', bfpSrc],
  ] as const) {
    assert.doesNotMatch(src, /是不是真货|后悔药|翻车|破功|抓身份证/, `${name} must avoid overly colloquial terms`);
  }

  const report: BridgeQuizReport = {
    id: 'rep-1',
    peer_name: 'remote-claude',
    evaluated_at_ms: 1700000000000,
    digest: 'abc123',
    source: 'mcp',
    capability_tier: '旗舰梯队',
    suspected_family: '高阶推理风格',
    confidence_pct: 72,
    score: 91,
    count_passed: true,
    count_detail: '计数准确',
    constraint_passed: true,
    constraint_detail: '严格遵守 3 句及禁字约束',
    cutoff_observed: '2025-03',
    claimed_model: null,
    code_style_tags: ['TypeScript', '早期返回'],
    anchor_summary: '完成随机题核验',
    findings: ['未见明显降智漂移'],
    drift_summary: '与上次评估能力梯队一致（91 vs 90）',
    quiz_id: 'quiz-nonce-42',
    item_checks: [
      { title: '动态字符计数', passed: true, detail: '目标字母次数统计完全一致' },
      { title: '禁字约束检查', passed: false, detail: '第 2 句包含禁用词' },
    ],
    limitation_note: '诚实声明：单轮盲测题仅反映能力梯队与前后一致性，不构成精确底层型号证明。',
  };

  assert.equal(buildBridgeItemChecks(report).length, 2);
  assert.match(resolveBridgeLimitationNote(report), /不构成精确底层型号证明/);
  const html = renderBridgeReportCard(report);
  assert.match(html, /动态字符计数/);
  assert.match(html, /bfp-check-row is-fail/);
  assert.match(html, /bfp-limit-note/);
});

test('dashboard error bar avoids false-positive network/offline alerts for tokscale and limit timeouts', () => {
  const snap = createEmptyMonitorSnapshot('CNY');
  snap.last_scan_ms = 1700000000000;
  snap.rate_source = 'cached';

  // 1) Individual limit provider timeout must NOT trigger global #dashErrorBar
  const limitTimeoutProvider: LimitProviderStatus = {
    id: 'antigravity',
    label: 'Antigravity',
    status: 'error',
    plan_label: null,
    windows: [],
    error_message: 'antigravity quota probe timed out after 10s',
    updated_at_ms: 1700000000000,
    has_credential: true,
    credential_source: 'local_auto',
  };
  snap.limits = [limitTimeoutProvider];

  const bannerForLimitOnly = buildDashboardErrorBannerModel(snap, {
    dailyBudgetAmount: 0,
    dailyBudgetCurrency: 'CNY',
  });
  assert.equal(bannerForLimitOnly.visible, false);

  const cardHint = buildLimitCardErrorHint(limitTimeoutProvider);
  assert.ok(cardHint);
  assert.equal(cardHint.category, 'limit_probe_failed');
  assert.ok(cardHint.actions.some((a) => a.kind === 'retry_limit'));
  assert.ok(cardHint.actions.some((a) => a.kind === 'mute_limit_provider'));

  // 2) tokscale.exe timeout must classify as local_scan_timeout (not network) with one-click recovery
  snap.last_error = 'tokscale.exe timed out after 60s';
  const scanBanner = buildDashboardErrorBannerModel(snap, {
    dailyBudgetAmount: 0,
    dailyBudgetCurrency: 'CNY',
  });
  assert.equal(scanBanner.visible, true);
  assert.match(scanBanner.message, /历史扫描超时.*与网络无关/);
  assert.doesNotMatch(scanBanner.message, /检查网络或代理设置/);
  assert.ok(scanBanner.actions.some((a) => a.kind === 'fast_scan_30d'));
  assert.ok(scanBanner.actions.some((a) => a.kind === 'clear_scan_cache'));

  // 3) Background fallback note displays soft dismissible notice
  snap.last_error = null;
  snap.scan_fallback_note = '全量日志扫描超时，已自动切换为近 30 天极速扫描并保留历史缓存';
  const softBanner = buildDashboardErrorBannerModel(snap, {
    dailyBudgetAmount: 0,
    dailyBudgetCurrency: 'CNY',
  });
  assert.equal(softBanner.visible, true);
  assert.equal(softBanner.tone, 'soft');
  assert.equal(softBanner.dismissible, true);
});
