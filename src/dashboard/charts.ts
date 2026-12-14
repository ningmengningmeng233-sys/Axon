/**
 * MIT-derived chart geometry & SVG renderers ported from Token-Monitor `usageCharts.js`
 * and `vendorPresentation.js`. Pure functions (no DOM dependency) so they can be
 * unit-tested directly under `node --test`.
 */

import { parseDateKeyUtcMs } from '../shared/analytics.ts';
import type { ModelUsageItem, MonitorSnapshot } from '../shared/ipc.ts';

export type ChartMetric = 'tokens' | 'cost';
export type StackByMode = 'client' | 'model';

export interface UsageMetricValue {
  tokens: number;
  cost: number;
}

export interface DailyChartEntry {
  date: string;
  tokens: number;
  cost: number;
  perClient?: Record<string, UsageMetricValue>;
  perModel?: Record<string, UsageMetricValue>;
  intensity?: number;
  costIntensity?: number;
  tokenIntensity?: number;
}

export interface HeatmapIntensityEntry extends DailyChartEntry {
  intensity: number;
  costIntensity: number;
  tokenIntensity: number;
}

export interface ChartPlotRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface BarSegment {
  key: string;
  value: number;
  x: number;
  width: number;
  y: number;
  height: number;
}

export interface StackedBarItem {
  label: string;
  index: number;
  x: number;
  width: number;
  total: number;
  segments: BarSegment[];
}

export interface DailyBarsChartModel {
  width: number;
  height: number;
  plot: ChartPlotRect;
  maxTotal: number;
  keys: string[];
  bars: StackedBarItem[];
}

export interface DailyBarsChartOptions {
  width?: number;
  height?: number;
  padTop?: number;
  padRight?: number;
  padBottom?: number;
  padLeft?: number;
  gap?: number;
  stackBy?: StackByMode;
  metric?: ChartMetric;
}

export interface CandleItem {
  key: string;
  endKey: string;
  days: number;
  open: number;
  high: number;
  low: number;
  close: number;
  up: boolean;
  x: number;
  width: number;
  wickX: number;
  yHigh: number;
  yLow: number;
  bodyY: number;
  bodyHeight: number;
}

export interface CandleChartModel {
  width: number;
  height: number;
  bucketDays: number;
  plot: ChartPlotRect;
  maxVal: number;
  candles: CandleItem[];
}

export interface CandleChartOptions {
  width?: number;
  height?: number;
  padTop?: number;
  padRight?: number;
  padBottom?: number;
  padLeft?: number;
  gap?: number;
  metric?: ChartMetric;
  bucketDays?: number;
}

export interface HeatmapCell {
  date: string;
  intensity: number;
  tokens: number;
  cost: number;
  col: number;
  row: number;
  x: number;
  y: number;
  size: number;
}

export interface HeatmapMonthLabel {
  col: number;
  label: string;
}

export interface HeatmapModel {
  cells: HeatmapCell[];
  weeks: number;
  monthLabels: HeatmapMonthLabel[];
  cell: number;
  gap: number;
  width: number;
  height: number;
}

export interface HeatmapOptions {
  cell?: number;
  gap?: number;
  startDate?: string | null;
  endDate?: string | null;
  intensityKey?: 'intensity' | 'costIntensity' | 'tokenIntensity';
}

export interface RollingYearHeatmapOptions {
  endDate?: string;
  cell?: number;
  gap?: number;
  daysWindow?: number;
  intensityKey?: 'intensity' | 'costIntensity' | 'tokenIntensity';
}

export interface AreaPoint {
  label: string;
  value: number;
  x: number;
  y: number;
}

export interface AreaTrendChartOptions {
  width?: number;
  height?: number;
  padTop?: number;
  padRight?: number;
  padBottom?: number;
  padLeft?: number;
  metric?: ChartMetric;
  maWindow?: number;
}

export interface AreaTrendChartModel {
  width: number;
  height: number;
  plot: ChartPlotRect;
  maxVal: number;
  points: AreaPoint[];
  maPoints: AreaPoint[];
  linePath: string;
  areaPath: string;
  maPath: string;
  peak: AreaPoint | null;
  peakIndex: number;
}

function n(value: unknown): number {
  const x = Number(value);
  return Number.isFinite(x) ? x : 0;
}

function sumMetric(map: Record<string, UsageMetricValue> | undefined, metric: ChartMetric): number {
  if (!map) return 0;
  let total = 0;
  for (const v of Object.values(map)) {
    total += n(v?.[metric]);
  }
  return total;
}

const CLIENT_ALIASES: Readonly<Record<string, string>> = Object.freeze({
  'antigravity-cli': 'antigravity',
});

export function canonicalClientKey(key: string | null | undefined): string {
  const raw = String(key ?? '');
  return CLIENT_ALIASES[raw] ?? raw;
}

export function foldClientMap(
  map: Record<string, UsageMetricValue> | undefined,
): Record<string, UsageMetricValue> | undefined {
  if (!map || typeof map !== 'object') return undefined;
  const folded: Record<string, UsageMetricValue> = {};
  for (const [key, value] of Object.entries(map)) {
    const client = canonicalClientKey(key);
    if (!Object.prototype.hasOwnProperty.call(folded, client)) {
      folded[client] = {
        tokens: n(value?.tokens),
        cost: n(value?.cost),
      };
    } else {
      folded[client].tokens += n(value?.tokens);
      folded[client].cost += n(value?.cost);
    }
  }
  return folded;
}

export function localDayKey(date: Date = new Date()): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

export function addDaysUTC(key: string, delta: number): string {
  return new Date(Date.parse(`${key}T00:00:00Z`) + delta * 86_400_000).toISOString().slice(0, 10);
}

export function daysBetweenKeys(a: string, b: string): number {
  return Math.round((Date.parse(`${b}T00:00:00Z`) - Date.parse(`${a}T00:00:00Z`)) / 86_400_000);
}

export function dayOfWeekMon(key: string): number {
  const sun0 = new Date(Date.parse(`${key}T00:00:00Z`)).getUTCDay();
  return (sun0 + 6) % 7;
}

export function dayOfWeekSun(key: string): number {
  return new Date(Date.parse(`${key}T00:00:00Z`)).getUTCDay();
}

export function weekStartKey(key: string): string {
  const k = String(key).slice(0, 10);
  return addDaysUTC(k, -dayOfWeekMon(k));
}

export function heatmapIntensity(value: number, max: number): number {
  if (max <= 0) return 0;
  const ratio = n(value) / max;
  return ratio >= 0.75 ? 4 : ratio >= 0.5 ? 3 : ratio >= 0.25 ? 2 : ratio > 0 ? 1 : 0;
}

export function computeHeatmapIntensities(daily: readonly DailyChartEntry[]): HeatmapIntensityEntry[] {
  const rows = Array.isArray(daily) ? daily : [];
  const maxTokens = Math.max(0, ...rows.map((row) => n(row?.tokens)));
  const maxCost = Math.max(0, ...rows.map((row) => n(row?.cost)));
  return rows.map((row) => {
    const tokenIntensity = heatmapIntensity(n(row?.tokens), maxTokens);
    const costIntensity = heatmapIntensity(n(row?.cost), maxCost);
    return {
      ...row,
      intensity: costIntensity,
      costIntensity,
      tokenIntensity,
    };
  });
}

export function dailyBarsChart(
  series: readonly DailyChartEntry[],
  options: DailyBarsChartOptions = {},
): DailyBarsChartModel {
  const width = options.width ?? 600;
  const height = options.height ?? 180;
  const padTop = options.padTop ?? 8;
  const padRight = options.padRight ?? 8;
  const padBottom = options.padBottom ?? 20;
  const padLeft = options.padLeft ?? 40;
  const gap = options.gap ?? 0.2;
  const stackBy: StackByMode = options.stackBy === 'model' ? 'model' : 'client';
  const metric: ChartMetric = options.metric === 'cost' ? 'cost' : 'tokens';

  const entries = Array.isArray(series) ? series : [];
  const stackedMaps = entries.map((entry) =>
    stackBy === 'model' ? entry.perModel : foldClientMap(entry.perClient),
  );

  const keyTotals: Record<string, number> = {};
  for (const map of stackedMaps) {
    if (!map) continue;
    for (const [k, v] of Object.entries<UsageMetricValue>(map)) {
      keyTotals[k] = (keyTotals[k] || 0) + n(v?.[metric]);
    }
  }
  const keys = Object.keys(keyTotals).sort((a, b) => keyTotals[b] - keyTotals[a] || a.localeCompare(b));

  const totals = stackedMaps.map((m) => sumMetric(m, metric));
  const maxTotal = Math.max(1e-9, ...totals, metric === 'cost' ? 0.01 : 1);
  const innerW = Math.max(1, width - padLeft - padRight);
  const innerH = Math.max(1, height - padTop - padBottom);
  const slot = entries.length ? innerW / entries.length : innerW;
  const barWidth = Math.max(1, slot * (1 - gap));

  const bars: StackedBarItem[] = entries.map((e, i) => {
    const x = padLeft + i * slot + (slot - barWidth) / 2;
    const source: Record<string, UsageMetricValue> = stackedMaps[i] ?? {};
    let cum = 0;
    const segments: BarSegment[] = [];
    for (const k of keys) {
      const entryVal = source[k];
      if (entryVal === undefined) continue;
      const value = Math.max(0, n(entryVal[metric]));
      const segHeight = (innerH * value) / maxTotal;
      cum += segHeight;
      segments.push({
        key: k,
        value,
        x,
        width: barWidth,
        y: padTop + innerH - cum,
        height: segHeight,
      });
    }
    return {
      label: e.date,
      index: i,
      x,
      width: barWidth,
      total: totals[i],
      segments,
    };
  });

  return {
    width,
    height,
    plot: { x: padLeft, y: padTop, w: innerW, h: innerH },
    maxTotal,
    keys,
    bars,
  };
}

export function candleChart(
  daily: readonly DailyChartEntry[],
  options: CandleChartOptions = {},
): CandleChartModel {
  const width = options.width ?? 600;
  const height = options.height ?? 180;
  const padTop = options.padTop ?? 8;
  const padRight = options.padRight ?? 8;
  const padBottom = options.padBottom ?? 20;
  const padLeft = options.padLeft ?? 40;
  const gap = options.gap ?? 0.3;
  const metric: ChartMetric = options.metric === 'cost' ? 'cost' : 'tokens';
  const bucketDays = Math.max(1, Math.round(options.bucketDays ?? 7));

  const days = (Array.isArray(daily) ? daily : [])
    .map((d) => {
      const raw = String(d.date ?? '');
      const label = raw.length === 7 ? raw : raw.slice(0, 10);
      const date = /^\d{4}-\d{2}$/.test(label) ? `${label}-01` : label;
      return { label, date, value: Math.max(0, n(d[metric])) };
    })
    .filter((d) => /^\d{4}-\d{2}-\d{2}$/.test(d.date))
    .sort((a, b) => a.date.localeCompare(b.date));

  interface CandleBase {
    key: string;
    endKey: string;
    days: number;
    open: number;
    close: number;
    high: number;
    low: number;
    up: boolean;
  }

  let base: CandleBase[] = [];
  if (days.length > 0) {
    const lastDate = days[days.length - 1].date;
    const groups = new Map<number, Array<{ label: string; date: string; value: number }>>();
    for (const d of days) {
      const idx = Math.floor(daysBetweenKeys(d.date, lastDate) / bucketDays);
      const arr = groups.get(idx) ?? [];
      arr.push(d);
      groups.set(idx, arr);
    }
    base = [...groups.keys()]
      .sort((a, b) => b - a)
      .map((idx) => {
        const ds = groups.get(idx) ?? [];
        const values = ds.map((d) => d.value);
        const open = ds[0].value;
        const close = ds[ds.length - 1].value;
        return {
          key: ds[0].label,
          endKey: ds[ds.length - 1].label,
          days: ds.length,
          open,
          close,
          high: Math.max(...values),
          low: Math.min(...values),
          up: close >= open,
        };
      });
  }

  const maxVal = Math.max(metric === 'cost' ? 0.01 : 1, ...base.map((c) => c.high));
  const innerW = Math.max(1, width - padLeft - padRight);
  const innerH = Math.max(1, height - padTop - padBottom);
  const slot = base.length ? innerW / base.length : innerW;
  const bodyW = Math.max(2, slot * (1 - gap));
  const yOf = (v: number): number => {
    const clamped = Math.max(0, n(v));
    return Math.max(padTop, Math.min(padTop + innerH, padTop + innerH - (innerH * clamped) / maxVal));
  };

  const candles: CandleItem[] = base.map((c, i) => {
    const x = padLeft + i * slot + (slot - bodyW) / 2;
    const top = Math.max(c.open, c.close);
    const bottom = Math.min(c.open, c.close);
    const bodyY = yOf(top);
    return {
      key: c.key,
      endKey: c.endKey,
      days: c.days,
      open: c.open,
      high: c.high,
      low: c.low,
      close: c.close,
      up: c.up,
      x,
      width: bodyW,
      wickX: x + bodyW / 2,
      yHigh: yOf(c.high),
      yLow: yOf(c.low),
      bodyY,
      bodyHeight: Math.max(1.5, yOf(bottom) - bodyY),
    };
  });

  return {
    width,
    height,
    bucketDays,
    plot: { x: padLeft, y: padTop, w: innerW, h: innerH },
    maxVal,
    candles,
  };
}

function calendarKey(value: unknown): string | null {
  const key = String(value ?? '').trim().slice(0, 10);
  return parseDateKeyUtcMs(key) === null ? null : key;
}

export function contribHeatmap(
  daily: readonly HeatmapIntensityEntry[],
  options: HeatmapOptions = {},
): HeatmapModel {
  const cell = options.cell ?? 11;
  const gap = options.gap ?? 2;
  const intensityKey = options.intensityKey ?? 'intensity';

  const intensities = new Map<string, number>();
  const values = new Map<string, UsageMetricValue>();
  const first = calendarKey(options.startDate);
  const last = calendarKey(options.endDate);
  let minDate = first;
  let maxDate = last;

  for (const d of Array.isArray(daily) ? daily : []) {
    const key = calendarKey(d?.date);
    if (!key || (first && key < first) || (last && key > last)) continue;
    const rawIntensity =
      intensityKey === 'costIntensity'
        ? d.costIntensity
        : intensityKey === 'tokenIntensity'
          ? d.tokenIntensity
          : d.intensity;
    intensities.set(key, n(rawIntensity));
    values.set(key, { tokens: n(d.tokens), cost: n(d.cost) });
    if (!first && (!minDate || key < minDate)) minDate = key;
    if (!last && (!maxDate || key > maxDate)) maxDate = key;
  }

  if (!minDate || !maxDate || minDate > maxDate) {
    return { cells: [], width: 0, height: 0, weeks: 0, monthLabels: [], cell, gap };
  }

  const start = addDaysUTC(minDate, -dayOfWeekSun(minDate));
  const startMs = Date.parse(`${start}T00:00:00Z`);
  const cells: HeatmapCell[] = [];
  const monthLabels: HeatmapMonthLabel[] = [];

  for (let key = start; key <= maxDate; key = addDaysUTC(key, 1)) {
    const days = Math.round((Date.parse(`${key}T00:00:00Z`) - startMs) / 86_400_000);
    const col = Math.floor(days / 7);
    const row = dayOfWeekSun(key);
    if (key.slice(8, 10) === '01') {
      monthLabels.push({ col, label: key.slice(0, 7) });
    }
    const value = values.get(key) ?? { tokens: 0, cost: 0 };
    cells.push({
      date: key,
      intensity: intensities.get(key) ?? 0,
      tokens: value.tokens,
      cost: value.cost,
      col,
      row,
      x: col * (cell + gap),
      y: row * (cell + gap),
      size: cell,
    });
  }

  const weeks = cells.length ? cells[cells.length - 1].col + 1 : 0;
  return {
    cells,
    weeks,
    monthLabels,
    cell,
    gap,
    width: weeks ? weeks * (cell + gap) - gap : 0,
    height: 7 * (cell + gap) - gap,
  };
}

/**
 * Generates a rolling 370-day (default) or 12-month calendar heatmap grid.
 */
export function rollingYearHeatmap(
  daily: readonly DailyChartEntry[],
  options: RollingYearHeatmapOptions = {},
): HeatmapModel {
  const endDate = calendarKey(options.endDate) ?? localDayKey();
  const cell = options.cell ?? 11;
  const gap = options.gap ?? 3;
  const daysWindow = Number.isFinite(options.daysWindow) ? Math.max(7, Math.round(options.daysWindow ?? 370)) : 370;
  const startDate = addDaysUTC(endDate, -(daysWindow - 1));
  // Older peaks and calendar padding must not distort the visible colour scale.
  const visible = daily.filter((row) => {
    const key = calendarKey(row?.date);
    return key && key >= startDate && key <= endDate;
  });
  const enriched = computeHeatmapIntensities(visible);
  return contribHeatmap(enriched, {
    cell,
    gap,
    startDate,
    endDate,
    intensityKey: options.intensityKey ?? 'costIntensity',
  });
}

export function straightLinePath(points: readonly AreaPoint[]): string {
  return points.length
    ? points.map((p, i) => `${i === 0 ? 'M' : 'L'}${svgRound(p.x)},${svgRound(p.y)}`).join(' ')
    : '';
}

export function smoothLinePath(
  points: readonly AreaPoint[],
  bounds?: { minY: number; maxY: number },
): string {
  if (!points.length) return '';
  if (points.length < 3) return straightLinePath(points);
  const clampY = (val: number) =>
    bounds ? Math.max(bounds.minY, Math.min(bounds.maxY, val)) : val;
  let path = `M${svgRound(points[0].x)},${svgRound(points[0].y)}`;
  for (let i = 0; i < points.length - 1; i += 1) {
    const p0 = points[Math.max(0, i - 1)];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[Math.min(points.length - 1, i + 2)];
    const c1x = p1.x + (p2.x - p0.x) / 6;
    const c1y = clampY(p1.y + (p2.y - p0.y) / 6);
    const c2x = p2.x - (p3.x - p1.x) / 6;
    const c2y = clampY(p2.y - (p3.y - p1.y) / 6);
    path += ` C${svgRound(c1x)},${svgRound(c1y)} ${svgRound(c2x)},${svgRound(c2y)} ${svgRound(p2.x)},${svgRound(p2.y)}`;
  }
  return path;
}

/** Trailing moving average; early points average the days available so far. */
export function movingAverageSeries(values: readonly number[], window = 7): number[] {
  const w = Math.max(1, Math.round(finiteNumber(window, 7)));
  const out: number[] = [];
  let sum = 0;
  for (let i = 0; i < values.length; i += 1) {
    const cur = Math.max(0, n(values[i]));
    sum += cur;
    if (i >= w) sum -= Math.max(0, n(values[i - w]));
    out.push(Math.max(0, sum / Math.min(i + 1, w)));
  }
  return out;
}

function finiteNumber(value: unknown, fallback: number): number {
  const x = Number(value);
  return Number.isFinite(x) ? x : fallback;
}

export function areaTrendChart(
  daily: readonly DailyChartEntry[],
  options: AreaTrendChartOptions = {},
): AreaTrendChartModel {
  const width = options.width ?? 900;
  const height = options.height ?? 320;
  const padTop = options.padTop ?? 16;
  const padRight = options.padRight ?? 18;
  const padBottom = options.padBottom ?? 30;
  const padLeft = options.padLeft ?? 64;
  const metric: ChartMetric = options.metric === 'cost' ? 'cost' : 'tokens';

  const arr = (Array.isArray(daily) ? daily : []).map((d) => ({
    label: String(d.date),
    value: Math.max(0, n(d[metric])),
  }));
  const values = arr.map((p) => p.value);
  const maxVal = Math.max(metric === 'cost' ? 0.01 : 1, ...values);
  const innerW = Math.max(0, width - padLeft - padRight);
  const innerH = Math.max(0, height - padTop - padBottom);
  const baseline = padTop + innerH;
  const xOf = (i: number): number => padLeft + (arr.length <= 1 ? innerW / 2 : (innerW * i) / (arr.length - 1));
  const yOf = (value: number): number => {
    const clamped = Math.max(0, n(value));
    return Math.max(padTop, Math.min(baseline, baseline - (innerH * clamped) / maxVal));
  };

  const points: AreaPoint[] = arr.map((p, i) => ({
    label: p.label,
    value: p.value,
    x: xOf(i),
    y: yOf(p.value),
  }));
  const maValues = movingAverageSeries(values, options.maWindow ?? 7);
  const maPoints: AreaPoint[] = maValues.map((value, i) => ({
    label: arr[i].label,
    value,
    x: xOf(i),
    y: yOf(value),
  }));

  const yBounds = { minY: padTop, maxY: baseline };
  const linePath = smoothLinePath(points, yBounds);
  const areaPath = points.length
    ? `${linePath} L${svgRound(points[points.length - 1].x)},${svgRound(baseline)} L${svgRound(points[0].x)},${svgRound(baseline)} Z`
    : '';

  let peak: AreaPoint | null = null;
  let peakIndex = -1;
  points.forEach((point, i) => {
    if (!peak || point.value > peak.value) {
      peak = point;
      peakIndex = i;
    }
  });

  return {
    width,
    height,
    plot: { x: padLeft, y: padTop, w: innerW, h: innerH },
    maxVal,
    points,
    maPoints,
    linePath,
    areaPath,
    maPath: smoothLinePath(maPoints, yBounds),
    peak,
    peakIndex,
  };
}

export const VENDOR_COLORS: Readonly<Record<string, string>> = Object.freeze({
  claude: '#cc7c5e',
  codex: '#49a3b0',
  opencode: '#8e98a6',
  hermes: '#d4af37',
  openclaw: '#ff4d4d',
  cursor: '#93a2b8',
  antigravity: '#4285f4',
  cline: '#9d4edd',
  amp: '#f34e3f',
  droid: '#8c96a4',
  kimi: '#6e7e99',
  qwen: '#615ced',
  grok: '#a6b1c2',
  copilot: '#7f92ad',
  omp: '#ed4abf',
  zed: '#4173e7',
  kilo: '#f8f676',
  commandcode: '#8c4edd',
  mimo: '#ff6900',
  muse: '#0866ff',
  zcode: '#7b8fa8',
  kiro: '#9046ff',
  codebuddy: '#6c4dff',
  workbuddy: '#0dc8a5',
  qodercn: '#2adb5c',
  qoder: '#2adb5c',
  reasonix: '#4d6bfe',
  dsh: '#4d6bfe',
  cherrystudio: '#ea5e5d',
  lmstudio: '#6c5ce7',
  unsloth: '#40b85a',
  openrouter: '#6566f1',
  gemini: '#4285f4',
  deepseek: '#4d6bfe',
  xai: '#9ba6b8',
  meta: '#1d65c1',
  mistral: '#fa520f',
  moonshot: '#6e7e99',
  zai: '#6b85a8',
  cohere: '#39594d',
  xiaomi: '#ff6900',
  minimax: '#f23f5d',
  doubao: '#5064ff',
  hunyuan: '#277de3',
  volcengine: '#006eff',
  ollama: '#5fbf8a',
  trae: '#32f08c',
  alibaba: '#615ced',
  stepfun: '#58b8d6',
  nvidia: '#74b71b',
  thirdparty: '#8090a6',
  lingoball: '#b7ead4',
  default: '#6ab4f0',
});

const FALLBACK_MODEL_COLORS = ['#6ab4f0', '#5fbf8a', '#a57df0', '#d97bc4', '#f0d66a', '#f06a7b'];

export function modelVendorFor(model: string): string | null {
  const name = String(model || '').toLowerCase();
  if (/^(cursor-)?auto$/.test(name)) return 'cursor';
  if (/claude|anthropic|sonnet|opus|haiku/.test(name)) return 'claude';
  if (/gpt|openai|codex|^o[134](?:-|$)|o[134]-(mini|pro|preview)|chatgpt/.test(name)) return 'codex';
  if (/gemini|gemma|google/.test(name)) return 'gemini';
  if (/grok|xai/.test(name)) return 'xai';
  if (/deepseek/.test(name)) return 'deepseek';
  if (/nemotron|nvidia/.test(name)) return 'nvidia';
  if (/llama|meta|muse-spark(?:-|$)/.test(name)) return 'meta';
  if (/mistral|mixtral|codestral/.test(name)) return 'mistral';
  if (/qwen|qwq|qvq|qmodel/.test(name)) return 'qwen';
  if (/kimi|moonshot|k2d6-agent|k3-agent|(?:^|[^a-z0-9])k[23](?:[^a-z0-9]|$)/.test(name)) return 'kimi';
  if (/chatglm|\bglm-|\bzai\b|z\.ai|zhipu/.test(name)) return 'zai';
  if (/cohere|command-r/.test(name)) return 'cohere';
  if (/mimo|xiaomi/.test(name)) return 'xiaomi';
  if (/minimax|\babab/.test(name)) return 'minimax';
  if (/doubao|\bseed(?:-|$)/.test(name)) return 'doubao';
  if (/stepfun|step-/.test(name)) return 'stepfun';
  if (/hy\d|hunyuan/.test(name)) return 'hunyuan';
  if (/^swe[-_]|devin|cognition/.test(name)) return 'devin';
  if (/^big-pickle$/.test(name)) return 'opencode';
  return null;
}

export function modelColor(model: string): string {
  const vendor = modelVendorFor(model);
  if (vendor && VENDOR_COLORS[vendor]) return VENDOR_COLORS[vendor];
  const name = String(model || '').toLowerCase();
  let hash = 0;
  for (let i = 0; i < name.length; i += 1) {
    hash = (hash * 31 + name.charCodeAt(i)) | 0;
  }
  return FALLBACK_MODEL_COLORS[Math.abs(hash) % FALLBACK_MODEL_COLORS.length];
}

export function clientColor(clientId: string): string {
  const key = canonicalClientKey(clientId).toLowerCase();
  return VENDOR_COLORS[key] ?? modelColor(key);
}

export function displayColor(hex: string): string {
  const m = /^#([0-9a-fA-F]{6})$/.exec(String(hex || ''));
  if (!m) return hex || '#6ab4f0';
  const r = parseInt(m[1].slice(0, 2), 16);
  const g = parseInt(m[1].slice(2, 4), 16);
  const b = parseInt(m[1].slice(4, 6), 16);
  const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  if (lum >= 42) return hex;
  const lift = (c: number): number => Math.round(c + (205 - c) * 0.62);
  return `rgb(${lift(r)}, ${lift(g)}, ${lift(b)})`;
}

const MODEL_CHANNEL_PREFIXES = new Set([
  'zhipu',
  'zai',
  'openai',
  'anthropic',
  'google',
  'gemini',
  'deepseek',
  'openrouter',
  'dashscope',
  'alibaba',
  'moonshot',
  'kimi',
  'minimax',
  'volcengine',
  'doubao',
  'custom',
  'relay',
  'thirdparty',
]);

function stripModelRoutingPrefix(rawModel: string, provider?: string | null): string {
  let clean = String(rawModel ?? '').trim();
  if (!clean) return '';
  clean = clean.replace(/^[0-9a-f]{8}-[0-9a-f]{4}-[^:]+:/i, '');
  const colonIdx = clean.indexOf(':');
  if (colonIdx > 0) {
    const prefix = clean.slice(0, colonIdx).trim().toLowerCase();
    const provLow = String(provider ?? '').trim().toLowerCase();
    if (MODEL_CHANNEL_PREFIXES.has(prefix) || (provLow && prefix === provLow)) {
      clean = clean.slice(colonIdx + 1).trim();
    }
  }
  const slashIdx = clean.lastIndexOf('/');
  if (slashIdx >= 0 && slashIdx < clean.length - 1) {
    clean = clean.slice(slashIdx + 1).trim();
  }
  return clean;
}

export function canonicalModelKey(rawModel: string | null | undefined, provider?: string | null): string {
  const stripped = stripModelRoutingPrefix(String(rawModel ?? ''), provider);
  if (!stripped) return '';
  return stripped
    .toLowerCase()
    .replace(/[\s_]+/g, '-')
    .replace(/-+/g, '-')
    .replace(/^-|-$/g, '');
}

export function mergeModelUsageItems(models: readonly ModelUsageItem[]): ModelUsageItem[] {
  const list = Array.isArray(models) ? models : [];
  const groups = new Map<
    string,
    ModelUsageItem & { _weightedMsSum: number; _weightedMsTok: number; _bestDisplayScore: number }
  >();

  for (const item of list) {
    const cleanModel = stripModelRoutingPrefix(item.model, item.provider) || item.model.trim();
    const key = canonicalModelKey(item.model, item.provider) || item.model.trim().toLowerCase();
    if (!key) continue;

    const hasSlashOrPrefix = item.model.includes('/') || /^[a-z0-9_-]{2,24}:/i.test(item.model) && !/:\d+[bm]$/i.test(item.model);
    const displayScore = (hasSlashOrPrefix ? 0 : 1000) - cleanModel.length;
    const tok = Math.max(0, n(item.total_tokens));
    const ms = item.ms_per_1k_tokens != null && Number.isFinite(item.ms_per_1k_tokens) && item.ms_per_1k_tokens >= 0
      ? item.ms_per_1k_tokens
      : null;

    const existing = groups.get(key);
    if (!existing) {
      groups.set(key, {
        ...item,
        model: cleanModel,
        input_tokens: Math.max(0, n(item.input_tokens)),
        output_tokens: Math.max(0, n(item.output_tokens)),
        cache_read_tokens: Math.max(0, n(item.cache_read_tokens)),
        reasoning_tokens: Math.max(0, n(item.reasoning_tokens)),
        total_tokens: tok,
        cost_usd: Math.max(0, n(item.cost_usd)),
        message_count: Math.max(0, n(item.message_count)),
        ms_per_1k_tokens: ms,
        _weightedMsSum: ms != null && tok > 0 ? ms * tok : 0,
        _weightedMsTok: ms != null && tok > 0 ? tok : 0,
        _bestDisplayScore: displayScore,
      });
    } else {
      existing.input_tokens += Math.max(0, n(item.input_tokens));
      existing.output_tokens += Math.max(0, n(item.output_tokens));
      existing.cache_read_tokens += Math.max(0, n(item.cache_read_tokens));
      existing.reasoning_tokens += Math.max(0, n(item.reasoning_tokens));
      existing.total_tokens += tok;
      existing.cost_usd += Math.max(0, n(item.cost_usd));
      existing.message_count += Math.max(0, n(item.message_count));
      if (ms != null && tok > 0) {
        existing._weightedMsSum += ms * tok;
        existing._weightedMsTok += tok;
      }
      if (existing._weightedMsTok > 0) {
        existing.ms_per_1k_tokens = existing._weightedMsSum / existing._weightedMsTok;
      }
      if (displayScore > existing._bestDisplayScore) {
        existing.model = cleanModel;
        existing._bestDisplayScore = displayScore;
      }
    }
  }

  return [...groups.values()].map(({ _weightedMsSum: _a, _weightedMsTok: _b, _bestDisplayScore: _c, ...item }) => item);
}

export function buildPatchedDailyEntries(
  snapshot: MonitorSnapshot,
  todayKey: string = localDayKey(),
): DailyChartEntry[] {
  const allClients = snapshot.periods?.all?.clients ?? [];
  const clientModelShares = new Map<string, Array<{ model: string; share: number }>>();
  for (const client of allClients) {
    const total = client.total_tokens || 0;
    if (total <= 0 || !client.models.length) continue;
    const mergedModels = mergeModelUsageItems(client.models);
    clientModelShares.set(
      canonicalClientKey(client.id).toLowerCase(),
      mergedModels.map((m) => ({ model: m.model, share: m.total_tokens / total })),
    );
  }

  const byDate = new Map<string, DailyChartEntry>();
  for (const bucket of snapshot.daily_history ?? []) {
    const dayKey = String(bucket.date ?? '').slice(0, 10);
    if (!/^\d{4}-\d{2}-\d{2}$/.test(dayKey)) continue;
    const perClient: Record<string, UsageMetricValue> = {};
    const perModel: Record<string, UsageMetricValue> = {};

    for (const [cid, rawToks] of Object.entries(bucket.by_client || {})) {
      const toks = Math.max(0, n(rawToks));
      const cost = Math.max(0, n(bucket.by_client_cost?.[cid]));
      const cKey = canonicalClientKey(cid);
      const prevC = perClient[cKey] ?? { tokens: 0, cost: 0 };
      perClient[cKey] = { tokens: prevC.tokens + toks, cost: prevC.cost + cost };

      const shares = clientModelShares.get(cKey.toLowerCase());
      if (shares && shares.length > 0) {
        for (const s of shares) {
          const mKey = stripModelRoutingPrefix(s.model) || s.model;
          const prevM = perModel[mKey] ?? { tokens: 0, cost: 0 };
          perModel[mKey] = {
            tokens: prevM.tokens + toks * s.share,
            cost: prevM.cost + cost * s.share,
          };
        }
      } else {
        const prevM = perModel[cKey] ?? { tokens: 0, cost: 0 };
        perModel[cKey] = { tokens: prevM.tokens + toks, cost: prevM.cost + cost };
      }
    }

    byDate.set(dayKey, {
      date: dayKey,
      tokens: Math.max(0, n(bucket.total_tokens)),
      cost: Math.max(0, n(bucket.cost_usd)),
      perClient,
      perModel,
    });
  }

  const cleanToday = String(todayKey ?? '').slice(0, 10);
  const liveTodayTokens = Math.max(0, n(snapshot.periods?.today?.total_tokens));
  const liveTodayCost = Math.max(0, n(snapshot.periods?.today?.cost_usd));
  if (/^\d{4}-\d{2}-\d{2}$/.test(cleanToday)) {
    const existing = byDate.get(cleanToday);
    if (existing || liveTodayTokens > 0 || liveTodayCost > 0) {
      const targetTokens = Math.max(existing?.tokens ?? 0, liveTodayTokens);
      const targetCost = Math.max(existing?.cost ?? 0, liveTodayCost);
      const perClient: Record<string, UsageMetricValue> = { ...(existing?.perClient ?? {}) };
      const perModel: Record<string, UsageMetricValue> = { ...(existing?.perModel ?? {}) };

      for (const c of snapshot.periods?.today?.clients ?? []) {
        const cKey = canonicalClientKey(c.id);
        const prevC = perClient[cKey] ?? { tokens: 0, cost: 0 };
        perClient[cKey] = {
          tokens: Math.max(prevC.tokens, Math.max(0, n(c.total_tokens))),
          cost: Math.max(prevC.cost, Math.max(0, n(c.cost_usd))),
        };
        for (const m of mergeModelUsageItems(c.models ?? [])) {
          const mKey = stripModelRoutingPrefix(m.model, m.provider) || m.model;
          const prevM = perModel[mKey] ?? { tokens: 0, cost: 0 };
          perModel[mKey] = {
            tokens: Math.max(prevM.tokens, Math.max(0, n(m.total_tokens))),
            cost: Math.max(prevM.cost, Math.max(0, n(m.cost_usd))),
          };
        }
      }

      const clientSumTok = sumMetric(perClient, 'tokens');
      const clientSumCost = sumMetric(perClient, 'cost');
      if (targetTokens > clientSumTok || targetCost > clientSumCost) {
        const topClient =
          Object.entries(perClient).sort((a, b) => b[1].tokens - a[1].tokens)[0]?.[0] ?? 'lingoball';
        const prevTop = perClient[topClient] ?? { tokens: 0, cost: 0 };
        perClient[topClient] = {
          tokens: prevTop.tokens + Math.max(0, targetTokens - clientSumTok),
          cost: prevTop.cost + Math.max(0, targetCost - clientSumCost),
        };
      }

      const modelSumTok = sumMetric(perModel, 'tokens');
      const modelSumCost = sumMetric(perModel, 'cost');
      if (targetTokens > modelSumTok || targetCost > modelSumCost) {
        const topModel =
          Object.entries(perModel).sort((a, b) => b[1].tokens - a[1].tokens)[0]?.[0] ?? 'lingoball';
        const prevM = perModel[topModel] ?? { tokens: 0, cost: 0 };
        perModel[topModel] = {
          tokens: prevM.tokens + Math.max(0, targetTokens - modelSumTok),
          cost: prevM.cost + Math.max(0, targetCost - modelSumCost),
        };
      }

      byDate.set(cleanToday, {
        date: cleanToday,
        tokens: targetTokens,
        cost: targetCost,
        perClient,
        perModel,
      });
    }
  }

  return [...byDate.values()].sort((a, b) => a.date.localeCompare(b.date));
}

export function fillCalendarDailyEntries(
  entries: readonly DailyChartEntry[],
  startDate: string,
  endDate: string,
): DailyChartEntry[] {
  const start = calendarKey(startDate);
  const end = calendarKey(endDate);
  if (!start || !end || end < start) {
    return [...entries];
  }
  const span = daysBetweenKeys(start, end);
  if (span > 730) return [...entries];
  const map = new Map<string, DailyChartEntry>();
  for (const e of entries) {
    const k = String(e.date ?? '').slice(0, 10);
    if (/^\d{4}-\d{2}-\d{2}$/.test(k)) map.set(k, e);
  }
  const out: DailyChartEntry[] = [];
  for (let i = 0; i <= span; i += 1) {
    const key = addDaysUTC(start, i);
    out.push(map.get(key) ?? { date: key, tokens: 0, cost: 0, perClient: {}, perModel: {} });
  }
  return out;
}

export function clampDaily<T extends { date?: unknown }>(
  daily: readonly T[],
  rangeDays: number | 'all',
  endDate?: string,
): T[] {
  const arr = Array.isArray(daily) ? [...daily] : [];
  if (rangeDays === 'all') return arr;
  const num = Number(rangeDays);
  if (!Number.isFinite(num) || num <= 0) return arr;
  const days = Math.max(1, Math.round(num));

  let maxDate = calendarKey(endDate);
  if (!maxDate) {
    for (const item of arr) {
      const k = calendarKey(item?.date);
      if (k && (!maxDate || k > maxDate)) {
        maxDate = k;
      }
    }
  }
  if (!maxDate) return arr.slice(-days);

  const startKey = addDaysUTC(maxDate, -(days - 1));
  return arr.filter((item) => {
    const k = calendarKey(item?.date);
    return !!k && k >= startKey && k <= maxDate;
  });
}

export type TrendBucket = 'day' | 'week' | 'month';

/**
 * Re-buckets daily entries into day / week (Monday start) / month aggregates.
 * Week keys are the Monday `YYYY-MM-DD`; month keys are `YYYY-MM`.
 */
export function aggregateDailyEntries(
  daily: readonly DailyChartEntry[],
  bucket: TrendBucket,
): DailyChartEntry[] {
  const rows = Array.isArray(daily) ? daily : [];
  if (bucket !== 'week' && bucket !== 'month') {
    return rows.map((row) => ({ ...row }));
  }

  const order: string[] = [];
  const groups = new Map<string, DailyChartEntry>();

  for (const row of rows) {
    const dayKey = String(row?.date ?? '').slice(0, 10);
    if (dayKey.length !== 10) continue;
    const key = bucket === 'week' ? weekStartKey(dayKey) : dayKey.slice(0, 7);
    let group = groups.get(key);
    if (!group) {
      group = { date: key, tokens: 0, cost: 0, perClient: {}, perModel: {} };
      groups.set(key, group);
      order.push(key);
    }
    group.tokens += n(row.tokens);
    group.cost += n(row.cost);
    mergeMetricMap(group.perClient!, row.perClient);
    mergeMetricMap(group.perModel!, row.perModel);
  }

  return order
    .sort((a, b) => a.localeCompare(b))
    .map((key) => {
      const group = groups.get(key)!;
      return {
        ...group,
        perClient: group.perClient && Object.keys(group.perClient).length ? group.perClient : undefined,
        perModel: group.perModel && Object.keys(group.perModel).length ? group.perModel : undefined,
      };
    });
}

function mergeMetricMap(
  target: Record<string, UsageMetricValue>,
  source: Record<string, UsageMetricValue> | undefined,
): void {
  if (!source) return;
  for (const [key, value] of Object.entries(source)) {
    const prev = target[key] ?? { tokens: 0, cost: 0 };
    target[key] = { tokens: prev.tokens + n(value?.tokens), cost: prev.cost + n(value?.cost) };
  }
}

export function svgRound(v: number): number {
  return Math.round(v * 100) / 100;
}

export function escapeXml(value: unknown): string {
  return String(value ?? '').replace(/[<>&"']/g, (c) => {
    if (c === '<') return '&lt;';
    if (c === '>') return '&gt;';
    if (c === '&') return '&amp;';
    if (c === '"') return '&quot;';
    return '&#39;';
  });
}

function axisText(label: string, x: number, y: number): string {
  return label
    ? `<text class="axis-label" x="${svgRound(x)}" y="${svgRound(y)}" text-anchor="middle">${escapeXml(label)}</text>`
    : '';
}

function yAxisSvg(
  p: ChartPlotRect,
  maxVal: number,
  ticks: number,
  formatTick: (v: number) => string,
): string {
  if (!(ticks > 0)) return '';
  let out = '';
  for (let i = 0; i <= ticks; i += 1) {
    const value = (maxVal * i) / ticks;
    const y = p.y + p.h - (p.h * i) / ticks;
    out += `<line class="grid-line" x1="${svgRound(p.x)}" y1="${svgRound(y)}" x2="${svgRound(p.x + p.w)}" y2="${svgRound(y)}"></line>`;
    out += `<text class="axis-label y-axis" x="${svgRound(p.x - 8)}" y="${svgRound(y + 3)}" text-anchor="end">${escapeXml(formatTick(value))}</text>`;
  }
  return out;
}

function topRoundedPath(x: number, y: number, w: number, h: number, r: number): string {
  const rr = Math.max(0, Math.min(r, w / 2, h));
  return (
    `M${svgRound(x)},${svgRound(y + h)} L${svgRound(x)},${svgRound(y + rr)} `
    + `Q${svgRound(x)},${svgRound(y)} ${svgRound(x + rr)},${svgRound(y)} `
    + `L${svgRound(x + w - rr)},${svgRound(y)} `
    + `Q${svgRound(x + w)},${svgRound(y)} ${svgRound(x + w)},${svgRound(y + rr)} `
    + `L${svgRound(x + w)},${svgRound(y + h)} Z`
  );
}

export interface BarsChartSvgOptions {
  colorFor?: (key: string) => string;
  titleOf?: (bar: StackedBarItem) => string;
  axisLabel?: (bar: StackedBarItem, index: number, bars: readonly StackedBarItem[]) => string;
  yTicks?: number;
  formatTick?: (v: number) => string;
  radius?: number;
  withCrosshair?: boolean;
}

export function barsChartSvg(
  model: DailyBarsChartModel,
  options: BarsChartSvgOptions = {},
): string {
  const colorFor = options.colorFor ?? ((key: string) => displayColor(clientColor(key)));
  const titleOf = options.titleOf ?? (() => '');
  const axisLabel = options.axisLabel ?? (() => '');
  const yTicks = options.yTicks ?? 4;
  const formatTick = options.formatTick ?? ((v: number) => String(Math.round(v)));
  const radius = options.radius ?? 3;
  const withCrosshair = options.withCrosshair ?? true;

  if (!model.bars.length) {
    return renderEmptyChartSvg(model.width, model.height, '暂无该周期的用量趋势数据');
  }

  const p = model.plot;
  const grid = yAxisSvg(p, model.maxTotal, yTicks, formatTick);
  const parts = model.bars
    .map((bar) => {
      const segs = bar.segments;
      const top = segs.length - 1;
      const drawn = segs
        .map((s, i) => {
          const h = Math.max(0, s.height);
          const fill = escapeXml(colorFor(s.key));
          if (i === top && h > 0) {
            return `<path d="${topRoundedPath(s.x, s.y, s.width, h, radius)}" fill="${fill}" class="bar-seg"></path>`;
          }
          return `<rect x="${svgRound(s.x)}" y="${svgRound(s.y)}" width="${svgRound(s.width)}" height="${svgRound(h)}" fill="${fill}" class="bar-seg"></rect>`;
        })
        .join('');
      const tip = titleOf(bar);
      const title = tip ? `<title>${escapeXml(tip)}</title>` : '';
      const hover = `<rect data-i="${bar.index}" data-cx="${svgRound(bar.x + bar.width / 2)}" x="${svgRound(bar.x)}" y="${svgRound(p.y)}" width="${svgRound(bar.width)}" height="${svgRound(p.h)}" class="bar-hover">${title}</rect>`;
      const label = axisText(axisLabel(bar, bar.index, model.bars), bar.x + bar.width / 2, model.height - 4);
      const stack = `<g class="bar-stack" data-motion-key="${encodeURIComponent(String(bar.label))}">${drawn}</g>`;
      return stack + hover + label;
    })
    .join('');
  const baseline = `<line class="axis-base" x1="${svgRound(p.x)}" y1="${svgRound(p.y + p.h)}" x2="${svgRound(p.x + p.w)}" y2="${svgRound(p.y + p.h)}"></line>`;
  const crosshair = withCrosshair
    ? `<g class="chart-crosshair" hidden><line class="crosshair-line crosshair-v" x1="0" y1="${svgRound(p.y)}" x2="0" y2="${svgRound(p.y + p.h)}"></line><line class="crosshair-line crosshair-h" x1="${svgRound(p.x)}" y1="0" x2="${svgRound(p.x + p.w)}" y2="0"></line></g>`
    : '';

  return `<svg class="dash-chart" viewBox="0 0 ${model.width} ${model.height}" width="100%" height="100%">${grid}${baseline}${parts}${crosshair}</svg>`;
}

export interface CandleChartSvgOptions {
  titleOf?: (candle: CandleItem) => string;
  axisLabel?: (candle: CandleItem, index: number, candles: readonly CandleItem[]) => string;
  yTicks?: number;
  formatTick?: (v: number) => string;
  withCrosshair?: boolean;
}

export function candleChartSvg(
  model: CandleChartModel,
  options: CandleChartSvgOptions = {},
): string {
  const titleOf = options.titleOf ?? (() => '');
  const axisLabel = options.axisLabel ?? (() => '');
  const yTicks = options.yTicks ?? 4;
  const formatTick = options.formatTick ?? ((v: number) => String(Math.round(v)));
  const withCrosshair = options.withCrosshair ?? true;

  if (!model.candles.length) {
    return renderEmptyChartSvg(model.width, model.height, '暂无可用于 K 线聚合的日度数据');
  }

  const p = model.plot;
  const grid = yAxisSvg(p, model.maxVal, yTicks, formatTick);
  const parts = model.candles
    .map((c, i) => {
      const cls = c.up ? 'candle-up' : 'candle-down';
      const bodyHeight = Math.max(1.5, c.bodyHeight);
      const bodyMid = c.bodyY + bodyHeight / 2;
      const wick =
        `<line class="candle-wick candle-wick-high ${cls}" x1="${svgRound(c.wickX)}" y1="${svgRound(bodyMid)}" x2="${svgRound(c.wickX)}" y2="${svgRound(c.yHigh)}"></line>`
        + `<line class="candle-wick candle-wick-low ${cls}" x1="${svgRound(c.wickX)}" y1="${svgRound(bodyMid)}" x2="${svgRound(c.wickX)}" y2="${svgRound(c.yLow)}"></line>`;
      const body = `<rect class="candle-body ${cls}" x="${svgRound(c.x)}" y="${svgRound(c.bodyY)}" width="${svgRound(c.width)}" height="${svgRound(bodyHeight)}" rx="1"></rect>`;
      const tip = titleOf(c);
      const title = tip ? `<title>${escapeXml(tip)}</title>` : '';
      const hover = `<rect data-i="${i}" data-cx="${svgRound(c.wickX)}" x="${svgRound(c.x)}" y="${svgRound(p.y)}" width="${svgRound(c.width)}" height="${svgRound(p.h)}" class="bar-hover">${title}</rect>`;
      const label = axisText(axisLabel(c, i, model.candles), c.wickX, model.height - 4);
      const candle = `<g class="candle-stack" data-motion-key="${encodeURIComponent(String(c.key))}">${wick}${body}</g>`;
      return candle + hover + label;
    })
    .join('');

  const baseline = `<line class="axis-base" x1="${svgRound(p.x)}" y1="${svgRound(p.y + p.h)}" x2="${svgRound(p.x + p.w)}" y2="${svgRound(p.y + p.h)}"></line>`;
  const crosshair = withCrosshair
    ? `<g class="chart-crosshair" hidden><line class="crosshair-line crosshair-v" x1="0" y1="${svgRound(p.y)}" x2="0" y2="${svgRound(p.y + p.h)}"></line><line class="crosshair-line crosshair-h" x1="${svgRound(p.x)}" y1="0" x2="${svgRound(p.x + p.w)}" y2="0"></line></g>`
    : '';

  return `<svg class="dash-chart" viewBox="0 0 ${model.width} ${model.height}" width="100%" height="100%">${grid}${baseline}${parts}${crosshair}</svg>`;
}

export interface AreaTrendChartSvgOptions {
  yTicks?: number;
  formatTick?: (v: number) => string;
  formatValue?: (v: number) => string;
  axisLabel?: (point: AreaPoint, index: number, points: readonly AreaPoint[]) => string;
  withCrosshair?: boolean;
  gradientId?: string;
  seriesLabel?: string;
  maLabel?: string;
  palette?: { low: string; midLow: string; midHigh: string; peak: string; ma: string };
}

export function areaTrendChartSvg(
  model: AreaTrendChartModel,
  options: AreaTrendChartSvgOptions = {},
): string {
  const yTicks = options.yTicks ?? 4;
  const formatTick = options.formatTick ?? ((v: number) => String(Math.round(v)));
  const formatValue = options.formatValue ?? formatTick;
  const axisLabel = options.axisLabel ?? (() => '');
  const withCrosshair = options.withCrosshair ?? true;
  const gid = String(options.gradientId ?? 'dashAreaTrend');
  const seriesLabel = options.seriesLabel ?? '每日走势';
  const maLabel = options.maLabel ?? '7 日均线';
  const pal = options.palette ?? {
    low: '#57a69c',
    midLow: '#669df6',
    midHigh: '#9b72cb',
    peak: '#e08286',
    ma: '#94b8e8',
  };

  if (!model.points.length) {
    return renderEmptyChartSvg(model.width, model.height, '暂无该周期的用量趋势数据');
  }

  const p = model.plot;
  const yTop = svgRound(p.y);
  const yBot = svgRound(p.y + p.h);
  const defs =
    `<defs>`
    + `<linearGradient id="${escapeXml(gid)}Fill" gradientUnits="userSpaceOnUse" x1="0" y1="${yTop}" x2="0" y2="${yBot}">`
    + `<stop offset="0%" stop-color="${escapeXml(pal.peak)}" stop-opacity="0.38"></stop>`
    + `<stop offset="35%" stop-color="${escapeXml(pal.midHigh)}" stop-opacity="0.24"></stop>`
    + `<stop offset="70%" stop-color="${escapeXml(pal.midLow)}" stop-opacity="0.11"></stop>`
    + `<stop offset="100%" stop-color="${escapeXml(pal.low)}" stop-opacity="0.01"></stop>`
    + `</linearGradient>`
    + `<linearGradient id="${escapeXml(gid)}Line" gradientUnits="userSpaceOnUse" x1="0" y1="${yTop}" x2="0" y2="${yBot}">`
    + `<stop offset="0%" stop-color="${escapeXml(pal.peak)}"></stop>`
    + `<stop offset="34%" stop-color="${escapeXml(pal.midHigh)}"></stop>`
    + `<stop offset="68%" stop-color="${escapeXml(pal.midLow)}"></stop>`
    + `<stop offset="100%" stop-color="${escapeXml(pal.low)}"></stop>`
    + `</linearGradient>`
    + `<linearGradient id="${escapeXml(gid)}LegendLine" x1="0" y1="0" x2="1" y2="0">`
    + `<stop offset="0%" stop-color="${escapeXml(pal.low)}"></stop>`
    + `<stop offset="45%" stop-color="${escapeXml(pal.midLow)}"></stop>`
    + `<stop offset="78%" stop-color="${escapeXml(pal.midHigh)}"></stop>`
    + `<stop offset="100%" stop-color="${escapeXml(pal.peak)}"></stop>`
    + `</linearGradient>`
    + `<filter id="${escapeXml(gid)}Glow" x="-120%" y="-120%" width="340%" height="340%" color-interpolation-filters="sRGB">`
    + `<feDropShadow dx="0" dy="0" stdDeviation="3.4" flood-color="${escapeXml(pal.peak)}" flood-opacity="0.88"></feDropShadow>`
    + `</filter>`
    + `</defs>`;

  const grid = yAxisSvg(p, model.maxVal, yTicks, formatTick);
  const baseline = `<line class="axis-base" x1="${svgRound(p.x)}" y1="${svgRound(p.y + p.h)}" x2="${svgRound(p.x + p.w)}" y2="${svgRound(p.y + p.h)}"></line>`;

  const fill = model.areaPath
    ? `<path class="area-fill" d="${model.areaPath}" fill="url(#${escapeXml(gid)}Fill)"></path>`
    : '';
  const line = model.linePath
    ? `<path class="area-line" d="${model.linePath}" fill="none" stroke="url(#${escapeXml(gid)}Line)"></path>`
    : '';
  const maLine = model.maPath
    ? `<path class="area-ma-line" d="${model.maPath}" fill="none" stroke="${escapeXml(pal.ma)}"></path>`
    : '';

  const slot = model.points.length > 1 ? p.w / (model.points.length - 1) : p.w;
  const hovers = model.points
    .map((point, i) => {
      const w = Math.max(4, Math.min(slot, p.w));
      const x = Math.max(p.x, Math.min(p.x + p.w - w, point.x - w / 2));
      const label = axisLabel(point, i, model.points);
      const labelSvg = label
        ? `<text class="axis-label" x="${svgRound(point.x)}" y="${svgRound(model.height - 4)}" text-anchor="middle">${escapeXml(label)}</text>`
        : '';
      return (
        `<rect data-i="${i}" data-cx="${svgRound(point.x)}" x="${svgRound(x)}" y="${svgRound(p.y)}" width="${svgRound(w)}" height="${svgRound(p.h)}" class="bar-hover area-hover"></rect>`
        + labelSvg
      );
    })
    .join('');

  const peakLabelY = model.peak
    ? model.peak.y <= p.y + 14
      ? model.peak.y + 17
      : model.peak.y - 10
    : p.y + 12;
  const peakSvg = model.peak
    ? `<g class="area-peak"><circle cx="${svgRound(model.peak.x)}" cy="${svgRound(model.peak.y)}" r="4.5" fill="${escapeXml(pal.peak)}" filter="url(#${escapeXml(gid)}Glow)"></circle>`
      + `<text x="${svgRound(model.peak.x)}" y="${svgRound(peakLabelY)}" text-anchor="middle">${escapeXml(formatValue(model.peak.value))}</text></g>`
    : '';

  const peakOnRight = Boolean(model.peak && model.peak.x > p.x + p.w * 0.55);
  const legendX = peakOnRight ? p.x + 12 : Math.max(p.x + 8, p.x + p.w - 178);
  const legendY = p.y + 8;
  const legend =
    `<g class="area-legend" transform="translate(${svgRound(legendX)},${svgRound(legendY)})">`
    + `<rect class="area-legend-bg" x="0" y="0" width="170" height="42" rx="7"></rect>`
    + `<rect x="9" y="12" width="14" height="2.2" rx="1.1" fill="url(#${escapeXml(gid)}LegendLine)"></rect>`
    + `<text class="area-legend-text" x="28" y="16.5">${escapeXml(seriesLabel)}</text>`
    + `<line class="area-legend-ma" x1="9" y1="29" x2="23" y2="29" stroke="${escapeXml(pal.ma)}"></line>`
    + `<text class="area-legend-text" x="28" y="33">${escapeXml(maLabel)}</text>`
    + `</g>`;

  const crosshair = withCrosshair
    ? `<g class="chart-crosshair" hidden><line class="crosshair-line crosshair-v" x1="0" y1="${svgRound(p.y)}" x2="0" y2="${svgRound(p.y + p.h)}"></line><line class="crosshair-line crosshair-h" x1="${svgRound(p.x)}" y1="0" x2="${svgRound(p.x + p.w)}" y2="0"></line></g>`
    : '';

  return `<svg class="dash-chart dash-area-chart" viewBox="0 0 ${model.width} ${model.height}" width="100%" height="100%">${defs}${grid}${baseline}${fill}${line}${maLine}${peakSvg}${hovers}${legend}${crosshair}</svg>`;
}

export interface HeatmapSvgOptions {
  titleOf?: (cell: HeatmapCell) => string;
  monthLabel?: (m: HeatmapMonthLabel) => string;
  radius?: number;
  glowFilterId?: string;
  spotlightId?: string;
  spotlightRadius?: number;
  initialHidden?: boolean;
}

export function heatmapSvg(model: HeatmapModel, options: HeatmapSvgOptions = {}): string {
  const titleOf = options.titleOf ?? (() => '');
  const monthLabel = options.monthLabel ?? ((m: HeatmapMonthLabel) => m.label);
  const radius = options.radius ?? 3;
  const glowFilterId = String(options.glowFilterId ?? 'dashHeatGlow');
  const spotlightId = String(options.spotlightId ?? 'dashHeatmapSpotlight');
  const spotlightRadius = svgRound(Math.max(1, options.spotlightRadius ?? 86));
  const initialHidden = options.initialHidden === true;

  if (!model.cells.length) {
    return renderEmptyChartSvg(600, 112, '暂无 370 天活跃热力数据');
  }

  const botPad = 18;
  const modelWidth = Math.max(0, Number(model.width) || 0);
  const modelHeight = Math.max(0, Number(model.height) || 0);
  const pitch = (model.cell || 11) + (model.gap || 2);
  const spotlightGradientId = spotlightId ? `${spotlightId}Gradient` : '';
  const spotlightMaskId = spotlightId ? `${spotlightId}Mask` : '';

  const defsParts: string[] = [];
  if (glowFilterId) {
    defsParts.push(
      `<filter id="${escapeXml(glowFilterId)}" x="-80%" y="-80%" width="260%" height="260%" color-interpolation-filters="sRGB">`
      + `<feDropShadow dx="0" dy="0" stdDeviation="2.1" flood-color="rgb(120, 190, 255)" flood-opacity="0.95"></feDropShadow>`
      + `<feDropShadow dx="0" dy="0" stdDeviation="4.2" flood-color="rgb(120, 190, 255)" flood-opacity="0.42"></feDropShadow>`
      + `</filter>`,
    );
  }
  if (spotlightId) {
    defsParts.push(
      `<radialGradient id="${escapeXml(spotlightGradientId)}" gradientUnits="userSpaceOnUse" cx="-200" cy="-200" r="${spotlightRadius}">`
      + `<stop offset="0" stop-color="white" stop-opacity="1"></stop>`
      + `<stop offset="0.35" stop-color="white" stop-opacity="0.62"></stop>`
      + `<stop offset="0.75" stop-color="white" stop-opacity="0"></stop>`
      + `</radialGradient>`
      + `<mask id="${escapeXml(spotlightMaskId)}">`
      + `<rect x="0" y="0" width="${svgRound(modelWidth)}" height="${svgRound(modelHeight)}" fill="url(#${escapeXml(spotlightGradientId)})"></rect>`
      + `</mask>`,
    );
  }

  const defs = defsParts.length ? `<defs>${defsParts.join('')}</defs>` : '';
  const initialVisibility = initialHidden ? ' data-motion-hidden="true" opacity="0"' : '';
  const rx = svgRound(Math.max(0, radius));

  const cells = model.cells
    .map((c) => {
      const tip = titleOf(c);
      return (
        `<rect class="heat lvl-${c.intensity}" data-d="${escapeXml(c.date)}" `
        + `data-t="${svgRound(c.tokens || 0)}" data-cost="${svgRound(c.cost || 0)}" `
        + `x="${svgRound(c.x)}" y="${svgRound(c.y)}" width="${svgRound(c.size)}" height="${svgRound(c.size)}" rx="${rx}"${initialVisibility}>`
        + (tip ? `<title>${escapeXml(tip)}</title>` : '')
        + `</rect>`
      );
    })
    .join('');

  const brightLayer = spotlightId
    ? `<g class="heat-bright-layer" mask="url(#${escapeXml(spotlightMaskId)})" aria-hidden="true">`
      + model.cells
        .map(
          (c) =>
            `<rect class="heat heat-bright lvl-${c.intensity}" x="${svgRound(c.x)}" y="${svgRound(c.y)}" width="${svgRound(c.size)}" height="${svgRound(c.size)}" rx="${rx}"></rect>`,
        )
        .join('')
      + `</g>`
    : '';

  const labelY = modelHeight + 14;
  const months = model.monthLabels
    .map(
      (m) =>
        `<text class="heat-month" x="${svgRound(m.col * pitch)}" y="${svgRound(labelY)}" text-anchor="start">${escapeXml(monthLabel(m))}</text>`,
    )
    .join('');

  return (
    `<svg class="dash-heatmap" viewBox="0 0 ${svgRound(modelWidth)} ${svgRound(modelHeight + botPad)}" width="${svgRound(modelWidth)}" height="${svgRound(modelHeight + botPad)}" style="max-width:100%;height:auto">`
    + `${defs}<g class="heat-base-layer">${cells}</g>${brightLayer}${months}</svg>`
  );
}

export function renderEmptyChartSvg(width: number, height: number, message: string): string {
  const w = Math.max(240, Math.round(width));
  const h = Math.max(96, Math.round(height));
  return (
    `<svg class="dash-chart dash-chart--empty" viewBox="0 0 ${w} ${h}" width="100%" height="100%" role="img" aria-label="${escapeXml(message)}">`
    + `<rect x="1" y="1" width="${w - 2}" height="${h - 2}" rx="10" class="chart-empty-frame"></rect>`
    + `<text x="${w / 2}" y="${h / 2}" text-anchor="middle" dominant-baseline="middle" class="chart-empty-label">${escapeXml(message)}</text>`
    + `</svg>`
  );
}

export function statCardColumnWidths(
  contentWidths: readonly number[],
  options: { totalWidth?: number; minWidth?: number; safety?: number } = {},
): number[] {
  const widths = (Array.isArray(contentWidths) ? contentWidths : []).map((w) => Math.max(0, n(w)));
  if (!widths.length) return [];
  const totalWidth = Math.max(0, n(options.totalWidth));
  if (totalWidth <= 0) return widths.map(() => 0);

  const equalWidth = totalWidth / widths.length;
  const minWidth = Math.max(0, n(options.minWidth) || equalWidth * 0.72);
  const safety = Math.max(0, n(options.safety));
  const required = widths.map((w) => w + safety);
  const columns = widths.map(() => equalWidth);

  for (let i = 0; i < required.length; i += 1) {
    if (required[i] > equalWidth) columns[i] = required[i];
  }

  const overflow = columns.reduce((sum, w) => sum + w, 0) - totalWidth;
  if (overflow > 0) {
    const capacities = required.map((w, idx) => Math.max(0, columns[idx] - Math.max(w, minWidth)));
    const totalCapacity = capacities.reduce((sum, w) => sum + w, 0);
    if (totalCapacity > 0) {
      for (let i = 0; i < columns.length; i += 1) {
        columns[i] -= Math.min(capacities[i], overflow * (capacities[i] / totalCapacity));
      }
    }
  }

  const sum = columns.reduce((total, w) => total + w, 0);
  if (sum > totalWidth && sum > 0) {
    const scale = totalWidth / sum;
    for (let i = 0; i < columns.length; i += 1) columns[i] *= scale;
  }

  const rounded = columns.map((w) => Math.round(w * 10) / 10);
  const delta = Math.round((totalWidth - rounded.reduce((s, w) => s + w, 0)) * 10) / 10;
  rounded[rounded.length - 1] = Math.max(0, Math.round((rounded[rounded.length - 1] + delta) * 10) / 10);
  return rounded;
}
