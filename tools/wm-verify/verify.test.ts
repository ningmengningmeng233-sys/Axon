import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import {
  INTEGRITY_KEY,
  packPayload,
  renderTile,
  type WatermarkPayload,
} from '../../src/shared/watermark/codec.ts';
import { verifyImageData } from './main.ts';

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

function buildLumaQ75(): Int32Array {
  const out = new Int32Array(64);
  for (let i = 0; i < 64; i++) {
    out[i] = Math.max(1, Math.floor((JPEG_LUMA_Q50[i] * 50 + 50) / 100));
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

function quantizeLumaQ75(img: {
  width: number;
  height: number;
  data: Uint8ClampedArray;
}): { width: number; height: number; data: Uint8ClampedArray } {
  const { width, height, data } = img;
  const qTable = buildLumaQ75();
  const invSqrt2 = 1 / Math.sqrt(2);
  const dct = new Float64Array(64);
  const out = new Uint8ClampedArray(data);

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
              const p = (sy * width + sx) * 4;
              const y = 0.299 * data[p] + 0.587 * data[p + 1] + 0.114 * data[p + 2];
              sum += (y - 128) * COS_TABLE[u * 8 + lx] * cy;
            }
          }
          const q = qTable[v * 8 + u];
          dct[v * 8 + u] = Math.round((0.25 * cu * cv * sum) / q) * q;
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
          const val = Math.round(128 + 0.25 * sum);
          const p = (sy * width + sx) * 4;
          out[p] = val;
          out[p + 1] = val;
          out[p + 2] = val;
        }
      }
    }
  }
  return { width, height, data: out };
}

function makeSyntheticImage(
  width: number,
  height: number,
  tile: Float32Array | null,
): { width: number; height: number; data: Uint8ClampedArray } {
  const data = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const base = x >= 40 && x < width - 40 && y >= 40 && y < height - 40 ? 32 : 16;
      const delta = tile ? tile[(y & 255) * 256 + (x & 255)] * 255 : 0;
      const v = Math.round(base + delta);
      const p = (y * width + x) * 4;
      data[p] = v;
      data[p + 1] = v;
      data[p + 2] = v;
      data[p + 3] = 255;
    }
  }
  return { width, height, data };
}

test('verifyImageData returns macOk=true and decoded values after q75 quantization', async () => {
  const payload: WatermarkPayload = {
    minuteEpoch: 29_955_400,
    deviceId: 0xabcdef,
    page: 'home',
    values: [14500, 320, 88000],
  };
  const packed = await packPayload(payload, INTEGRITY_KEY);
  const tile = renderTile(packed, 256, 3 / 255);
  const synthetic = quantizeLumaQ75(makeSyntheticImage(512, 512, tile));

  const res = await verifyImageData(synthetic);
  assert.equal(res.detected, true);
  assert.equal(res.macOk, true);
  assert.equal(res.statusText, '校验通过');
  assert.ok(res.payload !== null);
  assert.equal(res.payload.page, 'home');
  assert.equal(res.payload.deviceId, 0xabcdef);
  assert.equal(res.payload.minuteEpoch, 29_955_400);
  assert.equal(res.deviceShortId, '#ABCDEF');
  assert.equal(res.pageLabel, '主页 (home)');
  assert.ok(res.captureTimeLocal !== null && res.captureTimeLocal.length > 0);
  for (let i = 0; i < 3; i++) {
    const orig = payload.values[i];
    const dec = res.payload.values[i];
    const relErr = Math.abs(dec - orig) / orig;
    assert.ok(relErr < 0.003, `value[${i}] mismatch: orig=${orig} dec=${dec}`);
  }
});

test('verifyImageData detects MAC mismatch with wrong key', async () => {
  const payload: WatermarkPayload = {
    minuteEpoch: 29_955_410,
    deviceId: 0x123456,
    page: 'trends',
    values: [100, 200, 300],
  };
  const packed = await packPayload(payload, INTEGRITY_KEY);
  const tile = renderTile(packed, 256, 3 / 255);
  const synthetic = makeSyntheticImage(512, 512, tile);

  const wrongKey = new Uint8Array(INTEGRITY_KEY.length).fill(0x55);
  const res = await verifyImageData(synthetic, wrongKey);
  assert.equal(res.detected, true);
  assert.equal(res.macOk, false);
  assert.equal(res.statusText, '校验未通过');
  assert.deepEqual(res.payload?.values, [100, 200, 300]);
});

test('verifyImageData returns undetected on clean image', async () => {
  const clean = makeSyntheticImage(512, 512, null);
  const res = await verifyImageData(clean);
  assert.equal(res.detected, false);
  assert.equal(res.macOk, false);
  assert.equal(res.statusText, '未检测到');
  assert.equal(res.payload, null);
});

test('build:wm-verify outputs self-contained offline HTML without forbidden term', () => {
  const here = decodeURIComponent(new URL('.', import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1'));
  const root = path.resolve(here, '..', '..');
  const scriptPath = path.join(root, 'scripts', 'build_wm_verify.mjs');
  execFileSync(process.execPath, [scriptPath], { cwd: root, stdio: 'pipe' });

  const distHtmlPath = path.join(root, 'tools', 'wm-verify', 'dist', 'index.html');
  assert.ok(fs.existsSync(distHtmlPath), 'dist/index.html should exist');
  const html = fs.readFileSync(distHtmlPath, 'utf8');
  assert.ok(html.includes('<script>') && html.includes('<style>'));
  assert.equal(/<script\b[^>]*\bsrc=/i.test(html), false);
  assert.equal(/<link\b[^>]*\bhref=/i.test(html), false);

  const forbidden = '\u6c34\u5370';
  for (const rel of [
    'tools/wm-verify/index.html',
    'tools/wm-verify/main.ts',
    'tools/wm-verify/verify.test.ts',
    'tools/wm-verify/dist/index.html',
    'scripts/build_wm_verify.mjs',
  ]) {
    const content = fs.readFileSync(path.join(root, rel), 'utf8');
    assert.equal(content.includes(forbidden), false, `${rel} must not contain forbidden term`);
  }
});

test('release packaging scripts forbid wm-verify, runtime DBs, and gemini-web2api-go in lite', () => {
  const here = decodeURIComponent(new URL('.', import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1'));
  const root = path.resolve(here, '..', '..');

  const winPkg = fs.readFileSync(path.join(root, 'scripts', 'package_release.mjs'), 'utf8');
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*wm-verify/);
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*gemini\\\.db/);
  assert.match(winPkg, /FORBIDDEN_PATTERNS[\s\S]*webquota_usage\\\.json/);
  assert.match(winPkg, /LITE_ONLY_FORBIDDEN_PATTERNS[\s\S]*gemini-web2api-go/);

  const macPkg = fs.readFileSync(path.join(root, 'scripts', 'package_release_mac.sh'), 'utf8');
  assert.match(macPkg, /wm-verify/);
  assert.match(macPkg, /gemini-web2api-go/);
  assert.match(macPkg, /webquota_usage\\\.json/);
  assert.match(macPkg, /\\\.db\$/);
});
