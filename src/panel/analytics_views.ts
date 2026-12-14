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

export interface TrendsViewState {
  days: 7 | 14 | 30 | 90;
  metric: TrendMetric;
  chartMode: 'area' | 'stacked';
}

export interface ToolsViewState {
  sortBy: 'tokens' | 'cost';
  expandedToolId: string | null;
}

export interface ProjectsViewState {
  sortBy: 'tokens' | 'cost';
  expandedProjectKey: string | null;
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
    rail.appendChild(line);
  };
  addSplitLine('输入（已缓存）', `${split.cacheHitPct}%`, split.cacheReadTokens);
  addSplitLine('输入（新读取）', `${split.cacheMissPct}%`, split.cacheMissTokens);
  addSplitLine('AI 回答', '', split.outputTokens);
  if (split.reasoningTokens > 0) {
    addSplitLine('深度思考', '', split.reasoningTokens);
  }
  container.appendChild(rail);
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
    wrap.appendChild(row);
  }
  container.appendChild(wrap);
}

function mkPillGroup<T extends string | number>(
  items: ReadonlyArray<{ id: T; label: string }>,
  active: T,
  onSelect: (id: T) => void,
): HTMLElement {
  const seg = mk('div', 'period-pills');
  for (const it of items) {
    const b = mk('button', `period-pill${active === it.id ? ' active' : ''}`, it.label);
    b.type = 'button';
    b.addEventListener('click', () => onSelect(it.id));
    seg.appendChild(b);
  }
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
      plotHost.appendChild(mk('div', 'empty-quiet', '等待本机 AI 活跃数据生成近期走势曲线'));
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
    defs.appendChild(grad);
    svg.appendChild(defs);

    svg.appendChild(mkSvg('path', { class: 'home-spline-area', d: model.areaPath }));
    svg.appendChild(mkSvg('path', { class: 'home-spline-stroke', d: model.linePath }));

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
        datesEl.appendChild(mk('span', 'home-trend-date', d));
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

function buildCompareCard(
  title: string,
  cmp: PeriodComparison,
  currency: CurrencyCode,
  usdToCny: number,
  extraFooter?: string,
): HTMLElement {
  const card = mk('div', 'cmp-card');

  const head = mk('div', 'cmp-head');
  head.appendChild(mk('span', 'cmp-title', title));
  const badgeInfo = formatDeltaBadgeText(cmp.deltaPercent, cmp.previousLabel);
  const badge = mk('span', `delta-badge is-${badgeInfo.direction}`, badgeInfo.text || '—');
  badge.title = `费用变化：${formatSignedCostDiff(cmp.deltaCostUsd, currency, usdToCny)}`;
  head.appendChild(badge);
  card.appendChild(head);

  // Clear visual hierarchy: large primary tokens + crisp thousand-separated money
  const hero = mk('div', 'cmp-hero-row');
  hero.append(
    mk('span', 'cmp-hero-val', formatCompactTokens(cmp.currentTokens)),
    mk('span', 'cmp-hero-cost', formatReadableMoneyFromUsd(cmp.currentCostUsd, currency, usdToCny)),
  );
  card.appendChild(hero);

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
    track.appendChild(fill);
    row.append(top, track);
    card.appendChild(row);
  }

  const foot = mk('div', 'cmp-foot');
  const diffCostText = `费用差 ${formatSignedCostDiff(cmp.deltaCostUsd, currency, usdToCny)}`;
  let rightFoot = `日均 ${formatCompactTokens(cmp.dailyAvgTokens)} (${formatReadableMoneyFromUsd(cmp.dailyAvgCostUsd, currency, usdToCny)})`;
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
  card.appendChild(foot);
  return card;
}

/**
 * Renders the upgraded in-panel "趋势" view:
 * - Dual-mode interactive chart ("曲线均线" Area+MA7+Crosshair vs "软件堆叠" multi-vendor stacked bars)
 * - Breathable high-contrast period comparison cards with thousand-separated currency
 * - Clean 2-row Peak Top 5 leaderboard
 */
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

  const toolbar = mk('div', 'subview-toolbar trend-single-toolbar');
  const rangeSeg = mkPillGroup(
    ([7, 14, 30, 90] as const).map((days) => ({ id: days, label: `${days}天` })),
    viewState.days,
    callbacks.onChangeDays,
  );
  const controlsRight = mk('div', 'trend-toolbar-controls');
  const modeSeg = mkPillGroup(
    [
      { id: 'area' as const, label: '曲线均线' },
      { id: 'stacked' as const, label: '软件堆叠' },
    ],
    viewState.chartMode,
    callbacks.onChangeChartMode,
  );
  const metricSeg = mkPillGroup(
    [
      { id: 'tokens' as const, label: '用量' },
      { id: 'cost' as const, label: currency === 'CNY' ? '费用 ¥' : '费用 $' },
    ],
    viewState.metric,
    callbacks.onChangeMetric,
  );
  controlsRight.append(modeSeg, metricSeg);
  toolbar.append(rangeSeg, controlsRight);
  host.appendChild(toolbar);
  localDisposers.push(
    attachSlidingIndicator(rangeSeg, '.period-pill', 'active'),
    attachSlidingIndicator(modeSeg, '.period-pill', 'active'),
    attachSlidingIndicator(metricSeg, '.period-pill', 'active'),
  );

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
  let renderedPlotWidth = measurePlotWidth();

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
    rSub.appendChild(badge);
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
    } else {
      rSub.append(mk('span', undefined, pt.value > 0 ? '当日活跃' : '无消耗记录'));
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
  chartCard.appendChild(readoutBar);
  const chartSlot = mk('div', 'trend-chart-slot');
  chartCard.appendChild(chartSlot);

  const drawTrendPlot = (plotModelWidth: number) => {
    chartSlot.replaceChildren();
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

    if (chartModel.maxValue <= 0) {
      const empty = mk('div', 'empty-card');
      empty.append(mk('span', undefined, `近 ${viewState.days} 天暂无消耗记录`));
      const scanBtn = mk('button', 'ctrl-btn ctrl-accent', '立即扫描');
      scanBtn.type = 'button';
      scanBtn.addEventListener('click', () => callbacks.onForceScan());
      empty.appendChild(scanBtn);
      chartSlot.appendChild(empty);
      return;
    }

    const svg = mkSvg('svg', {
      class: 'trend-svg',
      viewBox: `0 0 ${svgTotalWidth} ${chartModel.height + 6}`,
      width: '100%',
      height: '142',
    });

    const formatTick = (v: number): string => {
      if (v <= 0) return '0';
      return viewState.metric === 'cost'
        ? formatReadableMoneyFromUsd(v, currency, monitor.usd_to_cny)
        : formatCompactTokens(v);
    };

    const padTop = 14;
    const baselineY = chartModel.height - 4;
    const midY = (padTop + baselineY) / 2;
    const gridRows: Array<{ y: number; label: string }> = [
      { y: padTop, label: formatTick(chartModel.yTicks[0]) },
      { y: midY, label: formatTick(chartModel.yTicks[1]) },
      { y: baselineY, label: '' },
    ];
    for (const gr of gridRows) {
      svg.appendChild(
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
        svg.appendChild(tick);
      }
    }

    const plotGroup = mkSvg('g', { transform: `translate(${plotLeftOffset}, 0)` });
    svg.appendChild(plotGroup);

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
      svg.appendChild(defs);

      if (chartModel.areaPath) {
        plotGroup.appendChild(mkSvg('path', { class: 'trend-area-fill', d: chartModel.areaPath, fill: 'url(#lb-trend-area-grad)' }));
      }
      if (chartModel.ma7Path) {
        plotGroup.appendChild(mkSvg('path', { class: 'trend-ma7-line', d: chartModel.ma7Path, stroke: cPal.ma }));
      }
      if (chartModel.linePath) {
        plotGroup.appendChild(mkSvg('path', { class: 'trend-stroke', d: chartModel.linePath, stroke: 'url(#lb-trend-stroke-grad)' }));
      }
      if (chartModel.peakPoint) {
        plotGroup.appendChild(
          mkSvg('circle', {
            class: 'trend-peak-dot',
            cx: chartModel.peakPoint.x,
            cy: chartModel.peakPoint.y,
            r: 3.6,
            fill: cPal.peak,
          }),
        );
      }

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
      plotGroup.append(crosshair, hoverDot);

      svg.addEventListener('mousemove', (ev) => {
        const rect = svg.getBoundingClientRect();
        if (rect.width <= 0 || chartModel.points.length === 0) return;
        const svgX = ((ev.clientX - rect.left) / rect.width) * svgTotalWidth;
        const innerSpan = Math.max(1, plotModelWidth - 8);
        const ratio = Math.max(0, Math.min(1, (svgX - plotLeftOffset - 4) / innerSpan));
        const idx = Math.round(ratio * (chartModel.points.length - 1));
        const pt = chartModel.points[idx];
        if (!pt) return;
        crosshair.setAttribute('x1', String(pt.x));
        crosshair.setAttribute('x2', String(pt.x));
        crosshair.classList.add('is-active');
        hoverDot.setAttribute('cx', String(pt.x));
        hoverDot.setAttribute('cy', String(pt.y));
        hoverDot.classList.add('is-active');
        setHoverReadout(pt);
      });
      svg.addEventListener('mouseleave', () => {
        crosshair.classList.remove('is-active');
        hoverDot.classList.remove('is-active');
        setDefaultReadout();
      });
      svg.addEventListener('click', () => callbacks.onOpenWideDashboard());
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
          plotGroup.appendChild(
            mkSvg('line', {
              class: `spark-zero${i === count - 1 ? ' is-last' : ''}`,
              x1: x.toFixed(1),
              y1: baselineY,
              x2: (x + barW).toFixed(1),
              y2: baselineY,
            }),
          );
        } else if (pt.segments.length === 0) {
          plotGroup.appendChild(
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
            plotGroup.appendChild(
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
        hit.addEventListener('mouseenter', () => setHoverReadout(pt));
        hit.addEventListener('click', () => callbacks.onOpenWideDashboard());
        plotGroup.appendChild(hit);
      }
      svg.addEventListener('mouseleave', () => setDefaultReadout());
    }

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
        lGrp.appendChild(item);
      }
      legendRow.appendChild(lGrp);
    }

    chartSlot.append(svg, datesAxis, legendRow);
  };

  drawTrendPlot(renderedPlotWidth);
  host.appendChild(chartCard);
  bindDebouncedResize(host, trendDisposers, 6, 75, measurePlotWidth, renderedPlotWidth, drawTrendPlot, localDisposers);

  // 3 Breathable Period Comparison Cards
  const matrix = computeComparisonMatrix(monitor.daily_history, todayTok, todayCost, todayKey);
  const cmpGrid = mk('div', 'cmp-stack');
  cmpGrid.appendChild(
    buildCompareCard('今日 vs 昨日', matrix.todayVsYesterday, currency, monitor.usd_to_cny),
  );
  cmpGrid.appendChild(
    buildCompareCard('近 7 天 vs 前 7 天', matrix.last7VsPrev7, currency, monitor.usd_to_cny),
  );
  const projText =
    matrix.monthVsLastMonth.projectedMonthCostUsd !== null
      ? `月底预估 ${formatReadableMoneyFromUsd(matrix.monthVsLastMonth.projectedMonthCostUsd, currency, monitor.usd_to_cny)}`
      : undefined;
  cmpGrid.appendChild(
    buildCompareCard('本月 vs 上月', matrix.monthVsLastMonth, currency, monitor.usd_to_cny, projText),
  );
  host.appendChild(cmpGrid);

  // Breathable 2-Row Peak Days TOP 5
  const peakCard = mk('section', 'cmp-card');
  const peakHead = mk('div', 'cmp-head');
  peakHead.append(
    mk('span', 'cmp-title', '近 30 天单日峰值 TOP 5'),
    mk('span', 'module-meta', `${matrix.topPeakDays.length} 天上榜`),
  );
  peakCard.appendChild(peakHead);

  if (matrix.topPeakDays.length === 0) {
    peakCard.appendChild(mk('div', 'empty-quiet', '近 30 天暂无单日峰值数据'));
  } else {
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
      track.appendChild(fill);
      bottom.append(
        track,
        mk('span', 'peak-cost', formatReadableMoneyFromUsd(day.costUsd, currency, monitor.usd_to_cny)),
      );

      row.append(top, bottom);
      peakList.appendChild(row);
    });
    peakCard.appendChild(peakList);
  }
  host.appendChild(peakCard);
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
  host.appendChild(
    buildQuickPeriodToolbar(
      period,
      viewState.sortBy,
      callbacks.onChangePeriod,
      callbacks.onChangeSort,
      callbacks.onOpenWideDashboard,
    ),
  );

  host.appendChild(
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
    host.appendChild(mk('div', 'empty-quiet', `${getUsagePeriodLabel(period)}暂无软件使用记录`));
    return;
  }

  const maxMetric = Math.max(
    1,
    ...clients.map((c) => (viewState.sortBy === 'cost' ? c.cost_usd : c.total_tokens)),
  );
  const totalMetric = Math.max(1, viewState.sortBy === 'cost' ? stats.cost_usd : stats.total_tokens);

  const list = mk('div', 'clients-list');
  for (const client of clients) {
    const isExp = viewState.expandedToolId === client.id;
    const color = getVendorColor(client.id);
    const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
    const head = mk('div', 'bd-head');

    const left = mk('div', 'bd-name');
    const icon = createBrandIconElement(client.id, { label: client.label, size: 20 });
    const title = mk('span', 'bd-title', client.label || getVendorLabel(client.id));
    title.title = `${client.label} (${client.id})`;
    left.append(icon, title);
    if (client.models.length > 0) left.appendChild(mk('span', 'bd-raw', `${client.models.length}模型`));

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
    bar.appendChild(fill);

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

    inner.appendChild(content);
    acc.appendChild(inner);
    row.append(head, bar, acc);
    row.addEventListener('click', () => callbacks.onToggleExpand(client.id));
    list.appendChild(row);
  }
  host.appendChild(list);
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

  host.appendChild(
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

  host.appendChild(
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
    empty.appendChild(scanBtn);
    host.appendChild(empty);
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
    const isExp = viewState.expandedProjectKey === project.key;
    const primaryColor = project.clients[0] ? getVendorColor(project.clients[0].id) : 'var(--accent)';
    const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
    const head = mk('div', 'bd-head');

    const left = mk('div', 'bd-name');
    const wsInfo = formatWorkspaceProjectName(project.key, project.label, project.path);
    const icon = createBrandIconElement(project.clients[0]?.id, { label: wsInfo.label, size: 18 });
    const title = mk('span', 'bd-title', wsInfo.label);
    title.title = wsInfo.fullPath;
    left.append(icon, title);
    if (project.session_count > 0) {
      left.appendChild(mk('span', 'bd-raw', `${project.session_count}对话`));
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
    bar.appendChild(fill);

    // Accordion details: path + software share chips + vertical-rail cache split + top 8 models
    const acc = mk('div', 'row-accordion');
    const inner = mk('div', 'row-accordion-inner');
    const content = mk('div', 'acc-content');

    if (project.path && !wsInfo.isUnassigned) {
      const pathEl = mk('div', 'project-path-sub', wsInfo.fullPath);
      pathEl.title = wsInfo.fullPath;
      content.appendChild(pathEl);
    }

    if (project.clients.length > 0) {
      const cStrip = mk('div', 'project-clients-strip');
      for (const c of project.clients) {
        const chip = mk('span', 'project-client-chip');
        const cIcon = createBrandIconElement(c.id, { label: c.label, size: 14 });
        const cPct = project.total_tokens > 0 ? Math.round((c.total_tokens / project.total_tokens) * 100) : 0;
        chip.append(cIcon, mk('span', undefined, `${c.label || getVendorLabel(c.id)} ${cPct}%`));
        cStrip.appendChild(chip);
      }
      content.appendChild(cStrip);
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

    inner.appendChild(content);
    acc.appendChild(inner);
    row.append(head, bar, acc);
    row.addEventListener('click', () => callbacks.onToggleExpand(project.key));
    list.appendChild(row);
  }
  host.appendChild(list);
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
  host.appendChild(
    buildQuickPeriodToolbar(
      period,
      viewState.sortBy,
      callbacks.onChangePeriod,
      callbacks.onChangeSort,
      callbacks.onOpenWideDashboard,
    ),
  );

  host.appendChild(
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
    host.appendChild(mk('div', 'empty-quiet', `${getUsagePeriodLabel(period)}暂无模型记录`));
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
    bar.appendChild(fill);

    const hitPct = Math.round(computeCacheHitRate(m));
    const speedPart = m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
    const subMeta = mk('div', 'model-rank-sub');
    subMeta.appendChild(mk('span', undefined, `${m.message_count} 次调用 · 缓存命中 ${hitPct}%${speedPart}`));
    if (callbacks.onOpenFingerprint) {
      const fpBtn = mk('button', 'model-fp-btn', '模型验真 ↗');
      fpBtn.type = 'button';
      fpBtn.title = `前往用量统计对「${m.model}」进行模型验真`;
      fpBtn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        callbacks.onOpenFingerprint?.(m.model, m.provider);
      });
      subMeta.appendChild(fpBtn);
    }

    row.append(head, bar, subMeta);
    list.appendChild(row);
  }
  host.appendChild(list);
}
