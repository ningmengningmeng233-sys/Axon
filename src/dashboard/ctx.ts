import {
  ACTIVITY_STATUS_LABELS,
  basenameOfPath,
  byId,
  closestEl,
  domBtn,
  domEl,
  evOn,
  formatCompactTokens,
  formatReadableMoneyFromUsd,
  getUsagePeriodLabel,
  localTodayKey,
  setAttr,
  togglePressed,
} from '../shared/format.ts';
import { decodeWorkspaceSlug, isUnassignedWorkspace, longDateZh, shortDateMd } from '../shared/analytics.ts';
import { renderIcon } from '../shared/icons.ts';
import {
  createEmptyMonitorSnapshot,
  formatIpcError,
  ipc,
  isTauriRuntime,
  tauriWin,
  type ActivitySessionGroup,
  type AppearanceConfig,
  type AppStateSnapshot,
  type CurrencyCode,
  type DashboardTab,
  type ExportFormat,
  type MonitorSnapshot,
  type UsagePeriodKey,
} from '../shared/ipc.ts';
import {
  applyAppearanceToDocument,
  resolveThemePreset,
  THEME_PRESETS,
  type ThemePreset,
} from '../shared/themes.ts';
import {
  buildPatchedDailyEntries,
  type AreaTrendChartModel,
  type CandleChartModel,
  type ChartMetric,
  type DailyBarsChartModel,
  type DailyChartEntry,
  type StackByMode,
} from './charts.ts';

export type TrendRange = '7' | '14' | '30' | '90' | '365' | 'all';
export type TrendMode = 'bars' | 'kline' | 'area';
export type TrendBucket = 'day' | 'week' | 'month';
export type ClientSortKey = 'tokens' | 'cost' | 'speed' | 'calls';
export type ProjectSortKey = 'tokens' | 'cost' | 'sessions';

export const PERIOD_LABELS: Readonly<Record<UsagePeriodKey, string>> = {
  today: '今日',
  week: '本周',
  last7d: '近7天',
  month: '本月',
  last30d: '近30天',
  all: '累计',
};

export const RANGE_OPTIONS: ReadonlyArray<{ key: TrendRange; label: string }> = [
  { key: '7', label: '7天' },
  { key: '14', label: '14天' },
  { key: '30', label: '30天' },
  { key: '90', label: '90天' },
  { key: '365', label: '1年' },
  { key: 'all', label: '全部' },
];

export const STATUS_TEXT = ACTIVITY_STATUS_LABELS;

export const SOURCE_TEXT: Readonly<Record<string, string>> = {
  tokscale: '本地扫描',
  local_runtime: '本地模型',
  axon: '智枢连接',
  imported: '导入历史',
};

export interface DashState {
  tab: DashboardTab;
  rg: TrendRange;
  md: TrendMode;
  mt: ChartMetric;
  sb: StackByMode;
  hm: ChartMetric;
  op: UsagePeriodKey;
  bk: TrendBucket;
  cp: UsagePeriodKey;
  cq: string;
  cs: ClientSortKey;
  pp: UsagePeriodKey;
  pq: string;
  ps: ProjectSortKey;
  ex: Set<string>;
  ss: string | null;
  sn: MonitorSnapshot;
  se: ActivitySessionGroup[];
  wm: Map<string, { name: string; path: string }>;
  rf: boolean;
  eo: boolean;
  cm: DailyBarsChartModel | CandleChartModel | AreaTrendChartModel | null;
  ck: 'bars' | 'candle' | 'area';
  te: DailyChartEntry[];
  dm: Map<string, { tokens: number; cost: number }>;
}

export const state: DashState = {
  tab: 'overview',
  rg: '30',
  md: 'bars',
  mt: 'tokens',
  sb: 'client',
  hm: 'cost',
  op: 'last30d',
  bk: 'day',
  cp: 'last30d',
  cq: '',
  cs: 'tokens',
  pp: 'last30d',
  pq: '',
  ps: 'tokens',
  ex: new Set<string>(),
  ss: null,
  sn: createEmptyMonitorSnapshot('CNY'),
  se: [],
  wm: new Map(),
  rf: false,
  eo: false,
  cm: null,
  ck: 'bars',
  te: [],
  dm: new Map(),
};

export const dashPrefs = {
  cs: false,
  ba: 0,
  bc: 'CNY' as 'CNY' | 'USD',
  dn: '',
  sl: 60,
  ap: {} as Partial<AppearanceConfig>,
  sb: true,
};

export const hooks = {
  renderAll: () => {},
  triggerRefresh: async (_force = true): Promise<void> => {},
  loadSessions: async (): Promise<void> => {},
  updateHeader: () => {},
  openSessions: () => {},
};

export function isDashboardTab(value: string | undefined): value is DashboardTab {
  return (
    value === 'overview'
    || value === 'trends'
    || value === 'clients'
    || value === 'projects'
    || value === 'fingerprint'
    || value === 'sessions'
    || value === 'rules'
  );
}

/** 判定空用量占位层是否显示：rules / sessions / fingerprint 页签在无任何统计数据时也必须可正常打开。 */
export function shouldShowDashboardEmpty(
  tab: DashboardTab,
  hasUsageData: boolean,
  refreshing: boolean,
  loading: boolean,
): boolean {
  return !hasUsageData && tab !== 'sessions' && tab !== 'fingerprint' && tab !== 'rules' && !refreshing && !loading;
}

export function isTrendRange(value: string | undefined): value is TrendRange {
  return RANGE_OPTIONS.some((item) => item.key === value);
}

export function isUsagePeriod(value: string | undefined): value is UsagePeriodKey {
  return (
    value === 'today'
    || value === 'week'
    || value === 'last7d'
    || value === 'month'
    || value === 'last30d'
    || value === 'all'
  );
}

export function isClientSort(value: string | undefined): value is ClientSortKey {
  return value === 'tokens' || value === 'cost' || value === 'speed' || value === 'calls';
}

export function isProjectSort(value: string | undefined): value is ProjectSortKey {
  return value === 'tokens' || value === 'cost' || value === 'sessions';
}

export function isExportFormat(value: string | undefined): value is ExportFormat {
  return value === 'csv' || value === 'json' || value === 'html';
}

let toastTimer = 0;
let cachedDailySnap: MonitorSnapshot | null = null;
let cachedDailyKey = '';
let cachedDailyEntries: DailyChartEntry[] = [];

export function clearToastTimer(): void {
  window.clearTimeout(toastTimer);
}

export function showToast(message: string): void {
  const el = byId('dashToast');
  if (!el) return;
  el.textContent = message;
  el.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    el.hidden = true;
  }, 3600);
}

export function formatCost(usd: number): string {
  return formatReadableMoneyFromUsd(usd, state.sn.currency, state.sn.usd_to_cny);
}

export function formatMetricVal(value: number, metric: ChartMetric): string {
  if (metric === 'cost') return formatCost(value);
  return formatCompactTokens(value);
}

export function formatBucketShort(key: string): string {
  const month = /^(\d{4})-(\d{2})$/.exec(key);
  if (month) return `${Number(month[2])}月`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(key)) return `${shortDateMd(key)}周`;
  return key;
}

export function formatBucketLong(key: string): string {
  const month = /^(\d{4})-(\d{2})$/.exec(key);
  if (month) return `${month[1]}年${Number(month[2])}月`;
  if (/^\d{4}-\d{2}-\d{2}$/.test(key)) return `${longDateZh(key)} 起当周`;
  return key;
}

export function buildDailyEntries(): DailyChartEntry[] {
  const todayKey = localTodayKey();
  if (cachedDailySnap === state.sn && cachedDailyKey === todayKey) {
    return cachedDailyEntries;
  }
  const entries = buildPatchedDailyEntries(state.sn, todayKey);
  cachedDailySnap = state.sn;
  cachedDailyKey = todayKey;
  cachedDailyEntries = entries;
  return entries;
}

export function hasAnyUsageData(): boolean {
  const snap = state.sn;
  return (
    snap.daily_history.length > 0
    || snap.periods.all.total_tokens > 0
    || snap.periods.all.clients.length > 0
  );
}

export function applyBarScales(root: HTMLElement): void {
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

export function bindSeg(control: string, onClick: (btn: HTMLElement) => string | undefined, attr?: string): void {
  const host = document.querySelector(`[data-control="${control}"]`);
  evOn(host, 'click', (ev) => {
    const btn = closestEl(ev, '.seg-btn');
    if (!(btn instanceof HTMLElement)) return;
    const val = onClick(btn);
    if (val !== undefined && attr && host) togglePressed(host, '.seg-btn', (item) => item.dataset[attr] === val);
  });
}

export function syncWorkspaceMap(appState: AppStateSnapshot): void {
  const map = new Map<string, { name: string; path: string }>();
  if (appState.active_workspace_id && appState.config.active_workspace) {
    const path = appState.config.active_workspace;
    map.set(appState.active_workspace_id, { name: basenameOfPath(path) || path, path });
  }
  for (const ws of appState.config.recent_workspaces) {
    if (!ws.workspace_id || !ws.path || map.has(ws.workspace_id)) continue;
    map.set(ws.workspace_id, { name: basenameOfPath(ws.path) || ws.path, path: ws.path });
  }
  state.wm = map;
}

export function resolveWorkspaceDisplay(workspaceId: string): { name: string; fullPath: string } {
  if (isUnassignedWorkspace(workspaceId)) {
    return { name: '未归类文件夹', fullPath: '未归类文件夹' };
  }
  const hit = state.wm.get(workspaceId);
  if (hit) return { name: decodeWorkspaceSlug(hit.name), fullPath: hit.path };
  if (/^[a-z]-(?:users|home|var|opt|mnt)-|[\\/]/i.test(workspaceId)) {
    return { name: decodeWorkspaceSlug(workspaceId), fullPath: workspaceId };
  }
  const shortId = workspaceId.slice(0, 6);
  return { name: shortId ? `文件夹 #${shortId}` : '未知文件夹', fullPath: workspaceId };
}

export function runBtnTask(btn: HTMLElement | null, failPrefix: string, task: () => Promise<void>): void {
  if (btn instanceof HTMLButtonElement) btn.disabled = true;
  void task()
    .catch((err) => showToast(`${failPrefix}：${formatIpcError(err)}`))
    .finally(() => {
      if (btn instanceof HTMLButtonElement) btn.disabled = false;
    });
}

export function renderDashSkinMenu(): void {
  const menu = byId('dashSkinMenu');
  if (!menu) return;
  const activeId = resolveThemePreset(dashPrefs.ap.theme_preset, 'dark').id;
  menu.replaceChildren();

  for (const preset of THEME_PRESETS) {
    const swatch = domEl('span', 'dash-skin-swatch');
    swatch.style.background = preset.surface.floor;
    const dot = domEl('span', 'dash-skin-dot');
    dot.style.background = preset.colors.accent;
    dot.style.boxShadow = `0 0 7px ${preset.colors.accent}`;
    swatch.append(dot);

    const text = domEl('span', 'dash-skin-text');
    text.append(
      domEl('span', 'dash-skin-name', preset.label),
      domEl('span', 'dash-skin-tagline', `${preset.tagline} · ${preset.surfaceStyle === 'optical' ? '光学' : '玻璃'}`),
    );

    const check = domEl('span', 'dash-skin-check');
    check.replaceChildren(renderIcon('check', { size: 14 }));

    const btn = domBtn(`dash-skin-option${preset.id === activeId ? ' active' : ''}`, undefined, (ev) => {
      ev.stopPropagation();
      void applySkinPreset(preset);
    });
    btn.dataset.presetId = preset.id;
    btn.append(swatch, text, check);
    menu.appendChild(btn);
  }

  menu.appendChild(domEl('div', 'dash-skin-divider'));

  const ballBtn = domBtn(`dash-skin-ball-toggle${dashPrefs.sb ? ' is-on' : ''}`, undefined, (ev) => {
    ev.stopPropagation();
    void toggleBallVisibilityFromDash();
  });
  ballBtn.append(
    domEl('span', undefined, '桌面悬浮球'),
    domEl('span', 'dash-skin-ball-state', dashPrefs.sb ? '已开启' : '已隐藏'),
  );
  menu.appendChild(ballBtn);
}

async function toggleBallVisibilityFromDash(): Promise<void> {
  const next = !dashPrefs.sb;
  dashPrefs.sb = next;
  renderDashSkinMenu();
  if (!isTauriRuntime()) return;
  try {
    await ipc.saveSettings({ show_ball: next });
    showToast(next ? '已显示桌面悬浮球（自动匹配当前皮肤风格）' : '已隐藏桌面悬浮球，可随时在「皮肤 ▾」或托盘重新打开');
  } catch (err) {
    dashPrefs.sb = !next;
    renderDashSkinMenu();
    showToast(`切换悬浮球失败：${formatIpcError(err)}`);
  }
}

async function applySkinPreset(preset: ThemePreset): Promise<void> {
  dashPrefs.ap = {
    ...dashPrefs.ap,
    theme_preset: preset.id,
    glass_opacity: preset.defaultOpacity,
    glass_blur: preset.defaultBlur,
    accent_color: null,
  };
  applyAppearanceToDocument(dashPrefs.ap, preset.baseTheme, document);
  renderDashSkinMenu();
  hooks.renderAll();

  const menu = byId('dashSkinMenu');
  const btn = byId('dashSkinBtn');
  if (menu) menu.hidden = true;
  setAttr(btn, 'aria-expanded', 'false');

  if (!isTauriRuntime()) return;
  try {
    const snap = await ipc.updateAppearance(dashPrefs.ap);
    dashPrefs.ap = snap.config.appearance ?? dashPrefs.ap;
    applyAppearanceToDocument(dashPrefs.ap, snap.theme, document);
    renderDashSkinMenu();
    showToast(`已切换到「${preset.label}」皮肤`);
  } catch (err) {
    showToast(`切换皮肤失败：${formatIpcError(err)}`);
  }
}

export async function applyCurrency(nextCurrency: CurrencyCode): Promise<void> {
  if (state.sn.currency === nextCurrency) return;
  state.sn = { ...state.sn, currency: nextCurrency };
  hooks.renderAll();
  if (!isTauriRuntime()) return;
  try {
    await ipc.updateMonitorConfig({ currency: nextCurrency });
  } catch (err) {
    showToast(`切换币种失败：${formatIpcError(err)}`);
  }
}

export function resolveExportPeriod(): UsagePeriodKey {
  if (state.tab === 'overview') return state.op;
  if (state.tab === 'trends') {
    if (state.rg === '7') return 'last7d';
    if (state.rg === '30') return 'last30d';
    return 'all';
  }
  if (state.tab === 'projects') return state.pp;
  return state.cp;
}

export async function handleExport(format: ExportFormat): Promise<void> {
  state.eo = false;
  const menu = byId('exportMenu');
  if (menu) menu.hidden = true;
  setAttr(byId('exportMenuBtn'), 'aria-expanded', 'false');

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

export function bindWindowChrome(): void {
  const syncMaxUi = async () => {
    if (!isTauriRuntime()) return;
    try {
      const maxed = await tauriWin.isMaximized();
      byId('dashShell')?.classList.toggle('is-maximized', maxed);
      const mb = byId('maxBtn');
      if (mb) {
        mb.innerHTML = maxed
          ? '<svg class="lg-icon" viewBox="0 0 24 24" width="13" height="13" aria-hidden="true"><rect x="6" y="8" width="10" height="10" rx="1.5"/><path d="M9 8V6.5A1.5 1.5 0 0 1 10.5 5H17.5A1.5 1.5 0 0 1 19 6.5V13.5A1.5 1.5 0 0 1 17.5 15H16"/></svg>'
          : '<svg class="lg-icon" viewBox="0 0 24 24" width="13" height="13" aria-hidden="true"><rect x="5.5" y="5.5" width="13" height="13" rx="1.8"/></svg>';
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
  evOn(byId('maxBtn'), 'click', () => void toggleDashboardMaximize());
  document.querySelector('.dash-header')?.addEventListener('dblclick', (ev) => {
    if (ev.target instanceof Element && ev.target.closest('button, input, select, .dash-tabs, .dash-header-actions')) return;
    void toggleDashboardMaximize();
  });
  evOn(window, 'resize', () => void syncMaxUi());
  void syncMaxUi();

  evOn(byId('minBtn'), 'click', async () => {
    if (!isTauriRuntime()) return;
    try { await tauriWin.minimize(); } catch { await ipc.closeDashboardWindow(); }
  });
  evOn(byId('closeBtn'), 'click', () => {
    if (isTauriRuntime()) void ipc.closeDashboardWindow();
  });
}
