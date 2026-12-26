//! Lightweight Home 45-day smooth Bezier spline renderer (standalone leaf module).

import type { CurrencyCode, MonitorSnapshot } from '../shared/ipc.ts';
import {
  domEl as mk,
  formatCompactTokens,
  formatExactTokens,
  formatReadableMoneyFromUsd,
  getVendorLabel,
  setAttr,
} from '../shared/format.ts';
import { bindDebouncedResize, mkSvg, resolveSliderNavIndex } from '../shared/chart_core.ts';
import { buildAreaSplineModel, localTodayKey, shortDateMd } from '../shared/analytics.ts';

const splineDisposers = new WeakMap<HTMLElement, () => void>();

export function disposeHomeTrendLite(plotHost: HTMLElement | null): void {
  if (!plotHost) return;
  splineDisposers.get(plotHost)?.();
  splineDisposers.delete(plotHost);
}

export function renderHomeTrendLite(
  plotHost: HTMLElement | null,
  metaEl: HTMLElement | null,
  datesEl: HTMLElement | null,
  monitor: MonitorSnapshot,
  currency: CurrencyCode,
  onOpenTrends: () => void,
): void {
  if (!plotHost) return;
  disposeHomeTrendLite(plotHost);

  const renderInner = (renderedWidth: number) => {
    plotHost.replaceChildren();
    datesEl?.replaceChildren();
    plotHost.onmousemove = plotHost.onmouseleave = plotHost.onblur = null;
    plotHost.onclick = () => onOpenTrends();
    const activate = (ev: KeyboardEvent) => {
      if (ev.key !== 'Enter' && ev.key !== ' ') return;
      ev.preventDefault();
      if (!ev.repeat) onOpenTrends();
    };
    plotHost.onkeydown = activate;
    setAttr(plotHost, 'aria-label', '打开趋势对比');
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
      metaEl.title = model.peakDate ? `近 45 天单日峰值：${model.peakDate} (${formatExactTokens(model.peakTokens)})` : '';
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
    setAttr(plotHost, 'aria-label', plotLabel);
    const showDay = (idx: number) => {
      const pt = model.points[idx];
      if (!pt || idx === selected) return;
      selected = idx;
      setAttr(hoverLine, 'x1', String(pt.x));
      setAttr(hoverLine, 'x2', String(pt.x));
      setAttr(hoverLine, 'opacity', '1');
      setAttr(hoverDot, 'cx', String(pt.x));
      setAttr(hoverDot, 'cy', String(pt.y));
      setAttr(hoverDot, 'opacity', '1');

      const money = formatReadableMoneyFromUsd(pt.costUsd, currency, monitor.usd_to_cny);
      const toolHint = pt.topClientId ? ` · ${getVendorLabel(pt.topClientId)}` : '';
      readout.textContent = `${pt.date} · ${formatCompactTokens(pt.tokens)} · ${money}${toolHint}`;
      readout.classList.add('is-active');
      setAttr(plotHost, 'aria-label', `${readout.textContent}，回车打开趋势对比`);
      if (metaEl) metaEl.textContent = `${shortDateMd(pt.date)} ${formatCompactTokens(pt.tokens)}`;
    };

    const onLeave = () => {
      if (selected < 0) return;
      selected = -1;
      setAttr(plotHost, 'aria-label', plotLabel);
      setAttr(hoverLine, 'opacity', '0');
      setAttr(hoverDot, 'opacity', '0');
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
      const next = resolveSliderNavIndex(ev.key, selected, model.points.length);
      if (next === 'escape') {
        ev.preventDefault();
        return onLeave();
      }
      if (next === null) return activate(ev);
      ev.preventDefault();
      showDay(next);
    };
    plotHost.onmouseleave = onLeave;
    plotHost.onblur = onLeave;
  };

  const measureW = () => Math.max(280, Math.round((plotHost.clientWidth || 332) - 16));
  const curW = measureW();
  renderInner(curW);
  bindDebouncedResize(plotHost, splineDisposers, 8, 90, measureW, curW, renderInner);
}
