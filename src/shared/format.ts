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

export const USAGE_PERIOD_OPTIONS: ReadonlyArray<{ key: UsagePeriodKey; label: string; shortLabel: string }> = [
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

export function formatCompactValue(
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

export function normalizeCurrency(value: string | null | undefined, fallback: CurrencyCode = 'CNY'): CurrencyCode {
  return String(value || '').trim().toUpperCase() === 'USD' ? 'USD' : fallback === 'USD' ? 'USD' : 'CNY';
}

export function convertUsd(usd: number, currency: CurrencyCode, usdToCny = 7.2): number {
  const rate = currency === 'CNY' ? (Number.isFinite(usdToCny) && usdToCny > 0 ? usdToCny : 7.2) : 1;
  return Number((finiteNumber(usd, 0) * rate).toFixed(6));
}

export function currencySymbol(currency: CurrencyCode): string {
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
  zcode: '#38bdf8',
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
  lingoball: '智枢 MCP',
  deepseek: 'DeepSeek',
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

interface HeatColorStop {
  pos: number;
  rgb: readonly [number, number, number];
}

// Curated low-glare, eye-friendly continuous palettes harmonized with each of the 4 built-in themes.
// Avoids harsh RGB neon bands while preserving smooth cool -> warm usage progression.
const THEME_HEAT_PALETTES: Readonly<Record<string, ReadonlyArray<HeatColorStop>>> = {
  // 黑曜光学: mist slate-blue -> prism sapphire -> soft amethyst -> muted coral-rose
  'obsidian-prism': [
    { pos: 0.0, rgb: [75, 109, 156] },  // #4b6d9c
    { pos: 0.36, rgb: [102, 157, 246] }, // #669df6
    { pos: 0.70, rgb: [155, 114, 203] }, // #9b72cb
    { pos: 1.0, rgb: [210, 132, 137] },  // #d28489
  ],
  // 暖炭玄岩: muted sage -> warm champagne -> toasted caramel -> warm terracotta
  'warm-carbon': [
    { pos: 0.0, rgb: [120, 138, 120] }, // #788a78
    { pos: 0.36, rgb: [184, 164, 123] }, // #b8a47b
    { pos: 0.70, rgb: [217, 157, 106] }, // #d99d6a
    { pos: 1.0, rgb: [212, 122, 94] },   // #d47a5e
  ],
  // 白昼冷晶: soft porcelain sky -> calm cobalt -> soft iris -> muted rosewood
  'daylight-crystal': [
    { pos: 0.0, rgb: [107, 151, 201] }, // #6b97c9
    { pos: 0.36, rgb: [74, 120, 214] },  // #4a78d6
    { pos: 0.70, rgb: [124, 109, 216] }, // #7c6dd8
    { pos: 1.0, rgb: [196, 109, 123] },  // #c46d7b
  ],
  // 烟熏玻璃: muted seafoam -> frosted sky -> mist periwinkle -> soft dusty peach-rose
  'smoked-glass': [
    { pos: 0.0, rgb: [121, 176, 161] }, // #79b0a1
    { pos: 0.36, rgb: [124, 181, 217] }, // #7cb5d9
    { pos: 0.70, rgb: [152, 169, 220] }, // #98a9dc
    { pos: 1.0, rgb: [204, 144, 141] },  // #cc908d
  ],
};

function resolveActiveHeatStops(isLight: boolean, themePreset?: string | null): ReadonlyArray<HeatColorStop> {
  const explicit = String(themePreset || '').trim().toLowerCase();
  if (explicit && THEME_HEAT_PALETTES[explicit]) {
    return THEME_HEAT_PALETTES[explicit];
  }
  if (typeof document !== 'undefined') {
    const domPreset = String(document.documentElement?.dataset?.themePreset || '').trim().toLowerCase();
    if (domPreset && THEME_HEAT_PALETTES[domPreset]) {
      return THEME_HEAT_PALETTES[domPreset];
    }
  }
  return isLight ? THEME_HEAT_PALETTES['daylight-crystal'] : THEME_HEAT_PALETTES['obsidian-prism'];
}

function rgbHex(rgb: readonly [number, number, number]): string {
  const [r, g, b] = rgb.map((v) => Math.max(0, Math.min(255, Math.round(v))));
  return `#${((1 << 24) | (r << 16) | (g << 8) | b).toString(16).slice(1)}`;
}

function sampleSpectrumHex(t: number, stops: ReadonlyArray<HeatColorStop>): string {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(t) ? t : 0));
  for (let i = 1; i < stops.length; i += 1) {
    const prev = stops[i - 1];
    const curr = stops[i];
    if (clamped <= curr.pos) {
      const span = Math.max(1e-6, curr.pos - prev.pos);
      const local = (clamped - prev.pos) / span;
      return rgbHex([
        prev.rgb[0] + (curr.rgb[0] - prev.rgb[0]) * local,
        prev.rgb[1] + (curr.rgb[1] - prev.rgb[1]) * local,
        prev.rgb[2] + (curr.rgb[2] - prev.rgb[2]) * local,
      ]);
    }
  }
  return rgbHex(stops[stops.length - 1].rgb);
}

function buildContinuousSpectrumGradient(heat: number, isLight: boolean, themePreset?: string | null): string {
  const stops = resolveActiveHeatStops(isLight, themePreset);
  const clamped = Math.max(0, Math.min(1, Number.isFinite(heat) ? heat : 0));
  // Strictly monotonic sweep [0.16 .. 1.00] along the theme's calm analogous ramp
  const endPos = 0.16 + clamped * 0.84;
  const parts: string[] = [`${rgbHex(stops[0].rgb)} 0%`];
  for (let i = 1; i < stops.length; i += 1) {
    if (stops[i].pos < endPos - 0.05) {
      const pct = Math.round((stops[i].pos / endPos) * 100);
      parts.push(`${rgbHex(stops[i].rgb)} ${pct}%`);
    }
  }
  parts.push(`${sampleSpectrumHex(endPos, stops)} 100%`);
  return `linear-gradient(90deg, ${parts.join(', ')})`;
}

/**
 * Maps consumption intensity (combining relative share `0..1` AND absolute token volume scaled to period)
 * to a calm, eye-friendly continuous multi-stop gradient harmonized with the active theme skin.
 */
export function getUsageIntensityGradient(
  ratio: number,
  isLight = false,
  tokens?: number,
  period: UsagePeriodKey = 'today',
  themePreset?: string | null,
): string {
  const share = Number.isFinite(ratio) ? Math.max(0, Math.min(1, ratio)) : 0;
  let volumeHeat = 0;
  if (tokens != null && Number.isFinite(tokens) && tokens > 0) {
    const ceiling = PERIOD_TOKEN_CEILINGS[period] ?? PERIOD_TOKEN_CEILINGS.today;
    const baseUnit = ceiling * 0.01;
    volumeHeat = Math.max(0, Math.min(1, Math.log10(1 + tokens / baseUnit) / Math.log10(101))) * 0.94;
  }
  const heat = Math.max(share, volumeHeat);
  return buildContinuousSpectrumGradient(heat, isLight, themePreset);
}

/**
 * Maps real-time throughput (`tok/m`) to a calm, eye-friendly accent color matching the active theme.
 */
export function getRateHeatColor(rateTokPerMin: number, isLight = false, themePreset?: string | null): string {
  const r = Number.isFinite(rateTokPerMin) ? Math.max(0, rateTokPerMin) : 0;
  const stops = resolveActiveHeatStops(isLight, themePreset);
  const norm = Math.min(1, Math.log10(1 + r / 1500) / Math.log10(1 + 60_000 / 1500));
  return sampleSpectrumHex(0.25 + norm * 0.75, stops);
}

export interface ThemeChartPalette {
  low: string;
  midLow: string;
  midHigh: string;
  peak: string;
  ma: string;
}

const THEME_CHART_PALETTES: Readonly<Record<string, ThemeChartPalette>> = {
  'obsidian-prism': {
    low: '#57a69c',
    midLow: '#669df6',
    midHigh: '#9b72cb',
    peak: '#e08286',
    ma: '#94b8e8',
  },
  'warm-carbon': {
    low: '#7e967d',
    midLow: '#bfa77a',
    midHigh: '#dd9e69',
    peak: '#df795b',
    ma: '#c7b99e',
  },
  'daylight-crystal': {
    low: '#4d93b0',
    midLow: '#4a78d6',
    midHigh: '#7c6dd8',
    peak: '#cc6979',
    ma: '#64748b',
  },
  'smoked-glass': {
    low: '#79bca8',
    midLow: '#7cb5d9',
    midHigh: '#9caae0',
    peak: '#d6938f',
    ma: '#b8cde6',
  },
};

export function getThemeChartPalette(isLight = false, themePreset?: string | null): ThemeChartPalette {
  const explicit = String(themePreset || '').trim().toLowerCase();
  if (explicit && THEME_CHART_PALETTES[explicit]) return THEME_CHART_PALETTES[explicit];
  if (typeof document !== 'undefined') {
    const domPreset = String(document.documentElement?.dataset?.themePreset || '').trim().toLowerCase();
    if (domPreset && THEME_CHART_PALETTES[domPreset]) return THEME_CHART_PALETTES[domPreset];
  }
  return isLight ? THEME_CHART_PALETTES['daylight-crystal'] : THEME_CHART_PALETTES['obsidian-prism'];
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
  { id: 'overview', label: '用量总览与费用', desc: '周期切换、Token 与 ¥/$ 费用' },
  { id: 'limits', label: '套餐剩余额度', desc: '各家窗口余量进度与重置倒计时' },
  { id: 'clients', label: 'AI 工具与本地模型', desc: '全机客户端与 Ollama/LM Studio 拆解' },
  { id: 'heatmap', label: '22 周活跃热力图', desc: '近 22 周调用强度，点击直达仪表板' },
  { id: 'sessions', label: '桥接任务会话', desc: '按任务分组、Diff 展开与整段撤回' },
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

export function listTextMatches(text: string | null | undefined, query: string | null | undefined): boolean {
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

export function basenameOfPath(path: string | null | undefined): string {
  if (!path) return '未选择工作区';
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
  if (!raw) return '默认工作区';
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
  return `工作区 #${raw.slice(0, 6)}`;
}
