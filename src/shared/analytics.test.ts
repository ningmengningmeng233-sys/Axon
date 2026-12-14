import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildAreaSplineModel,
  buildRichTrendChartModel,
  buildSparkBarsModel,
  computeCacheHitRate,
  computeComparisonMatrix,
  computePeriodComparison,
  computeRangeWindowComparison,
  computeToolTokenSplit,
  decodeWorkspaceSlug,
  formatDeltaBadgeText,
  formatWorkspaceProjectName,
  isUnassignedWorkspace,
  middleEllipsisModel,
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

test('buildRichTrendChartModel produces dense zero-filled points, curve, area, ma7 and peak', () => {
  const empty = buildRichTrendChartModel([], { days: 30, todayKey: '2026-11-28' });
  assert.equal(empty.points.length, 30);
  assert.equal(empty.maxValue, 0);
  assert.equal(empty.linePath, '');
  assert.equal(empty.areaPath, '');
  assert.equal(empty.ma7Path, '');
  assert.equal(empty.peakPoint, null);
  assert.deepEqual(empty.yTicks, [0, 0, 0]);
  assert.equal(empty.points.every((p) => p.value === 0 && p.ma7 === 0), true);

  const history = [
    makeDay('2026-11-20', 400_000, 8, 'codex'),
    makeDay('2026-11-25', 2_000_000, 40, 'antigravity'),
    makeDay('2026-11-27', 1_000_000, 20, 'antigravity'),
  ];
  const tokens = buildRichTrendChartModel(history, {
    days: 7,
    metric: 'tokens',
    liveTodayTokens: 3_000_000,
    liveTodayCostUsd: 60,
    todayKey: '2026-11-28',
  });
  assert.equal(tokens.points.length, 7);
  assert.equal(tokens.metric, 'tokens');
  assert.ok(tokens.linePath.startsWith('M'));
  assert.ok(tokens.areaPath.endsWith('Z'));
  assert.ok(tokens.ma7Path.startsWith('M'));
  assert.equal(tokens.points[6].tokens, 3_000_000);
  assert.equal(tokens.peakPoint?.date, '2026-11-28');
  assert.equal(tokens.peakPoint?.value, 3_000_000);
  assert.equal(tokens.yTicks[0], 3_000_000);
  assert.equal(tokens.yTicks[2], 0);
  assert.equal(tokens.points[5].segments[0].clientId, 'antigravity');
  assert.equal(tokens.points[0].date, '2026-11-22');
  assert.ok(tokens.axisStart.length > 0 && tokens.axisEnd.length > 0);

  const cost = buildRichTrendChartModel(history, {
    days: 7,
    metric: 'cost',
    liveTodayTokens: 3_000_000,
    liveTodayCostUsd: 60,
    todayKey: '2026-11-28',
  });
  assert.equal(cost.metric, 'cost');
  assert.equal(cost.maxValue, 60);
  assert.equal(cost.peakPoint?.costUsd, 60);
  assert.ok(Number.isFinite(cost.points[3].ma7Y));
  assert.equal(cost.linePath.includes('NaN'), false);
  const shares = cost.points[5].segments.reduce((sum, seg) => sum + seg.share, 0);
  assert.ok(shares <= 1.0001 && shares > 0);
});

test('ma7 preserves sub-cent precision and formatDeltaBadgeText caps >999% spikes', () => {
  const smallCostHistory = [
    makeDay('2026-11-27', 1000, 0.004, 'codex'),
    makeDay('2026-11-28', 1000, 0.001, 'codex'),
  ];
  const chart = buildRichTrendChartModel(smallCostHistory, {
    days: 7,
    metric: 'cost',
    liveTodayTokens: 1000,
    liveTodayCostUsd: 0.001,
    todayKey: '2026-11-28',
  });
  const lastMa7 = chart.points[chart.points.length - 1].ma7;
  assert.ok(lastMa7 > 0 && lastMa7 < 0.002, `expected unrounded small ma7, got ${lastMa7}`);
  assert.ok(Math.abs(lastMa7 - 0.005 / 7) < 1e-9);

  assert.equal(formatDeltaBadgeText(1987, '昨日').text, '较昨日 +>999%');
  assert.equal(formatDeltaBadgeText(1000, '前 7 天').text, '较前 7 天 +>999%');
  assert.equal(formatDeltaBadgeText(-1200, '昨日').text, '较昨日 ->999%');
  assert.equal(formatDeltaBadgeText(999, '昨日').text, '较昨日 +999%');
});

test('middleEllipsisModel preserves tier suffixes, decodeWorkspaceSlug handles slugs & unassigned, and computeCacheHitRate includes cache_write_tokens', () => {
  const high = middleEllipsisModel('gemini-4-hydrogen-high', 18);
  const xhigh = middleEllipsisModel('gemini-4-hydrogen-xhigh', 18);
  assert.ok(high.length <= 18 && high.includes('…'));
  assert.ok(xhigh.length <= 18 && xhigh.includes('…'));
  assert.ok(high.endsWith('high'));
  assert.ok(xhigh.endsWith('xhigh'));
  assert.notEqual(high, xhigh);
  assert.equal(middleEllipsisModel('gpt-5.4', 18), 'gpt-5.4');

  assert.equal(isUnassignedWorkspace('__unassigned_workspace__'), true);
  assert.equal(isUnassignedWorkspace('Unknown Workspace'), true);
  assert.equal(isUnassignedWorkspace('LingoBall-v2'), false);

  assert.equal(decodeWorkspaceSlug('__unassigned_workspace__'), '未归类文件夹');
  assert.equal(decodeWorkspaceSlug('c-users-dev-desktop-lingoball-v2'), 'lingoball-v2');
  assert.equal(decodeWorkspaceSlug('C:\\Projects\\MyApp'), 'MyApp');

  const unassignedProj = formatWorkspaceProjectName('__unassigned_workspace__', '__unassigned_workspace__', null);
  assert.equal(unassignedProj.isUnassigned, true);
  assert.equal(unassignedProj.label, '未归类文件夹');

  // Cache hit rate must include cache_write_tokens in denominator
  const hit = computeCacheHitRate({
    input_tokens: 100,
    cache_read_tokens: 300,
    cache_write_tokens: 100,
  });
  assert.equal(hit, 60); // 300 / (100 + 300 + 100) = 60%
});

test('14-day comparison crosses the leap day and excludes the day before each window', () => {
  const data = [
    makeDay('2024-02-02', 10000, 500),
    makeDay('2024-02-03', 10, 1),
    makeDay('2024-02-16', 20, 2),
    makeDay('2024-02-17', 30, 3),
    makeDay('2024-02-29', 40, 4),
    makeDay('2024-02-30', 8000, 400),
    makeDay('2024-03-01', 10, 1),
    makeDay('2024-03-02', 9000, 450),
  ];
  const cmp = computeRangeWindowComparison(data, 14, 70, 7, '2024-03-01');
  assert.equal(cmp.windowDays, 14);
  assert.equal(cmp.currentTokens, 140);
  assert.equal(cmp.currentCostUsd, 14);
  assert.equal(cmp.dailyAvgTokens, 10);
  assert.equal(cmp.activeDays, 3);
  assert.equal(cmp.previousTokens, 30);
  assert.equal(cmp.previousCostUsd, 3);
});
