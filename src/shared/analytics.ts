//! Shared AI consumption analytics, period-over-period comparisons, and SVG trend models.
//! Directly absorbs MIT-licensed spline/sparkline/cache-split algorithms from Token-Monitor
//! (`usageCharts.js`, `homeOverview.js`, `toolDetails.js`).

import type { ClientUsageItem, DailyUsageBucket, MonitorSnapshot, UsagePeriodKey } from './ipc.ts';
import { getVendorLabel, localTodayKey } from './format.ts';
export { localTodayKey };

export type TrendMetric = 'tokens' | 'cost';

export interface CalendarDayPoint {
  date: string;
  tokens: number;
  costUsd: number;
  messageCount: number;
  topClientId: string | null;
  topClientShare: number;
  byClient: Record<string, number>;
  byClientCost: Record<string, number>;
}

export interface PeriodComparison {
  period: UsagePeriodKey;
  currentLabel: string;
  previousLabel: string;
  currentTokens: number;
  previousTokens: number;
  currentCostUsd: number;
  previousCostUsd: number;
  deltaTokens: number;
  deltaCostUsd: number;
  /** Percentage change vs previous window; null when previous == 0 or period === 'all'. */
  deltaPercent: number | null;
  costDeltaPercent: number | null;
  dailyAvgTokens: number;
  dailyAvgCostUsd: number;
  activeDays: number;
  windowDays: number;
  /** Linearly projected end-of-month cost (populated for 'month'). */
  projectedMonthCostUsd: number | null;
  projectedMonthTokens: number | null;
}

export interface PeakDaySummary {
  date: string;
  tokens: number;
  costUsd: number;
  topClientId: string | null;
  topClientLabel: string;
  topClientShare: number;
}

export interface ComparisonMatrix {
  todayVsYesterday: PeriodComparison;
  last7VsPrev7: PeriodComparison;
  monthVsLastMonth: PeriodComparison;
  topPeakDays: PeakDaySummary[];
}

export interface AreaSplinePoint {
  index: number;
  date: string;
  tokens: number;
  costUsd: number;
  value: number;
  x: number;
  y: number;
  topClientId: string | null;
  topClientShare: number;
}

export interface AreaSplineModel {
  width: number;
  height: number;
  baselineY: number;
  maxValue: number;
  peakTokens: number;
  peakCostUsd: number;
  peakDate: string | null;
  points: AreaSplinePoint[];
  linePath: string;
  areaPath: string;
  axisDates: [string, string, string] | [];
}

export interface RichTrendSegment {
  clientId: string;
  tokens: number;
  costUsd: number;
  /** Fraction of the day's metric total (0..1). */
  share: number;
}

export interface RichTrendPoint {
  date: string;
  x: number;
  y: number;
  value: number;
  tokens: number;
  costUsd: number;
  ma7: number;
  ma7Y: number;
  topClientId: string | null;
  topClientShare: number;
  segments: RichTrendSegment[];
}

export interface RichTrendChartModel {
  width: number;
  height: number;
  metric: TrendMetric;
  plotTop: number;
  baselineY: number;
  maxValue: number;
  points: RichTrendPoint[];
  linePath: string;
  areaPath: string;
  ma7Path: string;
  peakPoint: RichTrendPoint | null;
  /** Reference tick values ordered top / middle / zero. */
  yTicks: [number, number, number];
  axisStart: string;
  axisMid: string;
  axisEnd: string;
}

export interface SparkBarItem {
  index: number;
  date: string;
  shortLabel: string;
  tokens: number;
  costUsd: number;
  value: number;
  x: number;
  y: number;
  width: number;
  height: number;
  isLast: boolean;
  topClientId: string | null;
  topClientShare: number;
}

export interface SparkBarsModel {
  width: number;
  height: number;
  maxValue: number;
  bars: SparkBarItem[];
  axisStart: string;
  axisMid: string;
  axisEnd: string;
}

export interface ToolTokenSplit {
  cacheReadTokens: number;
  cacheMissTokens: number;
  cacheHitPct: number;
  cacheMissPct: number;
  outputTokens: number;
  reasoningTokens: number;
  totalInputTokens: number;
}

function safeNum(v: number | undefined | null): number {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : 0;
}

function round2(v: number): number {
  return Math.round(v * 100) / 100;
}

export function parseDateKeyUtcMs(dateKey: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(dateKey.trim());
  if (!m) return null;
  const y = Number(m[1]);
  const mo = Number(m[2]);
  const d = Number(m[3]);
  if (!Number.isInteger(y) || mo < 1 || mo > 12 || d < 1 || d > 31) return null;
  const ms = Date.UTC(y, mo - 1, d);
  // Date.UTC normalizes impossible calendar days into the following month.
  return new Date(ms).toISOString().slice(0, 10) === m[0] ? ms : null;
}

function shiftDateKey(dateKey: string, deltaDays: number): string {
  const ms = parseDateKeyUtcMs(dateKey);
  if (ms === null) return dateKey;
  const d = new Date(ms + deltaDays * 86_400_000);
  const y = d.getUTCFullYear();
  const mo = String(d.getUTCMonth() + 1).padStart(2, '0');
  const day = String(d.getUTCDate()).padStart(2, '0');
  return `${y}-${mo}-${day}`;
}

export function shortDateMd(dateKey: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(dateKey);
  if (!m) return dateKey;
  return `${Number(m[2])}/${Number(m[3])}`;
}

export function longDateZh(dateKey: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(dateKey);
  return m ? `${m[1]}年${Number(m[2])}月${Number(m[3])}日` : dateKey;
}

export function periodStartKey(
  period: UsagePeriodKey,
  today: string,
  weekStartFn?: (day: string) => string,
): string | null {
  if (period === 'all') return null;
  if (period === 'month') return `${today.slice(0, 7)}-01`;
  if (period === 'week' && weekStartFn) return weekStartFn(today);
  const span = period === 'today' ? 0 : period === 'last7d' ? 6 : 29;
  const ms = Date.parse(`${today}T00:00:00Z`) - span * 86_400_000;
  return new Date(ms).toISOString().slice(0, 10);
}

export function filterEntriesByPeriod<T extends { date: string }>(
  entries: readonly T[],
  period: UsagePeriodKey,
  today: string = localTodayKey(),
  weekStartFn?: (day: string) => string,
): T[] {
  if (period === 'all') return [...entries];
  const start = periodStartKey(period, today, weekStartFn);
  if (!start) return [...entries];
  return entries.filter((entry) => entry.date >= start && entry.date <= today);
}

export interface UsageViewStateInfo {
  kind: 'uncollected' | 'loading' | 'empty_zero' | 'ready' | 'error_with_snapshot' | 'error_no_snapshot';
  hasSnapshot: boolean;
  totalTokens: number;
  costUsd: number;
  lastScanMs: number;
}

export function resolveUsageViewState(
  monitor: MonitorSnapshot,
  period: UsagePeriodKey,
): UsageViewStateInfo {
  const stats = monitor.periods[period] ?? monitor.periods.today;
  const totalTokens = Math.max(0, stats?.total_tokens ?? 0);
  const costUsd = Math.max(0, stats?.cost_usd ?? 0);
  const messageCount = Math.max(0, stats?.message_count ?? 0);
  const allStats = monitor.periods.all;
  const hasHistory = monitor.daily_history.some(
    (d) => (d.total_tokens ?? 0) > 0 || (d.cost_usd ?? 0) > 0 || (d.message_count ?? 0) > 0,
  );
  const hasSnapshot =
    monitor.last_scan_ms > 0 ||
    hasHistory ||
    totalTokens > 0 ||
    costUsd > 0 ||
    messageCount > 0 ||
    (allStats?.total_tokens ?? 0) > 0 ||
    (allStats?.message_count ?? 0) > 0;

  if (monitor.loading) {
    return { kind: 'loading', hasSnapshot, totalTokens, costUsd, lastScanMs: monitor.last_scan_ms };
  }
  if (monitor.last_error) {
    return {
      kind: hasSnapshot ? 'error_with_snapshot' : 'error_no_snapshot',
      hasSnapshot,
      totalTokens,
      costUsd,
      lastScanMs: monitor.last_scan_ms,
    };
  }
  if (!hasSnapshot) {
    return { kind: 'uncollected', hasSnapshot: false, totalTokens: 0, costUsd: 0, lastScanMs: 0 };
  }
  if (totalTokens === 0 && costUsd === 0) {
    return { kind: 'empty_zero', hasSnapshot: true, totalTokens: 0, costUsd: 0, lastScanMs: monitor.last_scan_ms };
  }
  return { kind: 'ready', hasSnapshot: true, totalTokens, costUsd, lastScanMs: monitor.last_scan_ms };
}

export function resolveDeepItemExpanded(
  id: string,
  totalCount: number,
  expandedId: string | null,
  collapsedIds?: ReadonlySet<string>,
): boolean {
  if (totalCount > 0 && totalCount <= 3) {
    return !collapsedIds?.has(id);
  }
  return expandedId === id;
}

export function toggleDeepItemExpanded(
  id: string,
  totalCount: number,
  expandedId: string | null,
  collapsedIds: ReadonlySet<string> = new Set(),
): { expandedId: string | null; collapsedIds: Set<string> } {
  const nextCollapsed = new Set(collapsedIds);
  if (totalCount > 0 && totalCount <= 3) {
    if (nextCollapsed.has(id)) nextCollapsed.delete(id);
    else nextCollapsed.add(id);
    return { expandedId, collapsedIds: nextCollapsed };
  }
  return { expandedId: expandedId === id ? null : id, collapsedIds: nextCollapsed };
}

function resolveTopClient(byClient: Record<string, number>, totalTokens: number): { id: string | null; share: number } {
  let topId: string | null = null;
  let topVal = 0;
  for (const [k, raw] of Object.entries(byClient)) {
    const v = safeNum(raw);
    if (v > topVal) {
      topVal = v;
      topId = k;
    }
  }
  const share = totalTokens > 0 && topVal > 0 ? Math.min(1, topVal / totalTokens) : 0;
  return { id: topId, share };
}

/**
 * Builds a Map<YYYY-MM-DD, CalendarDayPoint> with today's live headline numbers patched in
 * (mirroring Token-Monitor's `patchDailyToday` so heatmap, spline and comparison never lag).
 */
function buildPatchedDailyMap(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  liveTodayTokens = 0,
  liveTodayCostUsd = 0,
  todayKey: string = localTodayKey(),
): Map<string, CalendarDayPoint> {
  const map = new Map<string, CalendarDayPoint>();
  for (const row of dailyHistory) {
    const key = String(row.date || '').slice(0, 10);
    if (parseDateKeyUtcMs(key) === null) continue;
    const tokens = safeNum(row.total_tokens);
    const costUsd = safeNum(row.cost_usd);
    const byClient = { ...(row.by_client ?? {}) };
    const byClientCost = { ...(row.by_client_cost ?? {}) };
    const top = resolveTopClient(byClient, tokens);
    map.set(key, {
      date: key,
      tokens,
      costUsd,
      messageCount: safeNum(row.message_count),
      topClientId: top.id,
      topClientShare: top.share,
      byClient,
      byClientCost,
    });
  }

  const cleanToday = todayKey.slice(0, 10);
  if (parseDateKeyUtcMs(cleanToday) !== null) {
    const existing = map.get(cleanToday);
    const patchedTokens = Math.max(existing?.tokens ?? 0, safeNum(liveTodayTokens));
    const patchedCost = Math.max(existing?.costUsd ?? 0, safeNum(liveTodayCostUsd));
    if (existing || patchedTokens > 0 || patchedCost > 0) {
      const byClient = existing?.byClient ?? {};
      const top = resolveTopClient(byClient, patchedTokens);
      map.set(cleanToday, {
        date: cleanToday,
        tokens: patchedTokens,
        costUsd: patchedCost,
        messageCount: existing?.messageCount ?? 0,
        topClientId: top.id,
        topClientShare: top.share,
        byClient,
        byClientCost: existing?.byClientCost ?? {},
      });
    }
  }
  return map;
}

/** Returns a dense ascending calendar series covering the last `days` calendar days ending at `todayKey`. */
function buildDenseCalendarSeries(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  days: number,
  liveTodayTokens = 0,
  liveTodayCostUsd = 0,
  todayKey: string = localTodayKey(),
): CalendarDayPoint[] {
  const count = Math.max(1, Math.min(370, Math.round(days)));
  const map = buildPatchedDailyMap(dailyHistory, liveTodayTokens, liveTodayCostUsd, todayKey);
  const out: CalendarDayPoint[] = [];
  for (let offset = -(count - 1); offset <= 0; offset += 1) {
    const key = shiftDateKey(todayKey, offset);
    const hit = map.get(key);
    out.push(
      hit ?? {
        date: key,
        tokens: 0,
        costUsd: 0,
        messageCount: 0,
        topClientId: null,
        topClientShare: 0,
        byClient: {},
        byClientCost: {},
      },
    );
  }
  return out;
}

function sumDateRange(
  map: Map<string, CalendarDayPoint>,
  startKey: string,
  endKey: string,
): { tokens: number; costUsd: number; activeDays: number; windowDays: number } {
  const startMs = parseDateKeyUtcMs(startKey);
  const endMs = parseDateKeyUtcMs(endKey);
  if (startMs === null || endMs === null || endMs < startMs) {
    return { tokens: 0, costUsd: 0, activeDays: 0, windowDays: 1 };
  }
  const windowDays = Math.floor((endMs - startMs) / 86_400_000) + 1;
  let tokens = 0;
  let costUsd = 0;
  let activeDays = 0;
  for (let i = 0; i < windowDays; i += 1) {
    const key = shiftDateKey(startKey, i);
    const p = map.get(key);
    if (p && (p.tokens > 0 || p.costUsd > 0)) {
      tokens += p.tokens;
      costUsd += p.costUsd;
      activeDays += 1;
    }
  }
  return { tokens, costUsd, activeDays, windowDays };
}

function pctChange(current: number, previous: number): number | null {
  if (!Number.isFinite(previous) || previous <= 0) return null;
  return Math.round(((current - previous) / previous) * 1000) / 10;
}

function daysInUtcMonth(year: number, month1Based: number): number {
  return new Date(Date.UTC(year, month1Based, 0)).getUTCDate();
}

export function computeRangeWindowComparison(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  rangeDays: number,
  liveTodayTokens = 0,
  liveTodayCostUsd = 0,
  todayKey: string = localTodayKey(),
): PeriodComparison {
  const n = Math.max(1, Math.round(rangeDays));
  const map = buildPatchedDailyMap(dailyHistory, liveTodayTokens, liveTodayCostUsd, todayKey);
  const curStart = shiftDateKey(todayKey, -(n - 1));
  const prevEnd = shiftDateKey(curStart, -1);
  const prevStart = shiftDateKey(prevEnd, -(n - 1));

  const cur = sumDateRange(map, curStart, todayKey);
  const prev = sumDateRange(map, prevStart, prevEnd);
  const periodKey: UsagePeriodKey = n === 1 ? 'today' : n === 7 ? 'last7d' : n === 30 ? 'last30d' : 'all';

  return {
    period: periodKey,
    currentLabel: n === 1 ? '今日' : `近 ${n} 天`,
    previousLabel: n === 1 ? '昨日' : `前 ${n} 天`,
    currentTokens: cur.tokens,
    previousTokens: prev.tokens,
    currentCostUsd: cur.costUsd,
    previousCostUsd: prev.costUsd,
    deltaTokens: cur.tokens - prev.tokens,
    deltaCostUsd: cur.costUsd - prev.costUsd,
    deltaPercent: pctChange(cur.tokens, prev.tokens),
    costDeltaPercent: pctChange(cur.costUsd, prev.costUsd),
    dailyAvgTokens: cur.tokens / cur.windowDays,
    dailyAvgCostUsd: cur.costUsd / cur.windowDays,
    activeDays: cur.activeDays,
    windowDays: cur.windowDays,
    projectedMonthCostUsd: null,
    projectedMonthTokens: null,
  };
}

export function computePeriodComparison(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  period: UsagePeriodKey,
  liveTodayTokens = 0,
  liveTodayCostUsd = 0,
  todayKey: string = localTodayKey(),
): PeriodComparison {
  const map = buildPatchedDailyMap(dailyHistory, liveTodayTokens, liveTodayCostUsd, todayKey);
  const todayMs = parseDateKeyUtcMs(todayKey) ?? Date.now();
  const dObj = new Date(todayMs);
  const year = dObj.getUTCFullYear();
  const month = dObj.getUTCMonth() + 1;
  const dayOfMonth = dObj.getUTCDate();

  if (period === 'today') {
    return computeRangeWindowComparison(dailyHistory, 1, liveTodayTokens, liveTodayCostUsd, todayKey);
  }
  if (period === 'last7d') {
    return computeRangeWindowComparison(dailyHistory, 7, liveTodayTokens, liveTodayCostUsd, todayKey);
  }
  if (period === 'last30d') {
    return computeRangeWindowComparison(dailyHistory, 30, liveTodayTokens, liveTodayCostUsd, todayKey);
  }
  if (period === 'week') {
    // ISO week starts Monday
    const jsDow = dObj.getUTCDay(); // 0=Sun..6=Sat
    const daysSinceMon = (jsDow + 6) % 7;
    const curStart = shiftDateKey(todayKey, -daysSinceMon);
    const prevEnd = shiftDateKey(curStart, -1);
    const prevStart = shiftDateKey(prevEnd, -6);
    const cur = sumDateRange(map, curStart, todayKey);
    const prev = sumDateRange(map, prevStart, prevEnd);
    return {
      period: 'week',
      currentLabel: '本周',
      previousLabel: '上周',
      currentTokens: cur.tokens,
      previousTokens: prev.tokens,
      currentCostUsd: cur.costUsd,
      previousCostUsd: prev.costUsd,
      deltaTokens: cur.tokens - prev.tokens,
      deltaCostUsd: cur.costUsd - prev.costUsd,
      deltaPercent: pctChange(cur.tokens, prev.tokens),
      costDeltaPercent: pctChange(cur.costUsd, prev.costUsd),
      dailyAvgTokens: cur.tokens / cur.windowDays,
      dailyAvgCostUsd: cur.costUsd / cur.windowDays,
      activeDays: cur.activeDays,
      windowDays: cur.windowDays,
      projectedMonthCostUsd: null,
      projectedMonthTokens: null,
    };
  }
  if (period === 'month') {
    const curStart = `${year}-${String(month).padStart(2, '0')}-01`;
    const prevYear = month === 1 ? year - 1 : year;
    const prevMonth = month === 1 ? 12 : month - 1;
    const prevStart = `${prevYear}-${String(prevMonth).padStart(2, '0')}-01`;
    const prevDays = daysInUtcMonth(prevYear, prevMonth);
    const prevEnd = `${prevYear}-${String(prevMonth).padStart(2, '0')}-${String(prevDays).padStart(2, '0')}`;
    const cur = sumDateRange(map, curStart, todayKey);
    const prev = sumDateRange(map, prevStart, prevEnd);
    const totalMonthDays = daysInUtcMonth(year, month);
    const elapsedDays = Math.max(1, dayOfMonth);
    return {
      period: 'month',
      currentLabel: '本月',
      previousLabel: '上月',
      currentTokens: cur.tokens,
      previousTokens: prev.tokens,
      currentCostUsd: cur.costUsd,
      previousCostUsd: prev.costUsd,
      deltaTokens: cur.tokens - prev.tokens,
      deltaCostUsd: cur.costUsd - prev.costUsd,
      deltaPercent: pctChange(cur.tokens, prev.tokens),
      costDeltaPercent: pctChange(cur.costUsd, prev.costUsd),
      dailyAvgTokens: cur.tokens / elapsedDays,
      dailyAvgCostUsd: cur.costUsd / elapsedDays,
      activeDays: cur.activeDays,
      windowDays: elapsedDays,
      projectedMonthCostUsd: (cur.costUsd / elapsedDays) * totalMonthDays,
      projectedMonthTokens: (cur.tokens / elapsedDays) * totalMonthDays,
    };
  }

  // 'all'
  let totalTokens = 0;
  let totalCostUsd = 0;
  let activeDays = 0;
  for (const p of map.values()) {
    if (p.tokens > 0 || p.costUsd > 0) {
      totalTokens += p.tokens;
      totalCostUsd += p.costUsd;
      activeDays += 1;
    }
  }
  const denom = Math.max(1, activeDays);
  return {
    period: 'all',
    currentLabel: '全部',
    previousLabel: '',
    currentTokens: totalTokens,
    previousTokens: 0,
    currentCostUsd: totalCostUsd,
    previousCostUsd: 0,
    deltaTokens: 0,
    deltaCostUsd: 0,
    deltaPercent: null,
    costDeltaPercent: null,
    dailyAvgTokens: totalTokens / denom,
    dailyAvgCostUsd: totalCostUsd / denom,
    activeDays,
    windowDays: denom,
    projectedMonthCostUsd: null,
    projectedMonthTokens: null,
  };
}

export function computeComparisonMatrix(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  liveTodayTokens = 0,
  liveTodayCostUsd = 0,
  todayKey: string = localTodayKey(),
): ComparisonMatrix {
  const todayVsYesterday = computePeriodComparison(dailyHistory, 'today', liveTodayTokens, liveTodayCostUsd, todayKey);
  const last7VsPrev7 = computePeriodComparison(dailyHistory, 'last7d', liveTodayTokens, liveTodayCostUsd, todayKey);
  const monthVsLastMonth = computePeriodComparison(dailyHistory, 'month', liveTodayTokens, liveTodayCostUsd, todayKey);

  const recent30 = buildDenseCalendarSeries(dailyHistory, 30, liveTodayTokens, liveTodayCostUsd, todayKey);
  const topPeakDays: PeakDaySummary[] = recent30
    .filter((d) => d.tokens > 0)
    .sort((a, b) => b.tokens - a.tokens || b.costUsd - a.costUsd)
    .slice(0, 5)
    .map((d) => ({
      date: d.date,
      tokens: d.tokens,
      costUsd: d.costUsd,
      topClientId: d.topClientId,
      topClientLabel: d.topClientId ? getVendorLabel(d.topClientId) : '未知',
      topClientShare: d.topClientShare,
    }));

  return { todayVsYesterday, last7VsPrev7, monthVsLastMonth, topPeakDays };
}

export function formatDeltaBadgeText(deltaPercent: number | null, previousLabel: string): {
  text: string;
  direction: 'up' | 'down' | 'flat' | 'neutral';
} {
  if (!previousLabel) return { text: '', direction: 'neutral' };
  if (deltaPercent === null) return { text: `${previousLabel}无记录`, direction: 'neutral' };
  if (Math.abs(deltaPercent) < 0.5) return { text: `较${previousLabel} 持平`, direction: 'flat' };
  if (deltaPercent > 999) {
    return { text: `较${previousLabel} +>999%`, direction: 'up' };
  }
  if (deltaPercent < -999) {
    return { text: `较${previousLabel} ->999%`, direction: 'down' };
  }
  const sign = deltaPercent > 0 ? '+' : '';
  const rounded = Math.abs(deltaPercent) >= 100 ? Math.round(deltaPercent) : Math.round(deltaPercent * 10) / 10;
  return {
    text: `较${previousLabel} ${sign}${rounded}%`,
    direction: deltaPercent > 0 ? 'up' : 'down',
  };
}

/**
 * Catmull-Rom smooth Bezier curve path ported directly from Token-Monitor `usageCharts.js`.
 */
function buildSmoothLinePath(points: ReadonlyArray<{ x: number; y: number }>, minY: number, maxY: number): string {
  if (points.length === 0) return '';
  if (points.length < 3) {
    return points.map((p, i) => `${i === 0 ? 'M' : 'L'}${round2(p.x)},${round2(p.y)}`).join(' ');
  }
  const clampY = (y: number) => Math.max(minY, Math.min(maxY, y));
  let path = `M${round2(points[0].x)},${round2(points[0].y)}`;
  for (let i = 0; i < points.length - 1; i += 1) {
    const p0 = points[Math.max(0, i - 1)];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[Math.min(points.length - 1, i + 2)];
    const c1x = p1.x + (p2.x - p0.x) / 6;
    const c1y = clampY(p1.y + (p2.y - p0.y) / 6);
    const c2x = p2.x - (p3.x - p1.x) / 6;
    const c2y = clampY(p2.y - (p3.y - p1.y) / 6);
    path += ` C${round2(c1x)},${round2(c1y)} ${round2(c2x)},${round2(c2y)} ${round2(p2.x)},${round2(p2.y)}`;
  }
  return path;
}

export function buildAreaSplineModel(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  options: {
    days?: number;
    width?: number;
    height?: number;
    metric?: TrendMetric;
    liveTodayTokens?: number;
    liveTodayCostUsd?: number;
    todayKey?: string;
  } = {},
): AreaSplineModel {
  const days = options.days ?? 45;
  const width = options.width ?? 316;
  const height = options.height ?? 74;
  const metric: TrendMetric = options.metric ?? 'tokens';
  const padTop = 6;
  const padBottom = 4;
  const padX = 4;
  const innerW = Math.max(10, width - padX * 2);
  const innerH = Math.max(10, height - padTop - padBottom);
  const baselineY = padTop + innerH;

  const series = buildDenseCalendarSeries(
    dailyHistory,
    days,
    options.liveTodayTokens ?? 0,
    options.liveTodayCostUsd ?? 0,
    options.todayKey ?? localTodayKey(),
  );

  let peakTokens = 0;
  let peakCostUsd = 0;
  let peakDate: string | null = null;
  let maxValue = 0;
  for (const row of series) {
    const val = metric === 'cost' ? row.costUsd : row.tokens;
    if (val > maxValue) {
      maxValue = val;
      peakDate = row.date;
    }
    if (row.tokens > peakTokens) peakTokens = row.tokens;
    if (row.costUsd > peakCostUsd) peakCostUsd = row.costUsd;
  }

  const denom = maxValue > 0 ? maxValue : 1;
  const stepX = series.length > 1 ? innerW / (series.length - 1) : 0;
  const points: AreaSplinePoint[] = series.map((row, idx) => {
    const value = metric === 'cost' ? row.costUsd : row.tokens;
    const x = series.length > 1 ? padX + idx * stepX : padX + innerW / 2;
    const y = maxValue > 0 ? baselineY - (value / denom) * innerH : baselineY;
    return {
      index: idx,
      date: row.date,
      tokens: row.tokens,
      costUsd: row.costUsd,
      value,
      x: round2(x),
      y: round2(y),
      topClientId: row.topClientId,
      topClientShare: row.topClientShare,
    };
  });

  const linePath = maxValue > 0 ? buildSmoothLinePath(points, padTop, baselineY) : '';
  const areaPath =
    linePath && points.length > 0
      ? `${linePath} L${round2(points[points.length - 1].x)},${round2(baselineY)} L${round2(points[0].x)},${round2(baselineY)} Z`
      : '';

  const axisDates: [string, string, string] | [] =
    points.length > 0
      ? [
          shortDateMd(points[0].date),
          shortDateMd(points[Math.floor((points.length - 1) / 2)].date),
          shortDateMd(points[points.length - 1].date),
        ]
      : [];

  return {
    width,
    height,
    baselineY,
    maxValue,
    peakTokens,
    peakCostUsd,
    peakDate,
    points,
    linePath,
    areaPath,
    axisDates,
  };
}

export function buildSparkBarsModel(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  options: {
    days?: number;
    width?: number;
    height?: number;
    metric?: TrendMetric;
    liveTodayTokens?: number;
    liveTodayCostUsd?: number;
    todayKey?: string;
  } = {},
): SparkBarsModel {
  const days = options.days ?? 14;
  const width = options.width ?? 316;
  const height = options.height ?? 116;
  const metric: TrendMetric = options.metric ?? 'tokens';
  const padTop = 8;
  const padBottom = 4;
  const padX = 2;
  const innerW = Math.max(10, width - padX * 2);
  const innerH = Math.max(10, height - padTop - padBottom);

  const series = buildDenseCalendarSeries(
    dailyHistory,
    days,
    options.liveTodayTokens ?? 0,
    options.liveTodayCostUsd ?? 0,
    options.todayKey ?? localTodayKey(),
  );

  const maxValue = series.reduce((m, row) => Math.max(m, metric === 'cost' ? row.costUsd : row.tokens), 0);
  const slotW = series.length > 0 ? innerW / series.length : innerW;
  const gapRatio = series.length > 40 ? 0.2 : 0.28;
  const barW = Math.max(2, slotW * (1 - gapRatio));
  const offsetX = (slotW - barW) / 2;

  const bars: SparkBarItem[] = series.map((row, idx) => {
    const value = metric === 'cost' ? row.costUsd : row.tokens;
    const barH = maxValue > 0 && value > 0 ? Math.max(3, (value / maxValue) * innerH) : 0;
    const x = padX + idx * slotW + offsetX;
    const y = padTop + innerH - barH;
    return {
      index: idx,
      date: row.date,
      shortLabel: shortDateMd(row.date),
      tokens: row.tokens,
      costUsd: row.costUsd,
      value,
      x: round2(x),
      y: round2(y),
      width: round2(barW),
      height: round2(barH),
      isLast: idx === series.length - 1,
      topClientId: row.topClientId,
      topClientShare: row.topClientShare,
    };
  });

  const axisStart = bars.length > 0 ? bars[0].shortLabel : '';
  const axisMid = bars.length > 2 ? bars[Math.floor((bars.length - 1) / 2)].shortLabel : '';
  const axisEnd = bars.length > 0 ? bars[bars.length - 1].shortLabel : '';

  return { width, height, maxValue, bars, axisStart, axisMid, axisEnd };
}

function buildRichSegments(
  byClient: Record<string, number>,
  byClientCost: Record<string, number>,
  metric: TrendMetric,
): RichTrendSegment[] {
  const ids = new Set<string>([...Object.keys(byClient), ...Object.keys(byClientCost)]);
  const rows = [...ids]
    .map((id) => {
      const tokens = safeNum(byClient[id]);
      const costUsd = safeNum(byClientCost[id]);
      return { clientId: id, tokens, costUsd, metricVal: metric === 'cost' ? costUsd : tokens };
    })
    .filter((row) => row.tokens > 0 || row.costUsd > 0);
  rows.sort((a, b) => b.metricVal - a.metricVal || b.tokens - a.tokens);
  const total = rows.reduce((sum, row) => sum + row.metricVal, 0);
  return rows.map((row) => ({
    clientId: row.clientId,
    tokens: row.tokens,
    costUsd: row.costUsd,
    share: total > 0 ? Math.min(1, row.metricVal / total) : 0,
  }));
}

/**
 * Builds the rich multi-mode trend chart model (smooth glowing curve + 7-day moving
 * average + per-day client segments + reference ticks) absorbed from Token-Monitor's
 * `usageCharts.js` / `trendCharts.js`.
 */
export function buildRichTrendChartModel(
  dailyHistory: ReadonlyArray<DailyUsageBucket>,
  options: {
    days?: 7 | 14 | 30 | 90;
    metric?: TrendMetric;
    width?: number;
    height?: number;
    liveTodayTokens?: number;
    liveTodayCostUsd?: number;
    todayKey?: string;
  } = {},
): RichTrendChartModel {
  const days = options.days ?? 14;
  const width = options.width ?? 320;
  const height = options.height ?? 132;
  const metric: TrendMetric = options.metric ?? 'tokens';
  const padTop = 14;
  const padBottom = 4;
  const padX = 4;
  const innerW = Math.max(10, width - padX * 2);
  const innerH = Math.max(10, height - padTop - padBottom);
  const baselineY = padTop + innerH;

  const series = buildDenseCalendarSeries(
    dailyHistory,
    days,
    options.liveTodayTokens ?? 0,
    options.liveTodayCostUsd ?? 0,
    options.todayKey ?? localTodayKey(),
  );

  const values = series.map((row) => (metric === 'cost' ? row.costUsd : row.tokens));
  const maxValue = values.reduce((max, value) => Math.max(max, value), 0);
  const denom = maxValue > 0 ? maxValue : 1;
  const stepX = series.length > 1 ? innerW / (series.length - 1) : 0;

  const ma7Raw: number[] = values.map((_value, idx) => {
    const start = Math.max(0, idx - 6);
    let sum = 0;
    let count = 0;
    for (let i = start; i <= idx; i += 1) {
      sum += values[i];
      count += 1;
    }
    return count > 0 ? sum / count : 0;
  });

  const points: RichTrendPoint[] = series.map((row, idx) => {
    const value = values[idx];
    const x = series.length > 1 ? padX + idx * stepX : padX + innerW / 2;
    const y = maxValue > 0 ? baselineY - (value / denom) * innerH : baselineY;
    const ma7 = ma7Raw[idx];
    const ma7Y =
      maxValue > 0 ? Math.max(padTop, Math.min(baselineY, baselineY - (ma7 / denom) * innerH)) : baselineY;
    return {
      date: row.date,
      x: round2(x),
      y: round2(y),
      value,
      tokens: row.tokens,
      costUsd: row.costUsd,
      ma7,
      ma7Y: round2(ma7Y),
      topClientId: row.topClientId,
      topClientShare: row.topClientShare,
      segments: buildRichSegments(row.byClient, row.byClientCost, metric),
    };
  });

  const linePath = maxValue > 0 ? buildSmoothLinePath(points, padTop, baselineY) : '';
  const areaPath =
    linePath && points.length > 0
      ? `${linePath} L${round2(points[points.length - 1].x)},${round2(baselineY)} L${round2(points[0].x)},${round2(baselineY)} Z`
      : '';
  const ma7Path =
    maxValue > 0
      ? buildSmoothLinePath(
          points.map((p) => ({ x: p.x, y: p.ma7Y })),
          padTop,
          baselineY,
        )
      : '';

  let peakPoint: RichTrendPoint | null = null;
  for (const p of points) {
    if (!peakPoint || p.value > peakPoint.value) peakPoint = p;
  }
  if (peakPoint && peakPoint.value <= 0) peakPoint = null;

  const yTicks: [number, number, number] = [maxValue, maxValue / 2, 0];
  const axisStart = points.length > 0 ? shortDateMd(points[0].date) : '';
  const axisMid = points.length > 0 ? shortDateMd(points[Math.floor((points.length - 1) / 2)].date) : '';
  const axisEnd = points.length > 0 ? shortDateMd(points[points.length - 1].date) : '';

  return {
    width,
    height,
    metric,
    plotTop: padTop,
    baselineY,
    maxValue,
    points,
    linePath,
    areaPath,
    ma7Path,
    peakPoint,
    yTicks,
    axisStart,
    axisMid,
    axisEnd,
  };
}

/**
 * Ported directly from Token-Monitor `toolDetails.js` (`tokenInputPercentages`).
 * Computes cache-hit vs cache-miss input breakdown for vertical-rail tool expansion.
 */
export function computeToolTokenSplit(client: Pick<ClientUsageItem, 'input_tokens' | 'output_tokens' | 'cache_read_tokens' | 'cache_write_tokens' | 'reasoning_tokens'>): ToolTokenSplit {
  const cacheReadTokens = safeNum(client.cache_read_tokens);
  const cacheMissTokens = safeNum(client.input_tokens) + safeNum(client.cache_write_tokens);
  const totalInputTokens = cacheReadTokens + cacheMissTokens;
  const cacheHitPct = totalInputTokens > 0 ? Math.round((cacheReadTokens / totalInputTokens) * 100) : 0;
  const cacheMissPct = totalInputTokens > 0 ? Math.max(0, 100 - cacheHitPct) : 0;
  return {
    cacheReadTokens,
    cacheMissTokens,
    cacheHitPct,
    cacheMissPct,
    outputTokens: safeNum(client.output_tokens),
    reasoningTokens: safeNum(client.reasoning_tokens),
    totalInputTokens,
  };
}

/** Unified cache hit rate (%) across panel & dashboard: denominator always includes cache_write_tokens. */
export function computeCacheHitRate(input: {
  input_tokens?: number | null;
  cache_read_tokens?: number | null;
  cache_write_tokens?: number | null;
}): number {
  const read = safeNum(input.cache_read_tokens);
  const denom = safeNum(input.input_tokens) + read + safeNum(input.cache_write_tokens);
  return denom > 0 ? (read / denom) * 100 : 0;
}

/** Smart middle ellipsis for long model names, preserving trailing tier suffix (e.g. -high / -xhigh / :32b). */
export function middleEllipsisModel(name: string | null | undefined, maxLen = 22): string {
  const clean = String(name ?? '').trim();
  const limit = Math.max(8, Math.round(maxLen));
  if (clean.length <= limit) return clean;

  const sepIdx = Math.max(clean.lastIndexOf('-'), clean.lastIndexOf(':'), clean.lastIndexOf('_'));
  let tailLen = sepIdx > 0 ? clean.length - sepIdx - 1 : 0;
  if (tailLen < 3 || tailLen > Math.floor(limit * 0.45)) {
    tailLen = Math.min(7, Math.max(4, Math.floor(limit * 0.32)));
  }
  const headLen = Math.max(3, limit - tailLen - 1);
  return `${clean.slice(0, headLen)}…${clean.slice(clean.length - tailLen)}`;
}

const UNASSIGNED_WORKSPACE_KEY = '__unassigned_workspace__';

export function isUnassignedWorkspace(value: string | null | undefined): boolean {
  const clean = String(value ?? '').trim().toLowerCase();
  return (
    !clean ||
    clean === UNASSIGNED_WORKSPACE_KEY ||
    clean === 'unknown' ||
    clean === 'unknown workspace' ||
    clean === '未归属文件夹' ||
    clean === '未归类文件夹'
  );
}

const SLUG_ANCHOR_SEGMENTS = new Set([
  'desktop',
  'documents',
  'downloads',
  'projects',
  'workspaces',
  'workspace',
  'repos',
  'src',
  'work',
  'code',
  'dev',
]);

/** Decodes encoded workspace path slugs (e.g. c-users-name-desktop-proj) or Windows/POSIX paths into a readable folder name. */
export function decodeWorkspaceSlug(raw: string | null | undefined): string {
  const clean = String(raw ?? '').trim();
  if (isUnassignedWorkspace(clean)) return '未归类文件夹';

  if (clean.includes('/') || clean.includes('\\')) {
    const trimmed = clean.replace(/[\\/]+$/, '');
    const parts = trimmed.split(/[\\/]/).filter(Boolean);
    const tail = parts[parts.length - 1];
    return tail && !/^[a-z]:$/i.test(tail) ? tail : trimmed || '未归类文件夹';
  }

  // Handle Claude/Tokscale encoded slugs like "c-users-xxx-desktop-my-app" or "c--users-..."
  const normalized = clean.replace(/--+/g, '-');
  const slugMatch = /^([a-z])-(users|home|var|opt|mnt|work|projects|desktop|documents)-(.+)$/i.exec(normalized);
  if (slugMatch) {
    const parts = slugMatch[3].split('-').filter(Boolean);
    let anchorIdx = -1;
    for (let i = parts.length - 1; i >= 0; i -= 1) {
      if (SLUG_ANCHOR_SEGMENTS.has(parts[i].toLowerCase()) && i < parts.length - 1) {
        anchorIdx = i;
        break;
      }
    }
    if (anchorIdx >= 0) {
      return parts.slice(anchorIdx + 1).join('-');
    }
    if (slugMatch[2].toLowerCase() === 'users' && parts.length >= 2) {
      return parts.slice(1).join('-');
    }
    return parts.join('-') || clean;
  }

  return clean;
}

export function formatWorkspaceProjectName(
  key: string | null | undefined,
  label?: string | null,
  fullPath?: string | null,
): { label: string; fullPath: string; isUnassigned: boolean } {
  if (isUnassignedWorkspace(key) || (label && isUnassignedWorkspace(label) && !fullPath)) {
    return { label: '未归类文件夹', fullPath: '未归类文件夹', isUnassigned: true };
  }
  const sourcePath = (fullPath ?? '').trim() || (key ?? '').trim();
  const decodedFromPath = sourcePath ? decodeWorkspaceSlug(sourcePath) : '';
  const cleanLabel = (label ?? '').trim();
  const displayLabel =
    cleanLabel && !isUnassignedWorkspace(cleanLabel) && !/^[a-z]-(?:users|home|var|opt|mnt)-/i.test(cleanLabel)
      ? cleanLabel
      : decodedFromPath || cleanLabel || '未归类文件夹';
  return {
    label: displayLabel,
    fullPath: sourcePath || displayLabel,
    isUnassigned: false,
  };
}
