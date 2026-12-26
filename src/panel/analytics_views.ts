//! Deep Token-Monitor-inspired views inside the main panel:
//! 1. Home 45-day glowing Bezier spline area chart with pointer scrubbing
//! 2. In-panel "趋势" view (Area + MA7 + Crosshair / Stacked-Client Bars + readable comparisons + 2-row Peak Top 5)
//! 3. In-panel "软件" (Tools), "项目" (Projects with multi-client gradient bar), and "模型" (Models) views

import type {
  CurrencyCode,
  ModelUsageItem,
  MonitorSnapshot,
  UsagePeriodKey,
} from '../shared/ipc.ts';
import {
  domBtn,
  domEl as mk,
  evOn,
  formatCompactTokens,
  formatExactTokens,
  formatReadableMoneyFromUsd,
  getThemeChartPalette,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
  setAttr,
} from '../shared/format.ts';
import { bindDebouncedResize, mkSvg, resolveSliderNavIndex } from '../shared/chart_core.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { renderHomeTrendLite } from './home_trend_lite.ts';

const sortUsage = <T extends { total_tokens: number; cost_usd: number }>(items: readonly T[], by: 'tokens' | 'cost'): T[] =>
  [...items].sort((a, b) => (by === 'cost' ? b.cost_usd - a.cost_usd || b.total_tokens - a.total_tokens : b.total_tokens - a.total_tokens || b.cost_usd - a.cost_usd));
import { attachSlidingIndicator, bindGroupKeyNav } from '../shared/ui_moments.ts';
import {
  buildRichTrendChartModel,
  computeCacheHitRate,
  computeComparisonMatrix,
  computeRangeWindowComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
  formatWorkspaceProjectName,
  localTodayKey,
  middleEllipsisModel,
  resolveDeepItemExpanded,
  resolveUsageViewState,
  shortDateMd,
  toggleDeepItemExpanded,
  type PeriodComparison,
  type RichTrendPoint,
  type TrendMetric,
  type UsageViewStateInfo,
} from '../shared/analytics.ts';
export { resolveDeepItemExpanded, resolveUsageViewState, toggleDeepItemExpanded, renderHomeTrendLite as renderHomeTrendSpline };
export type { UsageViewStateInfo };

const trendDisposers = new WeakMap<HTMLElement, () => void>();
interface TrendsToolbarCtrl {
  el: HTMLElement;
  sync: (
    days: 7 | 14 | 30 | 90,
    chartMode: 'area' | 'stacked',
    metric: TrendMetric,
    currency: CurrencyCode,
    cb: { onChangeDays: (d: 7 | 14 | 30 | 90) => void; onChangeChartMode: (m: 'area' | 'stacked') => void; onChangeMetric: (m: TrendMetric) => void },
  ) => void;
  dispose: () => void;
}
const trendToolbars = new WeakMap<HTMLElement, TrendsToolbarCtrl>();

function formatSnapshotStamp(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '上次快照';
  const d = new Date(ms);
  const mo = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  return `${mo}/${day} ${hh}:${mm}`;
}

export interface TrendsViewState {
  days: 7 | 14 | 30 | 90;
  metric: TrendMetric;
  chartMode: 'area' | 'stacked';
}

export interface ToolsViewState {
  sortBy: 'tokens' | 'cost';
  expandedToolId: string | null;
  collapsedToolIds?: ReadonlySet<string>;
}

export interface ProjectsViewState {
  sortBy: 'tokens' | 'cost';
  expandedProjectKey: string | null;
  collapsedProjectKeys?: ReadonlySet<string>;
}

export interface ModelsViewState {
  sortBy: 'tokens' | 'cost';
}

const QUICK_PERIODS: ReadonlyArray<{ id: UsagePeriodKey; label: string }> = [
  { id: 'today', label: '今日' },
  { id: 'last7d', label: '近7天' },
  { id: 'last30d', label: '近30天' },
  { id: 'all', label: '全部' },
];

const formatExactNum = formatExactTokens;
const mkMoney = (cur: CurrencyCode, rate: number) => (u: number) => formatReadableMoneyFromUsd(u, cur, rate);
const E = <K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, ...kids: Array<Node | string>): HTMLElementTagNameMap[K] => {
  const n = mk(tag, cls);
  if (kids.length) n.append(...kids);
  return n;
};
const D = (cls?: string, ...kids: Array<Node | string>) => E('div', cls, ...kids);
const S = (cls?: string, ...kids: Array<Node | string>) => E('span', cls, ...kids);

const mkEmptyCard = (text: string, btnText?: string, onClick?: () => void): HTMLElement =>
  D('empty-card', mk('span', undefined, text), ...(btnText && onClick ? [domBtn('ctrl-btn ctrl-accent', btnText, onClick)] : []));

function mkBreakdownRow(opts: {
  cls: string;
  expanded?: boolean;
  icon: HTMLElement;
  title: string;
  titleTooltip: string;
  rawBadge?: string;
  tokens: number;
  costText: string;
  sharePct: number;
  barScale: number;
  barBg: string;
  onClick?: () => void;
}): HTMLElement {
  const title = mk('span', 'bd-title', opts.title);
  title.title = opts.titleTooltip;
  const fill = mk('div', 'bar-fill');
  fill.style.setProperty('--bar-scale', String(Math.max(0.03, opts.barScale)));
  fill.style.background = opts.barBg;
  const row = D(opts.cls,
    D('bd-head',
      D('bd-name', opts.icon, title, ...(opts.rawBadge ? [mk('span', 'bd-raw', opts.rawBadge)] : [])),
      D('bd-metrics', mk('span', 'bd-val', formatCompactTokens(opts.tokens)), mk('span', 'bd-sub', `${opts.costText} · ${opts.sharePct}%`)),
    ),
    D('bar', fill),
  );
  if (opts.expanded !== undefined) setAttr(row, 'aria-expanded', String(opts.expanded));
  if (opts.onClick) evOn(row, 'click', opts.onClick);
  return row;
}

function mkAccordion(fillContent: (content: HTMLElement) => void): HTMLElement {
  const content = mk('div', 'acc-content');
  fillContent(content);
  return D('row-accordion', D('row-accordion-inner', content));
}

function formatSignedCostDiff(deltaUsd: number, currency: CurrencyCode, usdToCny: number): string {
  if (!Number.isFinite(deltaUsd) || Math.abs(deltaUsd) < 0.005) return '持平';
  const sign = deltaUsd > 0 ? '+' : '-';
  return `${sign}${formatReadableMoneyFromUsd(Math.abs(deltaUsd), currency, usdToCny)}`;
}

function isLightSurface(): boolean {
  return typeof document !== 'undefined' && document.documentElement.dataset.theme === 'light';
}

export function appendTokenSplitRail(
  container: HTMLElement,
  color: string,
  split: {
    cacheReadTokens: number;
    cacheMissTokens: number;
    outputTokens: number;
    reasoningTokens: number;
    cacheHitPct: number;
    cacheMissPct: number;
  },
): void {
  const rail = mk('div', 'yb');
  rail.style.setProperty('--rail-color', color);
  const addSplitLine = (lbl: string, pctHint: string, val: number) => {
    rail.append(D('yk',
      S('qd', mk('span', undefined, lbl), ...(pctHint ? [mk('span', 'qf', pctHint)] : [])),
      mk('span', 'yn', formatExactNum(val)),
    ));
  };
  addSplitLine('输入（已缓存）', `${split.cacheHitPct}%`, split.cacheReadTokens);
  addSplitLine('输入（新读取）', `${split.cacheMissPct}%`, split.cacheMissTokens);
  addSplitLine('AI 回答', '', split.outputTokens);
  if (split.reasoningTokens > 0) {
    addSplitLine('深度思考', '', split.reasoningTokens);
  }
  container.append(rail);
}

export function renderModelSubRows(
  container: HTMLElement,
  models: ReadonlyArray<ModelUsageItem>,
  currency: CurrencyCode,
  usdToCny: number,
  limit: number,
  makeTitle: (m: ModelUsageItem) => string,
  withSpeed = false,
): void {
  if (models.length === 0) return;
  const wrap = mk('div', 'qk');
  for (const m of models.slice(0, limit)) {
    const row = mk('div', 'model-sub-row');
    const name = mk('span', 'ys', middleEllipsisModel(m.model, 24));
    name.title = makeTitle(m);
    const speed = withSpeed && m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
    row.append(
      name,
      mk('span', 'qw', `${formatCompactTokens(m.total_tokens)}${speed}`),
      mk('span', 'qw', formatReadableMoneyFromUsd(m.cost_usd, currency, usdToCny)),
    );
    wrap.append(row);
  }
  container.append(wrap);
}

function mkPillGroup<T extends string | number>(
  items: ReadonlyArray<{ id: T; label: string }>,
  active: T,
  onSelect: (id: T) => void,
  ariaLabel = '选项切换',
): HTMLElement {
  const seg = mk('div', 'period-pills');
  setAttr(seg, 'role', 'group');
  setAttr(seg, 'aria-label', ariaLabel);
  for (const it of items) {
    const isAct = active === it.id;
    const b = domBtn(`period-pill${isAct ? ' active' : ''}`, it.label, () => onSelect(it.id));
    setAttr(b, 'aria-pressed', String(isAct));
    seg.append(b);
  }
  bindGroupKeyNav(seg, '.period-pill');
  return seg;
}

function buildQuickPeriodToolbar(
  period: UsagePeriodKey,
  sortBy: 'tokens' | 'cost',
  onChangePeriod: (p: UsagePeriodKey) => void,
  onChangeSort: (s: 'tokens' | 'cost') => void,
  onOpenWideDashboard: () => void,
): HTMLElement {
  return D('subview-toolbar',
    mkPillGroup(QUICK_PERIODS, period, onChangePeriod),
    D('card-toolbar-actions',
      domBtn('micro-btn', sortBy === 'tokens' ? '按用量 ↓' : '按费用 ↓', () => onChangeSort(sortBy === 'tokens' ? 'cost' : 'tokens')),
      domBtn('mini-link', '用量统计 ›', onOpenWideDashboard),
    ),
  );
}

function buildObservedDateSet(
  monitor: MonitorSnapshot,
  todayKey: string,
): Set<string> {
  const set = new Set<string>();
  let earliest = '';
  for (const row of monitor.daily_history) {
    const key = String(row.date || '').slice(0, 10);
    if (/^\d{4}-\d{2}-\d{2}$/.test(key)) {
      set.add(key);
      if (!earliest || key < earliest) earliest = key;
    }
  }
  const todayStats = monitor.periods.today;
  const hasCompletedScan =
    monitor.last_scan_ms > 0 ||
    (todayStats?.total_tokens ?? 0) > 0 ||
    (todayStats?.cost_usd ?? 0) > 0 ||
    (todayStats?.message_count ?? 0) > 0;
  if (hasCompletedScan) {
    set.add(todayKey);
    // tokscale 仅输出有用量的活跃日；最早记录到今日之间的零用量日属于“已扫描但当日无调用”，
    // 不应视为缺失断层，避免趋势曲线在休息日中间裂开。
    if (earliest && earliest < todayKey) {
      const floorKey = shiftIsoDate(todayKey, -399);
      let cursor = earliest < floorKey ? floorKey : earliest;
      for (let i = 0; i <= 400 && cursor <= todayKey; i += 1) {
        set.add(cursor);
        cursor = shiftIsoDate(cursor, 1);
      }
    }
  }
  return set;
}

function countObservedBetween(observed: ReadonlySet<string>, startKey: string, endKey: string): number {
  let count = 0;
  for (const d of observed) {
    if (d >= startKey && d <= endKey) count += 1;
  }
  return count;
}

function shiftIsoDate(dateKey: string, deltaDays: number): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateKey);
  if (!m) return dateKey;
  const ms = Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])) + deltaDays * 86_400_000;
  return new Date(ms).toISOString().slice(0, 10);
}

function buildCompareCard(
  title: string,
  cmp: PeriodComparison,
  currency: CurrencyCode,
  usdToCny: number,
  extraFooter?: string,
  observedDays?: number,
): HTMLElement {
  const fmtUsd = mkMoney(currency, usdToCny);
  const badgeInfo = formatDeltaBadgeText(cmp.deltaPercent, cmp.previousLabel);
  const badge = mk('span', `delta-badge is-${badgeInfo.direction}`, badgeInfo.text || '—');
  badge.title = `费用变化：${formatSignedCostDiff(cmp.deltaCostUsd, currency, usdToCny)}`;

  const maxTok = Math.max(1, cmp.currentTokens, cmp.previousTokens);
  const barRows = ([
    [cmp.currentLabel, cmp.currentTokens, cmp.currentCostUsd, true],
    [cmp.previousLabel, cmp.previousTokens, cmp.previousCostUsd, false],
  ] as const).map(([label, tokens, cost, isCur]) => {
    const fill = mk('div', isCur ? 'ye is-cur' : 'ye is-prev');
    fill.style.width = `${tokens > 0 ? Math.max(4, Math.round((tokens / maxTok) * 100)) : 0}%`;
    return D('k0',
      D('jz', mk('span', isCur ? 'j1 is-cur' : 'j1', label), mk('span', 'kq', `${formatCompactTokens(tokens)} · ${fmtUsd(cost)}`)),
      D('jx', fill),
    );
  });

  const validObs = observedDays !== undefined ? observedDays : cmp.activeDays;
  let rightFoot = validObs > 0 ? `日均 ${formatCompactTokens(cmp.currentTokens / validObs)} (${fmtUsd(cmp.currentCostUsd / validObs)})` : '暂无有效观测';
  if (cmp.period === 'today') {
    if (cmp.previousTokens > 0) {
      const ratioPct = Math.round((cmp.currentTokens / cmp.previousTokens) * 100);
      rightFoot = ratioPct > 999 ? '相当于昨日 >10倍' : `相当于昨日 ${ratioPct}%`;
    } else rightFoot = '昨日无记录';
  }
  return D('cmp-card',
    D('km', mk('span', 'qp', title), badge),
    D('jt', mk('span', 'yh', formatCompactTokens(cmp.currentTokens)), mk('span', 'y8', fmtUsd(cmp.currentCostUsd))),
    ...barRows,
    D('k6', mk('span', undefined, extraFooter ?? `费用差 ${formatSignedCostDiff(cmp.deltaCostUsd, currency, usdToCny)}`), mk('span', undefined, rightFoot)),
  );
}

export function renderTrendsCompareView(
  host: HTMLElement | null,
  monitor: MonitorSnapshot,
  currency: CurrencyCode,
  viewState: TrendsViewState,
  callbacks: {
    onChangeDays: (days: 7 | 14 | 30 | 90) => void;
    onChangeMetric: (metric: TrendMetric) => void;
    onChangeChartMode: (mode: 'area' | 'stacked') => void;
    onOpenWideDashboard: () => void;
    onForceScan: () => void;
    workspaceLabel?: string;
  },
): void {
  if (!host) return;
  trendDisposers.get(host)?.();
  trendDisposers.delete(host);

  let tbCtrl = trendToolbars.get(host);
  if (!tbCtrl || tbCtrl.el.parentNode !== host) {
    tbCtrl?.dispose();
    let curCb = {
      onChangeDays: callbacks.onChangeDays,
      onChangeChartMode: callbacks.onChangeChartMode,
      onChangeMetric: callbacks.onChangeMetric,
    };
    const toolbar = mk('div', 'subview-toolbar trend-single-toolbar');
    const rangeSeg = mkPillGroup(
      ([7, 14, 30, 90] as const).map((days) => ({ id: days, label: `${days}天` })),
      viewState.days,
      (d) => curCb.onChangeDays(d),
      '趋势周期',
    );
    const controlsRight = mk('div', 'zz');
    const modeSeg = mkPillGroup(
      [
        { id: 'area' as const, label: '曲线均线' },
        { id: 'stacked' as const, label: '软件堆叠' },
      ],
      viewState.chartMode,
      (m) => curCb.onChangeChartMode(m),
      '图表样式',
    );
    const metricSeg = mkPillGroup(
      [
        { id: 'tokens' as const, label: '用量' },
        { id: 'cost' as const, label: currency === 'CNY' ? '费用 ¥' : '费用 $' },
      ],
      viewState.metric,
      (m) => curCb.onChangeMetric(m),
      '查看指标',
    );
    controlsRight.append(modeSeg, metricSeg);
    toolbar.append(rangeSeg, controlsRight);
    const d1 = attachSlidingIndicator(rangeSeg, '.period-pill', 'active');
    const d2 = attachSlidingIndicator(modeSeg, '.period-pill', 'active');
    const d3 = attachSlidingIndicator(metricSeg, '.period-pill', 'active');
    const syncSeg = (seg: HTMLElement, activeIdx: number) => {
      seg.querySelectorAll<HTMLButtonElement>('.period-pill').forEach((btn, idx) => {
        const on = idx === activeIdx;
        btn.classList.toggle('active', on);
        setAttr(btn, 'aria-pressed', String(on));
      });
    };
    tbCtrl = {
      el: toolbar,
      sync: (days, chartMode, metric, cur, nextCb) => {
        curCb = nextCb;
        syncSeg(rangeSeg, ([7, 14, 30, 90] as const).indexOf(days));
        syncSeg(modeSeg, chartMode === 'stacked' ? 1 : 0);
        syncSeg(metricSeg, metric === 'cost' ? 1 : 0);
        const costBtn = metricSeg.querySelectorAll<HTMLButtonElement>('.period-pill')[1];
        if (costBtn) costBtn.textContent = cur === 'CNY' ? '费用 ¥' : '费用 $';
      },
      dispose: () => { d1(); d2(); d3(); },
    };
    trendToolbars.set(host, tbCtrl);
  } else {
    tbCtrl.sync(viewState.days, viewState.chartMode, viewState.metric, currency, callbacks);
  }
  host.replaceChildren(tbCtrl.el);

  const localDisposers: Array<() => void> = [];
  const todayStats = monitor.periods.today;
  const todayTok = todayStats?.total_tokens ?? 0;
  const todayCost = todayStats?.cost_usd ?? 0;
  const todayKey = localTodayKey();
  const usageState = resolveUsageViewState(monitor, 'all');
  const observedSet = buildObservedDateSet(monitor, todayKey);

  if (callbacks.workspaceLabel) {
    host.append(mk('div', 'z6', `当前工作区：${callbacks.workspaceLabel} · 近 ${viewState.days} 天`));
  }

  const fmtUsd = mkMoney(currency, monitor.usd_to_cny);
  if (usageState.kind === 'loading' && !usageState.hasSnapshot) {
    host.append(mkEmptyCard('正在扫描本机 AI 用量，请稍候…'));
    return;
  }

  if (usageState.kind === 'uncollected' || usageState.kind === 'error_no_snapshot') {
    const isErr = usageState.kind === 'error_no_snapshot';
    host.append(mkEmptyCard(
      isErr ? '本次扫描未完成，暂无可用的趋势历史快照' : '尚未采集本机 AI 用量，首次扫描后可查看走势、对比与峰值',
      isErr ? '重试' : '立即扫描',
      callbacks.onForceScan,
    ));
    return;
  }

  if (usageState.kind === 'error_with_snapshot') {
    const notice = mk('div', 'monitor-status-bar is-offline');
    notice.append(
      mk('span', 'monitor-status-text', `上次采集于 ${formatSnapshotStamp(monitor.last_scan_ms)} · 本次刷新失败`),
      domBtn('mini-link', '重新扫描', callbacks.onForceScan),
    );
    host.append(notice);
  }

  // Rich Trend Chart Card
  const rangeCmp = computeRangeWindowComparison(
    monitor.daily_history,
    viewState.days,
    todayTok,
    todayCost,
    todayKey,
  );
  const plotLeftOffset = 38;
  const rightPad = 8;
  const measurePlotWidth = () => {
    const rawHostW = host.clientWidth || host.parentElement?.clientWidth || 350;
    const cardInnerW = Math.max(280 + plotLeftOffset + rightPad, Math.round(rawHostW - 24));
    return Math.max(280, cardInnerW - plotLeftOffset - rightPad);
  };
  const renderedPlotWidth = measurePlotWidth();

  const chartCard = mk('section', 'trend-chart-card');

  // Dynamic 2-column Readout Bar (default summary -> live hover scrub)
  const readoutBar = mk('div', 'ju');
  const rLeft = mk('div', 'qq');
  const rDate = mk('div', 'zu');
  const rSub = mk('div', 'y7');
  rLeft.append(rDate, rSub);

  const rRight = mk('div', 'qj');
  const rTokens = mk('div', 'qc');
  const rMeta = mk('div', 'y5');
  rRight.append(rTokens, rMeta);
  readoutBar.append(rLeft, rRight);

  const rangeDelta = formatDeltaBadgeText(
    viewState.metric === 'cost' ? rangeCmp.costDeltaPercent : rangeCmp.deltaPercent,
    rangeCmp.previousLabel,
  );

  const setDefaultReadout = () => {
    rDate.textContent = `近 ${viewState.days} 天累计`;
    rSub.replaceChildren(mk('span', `delta-badge is-${rangeDelta.direction}`, rangeDelta.text || '平稳'));
    const tokStr = formatCompactTokens(rangeCmp.currentTokens), costStr = fmtUsd(rangeCmp.currentCostUsd);
    rTokens.textContent = viewState.metric === 'cost' ? costStr : tokStr;
    rMeta.textContent = viewState.metric === 'cost' ? tokStr : costStr;
  };

  const setHoverReadout = (pt: RichTrendPoint) => {
    rDate.textContent = pt.date;
    rSub.replaceChildren();
    if (pt.topClientId) {
      rSub.append(createBrandIconElement(pt.topClientId, { size: 14 }), mk('span', undefined, `${getVendorLabel(pt.topClientId)} ${Math.round(pt.topClientShare * 100)}%`));
    } else {
      rSub.append(mk('span', undefined, pt.value > 0 ? '当日活跃' : observedSet.has(pt.date) ? '已完成采集 · 无调用' : '该日无采集记录'));
    }

    const ma7Diff = pt.ma7 > 0 ? Math.round(((pt.value - pt.ma7) / pt.ma7) * 100) : null;
    const ma7Hint = ma7Diff !== null ? ` · 较均线 ${ma7Diff >= 0 ? '+' : ''}${ma7Diff}%` : '';
    const tokStr = formatCompactTokens(pt.tokens), costStr = fmtUsd(pt.costUsd);
    rTokens.textContent = viewState.metric === 'cost' ? costStr : tokStr;
    rMeta.textContent = `${viewState.metric === 'cost' ? tokStr : costStr}${ma7Hint}`;
  };

  setDefaultReadout();
  chartCard.append(readoutBar);
  const chartSlot = mk('div', 'ya');
  chartCard.append(chartSlot);

  const mkDatesAxis = (s: string, m: string, e: string) => {
    const a = mk('div', 'q6');
    a.style.paddingLeft = `${plotLeftOffset}px`;
    a.style.paddingRight = `${rightPad}px`;
    a.append(mk('span', undefined, s), mk('span', undefined, m), mk('span', undefined, e));
    return a;
  };

  const drawTrendPlot = (plotModelWidth: number) => {
    chartSlot.replaceChildren();
    setDefaultReadout();
    const svgTotalWidth = plotLeftOffset + plotModelWidth + rightPad;
    const chartModel = buildRichTrendChartModel(monitor.daily_history, {
      days: viewState.days,
      metric: viewState.metric,
      width: plotModelWidth,
      height: 136,
      liveTodayTokens: todayTok,
      liveTodayCostUsd: todayCost,
      todayKey,
    });

    const padTop = 14;
    const baselineY = chartModel.height - 4;
    const midY = (padTop + baselineY) / 2;
    const mkGridLine = (y: number) => mkSvg('line', { class: 'k4', x1: plotLeftOffset + 2, y1: y.toFixed(1), x2: svgTotalWidth - rightPad, y2: y.toFixed(1) });
    const mkTick = (y: number, txt: string) => {
      const t = mkSvg('text', { class: 'yq', x: plotLeftOffset - 4, y: y.toFixed(1), 'text-anchor': 'end' });
      t.textContent = txt;
      return t;
    };

    if (chartModel.maxValue <= 0) {
      const zeroSvg = mkSvg('svg', {
        class: 'kk',
        viewBox: `0 0 ${svgTotalWidth} ${chartModel.height + 6}`,
        width: '100%',
        height: '142',
        'aria-label': `近 ${viewState.days} 天零用量时间轴`,
      });
      zeroSvg.append(mkGridLine(baselineY), mkTick(baselineY + 3, '0'));
      chartSlot.append(zeroSvg, mkDatesAxis(chartModel.axisStart, chartModel.axisMid, chartModel.axisEnd), mk('div', 'empty-quiet', `已完成采集 · 近 ${viewState.days} 天暂无调用`));
      return;
    }

    const svg = mkSvg('svg', {
      class: 'kk',
      viewBox: `0 0 ${svgTotalWidth} ${chartModel.height + 6}`,
      width: '100%',
      height: '142',
      tabindex: '0',
      role: 'slider',
      'aria-label': `近 ${viewState.days} 天趋势图，用左右方向键、Home 和 End 查看每日明细`,
      'aria-valuemin': '0',
      'aria-valuemax': String(Math.max(0, chartModel.points.length - 1)),
    });

    const formatTick = (v: number): string => (v <= 0 ? '0' : viewState.metric === 'cost' ? fmtUsd(v) : formatCompactTokens(v));

    for (const [y, label] of [[padTop, formatTick(chartModel.yTicks[0])], [midY, formatTick(chartModel.yTicks[1])], [baselineY, '']] as const) {
      svg.append(mkGridLine(y));
      if (label) svg.append(mkTick(y + 4, label));
    }

    const plotGroup = mkSvg('g', { transform: `translate(${plotLeftOffset}, 0)` });
    svg.append(plotGroup);

    const crosshair = mkSvg('line', { class: 'qg', x1: -20, y1: padTop, x2: -20, y2: baselineY });
    const hoverDot = mkSvg('circle', { class: 'zt', cx: -20, cy: -20, r: 4 });

    if (viewState.chartMode === 'area') {
      const cPal = getThemeChartPalette(isLightSurface());
      const defs = mkSvg('defs', {});
      const mkVGrad = (id: string, stops: ReadonlyArray<readonly [string, string, string?]>) => {
        const g = mkSvg('linearGradient', { id, gradientUnits: 'userSpaceOnUse', x1: '0', y1: String(padTop), x2: '0', y2: String(baselineY) });
        for (const [offset, color, op] of stops) g.append(mkSvg('stop', op ? { offset, 'stop-color': color, 'stop-opacity': op } : { offset, 'stop-color': color }));
        return g;
      };
      defs.append(
        mkVGrad('lb-trend-area-grad', [['0%', cPal.peak, '0.38'], ['36%', cPal.midHigh, '0.24'], ['72%', cPal.midLow, '0.11'], ['100%', cPal.low, '0.01']]),
        mkVGrad('lb-trend-stroke-grad', [['0%', cPal.peak], ['36%', cPal.midHigh], ['70%', cPal.midLow], ['100%', cPal.low]]),
      );
      svg.append(defs);

      const hasUnobservedGaps = chartModel.points.some((pt) => !observedSet.has(pt.date));
      if (!hasUnobservedGaps) {
        if (chartModel.areaPath) plotGroup.append(mkSvg('path', { class: 'yr', d: chartModel.areaPath, fill: 'url(#lb-trend-area-grad)' }));
        if (chartModel.linePath) plotGroup.append(mkSvg('path', { class: 'yj', d: chartModel.linePath, stroke: 'url(#lb-trend-stroke-grad)' }));
      } else {
        let segPts: RichTrendPoint[] = [];
        const flushSegment = () => {
          if (segPts.length === 0) return;
          if (segPts.length === 1) {
            plotGroup.append(mkSvg('circle', { cx: segPts[0].x.toFixed(1), cy: segPts[0].y.toFixed(1), r: 2.6, fill: cPal.midHigh }));
          } else {
            const lineD = segPts.map((p, k) => `${k === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ');
            const areaD = `${lineD} L${segPts[segPts.length - 1].x.toFixed(1)},${baselineY.toFixed(1)} L${segPts[0].x.toFixed(1)},${baselineY.toFixed(1)} Z`;
            plotGroup.append(
              mkSvg('path', { class: 'yr', d: areaD, fill: 'url(#lb-trend-area-grad)' }),
              mkSvg('path', { class: 'yj', d: lineD, stroke: 'url(#lb-trend-stroke-grad)' }),
            );
          }
          segPts = [];
        };
        for (const pt of chartModel.points) {
          if (observedSet.has(pt.date) || pt.value > 0) segPts.push(pt);
          else flushSegment();
        }
        flushSegment();
      }
      if (chartModel.ma7Path) plotGroup.append(mkSvg('path', { class: 'k9', d: chartModel.ma7Path, stroke: cPal.ma }));
      if (chartModel.peakPoint) plotGroup.append(mkSvg('circle', { class: 'ke', cx: chartModel.peakPoint.x, cy: chartModel.peakPoint.y, r: 3.6, fill: cPal.peak }));

      plotGroup.append(crosshair, hoverDot);
    } else {
      const count = Math.max(1, chartModel.points.length);
      const padX = 4;
      const innerW = chartModel.width - padX * 2;
      const innerH = baselineY - padTop;
      const slotW = innerW / count;
      const barW = Math.max(2, Math.min(36, slotW * 0.68));
      const offsetX = (slotW - barW) / 2;

      for (let i = 0; i < chartModel.points.length; i += 1) {
        const pt = chartModel.points[i];
        const x = padX + i * slotW + offsetX;
        const totalH = chartModel.maxValue > 0 ? (pt.value / chartModel.maxValue) * innerH : 0;

        if (totalH <= 0.5) {
          if (observedSet.has(pt.date)) {
            plotGroup.append(mkSvg('line', { class: `spark-zero${i === count - 1 ? ' is-last' : ''}`, x1: x.toFixed(1), y1: baselineY, x2: (x + barW).toFixed(1), y2: baselineY }));
          }
        } else if (pt.segments.length === 0) {
          const h = Math.max(2, totalH);
          plotGroup.append(mkSvg('rect', { class: 'qh', x: x.toFixed(1), y: (baselineY - h).toFixed(1), width: barW.toFixed(1), height: h.toFixed(1), rx: Math.min(2.5, barW / 2).toFixed(1), fill: 'var(--accent)' }));
        } else {
          let curBottom = baselineY;
          for (let sIdx = 0; sIdx < pt.segments.length; sIdx += 1) {
            const seg = pt.segments[sIdx];
            const segY = Math.max(padTop, curBottom - Math.max(1.2, totalH * seg.share));
            plotGroup.append(mkSvg('rect', {
              class: 'qh',
              x: x.toFixed(1),
              y: segY.toFixed(1),
              width: barW.toFixed(1),
              height: Math.max(1, curBottom - segY).toFixed(1),
              rx: sIdx === pt.segments.length - 1 ? Math.min(2.2, barW / 2).toFixed(1) : 0,
              fill: getVendorColor(seg.clientId),
            }));
            curBottom = segY;
          }
        }

        const hit = mkSvg('rect', { class: 'spark-hit', x: Math.max(0, x - offsetX).toFixed(1), y: padTop, width: slotW.toFixed(1), height: innerH });
        evOn(hit, 'mouseenter', () => showPointAt(i));
        evOn(hit, 'click', callbacks.onOpenWideDashboard);
        plotGroup.append(hit);
      }
      plotGroup.append(crosshair, hoverDot);
    }

    let activeIdx = -1;
    const clearHover = () => {
      activeIdx = -1;
      crosshair.classList.remove('is-active');
      hoverDot.classList.remove('is-active');
      svg.removeAttribute('aria-valuenow');
      svg.removeAttribute('aria-valuetext');
      setDefaultReadout();
    };
    const showPointAt = (idx: number) => {
      if (chartModel.points.length === 0) return;
      const clampedIdx = Math.max(0, Math.min(chartModel.points.length - 1, idx));
      const pt = chartModel.points[clampedIdx];
      if (!pt) return;
      activeIdx = clampedIdx;
      setAttr(crosshair, 'x1', String(pt.x));
      setAttr(crosshair, 'x2', String(pt.x));
      crosshair.classList.add('is-active');
      if (viewState.chartMode === 'area') {
        setAttr(hoverDot, 'cx', String(pt.x));
        setAttr(hoverDot, 'cy', String(pt.y));
        hoverDot.classList.add('is-active');
      }
      setHoverReadout(pt);
      setAttr(svg, 'aria-valuenow', String(clampedIdx));
      setAttr(svg, 'aria-valuetext', `${pt.date} ${rTokens.textContent ?? ''}`);
    };

    if (viewState.chartMode === 'area') {
      evOn(svg, 'mousemove', (ev) => {
        const rect = svg.getBoundingClientRect();
        if (rect.width <= 0 || chartModel.points.length === 0) return;
        const svgX = ((ev.clientX - rect.left) / rect.width) * svgTotalWidth;
        const ratio = Math.max(0, Math.min(1, (svgX - plotLeftOffset - 4) / Math.max(1, plotModelWidth - 8)));
        showPointAt(Math.round(ratio * (chartModel.points.length - 1)));
      });
      evOn(svg, 'click', callbacks.onOpenWideDashboard);
    }
    evOn(svg, 'mouseleave', clearHover);
    evOn(svg, 'blur', clearHover);
    evOn(svg, 'keydown', (ev) => {
      const next = resolveSliderNavIndex(ev.key, activeIdx, chartModel.points.length);
      if (next === 'escape') return clearHover();
      if (next === null) return;
      ev.preventDefault();
      showPointAt(next);
    });

    const legendRow = mk('div', 'q5'), lGrp = mk('div', 'qt');
    if (viewState.chartMode === 'area') {
      for (const [cls, lbl] of [['jv', '每日走势'], ['jw', '7 日均线']] as const) {
        const it = mk('span', 'zy');
        it.append(mk('span', cls), mk('span', undefined, lbl));
        lGrp.append(it);
      }
      legendRow.append(lGrp, mk('span', undefined, chartModel.peakPoint ? `峰值 ${formatTick(chartModel.peakPoint.value)} (${shortDateMd(chartModel.peakPoint.date)})` : ''));
    } else {
      const clientTotals = new Map<string, number>();
      let rangeSum = 0;
      for (const pt of chartModel.points) {
        for (const seg of pt.segments) {
          const v = viewState.metric === 'cost' ? seg.costUsd : seg.tokens;
          clientTotals.set(seg.clientId, (clientTotals.get(seg.clientId) ?? 0) + v);
          rangeSum += v;
        }
      }
      for (const [cid, val] of [...clientTotals.entries()].sort((a, b) => b[1] - a[1]).slice(0, 4)) {
        const item = mk('span', 'zy'), sw = mk('span', 'j9');
        sw.style.background = getVendorColor(cid);
        item.append(sw, mk('span', undefined, `${getVendorLabel(cid)} ${rangeSum > 0 ? Math.round((val / rangeSum) * 100) : 0}%`));
        lGrp.append(item);
      }
      legendRow.append(lGrp);
    }

    chartSlot.append(svg, mkDatesAxis(chartModel.axisStart, chartModel.axisMid, chartModel.axisEnd), legendRow);
  };

  drawTrendPlot(renderedPlotWidth);
  host.append(chartCard);
  bindDebouncedResize(host, trendDisposers, 6, 75, measurePlotWidth, renderedPlotWidth, drawTrendPlot, localDisposers);

  // 3 Breathable Period Comparison Cards & Peak TOP 5 (only when real comparison/peak data exists)
  const matrix = computeComparisonMatrix(monitor.daily_history, todayTok, todayCost, todayKey);
  const hasComparisonData =
    matrix.topPeakDays.length > 0 ||
    matrix.todayVsYesterday.currentTokens > 0 ||
    matrix.todayVsYesterday.previousTokens > 0 ||
    matrix.last7VsPrev7.currentTokens > 0 ||
    matrix.last7VsPrev7.previousTokens > 0 ||
    matrix.monthVsLastMonth.currentTokens > 0 ||
    matrix.monthVsLastMonth.previousTokens > 0;

  if (!hasComparisonData) return;

  const obsToday = countObservedBetween(observedSet, todayKey, todayKey);
  const obsLast7 = countObservedBetween(observedSet, shiftIsoDate(todayKey, -6), todayKey);
  const obsMonth = countObservedBetween(observedSet, `${todayKey.slice(0, 7)}-01`, todayKey);

  const cmpGrid = mk('div', 'cmp-stack');
  cmpGrid.append(
    buildCompareCard('今日 vs 昨日', matrix.todayVsYesterday, currency, monitor.usd_to_cny, undefined, obsToday),
  );
  cmpGrid.append(
    buildCompareCard('近 7 天 vs 前 7 天', matrix.last7VsPrev7, currency, monitor.usd_to_cny, undefined, obsLast7),
  );
  const projText =
    matrix.monthVsLastMonth.projectedMonthCostUsd !== null
      ? `月底预估 ${formatReadableMoneyFromUsd(matrix.monthVsLastMonth.projectedMonthCostUsd, currency, monitor.usd_to_cny)}`
      : undefined;
  cmpGrid.append(
    buildCompareCard('本月 vs 上月', matrix.monthVsLastMonth, currency, monitor.usd_to_cny, projText, obsMonth),
  );
  host.append(cmpGrid);

  if (matrix.topPeakDays.length === 0) return;

  const peakMax = Math.max(1, matrix.topPeakDays[0].tokens);
  host.append(E('section', 'cmp-card',
    D('km', mk('span', 'qp', '近 30 天单日峰值 TOP 5'), mk('span', 'module-meta', `${matrix.topPeakDays.length} 天上榜`)),
    D('ki', ...matrix.topPeakDays.map((day, idx) => {
      const fill = mk('div', 'je'), peakRatio = day.tokens / peakMax;
      fill.style.width = `${Math.max(5, Math.round(peakRatio * 100))}%`;
      fill.style.background = getUsageIntensityGradient(peakRatio, isLightSurface(), day.tokens, 'today');
      return D('kn',
        D('kl',
          D('bd-name', mk('span', 'j7', `#${idx + 1}`), mk('span', 'kj', day.date), S('yw', createBrandIconElement(day.topClientId, { label: day.topClientLabel, size: 14 }), mk('span', undefined, `${day.topClientLabel} ${Math.round(day.topClientShare * 100)}%`))),
          mk('span', 'jr', formatCompactTokens(day.tokens)),
        ),
        D('k3', D('k8', fill), mk('span', 'jy', fmtUsd(day.costUsd))),
      );
    })),
  ));
}

/**
 * Renders the dedicated in-panel "软件" (Tools) view with Token-Monitor vertical-rail cache breakdown.
 */
export function renderToolsDeepView(
  host: HTMLElement | null,
  monitor: MonitorSnapshot,
  period: UsagePeriodKey,
  currency: CurrencyCode,
  viewState: ToolsViewState,
  callbacks: {
    onChangePeriod: (period: UsagePeriodKey) => void;
    onChangeSort: (sortBy: 'tokens' | 'cost') => void;
    onToggleExpand: (clientId: string) => void;
    onOpenWideDashboard: () => void;
  },
): void {
  if (!host) return;
  host.replaceChildren();

  const stats = monitor.periods[period] ?? monitor.periods.today;
  const fmtUsd = mkMoney(currency, monitor.usd_to_cny);
  const pLbl = getUsagePeriodLabel(period);
  host.append(
    buildQuickPeriodToolbar(period, viewState.sortBy, callbacks.onChangePeriod, callbacks.onChangeSort, callbacks.onOpenWideDashboard),
    mk('div', 'z6', `${pLbl} · ${stats.clients.length} 款软件 · ${stats.models.length} 个模型 · ${formatCompactTokens(stats.total_tokens)} (${fmtUsd(stats.cost_usd)})`),
  );

  const clients = sortUsage(stats.clients, viewState.sortBy);
  if (clients.length === 0) {
    host.append(mk('div', 'empty-quiet', `${pLbl}暂无软件使用记录`));
    return;
  }

  const byCost = viewState.sortBy === 'cost';
  const maxMetric = Math.max(1, ...clients.map((c) => (byCost ? c.cost_usd : c.total_tokens)));
  const totalMetric = Math.max(1, byCost ? stats.cost_usd : stats.total_tokens);

  const list = mk('div', 'clients-list');
  for (const client of clients) {
    const isExp = resolveDeepItemExpanded(client.id, clients.length, viewState.expandedToolId, viewState.collapsedToolIds);
    const curMetric = byCost ? client.cost_usd : client.total_tokens;
    const row = mkBreakdownRow({
      cls: `bd-row${isExp ? ' expanded' : ''}`,
      expanded: isExp,
      icon: createBrandIconElement(client.id, { label: client.label, size: 20 }),
      title: client.label || getVendorLabel(client.id),
      titleTooltip: `${client.label} (${client.id})`,
      rawBadge: client.models.length > 0 ? `${client.models.length}模型` : undefined,
      tokens: client.total_tokens,
      costText: fmtUsd(client.cost_usd),
      sharePct: Math.round((curMetric / totalMetric) * 100),
      barScale: curMetric / maxMetric,
      barBg: getUsageIntensityGradient(curMetric / totalMetric, isLightSurface(), client.total_tokens, period),
      onClick: () => callbacks.onToggleExpand(client.id),
    });
    row.append(mkAccordion((content) => {
      appendTokenSplitRail(content, getVendorColor(client.id), computeToolTokenSplit(client));
      renderModelSubRows(content, client.models, currency, monitor.usd_to_cny, 10, (m) => `${m.provider} / ${m.model} (${m.message_count} 次调用)`, true);
    }));
    list.append(row);
  }
  host.append(list);
}

export function renderProjectsDeepView(
  host: HTMLElement | null,
  monitor: MonitorSnapshot,
  period: UsagePeriodKey,
  currency: CurrencyCode,
  viewState: ProjectsViewState,
  callbacks: {
    onChangePeriod: (period: UsagePeriodKey) => void;
    onChangeSort: (sortBy: 'tokens' | 'cost') => void;
    onToggleExpand: (projectKey: string) => void;
    onOpenWideDashboard: () => void;
    onForceScan: () => void;
  },
): void {
  if (!host) return;
  host.replaceChildren();

  const stats = monitor.periods[period] ?? monitor.periods.today;
  const rawProjects = stats.projects ?? [];
  const fmtUsd = mkMoney(currency, monitor.usd_to_cny);
  const pLbl = getUsagePeriodLabel(period);
  const totalSessions = rawProjects.reduce((s, p) => s + p.session_count, 0);
  const projTotalTok = rawProjects.reduce((s, p) => s + p.total_tokens, 0);
  const projTotalCost = rawProjects.reduce((s, p) => s + p.cost_usd, 0);

  host.append(
    buildQuickPeriodToolbar(period, viewState.sortBy, callbacks.onChangePeriod, callbacks.onChangeSort, callbacks.onOpenWideDashboard),
    mk('div', 'z6', `${pLbl} · ${rawProjects.length} 个项目 · ${totalSessions} 次对话 · ${formatCompactTokens(projTotalTok)} (${fmtUsd(projTotalCost)})`),
  );

  if (rawProjects.length === 0) {
    host.append(mkEmptyCard(`${pLbl}暂未归类到具体项目目录`, '立即扫描', callbacks.onForceScan));
    return;
  }

  const projects = sortUsage(rawProjects, viewState.sortBy);
  const byCost = viewState.sortBy === 'cost';
  const maxMetric = Math.max(1, ...projects.map((p) => (byCost ? p.cost_usd : p.total_tokens)));
  const totalMetric = Math.max(1, byCost ? projTotalCost : projTotalTok);

  const list = mk('div', 'clients-list');
  for (const project of projects) {
    const isExp = resolveDeepItemExpanded(project.key, projects.length, viewState.expandedProjectKey, viewState.collapsedProjectKeys);
    const primaryColor = project.clients[0] ? getVendorColor(project.clients[0].id) : 'var(--accent)';
    const wsInfo = formatWorkspaceProjectName(project.key, project.label, project.path);
    const curMetric = byCost ? project.cost_usd : project.total_tokens;
    const row = mkBreakdownRow({
      cls: `bd-row${isExp ? ' expanded' : ''}`,
      expanded: isExp,
      icon: createBrandIconElement(project.clients[0]?.id, { label: wsInfo.label, size: 18 }),
      title: wsInfo.label,
      titleTooltip: wsInfo.fullPath,
      rawBadge: project.session_count > 0 ? `${project.session_count}对话` : undefined,
      tokens: project.total_tokens,
      costText: fmtUsd(project.cost_usd),
      sharePct: Math.round((curMetric / totalMetric) * 100),
      barScale: curMetric / maxMetric,
      barBg: getUsageIntensityGradient(curMetric / totalMetric, isLightSurface(), project.total_tokens, period),
      onClick: () => callbacks.onToggleExpand(project.key),
    });
    row.append(mkAccordion((content) => {
      if (project.path && !wsInfo.isUnassigned) {
        const pathEl = mk('div', 'q7', wsInfo.fullPath);
        pathEl.title = wsInfo.fullPath;
        content.append(pathEl);
      }
      if (project.clients.length > 0) {
        const cStrip = mk('div', 'q4');
        for (const c of project.clients) {
          const chip = mk('span', 'ql');
          const cPct = project.total_tokens > 0 ? Math.round((c.total_tokens / project.total_tokens) * 100) : 0;
          chip.append(createBrandIconElement(c.id, { label: c.label, size: 14 }), mk('span', undefined, `${c.label || getVendorLabel(c.id)} ${cPct}%`));
          cStrip.append(chip);
        }
        content.append(cStrip);
      }
      appendTokenSplitRail(content, primaryColor, computeToolTokenSplit(project));
      renderModelSubRows(content, project.models, currency, monitor.usd_to_cny, 8, (m) => `${getVendorLabel(m.client_id)} · ${m.provider}/${m.model}`);
    }));
    list.append(row);
  }
  host.append(list);
}

export function renderModelsDeepView(
  host: HTMLElement | null,
  monitor: MonitorSnapshot,
  period: UsagePeriodKey,
  currency: CurrencyCode,
  viewState: ModelsViewState,
  callbacks: {
    onChangePeriod: (period: UsagePeriodKey) => void;
    onChangeSort: (sortBy: 'tokens' | 'cost') => void;
    onOpenWideDashboard: () => void;
    onOpenFingerprint?: (model: string, provider: string) => void;
  },
): void {
  if (!host) return;
  host.replaceChildren();

  const stats = monitor.periods[period] ?? monitor.periods.today;
  const fmtUsd = mkMoney(currency, monitor.usd_to_cny);
  const pLbl = getUsagePeriodLabel(period);
  host.append(
    buildQuickPeriodToolbar(period, viewState.sortBy, callbacks.onChangePeriod, callbacks.onChangeSort, callbacks.onOpenWideDashboard),
    mk('div', 'z6', `${pLbl} · ${stats.models.length} 个模型 · ${formatCompactTokens(stats.total_tokens)} (${fmtUsd(stats.cost_usd)})`),
  );

  const models = sortUsage(stats.models, viewState.sortBy);
  if (models.length === 0) {
    host.append(mk('div', 'empty-quiet', `${pLbl}暂无模型记录`));
    return;
  }

  const byCost = viewState.sortBy === 'cost';
  const maxM = Math.max(1, ...models.map((m) => (byCost ? m.cost_usd : m.total_tokens)));
  const totalM = Math.max(1, byCost ? stats.cost_usd : stats.total_tokens);
  const list = mk('div', 'clients-list');

  for (const m of models.slice(0, 28)) {
    const curVal = byCost ? m.cost_usd : m.total_tokens;
    const row = mkBreakdownRow({
      cls: 'bd-row model-rank-row',
      icon: createBrandIconElement(m.model, { provider: m.provider, label: m.model, size: 18 }),
      title: middleEllipsisModel(m.model, 24),
      titleTooltip: `${getVendorLabel(m.client_id)} · ${m.provider}/${m.model}\n输入 ${formatExactNum(m.input_tokens)} · 缓存 ${formatExactNum(m.cache_read_tokens)} · 输出 ${formatExactNum(m.output_tokens)}`,
      rawBadge: getVendorLabel(m.client_id),
      tokens: m.total_tokens,
      costText: fmtUsd(m.cost_usd),
      sharePct: Math.round((curVal / totalM) * 100),
      barScale: curVal / maxM,
      barBg: getUsageIntensityGradient(curVal / totalM, isLightSurface(), m.total_tokens, period),
    });

    const hitPct = Math.round(computeCacheHitRate(m));
    const speedPart = m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
    const subMeta = mk('div', 'j3');
    subMeta.append(mk('span', undefined, `${m.message_count} 次调用 · 缓存命中 ${hitPct}%${speedPart}`));
    if (callbacks.onOpenFingerprint && m.client_id !== 'lingoball' && m.model !== 'mcp-bridge') {
      const fpBtn = domBtn('z3', '模型验真 ↗', (ev) => {
        ev.stopPropagation();
        callbacks.onOpenFingerprint?.(m.model, m.provider);
      });
      fpBtn.title = `前往用量统计对「${m.model}」进行模型验真`;
      subMeta.append(fpBtn);
    }

    row.append(subMeta);
    list.append(row);
  }
  host.append(list);
}
