import {
  computeCacheHitRate,
  computePeriodComparison,
  computeRangeWindowComparison,
  decodeWorkspaceSlug,
  formatDeltaBadgeText,
  formatWorkspaceProjectName,
  isUnassignedWorkspace,
  localTodayKey,
  middleEllipsisModel,
} from '../shared/analytics.ts';
import { parseUnifiedDiffLines } from '../shared/diff.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { initGlisseGlass, isReducedMotion } from '../shared/glisse_glass.ts';
import { renderIcon, renderIconHtml, type IconName } from '../shared/icons.ts';
import {
  filterListItems,
  formatActivityTime,
  formatCompactTokens,
  formatExactTokens,
  formatReadableMoneyFromUsd,
  formatRelativeTime,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getThemeChartPalette,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
} from '../shared/format.ts';
import {
  askConfirm,
  classifyActionableError,
  createEmptyMonitorSnapshot,
  DEFAULT_APPEARANCE_CONFIG,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  listenEvent,
  TAURI_EVENTS,
  tauriWin,
} from '../shared/ipc.ts';
import type {
  ActionableErrorHint,
  ActivitySessionGroup,
  AppearanceConfig,
  AppearanceUpdatedPayload,
  AppStateSnapshot,
  ClientUsageItem,
  CurrencyCode,
  DashboardTab,
  DashboardTabPayload,
  ExportFormat,
  LimitProviderStatus,
  ModelUsageItem,
  MonitorSnapshot,
  ProjectUsageItem,
  RecoveryActionKind,
  UsagePeriodKey,
} from '../shared/ipc.ts';
import {
  animateRollingText,
  attachHoldToConfirm,
  attachSlidingIndicator,
} from '../shared/ui_moments.ts';
import {
  applyAppearanceToDocument,
  resolveThemePreset,
  syncCustomBackground,
  THEME_PRESETS,
  type ThemePreset,
} from '../shared/themes.ts';
import { renderBrandIconHtml } from '../shared/brand_icons.ts';
import type { createBridgeFingerprintController } from './bridge_fp_view.ts';
import type { createFingerprintController } from './fingerprint_view.ts';
import { createDashboardWebQuotaSection, type DashboardWebQuotaController } from './webquota.ts';
import { createDashboardCageSection, type DashboardCageController } from './cage.ts';
import { installPrismPointerFx } from '../shared/prism_fx.ts';
import {
  addDaysUTC,
  aggregateDailyEntries,
  areaTrendChart,
  areaTrendChartSvg,
  barsChartSvg,
  buildPatchedDailyEntries,
  candleChart,
  candleChartSvg,
  clampDaily,
  clientColor,
  computeHeatmapIntensities,
  dailyBarsChart,
  displayColor,
  escapeXml,
  fillCalendarDailyEntries,
  heatmapSvg,
  localDayKey,
  mergeModelUsageItems,
  modelColor,
  rollingYearHeatmap,
  statCardColumnWidths,
  weekStartKey,
} from './charts.ts';
import type {
  AreaPoint,
  AreaTrendChartModel,
  CandleChartModel,
  ChartMetric,
  DailyBarsChartModel,
  DailyChartEntry,
  StackByMode,
  UsageMetricValue,
} from './charts.ts';

type TrendRange = '7' | '14' | '30' | '90' | '365' | 'all';
type TrendMode = 'bars' | 'kline' | 'area';
type TrendBucket = 'day' | 'week' | 'month';

const PERIOD_LABELS: Readonly<Record<UsagePeriodKey, string>> = {
  today: '今日',
  week: '本周',
  last7d: '近7天',
  month: '本月',
  last30d: '近30天',
  all: '累计',
};
type ClientSortKey = 'tokens' | 'cost' | 'speed' | 'calls';
type ProjectSortKey = 'tokens' | 'cost' | 'sessions';
let allowThirdPartyCredScan = false;
let dailyBudgetAmount = 0;
let dailyBudgetCurrency: 'CNY' | 'USD' = 'CNY';
let dismissedFallbackNote = '';
let sessionHoldDisposers: Array<() => void> = [];
let uiMomentDisposers: Array<() => void> = [];

interface DashboardState {
  tab: DashboardTab;
  range: TrendRange;
  trendMode: TrendMode;
  trendMetric: ChartMetric;
  stackBy: StackByMode;
  heatmapMetric: ChartMetric;
  overviewPeriod: UsagePeriodKey;
  trendBucket: TrendBucket;
  clientsPeriod: UsagePeriodKey;
  clientsQuery: string;
  clientsSort: ClientSortKey;
  projectsPeriod: UsagePeriodKey;
  projectsQuery: string;
  projectsSort: ProjectSortKey;
  expandedProjects: Set<string>;
  selectedSessionId: string | null;
  snapshot: MonitorSnapshot;
  sessions: ActivitySessionGroup[];
  workspaceMap: Map<string, { name: string; path: string }>;
  refreshing: boolean;
  exportMenuOpen: boolean;
  chartModel: DailyBarsChartModel | CandleChartModel | AreaTrendChartModel | null;
  chartKind: 'bars' | 'candle' | 'area';
  trendEntries: DailyChartEntry[];
  dayMap: Map<string, { tokens: number; cost: number }>;
}

const RANGE_OPTIONS: ReadonlyArray<{ key: TrendRange; label: string }> = [
  { key: '7', label: '7天' },
  { key: '14', label: '14天' },
  { key: '30', label: '30天' },
  { key: '90', label: '90天' },
  { key: '365', label: '1年' },
  { key: 'all', label: '全部' },
];

const STATUS_TEXT: Readonly<Record<string, string>> = {
  Running: '执行中',
  Success: '成功',
  Denied: '已拒绝',
  Unchanged: '未变更',
  Failed: '失败',
};

const SOURCE_TEXT: Readonly<Record<string, string>> = {
  tokscale: '本地扫描',
  local_runtime: '本地模型',
  lingoball: '智枢连接',
  imported: '导入历史',
};

const state: DashboardState = {
  tab: 'overview',
  range: '30',
  trendMode: 'bars',
  trendMetric: 'tokens',
  stackBy: 'client',
  heatmapMetric: 'cost',
  overviewPeriod: 'last30d',
  trendBucket: 'day',
  clientsPeriod: 'last30d',
  clientsQuery: '',
  clientsSort: 'tokens',
  projectsPeriod: 'last30d',
  projectsQuery: '',
  projectsSort: 'tokens',
  expandedProjects: new Set<string>(),
  selectedSessionId: null,
  snapshot: createEmptyMonitorSnapshot('CNY'),
  sessions: [],
  workspaceMap: new Map(),
  refreshing: false,
  exportMenuOpen: false,
  chartModel: null,
  chartKind: 'bars',
  trendEntries: [],
  dayMap: new Map(),
};

let currentAppearance: Partial<AppearanceConfig> = {};
let currentShowBall = true;
type FingerprintController = ReturnType<typeof createFingerprintController>;
type BridgeFingerprintController = ReturnType<typeof createBridgeFingerprintController>;
let fpCtrl: FingerprintController | null = null;
let fpCtrlPromise: Promise<FingerprintController> | null = null;
let bridgeFpCtrl: BridgeFingerprintController | null = null;
let bridgeFpCtrlPromise: Promise<BridgeFingerprintController> | null = null;
let wqDashCtrl: DashboardWebQuotaController | null = null;
let cageDashCtrl: DashboardCageController | null = null;
let bridgeFpPending = false;

function ensureFpCtrl(): Promise<FingerprintController> {
  if (fpCtrl) return Promise.resolve(fpCtrl);
  if (!fpCtrlPromise) {
    fpCtrlPromise = import('./fingerprint_view.ts').then((m) => {
      const ctrl = m.createFingerprintController((msg) => showToast(msg));
      fpCtrl = ctrl;
      return ctrl;
    });
  }
  return fpCtrlPromise;
}

function ensureBridgeFpCtrl(): Promise<BridgeFingerprintController> {
  if (bridgeFpCtrl) return Promise.resolve(bridgeFpCtrl);
  if (!bridgeFpCtrlPromise) {
    bridgeFpCtrlPromise = import('./bridge_fp_view.ts').then((m) => {
      const ctrl = m.createBridgeFingerprintController((msg) => showToast(msg));
      ctrl.bind();
      bridgeFpCtrl = ctrl;
      return ctrl;
    });
  }
  return bridgeFpCtrlPromise;
}

function byId(id: string): HTMLElement | null {
  return document.getElementById(id);
}

function renderDashSkinMenu(): void {
  const menu = byId('dashSkinMenu');
  if (!menu) return;
  const activeId = resolveThemePreset(currentAppearance.theme_preset, 'dark').id;
  menu.replaceChildren();

  for (const preset of THEME_PRESETS) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = `dash-skin-option${preset.id === activeId ? ' active' : ''}`;
    btn.dataset.presetId = preset.id;

    const swatch = document.createElement('span');
    swatch.className = 'dash-skin-swatch';
    swatch.style.background = preset.surface.floor;
    const dot = document.createElement('span');
    dot.className = 'dash-skin-dot';
    dot.style.background = preset.colors.accent;
    dot.style.boxShadow = `0 0 7px ${preset.colors.accent}`;
    swatch.append(dot);

    const text = document.createElement('span');
    text.className = 'dash-skin-text';
    const name = document.createElement('span');
    name.className = 'dash-skin-name';
    name.textContent = preset.label;
    const tagline = document.createElement('span');
    tagline.className = 'dash-skin-tagline';
    tagline.textContent = `${preset.tagline} · ${preset.surfaceStyle === 'optical' ? '光学' : '玻璃'}`;
    text.append(name, tagline);

    const check = document.createElement('span');
    check.className = 'dash-skin-check';
    check.replaceChildren(renderIcon('check', { size: 14 }));

    btn.append(swatch, text, check);
    btn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      void applySkinPreset(preset);
    });
    menu.appendChild(btn);
  }

  const divider = document.createElement('div');
  divider.className = 'dash-skin-divider';
  menu.appendChild(divider);

  const ballBtn = document.createElement('button');
  ballBtn.type = 'button';
  ballBtn.className = `dash-skin-ball-toggle${currentShowBall ? ' is-on' : ''}`;
  const ballLabel = document.createElement('span');
  ballLabel.textContent = '桌面悬浮球';
  const ballPill = document.createElement('span');
  ballPill.className = 'dash-skin-ball-state';
  ballPill.textContent = currentShowBall ? '已开启' : '已隐藏';
  ballBtn.append(ballLabel, ballPill);
  ballBtn.addEventListener('click', (ev) => {
    ev.stopPropagation();
    void toggleBallVisibilityFromDash();
  });
  menu.appendChild(ballBtn);
}

async function toggleBallVisibilityFromDash(): Promise<void> {
  const next = !currentShowBall;
  currentShowBall = next;
  renderDashSkinMenu();
  if (!isTauriRuntime()) return;
  try {
    await ipc.saveSettings({ show_ball: next });
    showToast(next ? '已显示桌面悬浮球（自动匹配当前皮肤风格）' : '已隐藏桌面悬浮球，可随时在「皮肤 ▾」或托盘重新打开');
  } catch (err) {
    currentShowBall = !next;
    renderDashSkinMenu();
    showToast(`切换悬浮球失败：${formatIpcError(err)}`);
  }
}

async function applySkinPreset(preset: ThemePreset): Promise<void> {
  currentAppearance = {
    ...currentAppearance,
    theme_preset: preset.id,
    glass_opacity: preset.defaultOpacity,
    glass_blur: preset.defaultBlur,
    accent_color: null,
  };
  applyAppearanceToDocument(currentAppearance, preset.baseTheme, document);
  renderDashSkinMenu();
  renderAll();

  const menu = byId('dashSkinMenu');
  const btn = byId('dashSkinBtn');
  if (menu) menu.hidden = true;
  btn?.setAttribute('aria-expanded', 'false');

  if (!isTauriRuntime()) return;
  try {
    const snap = await ipc.updateAppearance(currentAppearance);
    currentAppearance = snap.config.appearance ?? currentAppearance;
    applyAppearanceToDocument(currentAppearance, snap.theme, document);
    renderDashSkinMenu();
    showToast(`已切换到「${preset.label}」皮肤`);
  } catch (err) {
    showToast(`切换皮肤失败：${formatIpcError(err)}`);
  }
}

function isDashboardTab(value: string | undefined): value is DashboardTab {
  return (
    value === 'overview'
    || value === 'trends'
    || value === 'clients'
    || value === 'projects'
    || value === 'fingerprint'
    || value === 'sessions'
  );
}

function isTrendRange(value: string | undefined): value is TrendRange {
  return RANGE_OPTIONS.some((item) => item.key === value);
}

function isUsagePeriod(value: string | undefined): value is UsagePeriodKey {
  return (
    value === 'today'
    || value === 'week'
    || value === 'last7d'
    || value === 'month'
    || value === 'last30d'
    || value === 'all'
  );
}

function isClientSort(value: string | undefined): value is ClientSortKey {
  return value === 'tokens' || value === 'cost' || value === 'speed' || value === 'calls';
}

function isProjectSort(value: string | undefined): value is ProjectSortKey {
  return value === 'tokens' || value === 'cost' || value === 'sessions';
}

function isExportFormat(value: string | undefined): value is ExportFormat {
  return value === 'csv' || value === 'json' || value === 'html';
}

let toastTimer = 0;
let sessionStepLimit = 60;
let sessionReloadTimer = 0;
let cachedDailySnap: MonitorSnapshot | null = null;
let cachedDailyKey = '';
let cachedDailyEntries: DailyChartEntry[] = [];
let lastMonitorSig = '';

function showToast(message: string): void {
  const el = byId('dashToast');
  if (!el) return;
  el.textContent = message;
  el.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    el.hidden = true;
  }, 3600);
}

function formatCost(usd: number): string {
  return formatReadableMoneyFromUsd(usd, state.snapshot.currency, state.snapshot.usd_to_cny);
}

function formatMetricVal(value: number, metric: ChartMetric): string {
  if (metric === 'cost') return formatCost(value);
  return formatCompactTokens(value);
}

function shortDate(key: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(key);
  return m ? `${Number(m[2])}/${Number(m[3])}` : key;
}

function longDate(key: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(key);
  return m ? `${m[1]}年${Number(m[2])}月${Number(m[3])}日` : key;
}

function formatBucketShort(key: string): string {
  const month = /^(\d{4})-(\d{2})$/.exec(key);
  if (month) return `${Number(month[2])}月`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(key)) return `${shortDate(key)}周`;
  return key;
}

function formatBucketLong(key: string): string {
  const month = /^(\d{4})-(\d{2})$/.exec(key);
  if (month) return `${month[1]}年${Number(month[2])}月`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(key)) return `${longDate(key)} 起当周`;
  return key;
}

function periodStartKey(period: UsagePeriodKey, today: string): string | null {
  if (period === 'all') return null;
  if (period === 'month') return `${today.slice(0, 7)}-01`;
  if (period === 'week') return weekStartKey(today);
  const span = period === 'today' ? 0 : period === 'last7d' ? 6 : 29;
  const ms = Date.parse(`${today}T00:00:00Z`) - span * 86_400_000;
  return new Date(ms).toISOString().slice(0, 10);
}

function filterEntriesByPeriod(
  entries: readonly DailyChartEntry[],
  period: UsagePeriodKey,
  today: string = localDayKey(),
): DailyChartEntry[] {
  if (period === 'all') return [...entries];
  const start = periodStartKey(period, today);
  if (!start) return [...entries];
  return entries.filter((entry) => entry.date >= start && entry.date <= today);
}

function buildDailyEntries(): DailyChartEntry[] {
  const todayKey = localTodayKey();
  if (cachedDailySnap === state.snapshot && cachedDailyKey === todayKey) {
    return cachedDailyEntries;
  }
  const entries = buildPatchedDailyEntries(state.snapshot, todayKey);
  cachedDailySnap = state.snapshot;
  cachedDailyKey = todayKey;
  cachedDailyEntries = entries;
  return entries;
}

function hasAnyUsageData(): boolean {
  const snap = state.snapshot;
  return (
    snap.daily_history.length > 0
    || snap.periods.all.total_tokens > 0
    || snap.periods.all.clients.length > 0
  );
}

export interface DashboardBannerModel {
  visible: boolean;
  tone: 'error' | 'warn' | 'soft';
  icon: IconName;
  message: string;
  detail: string | null;
  actions: Array<{ kind: RecoveryActionKind; label: string; primary?: boolean }>;
  dismissible?: boolean;
}

export function buildDashboardErrorBannerModel(
  snapshot: MonitorSnapshot,
  opts: { dailyBudgetAmount: number; dailyBudgetCurrency: 'CNY' | 'USD'; dismissedFallbackNote?: string },
): DashboardBannerModel {
  if (snapshot.last_error) {
    const hint = classifyActionableError(snapshot.last_error, 'scan');
    return {
      visible: true,
      tone: hint.category === 'local_scan_timeout' ? 'warn' : 'error',
      icon: hint.category === 'local_scan_timeout' ? 'bolt' : 'warning',
      message: hint.title,
      detail: hint.detail,
      actions: hint.actions,
    };
  }

  const fallbackNote = snapshot.scan_fallback_note?.trim() ?? '';
  if (fallbackNote && fallbackNote !== (opts.dismissedFallbackNote ?? '')) {
    return {
      visible: true,
      tone: 'soft',
      icon: 'info',
      message: fallbackNote,
      detail: null,
      actions: [{ kind: 'clear_scan_cache', label: '清理缓存恢复全量' }],
      dismissible: true,
    };
  }

  const todayCostUsd = snapshot.periods.today?.cost_usd ?? 0;
  const rate = snapshot.usd_to_cny || 7.2;
  const todayBudgetCurrency = opts.dailyBudgetCurrency === 'USD' ? todayCostUsd : todayCostUsd * rate;
  if (opts.dailyBudgetAmount > 0 && todayBudgetCurrency >= opts.dailyBudgetAmount) {
    const sym = opts.dailyBudgetCurrency === 'USD' ? '$' : '¥';
    return {
      visible: true,
      tone: 'warn',
      icon: 'warning',
      message: `今日 AI 花费 (${sym}${todayBudgetCurrency.toFixed(2)}) 已达到预设上限 ${sym}${opts.dailyBudgetAmount}`,
      detail: null,
      actions: [],
    };
  }

  if (
    snapshot.limits.some((p) =>
      p.windows.some((w) => w.burn_rate_per_hour != null && w.burn_rate_per_hour >= 40 && w.remaining_percent <= 35),
    )
  ) {
    return {
      visible: true,
      tone: 'warn',
      icon: 'flame',
      message: '检测到部分套餐额度消耗速度较快，建议留意余量防断流',
      detail: null,
      actions: [{ kind: 'retry_limit', label: '刷新额度' }],
    };
  }

  return { visible: false, tone: 'soft', icon: 'info', message: '', detail: null, actions: [] };
}

export function buildLimitCardErrorHint(provider: LimitProviderStatus): ActionableErrorHint | null {
  if (provider.status === 'unavailable' || Boolean(provider.unavailable_reason)) return null;
  if (provider.status !== 'error' && !(provider.status === 'cached' && provider.error_message)) {
    return null;
  }
  const raw = provider.error_message || `${provider.label} 额度探测超时`;
  return classifyActionableError(raw, 'limits');
}

function updateHeaderStatus(): void {
  const pill = byId('dashStatusPill');
  const loadingBar = byId('dashLoadingBar');
  const errorBar = byId('dashErrorBar') ?? byId('dashWarningBanner');
  const currencyBtn = byId('currencyToggle');

  if (currencyBtn) {
    for (const btn of currencyBtn.querySelectorAll<HTMLButtonElement>('[data-currency]')) {
      const on = btn.dataset.currency === state.snapshot.currency;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-pressed', String(on));
    }
  }

  const isBusy = state.refreshing || state.snapshot.loading;
  if (loadingBar) loadingBar.hidden = !isBusy;

  if (pill) {
    if (isBusy) {
      pill.dataset.state = 'loading';
      pill.textContent = '扫描中…';
      pill.title = '正在后台扫描本机 AI 工具与套餐额度';
    } else if (state.snapshot.last_error) {
      pill.dataset.state = 'cached';
      pill.textContent = '离线缓存';
      pill.title = '用量扫描遇到异常，当前暂用本地缓存';
    } else if (state.snapshot.fast_scan_active) {
      pill.dataset.state = 'live';
      pill.textContent = '极速同步';
      pill.title = `已启用近 30 天极速扫描 · ${state.snapshot.last_scan_ms > 0 ? formatRelativeTime(state.snapshot.last_scan_ms) : '就绪'}`;
    } else if (state.snapshot.last_scan_ms > 0) {
      pill.dataset.state = 'live';
      pill.textContent = '已同步';
      pill.title = `最近同步 · ${formatRelativeTime(state.snapshot.last_scan_ms)}`;
    } else {
      pill.dataset.state = 'idle';
      pill.textContent = '待扫描';
      pill.title = '点击右上角立即扫描';
    }
  }

  if (errorBar) {
    const banner = buildDashboardErrorBannerModel(state.snapshot, {
      dailyBudgetAmount,
      dailyBudgetCurrency,
      dismissedFallbackNote,
    });
    errorBar.classList.toggle('is-soft', banner.tone === 'soft');
    errorBar.classList.toggle('is-error', banner.tone === 'error');
    if (banner.visible) {
      const detailHtml = banner.detail
        ? `<details class="tech-details"><summary>技术详情</summary><pre>${escapeXml(banner.detail)}</pre></details>`
        : '';
      const actionsHtml = [
        ...banner.actions.map(
          (a) =>
            `<button class="${a.primary ? 'dash-btn-primary' : 'dash-mini-btn'}" type="button" data-recover-action="${escapeXml(a.kind)}">${escapeXml(a.label)}</button>`,
        ),
        ...(banner.dismissible
          ? [`<button class="dash-mini-btn" type="button" data-dismiss-fallback="1">知道了</button>`]
          : []),
      ].join('');
      errorBar.innerHTML =
        `<div class="dash-warn-main">`
        + `<div class="dash-warn-line">${renderIconHtml(banner.icon, { size: 14 })}<span>${escapeXml(banner.message)}</span></div>`
        + detailHtml
        + `</div>`
        + (actionsHtml ? `<div class="dash-warn-actions">${actionsHtml}</div>` : '');
      errorBar.hidden = false;
    } else {
      errorBar.hidden = true;
      errorBar.innerHTML = '';
    }
  }
}

function applyBarScales(root: HTMLElement): void {
  for (const el of root.querySelectorAll('[data-bar-w]')) {
    if (el instanceof HTMLElement) {
      el.style.setProperty('--bar-scale', el.dataset.barW ?? '0');
    }
  }
  for (const el of root.querySelectorAll('[data-color]')) {
    if (el instanceof HTMLElement) {
      el.style.background = el.dataset.color ?? '#6ab4f0';
    }
  }
}

function renderOverview(): void {
  const cardsEl = byId('dashCards');
  const heatmapEl = byId('dashHeatmap');
  const breakdownEl = byId('dashBreakdown');
  const limitsEl = byId('dashLimitsGrid');
  const limitsMeta = byId('limitsMetaText');
  const heatmapSubMeta = byId('heatmapSubMeta');
  if (!cardsEl || !heatmapEl || !breakdownEl || !limitsEl) return;

  const { periods, kpis, limits } = state.snapshot;
  const bucket = periods[state.overviewPeriod] ?? periods.all;
  const prefix = PERIOD_LABELS[state.overviewPeriod] ?? '累计';

  const dailyEntries = buildDailyEntries();
  const periodEntries = filterEntriesByPeriod(dailyEntries, state.overviewPeriod);
  const activeDays = periodEntries.filter(
    (entry) => entry.tokens > 0 || entry.cost > 0,
  ).length;
  const peakDayEntry = periodEntries.reduce<DailyChartEntry | null>(
    (best, entry) => (!best || entry.tokens > best.tokens ? entry : best),
    null,
  );

  const mergedBucketModels = mergeModelUsageItems(bucket.models);
  const topClient = [...bucket.clients].sort((a, b) => b.total_tokens - a.total_tokens)[0];
  const topModel = [...mergedBucketModels].sort((a, b) => b.total_tokens - a.total_tokens)[0];

  const kpiList: Array<{ label: string; value: string; tip: string }> = [
    {
      label: `${prefix}消耗用量`,
      value: formatCompactTokens(bucket.total_tokens),
      tip: `精确值：${formatExactTokens(bucket.total_tokens)} 字数单位`,
    },
    {
      label: `${prefix}费用 (${state.snapshot.currency})`,
      value: formatCost(bucket.cost_usd),
      tip: `精确费用：${formatCost(bucket.cost_usd)}`,
    },
    {
      label: `${prefix}活跃天数`,
      value: `${activeDays} 天`,
      tip: `${prefix}消息/调用 ${formatExactTokens(bucket.message_count)} 次`,
    },
    {
      label: '当前连续',
      value: `${kpis.current_streak} 天`,
      tip: `最长连续 ${kpis.longest_streak} 天`,
    },
    {
      label: `${prefix}单日峰值`,
      value: formatCompactTokens(peakDayEntry?.tokens ?? 0),
      tip: peakDayEntry ? `峰值日期：${peakDayEntry.date}` : '暂无峰值记录',
    },
    {
      label: `${prefix}主力工具`,
      value: topClient ? topClient.label || getVendorLabel(topClient.id, '—') : '—',
      tip: topClient ? `${topClient.label || topClient.id} · ${formatExactTokens(topClient.total_tokens)} 字数单位` : '暂无主力工具',
    },
    {
      label: `${prefix}主力模型`,
      value: topModel ? middleEllipsisModel(topModel.model, 24) : '—',
      tip: topModel ? `${topModel.model} (${topModel.provider}) · ${formatExactTokens(topModel.total_tokens)} 字数单位` : '暂无模型记录',
    },
    {
      label: '智枢帮你省下',
      value: `${formatCompactTokens(kpis.lingoball_saved_tokens)} Tokens`,
      tip: `智枢累计帮你省下 ${formatExactTokens(kpis.lingoball_saved_tokens)} Tokens（${kpis.lingoball_calls} 次重复读取省流）`,
    },
  ];

  const existingCards = Array.from(cardsEl.children).filter(
    (node): node is HTMLElement => node instanceof HTMLElement && node.classList.contains('dash-card'),
  );
  if (existingCards.length === kpiList.length) {
    kpiList.forEach((item, idx) => {
      const card = existingCards[idx];
      card.title = item.tip;
      const vEl = card.querySelector<HTMLElement>('.dash-card-v');
      const kEl = card.querySelector<HTMLElement>('.dash-card-k');
      if (vEl) animateRollingText(vEl, item.value);
      if (kEl && kEl.textContent !== item.label) kEl.textContent = item.label;
    });
  } else {
    cardsEl.innerHTML = kpiList
      .map(
        (item) =>
          `<div class="dash-card" title="${escapeXml(item.tip)}">`
          + `<span class="dash-card-v">${escapeXml(item.value)}</span>`
          + `<span class="dash-card-k">${escapeXml(item.label)}</span>`
          + `</div>`,
      )
      .join('');
  }

  const cardNodes = Array.from(cardsEl.querySelectorAll('.dash-card'));
  const totalWidth = cardsEl.clientWidth;
  if (cardNodes.length > 0 && totalWidth >= 680) {
    const widths = statCardColumnWidths(
      cardNodes.map((node) => Math.max(84, node.scrollWidth)),
      { totalWidth, minWidth: 86, safety: 8 },
    );
    if (widths.length === cardNodes.length) {
      cardsEl.style.gridTemplateColumns = widths.map((w) => `${w}px`).join(' ');
    }
  } else {
    cardsEl.style.gridTemplateColumns = '';
  }

  // 370-day interactive spotlight heatmap
  state.dayMap = new Map(dailyEntries.map((d) => [d.date, { tokens: d.tokens, cost: d.cost }]));

  const todayKey = localDayKey();
  const metric = state.heatmapMetric;
  const intensityKey = metric === 'cost' ? 'costIntensity' : 'tokenIntensity';
  const availW = Math.max(280, heatmapEl.clientWidth || 900);
  const approxWeeks = 54;
  const gap = availW < 520 ? 2 : 3;
  const cellSize = Math.max(5, Math.min(18, (availW - (approxWeeks - 1) * gap) / approxWeeks));
  const heat = rollingYearHeatmap(dailyEntries, {
    endDate: todayKey,
    daysWindow: 370,
    cell: cellSize,
    gap,
    intensityKey,
  });
  let heatActiveDays = 0;
  let heatTotal = 0;
  for (const c of heat.cells) {
    const day = state.dayMap.get(c.date);
    if (day && (day.tokens > 0 || day.cost > 0)) heatActiveDays += 1;
    heatTotal += day ? (metric === 'cost' ? day.cost : day.tokens) : 0;
  }
  if (heatmapSubMeta) {
    heatmapSubMeta.textContent = `370 天 · 活跃 ${heatActiveDays} 天 · 合计 ${formatMetricVal(heatTotal, metric)} · 最长连续 ${kpis.longest_streak} 天 · 鼠标悬停开启聚光灯`;
  }
  heatmapEl.innerHTML = dailyEntries.length
    ? heatmapSvg(heat, {
        glowFilterId: 'dashHeatGlow',
        spotlightId: 'dashHeatmapSpotlight',
        spotlightRadius: 88,
        monthLabel: (m) => {
          const mo = Number(m.label.slice(5));
          return `${mo}月`;
        },
      })
    : heatmapSvg(
        { cells: [], weeks: 0, monthLabels: [], cell: cellSize, gap, width: 0, height: 0 },
        {},
      );
  bindHeatmapSpotlight(heatmapEl);

  // Top Models & Top Tools breakdown (percentages relative to the selected period)
  const topTools = [...bucket.clients].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 6);
  const topModels = [...mergedBucketModels].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 6);
  const grandTokens = Math.max(1, bucket.total_tokens);

  const isLight = document.documentElement.dataset.theme === 'light';
  const renderClientRow = (item: ClientUsageItem, maxVal: number): string => {
    const shareRatio = item.total_tokens / grandTokens;
    const share = (shareRatio * 100).toFixed(1);
    const ratio = maxVal > 0 ? (item.total_tokens / maxVal).toFixed(4) : '0';
    const barBg = getUsageIntensityGradient(shareRatio, isLight, item.total_tokens, 'all');
    const iconHtml = renderBrandIconHtml(item.id, { label: item.label, size: 20 });
    return (
      `<div class="dash-bd-row" title="${escapeXml(`${item.label} (${item.id}) · ${formatExactTokens(item.total_tokens)} 字数单位 · ${formatCost(item.cost_usd)}`)}">`
      + `<span class="dash-bd-name">${iconHtml}<span>${escapeXml(item.label)}</span></span>`
      + `<div class="dash-bd-bar-bg"><div class="dash-bd-bar-fill" data-bar-w="${ratio}" data-color="${escapeXml(barBg)}"></div></div>`
      + `<span class="dash-bd-val">${escapeXml(formatCompactTokens(item.total_tokens))}</span>`
      + `<span class="dash-bd-cost">${escapeXml(formatCost(item.cost_usd))}</span>`
      + `<span class="dash-bd-pct">${share}%</span>`
      + `</div>`
    );
  };

  const renderModelRow = (item: ModelUsageItem, maxVal: number): string => {
    const shareRatio = item.total_tokens / grandTokens;
    const share = (shareRatio * 100).toFixed(1);
    const ratio = maxVal > 0 ? (item.total_tokens / maxVal).toFixed(4) : '0';
    const barBg = getUsageIntensityGradient(shareRatio, isLight, item.total_tokens, 'all');
    const iconHtml = renderBrandIconHtml(item.model, { provider: item.provider, label: item.model, size: 20 });
    return (
      `<div class="dash-bd-row" title="${escapeXml(`${item.model} (${item.provider}) · ${formatExactTokens(item.total_tokens)} 字数单位 · ${formatCost(item.cost_usd)}`)}">`
      + `<span class="dash-bd-name">${iconHtml}<span>${escapeXml(middleEllipsisModel(item.model, 26))}</span></span>`
      + `<div class="dash-bd-bar-bg"><div class="dash-bd-bar-fill" data-bar-w="${ratio}" data-color="${escapeXml(barBg)}"></div></div>`
      + `<span class="dash-bd-val">${escapeXml(formatCompactTokens(item.total_tokens))}</span>`
      + `<span class="dash-bd-cost">${escapeXml(formatCost(item.cost_usd))}</span>`
      + `<span class="dash-bd-pct">${share}%</span>`
      + `</div>`
    );
  };

  const maxTool = topTools.length ? topTools[0].total_tokens : 1;
  const maxModel = topModels.length ? topModels[0].total_tokens : 1;

  breakdownEl.innerHTML =
    `<div class="dash-breakdown-col"><div class="dash-breakdown-title">${escapeXml(prefix)} TOP 模型分布</div>`
    + (topModels.length ? topModels.map((m) => renderModelRow(m, maxModel)).join('') : '<div class="dash-sub-meta">暂无模型用量数据</div>')
    + `</div>`
    + `<div class="dash-breakdown-col"><div class="dash-breakdown-title">${escapeXml(prefix)} TOP AI 客户端分布</div>`
    + (topTools.length ? topTools.map((c) => renderClientRow(c, maxTool)).join('') : '<div class="dash-sub-meta">暂无工具用量数据</div>')
    + `</div>`;
  applyBarScales(breakdownEl);

  // Plan quotas panorama
  if (limitsMeta) {
    const configuredCount = limits.filter((l) => l.has_credential).length;
    limitsMeta.textContent = `已接入 ${configuredCount} / ${limits.length} 家`;
  }
  const optInCardHtml =
    !allowThirdPartyCredScan && !limits.some((l) => l.has_credential) && isTauriRuntime()
      ? `<div class="dash-limit-card" style="grid-column:1 / -1">`
        + `<div class="dash-limit-head"><span class="dash-limit-title">${renderIconHtml('lock', { size: 15 })}<span>已关闭本机额度读取</span></span>`
        + `<button id="btn-dash-enable-cred-scan" class="dash-mini-btn" type="button">允许读取本机额度</button></div>`
        + `<div class="dash-sub-meta">开启后只在自己电脑上读取配置查余额，绝不上传或保存任何账号密码。</div>`
        + `</div>`
      : '';
  if (!limits.length && !optInCardHtml) {
    limitsEl.innerHTML = '<div class="dash-sub-meta">暂无套餐额度数据，请点击右上角刷新或在主面板设置中配置凭据。</div>';
    return;
  }

  limitsEl.innerHTML = optInCardHtml + limits.map((provider) => renderLimitCard(provider)).join('');
  applyBarScales(limitsEl);
}

function renderLimitCard(provider: LimitProviderStatus): string {
  const isUnavail = provider.status === 'unavailable' || Boolean(provider.unavailable_reason);
  const badgeText = isUnavail
    ? '暂不可查'
    : provider.status === 'ok'
      ? '实时'
      : provider.status === 'cached'
        ? '缓存'
        : provider.status === 'error'
          ? '异常'
          : '未接入';
  const badgeClass = isUnavail || provider.status === 'unconfigured' ? '' : provider.status;

  const limitHint = buildLimitCardErrorHint(provider);
  const fallbackMsg = isUnavail
    ? (provider.unavailable_reason || '这个渠道暂时查不到余额')
    : provider.has_credential ? '等待首次额度拉取' : '未检测到本地登录或手动凭据';
  const errParts = !isUnavail && provider.error_message
    ? extractErrorParts(provider.error_message)
    : { message: fallbackMsg, detail: null };
  const inlineRecoveryHtml = limitHint
    ? `<div class="dash-limit-err-box">`
      + `<div class="dash-limit-err-msg">${escapeXml(limitHint.title)}</div>`
      + `<div class="dash-limit-acts">`
      + `<button class="dash-mini-btn" type="button" data-limit-retry="${escapeXml(provider.id)}">重测额度</button>`
      + `<button class="dash-mini-btn" type="button" data-limit-mute="${escapeXml(provider.id)}">暂不提醒</button>`
      + `</div>`
      + (limitHint.detail ? `<details class="tech-details"><summary>技术详情</summary><pre>${escapeXml(limitHint.detail)}</pre></details>` : '')
      + `</div>`
    : '';
  const windowsHtml = provider.windows.length
    ? provider.windows
        .map((win) => {
          const pct = Math.max(0, Math.min(100, Math.round(win.remaining_percent)));
          const resetLabel = formatResetCountdown(win.reset_at_unix, win.reset_text || '—');
          const barColor = getQuotaRemainingGradient(pct, document.documentElement.dataset.theme === 'light');
          const extraParts: string[] = [];
          if (win.balance_text) extraParts.push(win.balance_text);
          if (win.burn_rate_per_hour != null && win.burn_rate_per_hour > 0) {
            extraParts.push(`燃烧 ${win.burn_rate_per_hour.toFixed(1)}%/h`);
            if (win.remaining_percent > 0) {
              const etaHrs = win.remaining_percent / win.burn_rate_per_hour;
              if (etaHrs < 72) {
                extraParts.push(etaHrs < 1 ? `预计 ${Math.max(1, Math.round(etaHrs * 60))} 分钟耗尽` : `预计 ${etaHrs.toFixed(1)}h 后耗尽`);
              }
            }
          }
          const subRight = extraParts.length ? `${extraParts.join(' · ')} · ${resetLabel}` : resetLabel;
          return (
            `<div class="dash-limit-window">`
            + `<div class="dash-limit-win-row"><span>${escapeXml(win.label)}</span><strong>余 ${pct}%</strong></div>`
            + `<div class="dash-limit-bar"><div class="dash-limit-bar-fill" style="width:${pct}%;background:${escapeXml(barColor)}"></div></div>`
            + `<div class="dash-limit-win-row"><span>${escapeXml(subRight)}</span></div>`
            + `</div>`
          );
        })
        .join('') + (limitHint ? inlineRecoveryHtml : '')
    : limitHint
      ? inlineRecoveryHtml
      : `<div class="dash-sub-meta" title="${escapeXml(errParts.message)}">${escapeXml(errParts.message)}</div>`
        + (errParts.detail ? `<details class="tech-details"><summary>技术详情</summary><pre>${escapeXml(errParts.detail)}</pre></details>` : '');

  return (
    `<div class="dash-limit-card">`
    + `<div class="dash-limit-head">`
    + `<span class="dash-limit-title" title="${escapeXml(provider.label)}">${renderBrandIconHtml(provider.id, { label: provider.label, size: 20 })}<span>${escapeXml(provider.label)}</span>${provider.plan_label ? `<small class="dash-sub-meta">${escapeXml(provider.plan_label)}</small>` : ''}</span>`
    + `<span class="dash-limit-badge ${badgeClass}">${badgeText}</span>`
    + `</div>`
    + windowsHtml
    + `</div>`
  );
}

let spotlightCleanup: (() => void) | null = null;
function bindHeatmapSpotlight(wrap: HTMLElement): void {
  if (spotlightCleanup) {
    spotlightCleanup();
    spotlightCleanup = null;
  }
  const svg = wrap.querySelector('.dash-heatmap');
  if (!(svg instanceof SVGSVGElement)) return;
  const gradient = svg.querySelector('#dashHeatmapSpotlightGradient');

  let frame = 0;
  let visible = false;
  let activeCell: Element | null = null;
  const target = { x: -200, y: -200 };
  const current = { x: -200, y: -200 };

  const setSpotlight = (x: number, y: number): void => {
    gradient?.setAttribute('cx', String(Math.round(x * 10) / 10));
    gradient?.setAttribute('cy', String(Math.round(y * 10) / 10));
  };

  const schedule = (): void => {
    if (frame || !gradient) return;
    if (isReducedMotion()) {
      current.x = target.x;
      current.y = target.y;
      setSpotlight(current.x, current.y);
      return;
    }
    frame = window.requestAnimationFrame(() => {
      frame = 0;
      const dx = target.x - current.x;
      const dy = target.y - current.y;
      if (Math.abs(dx) < 0.12 && Math.abs(dy) < 0.12) {
        current.x = target.x;
        current.y = target.y;
      } else {
        current.x += dx * 0.32;
        current.y += dy * 0.32;
        schedule();
      }
      setSpotlight(current.x, current.y);
    });
  };

  const onMove = (ev: MouseEvent): void => {
    const rect = svg.getBoundingClientRect();
    const view = svg.viewBox.baseVal;
    const x = view.x + ((ev.clientX - rect.left) * view.width) / Math.max(1, rect.width);
    const y = view.y + ((ev.clientY - rect.top) * view.height) / Math.max(1, rect.height);
    target.x = x;
    target.y = y;
    if (!visible) {
      visible = true;
      current.x = x;
      current.y = y;
      setSpotlight(x, y);
    } else {
      schedule();
    }

    const hit = ev.target instanceof Element ? ev.target.closest('.heat[data-d]') : null;
    if (!hit) {
      activeCell?.removeAttribute('data-active');
      activeCell = null;
      hideTooltip();
      return;
    }
    if (activeCell !== hit) {
      activeCell?.removeAttribute('data-active');
      activeCell = hit;
      activeCell.setAttribute('data-active', 'true');
    }
    const date = hit.getAttribute('data-d') ?? '';
    const day = state.dayMap.get(date);
    showHeatTooltip(date, day, ev);
  };

  const onLeave = (): void => {
    if (frame) window.cancelAnimationFrame(frame);
    frame = 0;
    visible = false;
    target.x = -200;
    target.y = -200;
    current.x = -200;
    current.y = -200;
    setSpotlight(-200, -200);
    activeCell?.removeAttribute('data-active');
    activeCell = null;
    hideTooltip();
  };

  svg.addEventListener('mousemove', onMove);
  svg.addEventListener('mouseleave', onLeave);
  spotlightCleanup = () => {
    if (frame) window.cancelAnimationFrame(frame);
    svg.removeEventListener('mousemove', onMove);
    svg.removeEventListener('mouseleave', onLeave);
  };
}

function renderTrends(): void {
  const chartEl = byId('dashChart');
  const legendEl = byId('dashLegend');
  const rangeEl = byId('rangeSelect');
  if (!chartEl || !legendEl || !rangeEl) return;
  hideTooltip();

  // Keep the focused range button when live statistics refresh.
  if (!rangeEl.querySelector('.range-btn')) {
    for (const range of RANGE_OPTIONS) {
      const button = document.createElement('button');
      button.className = 'range-btn';
      button.type = 'button';
      button.dataset.range = range.key;
      button.textContent = range.label;
      rangeEl.appendChild(button);
    }
  }
  for (const button of rangeEl.querySelectorAll<HTMLButtonElement>('.range-btn')) {
    const selected = button.dataset.range === state.range;
    button.classList.toggle('active', selected);
    button.setAttribute('aria-pressed', String(selected));
  }
  for (const item of document.querySelectorAll<HTMLElement>('[data-control="trendBucket"] .seg-btn')) {
    const selected = item.dataset.bucket === state.trendBucket;
    item.classList.toggle('active', selected);
    item.setAttribute('aria-pressed', String(selected));
  }

  const stackGroup = document.querySelector('[data-control="stack"]');
  if (stackGroup instanceof HTMLElement) {
    stackGroup.hidden = state.trendMode !== 'bars';
  }

  const todayKey = localDayKey();
  const allDaily = buildDailyEntries();
  const clamped = clampDaily(allDaily, state.range === 'all' ? 'all' : Number(state.range), todayKey);
  const hasRangeActivity = clamped.some((d) => d.tokens > 0 || d.cost > 0);
  const daySeries =
    state.trendBucket === 'day' && hasRangeActivity
      ? fillCalendarDailyEntries(
          clamped,
          state.range === 'all' ? clamped[0].date : addDaysUTC(todayKey, -(Number(state.range) - 1)),
          todayKey,
        )
      : clamped;
  const daily = aggregateDailyEntries(daySeries, state.trendBucket);
  state.trendEntries = daily;

  const axisLabelOf = (label: string): string =>
    state.trendBucket === 'day' ? shortDate(label) : formatBucketShort(label);
  const longLabelOf = (label: string): string =>
    state.trendBucket === 'day' ? longDate(label) : formatBucketLong(label);

  const cmpStrip = byId('dashTrendsCompare');
  if (cmpStrip) {
    const snap = state.snapshot;
    const todayTok = snap.periods.today?.total_tokens ?? 0;
    const todayCost = snap.periods.today?.cost_usd ?? 0;
    const rangeDays = state.range === 'all' ? 0 : Number(state.range);
    const cmp =
      state.range === 'all'
        ? computePeriodComparison(snap.daily_history, 'all', todayTok, todayCost, todayKey)
        : computeRangeWindowComparison(snap.daily_history, rangeDays, todayTok, todayCost, todayKey);
    const tokDelta = formatDeltaBadgeText(cmp.deltaPercent, state.range === 'all' ? '' : cmp.previousLabel);
    const costDelta = formatDeltaBadgeText(cmp.costDeltaPercent, state.range === 'all' ? '' : cmp.previousLabel);
    const peakDay = daily.reduce(
      (best, row) => (row.tokens > best.tokens ? row : best),
      { date: '', tokens: 0, cost: 0 },
    );
    const obsRangeCount = (() => {
      const startDate =
        state.range === 'all'
          ? ''
          : addDaysUTC(todayKey, -(Math.max(1, rangeDays) - 1));
      const obsDates = new Set<string>();
      for (const b of snap.daily_history) {
        const k = String(b.date || '').slice(0, 10);
        if (k && (!startDate || (k >= startDate && k <= todayKey))) obsDates.add(k);
      }
      if ((snap.last_scan_ms > 0 || todayTok > 0 || todayCost > 0) && todayKey >= startDate) {
        obsDates.add(todayKey);
      }
      return obsDates.size;
    })();
    const avgTokens = obsRangeCount > 0 ? cmp.currentTokens / obsRangeCount : 0;
    const avgCost = obsRangeCount > 0 ? cmp.currentCostUsd / obsRangeCount : 0;
    const tiles = [
      {
        label: state.range === 'all' ? '累计总消耗' : `近 ${rangeDays} 天消耗`,
        value: formatCompactTokens(cmp.currentTokens),
        sub: state.range === 'all' ? `${cmp.activeDays} 个活跃日` : tokDelta.text || `上周期 ${formatCompactTokens(cmp.previousTokens)}`,
        dir: tokDelta.direction,
      },
      {
        label: state.range === 'all' ? '累计总费用' : `近 ${rangeDays} 天费用`,
        value: formatCost(cmp.currentCostUsd),
        sub: state.range === 'all'
          ? (snap.currency === 'USD' ? 'USD 原生计价' : `实时汇率 1$=${snap.usd_to_cny.toFixed(2)}¥`)
          : costDelta.text || `上周期 ${formatCost(cmp.previousCostUsd)}`,
        dir: costDelta.direction,
      },
      {
        label: '区间日均',
        value: obsRangeCount > 0 ? formatCompactTokens(avgTokens) : '—',
        sub: obsRangeCount > 0 ? `${formatCost(avgCost)} / 观测日` : '暂无有效观测',
        dir: 'neutral',
      },
      {
        label: state.trendBucket === 'month' ? '区间单月峰值' : state.trendBucket === 'week' ? '区间单周峰值' : '区间单日峰值',
        value: formatCompactTokens(peakDay.tokens),
        sub: peakDay.date ? `${longLabelOf(peakDay.date)} · ${formatCost(peakDay.cost)}` : '暂无峰值',
        dir: 'neutral',
      },
    ];
    cmpStrip.innerHTML = tiles
      .map(
        (t) =>
          `<div class="dash-cmp-tile">`
          + `<span class="dash-cmp-k">${escapeXml(t.label)}</span>`
          + `<span class="dash-cmp-v">${escapeXml(t.value)}</span>`
          + `<span class="dash-cmp-sub is-${t.dir}">${escapeXml(t.sub)}</span>`
          + `</div>`,
      )
      .join('');
  }

  const w = Math.max(420, chartEl.clientWidth - 16 || 820);
  const h = Math.max(240, chartEl.clientHeight - 16 || 360);
  const pad = { padTop: 14, padRight: 16, padBottom: 26, padLeft: 62 };

  if (state.trendMode === 'kline') {
    legendEl.innerHTML = '';
    const span = daily.length;
    const target = Math.max(8, Math.round((w - pad.padLeft - pad.padRight) / 26));
    const bucketDays =
      state.trendBucket !== 'day'
        ? 1
        : span <= 10 ? 1 : span <= 24 ? 2 : Math.max(3, Math.round(span / target));
    const model = candleChart(daily, {
      width: w,
      height: h,
      gap: 0.36,
      metric: state.trendMetric,
      bucketDays,
      ...pad,
    });
    state.chartModel = model;
    state.chartKind = 'candle';
    const every = Math.max(1, Math.ceil(model.candles.length / 9));
    chartEl.innerHTML = candleChartSvg(model, {
      yTicks: 4,
      formatTick: (v) => formatMetricVal(v, state.trendMetric),
      axisLabel: (c, i) => (i % every === 0 ? axisLabelOf(c.key) : ''),
    });
    bindChartCrosshair(chartEl);
    return;
  }

  if (state.trendMode === 'area') {
    const model = areaTrendChart(daily, {
      width: w,
      height: h,
      metric: state.trendMetric,
      ...pad,
    });
    state.chartModel = model;
    state.chartKind = 'area';
    const isLight = document.documentElement.dataset.theme === 'light';
    const chartPal = getThemeChartPalette(isLight);
    const every = Math.max(1, Math.ceil(model.points.length / 9));
    const metricName = state.trendMetric === 'cost' ? '费用' : '用量';
    const seriesBase = state.trendBucket === 'month' ? '每月' : state.trendBucket === 'week' ? '每周' : '每日';
    const maUnit = state.trendBucket === 'month' ? '7 月均值' : state.trendBucket === 'week' ? '7 周均值' : '7 日均值';
    const seriesLabel = `${seriesBase}${metricName}`;
    const maLabel = `${maUnit}（${metricName}）`;
    chartEl.innerHTML = areaTrendChartSvg(model, {
      yTicks: 4,
      formatTick: (v) => formatMetricVal(v, state.trendMetric),
      formatValue: (v) => formatMetricVal(v, state.trendMetric),
      axisLabel: (point, i) => (i % every === 0 ? axisLabelOf(point.label) : ''),
      seriesLabel,
      maLabel,
      palette: chartPal,
    });
    bindChartCrosshair(chartEl);

    const total = daily.reduce(
      (sum, entry) => sum + (state.trendMetric === 'cost' ? entry.cost : entry.tokens),
      0,
    );
    const latestMa = model.maPoints.length ? model.maPoints[model.maPoints.length - 1].value : 0;
    const legendRow = (label: string, color: string, value: string, hint: string): string =>
      `<div class="dash-legend-row" title="${escapeXml(label)}">`
      + `<span class="dash-legend-name"><span class="dash-legend-swatch" data-color="${escapeXml(color)}"></span><span>${escapeXml(label)}</span></span>`
      + `<span class="dash-legend-val">${escapeXml(value)}</span>`
      + `<span class="dash-legend-pct">${escapeXml(hint)}</span>`
      + `</div>`;
    const curveSwatch = `linear-gradient(90deg, ${chartPal.low}, ${chartPal.midLow}, ${chartPal.midHigh}, ${chartPal.peak})`;
    legendEl.innerHTML =
      legendRow(`${seriesLabel}（低→高）`, curveSwatch, formatMetricVal(total, state.trendMetric), '累计')
      + legendRow(maLabel, chartPal.ma, formatMetricVal(latestMa, state.trendMetric), '最新');
    applyBarScales(legendEl);
    return;
  }

  const model = dailyBarsChart(daily, {
    width: w,
    height: h,
    gap: 0.28,
    stackBy: state.stackBy,
    metric: state.trendMetric,
    ...pad,
  });
  state.chartModel = model;
  state.chartKind = 'bars';

  const colorFor = (key: string): string =>
    displayColor(state.stackBy === 'model' ? modelColor(key) : clientColor(key));

  const every = Math.max(1, Math.ceil(model.bars.length / 9));
  chartEl.innerHTML = barsChartSvg(model, {
    colorFor,
    yTicks: 4,
    formatTick: (v) => formatMetricVal(v, state.trendMetric),
    axisLabel: (bar, i) => (i % every === 0 ? axisLabelOf(bar.label) : ''),
  });
  bindChartCrosshair(chartEl);

  const totals: Record<string, number> = {};
  for (const bar of model.bars) {
    for (const seg of bar.segments) {
      totals[seg.key] = (totals[seg.key] ?? 0) + seg.value;
    }
  }
  const grand = Object.values(totals).reduce((a, b) => a + b, 0) || 1;
  const rows = model.keys
    .map((k) => ({ key: k, value: totals[k] ?? 0 }))
    .filter((r) => r.value > 0)
    .sort((a, b) => b.value - a.value);

  legendEl.innerHTML = rows
    .map(
      (r) =>
        `<div class="dash-legend-row" title="${escapeXml(r.key)}">`
        + `<span class="dash-legend-name"><span class="dash-legend-swatch" data-color="${escapeXml(colorFor(r.key))}"></span><span>${escapeXml(state.stackBy === 'client' ? getVendorLabel(r.key, r.key) : middleEllipsisModel(r.key, 26))}</span></span>`
        + `<span class="dash-legend-val">${escapeXml(formatMetricVal(r.value, state.trendMetric))}</span>`
        + `<span class="dash-legend-pct">${((r.value / grand) * 100).toFixed(1)}%</span>`
        + `</div>`,
    )
    .join('');
  applyBarScales(legendEl);
}

let chartHoverCleanup: (() => void) | null = null;
function bindChartCrosshair(chartEl: HTMLElement): void {
  if (chartHoverCleanup) {
    chartHoverCleanup();
    chartHoverCleanup = null;
  }
  const svg = chartEl.querySelector('.dash-chart');
  if (!(svg instanceof SVGSVGElement)) return;
  const crosshair = svg.querySelector('.chart-crosshair');
  const vLine = svg.querySelector('.crosshair-v');
  const hLine = svg.querySelector('.crosshair-h');
  const hits = Array.from(svg.querySelectorAll('.bar-hover'));
  let hoverIndex = -1;

  if (!chartEl.hasAttribute('tabindex')) chartEl.tabIndex = 0;
  chartEl.setAttribute('role', 'slider');
  chartEl.setAttribute('aria-label', '趋势图表，用左右方向键、Home 和 End 查看明细');
  chartEl.setAttribute('aria-valuemin', '0');
  chartEl.setAttribute('aria-valuemax', String(Math.max(0, hits.length - 1)));
  chartEl.removeAttribute('aria-valuenow');
  chartEl.removeAttribute('aria-valuetext');

  const clearFocus = (): void => {
    hoverIndex = -1;
    if (crosshair instanceof SVGElement) crosshair.setAttribute('hidden', '');
    chartEl.removeAttribute('aria-valuenow');
    chartEl.removeAttribute('aria-valuetext');
    hideTooltip();
  };

  const focusAt = (idx: number, pointerEv?: { clientX: number; clientY: number }): void => {
    if (!state.chartModel || hits.length === 0) return;
    const clamped = Math.max(0, Math.min(hits.length - 1, idx));
    const hit = hits[clamped];
    if (!hit) return;
    hoverIndex = clamped;

    const rect = svg.getBoundingClientRect();
    const view = svg.viewBox.baseVal;
    const cxStr = hit.getAttribute('data-cx') ?? '0';
    const cxNum = Number(cxStr) || 0;
    const plotMidY = state.chartModel.plot.y + state.chartModel.plot.h * 0.45;
    const svgY = pointerEv && rect.height > 0 && view.height > 0
      ? Math.max(
          state.chartModel.plot.y,
          Math.min(
            state.chartModel.plot.y + state.chartModel.plot.h,
            view.y + ((pointerEv.clientY - rect.top) * view.height) / Math.max(1, rect.height),
          ),
        )
      : plotMidY;

    if (crosshair instanceof SVGElement && vLine && hLine) {
      crosshair.removeAttribute('hidden');
      vLine.setAttribute('x1', cxStr);
      vLine.setAttribute('x2', cxStr);
      hLine.setAttribute('y1', String(Math.round(svgY * 10) / 10));
      hLine.setAttribute('y2', String(Math.round(svgY * 10) / 10));
    }

    const clientPt = pointerEv ?? {
      clientX: rect.left + ((cxNum - view.x) / Math.max(1, view.width)) * rect.width,
      clientY: rect.top + ((svgY - view.y) / Math.max(1, view.height)) * rect.height,
    };

    const dataIdx = Number(hit.getAttribute('data-i'));
    let labelText = '';
    if (state.chartKind === 'candle' && 'candles' in state.chartModel) {
      const candle = state.chartModel.candles[dataIdx];
      if (candle) {
        showCandleTooltip(candle, clientPt);
        labelText = candle.key;
      } else {
        hideTooltip();
      }
    } else if ('maPoints' in state.chartModel) {
      const point = state.chartModel.points[dataIdx];
      if (point) {
        showAreaTooltip(point, dataIdx, clientPt);
        labelText = `${point.label} ${formatMetricVal(point.value, state.trendMetric)}`;
      } else {
        hideTooltip();
      }
    } else if ('bars' in state.chartModel) {
      const bar = state.chartModel.bars[dataIdx];
      if (bar) {
        showBarTooltip(bar, clientPt);
        labelText = `${bar.label} ${formatMetricVal(bar.total, state.trendMetric)}`;
      } else {
        hideTooltip();
      }
    }
    chartEl.setAttribute('aria-valuenow', String(clamped));
    if (labelText) chartEl.setAttribute('aria-valuetext', labelText);
  };

  const onMove = (ev: MouseEvent): void => {
    const hit = ev.target instanceof Element ? ev.target.closest('.bar-hover') : null;
    if (!hit || !state.chartModel) {
      clearFocus();
      return;
    }
    const pos = hits.indexOf(hit);
    if (pos >= 0) focusAt(pos, ev);
  };

  const onKeyDown = (ev: KeyboardEvent): void => {
    if (hits.length === 0) return;
    if (ev.key === 'Escape') {
      clearFocus();
      return;
    }
    const nextIdx =
      ev.key === 'Home'
        ? 0
        : ev.key === 'End'
          ? hits.length - 1
          : ev.key === 'ArrowLeft'
            ? (hoverIndex < 0 ? hits.length - 1 : Math.max(0, hoverIndex - 1))
            : ev.key === 'ArrowRight'
              ? (hoverIndex < 0 ? 0 : Math.min(hits.length - 1, hoverIndex + 1))
              : -1;
    if (nextIdx < 0) return;
    ev.preventDefault();
    focusAt(nextIdx);
  };

  svg.addEventListener('mousemove', onMove);
  svg.addEventListener('mouseleave', clearFocus);
  chartEl.addEventListener('keydown', onKeyDown);
  chartEl.addEventListener('blur', clearFocus);
  chartHoverCleanup = () => {
    svg.removeEventListener('mousemove', onMove);
    svg.removeEventListener('mouseleave', clearFocus);
    chartEl.removeEventListener('keydown', onKeyDown);
    chartEl.removeEventListener('blur', clearFocus);
  };
}

function renderClients(): void {
  const runtimesBar = byId('localRuntimesBar');
  const tbody = byId('clientsTableBody');
  if (!runtimesBar || !tbody) return;

  const { local_runtimes, periods } = state.snapshot;
  runtimesBar.innerHTML = local_runtimes.length
    ? local_runtimes
        .map((rt) => {
          const models = rt.loaded_models.length ? ` · 已加载：${rt.loaded_models.join(', ')}` : '';
          return (
            `<span class="runtime-chip" title="${escapeXml(`${rt.label}${models}`)}">`
            + `<span class="runtime-dot${rt.running ? ' running' : ''}"></span>`
            + `<span>${escapeXml(rt.label)} (${rt.running ? '运行中' : '未运行'}${rt.loaded_models.length ? ` · ${rt.loaded_models.length} 模型` : ''})</span>`
            + `</span>`
          );
        })
        .join('')
    : '<span class="dash-sub-meta">未检测到本地推理服务 (Ollama / LM Studio)</span>';

  const periodStats = periods[state.clientsPeriod];
  const filteredClients = filterListItems(periodStats.clients, state.clientsQuery, (c) => {
    const modelText = c.models.map((m) => `${m.model} ${m.provider}`).join(' ');
    return `${c.id} ${c.label} ${c.source} ${modelText}`;
  });

  const sortedClients = [...filteredClients].sort((a, b) => {
    if (state.clientsSort === 'cost') return b.cost_usd - a.cost_usd;
    if (state.clientsSort === 'calls') return b.message_count - a.message_count;
    if (state.clientsSort === 'speed') {
      const sa = a.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
      const sb = b.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
      return sa - sb;
    }
    return b.total_tokens - a.total_tokens;
  });

  if (!sortedClients.length) {
    tbody.innerHTML = `<tr><td colspan="9" class="dash-sub-meta" style="text-align:center;padding:22px;">${
      state.clientsQuery ? '未找到匹配的工具或模型' : `${getUsagePeriodLabel(state.clientsPeriod)}暂无记录`
    }</td></tr>`;
    return;
  }

  const rowsHtml: string[] = [];
  for (const client of sortedClients) {
    const speedText = client.ms_per_1k_tokens != null ? `${Math.round(client.ms_per_1k_tokens)} ms/1k` : '—';
    rowsHtml.push(
      `<tr class="client-group-row">`
      + `<td title="${escapeXml(`${client.label} (${client.id})`)}"><span class="ellipsis-cell">${renderBrandIconHtml(client.id, { label: client.label, size: 20 })}<span>${escapeXml(client.label)}</span></span></td>`
      + `<td>${escapeXml(SOURCE_TEXT[client.source] ?? client.source)}</td>`
      + `<td class="num">${escapeXml(formatCompactTokens(client.input_tokens))}</td>`
      + `<td class="num">${escapeXml(formatCompactTokens(client.output_tokens))}</td>`
      + `<td class="num">${escapeXml(formatCompactTokens(client.cache_read_tokens))}</td>`
      + `<td class="num" title="${escapeXml(formatExactTokens(client.total_tokens))}">${escapeXml(formatCompactTokens(client.total_tokens))}</td>`
      + `<td class="num">${escapeXml(formatExactTokens(client.message_count))}</td>`
      + `<td class="num">${escapeXml(speedText)}</td>`
      + `<td class="num">${escapeXml(formatCost(client.cost_usd))}</td>`
      + `</tr>`,
    );

    const mergedClientModels = mergeModelUsageItems(client.models);
    const matchingModels = filterListItems(mergedClientModels, state.clientsQuery, (m) => `${m.model} ${m.provider} ${client.label}`);
    const modelsToShow = matchingModels.length > 0 ? matchingModels : mergedClientModels;
    const sortedModels = [...modelsToShow].sort((a, b) => {
      if (state.clientsSort === 'cost') return b.cost_usd - a.cost_usd;
      if (state.clientsSort === 'calls') return b.message_count - a.message_count;
      if (state.clientsSort === 'speed') {
        const sa = a.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
        const sb = b.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
        return sa - sb;
      }
      return b.total_tokens - a.total_tokens;
    });

    for (const m of sortedModels) {
      const mSpeed = m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)} ms/1k` : '—';
      rowsHtml.push(
        `<tr class="model-sub-row">`
        + `<td title="${escapeXml(`${m.model} · ${m.provider}`)}"><span class="ellipsis-cell">${renderBrandIconHtml(m.model, { provider: m.provider, label: m.model, size: 16 })}<span>${escapeXml(middleEllipsisModel(m.model, 34))}</span></span></td>`
        + `<td>${escapeXml(m.provider)}</td>`
        + `<td class="num">${escapeXml(formatCompactTokens(m.input_tokens))}</td>`
        + `<td class="num">${escapeXml(formatCompactTokens(m.output_tokens))}</td>`
        + `<td class="num">${escapeXml(formatCompactTokens(m.cache_read_tokens))}</td>`
        + `<td class="num" title="${escapeXml(formatExactTokens(m.total_tokens))}">${escapeXml(formatCompactTokens(m.total_tokens))}</td>`
        + `<td class="num">${escapeXml(formatExactTokens(m.message_count))}</td>`
        + `<td class="num">${escapeXml(mSpeed)}</td>`
        + `<td class="num">${escapeXml(formatCost(m.cost_usd))}</td>`
        + `</tr>`,
      );
    }
  }

  tbody.innerHTML = rowsHtml.join('');
  applyBarScales(tbody);
}

function projectCacheHitRate(project: ProjectUsageItem): number {
  return computeCacheHitRate(project);
}

function projectGradientSegments(project: ProjectUsageItem): Array<{ id: string; label: string; color: string; pct: number; tokens: number }> {
  const source = [...project.clients]
    .filter((c) => c.total_tokens > 0)
    .sort((a, b) => b.total_tokens - a.total_tokens);
  const total = source.reduce((sum, c) => sum + c.total_tokens, 0);
  if (total <= 0 || !source.length) {
    const fallbackId = project.clients[0]?.id ?? project.key;
    const fallbackLabel = project.clients[0]?.label ?? getVendorLabel(fallbackId, 'AI 工具');
    return [{ id: fallbackId, label: fallbackLabel, color: displayColor(getVendorColor(fallbackId)), pct: 100, tokens: project.total_tokens }];
  }
  return source.map((c) => ({
    id: c.id,
    label: getVendorLabel(c.id, c.label),
    color: displayColor(getVendorColor(c.id)),
    pct: (c.total_tokens / total) * 100,
    tokens: c.total_tokens,
  }));
}

function renderProjectDetail(project: ProjectUsageItem): string {
  const total = Math.max(1, project.total_tokens);
  const clientRows = [...project.clients]
    .sort((a, b) => b.total_tokens - a.total_tokens)
    .map((c) => {
      const share = ((c.total_tokens / total) * 100).toFixed(1);
      return (
        `<div class="dash-proj-detail-row" title="${escapeXml(`${c.label} · ${formatExactTokens(c.total_tokens)} 字数单位 · ${formatCost(c.cost_usd)}`)}">`
        + `<span class="dash-bd-name">${renderBrandIconHtml(c.id, { label: c.label, size: 18 })}<span>${escapeXml(getVendorLabel(c.id, c.label))}</span></span>`
        + `<span class="dash-proj-detail-share">${share}%</span>`
        + `<span class="dash-proj-detail-val">${escapeXml(formatCompactTokens(c.total_tokens))}</span>`
        + `<span class="dash-proj-detail-cost">${escapeXml(formatCost(c.cost_usd))}</span>`
        + `</div>`
      );
    })
    .join('');

  const models = [...mergeModelUsageItems(project.models)].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 10);
  const maxModel = models.length ? models[0].total_tokens : 1;
  const isLight = document.documentElement.dataset.theme === 'light';
  const modelRows = models
    .map((m) => {
      const ratio = maxModel > 0 ? (m.total_tokens / maxModel).toFixed(4) : '0';
      const barBg = getUsageIntensityGradient(m.total_tokens / total, isLight, m.total_tokens, 'all');
      return (
        `<div class="dash-bd-row" title="${escapeXml(`${m.model} (${m.provider}) · ${formatExactTokens(m.total_tokens)} 字数单位 · ${formatCost(m.cost_usd)}`)}">`
        + `<span class="dash-bd-name">${renderBrandIconHtml(m.model, { provider: m.provider, label: m.model, size: 18 })}<span>${escapeXml(middleEllipsisModel(m.model, 26))}</span></span>`
        + `<div class="dash-bd-bar-bg"><div class="dash-bd-bar-fill" data-bar-w="${ratio}" data-color="${escapeXml(barBg)}"></div></div>`
        + `<span class="dash-bd-val">${escapeXml(formatCompactTokens(m.total_tokens))}</span>`
        + `<span class="dash-bd-pct">${escapeXml(formatCost(m.cost_usd))}</span>`
        + `</div>`
      );
    })
    .join('');

  return (
    `<div class="dash-proj-detail">`
    + `<div class="dash-proj-detail-col">`
    + `<div class="dash-breakdown-title">AI 软件明细</div>`
    + (clientRows || '<div class="dash-sub-meta">暂无软件归属</div>')
    + `</div>`
    + `<div class="dash-proj-detail-col">`
    + `<div class="dash-breakdown-title">Top 10 模型</div>`
    + (modelRows || '<div class="dash-sub-meta">暂无模型明细</div>')
    + `</div>`
    + `</div>`
  );
}

function renderProjects(): void {
  const listEl = byId('projectsList');
  const summaryEl = byId('projectsSummaryBar');
  if (!listEl) return;

  const periodStats = state.snapshot.periods[state.projectsPeriod];
  const allProjects = periodStats.projects ?? [];

  const filtered = filterListItems(allProjects, state.projectsQuery, (p) => {
    const fmt = formatWorkspaceProjectName(p.key, p.label, p.path);
    const clientText = p.clients.map((c) => `${c.id} ${c.label}`).join(' ');
    const modelText = p.models.map((m) => `${m.model} ${m.provider}`).join(' ');
    return `${fmt.label} ${fmt.fullPath} ${p.label} ${p.path ?? ''} ${clientText} ${modelText}`;
  });

  const sorted = [...filtered].sort((a, b) => {
    if (state.projectsSort === 'cost') return b.cost_usd - a.cost_usd;
    if (state.projectsSort === 'sessions') return b.session_count - a.session_count;
    return b.total_tokens - a.total_tokens;
  });

  const totalTokens = allProjects.reduce((sum, p) => sum + p.total_tokens, 0);
  const totalCost = allProjects.reduce((sum, p) => sum + p.cost_usd, 0);
  const totalSessions = allProjects.reduce((sum, p) => sum + p.session_count, 0);
  const distinctClients = new Set<string>();
  for (const p of allProjects) {
    for (const c of p.clients) distinctClients.add(c.id);
  }
  const rankedProjects = [...allProjects].sort((a, b) => b.total_tokens - a.total_tokens);
  const topProject =
    rankedProjects.find((p) => !formatWorkspaceProjectName(p.key, p.label, p.path).isUnassigned) ??
    rankedProjects[0] ??
    null;
  const topProjectName = topProject
    ? formatWorkspaceProjectName(topProject.key, topProject.label, topProject.path).label
    : '—';

  if (summaryEl) {
    const tiles = [
      {
        label: '项目总数',
        value: `${allProjects.length} 个`,
        sub: `${getUsagePeriodLabel(state.projectsPeriod)}有用量记录`,
      },
      {
        label: '项目总用量',
        value: formatCompactTokens(totalTokens),
        sub: `${formatCost(totalCost)} 累计`,
      },
      {
        label: '总对话数',
        value: formatExactTokens(totalSessions),
        sub: `覆盖 ${distinctClients.size} 个 AI 工具`,
      },
      {
        label: '最重项目',
        value: topProjectName,
        sub: topProject ? `${formatCompactTokens(topProject.total_tokens)} · ${((topProject.total_tokens / Math.max(1, totalTokens)) * 100).toFixed(1)}%` : '暂无项目记录',
      },
    ];
    summaryEl.innerHTML = tiles
      .map(
        (t) =>
          `<div class="dash-cmp-tile">`
          + `<span class="dash-cmp-k">${escapeXml(t.label)}</span>`
          + `<span class="dash-cmp-v">${escapeXml(t.value)}</span>`
          + `<span class="dash-cmp-sub">${escapeXml(t.sub)}</span>`
          + `</div>`,
      )
      .join('');
  }

  if (!allProjects.length) {
    listEl.innerHTML =
      `<div class="dash-project-empty">`
      + `<div class="dash-project-empty-title">${escapeXml(getUsagePeriodLabel(state.projectsPeriod))}暂无项目用量记录</div>`
      + `<p class="dash-project-empty-desc">扫描本机 AI 客户端后，将按文件夹聚合每个项目的用量、费用与所使用软件 / 模型明细。</p>`
      + `<div class="dash-empty-actions"><button class="dash-btn-primary" type="button" data-projects-scan>立即扫描</button></div>`
      + `</div>`;
    return;
  }

  if (!sorted.length) {
    listEl.innerHTML =
      `<div class="dash-project-empty">`
      + `<div class="dash-project-empty-title">未找到匹配的项目</div>`
      + `<p class="dash-project-empty-desc">尝试调整搜索关键词或切换统计周期。</p>`
      + `</div>`;
    return;
  }

  const maxSortVal = Math.max(
    1,
    ...sorted.map((p) => (state.projectsSort === 'cost' ? p.cost_usd : state.projectsSort === 'sessions' ? p.session_count : p.total_tokens)),
  );
  const totalSortVal = Math.max(
    1,
    state.projectsSort === 'cost' ? totalCost : state.projectsSort === 'sessions' ? totalSessions : totalTokens,
  );
  const shareUnitLabel = state.projectsSort === 'cost' ? '占总费用' : state.projectsSort === 'sessions' ? '占总对话' : '占总用量';

  listEl.innerHTML = sorted
    .map((p) => {
      const projFmt = formatWorkspaceProjectName(p.key, p.label, p.path);
      const pathText = projFmt.isUnassigned ? '跨文件夹或未归属项目的临时对话' : projFmt.fullPath;
      const expanded = state.expandedProjects.has(p.key);
      const segList = projectGradientSegments(p);
      const sortVal = state.projectsSort === 'cost' ? p.cost_usd : state.projectsSort === 'sessions' ? p.session_count : p.total_tokens;
      const barFillPct = Math.max(2.5, Math.min(100, (sortVal / maxSortVal) * 100));
      const sharePct = (sortVal / totalSortVal) * 100;
      const shareText = sharePct >= 0.1 ? `${sharePct.toFixed(1)}%` : '<0.1%';
      const segments = segList
        .map(
          (seg) =>
            `<span class="dash-proj-bar-seg" style="width:${seg.pct.toFixed(4)}%;background:${escapeXml(seg.color)}" title="${escapeXml(`${seg.label}：${formatCompactTokens(seg.tokens)} (${seg.pct.toFixed(1)}%)`)}"></span>`,
        )
        .join('');
      const toolChips = segList
        .slice(0, 3)
        .map((seg) => {
          const pctStr = segList.length === 1 ? '' : ` ${Math.round(seg.pct)}%`;
          return (
            `<span class="dash-proj-tool-chip" title="${escapeXml(`${seg.label} · ${formatCompactTokens(seg.tokens)} (${seg.pct.toFixed(1)}%)`)}">`
            + `<span class="dash-proj-tool-dot" style="background:${escapeXml(seg.color)}"></span>`
            + `${renderBrandIconHtml(seg.id, { label: seg.label, size: 14 })}`
            + `<span>${escapeXml(seg.label)}${pctStr}</span>`
            + `</span>`
          );
        })
        .join('')
        + (segList.length > 3 ? `<span class="dash-proj-tool-more">+${segList.length - 3}</span>` : '');
      const cachePct = projectCacheHitRate(p).toFixed(1);
      return (
        `<article class="dash-proj-card${expanded ? ' is-open' : ''}" data-project-key="${escapeXml(p.key)}">`
        + `<button class="dash-proj-head" type="button" data-project-toggle aria-expanded="${expanded}">`
        + `<div class="dash-proj-top">`
        + `<span class="dash-proj-name">${escapeXml(projFmt.label)}</span>`
        + `<span class="dash-proj-badges"><span>${escapeXml(formatExactTokens(p.session_count))} 对话</span><span>${escapeXml(formatExactTokens(p.message_count))} 调用</span></span>`
        + `</div>`
        + `<div class="dash-proj-subrow">`
        + `<div class="dash-proj-tools">${toolChips}</div>`
        + `<div class="dash-proj-path" title="${escapeXml(pathText)}">${escapeXml(pathText)}</div>`
        + `</div>`
        + `<div class="dash-proj-bar-row">`
        + `<div class="dash-proj-bar" title="${escapeXml(`${shareUnitLabel} ${shareText}（条长按最重项目比例显示，颜色代表所用 AI 工具）`)}"><div class="dash-proj-bar-fill" style="width:${barFillPct.toFixed(2)}%">${segments}</div></div>`
        + `<span class="dash-proj-share">${shareUnitLabel} <strong>${shareText}</strong></span>`
        + `</div>`
        + `<div class="dash-proj-metrics">`
        + `<span class="dash-proj-metric"><span class="dash-proj-metric-k">总用量</span><strong title="${escapeXml(formatExactTokens(p.total_tokens))}">${escapeXml(formatCompactTokens(p.total_tokens))}</strong></span>`
        + `<span class="dash-proj-metric"><span class="dash-proj-metric-k">总费用</span><strong>${escapeXml(formatCost(p.cost_usd))}</strong></span>`
        + `<span class="dash-proj-metric"><span class="dash-proj-metric-k">缓存命中</span><strong>${cachePct}%</strong></span>`
        + `<span class="dash-proj-caret">${expanded ? '收起明细 ▴' : '查看明细 ▾'}</span>`
        + `</div>`
        + `</button>`
        + (expanded ? renderProjectDetail(p) : '')
        + `</article>`
      );
    })
    .join('');
  applyBarScales(listEl);
}

function extractBasename(path: string | null | undefined): string {
  const trimmed = String(path ?? '').trim().replace(/[\\/]+$/, '');
  if (!trimmed) return '';
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

function syncWorkspaceMap(appState: AppStateSnapshot): void {
  const map = new Map<string, { name: string; path: string }>();
  if (appState.active_workspace_id && appState.config.active_workspace) {
    const path = appState.config.active_workspace;
    map.set(appState.active_workspace_id, { name: extractBasename(path) || path, path });
  }
  for (const ws of appState.config.recent_workspaces) {
    if (!ws.workspace_id || !ws.path || map.has(ws.workspace_id)) continue;
    map.set(ws.workspace_id, { name: extractBasename(ws.path) || ws.path, path: ws.path });
  }
  state.workspaceMap = map;
}

function resolveWorkspaceDisplay(workspaceId: string): { name: string; fullPath: string } {
  if (isUnassignedWorkspace(workspaceId)) {
    return { name: '未归类文件夹', fullPath: '未归类文件夹' };
  }
  const hit = state.workspaceMap.get(workspaceId);
  if (hit) return { name: decodeWorkspaceSlug(hit.name), fullPath: hit.path };
  if (/^[a-z]-(?:users|home|var|opt|mnt)-|[\\/]/i.test(workspaceId)) {
    return { name: decodeWorkspaceSlug(workspaceId), fullPath: workspaceId };
  }
  const shortId = workspaceId.slice(0, 6);
  return { name: shortId ? `文件夹 #${shortId}` : '未知文件夹', fullPath: workspaceId };
}

function disposeSessionHoldButtons(): void {
  for (const dispose of sessionHoldDisposers) {
    try { dispose(); } catch {}
  }
  sessionHoldDisposers = [];
}

function renderSessions(): void {
  const listEl = byId('sessionsList');
  const detailEl = byId('sessionDetailPane');
  if (!listEl || !detailEl) return;
  disposeSessionHoldButtons();

  if (!state.sessions.length) {
    listEl.innerHTML = '<div class="dash-sub-meta">暂无远端会话操作记录。远端 AI 接入智枢后将按任务分组审计。</div>';
    detailEl.innerHTML = '<div class="dash-sub-meta">选择左侧会话以查看每步操作详情、代码变更对比与检查点撤回。</div>';
    return;
  }

  if (!state.selectedSessionId || !state.sessions.some((s) => s.session_id === state.selectedSessionId)) {
    state.selectedSessionId = state.sessions[0].session_id;
    sessionStepLimit = 60;
  }

  listEl.innerHTML = state.sessions
    .map((s) => {
      const active = s.session_id === state.selectedSessionId ? ' active' : '';
      const timeRange = `${formatActivityTime(s.started_at_ms, true)} - ${formatActivityTime(s.ended_at_ms, true)}`;
      const wsDisplay = resolveWorkspaceDisplay(s.workspace_id);
      return (
        `<button class="dash-session-item${active}" type="button" data-session-id="${escapeXml(s.session_id)}">`
        + `<div class="dash-session-top"><span class="ellipsis-cell" title="${escapeXml(wsDisplay.fullPath)}">${escapeXml(wsDisplay.name)}</span><span>${s.total_steps} 步</span></div>`
        + `<div class="dash-session-meta"><span>${escapeXml(timeRange)}</span><span>变更 ${s.mutating_steps} · 可撤回 ${s.checkpoint_ids.length}</span></div>`
        + `</button>`
      );
    })
    .join('');

  const selected = state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? state.sessions[0];
  const selectedWs = resolveWorkspaceDisplay(selected.workspace_id);
  const filesChips = selected.files_touched.length
    ? selected.files_touched
        .map((f) => `<span class="runtime-chip ellipsis-cell" style="max-width:220px" title="${escapeXml(f)}">${escapeXml(f)}</span>`)
        .join('')
    : '<span class="dash-sub-meta">无文件写入变更</span>';

  const totalEvents = selected.events.length;
  const visibleEvents = selected.events.slice(0, sessionStepLimit);
  const stepsHtml = visibleEvents
    .map((ev) => {
      const diffHtml = ev.diff_preview
        ? `<div class="diff-box">${parseUnifiedDiffLines(ev.diff_preview)
            .map((line) => `<div class="diff-line diff-${line.kind}">${escapeXml(line.text)}</div>`)
            .join('')}</div>`
        : '';
      const undoBtn = ev.checkpoint_id
        ? `<button class="dash-mini-btn" type="button" data-undo-cp="${escapeXml(ev.checkpoint_id)}" title="长按以确认撤回此步">长按撤回</button>`
        : '';
      return (
        `<div class="dash-step-card">`
        + `<div class="dash-step-head">`
        + `<div><strong>${escapeXml(ev.tool)}</strong> <span class="dash-sub-meta">${escapeXml(STATUS_TEXT[ev.status] ?? ev.status)} · ${escapeXml(formatActivityTime(ev.ts_unix_ms))}</span></div>`
        + undoBtn
        + `</div>`
        + `<div class="dash-sub-meta" title="${escapeXml(ev.summary)}">${escapeXml(ev.summary)}</div>`
        + diffHtml
        + `</div>`
      );
    })
    .join('');

  const rollbackAllBtn = selected.checkpoint_ids.length
    ? `<button id="rollbackSessionBtn" class="dash-btn-danger" type="button" title="长按 0.7 秒确认整段撤回">长按整段撤回 (${selected.checkpoint_ids.length} 个检查点)</button>`
    : '<span class="dash-sub-meta">无可撤回检查点</span>';

  const loadMoreBtn =
    totalEvents > sessionStepLimit
      ? `<button id="loadMoreStepsBtn" class="dash-mini-btn" type="button" style="align-self:center;margin:6px 0">加载更多步骤（已显示 ${visibleEvents.length} / ${totalEvents} 步）</button>`
      : '';

  detailEl.innerHTML =
    `<div class="dash-section-head">`
    + `<div><div class="dash-section-title" title="${escapeXml(selected.session_id)}">远端会话 ${escapeXml(selected.session_id)}</div><div class="dash-sub-meta" title="${escapeXml(selectedWs.fullPath)}">${escapeXml(selectedWs.name)} · ${selected.total_steps} 步 (${selected.failed_steps} 失败)</div></div>`
    + rollbackAllBtn
    + `</div>`
    + `<div class="dash-runtimes-bar">${filesChips}</div>`
    + stepsHtml
    + loadMoreBtn;

  byId('loadMoreStepsBtn')?.addEventListener('click', () => {
    sessionStepLimit += 80;
    renderSessions();
  });
  const rollbackBtn = byId('rollbackSessionBtn');
  if (rollbackBtn instanceof HTMLButtonElement) {
    sessionHoldDisposers.push(
      attachHoldToConfirm(rollbackBtn, {
        durationMs: 700,
        holdLabel: '长按确认整段撤回',
        onConfirm: () => handleRollbackSession(selected.checkpoint_ids, true),
      }),
    );
  }
  for (const btn of detailEl.querySelectorAll('[data-undo-cp]')) {
    if (btn instanceof HTMLButtonElement && btn.dataset.undoCp) {
      const cpId = btn.dataset.undoCp;
      sessionHoldDisposers.push(
        attachHoldToConfirm(btn, {
          durationMs: 700,
          holdLabel: '长按确认撤回此步',
          onConfirm: () => handleUndoCheckpoint(cpId, true),
        }),
      );
    }
  }
}

async function handleRollbackSession(checkpointIds: string[], skipConfirm = false): Promise<void> {
  if (!checkpointIds.length || !isTauriRuntime()) return;
  if (!skipConfirm && !(await askConfirm(`确定要一次撤回这 ${checkpointIds.length} 处改动，把文件恢复到操作前的样子吗？`, '确认撤回'))) return;
  try {
    const res = await ipc.rollbackSession(checkpointIds);
    const errText = res.errors.length ? `（${res.errors.length} 个失败：${formatIpcError(res.errors[0])}）` : '';
    showToast(`整段撤回完成：已恢复 ${res.restored} 处改动${errText}`);
    await loadSessions();
  } catch (err) {
    showToast(`整段撤回失败：${formatIpcError(err)}`);
  }
}

async function handleUndoCheckpoint(checkpointId: string, skipConfirm = false): Promise<void> {
  if (!isTauriRuntime()) return;
  if (!skipConfirm && !(await askConfirm('确定要把这处改动恢复到操作前的样子吗？当前文件里的新改动会被覆盖。', '确认撤回'))) return;
  try {
    const restored = await ipc.undoCheckpoint(checkpointId);
    showToast(`已撤回此步，恢复 ${restored.length} 个文件`);
    await loadSessions();
  } catch (err) {
    showToast(`撤回失败：${formatIpcError(err)}`);
  }
}

function hideTooltip(): void {
  byId('dashTooltip')?.classList.add('hidden');
}

function positionTooltip(ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  tt.classList.remove('hidden');
  const rect = tt.getBoundingClientRect();
  const pad = 14;
  let x = ev.clientX + pad;
  let y = ev.clientY + pad;
  if (x + rect.width > window.innerWidth - 8) x = ev.clientX - rect.width - pad;
  if (y + rect.height > window.innerHeight - 8) y = ev.clientY - rect.height - pad;
  tt.style.left = `${Math.max(8, x)}px`;
  tt.style.top = `${Math.max(8, y)}px`;
}

function showHeatTooltip(date: string, day: { tokens: number; cost: number } | undefined, ev: MouseEvent): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const tokens = day?.tokens ?? 0;
  const cost = day?.cost ?? 0;
  tt.innerHTML =
    `<div class="tt-head">${escapeXml(longDate(date))}</div>`
    + `<div class="tt-row"><span class="tt-name">用量</span><span class="tt-val">${escapeXml(formatExactTokens(tokens))}</span></div>`
    + `<div class="tt-row"><span class="tt-name">费用</span><span class="tt-val">${escapeXml(formatCost(cost))}</span></div>`;
  positionTooltip(ev);
}

function showBarTooltip(bar: DailyBarsChartModel['bars'][number], ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const segs = bar.segments.filter((s) => s.value > 0).sort((a, b) => b.value - a.value);
  const rows = segs
    .map((s) => {
      const color = displayColor(state.stackBy === 'model' ? modelColor(s.key) : clientColor(s.key));
      const label = state.stackBy === 'client' ? getVendorLabel(s.key, s.key) : s.key;
      return (
        `<div class="tt-row">`
        + `<span class="tt-dot" data-color="${escapeXml(color)}"></span>`
        + `<span class="tt-name">${escapeXml(label)}</span>`
        + `<span class="tt-val">${escapeXml(formatMetricVal(s.value, state.trendMetric))}</span>`
        + `</div>`
      );
    })
    .join('');
  const head = state.trendBucket === 'day' ? longDate(bar.label) : formatBucketLong(bar.label);
  tt.innerHTML = `<div class="tt-head">${escapeXml(head)} · ${escapeXml(formatMetricVal(bar.total, state.trendMetric))}</div>${rows}`;
  applyBarScales(tt);
  positionTooltip(ev);
}

function showCandleTooltip(c: CandleChartModel['candles'][number], ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const short = (key: string): string => (state.trendBucket === 'day' ? shortDate(key) : formatBucketShort(key));
  const head = c.endKey && c.endKey !== c.key ? `${short(c.key)} – ${short(c.endKey)}` : short(c.key);
  const ohlc: Array<[string, number]> = [
    ['起始', c.open],
    ['峰值', c.high],
    ['最低', c.low],
    ['结束', c.close],
  ];
  tt.innerHTML =
    `<div class="tt-head">${escapeXml(head)}</div>`
    + ohlc
      .map(
        ([k, v]) =>
          `<div class="tt-row"><span class="tt-name">${k}</span><span class="tt-val">${escapeXml(formatMetricVal(v, state.trendMetric))}</span></div>`,
      )
      .join('');
  positionTooltip(ev);
}

function showAreaTooltip(point: AreaPoint, index: number, ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const model = state.chartModel;
  const maPoint = model && 'maPoints' in model ? model.maPoints[index] : undefined;
  const entry = state.trendEntries[index];
  const tokens = entry?.tokens ?? (state.trendMetric === 'tokens' ? point.value : 0);
  const cost = entry?.cost ?? (state.trendMetric === 'cost' ? point.value : 0);

  let topClientLabel = '—';
  if (entry?.perClient && Object.keys(entry.perClient).length > 0) {
    const ranked = Object.entries(entry.perClient).sort(
      (a, b) => (b[1][state.trendMetric] || 0) - (a[1][state.trendMetric] || 0),
    );
    const [clientId] = ranked[0];
    topClientLabel = getVendorLabel(clientId, clientId);
  }

  const maText = maPoint ? formatMetricVal(maPoint.value, state.trendMetric) : '—';
  const diffPct = maPoint && maPoint.value > 0 ? ((point.value - maPoint.value) / maPoint.value) * 100 : 0;
  const diffText = `${diffPct >= 0 ? '+' : ''}${diffPct.toFixed(1)}%`;
  const diffClass = diffPct >= 0 ? 'is-up' : 'is-down';
  const maUnit = state.trendBucket === 'month' ? '7 月均值' : state.trendBucket === 'week' ? '7 周均值' : '7 日均值';
  const maRow = maPoint
    ? `<div class="tt-row"><span class="tt-name">${maUnit}</span><span class="tt-val">${escapeXml(maText)}</span><span class="tt-badge ${diffClass}">${escapeXml(diffText)}</span></div>`
    : '';

  const pointHead = state.trendBucket === 'day' ? longDate(point.label) : formatBucketLong(point.label);
  tt.innerHTML =
    `<div class="tt-head">${escapeXml(pointHead)}</div>`
    + `<div class="tt-row"><span class="tt-name">用量</span><span class="tt-val">${escapeXml(formatExactTokens(tokens))}</span></div>`
    + `<div class="tt-row"><span class="tt-name">费用</span><span class="tt-val">${escapeXml(formatCost(cost))}</span></div>`
    + maRow
    + `<div class="tt-row"><span class="tt-name">主力工具</span><span class="tt-val">${escapeXml(topClientLabel)}</span></div>`;
  positionTooltip(ev);
}

function renderAll(): void {
  hideTooltip();
  updateHeaderStatus();

  for (const tabBtn of document.querySelectorAll('.dash-tab')) {
    if (tabBtn instanceof HTMLElement) {
      tabBtn.classList.toggle('active', tabBtn.dataset.tab === state.tab);
      tabBtn.setAttribute('aria-pressed', String(tabBtn.dataset.tab === state.tab));
    }
  }

  byId('overviewPane')?.classList.toggle('hidden', state.tab !== 'overview');
  byId('trendsPane')?.classList.toggle('hidden', state.tab !== 'trends');
  byId('clientsPane')?.classList.toggle('hidden', state.tab !== 'clients');
  byId('projectsPane')?.classList.toggle('hidden', state.tab !== 'projects');
  byId('fingerprintPane')?.classList.toggle('hidden', state.tab !== 'fingerprint');
  byId('sessionsPane')?.classList.toggle('hidden', state.tab !== 'sessions');

  const emptyEl = byId('dashEmpty');
  if (emptyEl) {
    const showEmpty = !hasAnyUsageData() && state.tab !== 'sessions' && state.tab !== 'fingerprint' && !state.refreshing && !state.snapshot.loading;
    emptyEl.hidden = !showEmpty;
  }

  fpCtrl?.setViewActive?.(state.tab === 'fingerprint');
  wqDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);
  cageDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);

  if (state.tab === 'overview') renderOverview();
  else if (state.tab === 'trends') renderTrends();
  else if (state.tab === 'clients') renderClients();
  else if (state.tab === 'projects') renderProjects();
  else if (state.tab === 'fingerprint') {
    if (fpCtrl) fpCtrl.render(state.snapshot);
    else {
      void ensureFpCtrl().then((ctrl) => {
        ctrl.setViewActive?.(state.tab === 'fingerprint');
        if (state.tab === 'fingerprint') ctrl.render(state.snapshot);
      });
    }
  }
  else renderSessions();
}

async function loadSessions(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    state.sessions = await ipc.getActivitySessions(50);
    sessionStepLimit = 60;
    if (state.tab === 'sessions') renderSessions();
  } catch (err) {
    showToast(`读取远端任务操作记录失败：${formatIpcError(err)}`);
  }
}

async function triggerRefresh(force = true): Promise<void> {
  if (!isTauriRuntime()) {
    showToast('当前为静态预览模式，桌面运行时可触发全机扫描');
    return;
  }
  if (state.refreshing) return;
  state.refreshing = true;
  updateHeaderStatus();
  try {
    const [usageRes, limitsRes] = await Promise.allSettled([
      ipc.refreshMonitorUsage(force),
      ipc.refreshLimits(null),
    ]);
    if (usageRes.status === 'fulfilled') {
      state.snapshot = usageRes.value;
    }
    if (limitsRes.status === 'fulfilled') {
      state.snapshot = { ...state.snapshot, limits: limitsRes.value };
    }
    if (usageRes.status === 'rejected' && limitsRes.status === 'rejected') {
      showToast(`刷新失败：${formatIpcError(usageRes.reason)}`);
    } else {
      showToast('已更新本机 AI 用量与套餐额度');
    }
  } finally {
    state.refreshing = false;
    renderAll();
  }
}

async function applyCurrency(nextCurrency: CurrencyCode): Promise<void> {
  if (state.snapshot.currency === nextCurrency) return;
  state.snapshot = { ...state.snapshot, currency: nextCurrency };
  renderAll();
  if (!isTauriRuntime()) return;
  try {
    await ipc.updateMonitorConfig({ currency: nextCurrency });
  } catch (err) {
    showToast(`切换币种失败：${formatIpcError(err)}`);
  }
}

function resolveExportPeriod(): UsagePeriodKey {
  if (state.tab === 'overview') return state.overviewPeriod;
  if (state.tab === 'trends') {
    if (state.range === '7') return 'last7d';
    if (state.range === '30') return 'last30d';
    return 'all';
  }
  if (state.tab === 'projects') return state.projectsPeriod;
  return state.clientsPeriod;
}

async function handleExport(format: ExportFormat): Promise<void> {
  state.exportMenuOpen = false;
  const menu = byId('exportMenu');
  if (menu) menu.hidden = true;
  byId('exportMenuBtn')?.setAttribute('aria-expanded', 'false');

  if (!isTauriRuntime()) {
    showToast('导出账单需在桌面运行时调用系统保存对话框');
    return;
  }
  try {
    const period = resolveExportPeriod();
    const res = await ipc.exportUsageReport(format, period);
    if (res.saved_path) {
      showToast(`已导出 ${getUsagePeriodLabel(period)} ${format.toUpperCase()}（${res.bytes} 字节）：${res.saved_path}`);
    }
  } catch (err) {
    showToast(`导出失败：${formatIpcError(err)}`);
  }
}

async function runRecoveryAction(kind: RecoveryActionKind, btn?: HTMLElement): Promise<void> {
  if (!isTauriRuntime()) {
    showToast('当前为静态预览模式，桌面运行时可执行一键修复');
    return;
  }
  if (btn instanceof HTMLButtonElement) btn.disabled = true;
  try {
    switch (kind) {
      case 'clear_scan_cache': {
        state.snapshot = await ipc.clearTokscaleCache();
        dismissedFallbackNote = '';
        showToast('已清理扫描缓存并重新完成扫描');
        renderAll();
        break;
      }
      case 'fast_scan_30d': {
        state.snapshot = await ipc.setMonitorFastScanMode(true);
        dismissedFallbackNote = '';
        showToast('已开启极速近 30 天扫描并完成同步');
        renderAll();
        break;
      }
      case 'retry_scan':
      case 'retry_request': {
        await triggerRefresh(true);
        break;
      }
      case 'retry_limit': {
        const limits = await ipc.refreshLimits(null);
        state.snapshot = { ...state.snapshot, limits };
        showToast('已重测套餐额度');
        renderAll();
        break;
      }
      default: {
        showToast('请在主面板「设置」中完成对应配置与自诊');
        break;
      }
    }
  } catch (err) {
    showToast(`执行修复失败：${formatIpcError(err)}`);
  } finally {
    if (btn instanceof HTMLButtonElement) btn.disabled = false;
  }
}

function disposeAllDashboard(): void {
  spotlightCleanup?.();
  chartHoverCleanup?.();
  disposeSessionHoldButtons();
  for (const dispose of uiMomentDisposers) {
    try { dispose(); } catch {}
  }
  uiMomentDisposers = [];
  fpCtrl?.dispose?.();
  wqDashCtrl?.dispose();
  wqDashCtrl = null;
  cageDashCtrl?.dispose();
  cageDashCtrl = null;
}

function runBtnTask(btn: HTMLElement | null, failPrefix: string, task: () => Promise<void>): void {
  if (btn instanceof HTMLButtonElement) btn.disabled = true;
  void task()
    .catch((err) => showToast(`${failPrefix}：${formatIpcError(err)}`))
    .finally(() => {
      if (btn instanceof HTMLButtonElement) btn.disabled = false;
    });
}

function bindEvents(): void {
  const errorBar = byId('dashErrorBar') ?? byId('dashWarningBanner');
  errorBar?.addEventListener('click', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    if (target.closest('[data-dismiss-fallback]')) {
      dismissedFallbackNote = state.snapshot.scan_fallback_note?.trim() ?? '';
      updateHeaderStatus();
      return;
    }
    const actionBtn = target.closest<HTMLElement>('[data-recover-action]');
    const kind = actionBtn?.dataset.recoverAction as RecoveryActionKind | undefined;
    if (kind) void runRecoveryAction(kind, actionBtn ?? undefined);
  });

  byId('dashLimitsGrid')?.addEventListener('click', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    const enableBtn = target.closest<HTMLElement>('#btn-dash-enable-cred-scan');
    if (enableBtn) {
      runBtnTask(enableBtn, '开启失败', async () => {
        await ipc.updateMonitorConfig({ allow_third_party_cred_scan: true });
        allowThirdPartyCredScan = true;
        state.snapshot = { ...state.snapshot, limits: await ipc.refreshLimits(null) };
        showToast('已授权并完成本机 AI 客户端额度刷新');
        renderAll();
      });
      return;
    }
    const retryBtn = target.closest<HTMLElement>('[data-limit-retry]');
    if (retryBtn?.dataset.limitRetry) {
      const pid = retryBtn.dataset.limitRetry;
      runBtnTask(retryBtn, '重测失败', async () => {
        state.snapshot = { ...state.snapshot, limits: await ipc.refreshLimits(pid) };
        showToast('已重测该套餐额度');
        renderAll();
      });
      return;
    }
    const muteBtn = target.closest<HTMLElement>('[data-limit-mute]');
    if (muteBtn?.dataset.limitMute) {
      const pid = muteBtn.dataset.limitMute;
      runBtnTask(muteBtn, '操作失败', async () => {
        state.snapshot = await ipc.muteLimitProvider(pid, true);
        showToast('已暂不提醒该渠道额度超时');
        renderAll();
      });
    }
  });

  for (const btn of document.querySelectorAll('.dash-tab')) {
    btn.addEventListener('click', () => {
      if (!(btn instanceof HTMLElement)) return;
      const tab = btn.dataset.tab;
      if (!isDashboardTab(tab) || state.tab === tab) return;
      state.tab = tab;
      renderAll();
      document.querySelector('.dash-pane:not(.hidden)')?.scrollTo({ top: 0 });
      if (tab === 'sessions') {
        void loadSessions();
        void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh());
        bridgeFpPending = false;
      }
    });
  }

  byId('currencyToggle')?.addEventListener('click', (ev) => {
    const target = (ev.target as HTMLElement | null)?.closest<HTMLElement>('[data-currency]');
    const next = target?.dataset.currency;
    if (next === 'CNY' || next === 'USD') void applyCurrency(next);
  });

  const exportBtn = byId('exportMenuBtn');
  const exportMenu = byId('exportMenu');
  exportBtn?.addEventListener('click', (ev) => {
    ev.stopPropagation();
    state.exportMenuOpen = !state.exportMenuOpen;
    if (exportMenu) {
      exportMenu.hidden = !state.exportMenuOpen;
      if (state.exportMenuOpen) {
        let note = exportMenu.querySelector('.dash-export-period');
        if (!note) {
          note = document.createElement('span');
          note.className = 'dash-export-period';
          exportMenu.prepend(note);
        }
        const period = resolveExportPeriod();
        note.textContent = state.tab === 'trends' && period === 'all' && state.range !== 'all'
          ? '此区间仅供看图，以下导出全部记录'
          : '导出范围 · ' + getUsagePeriodLabel(period);
        const skin = byId('dashSkinMenu');
        if (skin) skin.hidden = true;
        byId('dashSkinBtn')?.setAttribute('aria-expanded', 'false');
      }
    }
    exportBtn.setAttribute('aria-expanded', String(state.exportMenuOpen));
  });

  const skinBtn = byId('dashSkinBtn');
  const skinMenu = byId('dashSkinMenu');
  skinBtn?.addEventListener('click', (ev) => {
    ev.stopPropagation();
    if (!skinMenu) return;
    const willOpen = skinMenu.hidden;
    if (exportMenu) exportMenu.hidden = true;
    exportBtn?.setAttribute('aria-expanded', 'false');
    state.exportMenuOpen = false;
    skinMenu.hidden = !willOpen;
    skinBtn.setAttribute('aria-expanded', String(willOpen));
  });

  exportMenu?.addEventListener('click', (ev) => {
    const target = ev.target instanceof Element ? ev.target.closest('[data-export-format]') : null;
    if (!(target instanceof HTMLElement)) return;
    const fmt = target.dataset.exportFormat;
    if (isExportFormat(fmt)) void handleExport(fmt);
  });

  document.addEventListener('click', () => {
    if (state.exportMenuOpen) {
      state.exportMenuOpen = false;
      if (exportMenu) exportMenu.hidden = true;
      exportBtn?.setAttribute('aria-expanded', 'false');
    }
    if (skinMenu && !skinMenu.hidden) {
      skinMenu.hidden = true;
      skinBtn?.setAttribute('aria-expanded', 'false');
    }
  });

  byId('refreshBtn')?.addEventListener('click', () => {
    void triggerRefresh(true);
  });
  byId('emptyScanBtn')?.addEventListener('click', () => {
    void triggerRefresh(true);
  });
  byId('emptyLimitsBtn')?.addEventListener('click', async () => {
    if (!isTauriRuntime()) return;
    state.refreshing = true;
    updateHeaderStatus();
    try {
      const limits = await ipc.refreshLimits(null);
      state.snapshot = { ...state.snapshot, limits };
      showToast('已刷新套餐额度');
    } catch (err) {
      showToast(`刷新额度失败：${formatIpcError(err)}`);
    } finally {
      state.refreshing = false;
      renderAll();
    }
  });

  const syncMaxUi = async () => {
    if (!isTauriRuntime()) return;
    try {
      const maxed = await tauriWin.isMaximized();
      byId('dashShell')?.classList.toggle('is-maximized', maxed);
      const mb = byId('maxBtn');
      if (mb) {
        mb.innerHTML = maxed
          ? '<svg class="lg-icon" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="6" y="8" width="10" height="10" rx="1.5"/><path d="M9 8V6.5A1.5 1.5 0 0 1 10.5 5H17.5A1.5 1.5 0 0 1 19 6.5V13.5A1.5 1.5 0 0 1 17.5 15H16"/></svg>'
          : '<svg class="lg-icon" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5.5" y="5.5" width="13" height="13" rx="1.8"/></svg>';
        mb.title = maxed ? '还原窗口大小' : '最大化窗口';
      }
    } catch {}
  };
  const toggleDashboardMaximize = async () => {
    if (!isTauriRuntime()) return;
    try {
      if (await tauriWin.isMaximized()) await tauriWin.unmaximize();
      else await tauriWin.maximize();
      await syncMaxUi();
    } catch {}
  };
  byId('maxBtn')?.addEventListener('click', () => void toggleDashboardMaximize());
  document.querySelector('.dash-header')?.addEventListener('dblclick', (ev) => {
    if (ev.target instanceof Element && ev.target.closest('button, input, select, .dash-tabs, .dash-header-actions')) return;
    void toggleDashboardMaximize();
  });
  window.addEventListener('resize', () => void syncMaxUi());
  void syncMaxUi();

  byId('minBtn')?.addEventListener('click', async () => {
    if (!isTauriRuntime()) return;
    try {
      await tauriWin.minimize();
    } catch {
      await ipc.closeDashboardWindow();
    }
  });
  byId('closeBtn')?.addEventListener('click', () => {
    if (isTauriRuntime()) void ipc.closeDashboardWindow();
  });

  // Overview period switcher (drives KPI cards + TOP breakdown + heatmap meta)
  document.querySelector('[data-control="overviewPeriod"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const period = btn.dataset.period;
    if (!isUsagePeriod(period) || state.overviewPeriod === period) return;
    state.overviewPeriod = period;
    for (const item of document.querySelectorAll('[data-control="overviewPeriod"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const active = item.dataset.period === period;
        item.classList.toggle('active', active);
        item.setAttribute('aria-pressed', String(active));
      }
    }
    renderOverview();
  });

  // Overview heatmap metric toggle
  document.querySelector('[data-control="heatmapMetric"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const val = btn.dataset.val === 'tokens' ? 'tokens' : 'cost';
    if (state.heatmapMetric === val) return;
    state.heatmapMetric = val;
    for (const item of document.querySelectorAll('[data-control="heatmapMetric"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const active = item.dataset.val === val;
        item.classList.toggle('active', active);
        item.setAttribute('aria-pressed', String(active));
      }
    }
    renderOverview();
  });

  // Trends aggregation bucket (day / week / month)
  document.querySelector('[data-control="trendBucket"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const raw = btn.dataset.bucket;
    const next: TrendBucket = raw === 'week' ? 'week' : raw === 'month' ? 'month' : 'day';
    if (state.trendBucket === next) return;
    state.trendBucket = next;
    if (next === 'month' && (state.range === '7' || state.range === '14' || state.range === '30')) state.range = '365';
    else if (next === 'week' && state.range === '7') state.range = '90';
    renderTrends();
  });

  // Trends controls
  document.querySelector('[data-control="mode"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const rawMode = btn.dataset.mode;
    const mode: TrendMode = rawMode === 'kline' ? 'kline' : rawMode === 'area' ? 'area' : 'bars';
    if (state.trendMode === mode) return;
    state.trendMode = mode;
    for (const item of document.querySelectorAll('[data-control="mode"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.mode === mode;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderTrends();
  });

  document.querySelector('[data-control="metric"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const metric: ChartMetric = btn.dataset.metric === 'cost' ? 'cost' : 'tokens';
    if (state.trendMetric === metric) return;
    state.trendMetric = metric;
    for (const item of document.querySelectorAll('[data-control="metric"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.metric === metric;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderTrends();
  });

  document.querySelector('[data-control="stack"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const stackBy: StackByMode = btn.dataset.stack === 'model' ? 'model' : 'client';
    if (state.stackBy === stackBy) return;
    state.stackBy = stackBy;
    for (const item of document.querySelectorAll('[data-control="stack"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.stack === stackBy;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderTrends();
  });

  byId('rangeSelect')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.range-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const range = btn.dataset.range;
    if (!isTrendRange(range) || state.range === range) return;
    state.range = range;
    if ((state.trendBucket === 'month' && ['7', '14', '30'].includes(range))
        || (state.trendBucket === 'week' && range === '7')) {
      state.trendBucket = 'day';
    }
    renderTrends();
  });

  // Clients & Models controls
  let clientsSearchTimer = 0;
  byId('clientsSearchInput')?.addEventListener('input', (ev) => {
    if (ev.target instanceof HTMLInputElement) {
      const value = ev.target.value;
      window.clearTimeout(clientsSearchTimer);
      clientsSearchTimer = window.setTimeout(() => {
        state.clientsQuery = value;
        renderClients();
      }, 120);
    }
  });

  document.querySelector('[data-control="clientsPeriod"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const period = btn.dataset.period;
    if (!isUsagePeriod(period) || state.clientsPeriod === period) return;
    state.clientsPeriod = period;
    for (const item of document.querySelectorAll('[data-control="clientsPeriod"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.period === period;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderClients();
  });

  document.querySelector('[data-control="clientsSort"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const sort = btn.dataset.sort;
    if (!isClientSort(sort) || state.clientsSort === sort) return;
    state.clientsSort = sort;
    for (const item of document.querySelectorAll('[data-control="clientsSort"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.sort === sort;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderClients();
  });

  // Projects controls
  let projectsSearchTimer = 0;
  byId('projectsSearchInput')?.addEventListener('input', (ev) => {
    if (ev.target instanceof HTMLInputElement) {
      const value = ev.target.value;
      window.clearTimeout(projectsSearchTimer);
      projectsSearchTimer = window.setTimeout(() => {
        state.projectsQuery = value;
        renderProjects();
      }, 120);
    }
  });

  document.querySelector('[data-control="projectsPeriod"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const period = btn.dataset.period;
    if (!isUsagePeriod(period) || state.projectsPeriod === period) return;
    state.projectsPeriod = period;
    for (const item of document.querySelectorAll('[data-control="projectsPeriod"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.period === period;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderProjects();
  });

  document.querySelector('[data-control="projectsSort"]')?.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.seg-btn') : null;
    if (!(btn instanceof HTMLElement)) return;
    const sort = btn.dataset.sort;
    if (!isProjectSort(sort) || state.projectsSort === sort) return;
    state.projectsSort = sort;
    for (const item of document.querySelectorAll('[data-control="projectsSort"] .seg-btn')) {
      if (item instanceof HTMLElement) {
        const on = item.dataset.sort === sort;
        item.classList.toggle('active', on);
        item.setAttribute('aria-pressed', String(on));
      }
    }
    renderProjects();
  });

  byId('projectsList')?.addEventListener('click', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    if (target.closest('[data-projects-scan]')) {
      void triggerRefresh(true);
      return;
    }
    const toggle = target.closest('[data-project-toggle]');
    const card = target.closest('[data-project-key]');
    if (!toggle || !card) return;
    const key = card.getAttribute('data-project-key');
    if (!key) return;
    const nowOpen = !state.expandedProjects.has(key);
    if (nowOpen) state.expandedProjects.add(key);
    else state.expandedProjects.delete(key);
    if (card instanceof HTMLElement) {
      card.classList.toggle('is-open', nowOpen);
      toggle.setAttribute('aria-expanded', String(nowOpen));
      const caret = card.querySelector('.dash-proj-caret');
      if (caret) caret.textContent = nowOpen ? '收起明细 ▴' : '查看明细 ▾';
      const existing = card.querySelector('.dash-proj-detail');
      if (nowOpen) {
        if (!existing) {
          const project = (state.snapshot.periods[state.projectsPeriod].projects ?? []).find((p) => p.key === key);
          if (project) {
            const wrapper = document.createElement('div');
            wrapper.innerHTML = renderProjectDetail(project);
            const detail = wrapper.firstElementChild;
            if (detail instanceof HTMLElement) {
              card.appendChild(detail);
              applyBarScales(detail);
            }
          }
        }
      } else if (existing) {
        existing.remove();
      }
    }
  });

  // Sessions controls
  byId('fpGotoBridgeBtn')?.addEventListener('click', () => {
    state.tab = 'sessions';
    renderAll();
    void loadSessions();
    void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh());
    bridgeFpPending = false;
  });
  byId('refreshSessionsBtn')?.addEventListener('click', () => {
    void loadSessions();
    void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh());
    bridgeFpPending = false;
  });
  byId('sessionsList')?.addEventListener('click', (ev) => {
    const item = ev.target instanceof Element ? ev.target.closest('[data-session-id]') : null;
    if (!(item instanceof HTMLElement)) return;
    const nextId = item.dataset.sessionId ?? null;
    if (nextId !== state.selectedSessionId) sessionStepLimit = 60;
    state.selectedSessionId = nextId;
    renderSessions();
  });

  let resizeTimer = 0;
  window.addEventListener('resize', () => {
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => {
      if (state.tab === 'overview') renderOverview();
      else if (state.tab === 'trends') renderTrends();
    }, 120);
  });
}

async function boot(): Promise<void> {
  installBrandGuard({ brandSelector: '.dash-title', expectedTokens: ['智枢', '试验版'] });
  const overviewPane = byId('overviewPane');
  if (overviewPane && !byId('dashWebQuotaHost')) {
    const wqHost = document.createElement('div');
    wqHost.id = 'dashWebQuotaHost';
    overviewPane.appendChild(wqHost);
    wqDashCtrl = createDashboardWebQuotaSection(wqHost, { showToast });
  }
  if (overviewPane && !byId('dashCageHost')) {
    const cageHost = document.createElement('div');
    cageHost.id = 'dashCageHost';
    cageHost.hidden = true;
    overviewPane.appendChild(cageHost);
    cageDashCtrl = createDashboardCageSection(cageHost);
  }
  bindEvents();
  uiMomentDisposers = [
    attachSlidingIndicator(document.querySelector<HTMLElement>('.dash-tabs'), '.dash-tab', 'active'),
    ...Array.from(document.querySelectorAll<HTMLElement>('.seg')).map((seg) =>
      attachSlidingIndicator(seg, '.seg-btn', 'active'),
    ),
  ];
  const bindDashGroupKeyNav = (host: Element | null, selector: string): void => {
    host?.addEventListener('keydown', (ev) => {
      if (!(ev instanceof KeyboardEvent)) return;
      const target = ev.target instanceof HTMLButtonElement ? ev.target : null;
      if (!target) return;
      const items = Array.from(host.querySelectorAll<HTMLButtonElement>(selector)).filter((b) => !b.hidden && !b.disabled);
      const idx = items.indexOf(target);
      if (idx < 0 || items.length === 0) return;
      const n = items.length;
      const nextIdx =
        ev.key === 'Home'
          ? 0
          : ev.key === 'End'
            ? n - 1
            : ev.key === 'ArrowLeft'
              ? (idx + n - 1) % n
              : ev.key === 'ArrowRight'
                ? (idx + 1) % n
                : -1;
      if (nextIdx < 0) return;
      ev.preventDefault();
      items[nextIdx].focus();
      items[nextIdx].click();
    });
  };
  bindDashGroupKeyNav(document.querySelector('.dash-tabs'), '.dash-tab');
  bindDashGroupKeyNav(byId('rangeSelect'), '.range-btn');
  for (const seg of document.querySelectorAll('.seg')) {
    bindDashGroupKeyNav(seg, '.seg-btn');
  }
  currentAppearance = {};
  applyAppearanceToDocument(DEFAULT_APPEARANCE_CONFIG, 'obsidian', document);
  renderDashSkinMenu();
  const disposeGlisse = initGlisseGlass(document);
  const disposePrism = installPrismPointerFx(document);

  if (!isTauriRuntime()) {
    renderAll();
    window.addEventListener('beforeunload', () => {
      disposeGlisse();
      disposePrism();
      disposeAllDashboard();
    }, { once: true });
    return;
  }

  try {
    const [appState, snapshot, sessions] = await Promise.all([
      ipc.getAppState(),
      ipc.getMonitorSnapshot(),
      ipc.getActivitySessions(50),
    ]);
    currentAppearance = appState.config.appearance ?? {};
    currentShowBall = appState.config.show_ball ?? true;
    allowThirdPartyCredScan = appState.config.monitor?.allow_third_party_cred_scan ?? true;
    dailyBudgetAmount = appState.config.daily_budget_amount ?? 0;
    dailyBudgetCurrency = appState.config.daily_budget_currency === 'USD' ? 'USD' : 'CNY';
    applyAppearanceToDocument(currentAppearance, appState.theme, document);
    void syncCustomBackground(currentAppearance.background_image_rev ?? null, ipc.getBackgroundImage, document);
    renderDashSkinMenu();
    syncWorkspaceMap(appState);
    state.snapshot = snapshot;
    state.sessions = sessions;
  } catch (err) {
    showToast(`初始化用量统计失败：${formatIpcError(err)}`);
  }

  renderAll();

  let dirtyDash = false;
  let dirtyDashSessions = false;
  let lastDashVisibleMs = Date.now();

  const unlisteners = await Promise.all([
    listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, (snapshot) => {
      const limitsSig = snapshot.limits
        .map((l) => `${l.id}:${l.status}:${l.updated_at_ms}:${l.windows.length}:${l.unavailable_reason ?? ''}:${l.error_message ?? ''}`)
        .join(',');
      const ds = snapshot.daily_spend;
      const sig = `${snapshot.last_scan_ms}|${snapshot.currency}|${snapshot.usd_to_cny}|${snapshot.periods.all.total_tokens}|${snapshot.periods.all.cost_usd}|${snapshot.periods.today?.total_tokens ?? 0}|${snapshot.periods.today?.cost_usd ?? 0}|${snapshot.loading}|${snapshot.last_error ?? ''}|${ds?.actual_cny ?? 0}|${ds?.estimated_cny ?? 0}|${limitsSig}`;
      state.snapshot = snapshot;
      if (document.hidden) {
        dirtyDash = true;
        return;
      }
      if (sig === lastMonitorSig) {
        return;
      }
      lastMonitorSig = sig;
      renderAll();
    }),
    listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (payload) => {
      currentAppearance = payload.appearance;
      applyAppearanceToDocument(payload.appearance, payload.theme, document);
      void syncCustomBackground(payload.appearance.background_image_rev ?? null, ipc.getBackgroundImage, document);
      if (!document.hidden) {
        renderDashSkinMenu();
        renderAll();
      } else {
        dirtyDash = true;
      }
    }),
    listenEvent<boolean>(TAURI_EVENTS.BALL_VISIBILITY, (visible) => {
      currentShowBall = Boolean(visible);
      if (!document.hidden) renderDashSkinMenu();
      else dirtyDash = true;
    }),
    listenEvent<DashboardTabPayload>(TAURI_EVENTS.DASHBOARD_TAB, (payload) => {
      if (isDashboardTab(payload.tab)) {
        state.tab = payload.tab;
        if (document.hidden) {
          dirtyDash = true;
          if (payload.tab === 'sessions') {
            dirtyDashSessions = true;
            bridgeFpPending = true;
          }
          if (payload.tab === 'fingerprint' && payload.model_hint) {
            void ensureFpCtrl().then((ctrl) => ctrl.ensureLoaded().then(() => ctrl.prefillModel(payload.model_hint ?? '')));
          }
          return;
        }
        renderAll();
        document.querySelector('.dash-pane:not(.hidden)')?.scrollTo({ top: 0 });
        if (payload.tab === 'sessions') {
          void loadSessions();
          void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh());
          bridgeFpPending = false;
        }
        if (payload.tab === 'fingerprint' && payload.model_hint) {
          void ensureFpCtrl().then((ctrl) => ctrl.ensureLoaded().then(() => ctrl.prefillModel(payload.model_hint ?? '')));
        }
      }
    }),
    listenEvent(TAURI_EVENTS.ACTIVITY_EVENT, () => {
      if (state.tab === 'sessions') {
        if (document.hidden) dirtyDashSessions = true;
        else {
          window.clearTimeout(sessionReloadTimer);
          sessionReloadTimer = window.setTimeout(() => {
            void loadSessions();
          }, 800);
        }
      }
    }),
    listenEvent(TAURI_EVENTS.BRIDGE_FINGERPRINT_UPDATED, () => {
      if (state.tab === 'sessions' && !document.hidden) {
        void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh());
        bridgeFpPending = false;
      } else {
        bridgeFpPending = true;
      }
    }),
    listenEvent<string>(TAURI_EVENTS.WORKSPACE_CHANGED, () => {
      if (document.hidden) {
        dirtyDash = true;
        dirtyDashSessions = true;
        return;
      }
      void ipc.getAppState().then((appState) => {
        syncWorkspaceMap(appState);
        if (state.tab === 'sessions') renderSessions();
      }).catch(() => {});
    }),
  ]);

  let lastDashDay = localTodayKey();
  const dayTickTimer = window.setInterval(() => {
    if (document.hidden) return;
    const nowKey = localTodayKey();
    if (nowKey !== lastDashDay) {
      lastDashDay = nowKey;
      void triggerRefresh(false);
    }
  }, 60_000);
  const onVisibilityChange = () => {
    if (document.hidden) {
      fpCtrl?.setViewActive?.(false);
      wqDashCtrl?.setActive(false);
      cageDashCtrl?.setActive(false);
      return;
    }
    if (document.visibilityState === 'visible') {
      fpCtrl?.setViewActive?.(state.tab === 'fingerprint');
      wqDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);
      cageDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);
      if (dirtyDash) {
        dirtyDash = false;
        renderDashSkinMenu();
        renderAll();
      }
      if (dirtyDashSessions) {
        dirtyDashSessions = false;
        if (state.tab === 'sessions') void loadSessions();
      }
      if (bridgeFpPending && state.tab === 'sessions') {
        bridgeFpPending = false;
        void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh());
      }
      const nowKey = localTodayKey();
      const nowMs = Date.now();
      if (nowKey !== lastDashDay || nowMs - lastDashVisibleMs >= 180_000) {
        lastDashDay = nowKey;
        lastDashVisibleMs = nowMs;
        void triggerRefresh(false);
      }
    }
  };
  document.addEventListener('visibilitychange', onVisibilityChange);
  const onError = (ev: ErrorEvent) => {
    console.error('[LingoHub dashboard error]', ev.message);
  };
  const onUnhandledRejection = (ev: PromiseRejectionEvent) => {
    console.error('[LingoHub dashboard rejection]', ev.reason);
  };
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onUnhandledRejection);

  window.addEventListener(
    'beforeunload',
    () => {
      for (const unlisten of unlisteners) {
        try {
          unlisten();
        } catch {}
      }
      window.clearInterval(dayTickTimer);
      window.clearTimeout(sessionReloadTimer);
      window.clearTimeout(toastTimer);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('error', onError);
      window.removeEventListener('unhandledrejection', onUnhandledRejection);
      disposeAllDashboard();
      disposeGlisse();
      disposePrism();
    },
    { once: true },
  );
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  void boot();
}
