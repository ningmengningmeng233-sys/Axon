import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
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
import { createEmptyMonitorSnapshot } from '../shared/ipc.ts';
import { createFingerprintController } from './fingerprint_view.ts';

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
  const dashMain = readFileSync(new URL('src/dashboard/main.ts', root), 'utf8');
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
  assert.match(dashCss, /@import\s+["']\.\.\/shared\/glisse\.css["']/);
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
  assert.match(dashMain, /智枢帮你省下.*Tokens/);

  assert.match(fpSrc, /computeCacheHitRate\(/);
  assert.match(bfpSrc, /renderIconHtml\(/);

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
