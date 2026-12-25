import type { CurrencyCode, HomeModuleId, HomeModulePref, UsagePeriodKey } from './ipc.ts';

export type CompactUnitSystem = 'western' | 'localized';

export interface CompactFormatOptions {
  fractionDigits?: number | null;
  keepTrailingZeros?: boolean;
}

const WESTERN_UNITS = [
  { divisor: 1e3, suffix: 'K' },
  { divisor: 1e6, suffix: 'M' },
  { divisor: 1e9, suffix: 'B' },
] as const;

const LOCALIZED_UNITS = [
  { divisor: 1e4, suffix: '万' },
  { divisor: 1e8, suffix: '亿' },
] as const;

const USAGE_PERIOD_OPTIONS: ReadonlyArray<{ key: UsagePeriodKey; label: string; shortLabel: string }> = [
  { key: 'today', label: '今日', shortLabel: '今日' },
  { key: 'week', label: '本周', shortLabel: '本周' },
  { key: 'last7d', label: '近 7 天', shortLabel: '7天' },
  { key: 'month', label: '本月', shortLabel: '本月' },
  { key: 'last30d', label: '近 30 天', shortLabel: '30天' },
  { key: 'all', label: '全部', shortLabel: '全部' },
];

export function getUsagePeriodLabel(period: UsagePeriodKey, short = false): string {
  const found = USAGE_PERIOD_OPTIONS.find((item) => item.key === period);
  if (!found) return '今日';
  return short ? found.shortLabel : found.label;
}

export function finiteNumber(value: unknown, fallback = 0): number {
  const n = Number(value);
  return Number.isFinite(n) ? n : fallback;
}

function decimalsFor(
  unitSystem: CompactUnitSystem,
  scaled: number,
  options: CompactFormatOptions,
): number {
  if (options.fractionDigits !== null && options.fractionDigits !== undefined) {
    const requested = Number(options.fractionDigits);
    if (Number.isFinite(requested)) return Math.max(0, Math.min(4, Math.round(requested)));
  }
  if (unitSystem === 'localized') return Math.abs(scaled) < 10 ? 2 : 1;
  return 1;
}

function formatCompactValue(
  value: number,
  unitSystem: CompactUnitSystem = 'western',
  options: CompactFormatOptions = {},
): string {
  const num = finiteNumber(value, 0);
  const abs = Math.abs(num);
  const units = unitSystem === 'localized' ? LOCALIZED_UNITS : WESTERN_UNITS;
  let unitIndex = -1;
  for (let i = units.length - 1; i >= 0; i -= 1) {
    if (abs >= units[i].divisor) {
      unitIndex = i;
      break;
    }
  }
  if (unitIndex < 0) {
    if (options.fractionDigits !== null && options.fractionDigits !== undefined && Number.isFinite(options.fractionDigits)) {
      return num.toFixed(Math.max(0, Math.min(4, Math.round(options.fractionDigits))));
    }
    return Math.round(num).toLocaleString('en-US');
  }

  const formatScaled = (idx: number) => {
    const scaled = num / units[idx].divisor;
    const digits = decimalsFor(unitSystem, scaled, options);
    return scaled.toFixed(digits);
  };

  let display = formatScaled(unitIndex);
  const promotionBoundary = unitSystem === 'localized' ? 10000 : 1000;
  if (Math.abs(Number(display)) >= promotionBoundary && unitIndex < units.length - 1) {
    unitIndex += 1;
    display = formatScaled(unitIndex);
  }
  if (!options.keepTrailingZeros) {
    display = display.replace(/\.?0+$/, '');
  }
  return `${display}${units[unitIndex].suffix}`;
}

export function formatCompactTokens(
  value: number,
  unitSystem: CompactUnitSystem = 'western',
  options: CompactFormatOptions = {},
): string {
  const rounded = Math.round(finiteNumber(value, 0));
  if (rounded <= 0) return '0';
  return formatCompactValue(rounded, unitSystem, options);
}

export function formatExactTokens(value: number): string {
  const n = finiteNumber(value, 0);
  if (n <= 0) return '0';
  return Math.round(n).toLocaleString('en-US');
}

function normalizeCurrency(value: string | null | undefined, fallback: CurrencyCode = 'CNY'): CurrencyCode {
  return String(value || '').trim().toUpperCase() === 'USD' ? 'USD' : fallback === 'USD' ? 'USD' : 'CNY';
}

function convertUsd(usd: number, currency: CurrencyCode, usdToCny = 7.2): number {
  const rate = currency === 'CNY' ? (Number.isFinite(usdToCny) && usdToCny > 0 ? usdToCny : 7.2) : 1;
  return Number((finiteNumber(usd, 0) * rate).toFixed(6));
}

function currencySymbol(currency: CurrencyCode): string {
  return currency === 'CNY' ? '¥' : '$';
}

export function formatMoneyFromUsd(
  usd: number,
  currency: CurrencyCode,
  usdToCny = 7.2,
  options: { compact?: boolean; unitSystem?: CompactUnitSystem; fractionDigits?: number | null } = {},
): string {
  const code = normalizeCurrency(currency);
  const amount = convertUsd(usd, code, usdToCny);
  const symbol = currencySymbol(code);
  const abs = Math.abs(amount);
  const unitSystem = options.unitSystem ?? 'western';
  const threshold = unitSystem === 'localized' ? 1e4 : 1e3;

  if (options.compact && abs >= threshold) {
    return `${symbol}${formatCompactValue(amount, unitSystem, {
      fractionDigits: options.fractionDigits ?? 1,
      keepTrailingZeros: options.fractionDigits != null,
    })}`;
  }

  let digits = options.fractionDigits;
  if (digits === null || digits === undefined) {
    if (abs === 0) digits = 2;
    else if (code === 'USD') digits = abs >= 10 ? 2 : abs >= 0.01 ? 2 : 4;
    else digits = abs >= 1 ? 2 : abs >= 0.01 ? 2 : 4;
  }
  return `${symbol}${amount.toFixed(Math.max(0, Math.min(4, digits)))}`;
}

/** High-readability currency formatting with thousand separators (e.g. ¥12,182 / ¥55.06 / ¥0.01). */
export function formatReadableMoneyFromUsd(
  usd: number,
  currency: CurrencyCode,
  usdToCny = 7.2,
  options: { dropCentsOver?: number } = {},
): string {
  const code = normalizeCurrency(currency);
  const amount = convertUsd(usd, code, usdToCny);
  const symbol = currencySymbol(code);
  const abs = Math.abs(amount);
  const sign = amount < 0 ? '-' : '';
  const dropThreshold = options.dropCentsOver ?? 100;
  if (abs >= dropThreshold) {
    return `${sign}${symbol}${Math.round(abs).toLocaleString('en-US')}`;
  }
  const digits = abs === 0 ? 0 : abs >= 0.01 ? 2 : 4;
  return `${sign}${symbol}${abs.toLocaleString('en-US', {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  })}`;
}

export function formatResetCountdown(resetAtUnixSec: number | null | undefined, fallbackText = '—', nowMs = Date.now()): string {
  if (!resetAtUnixSec || !Number.isFinite(resetAtUnixSec)) return fallbackText;
  const diffSec = Math.max(0, Math.floor(resetAtUnixSec - nowMs / 1000));
  if (diffSec <= 0) return '即将重置';
  const days = Math.floor(diffSec / 86400);
  const hours = Math.floor((diffSec % 86400) / 3600);
  const mins = Math.floor((diffSec % 3600) / 60);
  if (days > 0) return `${days}d ${hours}h 后重置`;
  if (hours > 0) return `${hours}h ${mins}m 后重置`;
  return `${Math.max(1, mins)}m 后重置`;
}

export function formatActivityTime(tsUnixMs: number, short = false): string {
  if (!Number.isFinite(tsUnixMs) || tsUnixMs <= 0) return '--:--';
  const d = new Date(tsUnixMs);
  const p = (n: number) => String(n).padStart(2, '0');
  return short
    ? `${p(d.getHours())}:${p(d.getMinutes())}`
    : `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export function formatRelativeTime(tsMs: number, nowMs = Date.now()): string {
  if (!Number.isFinite(tsMs) || tsMs <= 0) return '尚未刷新';
  const diff = Math.max(0, Math.floor((nowMs - tsMs) / 1000));
  if (diff < 15) return '刚刚';
  if (diff < 60) return `${diff} 秒前`;
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return formatActivityTime(tsMs, true);
}

// 吸收自 Token-Monitor vendorPresentation.js
export const VENDOR_COLORS: Readonly<Record<string, string>> = {
  claude: '#cc7c5e',
  codex: '#49a3b0',
  opencode: '#9ca3af',
  hermes: '#d4af37',
  openclaw: '#ff4d4d',
  cursor: '#7dd3fc',
  antigravity: '#4285f4',
  cline: '#9d4edd',
  amp: '#f34e3f',
  droid: '#a3e635',
  kimi: '#818cf8',
  qwen: '#615ced',
  grok: '#94a3b8',
  copilot: '#60a5fa',
  zed: '#4173e7',
  mimo: '#f59e0b',
  muse: '#0866ff',
  zcode: '#10b981',
  commandcode: '#f59e0b',
  kiro: '#9046ff',
  codebuddy: '#6c4dff',
  workbuddy: '#0dc8a5',
  qodercn: '#2adb5c',
  qoder: '#2adb5c',
  cherrystudio: '#ea5e5d',
  lmstudio: '#6c5ce7',
  openrouter: '#6566f1',
  gemini: '#4285f4',
  deepseek: '#4d6bfe',
  dsh: '#4d6bfe',
  xai: '#94a3b8',
  meta: '#1d65c1',
  mistral: '#fa520f',
  moonshot: '#818cf8',
  zai: '#38bdf8',
  minimax: '#f23f5d',
  doubao: '#5064ff',
  hunyuan: '#277de3',
  volcengine: '#2a88ff',
  ollama: '#a1a1aa',
  trae: '#32f08c',
  alibaba: '#615ced',
  nvidia: '#74b71b',
  lingoball: '#b7ead4',
  thirdparty: '#8090a6',
  default: '#6ab4f0',
};

export const VENDOR_LABELS: Readonly<Record<string, string>> = {
  claude: 'Claude Code',
  codex: 'Codex',
  antigravity: 'Antigravity',
  cursor: 'Cursor',
  cherrystudio: 'Cherry Studio',
  opencode: 'OpenCode',
  ollama: 'Ollama (本地)',
  lmstudio: 'LM Studio (本地)',
  lingoball: '智枢连接',
  webquota: '网页额度',
  deepseek: 'DeepSeek',
  dsh: 'DSH',
  minimax: 'MiniMax',
  kimi: 'Kimi',
  zai: '智谱 GLM',
  openrouter: 'OpenRouter',
  copilot: 'GitHub Copilot',
  qoder: 'Qoder',
  qodercn: 'Qoder CN',
  qwen: '通义千问',
  mimo: 'MiMo',
  muse: 'Muse',
  zcode: 'ZCode',
  commandcode: 'Command Code',
  thirdparty: '第三方中转 API',
};

export function getVendorColor(id: string | null | undefined): string {
  const key = String(id || '').trim().toLowerCase();
  return VENDOR_COLORS[key] ?? VENDOR_COLORS.default;
}

export function getVendorLabel(id: string | null | undefined, fallback?: string): string {
  const key = String(id || '').trim().toLowerCase();
  if (VENDOR_LABELS[key]) return VENDOR_LABELS[key];
  if (fallback && fallback.trim()) return fallback;
  return id ? id.charAt(0).toUpperCase() + id.slice(1) : 'Unknown';
}

const PERIOD_TOKEN_CEILINGS: Readonly<Record<UsagePeriodKey, number>> = {
  today: 1_000_000_000,
  week: 3_500_000_000,
  last7d: 3_500_000_000,
  month: 8_000_000_000,
  last30d: 8_000_000_000,
  all: 6_000_000_000,
};

const HEAT_POS = [0, 0.36, 0.7, 1] as const;
const THEME_HEAT_HEX: Readonly<Record<string, readonly [number, number, number, number]>> = {
  'obsidian-prism': [0x4b6d9c, 0x669df6, 0x9b72cb, 0xd28489],
  'warm-carbon': [0x788a78, 0xb8a47b, 0xd99d6a, 0xd47a5e],
  'daylight-crystal': [0x6b97c9, 0x4a78d6, 0x7c6dd8, 0xc46d7b],
  'smoked-glass': [0x79b0a1, 0x7cb5d9, 0x98a9dc, 0xcc908d],
};

function resolvePresetKey(isLight: boolean, themePreset?: string | null): string {
  const k = String(themePreset || (typeof document !== 'undefined' ? document.documentElement?.dataset?.themePreset : '') || '').trim().toLowerCase();
  return k in THEME_HEAT_HEX ? k : isLight ? 'daylight-crystal' : 'obsidian-prism';
}

const u24 = (h: number): readonly [number, number, number] => [(h >> 16) & 255, (h >> 8) & 255, h & 255];
const rgbHex = (rgb: readonly [number, number, number]) =>
  `#${((1 << 24) | (Math.max(0, Math.min(255, Math.round(rgb[0]))) << 16) | (Math.max(0, Math.min(255, Math.round(rgb[1]))) << 8) | Math.max(0, Math.min(255, Math.round(rgb[2])))).toString(16).slice(1)}`;

function sampleSpectrumHex(t: number, hexes: readonly [number, number, number, number]): string {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  for (let i = 1; i < 4; i += 1) {
    if (clamped <= HEAT_POS[i]) {
      const a = u24(hexes[i - 1]), b = u24(hexes[i]), f = (clamped - HEAT_POS[i - 1]) / (HEAT_POS[i] - HEAT_POS[i - 1]);
      return rgbHex([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]);
    }
  }
  return rgbHex(u24(hexes[3]));
}

function buildContinuousSpectrumGradient(heat: number, isLight: boolean, themePreset?: string | null): string {
  const hexes = THEME_HEAT_HEX[resolvePresetKey(isLight, themePreset)];
  const endPos = 0.16 + Math.max(0, Math.min(1, Number.isFinite(heat) ? heat : 0)) * 0.84;
  const parts: string[] = [`${rgbHex(u24(hexes[0]))} 0%`];
  for (let i = 1; i < 4; i += 1) {
    if (HEAT_POS[i] < endPos - 0.05) parts.push(`${rgbHex(u24(hexes[i]))} ${Math.round((HEAT_POS[i] / endPos) * 100)}%`);
  }
  parts.push(`${sampleSpectrumHex(endPos, hexes)} 100%`);
  return `linear-gradient(90deg, ${parts.join(', ')})`;
}

export function getUsageIntensityGradient(
  ratio: number,
  isLight = false,
  tokens?: number,
  period: UsagePeriodKey = 'today',
  themePreset?: string | null,
): string {
  const share = Number.isFinite(ratio) ? Math.max(0, Math.min(1, ratio)) : 0;
  let vol = 0;
  if (tokens != null && Number.isFinite(tokens) && tokens > 0) {
    const base = (PERIOD_TOKEN_CEILINGS[period] ?? PERIOD_TOKEN_CEILINGS.today) * 0.01;
    vol = Math.max(0, Math.min(1, Math.log10(1 + tokens / base) / Math.log10(101))) * 0.94;
  }
  return buildContinuousSpectrumGradient(Math.max(share, vol), isLight, themePreset);
}

export function getRateHeatColor(rateTokPerMin: number, isLight = false, themePreset?: string | null): string {
  const r = Number.isFinite(rateTokPerMin) ? Math.max(0, rateTokPerMin) : 0;
  const norm = Math.min(1, Math.log10(1 + r / 1500) / Math.log10(41));
  return sampleSpectrumHex(0.25 + norm * 0.75, THEME_HEAT_HEX[resolvePresetKey(isLight, themePreset)]);
}

export interface ThemeChartPalette { low: string; midLow: string; midHigh: string; peak: string; ma: string }

const CHART_PAL: Readonly<Record<string, readonly [string, string, string, string, string]>> = {
  'obsidian-prism': ['#57a69c', '#669df6', '#9b72cb', '#e08286', '#94b8e8'],
  'warm-carbon': ['#7e967d', '#bfa77a', '#dd9e69', '#df795b', '#c7b99e'],
  'daylight-crystal': ['#4d93b0', '#4a78d6', '#7c6dd8', '#cc6979', '#64748b'],
  'smoked-glass': ['#79bca8', '#7cb5d9', '#9caae0', '#d6938f', '#b8cde6'],
};

export function getThemeChartPalette(isLight = false, themePreset?: string | null): ThemeChartPalette {
  const [low, midLow, midHigh, peak, ma] = CHART_PAL[resolvePresetKey(isLight, themePreset)];
  return { low, midLow, midHigh, peak, ma };
}

/**
 * Maps remaining plan quota percentage (`0..100`) to a calm, theme-harmonized health gradient:
 * high remaining -> gentle cool base; low remaining -> soft warm warning end of active palette.
 */
export function getQuotaRemainingGradient(
  remainingPct: number,
  isLight = false,
  themePreset?: string | null,
): string {
  const pct = Number.isFinite(remainingPct) ? Math.max(0, Math.min(100, remainingPct)) : 0;
  const usedHeat = 1 - pct / 100;
  return buildContinuousSpectrumGradient(usedHeat, isLight, themePreset);
}

// 吸收自 Token-Monitor homeModulePreferences.js
export const HOME_MODULE_META: ReadonlyArray<{ id: HomeModuleId; label: string; desc: string }> = [
  { id: 'overview', label: '用量总览与费用', desc: '周期切换、字数单位与 ¥/$ 费用' },
  { id: 'limits', label: '套餐剩余额度', desc: '各家窗口余量进度与重置倒计时' },
  { id: 'clients', label: 'AI 工具与本地模型', desc: '全机客户端与 Ollama/LM Studio 拆解' },
  { id: 'heatmap', label: '22 周活跃热力图', desc: '近 22 周使用强度，点一下看全年' },
  { id: 'sessions', label: '远端会话与评估', desc: '按任务分组、改动对比与一键撤回' },
];

const KNOWN_HOME_MODULE_IDS = new Set<HomeModuleId>(['overview', 'limits', 'clients', 'heatmap', 'sessions']);

export function normalizeHomeModules(input: ReadonlyArray<HomeModulePref> | null | undefined): HomeModulePref[] {
  const out: HomeModulePref[] = [];
  const seen = new Set<HomeModuleId>();
  for (const item of input ?? []) {
    if (!item || !KNOWN_HOME_MODULE_IDS.has(item.id) || seen.has(item.id)) continue;
    seen.add(item.id);
    out.push({ id: item.id, visible: item.visible !== false });
  }
  for (const meta of HOME_MODULE_META) {
    if (!seen.has(meta.id)) {
      seen.add(meta.id);
      out.push({ id: meta.id, visible: true });
    }
  }
  if (out.every((item) => !item.visible)) {
    out[0] = { id: out[0].id, visible: true };
  }
  return out;
}

export function reorderHomeModules(
  modules: ReadonlyArray<HomeModulePref>,
  orderedIds: ReadonlyArray<string>,
): HomeModulePref[] {
  const normalized = normalizeHomeModules(modules);
  const map = new Map(normalized.map((item) => [item.id, item]));
  const result: HomeModulePref[] = [];
  const seen = new Set<HomeModuleId>();
  for (const rawId of orderedIds) {
    const id = rawId.trim().toLowerCase();
    const match = HOME_MODULE_META.find((m) => m.id === id)?.id;
    if (!match || seen.has(match)) continue;
    const item = map.get(match);
    if (item) {
      seen.add(match);
      result.push(item);
    }
  }
  for (const item of normalized) {
    if (!seen.has(item.id)) result.push(item);
  }
  return result;
}

// 移植自 Token-Monitor verticalDragSort.js
export interface VerticalDragRowMetric {
  id: string;
  top: number;
  height: number;
}

export interface VerticalDragSnapshot {
  rows: VerticalDragRowMetric[];
  sourceIndex: number;
  slotHeight: number;
  originY: number;
}

export interface VerticalDragResolution {
  targetIndex: number;
  shifts: number[];
  order: string[];
}

function slotHeightFor(rows: VerticalDragRowMetric[], index: number): number {
  const row = rows[index];
  const next = rows[index + 1];
  if (next) return next.top - row.top;
  const prev = rows[index - 1];
  if (prev) return row.height + (row.top - (prev.top + prev.height));
  return row.height;
}

export function createVerticalDragSnapshot(
  rows: ReadonlyArray<VerticalDragRowMetric>,
  draggedId: string,
  grabOffset = 0,
): VerticalDragSnapshot {
  const normalized = rows
    .map((row) => ({
      id: String(row.id || '').trim().toLowerCase(),
      top: finiteNumber(row.top, 0),
      height: finiteNumber(row.height, 0),
    }))
    .filter((row) => row.id.length > 0);
  const targetId = String(draggedId || '').trim().toLowerCase();
  const sourceIndex = normalized.findIndex((row) => row.id === targetId);
  return {
    rows: normalized,
    sourceIndex,
    slotHeight: sourceIndex < 0 ? 0 : slotHeightFor(normalized, sourceIndex),
    originY: sourceIndex < 0 ? 0 : normalized[sourceIndex].top + finiteNumber(grabOffset, 0),
  };
}

export function resolveVerticalDrag(
  snapshot: VerticalDragSnapshot,
  offsetY: number,
): VerticalDragResolution {
  const { rows, sourceIndex } = snapshot;
  if (!rows.length || !Number.isInteger(sourceIndex) || sourceIndex < 0) {
    return { targetIndex: -1, shifts: [], order: [] };
  }
  const source = rows[sourceIndex];
  const draggedCenter = source.top + source.height / 2 + finiteNumber(offsetY, 0);
  let targetIndex = 0;
  for (let i = 0; i < rows.length; i += 1) {
    if (i === sourceIndex) continue;
    const center = rows[i].top + rows[i].height / 2;
    if (draggedCenter > center) targetIndex += 1;
  }
  targetIndex = Math.max(0, Math.min(rows.length - 1, targetIndex));
  const slotHeight = finiteNumber(snapshot.slotHeight, 0);
  const shifts = rows.map((_row, index) => {
    if (sourceIndex < targetIndex && index > sourceIndex && index <= targetIndex) return -slotHeight;
    if (targetIndex < sourceIndex && index >= targetIndex && index < sourceIndex) return slotHeight;
    return 0;
  });
  const order = rows.map((row) => row.id);
  const [moved] = order.splice(sourceIndex, 1);
  order.splice(targetIndex, 0, moved);
  return { targetIndex, shifts, order };
}

export function edgeScrollDelta(opts: {
  pointerY: number;
  top: number;
  bottom: number;
  zone?: number;
  maxSpeed?: number;
}): number {
  const y = finiteNumber(opts.pointerY, 0);
  const upper = finiteNumber(opts.top, 0);
  const lower = finiteNumber(opts.bottom, 0);
  const band = Math.max(1, finiteNumber(opts.zone, 32));
  const speed = Math.max(0, finiteNumber(opts.maxSpeed, 12));
  if (y < upper + band) return -Math.min(speed, speed * ((upper + band - y) / band));
  if (y > lower - band) return Math.min(speed, speed * ((y - (lower - band)) / band));
  return 0;
}

// 移植自 Token-Monitor settingsListFilter.js
export function normalizeListQuery(value: string | null | undefined): string {
  return String(value ?? '').trim().toLocaleLowerCase();
}

function listTextMatches(text: string | null | undefined, query: string | null | undefined): boolean {
  const normalized = normalizeListQuery(query);
  if (!normalized) return true;
  return String(text ?? '').toLocaleLowerCase().includes(normalized);
}

export function filterListItems<T>(
  items: ReadonlyArray<T>,
  query: string | null | undefined,
  toText: (item: T) => string,
): T[] {
  const normalized = normalizeListQuery(query);
  if (!normalized) return [...items];
  return items.filter((item) => listTextMatches(toText(item), normalized));
}

export function formatLimitWindowLabel(rawLabel: string): string {
  const s = String(rawLabel ?? '').trim();
  if (!s) return '配额';
  const low = s.toLowerCase();
  const per = /\b(?:five[\s-]*hour|5[\s-]*h(?:our)?s?)\b/.test(low) ? '5h 配额'
    : /\b(?:weekly|7[\s-]*d(?:ay)?s?|week)\b/.test(low) ? '周配额'
    : /\b(?:daily|24[\s-]*h(?:our)?s?|day)\b/.test(low) ? '日配额'
    : /\b(?:monthly|30[\s-]*d(?:ay)?s?|month)\b/.test(low) ? '月配额' : '';
  if (per) {
    if (/gemini/.test(low)) return `Gemini · ${per}`;
    if (/claude/.test(low) && /\bgpt\b/.test(low)) return `Claude / GPT · ${per}`;
    if (/claude/.test(low)) return `Claude · ${per}`;
    if (/\b(?:gpt|codex|openai)\b/.test(low)) return `Codex · ${per}`;
  }
  return s.replace(/\b(?:limit\s+remaining|remaining|limit|models?)\b/gi, '').replace(/\bfive[\s-]*hour\b/gi, '5h')
    .replace(/\bweekly\b/gi, '周配额').replace(/\bdaily\b/gi, '日配额').replace(/\bmonthly\b/gi, '月配额')
    .replace(/\band\b/gi, '/').replace(/\s+/g, ' ').trim() || s;
}

export function formatCompactPath(rawPath: string | null | undefined, maxLen = 30): string {
  const s = String(rawPath ?? '').trim();
  if (!s) return '未选给 AI 的文件夹';
  if (s.length <= maxLen) return s;
  const sep = s.includes('\\') ? '\\' : '/';
  const parts = s.split(/[\\/]+/).filter(Boolean);
  if (parts.length <= 2) return `${s.slice(0, Math.max(6, maxLen - 10))}…${s.slice(-9)}`;
  const root = s.startsWith('/') ? `/${parts[0]}` : parts[0];
  const cand = `${root}${sep}…${sep}${parts[parts.length - 2]}${sep}${parts[parts.length - 1]}`;
  if (cand.length <= maxLen + 4) return cand;
  const tail = `${root}${sep}…${sep}${parts[parts.length - 1]}`;
  return tail.length <= maxLen + 6 ? tail : `…${sep}${parts[parts.length - 1]}`;
}

export function basenameOfPath(path: string | null | undefined): string {
  if (!path) return '未选文件夹';
  const clean = path.replace(/[\\/]+$/, '');
  const idx = Math.max(clean.lastIndexOf('/'), clean.lastIndexOf('\\'));
  return idx >= 0 ? clean.slice(idx + 1) || clean : clean;
}

export interface WorkspaceLookupContext {
  active_workspace_id: string;
  config: {
    active_workspace: string | null;
    recent_workspaces: ReadonlyArray<{ workspace_id: string; path: string }>;
  };
}

export function resolveWorkspaceLabel(
  workspaceId: string | null | undefined,
  snap: WorkspaceLookupContext | null,
): string {
  const raw = String(workspaceId ?? '').trim();
  if (!raw) return '默认文件夹';
  if (snap) {
    if (snap.active_workspace_id === raw && snap.config.active_workspace) {
      return basenameOfPath(snap.config.active_workspace);
    }
    const matched = snap.config.recent_workspaces.find((bm) => bm.workspace_id === raw);
    if (matched?.path) {
      return basenameOfPath(matched.path);
    }
  }
  if (raw.includes('/') || raw.includes('\\')) {
    return basenameOfPath(raw);
  }
  return `文件夹 #${raw.slice(0, 6)}`;
}

export function localTodayKey(now: Date = new Date()): string {
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, '0');
  const d = String(now.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

export function formatBurnEta(
  burnRatePerHour: number | null | undefined,
  remainingPercent: number,
  maxHours = 48,
  compact = true,
): string | null {
  if (burnRatePerHour == null || burnRatePerHour <= 0 || remainingPercent <= 0) return null;
  const etaHrs = remainingPercent / burnRatePerHour;
  if (etaHrs >= maxHours) return null;
  if (compact) {
    return etaHrs < 1
      ? `约 ${Math.max(1, Math.round(etaHrs * 60))}m 耗尽`
      : `约 ${etaHrs.toFixed(1)}h 耗尽`;
  }
  return etaHrs < 1
    ? `预计 ${Math.max(1, Math.round(etaHrs * 60))} 分钟耗尽`
    : `预计 ${etaHrs.toFixed(1)}h 后耗尽`;
}

export function byId(id: string): HTMLElement | null {
  return document.getElementById(id);
}

export function domEl<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}

export function domBtn(
  className: string,
  text?: string,
  onClick?: (ev: MouseEvent) => void,
  disabled = false,
): HTMLButtonElement {
  const btn = domEl('button', className, text);
  btn.type = 'button';
  btn.disabled = disabled;
  if (onClick) btn.addEventListener('click', onClick);
  return btn;
}

export function evOn<K extends keyof WindowEventMap>(
  el: Window,
  type: K,
  handler: (ev: WindowEventMap[K]) => void,
  options?: boolean | AddEventListenerOptions,
): void;
export function evOn<K extends keyof DocumentEventMap>(
  el: Document,
  type: K,
  handler: (ev: DocumentEventMap[K]) => void,
  options?: boolean | AddEventListenerOptions,
): void;
export function evOn<K extends keyof HTMLElementEventMap>(
  el: EventTarget | null | undefined,
  type: K,
  handler: (ev: HTMLElementEventMap[K]) => void,
  options?: boolean | AddEventListenerOptions,
): void;
export function evOn(
  el: EventTarget | null | undefined,
  type: string,
  handler: EventListenerOrEventListenerObject,
  options?: boolean | AddEventListenerOptions,
): void;
export function evOn(
  el: EventTarget | null | undefined,
  type: string,
  handler: EventListenerOrEventListenerObject | ((ev: never) => void),
  options?: boolean | AddEventListenerOptions,
): void {
  el?.addEventListener(type, handler as EventListenerOrEventListenerObject, options);
}

export function setAttr(
  el: Element | null | undefined,
  name: string,
  value: string,
): void {
  el?.setAttribute(name, value);
}

const HTML_ESC_MAP: Readonly<Record<string, string>> = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  "'": '&#39;',
};

export function escapeHtml(raw: string): string {
  return raw.replace(/[&<>"']/g, (ch) => HTML_ESC_MAP[ch] ?? ch);
}

export function closestEl<T extends Element = HTMLElement>(ev: Event, selector: string): T | null {
  return typeof Element !== 'undefined' && ev.target instanceof Element ? ev.target.closest<T>(selector) : null;
}

export function togglePressed(
  root: ParentNode,
  selector: string,
  isActive: (el: HTMLElement) => boolean,
): void {
  root.querySelectorAll(selector).forEach((node) => {
    if (typeof HTMLElement !== 'undefined' ? node instanceof HTMLElement : Boolean(node && 'dataset' in node)) {
      const el = node as HTMLElement;
      const on = isActive(el);
      el.classList?.toggle('active', on);
      el.setAttribute?.('aria-pressed', String(on));
    }
  });
}

export const ACTIVITY_STATUS_LABELS: Readonly<Record<string, string>> = {
  Running: '执行中',
  Success: '成功',
  Denied: '已拒绝',
  Unchanged: '未变更',
  Failed: '失败',
};
