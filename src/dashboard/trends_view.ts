import {
  computePeriodComparison,
  computeRangeWindowComparison,
  formatDeltaBadgeText,
  longDateZh,
  middleEllipsisModel,
  shortDateMd,
} from '../shared/analytics.ts';
import {
  byId,
  closestEl,
  domBtn,
  evOn,
  formatCompactTokens,
  getThemeChartPalette,
  getVendorLabel,
  setAttr,
  togglePressed,
} from '../shared/format.ts';
import {
  addDaysUTC,
  aggregateDailyEntries,
  areaTrendChart,
  areaTrendChartSvg,
  barsChartSvg,
  candleChart,
  candleChartSvg,
  clampDaily,
  clientColor,
  dailyBarsChart,
  displayColor,
  escapeXml,
  fillCalendarDailyEntries,
  localDayKey,
  modelColor,
  type ChartMetric,
  type StackByMode,
} from './charts.ts';
import {
  applyBarScales,
  bindSeg,
  buildDailyEntries,
  formatBucketLong,
  formatBucketShort,
  formatCost,
  formatMetricVal,
  isTrendRange,
  RANGE_OPTIONS,
  state,
  type TrendBucket,
  type TrendMode,
} from './ctx.ts';
import { hideTooltip, showAreaTooltip, showBarTooltip, showCandleTooltip } from './tooltips.ts';

let chartHoverCleanup: (() => void) | null = null;

export function disposeTrends(): void {
  chartHoverCleanup?.();
  chartHoverCleanup = null;
}

export function renderTrends(): void {
  const chartEl = byId('dashChart');
  const legendEl = byId('dashLegend');
  const rangeEl = byId('rangeSelect');
  if (!chartEl || !legendEl || !rangeEl) return;
  hideTooltip();

  if (!rangeEl.querySelector('.range-btn')) {
    for (const range of RANGE_OPTIONS) {
      const button = domBtn('range-btn', range.label);
      button.dataset.range = range.key;
      rangeEl.appendChild(button);
    }
  }
  togglePressed(rangeEl, '.range-btn', (b) => b.dataset.range === state.rg);
  togglePressed(document, '[data-control="trendBucket"] .seg-btn', (n) => n.dataset.bucket === state.bk);

  const stackGroup = document.querySelector('[data-control="stack"]');
  if (stackGroup instanceof HTMLElement) {
    stackGroup.hidden = state.md !== 'bars';
  }

  const todayKey = localDayKey();
  const allDaily = buildDailyEntries();
  const clamped = clampDaily(allDaily, state.rg === 'all' ? 'all' : Number(state.rg), todayKey);
  const hasRangeActivity = clamped.some((d) => d.tokens > 0 || d.cost > 0);
  const daySeries =
    state.bk === 'day' && hasRangeActivity
      ? fillCalendarDailyEntries(
          clamped,
          state.rg === 'all' ? clamped[0].date : addDaysUTC(todayKey, -(Number(state.rg) - 1)),
          todayKey,
        )
      : clamped;
  const daily = aggregateDailyEntries(daySeries, state.bk);
  state.te = daily;

  const axisLabelOf = (label: string): string =>
    state.bk === 'day' ? shortDateMd(label) : formatBucketShort(label);
  const longLabelOf = (label: string): string =>
    state.bk === 'day' ? longDateZh(label) : formatBucketLong(label);

  const cmpStrip = byId('dashTrendsCompare');
  if (cmpStrip) {
    const snap = state.sn;
    const todayTok = snap.periods.today?.total_tokens ?? 0;
    const todayCost = snap.periods.today?.cost_usd ?? 0;
    const rangeDays = state.rg === 'all' ? 0 : Number(state.rg);
    const cmp =
      state.rg === 'all'
        ? computePeriodComparison(snap.daily_history, 'all', todayTok, todayCost, todayKey)
        : computeRangeWindowComparison(snap.daily_history, rangeDays, todayTok, todayCost, todayKey);
    const tokDelta = formatDeltaBadgeText(cmp.deltaPercent, state.rg === 'all' ? '' : cmp.previousLabel);
    const costDelta = formatDeltaBadgeText(cmp.costDeltaPercent, state.rg === 'all' ? '' : cmp.previousLabel);
    const peakDay = daily.reduce(
      (best, row) => (row.tokens > best.tokens ? row : best),
      { date: '', tokens: 0, cost: 0 },
    );
    const obsRangeCount = (() => {
      const startDate =
        state.rg === 'all'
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
        label: state.rg === 'all' ? '累计总消耗' : `近 ${rangeDays} 天消耗`,
        value: formatCompactTokens(cmp.currentTokens),
        sub: state.rg === 'all' ? `${cmp.activeDays} 个活跃日` : tokDelta.text || `上周期 ${formatCompactTokens(cmp.previousTokens)}`,
        dir: tokDelta.direction,
      },
      {
        label: state.rg === 'all' ? '累计总费用' : `近 ${rangeDays} 天费用`,
        value: formatCost(cmp.currentCostUsd),
        sub: state.rg === 'all'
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
        label: state.bk === 'month' ? '区间单月峰值' : state.bk === 'week' ? '区间单周峰值' : '区间单日峰值',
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

  if (state.md === 'kline') {
    legendEl.innerHTML = '';
    const span = daily.length;
    const target = Math.max(8, Math.round((w - pad.padLeft - pad.padRight) / 26));
    const bucketDays =
      state.bk !== 'day'
        ? 1
        : span <= 10 ? 1 : span <= 24 ? 2 : Math.max(3, Math.round(span / target));
    const model = candleChart(daily, {
      width: w,
      height: h,
      gap: 0.36,
      metric: state.mt,
      bucketDays,
      ...pad,
    });
    state.cm = model;
    state.ck = 'candle';
    const every = Math.max(1, Math.ceil(model.candles.length / 9));
    chartEl.innerHTML = candleChartSvg(model, {
      yTicks: 4,
      formatTick: (v) => formatMetricVal(v, state.mt),
      axisLabel: (c, i) => (i % every === 0 ? axisLabelOf(c.key) : ''),
    });
    bindChartCrosshair(chartEl);
    return;
  }

  if (state.md === 'area') {
    const model = areaTrendChart(daily, {
      width: w,
      height: h,
      metric: state.mt,
      ...pad,
    });
    state.cm = model;
    state.ck = 'area';
    const isLight = document.documentElement.dataset.theme === 'light';
    const chartPal = getThemeChartPalette(isLight);
    const every = Math.max(1, Math.ceil(model.points.length / 9));
    const metricName = state.mt === 'cost' ? '费用' : '用量';
    const seriesBase = state.bk === 'month' ? '每月' : state.bk === 'week' ? '每周' : '每日';
    const maUnit = state.bk === 'month' ? '7 月均值' : state.bk === 'week' ? '7 周均值' : '7 日均值';
    const seriesLabel = `${seriesBase}${metricName}`;
    const maLabel = `${maUnit}（${metricName}）`;
    chartEl.innerHTML = areaTrendChartSvg(model, {
      yTicks: 4,
      formatTick: (v) => formatMetricVal(v, state.mt),
      formatValue: (v) => formatMetricVal(v, state.mt),
      axisLabel: (point, i) => (i % every === 0 ? axisLabelOf(point.label) : ''),
      seriesLabel,
      maLabel,
      palette: chartPal,
    });
    bindChartCrosshair(chartEl);

    const total = daily.reduce(
      (sum, entry) => sum + (state.mt === 'cost' ? entry.cost : entry.tokens),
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
      legendRow(`${seriesLabel}（低→高）`, curveSwatch, formatMetricVal(total, state.mt), '累计')
      + legendRow(maLabel, chartPal.ma, formatMetricVal(latestMa, state.mt), '最新');
    applyBarScales(legendEl);
    return;
  }

  const model = dailyBarsChart(daily, {
    width: w,
    height: h,
    gap: 0.28,
    stackBy: state.sb,
    metric: state.mt,
    ...pad,
  });
  state.cm = model;
  state.ck = 'bars';

  const colorFor = (key: string): string =>
    displayColor(state.sb === 'model' ? modelColor(key) : clientColor(key));

  const every = Math.max(1, Math.ceil(model.bars.length / 9));
  chartEl.innerHTML = barsChartSvg(model, {
    colorFor,
    yTicks: 4,
    formatTick: (v) => formatMetricVal(v, state.mt),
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
        + `<span class="dash-legend-name"><span class="dash-legend-swatch" data-color="${escapeXml(colorFor(r.key))}"></span><span>${escapeXml(state.sb === 'client' ? getVendorLabel(r.key, r.key) : middleEllipsisModel(r.key, 26))}</span></span>`
        + `<span class="dash-legend-val">${escapeXml(formatMetricVal(r.value, state.mt))}</span>`
        + `<span class="dash-legend-pct">${((r.value / grand) * 100).toFixed(1)}%</span>`
        + `</div>`,
    )
    .join('');
  applyBarScales(legendEl);
}

function bindChartCrosshair(chartEl: HTMLElement): void {
  disposeTrends();
  const svg = chartEl.querySelector('.dash-chart');
  if (!(svg instanceof SVGSVGElement)) return;
  const crosshair = svg.querySelector('.chart-crosshair');
  const vLine = svg.querySelector('.crosshair-v');
  const hLine = svg.querySelector('.crosshair-h');
  const hits = Array.from(svg.querySelectorAll('.bar-hover'));
  let hoverIndex = -1;

  if (!chartEl.hasAttribute('tabindex')) chartEl.tabIndex = 0;
  setAttr(chartEl, 'role', 'slider');
  setAttr(chartEl, 'aria-label', '趋势图表，用左右方向键、Home 和 End 查看明细');
  setAttr(chartEl, 'aria-valuemin', '0');
  setAttr(chartEl, 'aria-valuemax', String(Math.max(0, hits.length - 1)));
  chartEl.removeAttribute('aria-valuenow');
  chartEl.removeAttribute('aria-valuetext');

  const clearFocus = (): void => {
    hoverIndex = -1;
    if (crosshair instanceof SVGElement) setAttr(crosshair, 'hidden', '');
    chartEl.removeAttribute('aria-valuenow');
    chartEl.removeAttribute('aria-valuetext');
    hideTooltip();
  };

  const focusAt = (idx: number, pointerEv?: { clientX: number; clientY: number }): void => {
    if (!state.cm || hits.length === 0) return;
    const clamped = Math.max(0, Math.min(hits.length - 1, idx));
    const hit = hits[clamped];
    if (!hit) return;
    hoverIndex = clamped;

    const rect = svg.getBoundingClientRect();
    const view = svg.viewBox.baseVal;
    const cxStr = hit.getAttribute('data-cx') ?? '0';
    const cxNum = Number(cxStr) || 0;
    const plotMidY = state.cm.plot.y + state.cm.plot.h * 0.45;
    const svgY = pointerEv && rect.height > 0 && view.height > 0
      ? Math.max(
          state.cm.plot.y,
          Math.min(
            state.cm.plot.y + state.cm.plot.h,
            view.y + ((pointerEv.clientY - rect.top) * view.height) / Math.max(1, rect.height),
          ),
        )
      : plotMidY;

    if (crosshair instanceof SVGElement && vLine && hLine) {
      crosshair.removeAttribute('hidden');
      setAttr(vLine, 'x1', cxStr);
      setAttr(vLine, 'x2', cxStr);
      setAttr(hLine, 'y1', String(Math.round(svgY * 10) / 10));
      setAttr(hLine, 'y2', String(Math.round(svgY * 10) / 10));
    }

    const clientPt = pointerEv ?? {
      clientX: rect.left + ((cxNum - view.x) / Math.max(1, view.width)) * rect.width,
      clientY: rect.top + ((svgY - view.y) / Math.max(1, view.height)) * rect.height,
    };

    const dataIdx = Number(hit.getAttribute('data-i'));
    let labelText = '';
    if (state.ck === 'candle' && 'candles' in state.cm) {
      const candle = state.cm.candles[dataIdx];
      if (candle) {
        showCandleTooltip(candle, clientPt);
        labelText = candle.key;
      } else {
        hideTooltip();
      }
    } else if ('maPoints' in state.cm) {
      const point = state.cm.points[dataIdx];
      if (point) {
        showAreaTooltip(point, dataIdx, clientPt);
        labelText = `${point.label} ${formatMetricVal(point.value, state.mt)}`;
      } else {
        hideTooltip();
      }
    } else if ('bars' in state.cm) {
      const bar = state.cm.bars[dataIdx];
      if (bar) {
        showBarTooltip(bar, clientPt);
        labelText = `${bar.label} ${formatMetricVal(bar.total, state.mt)}`;
      } else {
        hideTooltip();
      }
    }
    setAttr(chartEl, 'aria-valuenow', String(clamped));
    if (labelText) setAttr(chartEl, 'aria-valuetext', labelText);
  };

  const onMove = (ev: MouseEvent): void => {
    const hit = ev.target instanceof Element ? ev.target.closest('.bar-hover') : null;
    if (!hit || !state.cm) {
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

  evOn(svg, 'mousemove', onMove);
  evOn(svg, 'mouseleave', clearFocus);
  evOn(chartEl, 'keydown', onKeyDown);
  evOn(chartEl, 'blur', clearFocus);
  chartHoverCleanup = () => {
    svg.removeEventListener('mousemove', onMove);
    svg.removeEventListener('mouseleave', clearFocus);
    chartEl.removeEventListener('keydown', onKeyDown);
    chartEl.removeEventListener('blur', clearFocus);
  };
}

export function bindTrendsEvents(): void {
  bindSeg('trendBucket', (btn) => {
    const raw = btn.dataset.bucket;
    const next: TrendBucket = raw === 'week' ? 'week' : raw === 'month' ? 'month' : 'day';
    if (state.bk === next) return undefined;
    state.bk = next;
    if (next === 'month' && (state.rg === '7' || state.rg === '14' || state.rg === '30')) state.rg = '365';
    else if (next === 'week' && state.rg === '7') state.rg = '90';
    renderTrends();
    return next;
  });

  bindSeg('mode', (btn) => {
    const raw = btn.dataset.mode;
    const mode: TrendMode = raw === 'kline' ? 'kline' : raw === 'area' ? 'area' : 'bars';
    if (state.md === mode) return undefined;
    state.md = mode;
    renderTrends();
    return mode;
  }, 'mode');

  bindSeg('metric', (btn) => {
    const metric: ChartMetric = btn.dataset.metric === 'cost' ? 'cost' : 'tokens';
    if (state.mt === metric) return undefined;
    state.mt = metric;
    renderTrends();
    return metric;
  }, 'metric');

  bindSeg('stack', (btn) => {
    const stackBy: StackByMode = btn.dataset.stack === 'model' ? 'model' : 'client';
    if (state.sb === stackBy) return undefined;
    state.sb = stackBy;
    renderTrends();
    return stackBy;
  }, 'stack');

  evOn(byId('rangeSelect'), 'click', (ev) => {
    const btn = closestEl(ev, '.range-btn');
    if (!(btn instanceof HTMLElement)) return;
    const range = btn.dataset.range;
    if (!isTrendRange(range) || state.rg === range) return;
    state.rg = range;
    if ((state.bk === 'month' && ['7', '14', '30'].includes(range))
        || (state.bk === 'week' && range === '7')) {
      state.bk = 'day';
    }
    renderTrends();
  });
}
