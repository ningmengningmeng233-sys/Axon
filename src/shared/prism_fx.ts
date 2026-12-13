// Obsidian Prism — 1:1 2D Canvas Near-Field Radial Rim & Mirror Reflection Engine
// Adapted from DreamSkin Prism v4.1 (prism-rim-canvas.js):
// - Idle / far from edges: canvas is completely clear (zero static rainbow border!)
// - Shell rim: near-field radial chromatic dispersion fading smoothly to 0% alpha
// - Inner cards: subtle Obsidian mirror reflection + crisp near-field specular silver rim

type RimTone = 'default' | 'warm' | 'light';
type RimStop = readonly [number, string];

interface RimEntry {
  el: HTMLElement;
  mode: 'prism' | 'mirror';
  cv: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
  rect: DOMRect | null;
  radius: number;
  wasCleared: boolean;
  lastSig: string;
  lastX: number;
  lastY: number;
}

const SHELL_SELECTOR = '.shell, .dash-shell';
const CARD_SELECTOR = [
  '.home-card',
  '.bridge-bar',
  '.session-card',
  '.limit-provider-card',
  '.bd-row',
  '.subview-card',
  '.cmp-card',
  '.trend-chart-card',
  '.dash-panel-card',
  '.dash-cards',
  '.dash-breakdown-col',
  '.dash-proj-card',
  '.dash-limit-card',
].join(', ');
const RIM_CANVAS_CLASS = 'prism-rim-cv';

const RIM_PALETTES: Readonly<Record<RimTone, ReadonlyArray<RimStop>>> = {
  default: [
    [0, 'rgba(255,255,255,0.92)'],
    [0.24, '#4285F4'],
    [0.5, '#9B72CB'],
    [0.74, '#EA4335'],
    [0.92, '#FBBC04'],
    [1, 'rgba(251,188,4,0)'],
  ],
  warm: [
    [0, 'rgba(255,246,238,0.90)'],
    [0.26, '#F6BD60'],
    [0.54, '#F0A37E'],
    [0.82, '#D97757'],
    [1, 'rgba(217,119,87,0)'],
  ],
  light: [
    [0, 'rgba(37,99,235,0.82)'],
    [0.34, '#7C3AED'],
    [0.66, '#EA4335'],
    [0.9, '#D97706'],
    [1, 'rgba(217,119,6,0)'],
  ],
};

function addStops(grad: CanvasGradient, stops: ReadonlyArray<RimStop>): CanvasGradient {
  for (const [offset, color] of stops) {
    grad.addColorStop(offset, color);
  }
  return grad;
}

function traceRoundRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
): void {
  const cr = Math.max(0, Math.min(r, w * 0.5, h * 0.5));
  ctx.beginPath();
  if (typeof ctx.roundRect === 'function') {
    ctx.roundRect(x, y, w, h, cr);
    return;
  }
  ctx.moveTo(x + cr, y);
  ctx.arcTo(x + w, y, x + w, y + h, cr);
  ctx.arcTo(x + w, y + h, x, y + h, cr);
  ctx.arcTo(x, y + h, x, y, cr);
  ctx.arcTo(x, y, x + w, y, cr);
  ctx.closePath();
}

function readBorderRadius(el: HTMLElement, fallback: number): number {
  try {
    const v = Number.parseFloat(getComputedStyle(el).borderTopLeftRadius || '');
    return Number.isFinite(v) && v >= 0 ? v : fallback;
  } catch {
    return fallback;
  }
}

export function installPrismPointerFx(doc: Document = document): () => void {
  const root = doc.documentElement;
  let rafId = 0;
  let idleTimer = 0;
  let pointerX = -9999;
  let pointerY = -9999;
  let entries: RimEntry[] = [];
  let cacheDirty = true;
  let lastPaintAt = 0;
  let throttleId = 0;
  const MIN_FRAME_MS = 32;
  let destroyed = false;

  const motionMq =
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-reduced-motion: reduce)')
      : null;
  let reducedMotion = Boolean(motionMq?.matches);

  const isSurfaceFxEnabled = (): boolean =>
    !reducedMotion &&
    (root.dataset.surfaceStyle === 'optical' ||
      root.dataset.surfaceStyle === 'glass' ||
      root.dataset.themePreset === 'smoked-glass');
  const resolveTone = (): RimTone => {
    if (root.dataset.theme === 'light') return 'light';
    if (root.dataset.themePreset === 'warm-carbon') return 'warm';
    return 'default';
  };

  const clearIdleTimer = (): void => {
    if (idleTimer) {
      window.clearTimeout(idleTimer);
      idleTimer = 0;
    }
  };

  const zeroCanvas = (cv: HTMLCanvasElement): void => {
    if (cv.width || cv.height) {
      cv.width = 0;
      cv.height = 0;
    }
  };

  const clearEntry = (entry: RimEntry): void => {
    entry.lastSig = '';
    if (!entry.wasCleared && entry.cv.width > 0 && entry.cv.height > 0) {
      entry.ctx.clearRect(0, 0, entry.cv.width, entry.cv.height);
      entry.wasCleared = true;
    }
  };

  const shrinkCleared = (forceAll: boolean): void => {
    clearIdleTimer();
    for (const entry of entries) {
      if (forceAll || entry.wasCleared) {
        entry.lastSig = '';
        entry.wasCleared = true;
        zeroCanvas(entry.cv);
      }
    }
  };

  const armIdleShrink = (): void => {
    if (destroyed) return;
    if (!entries.some((e) => e.wasCleared && (e.cv.width > 0 || e.cv.height > 0))) {
      clearIdleTimer();
      return;
    }
    if (!idleTimer) {
      idleTimer = window.setTimeout(() => shrinkCleared(false), 1800);
    }
  };

  const removeAllCanvases = (): void => {
    clearIdleTimer();
    for (const entry of entries) {
      zeroCanvas(entry.cv);
      entry.cv.remove();
    }
    entries = [];
    cacheDirty = true;
  };

  const ensureCanvas = (el: HTMLElement, mode: 'prism' | 'mirror'): RimEntry | null => {
    let cv: HTMLCanvasElement | null = null;
    for (let c = el.firstElementChild; c; c = c.nextElementSibling) {
      if (c instanceof HTMLCanvasElement && c.classList.contains(RIM_CANVAS_CLASS)) {
        cv = c;
        break;
      }
    }
    if (!cv) {
      cv = doc.createElement('canvas');
      cv.className = `${RIM_CANVAS_CLASS} ${mode === 'prism' ? 'prism-rim-shell' : 'prism-rim-card'}`;
      cv.width = 0;
      cv.height = 0;
      cv.setAttribute('aria-hidden', 'true');
      el.appendChild(cv);
    }
    const ctx = cv.getContext('2d');
    if (!ctx || typeof ctx.createRadialGradient !== 'function') {
      cv.remove();
      return null;
    }
    return {
      el,
      mode,
      cv,
      ctx,
      rect: null,
      radius: readBorderRadius(el, mode === 'prism' ? 12 : 10),
      wasCleared: true,
      lastSig: '',
      lastX: -9999,
      lastY: -9999,
    };
  };

  const rebuildEntries = (): void => {
    if (!isSurfaceFxEnabled()) {
      removeAllCanvases();
      return;
    }
    const prevMap = new Map<HTMLElement, RimEntry>();
    for (const e of entries) prevMap.set(e.el, e);

    const next: RimEntry[] = [];
    const seen = new Set<HTMLElement>();

    const attach = (el: HTMLElement, mode: 'prism' | 'mirror'): void => {
      if (seen.has(el) || el.hidden || (el.offsetParent === null && el.getClientRects().length === 0)) return;
      seen.add(el);
      const prev = prevMap.get(el);
      if (prev && prev.cv.isConnected && prev.mode === mode) {
        prev.rect = el.getBoundingClientRect();
        prev.radius = readBorderRadius(el, mode === 'prism' ? 12 : 10);
        next.push(prev);
        return;
      }
      const created = ensureCanvas(el, mode);
      if (created) {
        created.rect = el.getBoundingClientRect();
        next.push(created);
      }
    };

    doc.querySelectorAll<HTMLElement>(SHELL_SELECTOR).forEach((el) => attach(el, 'prism'));
    doc.querySelectorAll<HTMLElement>(CARD_SELECTOR).forEach((el) => attach(el, 'mirror'));

    for (const [el, old] of prevMap) {
      if (!seen.has(el)) {
        zeroCanvas(old.cv);
        old.cv.remove();
      }
    }
    entries = next;
    cacheDirty = false;
  };

  const paintEntry = (entry: RimEntry, tone: RimTone, dpr: number): void => {
    const rect = entry.rect;
    if (!rect || rect.width < 8 || rect.height < 8 || pointerX < -1000) {
      clearEntry(entry);
      return;
    }

    const maxR = entry.mode === 'prism' ? 240 : 200;
    const inRange =
      pointerX >= rect.left - maxR &&
      pointerX <= rect.right + maxR &&
      pointerY >= rect.top - maxR &&
      pointerY <= rect.bottom + maxR;

    if (!inRange) {
      clearEntry(entry);
      return;
    }

    const localX = pointerX - rect.left;
    const localY = pointerY - rect.top;

    // For outer shell prism rim: softly fade in ONLY when pointer approaches any window edge (< 155px),
    // preventing harsh full-time borders while browsing in the middle of the window.
    let effAlpha = 1;
    if (entry.mode === 'prism') {
      const edgeDist = Math.min(
        Math.abs(localX),
        Math.abs(rect.width - localX),
        Math.abs(localY),
        Math.abs(rect.height - localY),
      );
      if (edgeDist >= 155) {
        clearEntry(entry);
        return;
      }
      const t = Math.max(0, 1 - edgeDist / 155);
      effAlpha = t * t * (3 - 2 * t) * 0.92;
    }

    const w = Math.max(4, Math.round(rect.width * dpr));
    const h = Math.max(4, Math.round(rect.height * dpr));
    const gradR = entry.mode === 'prism' ? 215 : 185;
    const sig = `${w}|${h}|${tone}|${entry.radius}|${effAlpha.toFixed(2)}`;
    if (
      !entry.wasCleared &&
      entry.cv.width === w &&
      entry.cv.height === h &&
      entry.lastSig === sig &&
      Math.abs(localX - entry.lastX) < 3.2 &&
      Math.abs(localY - entry.lastY) < 3.2
    ) {
      return;
    }

    if (entry.cv.width !== w || entry.cv.height !== h) {
      entry.cv.width = w;
      entry.cv.height = h;
    }
    entry.wasCleared = false;
    entry.lastSig = sig;
    entry.lastX = localX;
    entry.lastY = localY;

    const ctx = entry.ctx;
    ctx.clearRect(0, 0, w, h);

    const gx = localX * dpr;
    const gy = localY * dpr;
    const gr = gradR * dpr;
    const inset = 0.75 * dpr;
    const rw = Math.max(2, w - inset * 2);
    const rh = Math.max(2, h - inset * 2);
    const rr = Math.min(rw * 0.5, rh * 0.5, entry.radius * dpr);

    ctx.save();
    if (entry.mode === 'mirror') {
      // 1:1 Obsidian mirror surface reflection inside card clip
      ctx.save();
      traceRoundRect(ctx, 0, 0, w, h, Math.min(w * 0.5, h * 0.5, entry.radius * dpr));
      ctx.clip();
      const surfStops: ReadonlyArray<RimStop> =
        tone === 'light'
          ? [
              [0, 'rgba(37,99,235,0.036)'],
              [0.5, 'rgba(37,99,235,0.012)'],
              [1, 'rgba(37,99,235,0)'],
            ]
          : tone === 'warm'
            ? [
                [0, 'rgba(255,244,232,0.052)'],
                [0.45, 'rgba(240,186,144,0.018)'],
                [1, 'rgba(217,119,87,0)'],
              ]
            : [
                [0, 'rgba(238,245,255,0.055)'],
                [0.45, 'rgba(206,224,250,0.020)'],
                [1, 'rgba(180,202,238,0)'],
              ];
      ctx.fillStyle = addStops(ctx.createRadialGradient(gx, gy, 0, gx, gy, 195 * dpr), surfStops);
      ctx.fillRect(0, 0, w, h);
      ctx.restore();

      // Specular silver / warm / blue near-field card hairline stroke
      const rimStops: ReadonlyArray<RimStop> =
        tone === 'light'
          ? [
              [0, 'rgba(30,64,175,0.44)'],
              [0.42, 'rgba(59,130,246,0.16)'],
              [1, 'rgba(59,130,246,0)'],
            ]
          : tone === 'warm'
            ? [
                [0, 'rgba(255,248,238,0.72)'],
                [0.28, 'rgba(246,208,168,0.34)'],
                [0.6, 'rgba(217,119,87,0.10)'],
                [1, 'rgba(217,119,87,0)'],
              ]
            : [
                [0, 'rgba(255,255,255,0.78)'],
                [0.26, 'rgba(226,236,252,0.38)'],
                [0.56, 'rgba(186,202,228,0.12)'],
                [0.86, 'rgba(148,168,198,0.02)'],
                [1, 'rgba(148,168,198,0)'],
              ];
      traceRoundRect(ctx, inset, inset, rw, rh, rr);
      ctx.lineWidth = 1.25 * dpr;
      ctx.strokeStyle = addStops(ctx.createRadialGradient(gx, gy, 0, gx, gy, gr), rimStops);
      ctx.stroke();
    } else {
      // 1:1 Obsidian Prism near-field chromatic dispersion stroke on outer shell
      ctx.globalAlpha = effAlpha;
      traceRoundRect(ctx, inset, inset, rw, rh, rr);
      ctx.lineWidth = 1.45 * dpr;
      ctx.strokeStyle = addStops(ctx.createRadialGradient(gx, gy, 0, gx, gy, gr), RIM_PALETTES[tone]);
      ctx.stroke();
    }
    ctx.restore();
  };

  const paint = (): void => {
    rafId = 0;
    if (destroyed) return;
    if (!isSurfaceFxEnabled() || doc.visibilityState === 'hidden') {
      shrinkCleared(true);
      return;
    }
    const now = performance.now();
    if (now - lastPaintAt < MIN_FRAME_MS) {
      if (!throttleId && !destroyed) {
        throttleId = window.setTimeout(() => {
          throttleId = 0;
          schedule();
        }, MIN_FRAME_MS - (now - lastPaintAt));
      }
      return;
    }
    lastPaintAt = now;
    if (cacheDirty || entries.length === 0 || entries.some((e) => !e.el.isConnected || !e.cv.isConnected)) {
      rebuildEntries();
    }
    const tone = resolveTone();
    // 1.0 DPR cuts full-window rim Canvas VRAM & GPU upload bandwidth by 56% with identical soft-edge quality
    const dpr = 1;
    for (const entry of entries) {
      paintEntry(entry, tone, dpr);
    }
    armIdleShrink();
  };

  const schedule = (): void => {
    if (!rafId && !destroyed) {
      rafId = window.requestAnimationFrame(paint);
    }
  };

  const onMove = (ev: PointerEvent): void => {
    if (!isSurfaceFxEnabled()) return;
    pointerX = ev.clientX;
    pointerY = ev.clientY;
    schedule();
  };

  const onReset = (): void => {
    pointerX = -9999;
    pointerY = -9999;
    if (rafId) {
      window.cancelAnimationFrame(rafId);
      rafId = 0;
    }
    if (throttleId) {
      window.clearTimeout(throttleId);
      throttleId = 0;
    }
    for (const e of entries) clearEntry(e);
    armIdleShrink();
  };

  const onBlurOrHidden = (): void => {
    onReset();
    shrinkCleared(true);
  };

  const onScrollOrResize = (): void => {
    cacheDirty = true;
    if (pointerX >= -1000 && isSurfaceFxEnabled()) schedule();
  };

  const onVisibility = (): void => {
    if (doc.visibilityState === 'hidden') {
      onBlurOrHidden();
    }
  };

  const onMotionChange = (ev: MediaQueryListEvent): void => {
    reducedMotion = ev.matches;
    if (reducedMotion) {
      onBlurOrHidden();
      removeAllCanvases();
    }
  };
  motionMq?.addEventListener?.('change', onMotionChange);

  const attrObserver =
    typeof MutationObserver === 'function'
      ? new MutationObserver(() => {
          cacheDirty = true;
          if (!isSurfaceFxEnabled()) {
            removeAllCanvases();
          } else if (pointerX >= -1000) {
            schedule();
          }
        })
      : null;
  attrObserver?.observe(root, {
    attributes: true,
    attributeFilter: ['data-surface-style', 'data-theme', 'data-theme-preset'],
  });

  doc.addEventListener('pointermove', onMove, { passive: true });
  doc.addEventListener('pointerleave', onReset);
  doc.addEventListener('scroll', onScrollOrResize, { passive: true, capture: true });
  window.addEventListener('resize', onScrollOrResize, { passive: true });
  window.addEventListener('blur', onBlurOrHidden);
  doc.addEventListener('visibilitychange', onVisibility);

  return () => {
    destroyed = true;
    if (rafId) window.cancelAnimationFrame(rafId);
    if (throttleId) window.clearTimeout(throttleId);
    motionMq?.removeEventListener?.('change', onMotionChange);
    attrObserver?.disconnect();
    doc.removeEventListener('pointermove', onMove);
    doc.removeEventListener('pointerleave', onReset);
    doc.removeEventListener('scroll', onScrollOrResize, true);
    window.removeEventListener('resize', onScrollOrResize);
    window.removeEventListener('blur', onBlurOrHidden);
    doc.removeEventListener('visibilitychange', onVisibility);
    removeAllCanvases();
  };
}
