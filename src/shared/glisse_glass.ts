// Zero-React native Glisse Liquid Glass engine:
// 1. Static cached rimMap generator (45-deg specular highlight + bounce + 0.5px rim, 0% idle CPU)
// 2. Spring-based pointer press physics (Glisse POINTER constants, settles & stops rAF)
// 3. Respects prefers-reduced-motion, prefers-reduced-transparency & data-glisse-refraction="off"

export interface RimMapOptions {
  theme?: 'dark' | 'light' | 'obsidian';
  shine?: number;
  dpr?: number;
}

export interface RimMapData {
  key: string;
  width: number;
  height: number;
  radius: number;
  data: Uint8ClampedArray;
  dataUrl: string | null;
}

const MAX_RIM_CACHE = 64;
const rimCache = new Map<string, RimMapData>();

const DEFAULT_RIM_SELECTOR = [
  '[data-glisse-rim]',
  '.lg-glass',
  '.home-card',
  '.bridge-bar',
  '.limit-provider-card',
  '.subview-card',
  '.cmp-card',
  '.trend-chart-card',
  '.dash-panel-card',
  '.dash-cards',
  '.dash-proj-card',
  '.approve-card',
].join(', ');

export const MAX_RIM_TEXTURE_DIM = 1024;
export const MAX_RIM_ASPECT_RATIO = 12;

export function shouldUseCssRimFallback(width: number, height: number): boolean {
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) return true;
  if (width > MAX_RIM_TEXTURE_DIM || height > MAX_RIM_TEXTURE_DIM) return true;
  const minDim = Math.min(width, height);
  const maxDim = Math.max(width, height);
  return maxDim / minDim > MAX_RIM_ASPECT_RATIO;
}

const DEFAULT_PRESS_SELECTOR = [
  '.lg-interactive:not(.ios-switch)',
  '.ctrl-btn',
  '.micro-btn',
  '.period-pill',
  '.currency-seg-btn',
  '.skin-card',
  '.hub-task-card',
  '.hub-big-btn',
  '.dash-mini-btn',
  '.fp-rb',
  '.approve-btn',
].join(', ');

// Glisse POINTER spring parameters (grow=6, press=[417.6, 29.2], release=[230, 23.7])
const PRESS_STIFFNESS = 417.6;
const PRESS_DAMPING = 29.2;
const RELEASE_STIFFNESS = 230;
const RELEASE_DAMPING = 23.7;
const PRESS_GROW_PX = 6;

export function clearRimCache(): void {
  rimCache.clear();
}

export function getRimCacheSize(): number {
  return rimCache.size;
}

export function isReducedMotion(win: Window | null | undefined = typeof window !== 'undefined' ? window : null): boolean {
  try {
    return Boolean(win && typeof win.matchMedia === 'function' && win.matchMedia('(prefers-reduced-motion: reduce)').matches);
  } catch {
    return false;
  }
}

export function isReducedTransparency(win: Window | null | undefined = typeof window !== 'undefined' ? window : null): boolean {
  try {
    return Boolean(win && typeof win.matchMedia === 'function' && win.matchMedia('(prefers-reduced-transparency: reduce)').matches);
  } catch {
    return false;
  }
}

function sdRoundedBox(px: number, py: number, halfW: number, halfH: number, r: number): number {
  const qx = Math.abs(px) - halfW + r;
  const qy = Math.abs(py) - halfH + r;
  const ox = Math.max(qx, 0);
  const oy = Math.max(qy, 0);
  return Math.hypot(ox, oy) + Math.min(Math.max(qx, qy), 0) - r;
}

function encodeRimDataUrl(width: number, height: number, data: Uint8ClampedArray): string | null {
  if (typeof document === 'undefined') return null;
  try {
    const cv = document.createElement('canvas');
    cv.width = width;
    cv.height = height;
    const ctx = cv.getContext('2d');
    if (!ctx || typeof ctx.createImageData !== 'function') return null;
    const img = ctx.createImageData(width, height);
    img.data.set(data);
    ctx.putImageData(img, 0, 0);
    return cv.toDataURL('image/png');
  } catch {
    return null;
  }
}

/**
 * Generates & caches a static Glisse specular rim texture (45-deg primary top-left highlight,
 * opposite bounce reflection, and crisp 0.5-1.25px outer edge line).
 */
export function computeRimData(
  width: number,
  height: number,
  radius: number,
  options: RimMapOptions = {},
): RimMapData {
  const w = Math.max(8, Math.min(1024, Math.round(width)));
  const h = Math.max(8, Math.min(1024, Math.round(height)));
  const r = Math.max(0, Math.min(Math.min(w, h) * 0.5, Math.round(radius)));
  const theme = options.theme === 'light' ? 'light' : 'dark';
  const shine = Math.max(0, Math.min(1, options.shine ?? (theme === 'light' ? 0.65 : 0.85)));
  const key = `${w}x${h}x${r}x${theme}x${shine.toFixed(2)}`;

  const hit = rimCache.get(key);
  if (hit) return hit;

  const data = new Uint8ClampedArray(w * h * 4);
  const halfW = w * 0.5;
  const halfH = h * 0.5;
  const rgb = theme === 'light' ? [255, 255, 255] : [245, 250, 255];
  const invLen = Math.SQRT1_2; // 45-degree unit light vector (-1, -1) / sqrt(2)

  for (let y = 0; y < h; y += 1) {
    const py = y + 0.5 - halfH;
    const rowOff = y * w * 4;
    for (let x = 0; x < w; x += 1) {
      const px = x + 0.5 - halfW;
      const dist = sdRoundedBox(px, py, halfW - 0.5, halfH - 0.5, r);
      // Only illuminate the thin inner rim band (-1.6px .. +0.6px)
      if (dist > 0.65 || dist < -2.2) continue;

      const edgeMask = 1 - Math.min(1, Math.abs(dist) / 1.65);
      const normDist = Math.hypot(px, py) || 1;
      const nx = px / normDist;
      const ny = py / normDist;
      // Primary 45-deg top-left highlight + subtle bottom-right bounce
      const primary = Math.max(0, (-nx - ny) * invLen);
      const secondary = Math.max(0, (nx + ny) * invLen) * 0.36;
      const baseLine = 0.14;
      const intensity = Math.min(1, (baseLine + primary * 0.82 + secondary) * edgeMask * shine);
      if (intensity <= 0.004) continue;

      const idx = rowOff + x * 4;
      data[idx] = rgb[0];
      data[idx + 1] = rgb[1];
      data[idx + 2] = rgb[2];
      data[idx + 3] = Math.round(intensity * 255);
    }
  }

  const entry: RimMapData = {
    key,
    width: w,
    height: h,
    radius: r,
    data,
    dataUrl: encodeRimDataUrl(w, h, data),
  };

  if (rimCache.size >= MAX_RIM_CACHE) {
    const oldest = rimCache.keys().next().value;
    if (oldest !== undefined) rimCache.delete(oldest);
  }
  rimCache.set(key, entry);
  return entry;
}

interface SpringState {
  scale: number;
  vel: number;
  target: number;
  tx: number;
  ty: number;
  targetTx: number;
  targetTy: number;
  pressed: boolean;
  stiffness: number;
  damping: number;
  rafId: number;
  lastTs: number;
}

/**
 * Attaches lightweight delegated pointer spring press physics (zero idle rAF loop).
 */
export function attachGlissePress(
  root: Document | HTMLElement | null | undefined,
  selector: string = DEFAULT_PRESS_SELECTOR,
): () => void {
  if (!root || typeof root.addEventListener !== 'function') return () => {};

  const springs = new WeakMap<HTMLElement, SpringState>();
  const activeEls = new Set<HTMLElement>();

  const stopSpring = (el: HTMLElement, s: SpringState): void => {
    if (s.rafId && typeof window !== 'undefined') {
      window.cancelAnimationFrame(s.rafId);
      s.rafId = 0;
    }
    activeEls.delete(el);
  };

  const applyVars = (el: HTMLElement, s: SpringState): void => {
    el.style.setProperty('--lg-press-scale', s.scale.toFixed(4));
    el.style.setProperty('--lg-press-tx', `${s.tx.toFixed(2)}px`);
    el.style.setProperty('--lg-press-ty', `${s.ty.toFixed(2)}px`);
  };

  const resetSpring = (el: HTMLElement, s: SpringState): void => {
    stopSpring(el, s);
    s.pressed = false;
    s.scale = s.target = 1;
    s.vel = s.tx = s.ty = s.targetTx = s.targetTy = 0;
    for (const key of ['--lg-press-scale', '--lg-press-tx', '--lg-press-ty', '--lg-x', '--lg-y']) {
      el.style.removeProperty(key);
    }
  };

  const step = (el: HTMLElement, s: SpringState, now: number): void => {
    const dt = Math.min(0.032, Math.max(0.004, (now - s.lastTs) / 1000));
    s.lastTs = now;

    if (isReducedMotion() || !el.isConnected) {
      resetSpring(el, s);
      return;
    }

    const force = -s.stiffness * (s.scale - s.target) - s.damping * s.vel;
    s.vel += force * dt;
    s.scale += s.vel * dt;
    const lerp = Math.min(1, dt * 18);
    s.tx += (s.targetTx - s.tx) * lerp;
    s.ty += (s.targetTy - s.ty) * lerp;

    // Settle while held as well. A new pointer position restarts the spring.
    const settled =
      Math.abs(s.scale - s.target) < 0.0008 &&
      Math.abs(s.vel) < 0.002 &&
      Math.abs(s.tx - s.targetTx) < 0.05 &&
      Math.abs(s.ty - s.targetTy) < 0.05;

    if (settled) {
      s.scale = s.target;
      s.vel = 0;
      s.tx = s.targetTx;
      s.ty = s.targetTy;
      if (s.pressed) {
        applyVars(el, s);
        stopSpring(el, s);
      } else {
        resetSpring(el, s);
      }
      return;
    }
    applyVars(el, s);
    if (typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function') {
      s.rafId = window.requestAnimationFrame((ts) => step(el, s, ts));
    }
  };

  const startSpring = (el: HTMLElement, s: SpringState): void => {
    if (isReducedMotion() || typeof window === 'undefined' || typeof window.requestAnimationFrame !== 'function') {
      resetSpring(el, s);
      return;
    }
    activeEls.add(el);
    if (!s.rafId) {
      s.lastTs = performance.now();
      s.rafId = window.requestAnimationFrame((ts) => step(el, s, ts));
    }
  };

  const findTarget = (evTarget: EventTarget | null): HTMLElement | null => {
    if (!evTarget || typeof (evTarget as Element).closest !== 'function') return null;
    const el = (evTarget as Element).closest(selector);
    if (!(el instanceof HTMLElement)) return null;
    if (el.classList.contains('ios-switch')) return null;
    if ((el as HTMLButtonElement).disabled || el.getAttribute('aria-disabled') === 'true') return null;
    return el;
  };

  let currentEl: HTMLElement | null = null;
  let pointerId: number | undefined;

  const onPointerDown = (ev: Event): void => {
    const pe = ev as PointerEvent;
    if (pe.isPrimary === false || pe.button !== 0) return;
    releaseCurrent();
    const el = findTarget(pe.target);
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const w = Math.max(24, rect.width);
    const growScale = Math.min(1.045, Math.max(0.96, 1 - PRESS_GROW_PX / (w * 3)));
    const s: SpringState = springs.get(el) ?? {
      scale: 1,
      vel: 0,
      target: 1,
      tx: 0,
      ty: 0,
      targetTx: 0,
      targetTy: 0,
      pressed: false,
      stiffness: PRESS_STIFFNESS,
      damping: PRESS_DAMPING,
      rafId: 0,
      lastTs: 0,
    };
    s.pressed = true;
    s.target = growScale;
    s.stiffness = PRESS_STIFFNESS;
    s.damping = PRESS_DAMPING;
    const rx = rect.width > 0 ? ((pe.clientX - rect.left) / rect.width) * 100 : 50;
    const ry = rect.height > 0 ? ((pe.clientY - rect.top) / rect.height) * 100 : 50;
    el.style.setProperty('--lg-x', `${rx.toFixed(1)}%`);
    el.style.setProperty('--lg-y', `${ry.toFixed(1)}%`);
    springs.set(el, s);
    currentEl = el;
    pointerId = pe.pointerId;
    startSpring(el, s);
  };

  const onPointerMove = (ev: Event): void => {
    const pe = ev as PointerEvent;
    if (pe.pointerId !== pointerId) return;
    const el = currentEl;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const rx = ((pe.clientX - rect.left) / rect.width) * 100;
    const ry = ((pe.clientY - rect.top) / rect.height) * 100;
    el.style.setProperty('--lg-x', `${Math.max(0, Math.min(100, rx)).toFixed(1)}%`);
    el.style.setProperty('--lg-y', `${Math.max(0, Math.min(100, ry)).toFixed(1)}%`);
    const s = springs.get(el);
    if (s && s.pressed && !isReducedMotion()) {
      const stretchDisabled =
        typeof getComputedStyle === 'function' &&
        getComputedStyle(el).getPropertyValue('--lg-press-stretch').trim() === 'none';
      if (!stretchDisabled) {
        s.targetTx = Math.max(-2, Math.min(2, (rx - 50) * 0.03));
        s.targetTy = Math.max(-2, Math.min(2, (ry - 50) * 0.03));
        if (!s.rafId) startSpring(el, s);
      }
    }
  };

  const releaseCurrent = (event?: Event): void => {
    if (!currentEl || (event && 'pointerId' in event && event.pointerId !== pointerId)) return;
    pointerId = undefined;
    const el = currentEl;
    currentEl = null;
    const s = springs.get(el);
    if (!s) return;
    s.pressed = false;
    s.target = 1;
    s.targetTx = 0;
    s.targetTy = 0;
    s.stiffness = RELEASE_STIFFNESS;
    s.damping = RELEASE_DAMPING;
    startSpring(el, s);
  };

  root.addEventListener('pointerdown', onPointerDown, { passive: true });
  root.addEventListener('pointermove', onPointerMove, { passive: true });
  root.addEventListener('pointerup', releaseCurrent, { passive: true });
  root.addEventListener('pointercancel', releaseCurrent, { passive: true });
  if (typeof window !== 'undefined') {
    window.addEventListener('blur', releaseCurrent);
  }

  return () => {
    root.removeEventListener('pointerdown', onPointerDown);
    root.removeEventListener('pointermove', onPointerMove);
    root.removeEventListener('pointerup', releaseCurrent);
    root.removeEventListener('pointercancel', releaseCurrent);
    if (typeof window !== 'undefined') {
      window.removeEventListener('blur', releaseCurrent);
    }
    releaseCurrent();
    for (const el of activeEls) {
      const s = springs.get(el);
      if (s) resetSpring(el, s);
    }
    activeEls.clear();
  };
}

/**
 * Initializes the Glisse Liquid Glass runtime for a window Document:
 * - Lazily computes & caches static rimMap textures on mount and resize (0% idle CPU)
 * - Attaches pointer spring press physics
 * - Cleans up all observers and listeners on returned dispose()
 */
export function initGlisseGlass(
  doc: Document | null | undefined = typeof document !== 'undefined' ? document : null,
  options: { rimSelector?: string; pressSelector?: string } = {},
): () => void {
  if (!doc || !doc.documentElement || typeof doc.querySelectorAll !== 'function') {
    return () => {};
  }

  const rootEl = doc.documentElement;
  const rimSelector = options.rimSelector ?? DEFAULT_RIM_SELECTOR;
  const pressSelector = options.pressSelector ?? DEFAULT_PRESS_SELECTOR;
  const observed = new Set<HTMLElement>();

  const applyRimToElement = (el: HTMLElement): void => {
    if (rootEl.dataset.glisseRefraction === 'off' || isReducedTransparency()) {
      el.style.removeProperty('--lg-rim');
      delete el.dataset.glisseRimFallback;
      return;
    }
    const rect = el.getBoundingClientRect();
    if (rect.width < 12 || rect.height < 12) return;
    if (shouldUseCssRimFallback(rect.width, rect.height)) {
      el.style.removeProperty('--lg-rim');
      el.dataset.glisseRimFallback = 'css';
      return;
    }
    delete el.dataset.glisseRimFallback;
    let radius = 12;
    try {
      if (typeof getComputedStyle === 'function') {
        const parsed = Number.parseFloat(getComputedStyle(el).borderTopLeftRadius || '');
        if (Number.isFinite(parsed) && parsed >= 0) radius = parsed;
      }
    } catch {
      radius = 12;
    }
    const theme = rootEl.dataset.theme === 'light' ? 'light' : 'dark';
    const rim = computeRimData(rect.width, rect.height, radius, { theme });
    if (rim.dataUrl) {
      el.style.setProperty('--lg-rim', `url("${rim.dataUrl}")`);
    }
  };

  const ro =
    typeof ResizeObserver === 'function'
      ? new ResizeObserver((entries) => {
          for (const entry of entries) {
            if (entry.target instanceof HTMLElement) {
              applyRimToElement(entry.target);
            }
          }
        })
      : null;

  const scanElements = (): void => {
    try {
      const nodes = doc.querySelectorAll<HTMLElement>(rimSelector);
      nodes.forEach((el) => {
        if (!observed.has(el)) {
          observed.add(el);
          ro?.observe(el);
        }
        applyRimToElement(el);
      });
    } catch {
      // Ignore query failures in restricted mock DOMs
    }
  };

  scanElements();

  const mo =
    typeof MutationObserver === 'function'
      ? new MutationObserver(() => scanElements())
      : null;
  if (doc.body && mo) {
    mo.observe(doc.body, { childList: true, subtree: true });
  }
  const attrMo =
    typeof MutationObserver === 'function'
      ? new MutationObserver(() => {
          for (const el of observed) applyRimToElement(el);
        })
      : null;
  attrMo?.observe(rootEl, {
    attributes: true,
    attributeFilter: ['data-theme', 'data-theme-preset', 'data-glisse-refraction'],
  });

  const detachPress = attachGlissePress(doc, pressSelector);
  const detachSwitchPulse = attachSwitchPulse(doc);

  return () => {
    detachSwitchPulse();
    detachPress();
    ro?.disconnect();
    mo?.disconnect();
    attrMo?.disconnect();
    observed.clear();
  };
}

/**
 * Lightweight delegated droplet pulse for `.ios-switch` on toggle (click / Space) and label press.
 */
export function attachSwitchPulse(
  root: Document | HTMLElement | null | undefined,
  pulseMs = 180,
): () => void {
  if (!root || typeof root.addEventListener !== 'function') return () => {};

  const timers = new Map<HTMLElement, ReturnType<typeof setTimeout>>();
  let pressingEl: HTMLElement | null = null;

  const findSwitch = (target: EventTarget | null): HTMLInputElement | null => {
    if (!target || typeof (target as Element).closest !== 'function') return null;
    const el = target as Element;
    const direct = el.closest('input.ios-switch');
    if (direct && typeof (direct as HTMLInputElement).disabled === 'boolean') {
      return (direct as HTMLInputElement).disabled ? null : (direct as HTMLInputElement);
    }
    const lbl = el.closest('label');
    const nested = lbl?.querySelector?.('input.ios-switch') ?? null;
    if (nested && !(nested as HTMLInputElement).disabled) {
      return nested as HTMLInputElement;
    }
    return null;
  };

  const clearPress = (): void => {
    if (!pressingEl) return;
    pressingEl.classList.remove('is-pressing');
    pressingEl = null;
  };

  const triggerPulse = (sw: HTMLElement): void => {
    if (isReducedMotion()) return;
    const prev = timers.get(sw);
    if (prev !== undefined) clearTimeout(prev);
    sw.classList.add('is-switching');
    const tid = setTimeout(() => {
      timers.delete(sw);
      sw.classList.remove('is-switching');
    }, pulseMs);
    timers.set(sw, tid);
  };

  const onPointerDown = (ev: Event): void => {
    const pe = ev as PointerEvent;
    if (pe.isPrimary === false || (typeof pe.button === 'number' && pe.button !== 0)) return;
    clearPress();
    if (isReducedMotion()) return;
    const sw = findSwitch(pe.target);
    if (!sw) return;
    sw.classList.add('is-pressing');
    pressingEl = sw;
  };

  const onChange = (ev: Event): void => {
    const sw = findSwitch(ev.target);
    if (!sw) return;
    triggerPulse(sw);
  };

  root.addEventListener('pointerdown', onPointerDown, { passive: true });
  root.addEventListener('pointerup', clearPress, { passive: true });
  root.addEventListener('pointercancel', clearPress, { passive: true });
  root.addEventListener('pointerleave', clearPress, { passive: true });
  root.addEventListener('change', onChange);
  if (typeof document !== 'undefined') {
    document.addEventListener('mouseleave', clearPress);
  }
  if (typeof window !== 'undefined') {
    window.addEventListener('blur', clearPress);
  }

  return () => {
    root.removeEventListener('pointerdown', onPointerDown);
    root.removeEventListener('pointerup', clearPress);
    root.removeEventListener('pointercancel', clearPress);
    root.removeEventListener('pointerleave', clearPress);
    root.removeEventListener('change', onChange);
    if (typeof document !== 'undefined') {
      document.removeEventListener('mouseleave', clearPress);
    }
    if (typeof window !== 'undefined') {
      window.removeEventListener('blur', clearPress);
    }
    clearPress();
    for (const [el, tid] of timers.entries()) {
      clearTimeout(tid);
      el.classList.remove('is-switching');
    }
    timers.clear();
  };
}
