import {
  INTEGRITY_KEY,
  packPayload,
  renderTile,
  type WatermarkPayload,
} from './codec.ts';

export interface SurfaceGrainHandle {
  update(): void;
  dispose(): void;
  setVisible(visible: boolean): void;
}

const DEVICE_STORAGE_KEY = 'lingohub.wm.d';
const TILE_DIM = 256;
const MAX_NORM_AMP = 3 / 255;
const RESIZE_DEBOUNCE_MS = 200;

let cachedDeviceId: number | null = null;

function generateRandomDeviceId(): number {
  let raw = 0;
  if (typeof globalThis.crypto !== 'undefined' && typeof globalThis.crypto.getRandomValues === 'function') {
    const buf = new Uint32Array(1);
    globalThis.crypto.getRandomValues(buf);
    raw = buf[0] & 0xffffff;
  } else {
    raw = Math.floor(Math.random() * 0x1000000) & 0xffffff;
  }
  return raw === 0 ? 1 : raw;
}

function getOrCreateDeviceId(): number {
  if (cachedDeviceId !== null) {
    return cachedDeviceId;
  }
  try {
    if (typeof window !== 'undefined' && window.localStorage) {
      const saved = window.localStorage.getItem(DEVICE_STORAGE_KEY);
      if (saved !== null) {
        const parsed = Number.parseInt(saved.trim(), 10);
        if (Number.isInteger(parsed) && parsed > 0 && parsed <= 0xffffff) {
          cachedDeviceId = parsed;
          return parsed;
        }
      }
      const next = generateRandomDeviceId();
      try {
        window.localStorage.setItem(DEVICE_STORAGE_KEY, String(next));
      } catch {
        // Ignore storage write failure in restricted contexts
      }
      cachedDeviceId = next;
      return next;
    }
  } catch {
    // Ignore localStorage access errors
  }
  const fallback = generateRandomDeviceId();
  cachedDeviceId = fallback;
  return fallback;
}

function parseCssColorRgb(raw: string): [number, number, number, number] | null {
  const s = raw.trim();
  if (!s || s === 'transparent') return null;

  const rgbMatch = /^rgba?\(\s*([\d.]+)\s*[,\s]\s*([\d.]+)\s*[,\s]\s*([\d.]+)(?:\s*[,/]\s*([\d.]+%?))?\s*\)$/i.exec(s);
  if (rgbMatch) {
    const r = Math.max(0, Math.min(255, Number(rgbMatch[1])));
    const g = Math.max(0, Math.min(255, Number(rgbMatch[2])));
    const b = Math.max(0, Math.min(255, Number(rgbMatch[3])));
    let a = 1;
    if (rgbMatch[4] !== undefined) {
      a = rgbMatch[4].endsWith('%')
        ? Number.parseFloat(rgbMatch[4]) / 100
        : Number(rgbMatch[4]);
    }
    if (!Number.isFinite(r) || !Number.isFinite(g) || !Number.isFinite(b) || !Number.isFinite(a)) {
      return null;
    }
    return [r, g, b, Math.max(0, Math.min(1, a))];
  }

  const hexMatch = /^#([0-9a-f]{6})$/i.exec(s);
  if (hexMatch) {
    const hex = hexMatch[1];
    return [
      Number.parseInt(hex.slice(0, 2), 16),
      Number.parseInt(hex.slice(2, 4), 16),
      Number.parseInt(hex.slice(4, 6), 16),
      1,
    ];
  }
  return null;
}

function rgbToLuminance(r: number, g: number, b: number): number {
  return Math.max(0, Math.min(1, (0.299 * r + 0.587 * g + 0.114 * b) / 255));
}

function estimateBackgroundLuminance(root: HTMLElement, doc: Document): number {
  if (typeof getComputedStyle === 'function') {
    let cur: Element | null = root;
    while (cur) {
      const bg = getComputedStyle(cur).backgroundColor;
      const parsed = parseCssColorRgb(bg);
      if (parsed && parsed[3] > 0.15) {
        return rgbToLuminance(parsed[0], parsed[1], parsed[2]);
      }
      cur = cur.parentElement;
    }

    const rootStyles = getComputedStyle(doc.documentElement);
    const floorToken = parseCssColorRgb(rootStyles.getPropertyValue('--surface-floor'));
    if (floorToken && floorToken[3] > 0.1) {
      return rgbToLuminance(floorToken[0], floorToken[1], floorToken[2]);
    }
    const glassTriplet = rootStyles.getPropertyValue('--glass-rgb').trim();
    if (glassTriplet) {
      const parts = glassTriplet.split(',').map((part) => Number(part.trim()));
      if (parts.length === 3 && parts.every((n) => Number.isFinite(n))) {
        return rgbToLuminance(parts[0], parts[1], parts[2]);
      }
    }
  }

  return doc.documentElement.dataset.theme === 'light' ? 0.94 : 0.06;
}

function isRootVisible(root: HTMLElement, doc: Document): boolean {
  if (!root.isConnected) return false;
  let cur: Element | null = root;
  while (cur) {
    if (cur instanceof HTMLElement) {
      if (cur.hidden || cur.classList.contains('hidden')) {
        return false;
      }
    }
    if (typeof getComputedStyle === 'function') {
      const cs = getComputedStyle(cur);
      if (cs.display === 'none' || cs.visibility === 'hidden') {
        return false;
      }
    }
    if (cur === doc.documentElement) break;
    cur = cur.parentElement;
  }
  return true;
}

const BAYER4: ReadonlyArray<number> = [
  0.5 / 16, 8.5 / 16, 2.5 / 16, 10.5 / 16,
  12.5 / 16, 4.5 / 16, 14.5 / 16, 6.5 / 16,
  3.5 / 16, 11.5 / 16, 1.5 / 16, 9.5 / 16,
  15.5 / 16, 7.5 / 16, 13.5 / 16, 5.5 / 16,
];

function ditherAlpha3(target: number, dither: number): number {
  const clamped = Math.max(0, Math.min(3, target));
  return Math.min(3, Math.max(0, Math.floor(clamped + dither)));
}

export function fillCompensatedTileRgba(tile: Float32Array, bgLum: number, rgba: Uint8ClampedArray): void {
  // Perceptually balanced gain: feathered dark-glass modulation avoids checkerboard artifacts while keeping q75+0.8x decode margin
  const darkPeak = 2.25;
  const lightPeak = 2.4;
  const midScale = 0.78;
  for (let y = 0; y < TILE_DIM; y++) {
    const rowOff = y * TILE_DIM;
    const bRow = (y & 3) << 2;
    for (let x = 0; x < TILE_DIM; x++) {
      const i = rowOff + x;
      const t255 = tile[i] * 255;
      const p = i * 4;
      const dither = BAYER4[bRow | (x & 3)];

      if (bgLum < 0.35) {
        const scaled = (t255 / 3) * darkPeak;
        const target = ((scaled + darkPeak) * 0.5) / Math.max(0.55, 1 - bgLum);
        rgba[p] = 255;
        rgba[p + 1] = 255;
        rgba[p + 2] = 255;
        rgba[p + 3] = ditherAlpha3(target, dither);
      } else if (bgLum > 0.65) {
        const scaled = (t255 / 3) * lightPeak;
        const target = ((lightPeak - scaled) * 0.5) / Math.max(0.55, bgLum);
        rgba[p] = 0;
        rgba[p + 1] = 0;
        rgba[p + 2] = 0;
        rgba[p + 3] = ditherAlpha3(target, dither);
      } else {
        const scaled = t255 * midScale;
        const fg = scaled >= 0 ? 255 : 0;
        const headroom = fg === 255 ? 1 - bgLum : bgLum;
        const target = Math.abs(scaled) / Math.max(0.4, headroom);
        rgba[p] = fg;
        rgba[p + 1] = fg;
        rgba[p + 2] = fg;
        rgba[p + 3] = ditherAlpha3(target, dither);
      }
    }
  }
}

function sanitizeValues(raw: [number, number, number]): [number, number, number] {
  return [
    Number.isFinite(raw[0]) ? raw[0] : 0,
    Number.isFinite(raw[1]) ? raw[1] : 0,
    Number.isFinite(raw[2]) ? raw[2] : 0,
  ];
}

export function mountWatermark(
  root: HTMLElement,
  getValues: () => { page: WatermarkPayload['page']; values: [number, number, number] },
): SurfaceGrainHandle {
  const doc = root?.ownerDocument ?? (typeof document !== 'undefined' ? document : null);
  if (!root || !doc || typeof doc.createElement !== 'function') {
    return {
      update() {},
      dispose() {},
      setVisible() {},
    };
  }

  const canvas = doc.createElement('canvas');
  const ctx = canvas.getContext('2d');
  if (!ctx) {
    return {
      update() {},
      dispose() {},
      setVisible() {},
    };
  }

  const tileCanvas = doc.createElement('canvas');
  tileCanvas.width = TILE_DIM;
  tileCanvas.height = TILE_DIM;
  const tileCtx = tileCanvas.getContext('2d');
  if (!tileCtx) {
    return {
      update() {},
      dispose() {},
      setVisible() {},
    };
  }
  const tileImgData = tileCtx.createImageData(TILE_DIM, TILE_DIM);

  canvas.className = 'lh-surface-grain';
  canvas.setAttribute('aria-hidden', 'true');
  canvas.style.position = 'fixed';
  canvas.style.inset = '0';
  canvas.style.width = '100%';
  canvas.style.height = '100%';
  canvas.style.pointerEvents = 'none';
  canvas.style.zIndex = '2147483646';

  const host = doc.body ?? root;
  host.appendChild(canvas);

  let disposed = false;
  let explicitVisible = true;
  let renderSeq = 0;
  let resizeTimer = 0;
  let lastDrawSig = '';
  let lastTileSig = '';
  let cachedTile: Float32Array | null = null;
  let cachedPatternSig = '';

  const clearAndHide = (): void => {
    renderSeq += 1;
    canvas.hidden = true;
    canvas.style.display = 'none';
    if (canvas.width > 0 && canvas.height > 0) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
    }
    lastDrawSig = '';
  };

  const renderNow = async (): Promise<void> => {
    if (disposed) return;
    if (!explicitVisible || !isRootVisible(root, doc)) {
      clearAndHide();
      return;
    }

    const seq = ++renderSeq;
    const win = doc.defaultView;
    const dpr = win && Number.isFinite(win.devicePixelRatio) && win.devicePixelRatio > 0
      ? win.devicePixelRatio
      : 1;
    const cssW = win && win.innerWidth > 0 ? win.innerWidth : doc.documentElement.clientWidth || root.clientWidth;
    const cssH = win && win.innerHeight > 0 ? win.innerHeight : doc.documentElement.clientHeight || root.clientHeight;
    const pixelW = Math.max(1, Math.round(cssW * dpr));
    const pixelH = Math.max(1, Math.round(cssH * dpr));
    if (cssW <= 0 || cssH <= 0) {
      clearAndHide();
      return;
    }

    const { page, values: rawValues } = getValues();
    const values = sanitizeValues(rawValues);
    const minuteEpoch = Math.floor(Date.now() / 60_000) >>> 0;
    const deviceId = getOrCreateDeviceId();
    const bgLum = estimateBackgroundLuminance(root, doc);
    const lumBucket = Math.round(bgLum * 40);

    const tileSig = `${page}|${minuteEpoch}|${deviceId}|${values[0]}|${values[1]}|${values[2]}`;
    const drawSig = `${tileSig}|${lumBucket}|${pixelW}x${pixelH}`;

    if (drawSig === lastDrawSig && !canvas.hidden) {
      return;
    }

    if (tileSig !== lastTileSig || cachedTile === null) {
      const packed = await packPayload(
        { minuteEpoch, deviceId, page, values },
        INTEGRITY_KEY,
      );
      if (disposed || seq !== renderSeq || !explicitVisible || !isRootVisible(root, doc)) {
        return;
      }
      cachedTile = renderTile(packed, TILE_DIM, MAX_NORM_AMP);
      lastTileSig = tileSig;
      cachedPatternSig = '';
    }

    const patternSig = `${lastTileSig}|${lumBucket}`;
    if (patternSig !== cachedPatternSig) {
      fillCompensatedTileRgba(cachedTile, bgLum, tileImgData.data);
      tileCtx.putImageData(tileImgData, 0, 0);
      cachedPatternSig = patternSig;
    }

    if (canvas.width !== pixelW || canvas.height !== pixelH) {
      canvas.width = pixelW;
      canvas.height = pixelH;
    } else {
      ctx.clearRect(0, 0, pixelW, pixelH);
    }

    canvas.dataset.surfacePage = page;
    canvas.hidden = false;
    canvas.style.display = '';

    ctx.setTransform(1, 0, 0, 1, 0, 0);
    const pattern = ctx.createPattern(tileCanvas, 'repeat');
    if (pattern) {
      ctx.fillStyle = pattern;
      ctx.fillRect(0, 0, pixelW, pixelH);
    }
    lastDrawSig = drawSig;
  };

  const scheduleResizeRedraw = (): void => {
    if (disposed) return;
    if (!explicitVisible || !isRootVisible(root, doc)) {
      clearAndHide();
      return;
    }
    globalThis.clearTimeout(resizeTimer);
    resizeTimer = globalThis.setTimeout(() => {
      if (!disposed) {
        void renderNow();
      }
    }, RESIZE_DEBOUNCE_MS);
  };

  let resizeObserver: ResizeObserver | null = null;
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(() => {
      scheduleResizeRedraw();
    });
    resizeObserver.observe(doc.documentElement);
    if (root !== doc.documentElement) {
      resizeObserver.observe(root);
    }
  }

  if (isRootVisible(root, doc)) {
    void renderNow();
  } else {
    clearAndHide();
  }

  return {
    update(): void {
      if (disposed) return;
      void renderNow();
    },
    setVisible(visible: boolean): void {
      if (disposed) return;
      if (explicitVisible === visible && visible === !canvas.hidden) {
        return;
      }
      explicitVisible = visible;
      if (!visible) {
        globalThis.clearTimeout(resizeTimer);
        clearAndHide();
      } else {
        void renderNow();
      }
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      renderSeq += 1;
      globalThis.clearTimeout(resizeTimer);
      resizeObserver?.disconnect();
      resizeObserver = null;
      canvas.remove();
      cachedTile = null;
    },
  };
}
