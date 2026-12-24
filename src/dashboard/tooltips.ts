import { longDateZh, shortDateMd } from '../shared/analytics.ts';
import { byId, formatExactTokens, getVendorLabel } from '../shared/format.ts';
import {
  clientColor,
  displayColor,
  escapeXml,
  modelColor,
  type AreaPoint,
  type CandleChartModel,
  type DailyBarsChartModel,
} from './charts.ts';
import { applyBarScales, formatBucketLong, formatBucketShort, formatCost, formatMetricVal, state } from './ctx.ts';

export function hideTooltip(): void {
  byId('dashTooltip')?.classList.add('hidden');
}

export function positionTooltip(ev: { clientX: number; clientY: number }): void {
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

export function showHeatTooltip(date: string, day: { tokens: number; cost: number } | undefined, ev: MouseEvent): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const tokens = day?.tokens ?? 0;
  const cost = day?.cost ?? 0;
  tt.innerHTML =
    `<div class="tt-head">${escapeXml(longDateZh(date))}</div>`
    + `<div class="tt-row"><span class="tt-name">用量</span><span class="tt-val">${escapeXml(formatExactTokens(tokens))}</span></div>`
    + `<div class="tt-row"><span class="tt-name">费用</span><span class="tt-val">${escapeXml(formatCost(cost))}</span></div>`;
  positionTooltip(ev);
}

export function showBarTooltip(bar: DailyBarsChartModel['bars'][number], ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const segs = bar.segments.filter((s) => s.value > 0).sort((a, b) => b.value - a.value);
  const rows = segs
    .map((s) => {
      const color = displayColor(state.sb === 'model' ? modelColor(s.key) : clientColor(s.key));
      const label = state.sb === 'client' ? getVendorLabel(s.key, s.key) : s.key;
      return (
        `<div class="tt-row">`
        + `<span class="tt-dot" data-color="${escapeXml(color)}"></span>`
        + `<span class="tt-name">${escapeXml(label)}</span>`
        + `<span class="tt-val">${escapeXml(formatMetricVal(s.value, state.mt))}</span>`
        + `</div>`
      );
    })
    .join('');
  const head = state.bk === 'day' ? longDateZh(bar.label) : formatBucketLong(bar.label);
  tt.innerHTML = `<div class="tt-head">${escapeXml(head)} · ${escapeXml(formatMetricVal(bar.total, state.mt))}</div>${rows}`;
  applyBarScales(tt);
  positionTooltip(ev);
}

export function showCandleTooltip(c: CandleChartModel['candles'][number], ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const short = (key: string): string => (state.bk === 'day' ? shortDateMd(key) : formatBucketShort(key));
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
          `<div class="tt-row"><span class="tt-name">${k}</span><span class="tt-val">${escapeXml(formatMetricVal(v, state.mt))}</span></div>`,
      )
      .join('');
  positionTooltip(ev);
}

export function showAreaTooltip(point: AreaPoint, index: number, ev: { clientX: number; clientY: number }): void {
  const tt = byId('dashTooltip');
  if (!tt) return;
  const model = state.cm;
  const maPoint = model && 'maPoints' in model ? model.maPoints[index] : undefined;
  const entry = state.te[index];
  const tokens = entry?.tokens ?? (state.mt === 'tokens' ? point.value : 0);
  const cost = entry?.cost ?? (state.mt === 'cost' ? point.value : 0);

  let topClientLabel = '—';
  if (entry?.perClient && Object.keys(entry.perClient).length > 0) {
    const ranked = Object.entries(entry.perClient).sort(
      (a, b) => (b[1][state.mt] || 0) - (a[1][state.mt] || 0),
    );
    const [clientId] = ranked[0];
    topClientLabel = getVendorLabel(clientId, clientId);
  }

  const maText = maPoint ? formatMetricVal(maPoint.value, state.mt) : '—';
  const diffPct = maPoint && maPoint.value > 0 ? ((point.value - maPoint.value) / maPoint.value) * 100 : 0;
  const diffText = `${diffPct >= 0 ? '+' : ''}${diffPct.toFixed(1)}%`;
  const diffClass = diffPct >= 0 ? 'is-up' : 'is-down';
  const maUnit = state.bk === 'month' ? '7 月均值' : state.bk === 'week' ? '7 周均值' : '7 日均值';
  const maRow = maPoint
    ? `<div class="tt-row"><span class="tt-name">${maUnit}</span><span class="tt-val">${escapeXml(maText)}</span><span class="tt-badge ${diffClass}">${escapeXml(diffText)}</span></div>`
    : '';

  const pointHead = state.bk === 'day' ? longDateZh(point.label) : formatBucketLong(point.label);
  tt.innerHTML =
    `<div class="tt-head">${escapeXml(pointHead)}</div>`
    + `<div class="tt-row"><span class="tt-name">用量</span><span class="tt-val">${escapeXml(formatExactTokens(tokens))}</span></div>`
    + `<div class="tt-row"><span class="tt-name">费用</span><span class="tt-val">${escapeXml(formatCost(cost))}</span></div>`
    + maRow
    + `<div class="tt-row"><span class="tt-name">主力工具</span><span class="tt-val">${escapeXml(topClientLabel)}</span></div>`;
  positionTooltip(ev);
}
