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
  formatCompactTokens,
  formatReadableMoneyFromUsd,
  getThemeChartPalette,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
} from '../shared/format.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { attachSlidingIndicator } from '../shared/ui_moments.ts';
import {
  buildAreaSplineModel,
  buildRichTrendChartModel,
  computeCacheHitRate,
  computeComparisonMatrix,
  computeRangeWindowComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
  formatWorkspaceProjectName,
  localTodayKey,
  middleEllipsisModel,
  shortDateMd,
  type PeriodComparison,
  type RichTrendPoint,
  type TrendMetric,
} from '../shared/analytics.ts';

const SVG_NS = 'http://www.w3.org/2000/svg';
const splineDisposers = new WeakMap<HTMLElement, () => void>();
const trendDisposers = new WeakMap<HTMLElement, () => void>();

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

export interface ModelsViewState {
  sortBy: 'tokens' | 'cost';
}

const QUICK_PERIODS: ReadonlyArray<{ key: UsagePeriodKey; label: string }> = [
  { key: 'today', label: '今日' },
  { key: 'last7d', label: '近7天' },
  { key: 'last30d', label: '近30天' },
  { key: 'all', label: '全部' },
];

function mk<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls?: string,
  txt?: string,
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (txt !== undefined) el.textContent = txt;
  return el;
}

function mkSvg<K extends keyof SVGElementTagNameMap>(
  tag: K,
  attrs: Record<string, string | number>,
): SVGElementTagNameMap[K] {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    el.setAttribute(k, String(v));
  }
  return el;
}

function formatExactNum(n: number): string {
  return !Number.isFinite(n) || n <= 0 ? '0' : Math.round(n).toLocaleString('en-US');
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
  const rail = mk('div', 'token-split-rail');
  rail.style.setProperty('--rail-color', color);
  const addSplitLine = (lbl: string, pctHint: string, val: number) => {
    const line = mk('div', 'token-split-row');
    const lWrap = mk('span', 'token-split-lbl');
    lWrap.append(mk('span', undefined, lbl));
    if (pctHint) lWrap.append(mk('span', 'token-split-pct', pctHint));
    line.append(lWrap, mk('span', 'token-split-val', formatExactNum(val)));
    rail.append(line);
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
  const wrap = mk('div', 'tool-models-sublist');
  for (const m of models.slice(0, limit)) {
    const row = mk('div', 'model-sub-row');
    const name = mk('span', 'model-sub-name', middleEllipsisModel(m.model, 24));
    name.title = makeTitle(m);
    const speed = withSpeed && m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
    row.append(
      name,
      mk('span', 'model-sub-meta', `${formatCompactTokens(m.total_tokens)}${speed}`),
      mk('span', 'model-sub-meta', formatReadableMoneyFromUsd(m.cost_usd, currency, usdToCny)),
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
  seg.setAttribute('role', 'group');
  seg.setAttribute('aria-label', ariaLabel);
  const buttons: HTMLButtonElement[] = [];
  for (const it of items) {
    const isAct = active === it.id;
    const b = mk('button', `period-pill${isAct ? ' active' : ''}`, it.label);
    b.type = 'button';
    b.setAttribute('aria-pressed', String(isAct));
    b.addEventListener('click', () => onSelect(it.id));
    seg.append(b);
    buttons.push(b);
  }
  seg.addEventListener('keydown', (ev) => {
    const target = ev.target instanceof HTMLButtonElement ? ev.target : null;
    if (!target) return;
    const idx = buttons.indexOf(target);
    if (idx < 0 || buttons.length === 0) return;
    const n = buttons.length;
    const nextIdx =
      ev.key === 'ArrowLeft'
        ? (idx + n - 1) % n
        : ev.key === 'ArrowRight'
          ? (idx + 1) % n
          : ev.key === 'Home'
            ? 0
            : ev.key === 'End'
              ? n - 1
              : -1;
    if (nextIdx < 0) return;
    ev.preventDefault();
    buttons[nextIdx].focus();
    buttons[nextIdx].click();
  });
  return seg;
}

function bindDebouncedResize(
  el: HTMLElement,
  store: WeakMap<HTMLElement, () => void>,
  minDelta: number,
  delayMs: number,
  measure: () => number,
  initialW: number,
  onResize: (nextW: number) => void,
  extraDisposers: Array<() => void> = [],
): void {
  let curW = initialW;
  let timer = 0;
  if (typeof ResizeObserver !== 'undefined') {
    const ro = new ResizeObserver(() => {
      if (timer) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        timer = 0;
        if (!el.isConnected || el.clientWidth <= 0) return;
        const nextW = measure();
        if (Math.abs(nextW - curW) >= minDelta) {
          curW = nextW;
          onResize(curW);
        }
      }, delayMs);
    });
    ro.observe(el);
    extraDisposers.push(() => {
      if (timer) window.clearTimeout(timer);
      ro.disconnect();
    });
  }
  if (extraDisposers.length > 0) {
    store.set(el, () => {
      for (const d of extraDisposers) d();
    });
  }
}

function buildQuickPeriodToolbar(
  period: UsagePeriodKey,
  sortBy: 'tokens' | 'cost',
  onChangePeriod: (p: UsagePeriodKey) => void,
  onChangeSort: (s: 'tokens' | 'cost') => void,
  onOpenWideDashboard: () => void,
): HTMLElement {
  const bar = mk('div', 'subview-toolbar');
  const pSeg = mkPillGroup(
    QUICK_PERIODS.map((q) => ({ id: q.key, label: q.label })),
    period,
    onChangePeriod,
  );
  const right = mk('div', 'card-toolbar-actions');
  const sortBtn = mk('button', 'micro-btn', sortBy === 'tokens' ? '按用量 ↓' : '按费用 ↓');
  sortBtn.type = 'button';
  sortBtn.addEventListener('click', () => onChangeSort(sortBy === 'tokens' ? 'cost' : 'tokens'));

  const dashLink = mk('button', 'mini-link', '用量统计 ›');
  dashLink.type = 'button';
  dashLink.addEventListener('click', () => onOpenWideDashboard());

  right.append(sortBtn, dashLink);
  bar.append(pSeg, right);
  return bar;
}

/**
 * Renders Token-Monitor's signature Home 45-day smooth Bezier glowing area curve
 * directly beneath the 22-week Activity heatmap, with silky hover scrubbing.
 */
export function renderHomeTrendSpline(
  plotHost: HTMLElement | null,
  metaEl: HTMLElement | null,
  datesEl: HTMLElement | null,
  monitor: MonitorSnapshot,
  currency: CurrencyCode,
  onOpenTrends: () => void,
): void {
  if (!plotHost) return;
  splineDisposers.get(plotHost)?.();
  splineDisposers.delete(plotHost);

  const renderInner = (renderedWidth: number) => {
    plotHost.replaceChildren();
    datesEl?.replaceChildren();
    // A fresh snapshot can be empty. Do not keep handlers pointing at the previous SVG.
    plotHost.onmousemove = plotHost.onmouseleave = plotHost.onblur = null;
    plotHost.onclick = () => onOpenTrends();
    const activate = (ev: KeyboardEvent) => {
      if (ev.key !== 'Enter' && ev.key !== ' ') return;
      ev.preventDefault();
      if (!ev.repeat) onOpenTrends();
    };
    plotHost.onkeydown = activate;
    plotHost.setAttribute('aria-label', '打开趋势对比');
    if (metaEl) metaEl.removeAttribute('title');

    const todayStats = monitor.periods.today;
    const model = buildAreaSplineModel(monitor.daily_history, {
      days: 45,
      width: renderedWidth,
      height: 70,
      metric: 'tokens',
      liveTodayTokens: todayStats?.total_tokens ?? 0,
      liveTodayCostUsd: todayStats?.cost_usd ?? 0,
      todayKey: localTodayKey(),
    });

    if (model.maxValue <= 0 || !model.linePath) {
      if (metaEl) metaEl.textContent = '暂无走势';
      plotHost.append(mk('div', 'empty-quiet', '等待本机 AI 活跃数据生成近期走势曲线'));
      return;
    }

    const defaultMetaText = `峰值 ${formatCompactTokens(model.peakTokens)}`;
    if (metaEl) {
      metaEl.textContent = defaultMetaText;
      metaEl.title = model.peakDate ? `近 45 天单日峰值：${model.peakDate} (${formatExactNum(model.peakTokens)})` : '';
    }

    const svg = mkSvg('svg', {
      class: 'home-spline-svg',
      viewBox: `-4 0 ${model.width + 8} ${model.height + 4}`,
      width: '100%',
      height: '70',
      'aria-hidden': 'true',
    });

    const defs = mkSvg('defs', {});
    const grad = mkSvg('linearGradient', { id: 'lb-home-spline-grad', x1: '0', y1: '0', x2: '0', y2: '1' });
    grad.append(
      mkSvg('stop', { class: 'spline-grad-top', offset: '0' }),
      mkSvg('stop', { class: 'spline-grad-bottom', offset: '1' }),
    );
    defs.append(grad);
    svg.append(defs);

    svg.append(mkSvg('path', { class: 'home-spline-area', d: model.areaPath }));
    svg.append(mkSvg('path', { class: 'home-spline-stroke', d: model.linePath }));

    const hoverLine = mkSvg('line', {
      class: 'home-spline-cursor',
      x1: -20,
      y1: 2,
      x2: -20,
      y2: model.baselineY,
      opacity: '0',
    });
    const hoverDot = mkSvg('circle', {
      class: 'home-spline-dot',
      cx: -20,
      cy: -20,
      r: 3.2,
      opacity: '0',
    });
    svg.append(hoverLine, hoverDot);

    const readout = mk('div', 'spline-scrub-readout', '悬停查看每日明细 · 点击进入趋势视图');
    plotHost.append(svg, readout);

    if (datesEl && model.axisDates.length === 3) {
      for (const d of model.axisDates) {
        datesEl.append(mk('span', 'home-trend-date', d));
      }
    }

    let selected = -1;
    const plotLabel = '近 45 天走势，用左右方向键查看每日明细，回车打开趋势对比';
    plotHost.setAttribute('aria-label', plotLabel);
    const showDay = (idx: number) => {
      const pt = model.points[idx];
      if (!pt || idx === selected) return;
      selected = idx;
      hoverLine.setAttribute('x1', String(pt.x));
      hoverLine.setAttribute('x2', String(pt.x));
      hoverLine.setAttribute('opacity', '1');
      hoverDot.setAttribute('cx', String(pt.x));
      hoverDot.setAttribute('cy', String(pt.y));
      hoverDot.setAttribute('opacity', '1');

      const money = formatReadableMoneyFromUsd(pt.costUsd, currency, monitor.usd_to_cny);
      const toolHint = pt.topClientId ? ` · ${getVendorLabel(pt.topClientId)}` : '';
      readout.textContent = `${pt.date} · ${formatCompactTokens(pt.tokens)} · ${money}${toolHint}`;
      readout.classList.add('is-active');
      plotHost.setAttribute('aria-label', readout.textContent + '，回车打开趋势对比');
      if (metaEl) metaEl.textContent = `${shortDateMd(pt.date)} ${formatCompactTokens(pt.tokens)}`;
    };

    const onLeave = () => {
      if (selected < 0) return;
      selected = -1;
      plotHost.setAttribute('aria-label', plotLabel);
      hoverLine.setAttribute('opacity', '0');
      hoverDot.setAttribute('opacity', '0');
      readout.textContent = '悬停查看每日明细 · 点击进入趋势视图';
      readout.classList.remove('is-active');
      if (metaEl) metaEl.textContent = defaultMetaText;
    };

    plotHost.onmousemove = (ev) => {
      const rect = svg.getBoundingClientRect();
      if (rect.width <= 0) return;
      const ratio = Math.max(0, Math.min(1, (ev.clientX - rect.left) / rect.width));
      showDay(Math.round(ratio * (model.points.length - 1)));
    };
    plotHost.onkeydown = (ev) => {
      const last = model.points.length - 1;
      if (ev.key === 'Escape') return onLeave();
      if (ev.key === 'Home') showDay(0);
      else if (ev.key === 'End') showDay(last);
      else if (ev.key === 'ArrowLeft') showDay(selected < 0 ? last : Math.max(0, selected - 1));
      else if (ev.key === 'ArrowRight') showDay(Math.min(last, selected + 1));
      else return activate(ev);
      ev.preventDefault();
    };
    plotHost.onmouseleave = onLeave;
    plotHost.onblur = onLeave;
  };

  const measureW = () => Math.max(280, Math.round((plotHost.clientWidth || 332) - 16));
  const curW = measureW();
  renderInner(curW);
  bindDebouncedResize(plotHost, splineDisposers, 8, 90, measureW, curW, renderInner);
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
  const card = mk('div', 'cmp-card');

  const head = mk('div', 'cmp-head');
  head.append(mk('span', 'cmp-title', title));
  const badgeInfo = formatDeltaBadgeText(cmp.deltaPercent, cmp.previousLabel);
  const badge = mk('span', `delta-badge is-${badgeInfo.direction}`, badgeInfo.text || '—');
  badge.title = `费用变化：${formatSignedCostDiff(cmp.deltaCostUsd, currency, usdToCny)}`;
  head.append(badge);
  card.append(head);

  // Clear visual hierarchy: large primary tokens + crisp thousand-separated money
  const hero = mk('div', 'cmp-hero-row');
  hero.append(
    mk('span', 'cmp-hero-val', formatCompactTokens(cmp.currentTokens)),
    mk('span', 'cmp-hero-cost', formatReadableMoneyFromUsd(cmp.currentCostUsd, currency, usdToCny)),
  );
  card.append(hero);

  const maxTok = Math.max(1, cmp.currentTokens, cmp.previousTokens);
  const rows: Array<{ label: string; tokens: number; cost: number; isCurrent: boolean }> = [
    { label: cmp.currentLabel, tokens: cmp.currentTokens, cost: cmp.currentCostUsd, isCurrent: true },
    { label: cmp.previousLabel, tokens: cmp.previousTokens, cost: cmp.previousCostUsd, isCurrent: false },
  ];

  for (const r of rows) {
    const row = mk('div', 'cmp-bar-row');
    const top = mk('div', 'cmp-bar-top');
    const valStr = `${formatCompactTokens(r.tokens)} · ${formatReadableMoneyFromUsd(r.cost, currency, usdToCny)}`;
    top.append(
      mk('span', r.isCurrent ? 'cmp-row-lbl is-cur' : 'cmp-row-lbl', r.label),
      mk('span', 'cmp-row-val', valStr),
    );
    const track = mk('div', 'cmp-track');
    const fill = mk('div', r.isCurrent ? 'cmp-fill is-cur' : 'cmp-fill is-prev');
    const pct = r.tokens > 0 ? Math.max(4, Math.round((r.tokens / maxTok) * 100)) : 0;
    fill.style.width = `${pct}%`;
    track.append(fill);
    row.append(top, track);
    card.append(row);
  }

  const foot = mk('div', 'cmp-foot');
  const diffCostText = `费用差 ${formatSignedCostDiff(cmp.deltaCostUsd, currency, usdToCny)}`;
  const validObs = observedDays !== undefined ? observedDays : cmp.activeDays;
  let rightFoot =
    validObs > 0
      ? `日均 ${formatCompactTokens(cmp.currentTokens / validObs)} (${formatReadableMoneyFromUsd(cmp.currentCostUsd / validObs, currency, usdToCny)})`
      : '暂无有效观测';
  if (cmp.period === 'today') {
    if (cmp.previousTokens > 0) {
      const ratioPct = Math.round((cmp.currentTokens / cmp.previousTokens) * 100);
      rightFoot = ratioPct > 999 ? '相当于昨日 >10倍' : `相当于昨日 ${ratioPct}%`;
    } else {
      rightFoot = '昨日无记录';
    }
  }
  foot.append(
    mk('span', undefined, extraFooter ?? diffCostText),
    mk('span', undefined, rightFoot),
  );
  card.append(foot);
  return card;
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
  host.replaceChildren();

  const localDisposers: Array<() => void> = [];
  const todayStats = monitor.periods.today;
  const todayTok = todayStats?.total_tokens ?? 0;
  const todayCost = todayStats?.cost_usd ?? 0;
  const todayKey = localTodayKey();
  const usageState = resolveUsageViewState(monitor, 'all');
  const observedSet = buildObservedDateSet(monitor, todayKey);

  const toolbar = mk('div', 'subview-toolbar trend-single-toolbar');
  const rangeSeg = mkPillGroup(
    ([7, 14, 30, 90] as const).map((days) => ({ id: days, label: `${days}天` })),
    viewState.days,
    callbacks.onChangeDays,
    '趋势周期',
  );
  const controlsRight = mk('div', 'trend-toolbar-controls');
  const modeSeg = mkPillGroup(
    [
      { id: 'area' as const, label: '曲线均线' },
      { id: 'stacked' as const, label: '软件堆叠' },
    ],
    viewState.chartMode,
    callbacks.onChangeChartMode,
    '图表样式',
  );
  const metricSeg = mkPillGroup(
    [
      { id: 'tokens' as const, label: '用量' },
      { id: 'cost' as const, label: currency === 'CNY' ? '费用 ¥' : '费用 $' },
    ],
    viewState.metric,
    callbacks.onChangeMetric,
    '查看指标',
  );
  controlsRight.append(modeSeg, metricSeg);
  toolbar.append(rangeSeg, controlsRight);
  host.append(toolbar);
  localDisposers.push(
    attachSlidingIndicator(rangeSeg, '.period-pill', 'active'),
    attachSlidingIndicator(modeSeg, '.period-pill', 'active'),
    attachSlidingIndicator(metricSeg, '.period-pill', 'active'),
  );
  trendDisposers.set(host, () => {
    for (const d of localDisposers) d();
  });

  if (callbacks.workspaceLabel) {
    host.append(mk('div', 'subview-meta-strip', `当前工作区：${callbacks.workspaceLabel} · 近 ${viewState.days} 天`));
  }

  if (usageState.kind === 'loading' && !usageState.hasSnapshot) {
    const waitCard = mk('div', 'empty-card');
    waitCard.append(mk('span', undefined, '正在扫描本机 AI 用量，请稍候…'));
    host.append(waitCard);
    return;
  }

  if (usageState.kind === 'uncollected' || usageState.kind === 'error_no_snapshot') {
    const empty = mk('div', 'empty-card');
    empty.append(
      mk(
        'span',
        undefined,
        usageState.kind === 'error_no_snapshot'
          ? '本次扫描未完成，暂无可用的趋势历史快照'
          : '尚未采集本机 AI 用量，首次扫描后可查看走势、对比与峰值',
      ),
    );
    const scanBtn = mk('button', 'ctrl-btn ctrl-accent', usageState.kind === 'error_no_snapshot' ? '重试' : '立即扫描');
    scanBtn.type = 'button';
    scanBtn.addEventListener('click', () => callbacks.onForceScan());
    empty.append(scanBtn);
    host.append(empty);
    return;
  }

  if (usageState.kind === 'error_with_snapshot') {
    const notice = mk('div', 'monitor-status-bar is-offline');
    notice.append(mk('span', 'monitor-status-text', `上次采集于 ${formatSnapshotStamp(monitor.last_scan_ms)} · 本次刷新失败`));
    const retryBtn = mk('button', 'mini-link', '重新扫描');
    retryBtn.type = 'button';
    retryBtn.addEventListener('click', () => callbacks.onForceScan());
    notice.append(retryBtn);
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
  const readoutBar = mk('div', 'trend-readout-bar');
  const rLeft = mk('div', 'trend-readout-left');
  const rDate = mk('div', 'trend-readout-date');
  const rSub = mk('div', 'trend-readout-sub');
  rLeft.append(rDate, rSub);

  const rRight = mk('div', 'trend-readout-right');
  const rTokens = mk('div', 'trend-readout-tokens');
  const rMeta = mk('div', 'trend-readout-cost');
  rRight.append(rTokens, rMeta);
  readoutBar.append(rLeft, rRight);

  const rangeDelta = formatDeltaBadgeText(
    viewState.metric === 'cost' ? rangeCmp.costDeltaPercent : rangeCmp.deltaPercent,
    rangeCmp.previousLabel,
  );

  const setDefaultReadout = () => {
    rDate.textContent = `近 ${viewState.days} 天累计`;
    rSub.replaceChildren();
    const badge = mk('span', `delta-badge is-${rangeDelta.direction}`, rangeDelta.text || '平稳');
    rSub.append(badge);
    if (viewState.metric === 'cost') {
      rTokens.textContent = formatReadableMoneyFromUsd(rangeCmp.currentCostUsd, currency, monitor.usd_to_cny);
      rMeta.textContent = formatCompactTokens(rangeCmp.currentTokens);
    } else {
      rTokens.textContent = formatCompactTokens(rangeCmp.currentTokens);
      rMeta.textContent = formatReadableMoneyFromUsd(rangeCmp.currentCostUsd, currency, monitor.usd_to_cny);
    }
  };

  const setHoverReadout = (pt: RichTrendPoint) => {
    rDate.textContent = pt.date;
    rSub.replaceChildren();
    if (pt.topClientId) {
      const icon = createBrandIconElement(pt.topClientId, { size: 14 });
      rSub.append(icon, mk('span', undefined, `${getVendorLabel(pt.topClientId)} ${Math.round(pt.topClientShare * 100)}%`));
    } else if (pt.value > 0) {
      rSub.append(mk('span', undefined, '当日活跃'));
    } else if (observedSet.has(pt.date)) {
      rSub.append(mk('span', undefined, '已完成采集 · 无调用'));
    } else {
      rSub.append(mk('span', undefined, '该日无采集记录'));
    }

    const ma7Diff =
      pt.ma7 > 0 ? Math.round(((pt.value - pt.ma7) / pt.ma7) * 100) : null;
    const ma7Hint =
      ma7Diff !== null ? ` · 较均线 ${ma7Diff >= 0 ? '+' : ''}${ma7Diff}%` : '';

    if (viewState.metric === 'cost') {
      rTokens.textContent = formatReadableMoneyFromUsd(pt.costUsd, currency, monitor.usd_to_cny);
      rMeta.textContent = `${formatCompactTokens(pt.tokens)}${ma7Hint}`;
    } else {
      rTokens.textContent = formatCompactTokens(pt.tokens);
      rMeta.textContent = `${formatReadableMoneyFromUsd(pt.costUsd, currency, monitor.usd_to_cny)}${ma7Hint}`;
    }
  };

  setDefaultReadout();
  chartCard.append(readoutBar);
  const chartSlot = mk('div', 'trend-chart-slot');
  chartCard.append(chartSlot);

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

    if (chartModel.maxValue <= 0) {
      const zeroSvg = mkSvg('svg', {
        class: 'trend-svg',
        viewBox: `0 0 ${svgTotalWidth} ${chartModel.height + 6}`,
        width: '100%',
        height: '142',
        'aria-label': `近 ${viewState.days} 天零用量时间轴`,
      });
      zeroSvg.append(
        mkSvg('line', {
          class: 'trend-grid-line',
          x1: plotLeftOffset + 2,
          y1: baselineY.toFixed(1),
          x2: svgTotalWidth - rightPad,
          y2: baselineY.toFixed(1),
        }),
      );
      const zeroTick = mkSvg('text', {
        class: 'trend-axis-tick',
        x: plotLeftOffset - 4,
        y: (baselineY + 3).toFixed(1),
        'text-anchor': 'end',
      });
      zeroTick.textContent = '0';
      zeroSvg.append(zeroTick);
      const datesAxis = mk('div', 'trend-axis-dates');
      datesAxis.style.paddingLeft = `${plotLeftOffset}px`;
      datesAxis.style.paddingRight = `${rightPad}px`;
      datesAxis.append(
        mk('span', undefined, chartModel.axisStart),
        mk('span', undefined, chartModel.axisMid),
        mk('span', undefined, chartModel.axisEnd),
      );
      const note = mk('div', 'empty-quiet', `已完成采集 · 近 ${viewState.days} 天暂无调用`);
      chartSlot.append(zeroSvg, datesAxis, note);
      return;
    }

    const svg = mkSvg('svg', {
      class: 'trend-svg',
      viewBox: `0 0 ${svgTotalWidth} ${chartModel.height + 6}`,
      width: '100%',
      height: '142',
      tabindex: '0',
      role: 'slider',
      'aria-label': `近 ${viewState.days} 天趋势图，用左右方向键、Home 和 End 查看每日明细`,
      'aria-valuemin': '0',
      'aria-valuemax': String(Math.max(0, chartModel.points.length - 1)),
    });

    const formatTick = (v: number): string => {
      if (v <= 0) return '0';
      return viewState.metric === 'cost'
        ? formatReadableMoneyFromUsd(v, currency, monitor.usd_to_cny)
        : formatCompactTokens(v);
    };

    const gridRows: Array<{ y: number; label: string }> = [
      { y: padTop, label: formatTick(chartModel.yTicks[0]) },
      { y: midY, label: formatTick(chartModel.yTicks[1]) },
      { y: baselineY, label: '' },
    ];
    for (const gr of gridRows) {
      svg.append(
        mkSvg('line', {
          class: 'trend-grid-line',
          x1: plotLeftOffset + 2,
          y1: gr.y.toFixed(1),
          x2: svgTotalWidth - rightPad,
          y2: gr.y.toFixed(1),
        }),
      );
      if (gr.label) {
        const tick = mkSvg('text', {
          class: 'trend-axis-tick',
          x: plotLeftOffset - 4,
          y: (gr.y + 4).toFixed(1),
          'text-anchor': 'end',
        });
        tick.textContent = gr.label;
        svg.append(tick);
      }
    }

    const plotGroup = mkSvg('g', { transform: `translate(${plotLeftOffset}, 0)` });
    svg.append(plotGroup);

    const crosshair = mkSvg('line', {
      class: 'trend-crosshair',
      x1: -20,
      y1: padTop,
      x2: -20,
      y2: baselineY,
    });
    const hoverDot = mkSvg('circle', {
      class: 'trend-hover-dot',
      cx: -20,
      cy: -20,
      r: 4,
    });

    if (viewState.chartMode === 'area') {
      const cPal = getThemeChartPalette(isLightSurface());
      const defs = mkSvg('defs', {});
      const fillGrad = mkSvg('linearGradient', {
        id: 'lb-trend-area-grad',
        gradientUnits: 'userSpaceOnUse',
        x1: '0',
        y1: String(padTop),
        x2: '0',
        y2: String(baselineY),
      });
      fillGrad.append(
        mkSvg('stop', { offset: '0%', 'stop-color': cPal.peak, 'stop-opacity': '0.38' }),
        mkSvg('stop', { offset: '36%', 'stop-color': cPal.midHigh, 'stop-opacity': '0.24' }),
        mkSvg('stop', { offset: '72%', 'stop-color': cPal.midLow, 'stop-opacity': '0.11' }),
        mkSvg('stop', { offset: '100%', 'stop-color': cPal.low, 'stop-opacity': '0.01' }),
      );
      const lineGrad = mkSvg('linearGradient', {
        id: 'lb-trend-stroke-grad',
        gradientUnits: 'userSpaceOnUse',
        x1: '0',
        y1: String(padTop),
        x2: '0',
        y2: String(baselineY),
      });
      lineGrad.append(
        mkSvg('stop', { offset: '0%', 'stop-color': cPal.peak }),
        mkSvg('stop', { offset: '36%', 'stop-color': cPal.midHigh }),
        mkSvg('stop', { offset: '70%', 'stop-color': cPal.midLow }),
        mkSvg('stop', { offset: '100%', 'stop-color': cPal.low }),
      );
      defs.append(fillGrad, lineGrad);
      svg.append(defs);

      const hasUnobservedGaps = chartModel.points.some((pt) => !observedSet.has(pt.date));
      if (!hasUnobservedGaps) {
        if (chartModel.areaPath) {
          plotGroup.append(mkSvg('path', { class: 'trend-area-fill', d: chartModel.areaPath, fill: 'url(#lb-trend-area-grad)' }));
        }
        if (chartModel.ma7Path) {
          plotGroup.append(mkSvg('path', { class: 'trend-ma7-line', d: chartModel.ma7Path, stroke: cPal.ma }));
        }
        if (chartModel.linePath) {
          plotGroup.append(mkSvg('path', { class: 'trend-stroke', d: chartModel.linePath, stroke: 'url(#lb-trend-stroke-grad)' }));
        }
      } else {
        let segPts: RichTrendPoint[] = [];
        const flushSegment = () => {
          if (segPts.length === 0) return;
          if (segPts.length === 1) {
            plotGroup.append(
              mkSvg('circle', {
                cx: segPts[0].x.toFixed(1),
                cy: segPts[0].y.toFixed(1),
                r: 2.6,
                fill: cPal.midHigh,
              }),
            );
          } else {
            const lineD = segPts.map((p, k) => `${k === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ');
            const areaD = `${lineD} L${segPts[segPts.length - 1].x.toFixed(1)},${baselineY.toFixed(1)} L${segPts[0].x.toFixed(1)},${baselineY.toFixed(1)} Z`;
            plotGroup.append(mkSvg('path', { class: 'trend-area-fill', d: areaD, fill: 'url(#lb-trend-area-grad)' }));
            plotGroup.append(mkSvg('path', { class: 'trend-stroke', d: lineD, stroke: 'url(#lb-trend-stroke-grad)' }));
          }
          segPts = [];
        };
        for (const pt of chartModel.points) {
          if (observedSet.has(pt.date) || pt.value > 0) segPts.push(pt);
          else flushSegment();
        }
        flushSegment();
        if (chartModel.ma7Path) {
          plotGroup.append(mkSvg('path', { class: 'trend-ma7-line', d: chartModel.ma7Path, stroke: cPal.ma }));
        }
      }

      if (chartModel.peakPoint) {
        plotGroup.append(
          mkSvg('circle', {
            class: 'trend-peak-dot',
            cx: chartModel.peakPoint.x,
            cy: chartModel.peakPoint.y,
            r: 3.6,
            fill: cPal.peak,
          }),
        );
      }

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
            plotGroup.append(
              mkSvg('line', {
                class: `spark-zero${i === count - 1 ? ' is-last' : ''}`,
                x1: x.toFixed(1),
                y1: baselineY,
                x2: (x + barW).toFixed(1),
                y2: baselineY,
              }),
            );
          }
        } else if (pt.segments.length === 0) {
          plotGroup.append(
            mkSvg('rect', {
              class: 'trend-stack-bar',
              x: x.toFixed(1),
              y: (baselineY - Math.max(2, totalH)).toFixed(1),
              width: barW.toFixed(1),
              height: Math.max(2, totalH).toFixed(1),
              rx: Math.min(2.5, barW / 2).toFixed(1),
              fill: 'var(--accent)',
            }),
          );
        } else {
          let curBottom = baselineY;
          for (let sIdx = 0; sIdx < pt.segments.length; sIdx += 1) {
            const seg = pt.segments[sIdx];
            const segH = Math.max(1.2, totalH * seg.share);
            const segY = Math.max(padTop, curBottom - segH);
            const drawH = Math.max(1, curBottom - segY);
            const isTopSeg = sIdx === pt.segments.length - 1;
            plotGroup.append(
              mkSvg('rect', {
                class: 'trend-stack-bar',
                x: x.toFixed(1),
                y: segY.toFixed(1),
                width: barW.toFixed(1),
                height: drawH.toFixed(1),
                rx: isTopSeg ? Math.min(2.2, barW / 2).toFixed(1) : 0,
                fill: getVendorColor(seg.clientId),
              }),
            );
            curBottom = segY;
          }
        }

        const hit = mkSvg('rect', {
          class: 'spark-hit',
          x: Math.max(0, x - offsetX).toFixed(1),
          y: padTop,
          width: slotW.toFixed(1),
          height: innerH,
        });
        hit.addEventListener('mouseenter', () => showPointAt(i));
        hit.addEventListener('click', () => callbacks.onOpenWideDashboard());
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
      crosshair.setAttribute('x1', String(pt.x));
      crosshair.setAttribute('x2', String(pt.x));
      crosshair.classList.add('is-active');
      if (viewState.chartMode === 'area') {
        hoverDot.setAttribute('cx', String(pt.x));
        hoverDot.setAttribute('cy', String(pt.y));
        hoverDot.classList.add('is-active');
      }
      setHoverReadout(pt);
      svg.setAttribute('aria-valuenow', String(clampedIdx));
      svg.setAttribute('aria-valuetext', `${pt.date} ${rTokens.textContent ?? ''}`);
    };

    if (viewState.chartMode === 'area') {
      svg.addEventListener('mousemove', (ev) => {
        const rect = svg.getBoundingClientRect();
        if (rect.width <= 0 || chartModel.points.length === 0) return;
        const svgX = ((ev.clientX - rect.left) / rect.width) * svgTotalWidth;
        const innerSpan = Math.max(1, plotModelWidth - 8);
        const ratio = Math.max(0, Math.min(1, (svgX - plotLeftOffset - 4) / innerSpan));
        showPointAt(Math.round(ratio * (chartModel.points.length - 1)));
      });
      svg.addEventListener('click', () => callbacks.onOpenWideDashboard());
    }
    svg.addEventListener('mouseleave', clearHover);
    svg.addEventListener('blur', clearHover);
    svg.addEventListener('keydown', (ev) => {
      const last = chartModel.points.length - 1;
      if (last < 0) return;
      if (ev.key === 'Escape') {
        clearHover();
        return;
      }
      const nextIdx =
        ev.key === 'Home'
          ? 0
          : ev.key === 'End'
            ? last
            : ev.key === 'ArrowLeft'
              ? (activeIdx < 0 ? last : Math.max(0, activeIdx - 1))
              : ev.key === 'ArrowRight'
                ? (activeIdx < 0 ? 0 : Math.min(last, activeIdx + 1))
                : -1;
      if (nextIdx < 0) return;
      ev.preventDefault();
      showPointAt(nextIdx);
    });

    const datesAxis = mk('div', 'trend-axis-dates');
    datesAxis.style.paddingLeft = `${plotLeftOffset}px`;
    datesAxis.style.paddingRight = `${rightPad}px`;
    datesAxis.append(
      mk('span', undefined, chartModel.axisStart),
      mk('span', undefined, chartModel.axisMid),
      mk('span', undefined, chartModel.axisEnd),
    );

    const legendRow = mk('div', 'trend-legend-row');
    if (viewState.chartMode === 'area') {
      const lGrp = mk('div', 'trend-legend-group');
      const it1 = mk('span', 'trend-legend-item');
      it1.append(mk('span', 'trend-legend-line'), mk('span', undefined, '每日走势'));
      const it2 = mk('span', 'trend-legend-item');
      it2.append(mk('span', 'trend-legend-dash'), mk('span', undefined, '7 日均线'));
      lGrp.append(it1, it2);
      const peakLbl = chartModel.peakPoint
        ? `峰值 ${formatTick(chartModel.peakPoint.value)} (${shortDateMd(chartModel.peakPoint.date)})`
        : '';
      legendRow.append(lGrp, mk('span', undefined, peakLbl));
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
      const topClients = [...clientTotals.entries()]
        .sort((a, b) => b[1] - a[1])
        .slice(0, 4);
      const lGrp = mk('div', 'trend-legend-group');
      for (const [cid, val] of topClients) {
        const item = mk('span', 'trend-legend-item');
        const sw = mk('span', 'trend-legend-swatch');
        sw.style.background = getVendorColor(cid);
        const pct = rangeSum > 0 ? Math.round((val / rangeSum) * 100) : 0;
        item.append(sw, mk('span', undefined, `${getVendorLabel(cid)} ${pct}%`));
        lGrp.append(item);
      }
      legendRow.append(lGrp);
    }

    chartSlot.append(svg, datesAxis, legendRow);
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

  // Breathable 2-Row Peak Days TOP 5
  const peakCard = mk('section', 'cmp-card');
  const peakHead = mk('div', 'cmp-head');
  peakHead.append(
    mk('span', 'cmp-title', '近 30 天单日峰值 TOP 5'),
    mk('span', 'module-meta', `${matrix.topPeakDays.length} 天上榜`),
  );
  peakCard.append(peakHead);

  const peakMax = Math.max(1, matrix.topPeakDays[0].tokens);
  const peakList = mk('div', 'peak-list');
  matrix.topPeakDays.forEach((day, idx) => {
    const row = mk('div', 'peak-row');

    const top = mk('div', 'peak-top');
    const left = mk('div', 'bd-name');
    const clientTag = mk('span', 'peak-client');
    const cIcon = createBrandIconElement(day.topClientId, { label: day.topClientLabel, size: 14 });
    clientTag.append(cIcon, mk('span', undefined, `${day.topClientLabel} ${Math.round(day.topClientShare * 100)}%`));
    left.append(mk('span', 'peak-rank', `#${idx + 1}`), mk('span', 'peak-date', day.date), clientTag);
    top.append(left, mk('span', 'peak-val', formatCompactTokens(day.tokens)));

    const bottom = mk('div', 'peak-bottom');
    const track = mk('div', 'peak-bar');
    const fill = mk('div', 'peak-bar-fill');
    const peakRatio = day.tokens / peakMax;
    fill.style.width = `${Math.max(5, Math.round(peakRatio * 100))}%`;
    fill.style.background = getUsageIntensityGradient(peakRatio, isLightSurface(), day.tokens, 'today');
    track.append(fill);
    bottom.append(
      track,
      mk('span', 'peak-cost', formatReadableMoneyFromUsd(day.costUsd, currency, monitor.usd_to_cny)),
    );

    row.append(top, bottom);
    peakList.append(row);
  });
  peakCard.append(peakList);
  host.append(peakCard);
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
  host.append(
    buildQuickPeriodToolbar(
      period,
      viewState.sortBy,
      callbacks.onChangePeriod,
      callbacks.onChangeSort,
      callbacks.onOpenWideDashboard,
    ),
  );

  host.append(
    mk(
      'div',
      'subview-meta-strip',
      `${getUsagePeriodLabel(period)} · ${stats.clients.length} 款软件 · ${stats.models.length} 个模型 · ${formatCompactTokens(stats.total_tokens)} (${formatReadableMoneyFromUsd(stats.cost_usd, currency, monitor.usd_to_cny)})`,
    ),
  );

  const clients = [...stats.clients].sort((a, b) =>
    viewState.sortBy === 'cost'
      ? b.cost_usd - a.cost_usd || b.total_tokens - a.total_tokens
      : b.total_tokens - a.total_tokens || b.cost_usd - a.cost_usd,
  );
  if (clients.length === 0) {
    host.append(mk('div', 'empty-quiet', `${getUsagePeriodLabel(period)}暂无软件使用记录`));
    return;
  }

  const maxMetric = Math.max(
    1,
    ...clients.map((c) => (viewState.sortBy === 'cost' ? c.cost_usd : c.total_tokens)),
  );
  const totalMetric = Math.max(1, viewState.sortBy === 'cost' ? stats.cost_usd : stats.total_tokens);

  const list = mk('div', 'clients-list');
  for (const client of clients) {
    const isExp = resolveDeepItemExpanded(
      client.id,
      clients.length,
      viewState.expandedToolId,
      viewState.collapsedToolIds,
    );
    const color = getVendorColor(client.id);
    const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
    row.setAttribute('aria-expanded', String(isExp));
    const head = mk('div', 'bd-head');

    const left = mk('div', 'bd-name');
    const icon = createBrandIconElement(client.id, { label: client.label, size: 20 });
    const title = mk('span', 'bd-title', client.label || getVendorLabel(client.id));
    title.title = `${client.label} (${client.id})`;
    left.append(icon, title);
    if (client.models.length > 0) left.append(mk('span', 'bd-raw', `${client.models.length}模型`));

    const curMetric = viewState.sortBy === 'cost' ? client.cost_usd : client.total_tokens;
    const sharePct = Math.round((curMetric / totalMetric) * 100);
    const metrics = mk('div', 'bd-metrics');
    metrics.append(
      mk('span', 'bd-val', formatCompactTokens(client.total_tokens)),
      mk('span', 'bd-sub', `${formatReadableMoneyFromUsd(client.cost_usd, currency, monitor.usd_to_cny)} · ${sharePct}%`),
    );
    head.append(left, metrics);

    const bar = mk('div', 'bar');
    const fill = mk('div', 'bar-fill');
    fill.style.setProperty('--bar-scale', String(Math.max(0.03, curMetric / maxMetric)));
    fill.style.background = getUsageIntensityGradient(curMetric / totalMetric, isLightSurface(), client.total_tokens, period);
    bar.append(fill);

    const acc = mk('div', 'row-accordion');
    const inner = mk('div', 'row-accordion-inner');
    const content = mk('div', 'acc-content');

    appendTokenSplitRail(content, color, computeToolTokenSplit(client));
    renderModelSubRows(
      content,
      client.models,
      currency,
      monitor.usd_to_cny,
      10,
      (m) => `${m.provider} / ${m.model} (${m.message_count} 次调用)`,
      true,
    );

    inner.append(content);
    acc.append(inner);
    row.append(head, bar, acc);
    row.addEventListener('click', () => callbacks.onToggleExpand(client.id));
    list.append(row);
  }
  host.append(list);
}

/**
 * Renders the dedicated in-panel "项目" (Projects) view faithfully mirroring Token-Monitor's
 * multi-client proportional gradient bars, session counts, and drill-down breakdown.
 */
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

  host.append(
    buildQuickPeriodToolbar(
      period,
      viewState.sortBy,
      callbacks.onChangePeriod,
      callbacks.onChangeSort,
      callbacks.onOpenWideDashboard,
    ),
  );

  const totalSessions = rawProjects.reduce((s, p) => s + p.session_count, 0);
  const projTotalTok = rawProjects.reduce((s, p) => s + p.total_tokens, 0);
  const projTotalCost = rawProjects.reduce((s, p) => s + p.cost_usd, 0);

  host.append(
    mk(
      'div',
      'subview-meta-strip',
      `${getUsagePeriodLabel(period)} · ${rawProjects.length} 个项目 · ${totalSessions} 次对话 · ${formatCompactTokens(projTotalTok)} (${formatReadableMoneyFromUsd(projTotalCost, currency, monitor.usd_to_cny)})`,
    ),
  );

  if (rawProjects.length === 0) {
    const empty = mk('div', 'empty-card');
    empty.append(mk('span', undefined, `${getUsagePeriodLabel(period)}暂未归类到具体项目目录`));
    const scanBtn = mk('button', 'ctrl-btn ctrl-accent', '立即扫描');
    scanBtn.type = 'button';
    scanBtn.addEventListener('click', () => callbacks.onForceScan());
    empty.append(scanBtn);
    host.append(empty);
    return;
  }

  const projects = [...rawProjects].sort((a, b) =>
    viewState.sortBy === 'cost'
      ? b.cost_usd - a.cost_usd || b.total_tokens - a.total_tokens
      : b.total_tokens - a.total_tokens || b.cost_usd - a.cost_usd,
  );
  const maxMetric = Math.max(
    1,
    ...projects.map((p) => (viewState.sortBy === 'cost' ? p.cost_usd : p.total_tokens)),
  );
  const totalMetric = Math.max(1, viewState.sortBy === 'cost' ? projTotalCost : projTotalTok);

  const list = mk('div', 'clients-list');
  for (const project of projects) {
    const isExp = resolveDeepItemExpanded(
      project.key,
      projects.length,
      viewState.expandedProjectKey,
      viewState.collapsedProjectKeys,
    );
    const primaryColor = project.clients[0] ? getVendorColor(project.clients[0].id) : 'var(--accent)';
    const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
    row.setAttribute('aria-expanded', String(isExp));
    const head = mk('div', 'bd-head');

    const left = mk('div', 'bd-name');
    const wsInfo = formatWorkspaceProjectName(project.key, project.label, project.path);
    const icon = createBrandIconElement(project.clients[0]?.id, { label: wsInfo.label, size: 18 });
    const title = mk('span', 'bd-title', wsInfo.label);
    title.title = wsInfo.fullPath;
    left.append(icon, title);
    if (project.session_count > 0) {
      left.append(mk('span', 'bd-raw', `${project.session_count}对话`));
    }

    const curMetric = viewState.sortBy === 'cost' ? project.cost_usd : project.total_tokens;
    const sharePct = Math.round((curMetric / totalMetric) * 100);
    const metrics = mk('div', 'bd-metrics');
    metrics.append(
      mk('span', 'bd-val', formatCompactTokens(project.total_tokens)),
      mk('span', 'bd-sub', `${formatReadableMoneyFromUsd(project.cost_usd, currency, monitor.usd_to_cny)} · ${sharePct}%`),
    );
    head.append(left, metrics);

    const bar = mk('div', 'bar');
    const fill = mk('div', 'bar-fill');
    fill.style.setProperty('--bar-scale', String(Math.max(0.03, curMetric / maxMetric)));
    fill.style.background = getUsageIntensityGradient(curMetric / totalMetric, isLightSurface(), project.total_tokens, period);
    bar.append(fill);

    // Accordion details: path + software share chips + vertical-rail cache split + top 8 models
    const acc = mk('div', 'row-accordion');
    const inner = mk('div', 'row-accordion-inner');
    const content = mk('div', 'acc-content');

    if (project.path && !wsInfo.isUnassigned) {
      const pathEl = mk('div', 'project-path-sub', wsInfo.fullPath);
      pathEl.title = wsInfo.fullPath;
      content.append(pathEl);
    }

    if (project.clients.length > 0) {
      const cStrip = mk('div', 'project-clients-strip');
      for (const c of project.clients) {
        const chip = mk('span', 'project-client-chip');
        const cIcon = createBrandIconElement(c.id, { label: c.label, size: 14 });
        const cPct = project.total_tokens > 0 ? Math.round((c.total_tokens / project.total_tokens) * 100) : 0;
        chip.append(cIcon, mk('span', undefined, `${c.label || getVendorLabel(c.id)} ${cPct}%`));
        cStrip.append(chip);
      }
      content.append(cStrip);
    }

    appendTokenSplitRail(content, primaryColor, computeToolTokenSplit(project));
    renderModelSubRows(
      content,
      project.models,
      currency,
      monitor.usd_to_cny,
      8,
      (m) => `${getVendorLabel(m.client_id)} · ${m.provider}/${m.model}`,
    );

    inner.append(content);
    acc.append(inner);
    row.append(head, bar, acc);
    row.addEventListener('click', () => callbacks.onToggleExpand(project.key));
    list.append(row);
  }
  host.append(list);
}

/**
 * Renders the dedicated in-panel "模型" (Models) cross-tool ranking view.
 */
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
  host.append(
    buildQuickPeriodToolbar(
      period,
      viewState.sortBy,
      callbacks.onChangePeriod,
      callbacks.onChangeSort,
      callbacks.onOpenWideDashboard,
    ),
  );

  host.append(
    mk(
      'div',
      'subview-meta-strip',
      `${getUsagePeriodLabel(period)} · ${stats.models.length} 个模型 · ${formatCompactTokens(stats.total_tokens)} (${formatReadableMoneyFromUsd(stats.cost_usd, currency, monitor.usd_to_cny)})`,
    ),
  );

  const models = [...stats.models].sort((a, b) =>
    viewState.sortBy === 'cost'
      ? b.cost_usd - a.cost_usd || b.total_tokens - a.total_tokens
      : b.total_tokens - a.total_tokens || b.cost_usd - a.cost_usd,
  );
  if (models.length === 0) {
    host.append(mk('div', 'empty-quiet', `${getUsagePeriodLabel(period)}暂无模型记录`));
    return;
  }

  const maxM = Math.max(
    1,
    ...models.map((m) => (viewState.sortBy === 'cost' ? m.cost_usd : m.total_tokens)),
  );
  const totalM = Math.max(1, viewState.sortBy === 'cost' ? stats.cost_usd : stats.total_tokens);
  const list = mk('div', 'clients-list');

  for (const m of models.slice(0, 28)) {
    const curVal = viewState.sortBy === 'cost' ? m.cost_usd : m.total_tokens;
    const pct = Math.round((curVal / totalM) * 100);
    const row = mk('div', 'bd-row model-rank-row');
    const head = mk('div', 'bd-head');

    const left = mk('div', 'bd-name');
    const icon = createBrandIconElement(m.model, { provider: m.provider, label: m.model, size: 18 });
    const title = mk('span', 'bd-title', middleEllipsisModel(m.model, 24));
    title.title = `${getVendorLabel(m.client_id)} · ${m.provider}/${m.model}\n输入 ${formatExactNum(m.input_tokens)} · 缓存 ${formatExactNum(m.cache_read_tokens)} · 输出 ${formatExactNum(m.output_tokens)}`;
    left.append(icon, title, mk('span', 'bd-raw', getVendorLabel(m.client_id)));

    const metrics = mk('div', 'bd-metrics');
    metrics.append(
      mk('span', 'bd-val', formatCompactTokens(m.total_tokens)),
      mk('span', 'bd-sub', `${formatReadableMoneyFromUsd(m.cost_usd, currency, monitor.usd_to_cny)} · ${pct}%`),
    );
    head.append(left, metrics);

    const bar = mk('div', 'bar');
    const fill = mk('div', 'bar-fill');
    fill.style.setProperty('--bar-scale', String(Math.max(0.03, curVal / maxM)));
    fill.style.background = getUsageIntensityGradient(curVal / totalM, isLightSurface(), m.total_tokens, period);
    bar.append(fill);

    const hitPct = Math.round(computeCacheHitRate(m));
    const speedPart = m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
    const subMeta = mk('div', 'model-rank-sub');
    subMeta.append(mk('span', undefined, `${m.message_count} 次调用 · 缓存命中 ${hitPct}%${speedPart}`));
    const isInternalBridge = m.client_id === 'lingoball' || m.model === 'mcp-bridge';
    if (callbacks.onOpenFingerprint && !isInternalBridge) {
      const fpBtn = mk('button', 'model-fp-btn', '模型验真 ↗');
      fpBtn.type = 'button';
      fpBtn.title = `前往用量统计对「${m.model}」进行模型验真`;
      fpBtn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        callbacks.onOpenFingerprint?.(m.model, m.provider);
      });
      subMeta.append(fpBtn);
    }

    row.append(head, bar, subMeta);
    list.append(row);
  }
  host.append(list);
}
