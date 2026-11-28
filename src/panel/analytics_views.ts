//! Deep Token-Monitor-inspired views inside the main panel:
//! 1. Home 45-day glowing Bezier spline area chart with pointer scrubbing
//! 2. In-panel "趋势与周期对比" view (spark bars + 4 comparison cards + Top 5 peak days)
//! 3. In-panel "工具与模型" deep view (tools-view vertical-rail cache split + cross-tool model ranking)

import type { CurrencyCode, MonitorSnapshot, UsagePeriodKey } from '../shared/ipc.ts';
import {
  formatCompactTokens,
  formatMoneyFromUsd,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
} from '../shared/format.ts';
import {
  buildAreaSplineModel,
  buildSparkBarsModel,
  computeComparisonMatrix,
  computeRangeWindowComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
  localTodayKey,
  shortDateMd,
  type PeriodComparison,
  type TrendMetric,
} from '../shared/analytics.ts';

const SVG_NS = 'http://www.w3.org/2000/svg';

export interface TrendsViewState {
  days: 7 | 14 | 30 | 90;
  metric: TrendMetric;
}

export interface ToolsViewState {
  mode: 'tools' | 'models';
  sortBy: 'tokens' | 'cost';
  expandedToolId: string | null;
}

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
  return `${sign}${formatMoneyFromUsd(Math.abs(deltaUsd), currency, usdToCny)}`;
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
  plotHost.replaceChildren();
  datesEl?.replaceChildren();

  const todayStats = monitor.periods.today;
  const model = buildAreaSplineModel(monitor.daily_history, {
    days: 45,
    width: 316,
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
    viewBox: `0 0 ${model.width} ${model.height}`,
    preserveAspectRatio: 'none',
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

  const readout = mk('div', 'spline-scrub-readout', '悬停查看每日明细 · 点击进入对比视图');
  plotHost.append(svg, readout);

  if (datesEl && model.axisDates.length === 3) {
    for (const d of model.axisDates) {
      datesEl.appendChild(mk('span', 'home-trend-date', d));
    }
  }

  const onMove = (ev: MouseEvent) => {
    const rect = svg.getBoundingClientRect();
    if (rect.width <= 0 || model.points.length === 0) return;
    const ratio = Math.max(0, Math.min(1, (ev.clientX - rect.left) / rect.width));
    const idx = Math.round(ratio * (model.points.length - 1));
    const pt = model.points[idx];
    if (!pt) return;

    hoverLine.setAttribute('x1', String(pt.x));
    hoverLine.setAttribute('x2', String(pt.x));
    hoverLine.setAttribute('opacity', '1');
    hoverDot.setAttribute('cx', String(pt.x));
    hoverDot.setAttribute('cy', String(pt.y));
    hoverDot.setAttribute('opacity', '1');

    const money = formatMoneyFromUsd(pt.costUsd, currency, monitor.usd_to_cny);
    const toolHint = pt.topClientId ? ` · ${getVendorLabel(pt.topClientId)}` : '';
    readout.textContent = `${pt.date} · ${formatCompactTokens(pt.tokens)} · ${money}${toolHint}`;
    readout.classList.add('is-active');
    if (metaEl) metaEl.textContent = `${shortDateMd(pt.date)} ${formatCompactTokens(pt.tokens)}`;
  };

  const onLeave = () => {
    hoverLine.setAttribute('opacity', '0');
    hoverDot.setAttribute('opacity', '0');
    readout.textContent = '悬停查看每日明细 · 点击进入对比视图';
    readout.classList.remove('is-active');
    if (metaEl) metaEl.textContent = defaultMetaText;
  };

  plotHost.onmousemove = onMove;
  plotHost.onmouseleave = onLeave;
  plotHost.onclick = () => onOpenTrends();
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

  const maxTok = Math.max(1, cmp.currentTokens, cmp.previousTokens);
  const rows: Array<{ label: string; tokens: number; cost: number; isCurrent: boolean }> = [
    { label: cmp.currentLabel, tokens: cmp.currentTokens, cost: cmp.currentCostUsd, isCurrent: true },
    { label: cmp.previousLabel, tokens: cmp.previousTokens, cost: cmp.previousCostUsd, isCurrent: false },
  ];

  for (const r of rows) {
    const row = mk('div', 'cmp-bar-row');
    const top = mk('div', 'cmp-bar-top');
    top.append(
      mk('span', r.isCurrent ? 'cmp-row-lbl is-cur' : 'cmp-row-lbl', r.label),
      mk(
        'span',
        'cmp-row-val',
        `${formatCompactTokens(r.tokens)} · ${formatMoneyFromUsd(r.cost, currency, usdToCny)}`,
      ),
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
  let rightFoot = `日均 ${formatCompactTokens(cmp.dailyAvgTokens)} (${formatMoneyFromUsd(cmp.dailyAvgCostUsd, currency, usdToCny)})`;
  if (cmp.period === 'today') {
    if (cmp.previousTokens > 0) {
      const ratioPct = Math.round((cmp.currentTokens / cmp.previousTokens) * 100);
      rightFoot = `相当于昨日 ${ratioPct}%`;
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
 * Renders the dedicated in-panel "趋势与周期对比" view so users can immediately inspect
 * recent daily consumption and period-over-period deltas without even opening the wide window.
 */
export function renderTrendsCompareView(
  host: HTMLElement | null,
  monitor: MonitorSnapshot,
  currency: CurrencyCode,
  viewState: TrendsViewState,
  callbacks: {
    onChangeDays: (days: 7 | 14 | 30 | 90) => void;
    onChangeMetric: (metric: TrendMetric) => void;
    onOpenWideDashboard: () => void;
    onForceScan: () => void;
  },
): void {
  if (!host) return;
  host.replaceChildren();

  const todayStats = monitor.periods.today;
  const todayTok = todayStats?.total_tokens ?? 0;
  const todayCost = todayStats?.cost_usd ?? 0;
  const todayKey = localTodayKey();

  // Top action bar: range pills + metric toggle + prominent Wide Dashboard button
  const toolbar = mk('div', 'subview-toolbar');
  const rangeSeg = mk('div', 'period-pills');
  const ranges: Array<{ days: 7 | 14 | 30 | 90; label: string }> = [
    { days: 7, label: '7天' },
    { days: 14, label: '14天' },
    { days: 30, label: '30天' },
    { days: 90, label: '90天' },
  ];
  for (const r of ranges) {
    const b = mk('button', `period-pill${viewState.days === r.days ? ' active' : ''}`, r.label);
    b.type = 'button';
    b.addEventListener('click', () => callbacks.onChangeDays(r.days));
    rangeSeg.appendChild(b);
  }

  const rightBtns = mk('div', 'card-toolbar-actions');
  const metricBtn = mk(
    'button',
    'micro-btn',
    viewState.metric === 'tokens' ? 'Tokens' : currency === 'CNY' ? '费用 ¥' : '费用 $',
  );
  metricBtn.type = 'button';
  metricBtn.title = '切换柱图显示 Tokens 或费用';
  metricBtn.addEventListener('click', () => {
    callbacks.onChangeMetric(viewState.metric === 'tokens' ? 'cost' : 'tokens');
  });
  const dashBtn = mk('button', 'ctrl-btn ctrl-accent', '宽屏大盘 ↗');
  dashBtn.type = 'button';
  dashBtn.addEventListener('click', () => callbacks.onOpenWideDashboard());
  rightBtns.append(metricBtn, dashBtn);
  toolbar.append(rangeSeg, rightBtns);
  host.appendChild(toolbar);

  // Interactive Spark Bar Chart card for selected range
  const rangeCmp = computeRangeWindowComparison(
    monitor.daily_history,
    viewState.days,
    todayTok,
    todayCost,
    todayKey,
  );
  const barsModel = buildSparkBarsModel(monitor.daily_history, {
    days: viewState.days,
    width: 316,
    height: 108,
    metric: viewState.metric,
    liveTodayTokens: todayTok,
    liveTodayCostUsd: todayCost,
    todayKey,
  });

  const chartCard = mk('section', 'subview-card');
  const chartHead = mk('div', 'module-head');
  const headLeft = mk('div', 'module-title-left');
  headLeft.append(
    mk('span', 'micro-label', `近 ${viewState.days} 天每日消耗`),
    mk(
      'span',
      'module-meta',
      `${formatCompactTokens(rangeCmp.currentTokens)} · ${formatMoneyFromUsd(rangeCmp.currentCostUsd, currency, monitor.usd_to_cny)}`,
    ),
  );
  const rangeDelta = formatDeltaBadgeText(rangeCmp.deltaPercent, rangeCmp.previousLabel);
  chartHead.append(headLeft, mk('span', `delta-badge is-${rangeDelta.direction}`, rangeDelta.text || '—'));
  chartCard.appendChild(chartHead);

  if (barsModel.maxValue <= 0) {
    const empty = mk('div', 'empty-card');
    empty.append(mk('span', undefined, `近 ${viewState.days} 天暂无消耗记录`));
    const scanBtn = mk('button', 'ctrl-btn ctrl-accent', '立即扫描');
    scanBtn.type = 'button';
    scanBtn.addEventListener('click', () => callbacks.onForceScan());
    empty.append(scanBtn);
    chartCard.appendChild(empty);
  } else {
    const readout = mk('div', 'spark-readout', '悬停任意柱条查看当日精确消耗与主力 AI');
    const svg = mkSvg('svg', {
      class: 'panel-spark-svg',
      viewBox: `0 0 ${barsModel.width} ${barsModel.height}`,
      width: '100%',
      height: '108',
    });

    for (const bar of barsModel.bars) {
      if (bar.height <= 0) {
        svg.appendChild(
          mkSvg('line', {
            class: `spark-zero${bar.isLast ? ' is-last' : ''}`,
            x1: bar.x,
            y1: barsModel.height - 4,
            x2: bar.x + bar.width,
            y2: barsModel.height - 4,
          }),
        );
      } else {
        const rect = mkSvg('rect', {
          class: `spark-bar${bar.isLast ? ' is-last' : ''}`,
          x: bar.x,
          y: bar.y,
          width: bar.width,
          height: bar.height,
          rx: Math.min(2.5, bar.width / 2),
        });
        svg.appendChild(rect);
      }

      const hit = mkSvg('rect', {
        class: 'spark-hit',
        x: Math.max(0, bar.x - 1),
        y: 0,
        width: bar.width + 2,
        height: barsModel.height,
        'data-bar-idx': bar.index,
      });
      hit.addEventListener('mouseenter', () => {
        const money = formatMoneyFromUsd(bar.costUsd, currency, monitor.usd_to_cny);
        const topHint = bar.topClientId
          ? ` · ${getVendorLabel(bar.topClientId)} ${Math.round(bar.topClientShare * 100)}%`
          : '';
        readout.textContent = `${bar.date} · ${formatCompactTokens(bar.tokens)} · ${money}${topHint}`;
        readout.classList.add('is-active');
      });
      hit.addEventListener('click', () => callbacks.onOpenWideDashboard());
      svg.appendChild(hit);
    }

    svg.addEventListener('mouseleave', () => {
      readout.textContent = '悬停任意柱条查看当日精确消耗与主力 AI';
      readout.classList.remove('is-active');
    });

    const axis = mk('div', 'home-trend-dates');
    axis.append(
      mk('span', 'home-trend-date', barsModel.axisStart),
      mk('span', 'home-trend-date', barsModel.axisMid),
      mk('span', 'home-trend-date', barsModel.axisEnd),
    );
    chartCard.append(readout, svg, axis);
  }
  host.appendChild(chartCard);

  // 3 Side-by-Side Period Comparison Cards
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
      ? `月底预估 ${formatMoneyFromUsd(matrix.monthVsLastMonth.projectedMonthCostUsd, currency, monitor.usd_to_cny)}`
      : undefined;
  cmpGrid.appendChild(
    buildCompareCard('本月 vs 上月', matrix.monthVsLastMonth, currency, monitor.usd_to_cny, projText),
  );
  host.appendChild(cmpGrid);

  // Top 5 Peak Days in Last 30 Days
  const peakCard = mk('section', 'subview-card');
  const peakHead = mk('div', 'module-head');
  peakHead.append(
    mk('span', 'micro-label', '近 30 天单日峰值 TOP 5'),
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
      left.append(
        mk('span', 'peak-rank', `#${idx + 1}`),
        mk('span', 'peak-date', day.date),
        mk('span', 'bd-raw', `${day.topClientLabel} ${Math.round(day.topClientShare * 100)}%`),
      );
      const right = mk('div', 'bd-metrics');
      right.append(
        mk('span', 'bd-val', formatCompactTokens(day.tokens)),
        mk('span', 'bd-sub', formatMoneyFromUsd(day.costUsd, currency, monitor.usd_to_cny)),
      );
      top.append(left, right);
      const track = mk('div', 'bar');
      const fill = mk('div', 'bar-fill');
      fill.style.setProperty('--bar-scale', String(Math.max(0.05, day.tokens / peakMax)));
      fill.style.background = day.topClientId ? getVendorColor(day.topClientId) : 'var(--accent)';
      track.appendChild(fill);
      row.append(top, track);
      peakList.appendChild(row);
    });
    peakCard.appendChild(peakList);
  }
  host.appendChild(peakCard);
}

/**
 * Renders the dedicated in-panel "工具与模型" deep breakdown view replicating Token-Monitor's
 * `tools-view.png`: vertical-rail Input(Cache Hit / Miss) + Output + Reasoning split & cross-tool Model ranking.
 */
export function renderToolsDeepView(
  host: HTMLElement | null,
  monitor: MonitorSnapshot,
  period: UsagePeriodKey,
  currency: CurrencyCode,
  viewState: ToolsViewState,
  callbacks: {
    onChangePeriod: (period: UsagePeriodKey) => void;
    onChangeMode: (mode: 'tools' | 'models') => void;
    onChangeSort: (sortBy: 'tokens' | 'cost') => void;
    onToggleExpand: (clientId: string) => void;
    onOpenWideDashboard: () => void;
  },
): void {
  if (!host) return;
  host.replaceChildren();

  const stats = monitor.periods[period] ?? monitor.periods.today;

  const toolbar = mk('div', 'subview-toolbar');
  const modeSeg = mk('div', 'period-pills');
  for (const m of [
    { id: 'tools' as const, label: '按 AI 工具' },
    { id: 'models' as const, label: '按模型排行' },
  ]) {
    const b = mk('button', `period-pill${viewState.mode === m.id ? ' active' : ''}`, m.label);
    b.type = 'button';
    b.addEventListener('click', () => callbacks.onChangeMode(m.id));
    modeSeg.appendChild(b);
  }

  const right = mk('div', 'card-toolbar-actions');
  const sortBtn = mk(
    'button',
    'micro-btn',
    viewState.sortBy === 'tokens' ? '按用量 ↓' : '按费用 ↓',
  );
  sortBtn.type = 'button';
  sortBtn.addEventListener('click', () => {
    callbacks.onChangeSort(viewState.sortBy === 'tokens' ? 'cost' : 'tokens');
  });
  const wideBtn = mk('button', 'mini-link', '大盘全表 ›');
  wideBtn.type = 'button';
  wideBtn.addEventListener('click', () => callbacks.onOpenWideDashboard());
  right.append(sortBtn, wideBtn);
  toolbar.append(modeSeg, right);
  host.appendChild(toolbar);

  const periodRow = mk('div', 'tools-period-row');
  const pSeg = mk('div', 'period-pills');
  const quickPeriods: Array<{ key: UsagePeriodKey; label: string }> = [
    { key: 'today', label: '今日' },
    { key: 'last7d', label: '7天' },
    { key: 'last30d', label: '30天' },
    { key: 'all', label: '全部' },
  ];
  for (const qp of quickPeriods) {
    const pb = mk('button', `period-pill${period === qp.key ? ' active' : ''}`, qp.label);
    pb.type = 'button';
    pb.addEventListener('click', () => callbacks.onChangePeriod(qp.key));
    pSeg.appendChild(pb);
  }
  const summaryBar = mk(
    'span',
    'subview-meta-strip',
    `${stats.clients.length} 工具 · ${stats.models.length} 模型 · ${formatCompactTokens(stats.total_tokens)}`,
  );
  summaryBar.title = `${getUsagePeriodLabel(period)}总计 ${formatCompactTokens(stats.total_tokens)} (${formatMoneyFromUsd(stats.cost_usd, currency, monitor.usd_to_cny)})`;
  periodRow.append(pSeg, summaryBar);
  host.appendChild(periodRow);

  if (viewState.mode === 'tools') {
    const clients = [...stats.clients].sort((a, b) =>
      viewState.sortBy === 'cost'
        ? b.cost_usd - a.cost_usd || b.total_tokens - a.total_tokens
        : b.total_tokens - a.total_tokens || b.cost_usd - a.cost_usd,
    );
    if (clients.length === 0) {
      host.appendChild(mk('div', 'empty-quiet', `${getUsagePeriodLabel(period)}暂无工具记录`));
      return;
    }

    const maxMetric = Math.max(
      1,
      ...clients.map((c) => (viewState.sortBy === 'cost' ? c.cost_usd : c.total_tokens)),
    );
    const totalMetric = Math.max(
      1,
      viewState.sortBy === 'cost' ? stats.cost_usd : stats.total_tokens,
    );

    const list = mk('div', 'clients-list');
    for (const client of clients) {
      const isExp = viewState.expandedToolId === client.id;
      const color = getVendorColor(client.id);
      const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
      const head = mk('div', 'bd-head');

      const left = mk('div', 'bd-name');
      const dot = mk('span', 'dot-mark');
      dot.style.background = color;
      const title = mk('span', 'bd-title', client.label || getVendorLabel(client.id));
      title.title = `${client.label} (${client.id})`;
      left.append(dot, title);
      if (client.models.length > 0) left.appendChild(mk('span', 'bd-raw', `${client.models.length}模型`));

      const curMetric = viewState.sortBy === 'cost' ? client.cost_usd : client.total_tokens;
      const sharePct = Math.round((curMetric / totalMetric) * 100);
      const metrics = mk('div', 'bd-metrics');
      metrics.append(
        mk('span', 'bd-val', formatExactNum(client.total_tokens)),
        mk('span', 'bd-sub', `${formatMoneyFromUsd(client.cost_usd, currency, monitor.usd_to_cny)} · ${sharePct}%`),
      );
      head.append(left, metrics);

      const bar = mk('div', 'bar');
      const fill = mk('div', 'bar-fill');
      fill.style.setProperty('--bar-scale', String(Math.max(0.03, curMetric / maxMetric)));
      fill.style.background = color;
      bar.appendChild(fill);

      // Token-Monitor signature vertical-rail Token Split (Cache Hit / Miss / Output / Reasoning) + Models
      const acc = mk('div', 'row-accordion');
      const inner = mk('div', 'row-accordion-inner');
      const content = mk('div', 'acc-content');

      const split = computeToolTokenSplit(client);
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
      addSplitLine('Input (缓存命中)', `${split.cacheHitPct}%`, split.cacheReadTokens);
      addSplitLine('Input (缓存未命中)', `${split.cacheMissPct}%`, split.cacheMissTokens);
      addSplitLine('Output', '', split.outputTokens);
      if (split.reasoningTokens > 0) {
        addSplitLine('Reasoning (推理)', '', split.reasoningTokens);
      }
      content.appendChild(rail);

      if (client.models.length > 0) {
        const mWrap = mk('div', 'tool-models-sublist');
        for (const m of client.models.slice(0, 10)) {
          const mRow = mk('div', 'model-sub-row');
          const mName = mk('span', 'model-sub-name', m.model);
          mName.title = `${m.provider} / ${m.model} (${m.message_count} 次调用)`;
          const speed = m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
          mRow.append(
            mName,
            mk('span', 'model-sub-meta', `${formatCompactTokens(m.total_tokens)}${speed}`),
            mk('span', 'model-sub-meta', formatMoneyFromUsd(m.cost_usd, currency, monitor.usd_to_cny)),
          );
          mWrap.appendChild(mRow);
        }
        content.appendChild(mWrap);
      }

      inner.appendChild(content);
      acc.appendChild(inner);
      row.append(head, bar, acc);
      row.addEventListener('click', () => callbacks.onToggleExpand(client.id));
      list.appendChild(row);
    }
    host.appendChild(list);
    return;
  }

  // Models ranking mode across all tools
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

  for (const m of models.slice(0, 24)) {
    const color = getVendorColor(m.client_id);
    const curVal = viewState.sortBy === 'cost' ? m.cost_usd : m.total_tokens;
    const pct = Math.round((curVal / totalM) * 100);
    const row = mk('div', 'bd-row model-rank-row');
    const head = mk('div', 'bd-head');

    const left = mk('div', 'bd-name');
    const dot = mk('span', 'dot-mark');
    dot.style.background = color;
    const title = mk('span', 'bd-title', m.model);
    title.title = `${getVendorLabel(m.client_id)} · ${m.provider}/${m.model}\n输入 ${formatExactNum(m.input_tokens)} · 缓存 ${formatExactNum(m.cache_read_tokens)} · 输出 ${formatExactNum(m.output_tokens)}`;
    left.append(dot, title, mk('span', 'bd-raw', getVendorLabel(m.client_id)));

    const metrics = mk('div', 'bd-metrics');
    metrics.append(
      mk('span', 'bd-val', formatCompactTokens(m.total_tokens)),
      mk('span', 'bd-sub', `${formatMoneyFromUsd(m.cost_usd, currency, monitor.usd_to_cny)} · ${pct}%`),
    );
    head.append(left, metrics);

    const bar = mk('div', 'bar');
    const fill = mk('div', 'bar-fill');
    fill.style.setProperty('--bar-scale', String(Math.max(0.03, curVal / maxM)));
    fill.style.background = color;
    bar.appendChild(fill);

    const cacheDenom = m.input_tokens + m.cache_read_tokens;
    const hitPct = cacheDenom > 0 ? Math.round((m.cache_read_tokens / cacheDenom) * 100) : 0;
    const speedPart = m.ms_per_1k_tokens ? ` · ${Math.round(m.ms_per_1k_tokens)}ms/1k` : '';
    const subMeta = mk(
      'div',
      'model-rank-sub',
      `${m.message_count} 次调用 · 缓存命中 ${hitPct}%${speedPart}`,
    );

    row.append(head, bar, subMeta);
    list.appendChild(row);
  }
  host.appendChild(list);
}
