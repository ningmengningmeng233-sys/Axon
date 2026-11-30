import test from 'node:test';
import assert from 'node:assert/strict';
import {
  aggregateDailyEntries,
  areaTrendChart,
  areaTrendChartSvg,
  barsChartSvg,
  candleChart,
  candleChartSvg,
  clampDaily,
  computeHeatmapIntensities,
  contribHeatmap,
  dailyBarsChart,
  displayColor,
  heatmapSvg,
  modelColor,
  movingAverageSeries,
  rollingYearHeatmap,
  statCardColumnWidths,
} from './charts.ts';
import type { DailyChartEntry } from './charts.ts';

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
