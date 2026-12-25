import { escapeHtml, setAttr } from './format.ts';

export const SVG_NS = 'http://www.w3.org/2000/svg';

export function svgRound(v: number): number {
  return Math.round(v * 100) / 100;
}

export function escapeXml(value: unknown): string {
  return escapeHtml(String(value ?? ''));
}

export function mkSvg<K extends keyof SVGElementTagNameMap>(
  tag: K,
  attrs: Record<string, string | number>,
): SVGElementTagNameMap[K] {
  const el = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    setAttr(el, k, String(v));
  }
  return el;
}

export function straightLinePath(points: ReadonlyArray<{ x: number; y: number }>): string {
  return points.length
    ? points.map((p, i) => `${i === 0 ? 'M' : 'L'}${svgRound(p.x)},${svgRound(p.y)}`).join(' ')
    : '';
}

export function smoothLinePath(
  points: ReadonlyArray<{ x: number; y: number }>,
  bounds?: { minY: number; maxY: number },
): string {
  if (!points.length) return '';
  if (points.length < 3) return straightLinePath(points);
  const clampY = (val: number) =>
    bounds ? Math.max(bounds.minY, Math.min(bounds.maxY, val)) : val;
  let path = `M${svgRound(points[0].x)},${svgRound(points[0].y)}`;
  for (let i = 0; i < points.length - 1; i += 1) {
    const p0 = points[Math.max(0, i - 1)];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[Math.min(points.length - 1, i + 2)];
    const c1x = p1.x + (p2.x - p0.x) / 6;
    const c1y = clampY(p1.y + (p2.y - p0.y) / 6);
    const c2x = p2.x - (p3.x - p1.x) / 6;
    const c2y = clampY(p2.y - (p3.y - p1.y) / 6);
    path += ` C${svgRound(c1x)},${svgRound(c1y)} ${svgRound(c2x)},${svgRound(c2y)} ${svgRound(p2.x)},${svgRound(p2.y)}`;
  }
  return path;
}

export function closedAreaPath(
  linePath: string,
  points: ReadonlyArray<{ x: number; y: number }>,
  baselineY: number,
): string {
  if (!linePath || points.length <= 1) return '';
  const bY = svgRound(baselineY);
  return `${linePath} L${svgRound(points[points.length - 1].x)},${bY} L${svgRound(points[0].x)},${bY} Z`;
}

/** Trailing moving average; early points average the days available so far. */
export function movingAverageSeries(values: readonly number[], window = 7): number[] {
  const w = Math.max(1, Math.round(Number.isFinite(window) ? window : 7));
  const out: number[] = [];
  let sum = 0;
  for (let i = 0; i < values.length; i += 1) {
    const v = Number(values[i]);
    const cur = Number.isFinite(v) && v > 0 ? v : 0;
    sum += cur;
    if (i >= w) {
      const prev = Number(values[i - w]);
      sum -= Number.isFinite(prev) && prev > 0 ? prev : 0;
    }
    out.push(Math.max(0, sum / Math.min(i + 1, w)));
  }
  return out;
}

export function yAxisGridSvg(
  x: number,
  y: number,
  w: number,
  h: number,
  maxVal: number,
  ticks: number,
  formatTick: (v: number) => string,
  opts?: { labelXOffset?: number; labelYOffset?: number; labelClass?: string; ratios?: readonly number[] },
): string {
  const ratios = opts?.ratios;
  if (!ratios && !(ticks > 0)) return '';
  const lx = svgRound(x - (opts?.labelXOffset ?? 8));
  const lyOff = opts?.labelYOffset ?? 3;
  const lCls = opts?.labelClass ?? 'axis-label y-axis';
  const x1 = svgRound(x);
  const x2 = svgRound(x + w);
  const steps = ratios ?? Array.from({ length: ticks + 1 }, (_, i) => i / ticks);
  return steps
    .map((r) => {
      const yy = svgRound(y + h - h * r);
      return `<line class="grid-line" x1="${x1}" y1="${yy}" x2="${x2}" y2="${yy}"></line>`
        + `<text class="${lCls}" x="${lx}" y="${svgRound(yy + lyOff)}" text-anchor="end">${escapeXml(formatTick(maxVal * r))}</text>`;
    })
    .join('');
}

export function svgBaselineAndCrosshair(
  x: number,
  y: number,
  w: number,
  h: number,
  withCrosshair: boolean,
): [string, string] {
  const x1 = svgRound(x);
  const x2 = svgRound(x + w);
  const y1 = svgRound(y);
  const y2 = svgRound(y + h);
  const baseline = `<line class="axis-base" x1="${x1}" y1="${y2}" x2="${x2}" y2="${y2}"></line>`;
  const crosshair = withCrosshair
    ? `<g class="chart-crosshair" hidden><line class="crosshair-line crosshair-v" x1="0" y1="${y1}" x2="0" y2="${y2}"></line><line class="crosshair-line crosshair-h" x1="${x1}" y1="0" x2="${x2}" y2="0"></line></g>`
    : '';
  return [baseline, crosshair];
}

export function svgLinearGrad(
  id: string,
  attrs: string,
  stops: ReadonlyArray<readonly [string, string, number?]>,
): string {
  return `<linearGradient id="${escapeXml(id)}" ${attrs}>${stops
    .map(([off, col, op]) => `<stop offset="${off}" stop-color="${escapeXml(col)}"${op != null ? ` stop-opacity="${op}"` : ''}></stop>`)
    .join('')}</linearGradient>`;
}

export function renderEmptyChartBoxSvg(opts: {
  width: number;
  height: number;
  message: string;
  svgClass?: string;
  ariaLabel?: string;
  rx?: number;
  frame?: { x: number; y: number; w: number; h: number };
  includeHeight?: boolean;
}): string {
  const w = Math.max(240, Math.round(opts.width));
  const h = Math.max(96, Math.round(opts.height));
  const f = opts.frame ?? { x: 1, y: 1, w: w - 2, h: h - 2 };
  const cls = opts.svgClass ?? 'dash-chart dash-chart--empty';
  const aria = escapeXml(opts.ariaLabel ?? opts.message);
  const hAttr = opts.includeHeight === false ? '' : ' height="100%"';
  return (
    `<svg class="${cls}" viewBox="0 0 ${w} ${h}" width="100%"${hAttr} role="img" aria-label="${aria}">`
    + `<rect x="${f.x}" y="${f.y}" width="${f.w}" height="${f.h}" rx="${opts.rx ?? 10}" class="chart-empty-frame"></rect>`
    + `<text x="${w / 2}" y="${h / 2}" text-anchor="middle" dominant-baseline="middle" class="chart-empty-label">${escapeXml(opts.message)}</text>`
    + `</svg>`
  );
}

export function bindDebouncedResize(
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

export function initChartSliderAria(chartEl: HTMLElement, ariaLabel: string, count: number): void {
  if (!chartEl.hasAttribute('tabindex')) chartEl.tabIndex = 0;
  setAttr(chartEl, 'role', 'slider');
  setAttr(chartEl, 'aria-label', ariaLabel);
  setAttr(chartEl, 'aria-valuemin', '0');
  setAttr(chartEl, 'aria-valuemax', String(Math.max(0, count - 1)));
  chartEl.removeAttribute('aria-valuenow');
  chartEl.removeAttribute('aria-valuetext');
}

export function resolveSliderNavIndex(key: string, current: number, count: number): number | 'escape' | null {
  if (count <= 0) return null;
  if (key === 'Escape') return 'escape';
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  if (key === 'ArrowLeft') return current < 0 ? count - 1 : Math.max(0, current - 1);
  if (key === 'ArrowRight') return current < 0 ? 0 : Math.min(count - 1, current + 1);
  return null;
}
