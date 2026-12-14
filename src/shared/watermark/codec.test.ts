import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  INTEGRITY_KEY,
  decodeFromImageData,
  packPayload,
  renderTile,
  unpackPayload,
  type WatermarkPayload,
} from './codec.ts';
import { fillCompensatedTileRgba } from './overlay.ts';

// Standard JPEG Annex K.1 luminance quantization table (50% base)
const JPEG_LUMA_Q50 = [
  16, 11, 10, 16, 24, 40, 51, 61,
  12, 12, 14, 19, 26, 58, 60, 55,
  14, 13, 16, 24, 40, 57, 69, 56,
  14, 17, 22, 29, 51, 87, 80, 62,
  18, 22, 37, 56, 68, 109, 103, 77,
  24, 35, 55, 64, 81, 104, 113, 92,
  49, 64, 78, 87, 103, 121, 120, 101,
  72, 92, 95, 98, 112, 100, 103, 99,
];

const JPEG_CHROMA_Q50 = [
  17, 18, 24, 47, 99, 99, 99, 99,
  18, 21, 26, 66, 99, 99, 99, 99,
  24, 26, 56, 99, 99, 99, 99, 99,
  47, 66, 99, 99, 99, 99, 99, 99,
  99, 99, 99, 99, 99, 99, 99, 99,
  99, 99, 99, 99, 99, 99, 99, 99,
  99, 99, 99, 99, 99, 99, 99, 99,
  99, 99, 99, 99, 99, 99, 99, 99,
];

function buildQuantTable(base: ReadonlyArray<number>, quality: number): Int32Array {
  const q = Math.max(1, Math.min(100, quality));
  const scale = q < 50 ? Math.floor(5000 / q) : 200 - q * 2;
  const out = new Int32Array(64);
  for (let i = 0; i < 64; i++) {
    const val = Math.floor((base[i] * scale + 50) / 100);
    out[i] = Math.max(1, Math.min(255, val));
  }
  return out;
}

const COS_TABLE: Float64Array = (() => {
  const t = new Float64Array(64);
  for (let x = 0; x < 8; x++) {
    for (let u = 0; u < 8; u++) {
      t[u * 8 + x] = Math.cos(((2 * x + 1) * u * Math.PI) / 16);
    }
  }
  return t;
})();

function quantizeChannelJpeg(
  plane: Float64Array,
  width: number,
  height: number,
  qTable: Int32Array,
): Float64Array {
  const out = new Float64Array(width * height);
  const dct = new Float64Array(64);
  const invSqrt2 = 1 / Math.sqrt(2);

  for (let by = 0; by < height; by += 8) {
    for (let bx = 0; bx < width; bx += 8) {
      for (let v = 0; v < 8; v++) {
        const cv = v === 0 ? invSqrt2 : 1;
        for (let u = 0; u < 8; u++) {
          const cu = u === 0 ? invSqrt2 : 1;
          let sum = 0;
          for (let ly = 0; ly < 8; ly++) {
            const sy = Math.min(height - 1, by + ly);
            const cy = COS_TABLE[v * 8 + ly];
            for (let lx = 0; lx < 8; lx++) {
              const sx = Math.min(width - 1, bx + lx);
              sum += (plane[sy * width + sx] - 128) * COS_TABLE[u * 8 + lx] * cy;
            }
          }
          const qStep = qTable[v * 8 + u];
          const c = 0.25 * cu * cv * sum;
          dct[v * 8 + u] = Math.round(c / qStep) * qStep;
        }
      }

      for (let ly = 0; ly < 8; ly++) {
        const sy = by + ly;
        if (sy >= height) continue;
        for (let lx = 0; lx < 8; lx++) {
          const sx = bx + lx;
          if (sx >= width) continue;
          let sum = 0;
          for (let v = 0; v < 8; v++) {
            const cv = v === 0 ? invSqrt2 : 1;
            const cy = COS_TABLE[v * 8 + ly];
            for (let u = 0; u < 8; u++) {
              const cu = u === 0 ? invSqrt2 : 1;
              sum += cu * cv * dct[v * 8 + u] * COS_TABLE[u * 8 + lx] * cy;
            }
          }
          out[sy * width + sx] = 128 + 0.25 * sum;
        }
      }
    }
  }
  return out;
}

function simulateJpegQuality(
  img: { width: number; height: number; data: Uint8ClampedArray },
  quality: number,
): { width: number; height: number; data: Uint8ClampedArray } {
  const { width, height, data } = img;
  const n = width * height;
  const yPlane = new Float64Array(n);
  const cbPlane = new Float64Array(n);
  const crPlane = new Float64Array(n);

  for (let i = 0; i < n; i++) {
    const p = i * 4;
    const r = data[p];
    const g = data[p + 1];
    const b = data[p + 2];
    yPlane[i] = 0.299 * r + 0.587 * g + 0.114 * b;
    cbPlane[i] = 128 - 0.168736 * r - 0.331264 * g + 0.5 * b;
    crPlane[i] = 128 + 0.5 * r - 0.418688 * g - 0.081312 * b;
  }

  const qLuma = buildQuantTable(JPEG_LUMA_Q50, quality);
  const qChroma = buildQuantTable(JPEG_CHROMA_Q50, quality);
  const yQ = quantizeChannelJpeg(yPlane, width, height, qLuma);
  const cbQ = quantizeChannelJpeg(cbPlane, width, height, qChroma);
  const crQ = quantizeChannelJpeg(crPlane, width, height, qChroma);

  const out = new Uint8ClampedArray(n * 4);
  for (let i = 0; i < n; i++) {
    const y = yQ[i];
    const cb = cbQ[i] - 128;
    const cr = crQ[i] - 128;
    const p = i * 4;
    out[p] = Math.round(y + 1.402 * cr);
    out[p + 1] = Math.round(y - 0.344136 * cb - 0.714136 * cr);
    out[p + 2] = Math.round(y + 1.772 * cb);
    out[p + 3] = data[p + 3];
  }
  return { width, height, data: out };
}

function bilinearScale(
  img: { width: number; height: number; data: Uint8ClampedArray },
  scale: number,
): { width: number; height: number; data: Uint8ClampedArray } {
  const dstW = Math.round(img.width * scale);
  const dstH = Math.round(img.height * scale);
  const out = new Uint8ClampedArray(dstW * dstH * 4);
  const { width, height, data } = img;

  for (let y = 0; y < dstH; y++) {
    const sy = Math.min(height - 1, (y + 0.5) / scale - 0.5);
    const y0 = Math.max(0, Math.floor(sy));
    const y1 = Math.min(height - 1, y0 + 1);
    const ty = Math.max(0, sy - y0);
    for (let x = 0; x < dstW; x++) {
      const sx = Math.min(width - 1, (x + 0.5) / scale - 0.5);
      const x0 = Math.max(0, Math.floor(sx));
      const x1 = Math.min(width - 1, x0 + 1);
      const tx = Math.max(0, sx - x0);

      const p00 = (y0 * width + x0) * 4;
      const p10 = (y0 * width + x1) * 4;
      const p01 = (y1 * width + x0) * 4;
      const p11 = (y1 * width + x1) * 4;
      const dst = (y * dstW + x) * 4;

      for (let c = 0; c < 4; c++) {
        const v =
          data[p00 + c] * (1 - tx) * (1 - ty) +
          data[p10 + c] * tx * (1 - ty) +
          data[p01 + c] * (1 - tx) * ty +
          data[p11 + c] * tx * ty;
        out[dst + c] = Math.round(v);
      }
    }
  }
  return { width: dstW, height: dstH, data: out };
}

function makeUiScene(
  width: number,
  height: number,
  theme: 'dark' | 'light',
): { width: number; height: number; data: Uint8ClampedArray } {
  const data = new Uint8ClampedArray(width * height * 4);
  const bg: [number, number, number] = theme === 'dark' ? [14, 17, 22] : [233, 239, 247];
  const card: [number, number, number] = theme === 'dark' ? [24, 30, 40] : [248, 250, 253];
  const ink: [number, number, number] = theme === 'dark' ? [232, 238, 248] : [20, 28, 42];
  const accent: [number, number, number] = theme === 'dark' ? [90, 152, 240] : [36, 98, 214];

  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      let rgb = bg;
      const inCard1 = x >= 24 && x < width - 24 && y >= 24 && y < 180;
      const inCard2 = x >= 24 && x < width - 24 && y >= 200 && y < height - 28;
      if (inCard1 || inCard2) {
        rgb = card;
      }
      // Simulated UI typography bars & button inside cards
      if (
        (x >= 44 && x < 210 && y >= 48 && y < 60) ||
        (x >= 44 && x < 310 && y >= 80 && y < 104) ||
        (x >= 44 && x < 260 && y >= 224 && y < 240)
      ) {
        rgb = ink;
      }
      if (x >= width - 160 && x < width - 44 && y >= 46 && y < 78) {
        rgb = accent;
      }
      const p = (y * width + x) * 4;
      data[p] = rgb[0];
      data[p + 1] = rgb[1];
      data[p + 2] = rgb[2];
      data[p + 3] = 255;
    }
  }
  return { width, height, data };
}

function applyTileWatermark(
  img: { width: number; height: number; data: Uint8ClampedArray },
  tile: Float32Array,
  phaseX = 0,
  phaseY = 0,
): { width: number; height: number; data: Uint8ClampedArray } {
  const out = new Uint8ClampedArray(img.data);
  const { width, height } = img;
  for (let y = 0; y < height; y++) {
    const ty = (((y - phaseY) % 256) + 256) % 256;
    for (let x = 0; x < width; x++) {
      const tx = (((x - phaseX) % 256) + 256) % 256;
      const delta = tile[ty * 256 + tx] * 255;
      const p = (y * width + x) * 4;
      out[p] = Math.round(img.data[p] + delta);
      out[p + 1] = Math.round(img.data[p + 1] + delta);
      out[p + 2] = Math.round(img.data[p + 2] + delta);
    }
  }
  return { width, height, data: out };
}

test('pack/unpack roundtrip with mac', async () => {
  const payload: WatermarkPayload = {
    minuteEpoch: 29_954_123,
    deviceId: 0xa3b4c5,
    page: 'trends',
    values: [1_234_567, 4285, 0.25],
  };
  const packed = await packPayload(payload, INTEGRITY_KEY);
  assert.equal(packed.length, 20);

  const unpacked = await unpackPayload(packed, INTEGRITY_KEY);
  assert.ok(unpacked !== null);
  assert.equal(unpacked.macOk, true);
  assert.equal(unpacked.payload.minuteEpoch, payload.minuteEpoch);
  assert.equal(unpacked.payload.deviceId, payload.deviceId);
  assert.equal(unpacked.payload.page, payload.page);

  for (let i = 0; i < 3; i++) {
    const orig = payload.values[i];
    const dec = unpacked.payload.values[i];
    const relErr = orig === 0 ? Math.abs(dec) : Math.abs(dec - orig) / Math.abs(orig);
    assert.ok(relErr < 0.003, `value[${i}] relative error too large: orig=${orig} dec=${dec}`);
  }
});

test('tampered value fails mac', async () => {
  const payload: WatermarkPayload = {
    minuteEpoch: 29_954_500,
    deviceId: 0x112233,
    page: 'home',
    values: [85000, 1299, 640000],
  };
  const packed = await packPayload(payload, INTEGRITY_KEY);
  const tampered = new Uint8Array(packed);
  tampered[9] ^= 0x01; // flip 1 bit in values[0]

  const unpacked = await unpackPayload(tampered, INTEGRITY_KEY);
  assert.ok(unpacked !== null);
  assert.equal(unpacked.macOk, false);
});

test('max per-pixel luminance offset <= 3/255', async () => {
  const packed = await packPayload(
    {
      minuteEpoch: 29_954_800,
      deviceId: 0x778899,
      page: 'dash',
      values: [12000, 99000, 450000],
    },
    INTEGRITY_KEY,
  );
  const tile = renderTile(packed, 256, 3 / 255);
  assert.equal(tile.length, 256 * 256);

  let maxAbs = 0;
  for (let i = 0; i < tile.length; i++) {
    const a = Math.abs(tile[i]);
    if (a > maxAbs) maxAbs = a;
  }
  assert.ok(maxAbs > 0.005, `expected non-trivial tile signal, got maxAbs=${maxAbs}`);
  assert.ok(maxAbs <= 3 / 255 + 1e-6, `offset exceeded 3/255: ${maxAbs}`);

  // Even when passed a larger amplitude argument, renderTile strictly caps at 3/255
  const clampedTile = renderTile(packed, 256, 1.0);
  for (let i = 0; i < clampedTile.length; i++) {
    assert.ok(Math.abs(clampedTile[i]) <= 3 / 255 + 1e-6);
  }
});

test('decode survives jpeg quality 75 and 0.8x scale on dark and light backgrounds', async () => {
  const payload: WatermarkPayload = {
    minuteEpoch: 29_955_001,
    deviceId: 0x55aa77,
    page: 'verify',
    values: [98, 412, 0x3f9a],
  };
  const packed = await packPayload(payload, INTEGRITY_KEY);
  const tile = renderTile(packed, 256, 3 / 255);

  const scenarios: Array<{ theme: 'dark' | 'light'; phaseX: number; phaseY: number; order: 'jpeg-then-scale' | 'scale-then-jpeg' }> = [
    { theme: 'dark', phaseX: 37, phaseY: 91, order: 'jpeg-then-scale' },
    { theme: 'light', phaseX: 113, phaseY: 47, order: 'jpeg-then-scale' },
    { theme: 'dark', phaseX: 19, phaseY: 163, order: 'scale-then-jpeg' },
    { theme: 'light', phaseX: 201, phaseY: 29, order: 'scale-then-jpeg' },
  ];

  for (const sc of scenarios) {
    const base = makeUiScene(640, 512, sc.theme);
    const marked = applyTileWatermark(base, tile, sc.phaseX, sc.phaseY);
    const degraded =
      sc.order === 'jpeg-then-scale'
        ? bilinearScale(simulateJpegQuality(marked, 75), 0.8)
        : simulateJpegQuality(bilinearScale(marked, 0.8), 75);

    const decoded = decodeFromImageData(degraded);
    assert.ok(decoded !== null, `failed to decode (${sc.theme}, ${sc.order})`);
    const unpacked = await unpackPayload(decoded, INTEGRITY_KEY);
    assert.ok(unpacked !== null);
    assert.equal(unpacked.macOk, true, `mac failed (${sc.theme}, ${sc.order})`);
    assert.equal(unpacked.payload.page, payload.page);
    assert.equal(unpacked.payload.deviceId, payload.deviceId);
    assert.equal(unpacked.payload.minuteEpoch, payload.minuteEpoch);
    for (let i = 0; i < 3; i++) {
      const orig = payload.values[i];
      const dec = unpacked.payload.values[i];
      const relErr = orig === 0 ? Math.abs(dec) : Math.abs(dec - orig) / Math.abs(orig);
      assert.ok(relErr < 0.003, `value[${i}] mismatch (${sc.theme}, ${sc.order}): orig=${orig} dec=${dec}`);
    }
  }
});

test('decode survives 0.6x and 1.25x scale plus flat dark and light backgrounds', async () => {
  const payload: WatermarkPayload = {
    minuteEpoch: 29_955_222,
    deviceId: 0x334455,
    page: 'home',
    values: [1200, 345, 78900],
  };
  const packed = await packPayload(payload, INTEGRITY_KEY);
  const tile = renderTile(packed, 256, 3 / 255);

  const flatDark = new Uint8ClampedArray(512 * 512 * 4);
  const flatLight = new Uint8ClampedArray(512 * 512 * 4);
  for (let i = 0; i < 512 * 512; i++) {
    const p = i * 4;
    flatDark[p] = 14;
    flatDark[p + 1] = 17;
    flatDark[p + 2] = 22;
    flatDark[p + 3] = 255;
    flatLight[p] = 233;
    flatLight[p + 1] = 239;
    flatLight[p + 2] = 247;
    flatLight[p + 3] = 255;
  }

  const cases = [
    bilinearScale(simulateJpegQuality(applyTileWatermark({ width: 512, height: 512, data: flatDark }, tile, 41, 73), 75), 0.8),
    bilinearScale(simulateJpegQuality(applyTileWatermark({ width: 512, height: 512, data: flatLight }, tile, 89, 17), 75), 0.8),
    bilinearScale(simulateJpegQuality(applyTileWatermark(makeUiScene(640, 512, 'dark'), tile, 15, 22), 75), 0.6),
    bilinearScale(simulateJpegQuality(applyTileWatermark(makeUiScene(512, 512, 'light'), tile, 55, 66), 75), 1.25),
  ];

  for (let idx = 0; idx < cases.length; idx++) {
    const decoded = decodeFromImageData(cases[idx]);
    assert.ok(decoded !== null, `failed on extra case ${idx}`);
    const unpacked = await unpackPayload(decoded, INTEGRITY_KEY);
    assert.ok(unpacked !== null && unpacked.macOk, `mac failed on extra case ${idx}`);
    assert.deepEqual(unpacked.payload.values, [1200, 345, 78900]);
  }
});

test('decode returns null on image without watermark', () => {
  const darkClean = makeUiScene(640, 512, 'dark');
  const lightClean = makeUiScene(640, 512, 'light');
  assert.equal(decodeFromImageData(darkClean), null);
  assert.equal(decodeFromImageData(lightClean), null);
});

test('decode survives overlay fillCompensatedTileRgba + 8-bit alpha composite across 4 skins, non-8px phases, 4 text rows, and both q75/0.8x orders', async () => {
  const payloadsToMatrix: ReadonlyArray<WatermarkPayload> = [
    {
      minuteEpoch: 29_955_600,
      deviceId: 0x654321,
      page: 'home',
      values: [42500, 1890, 210000],
    },
    {
      minuteEpoch: 29_955_601,
      deviceId: 0x654321,
      page: 'home',
      values: [128500, 432, 987654],
    },
  ];

  const skins: ReadonlyArray<{
    name: string;
    bg: readonly [number, number, number];
    card: readonly [number, number, number];
    ink: readonly [number, number, number];
    accent: readonly [number, number, number];
  }> = [
    { name: 'smoked-glass', bg: [9, 11, 15], card: [21, 26, 35], ink: [238, 244, 252], accent: [102, 157, 246] },
    { name: 'obsidian-prism', bg: [20, 20, 24], card: [32, 34, 42], ink: [242, 244, 248], accent: [102, 157, 246] },
    { name: 'warm-carbon', bg: [30, 28, 26], card: [44, 41, 38], ink: [245, 240, 232], accent: [216, 158, 92] },
    { name: 'daylight-crystal', bg: [233, 239, 247], card: [250, 252, 255], ink: [20, 28, 42], accent: [36, 98, 214] },
  ];

  const phases: ReadonlyArray<readonly [number, number]> = [
    [0, 0],
    [23, 41],
    [37, 91],
  ];

  const makeFourRowUiScene = (skin: (typeof skins)[number]): { width: number; height: number; data: Uint8ClampedArray } => {
    const width = 640;
    const height = 512;
    const data = new Uint8ClampedArray(width * height * 4);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        let rgb = skin.bg;
        const inCard1 = x >= 20 && x < width - 20 && y >= 20 && y < 220;
        const inCard2 = x >= 20 && x < width - 20 && y >= 240 && y < height - 20;
        if (inCard1 || inCard2) {
          rgb = skin.card;
        }
        if (
          (x >= 40 && x < 280 && y >= 48 && y < 62) ||
          (x >= 40 && x < 340 && y >= 84 && y < 100) ||
          (x >= 40 && x < 240 && y >= 120 && y < 134) ||
          (x >= 40 && x < 300 && y >= 270 && y < 286)
        ) {
          rgb = skin.ink;
        }
        if (x >= width - 160 && x < width - 40 && y >= 46 && y < 78) {
          rgb = skin.accent;
        }
        const p = (y * width + x) * 4;
        data[p] = rgb[0];
        data[p + 1] = rgb[1];
        data[p + 2] = rgb[2];
        data[p + 3] = 255;
      }
    }
    return { width, height, data };
  };

  for (const skin of skins) {
    const clean = makeFourRowUiScene(skin);
    assert.equal(decodeFromImageData(clean), null, `clean ${skin.name} scene must return null`);
  }

  const compositeOverlay = (
    clean: { width: number; height: number; data: Uint8ClampedArray },
    rgba: Uint8ClampedArray,
    phaseX: number,
    phaseY: number,
    skinName: string,
  ): { width: number; height: number; data: Uint8ClampedArray } => {
    const compData = new Uint8ClampedArray(clean.data);
    let maxLumDiff255 = 0;
    for (let y = 0; y < clean.height; y++) {
      const ty = (((y - phaseY) % 256) + 256) % 256;
      for (let x = 0; x < clean.width; x++) {
        const tx = (((x - phaseX) % 256) + 256) % 256;
        const sp = (ty * 256 + tx) * 4;
        const alphaByte = rgba[sp + 3];
        assert.ok(alphaByte <= 3, `alphaByte must stay <= 3, got ${alphaByte}`);
        if (alphaByte === 0) continue;
        const a = alphaByte / 255;
        const dp = (y * clean.width + x) * 4;
        const rNew = Math.round(rgba[sp] * a + clean.data[dp] * (1 - a));
        const gNew = Math.round(rgba[sp + 1] * a + clean.data[dp + 1] * (1 - a));
        const bNew = Math.round(rgba[sp + 2] * a + clean.data[dp + 2] * (1 - a));
        compData[dp] = rNew;
        compData[dp + 1] = gNew;
        compData[dp + 2] = bNew;
        const oldLum = 0.299 * clean.data[dp] + 0.587 * clean.data[dp + 1] + 0.114 * clean.data[dp + 2];
        const newLum = 0.299 * rNew + 0.587 * gNew + 0.114 * bNew;
        const diff = Math.abs(newLum - oldLum);
        if (diff > maxLumDiff255) maxLumDiff255 = diff;
      }
    }
    assert.ok(maxLumDiff255 <= 3.0001, `${skinName} max luminance shift exceeded 3/255: ${maxLumDiff255}`);
    return { width: clean.width, height: clean.height, data: compData };
  };

  for (const payload of payloadsToMatrix) {
    const packed = await packPayload(payload, INTEGRITY_KEY);
    const tile = renderTile(packed, 256, 3 / 255);

    for (const skin of skins) {
      const clean = makeFourRowUiScene(skin);
      const bgLum = (0.299 * skin.bg[0] + 0.587 * skin.bg[1] + 0.114 * skin.bg[2]) / 255;
      const rgba = new Uint8ClampedArray(256 * 256 * 4);
      fillCompensatedTileRgba(tile, bgLum, rgba);

      for (const [phaseX, phaseY] of phases) {
        const composited = compositeOverlay(clean, rgba, phaseX, phaseY, skin.name);
        const q75ThenScale = bilinearScale(simulateJpegQuality(composited, 75), 0.8);
        const scaleThenQ75 = simulateJpegQuality(bilinearScale(composited, 0.8), 75);

        const variants: Array<[string, { width: number; height: number; data: Uint8ClampedArray }]> = [
          ['q75->0.8x', q75ThenScale],
          ['0.8x->q75', scaleThenQ75],
        ];

        for (const [label, img] of variants) {
          const decoded = decodeFromImageData(img);
          assert.ok(
            decoded !== null,
            `[${payload.values.join(',')}] ${skin.name} phase=(${phaseX},${phaseY}) ${label} returned null`,
          );
          const unpacked = await unpackPayload(decoded, INTEGRITY_KEY);
          assert.ok(
            unpacked !== null && unpacked.macOk,
            `[${payload.values.join(',')}] ${skin.name} phase=(${phaseX},${phaseY}) ${label} MAC failed`,
          );
          assert.equal(unpacked.payload.page, payload.page);
          assert.equal(unpacked.payload.deviceId, payload.deviceId);
          assert.equal(unpacked.payload.minuteEpoch, payload.minuteEpoch);
          for (let k = 0; k < 3; k++) {
            const orig = payload.values[k];
            const dec = unpacked.payload.values[k];
            const relErr = orig === 0 ? Math.abs(dec) : Math.abs(dec - orig) / Math.abs(orig);
            assert.ok(relErr < 0.003, `value[${k}] mismatch: orig=${orig} dec=${dec}`);
          }
        }
      }
    }
  }

  // Adversarial SEQ_20 sweep on smoked-glass (#090b0f) phase=(23,41) in BOTH q75->0.8x and 0.8x->q75
  const smokedGlass = skins[0];
  const smokedClean = makeFourRowUiScene(smokedGlass);
  const smokedLum = (0.299 * smokedGlass.bg[0] + 0.587 * smokedGlass.bg[1] + 0.114 * smokedGlass.bg[2]) / 255;
  for (let i = 0; i < 20; i++) {
    const payload: WatermarkPayload = {
      minuteEpoch: 29_955_400 + i,
      deviceId: 0x42cafe + i,
      page: 'home',
      values: [128500 + i * 1000, 432 + i, 987654 - i * 1000],
    };
    const packed = await packPayload(payload, INTEGRITY_KEY);
    const tile = renderTile(packed, 256, 3 / 255);
    const rgba = new Uint8ClampedArray(256 * 256 * 4);
    fillCompensatedTileRgba(tile, smokedLum, rgba);
    const composited = compositeOverlay(smokedClean, rgba, 23, 41, smokedGlass.name);

    const seqVariants: Array<[string, { width: number; height: number; data: Uint8ClampedArray }]> = [
      ['q75->0.8x', bilinearScale(simulateJpegQuality(composited, 75), 0.8)],
      ['0.8x->q75', simulateJpegQuality(bilinearScale(composited, 0.8), 75)],
    ];
    for (const [label, img] of seqVariants) {
      const decoded = decodeFromImageData(img);
      assert.ok(decoded !== null, `SEQ_20 i=${i} ${label} returned null`);
      const unpacked = await unpackPayload(decoded, INTEGRITY_KEY);
      assert.ok(unpacked !== null && unpacked.macOk, `SEQ_20 i=${i} ${label} MAC failed`);
      assert.equal(unpacked.payload.minuteEpoch, payload.minuteEpoch);
      assert.equal(unpacked.payload.deviceId, payload.deviceId);
      for (let k = 0; k < 3; k++) {
        const orig = payload.values[k];
        const dec = unpacked.payload.values[k];
        const relErr = orig === 0 ? Math.abs(dec) : Math.abs(dec - orig) / Math.abs(orig);
        assert.ok(relErr < 0.003, `SEQ_20 i=${i} ${label} value[${k}] mismatch: orig=${orig} dec=${dec}`);
      }
    }
  }

  // Adversarial DIVERSE_16 sweep across all 4 skins, pages, boundary phases, and [777, 8888, 99999]
  const diverseValues: ReadonlyArray<[number, number, number]> = [
    [0, 0, 0],
    [1, 2, 3],
    [777, 8888, 99999],
    [1_000_000, 50_000, 2_500_000],
    [999_999_999, 123456, 42],
    [0.25, 19.99, 1200],
    [5000, 5000, 5000],
    [123, 456, 789],
    [65535, 32768, 16384],
    [1024, 2048, 4096],
    [888888, 777777, 666666],
    [13, 37, 42],
    [314159, 271828, 141421],
    [54321, 9876, 1234567],
    [900, 80, 7],
    [2047, 2048, 2049],
  ];
  const diversePages: ReadonlyArray<WatermarkPayload['page']> = ['home', 'trends', 'dash', 'verify'];
  for (let k = 0; k < diverseValues.length; k++) {
    const skin = k === 2 ? skins[2] : skins[k % skins.length]; // k=2 tests [777, 8888, 99999] on warm-carbon
    const phaseX = k === 2 ? 0 : 23;
    const phaseY = k === 2 ? 0 : 41;
    const payload: WatermarkPayload = {
      minuteEpoch: 29_955_400 + k * 7,
      deviceId: 0x42cafe + k * 13,
      page: diversePages[k % diversePages.length],
      values: diverseValues[k],
    };
    const packed = await packPayload(payload, INTEGRITY_KEY);
    const tile = renderTile(packed, 256, 3 / 255);
    const clean = makeFourRowUiScene(skin);
    const bgLum = (0.299 * skin.bg[0] + 0.587 * skin.bg[1] + 0.114 * skin.bg[2]) / 255;
    const rgba = new Uint8ClampedArray(256 * 256 * 4);
    fillCompensatedTileRgba(tile, bgLum, rgba);
    const composited = compositeOverlay(clean, rgba, phaseX, phaseY, skin.name);

    const divVariants: Array<[string, { width: number; height: number; data: Uint8ClampedArray }]> =
      k === 2
        ? [
            ['0.8x->q75', simulateJpegQuality(bilinearScale(composited, 0.8), 75)],
            ['q75->0.8x', bilinearScale(simulateJpegQuality(composited, 75), 0.8)],
          ]
        : [
            k % 2 === 0
              ? ['0.8x->q75', simulateJpegQuality(bilinearScale(composited, 0.8), 75)]
              : ['q75->0.8x', bilinearScale(simulateJpegQuality(composited, 75), 0.8)],
          ];

    for (const [label, img] of divVariants) {
      const decoded = decodeFromImageData(img);
      assert.ok(decoded !== null, `DIVERSE_16 k=${k} (${skin.name}) ${label} returned null`);
      const unpacked = await unpackPayload(decoded, INTEGRITY_KEY);
      assert.ok(unpacked !== null && unpacked.macOk, `DIVERSE_16 k=${k} ${label} MAC failed`);
      assert.equal(unpacked.payload.page, payload.page);
      assert.equal(unpacked.payload.deviceId, payload.deviceId);
      assert.equal(unpacked.payload.minuteEpoch, payload.minuteEpoch);
      for (let j = 0; j < 3; j++) {
        const orig = payload.values[j];
        const dec = unpacked.payload.values[j];
        const relErr = orig === 0 ? Math.abs(dec) : Math.abs(dec - orig) / Math.abs(orig);
        assert.ok(relErr < 0.003, `DIVERSE_16 k=${k} value[${j}] mismatch: orig=${orig} dec=${dec}`);
      }
    }
  }
});

test('codec files contain zero forbidden substring', () => {
  const forbidden = '\u6c34\u5370';
  const codecSrc = fs.readFileSync(new URL('./codec.ts', import.meta.url), 'utf8');
  const testSrc = fs.readFileSync(new URL('./codec.test.ts', import.meta.url), 'utf8');
  assert.equal(codecSrc.includes(forbidden), false);
  assert.equal(testSrc.includes(forbidden), false);
});
