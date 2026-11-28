import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildAreaSplineModel,
  buildSparkBarsModel,
  computeComparisonMatrix,
  computePeriodComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
} from './analytics.ts';
import type { DailyUsageBucket } from './ipc.ts';

function makeDay(date: string, total_tokens: number, cost_usd: number, client = 'antigravity'): DailyUsageBucket {
  return {
    date,
    weekday: 1,
    total_tokens,
    input_tokens: Math.round(total_tokens * 0.2),
    output_tokens: Math.round(total_tokens * 0.1),
    cache_read_tokens: Math.round(total_tokens * 0.7),
    cost_usd,
    message_count: 10,
    by_client: { [client]: total_tokens },
    by_client_cost: { [client]: cost_usd },
  };
}

test('computePeriodComparison calculates today vs yesterday, 7d vs prev7d and month projection', () => {
  const history: DailyUsageBucket[] = [
    makeDay('2026-10-15', 500_000, 10.0, 'codex'),
    makeDay('2026-11-18', 200_000, 4.0, 'zcode'),
    makeDay('2026-11-27', 1_000_000, 20.0, 'antigravity'),
    makeDay('2026-11-28', 1_500_000, 30.0, 'antigravity'),
  ];

  const todayCmp = computePeriodComparison(history, 'today', 1_500_000, 30.0, '2026-11-28');
  assert.equal(todayCmp.currentTokens, 1_500_000);
  assert.equal(todayCmp.previousTokens, 1_000_000);
  assert.equal(todayCmp.deltaPercent, 50);
  assert.equal(formatDeltaBadgeText(todayCmp.deltaPercent, todayCmp.previousLabel).text, '较昨日 +50%');

  const last7Cmp = computePeriodComparison(history, 'last7d', 1_500_000, 30.0, '2026-11-28');
  assert.equal(last7Cmp.currentTokens, 2_500_000);
  assert.equal(last7Cmp.previousTokens, 200_000);
  assert.equal(last7Cmp.deltaPercent, 1150);

  const monthCmp = computePeriodComparison(history, 'month', 1_500_000, 30.0, '2026-11-28');
  assert.equal(monthCmp.currentTokens, 2_700_000);
  assert.equal(monthCmp.previousTokens, 500_000);
  assert.ok(monthCmp.projectedMonthCostUsd !== null && monthCmp.projectedMonthCostUsd > 54);
});

test('buildAreaSplineModel & buildSparkBarsModel handle sparse history and empty state safely', () => {
  const emptySpline = buildAreaSplineModel([], { days: 30, todayKey: '2026-11-28' });
  assert.equal(emptySpline.maxValue, 0);
  assert.equal(emptySpline.linePath, '');
  assert.equal(emptySpline.points.length, 30);

  const history = [makeDay('2026-11-20', 400_000, 8), makeDay('2026-11-27', 2_000_000, 40)];
  const spline = buildAreaSplineModel(history, {
    days: 15,
    liveTodayTokens: 1_200_000,
    liveTodayCostUsd: 24,
    todayKey: '2026-11-28',
  });
  assert.equal(spline.peakTokens, 2_000_000);
  assert.ok(spline.linePath.startsWith('M'));
  assert.ok(spline.areaPath.endsWith('Z'));
  assert.equal(spline.axisDates.length, 3);

  const bars = buildSparkBarsModel(history, {
    days: 7,
    liveTodayTokens: 1_200_000,
    liveTodayCostUsd: 24,
    todayKey: '2026-11-28',
  });
  assert.equal(bars.bars.length, 7);
  assert.equal(bars.bars[6].isLast, true);
  assert.equal(bars.bars[6].tokens, 1_200_000);

  const matrix = computeComparisonMatrix(history, 1_200_000, 24, '2026-11-28');
  assert.equal(matrix.topPeakDays[0].date, '2026-11-27');
  assert.equal(matrix.topPeakDays[1].date, '2026-11-28');
});

test('computeToolTokenSplit mirrors Token-Monitor cache-hit and cache-miss percentages', () => {
  const split = computeToolTokenSplit({
    input_tokens: 53_607_454,
    cache_read_tokens: 1_727_176_632,
    cache_write_tokens: 0,
    output_tokens: 13_286_524,
    reasoning_tokens: 500_000,
  });
  assert.equal(split.cacheHitPct, 97);
  assert.equal(split.cacheMissPct, 3);
  assert.equal(split.outputTokens, 13_286_524);
  assert.equal(split.reasoningTokens, 500_000);
});
