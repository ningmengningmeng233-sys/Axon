export type WatermarkPage = 'home' | 'trends' | 'dash' | 'verify';

export interface WatermarkPayload {
  minuteEpoch: number;
  deviceId: number;
  page: WatermarkPage;
  values: [number, number, number];
}

export const INTEGRITY_KEY: Uint8Array = new Uint8Array([
  0x4c, 0x48, 0x5f, 0x56, 0x49, 0x53, 0x5f, 0x49,
  0x4e, 0x54, 0x45, 0x47, 0x52, 0x49, 0x54, 0x59,
  0x5f, 0x32, 0x30, 0x32, 0x36, 0x5f, 0x4b, 0x45,
  0x59, 0x5f, 0x56, 0x31, 0x5f, 0x39, 0x41, 0x37,
]);

const PAYLOAD_VERSION = 0x1;
const PAYLOAD_BYTES = 20;
const BODY_BYTES = 14;
const MAC_BYTES = 6;
const TILE_DIM = 256;
const MACRO_DIM = 16;
const MACROS_PER_SIDE = TILE_DIM / MACRO_DIM;
const TOTAL_MACROS = MACROS_PER_SIDE * MACROS_PER_SIDE;
const MAX_NORM_OFFSET = 3 / 255;

const RS_N = 28;
const RS_K = 20;
const RS_PARITY = RS_N - RS_K;
const RS_DATA_BITS = RS_N * 8;
const PILOT_MACROS = TOTAL_MACROS - RS_DATA_BITS; // 32 dedicated 16x16 pilot blocks

const PAGE_TO_CODE: Record<WatermarkPage, number> = {
  home: 0,
  trends: 1,
  dash: 2,
  verify: 3,
};

const CODE_TO_PAGE: ReadonlyArray<WatermarkPage> = ['home', 'trends', 'dash', 'verify'];

// --- 16-bit scientific value encoding: sign(1b) | exp(4b, 10^(exp-4)) | mantissa(11b, 0..2047) ---

function encodeValue16(value: number): number {
  if (!Number.isFinite(value) || value === 0) {
    return 0;
  }
  const sign = value < 0 ? 1 : 0;
  const abs = Math.abs(value);
  if (abs < 0.00005) {
    return 0;
  }

  for (let exp = 0; exp <= 15; exp++) {
    const scale = Math.pow(10, exp - 4);
    const mantissa = Math.round(abs / scale);
    if (mantissa <= 2047) {
      if (mantissa === 0) {
        return 0;
      }
      return (sign << 15) | (exp << 11) | mantissa;
    }
  }
  return (sign << 15) | (15 << 11) | 2047;
}

function decodeValue16(word: number): number {
  const sign = (word >>> 15) & 1;
  const exp = (word >>> 11) & 0x0f;
  const mantissa = word & 0x07ff;
  if (mantissa === 0) {
    return 0;
  }
  let mag: number;
  if (exp <= 4) {
    const div = Math.pow(10, 4 - exp);
    mag = mantissa / div;
  } else {
    const mul = Math.pow(10, exp - 4);
    mag = mantissa * mul;
  }
  return sign === 1 ? -mag : mag;
}

async function computeHmacPrefix(key: Uint8Array, data: Uint8Array): Promise<Uint8Array> {
  const safeKey = key.length > 0 ? new Uint8Array(key) : new Uint8Array([0]);
  const safeData = new Uint8Array(data);
  const cryptoKey = await globalThis.crypto.subtle.importKey(
    'raw',
    safeKey,
    { name: 'HMAC', hash: 'SHA-256' },
    false,
    ['sign'],
  );
  const sig = await globalThis.crypto.subtle.sign('HMAC', cryptoKey, safeData);
  return new Uint8Array(sig, 0, MAC_BYTES);
}

export async function packPayload(p: WatermarkPayload, key: Uint8Array): Promise<Uint8Array> {
  const out = new Uint8Array(PAYLOAD_BYTES);
  const pageCode = PAGE_TO_CODE[p.page] ?? 0;
  out[0] = ((PAYLOAD_VERSION & 0x0f) << 4) | (pageCode & 0x0f);

  const epoch = Math.floor(p.minuteEpoch) >>> 0;
  out[1] = (epoch >>> 24) & 0xff;
  out[2] = (epoch >>> 16) & 0xff;
  out[3] = (epoch >>> 8) & 0xff;
  out[4] = epoch & 0xff;

  const dev = Math.floor(p.deviceId) & 0xffffff;
  out[5] = (dev >>> 16) & 0xff;
  out[6] = (dev >>> 8) & 0xff;
  out[7] = dev & 0xff;

  for (let i = 0; i < 3; i++) {
    const word = encodeValue16(p.values[i]);
    out[8 + i * 2] = (word >>> 8) & 0xff;
    out[8 + i * 2 + 1] = word & 0xff;
  }

  const mac = await computeHmacPrefix(key, out.subarray(0, BODY_BYTES));
  out.set(mac, BODY_BYTES);
  return out;
}

export async function unpackPayload(
  bytes: Uint8Array,
  key: Uint8Array,
): Promise<{ payload: WatermarkPayload; macOk: boolean } | null> {
  if (bytes.length !== PAYLOAD_BYTES) {
    return null;
  }
  const version = (bytes[0] >>> 4) & 0x0f;
  const pageCode = bytes[0] & 0x0f;
  if (version !== PAYLOAD_VERSION || pageCode >= CODE_TO_PAGE.length) {
    return null;
  }

  const epoch =
    ((bytes[1] << 24) | (bytes[2] << 16) | (bytes[3] << 8) | bytes[4]) >>> 0;
  const deviceId = ((bytes[5] << 16) | (bytes[6] << 8) | bytes[7]) >>> 0;

  const v0 = decodeValue16((bytes[8] << 8) | bytes[9]);
  const v1 = decodeValue16((bytes[10] << 8) | bytes[11]);
  const v2 = decodeValue16((bytes[12] << 8) | bytes[13]);

  const expectedMac = await computeHmacPrefix(key, bytes.subarray(0, BODY_BYTES));
  let diff = 0;
  for (let i = 0; i < MAC_BYTES; i++) {
    diff |= expectedMac[i] ^ bytes[BODY_BYTES + i];
  }

  return {
    payload: {
      minuteEpoch: epoch,
      deviceId,
      page: CODE_TO_PAGE[pageCode],
      values: [v0, v1, v2],
    },
    macOk: diff === 0,
  };
}

// --- GF(256) & Reed-Solomon RS(32, 20) ---

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);

(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) {
      x ^= 0x11d;
    }
  }
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255];
  }
})();

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function gfDiv(a: number, b: number): number {
  if (b === 0) return 0;
  if (a === 0) return 0;
  return GF_EXP[(GF_LOG[a] + 255 - GF_LOG[b]) % 255];
}

function gfPow(a: number, power: number): number {
  if (power === 0) return 1;
  if (a === 0) return 0;
  return GF_EXP[(GF_LOG[a] * power) % 255];
}

function gfInv(a: number): number {
  return GF_EXP[255 - GF_LOG[a]];
}

function polyMul(p: Uint8Array, q: Uint8Array): Uint8Array {
  const res = new Uint8Array(p.length + q.length - 1);
  for (let i = 0; i < p.length; i++) {
    if (p[i] === 0) continue;
    for (let j = 0; j < q.length; j++) {
      res[i + j] ^= gfMul(p[i], q[j]);
    }
  }
  return res;
}

function polyEval(p: Uint8Array, x: number): number {
  let y = p[0];
  for (let i = 1; i < p.length; i++) {
    y = gfMul(y, x) ^ p[i];
  }
  return y;
}

const RS_GEN: Uint8Array = (() => {
  let g: Uint8Array = new Uint8Array([1]);
  for (let i = 0; i < RS_PARITY; i++) {
    g = polyMul(g, new Uint8Array([1, gfPow(2, i)]));
  }
  return g;
})();

function rsEncode(msg: Uint8Array): Uint8Array {
  const out = new Uint8Array(RS_N);
  out.set(msg.subarray(0, RS_K), 0);
  const rem = new Uint8Array(RS_N);
  rem.set(msg.subarray(0, RS_K), 0);

  for (let i = 0; i < RS_K; i++) {
    const coef = rem[i];
    if (coef !== 0) {
      for (let j = 1; j < RS_GEN.length; j++) {
        rem[i + j] ^= gfMul(RS_GEN[j], coef);
      }
    }
  }
  out.set(rem.subarray(RS_K), RS_K);
  return out;
}

function rsDecode(received: Uint8Array): { data: Uint8Array; corrected: number } | null {
  if (received.length !== RS_N) return null;
  const msg = new Uint8Array(received);

  const synd = new Uint8Array(RS_PARITY);
  let hasError = false;
  for (let i = 0; i < RS_PARITY; i++) {
    const s = polyEval(msg, gfPow(2, i));
    synd[i] = s;
    if (s !== 0) hasError = true;
  }
  if (!hasError) {
    return { data: msg.subarray(0, RS_K), corrected: 0 };
  }

  // Berlekamp-Massey algorithm (coefficients in ascending power order)
  let errLoc: number[] = [1];
  let oldLoc: number[] = [1];
  for (let i = 0; i < RS_PARITY; i++) {
    let delta = synd[i];
    for (let j = 1; j < errLoc.length; j++) {
      delta ^= gfMul(errLoc[j], synd[i - j]);
    }
    oldLoc.unshift(0);
    if (delta !== 0) {
      if (oldLoc.length > errLoc.length) {
        const newLoc = new Array<number>(oldLoc.length);
        for (let k = 0; k < oldLoc.length; k++) {
          newLoc[k] = gfMul(oldLoc[k], delta);
        }
        const invDelta = gfInv(delta);
        const nextOld = new Array<number>(errLoc.length);
        for (let k = 0; k < errLoc.length; k++) {
          nextOld[k] = gfMul(errLoc[k], invDelta);
        }
        errLoc = newLoc;
        oldLoc = nextOld;
      }
      for (let k = 0; k < oldLoc.length; k++) {
        if (k < errLoc.length) {
          errLoc[k] ^= gfMul(delta, oldLoc[k]);
        }
      }
    }
  }

  const errCount = errLoc.length - 1;
  if (errCount === 0 || errCount * 2 > RS_PARITY) {
    return null;
  }

  // Chien search for error positions
  const errPos: number[] = [];
  for (let i = 0; i < RS_N; i++) {
    const xInv = gfPow(2, 255 - i);
    let val = 0;
    let xPow = 1;
    for (let j = 0; j < errLoc.length; j++) {
      val ^= gfMul(errLoc[j], xPow);
      xPow = gfMul(xPow, xInv);
    }
    if (val === 0) {
      errPos.push(RS_N - 1 - i);
    }
  }

  if (errPos.length !== errCount) {
    return null;
  }

  // Forney algorithm: compute error evaluator Omega(x) = S(x) * Lambda(x) mod x^RS_PARITY
  const omega = new Uint8Array(RS_PARITY);
  for (let i = 0; i < RS_PARITY; i++) {
    let sum = 0;
    for (let j = 0; j <= i && j < errLoc.length; j++) {
      sum ^= gfMul(synd[i - j], errLoc[j]);
    }
    omega[i] = sum;
  }

  for (let p = 0; p < errPos.length; p++) {
    const pos = errPos[p];
    const power = RS_N - 1 - pos;
    const xInv = gfPow(2, 255 - power);

    let num = 0;
    let xPow = 1;
    for (let i = 0; i < RS_PARITY; i++) {
      num ^= gfMul(omega[i], xPow);
      xPow = gfMul(xPow, xInv);
    }

    let den = 0;
    for (let i = 1; i < errLoc.length; i += 2) {
      den ^= gfMul(errLoc[i], gfPow(xInv, i - 1));
    }
    if (den === 0) {
      return null;
    }

    const mag = gfMul(gfPow(2, power), gfDiv(num, den));
    msg[pos] ^= mag;
  }

  // Re-verify syndromes
  for (let i = 0; i < RS_PARITY; i++) {
    if (polyEval(msg, gfPow(2, i)) !== 0) {
      return null;
    }
  }

  return { data: msg.subarray(0, RS_K), corrected: errCount };
}

// --- Tile Geometry: 32 Dedicated 16x16 Pilot Blocks + 224 RS(28,20) Data Macro-Blocks ---

const DATA_MACRO_INDICES: number[] = [];
const PILOT_MACRO_INDICES: number[] = [];
const MACRO_SIGN = new Int8Array(TOTAL_MACROS);
const WHITENING_MASK = new Uint8Array(RS_N);

(() => {
  let seed = 0x9e3779b9;
  const nextRand = (): number => {
    seed ^= seed << 13;
    seed ^= seed >>> 17;
    seed ^= seed << 5;
    return seed >>> 0;
  };

  const used = new Uint8Array(TOTAL_MACROS);

  // Lattice A (10 blocks): reinforces off-8px-grid (9, 11) cycles/256px
  const scoreA: Array<{ mIdx: number; val: number }> = [];
  for (let my = 0; my < MACROS_PER_SIDE; my++) {
    for (let mx = 0; mx < MACROS_PER_SIDE; mx++) {
      const mIdx = my * MACROS_PER_SIDE + mx;
      const v = Math.cos((2 * Math.PI * (9 * mx + 11 * my)) / MACROS_PER_SIDE);
      scoreA.push({ mIdx, val: v });
    }
  }
  scoreA.sort((a, b) => Math.abs(b.val) - Math.abs(a.val));
  let posA = 0;
  let negA = 0;
  for (let i = 0; i < scoreA.length && PILOT_MACRO_INDICES.length < 10; i++) {
    const { mIdx, val } = scoreA[i];
    const s = val >= 0 ? 1 : -1;
    if (s > 0 && posA >= 5) continue;
    if (s < 0 && negA >= 5) continue;
    used[mIdx] = 1;
    PILOT_MACRO_INDICES.push(mIdx);
    MACRO_SIGN[mIdx] = s;
    if (s > 0) posA++;
    else negA++;
  }

  // Lattice B (10 blocks): reinforces off-8px-grid (-9, 11) cycles/256px
  const scoreB: Array<{ mIdx: number; val: number }> = [];
  for (let my = 0; my < MACROS_PER_SIDE; my++) {
    for (let mx = 0; mx < MACROS_PER_SIDE; mx++) {
      const mIdx = my * MACROS_PER_SIDE + mx;
      if (used[mIdx]) continue;
      const v = Math.cos((2 * Math.PI * (-9 * mx + 11 * my)) / MACROS_PER_SIDE);
      scoreB.push({ mIdx, val: v });
    }
  }
  scoreB.sort((a, b) => Math.abs(b.val) - Math.abs(a.val));
  let posB = 0;
  let negB = 0;
  for (let i = 0; i < scoreB.length && PILOT_MACRO_INDICES.length < 20; i++) {
    const { mIdx, val } = scoreB[i];
    const s = val >= 0 ? 1 : -1;
    if (s > 0 && posB >= 5) continue;
    if (s < 0 && negB >= 5) continue;
    used[mIdx] = 1;
    PILOT_MACRO_INDICES.push(mIdx);
    MACRO_SIGN[mIdx] = s;
    if (s > 0) posB++;
    else negB++;
  }

  const remaining: number[] = [];
  for (let i = 0; i < TOTAL_MACROS; i++) {
    if (used[i] === 0) remaining.push(i);
  }
  for (let i = remaining.length - 1; i > 0; i--) {
    const j = nextRand() % (i + 1);
    const tmp = remaining[i];
    remaining[i] = remaining[j];
    remaining[j] = tmp;
  }

  // 12 symmetry-breaking PN pilot blocks (unique global phase) + 224 data blocks
  for (let i = 0; i < remaining.length; i++) {
    const mIdx = remaining[i];
    if (PILOT_MACRO_INDICES.length < PILOT_MACROS) {
      PILOT_MACRO_INDICES.push(mIdx);
      MACRO_SIGN[mIdx] = (i & 1) === 0 ? 1 : -1;
    } else {
      DATA_MACRO_INDICES.push(mIdx);
      MACRO_SIGN[mIdx] = (nextRand() & 1) === 0 ? 1 : -1;
    }
  }

  for (let i = 0; i < RS_N; i++) {
    WHITENING_MASK[i] = nextRand() & 0xff;
  }
})();

const PILOT_TEMPLATE_256 = new Float32Array(TILE_DIM * TILE_DIM);

(() => {
  for (let p = 0; p < PILOT_MACRO_INDICES.length; p++) {
    const mIdx = PILOT_MACRO_INDICES[p];
    const mx = mIdx & (MACROS_PER_SIDE - 1);
    const my = mIdx >> 4;
    const sign = MACRO_SIGN[mIdx];
    const baseX = mx * MACRO_DIM;
    const baseY = my * MACRO_DIM;
    for (let ly = 0; ly < MACRO_DIM; ly++) {
      const rowOff = (baseY + ly) * TILE_DIM + baseX;
      for (let lx = 0; lx < MACRO_DIM; lx++) {
        PILOT_TEMPLATE_256[rowOff + lx] = sign;
      }
    }
  }
})();

export function renderTile(bits: Uint8Array, tileSize: 256, amplitude: number): Float32Array {
  const out = new Float32Array(tileSize * tileSize);
  if (amplitude <= 0 || !Number.isFinite(amplitude)) {
    return out;
  }

  const maxOffset = Math.min(amplitude, MAX_NORM_OFFSET);
  const payloadBytes = new Uint8Array(RS_K);
  payloadBytes.set(bits.subarray(0, Math.min(bits.length, RS_K)), 0);
  const encoded = rsEncode(payloadBytes);
  for (let i = 0; i < RS_N; i++) {
    encoded[i] ^= WHITENING_MASK[i];
  }

  // Pilot blocks get full [-maxOffset, +maxOffset]
  for (let i = 0; i < out.length; i++) {
    const p = PILOT_TEMPLATE_256[i];
    if (p !== 0) {
      out[i] = p * maxOffset;
    }
  }

  // Data blocks get full [-maxOffset, +maxOffset]
  for (let bitIdx = 0; bitIdx < RS_DATA_BITS; bitIdx++) {
    const byteIdx = bitIdx >> 3;
    const bitInByte = 7 - (bitIdx & 7);
    const bitVal = (encoded[byteIdx] >>> bitInByte) & 1;
    const bitSign = bitVal === 1 ? 1 : -1;

    const mIdx = DATA_MACRO_INDICES[bitIdx];
    const mx = mIdx & (MACROS_PER_SIDE - 1);
    const my = mIdx >> 4;
    const delta = bitSign * MACRO_SIGN[mIdx] * maxOffset;

    const baseX = mx * MACRO_DIM;
    const baseY = my * MACRO_DIM;
    for (let ly = 0; ly < MACRO_DIM; ly++) {
      const rowOff = (baseY + ly) * TILE_DIM + baseX;
      for (let lx = 0; lx < MACRO_DIM; lx++) {
        out[rowOff + lx] = delta;
      }
    }
  }

  return out;
}

// --- Fast Radix-2 1D & 2D FFT ---

function fft1d(re: Float32Array, im: Float32Array, n: number, inverse: boolean): void {
  // Bit-reversal permutation
  let j = 0;
  for (let i = 0; i < n; i++) {
    if (i < j) {
      const tr = re[i];
      const ti = im[i];
      re[i] = re[j];
      im[i] = im[j];
      re[j] = tr;
      im[j] = ti;
    }
    let m = n >> 1;
    while (m >= 1 && j >= m) {
      j -= m;
      m >>= 1;
    }
    j += m;
  }

  const sign = inverse ? 1 : -1;
  for (let len = 2; len <= n; len <<= 1) {
    const half = len >> 1;
    const ang = (sign * 2 * Math.PI) / len;
    const wStepRe = Math.cos(ang);
    const wStepIm = Math.sin(ang);
    for (let i = 0; i < n; i += len) {
      let wRe = 1;
      let wIm = 0;
      for (let k = 0; k < half; k++) {
        const even = i + k;
        const odd = even + half;
        const tRe = wRe * re[odd] - wIm * im[odd];
        const tIm = wRe * im[odd] + wIm * re[odd];
        re[odd] = re[even] - tRe;
        im[odd] = im[even] - tIm;
        re[even] += tRe;
        im[even] += tIm;
        const nextWRe = wRe * wStepRe - wIm * wStepIm;
        wIm = wRe * wStepIm + wIm * wStepRe;
        wRe = nextWRe;
      }
    }
  }

  if (inverse) {
    const invN = 1 / n;
    for (let i = 0; i < n; i++) {
      re[i] *= invN;
      im[i] *= invN;
    }
  }
}

function fft2d(re: Float32Array, im: Float32Array, n: number, inverse: boolean): void {
  const rowRe = new Float32Array(n);
  const rowIm = new Float32Array(n);
  for (let y = 0; y < n; y++) {
    const off = y * n;
    rowRe.set(re.subarray(off, off + n));
    rowIm.set(im.subarray(off, off + n));
    fft1d(rowRe, rowIm, n, inverse);
    re.set(rowRe, off);
    im.set(rowIm, off);
  }
  const colRe = new Float32Array(n);
  const colIm = new Float32Array(n);
  for (let x = 0; x < n; x++) {
    for (let y = 0; y < n; y++) {
      const idx = y * n + x;
      colRe[y] = re[idx];
      colIm[y] = im[idx];
    }
    fft1d(colRe, colIm, n, inverse);
    for (let y = 0; y < n; y++) {
      const idx = y * n + x;
      re[idx] = colRe[y];
      im[idx] = colIm[y];
    }
  }
}

const PILOT_FFT_RE = new Float32Array(TILE_DIM * TILE_DIM);
const PILOT_FFT_IM = new Float32Array(TILE_DIM * TILE_DIM);
const PILOT_SPECTRAL_PEAKS: Array<{ fx: number; fy: number; weight: number }> = [];

(() => {
  PILOT_FFT_RE.set(PILOT_TEMPLATE_256);
  fft2d(PILOT_FFT_RE, PILOT_FFT_IM, TILE_DIM, false);

  const cands: Array<{ fx: number; fy: number; power: number }> = [];
  for (let ky = 5; ky <= 22; ky++) {
    if ((ky & 7) === 0) continue;
    for (let kx = -22; kx <= 22; kx++) {
      if (Math.abs(kx) < 5 || (Math.abs(kx) & 7) === 0) continue;
      if (kx * kx + ky * ky > 24 * 24) continue;
      const ux = ((kx % TILE_DIM) + TILE_DIM) % TILE_DIM;
      const idx = ky * TILE_DIM + ux;
      const p = PILOT_FFT_RE[idx] * PILOT_FFT_RE[idx] + PILOT_FFT_IM[idx] * PILOT_FFT_IM[idx];
      cands.push({ fx: kx, fy: ky, power: p });
    }
  }
  cands.sort((a, b) => b.power - a.power);
  const maxP = cands.length > 0 ? cands[0].power : 1;
  for (let i = 0; i < Math.min(8, cands.length); i++) {
    PILOT_SPECTRAL_PEAKS.push({
      fx: cands[i].fx,
      fy: cands[i].fy,
      weight: cands[i].power / maxP,
    });
  }
})();

// --- Decoding Pipeline ---

function computeCleanResidual(
  data: Uint8ClampedArray,
  width: number,
  height: number,
): { residual: Float32Array; weights: Float32Array } {
  const n = width * height;
  const lum = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const p = i * 4;
    lum[i] = 0.299 * data[p] + 0.587 * data[p + 1] + 0.114 * data[p + 2];
  }

  // Edge-stop separable bilateral mean (radius = 14, stride = 2) so UI card borders
  // and text strokes never bleed halos into adjacent watermarked backgrounds.
  const rad = 14;
  const step = 2;
  const edgeThresh = 7.5;
  const tmp = new Float32Array(n);

  for (let y = 0; y < height; y++) {
    const row = y * width;
    for (let x = 0; x < width; x++) {
      const center = lum[row + x];
      let sum = center;
      let count = 1;
      const xMin = Math.max(0, x - rad);
      const xMax = Math.min(width - 1, x + rad);
      for (let nx = x - step; nx >= xMin; nx -= step) {
        const v = lum[row + nx];
        if (Math.abs(v - center) <= edgeThresh) {
          sum += v;
          count++;
        }
      }
      for (let nx = x + step; nx <= xMax; nx += step) {
        const v = lum[row + nx];
        if (Math.abs(v - center) <= edgeThresh) {
          sum += v;
          count++;
        }
      }
      tmp[row + x] = sum / count;
    }
  }

  const residual = new Float32Array(n);
  const weights = new Float32Array(n);

  for (let y = 0; y < height; y++) {
    const row = y * width;
    const yMin = Math.max(0, y - rad);
    const yMax = Math.min(height - 1, y + rad);
    const ryMin = Math.max(0, y - 2);
    const ryMax = Math.min(height - 1, y + 2);

    for (let x = 0; x < width; x++) {
      const idx = row + x;
      const centerTmp = tmp[idx];
      let sum = centerTmp;
      let count = 1;
      for (let ny = y - step; ny >= yMin; ny -= step) {
        const v = tmp[ny * width + x];
        if (Math.abs(v - centerTmp) <= edgeThresh) {
          sum += v;
          count++;
        }
      }
      for (let ny = y + step; ny <= yMax; ny += step) {
        const v = tmp[ny * width + x];
        if (Math.abs(v - centerTmp) <= edgeThresh) {
          sum += v;
          count++;
        }
      }

      const diff = lum[idx] - sum / count;

      // 5x5 local range check: suppress pixels directly on sharp UI borders/text strokes
      let minV = lum[idx];
      let maxV = minV;
      const rxMin = Math.max(0, x - 2);
      const rxMax = Math.min(width - 1, x + 2);
      for (let ry = ryMin; ry <= ryMax; ry++) {
        const rRow = ry * width;
        for (let rx = rxMin; rx <= rxMax; rx++) {
          const lv = lum[rRow + rx];
          if (lv < minV) minV = lv;
          if (lv > maxV) maxV = lv;
        }
      }
      const range = maxV - minV;
      const excess = Math.max(0, range - 6);
      const w = Math.exp(-(excess * excess) / 16) * Math.exp(-(diff * diff) / 100);
      weights[idx] = w;
      residual[idx] = diff * w;
    }
  }

  return { residual, weights };
}

function estimateScaleCandidates(
  residual: Float32Array,
  width: number,
  height: number,
): number[] {
  const fftN = 512;
  const re = new Float32Array(fftN * fftN);
  const im = new Float32Array(fftN * fftN);

  const copyW = Math.min(width, fftN);
  const copyH = Math.min(height, fftN);
  const startX = width > fftN ? (width - fftN) >> 1 : 0;
  const startY = height > fftN ? (height - fftN) >> 1 : 0;

  const taper = (idx: number, len: number): number => {
    const d = Math.min(idx, len - 1 - idx);
    if (d >= 16) return 1;
    return 0.5 * (1 - Math.cos((Math.PI * (d + 0.5)) / 16));
  };

  for (let y = 0; y < copyH; y++) {
    const wy = taper(y, copyH);
    const srcOff = (startY + y) * width + startX;
    const dstOff = y * fftN;
    for (let x = 0; x < copyW; x++) {
      re[dstOff + x] = residual[srcOff + x] * wy * taper(x, copyW);
    }
  }

  fft2d(re, im, fftN, false);

  const power = new Float32Array(fftN * fftN);
  for (let i = 0; i < power.length; i++) {
    power[i] = re[i] * re[i] + im[i] * im[i];
  }

  const samplePower = (fx: number, fy: number): number => {
    const kx = ((fx % fftN) + fftN) % fftN;
    const ky = ((fy % fftN) + fftN) % fftN;
    const x0 = Math.floor(kx);
    const y0 = Math.floor(ky);
    const tx = kx - x0;
    const ty = ky - y0;
    const x1 = (x0 + 1) & (fftN - 1);
    const y1 = (y0 + 1) & (fftN - 1);
    const p00 = power[y0 * fftN + x0];
    const p10 = power[y0 * fftN + x1];
    const p01 = power[y1 * fftN + x0];
    const p11 = power[y1 * fftN + x1];
    return (
      p00 * (1 - tx) * (1 - ty) +
      p10 * tx * (1 - ty) +
      p01 * (1 - tx) * ty +
      p11 * tx * ty
    );
  };

  const scoreScale = (s: number): number => {
    const factor = fftN / (TILE_DIM * s);
    let score = 0;
    for (let k = 0; k < PILOT_SPECTRAL_PEAKS.length; k++) {
      const peak = PILOT_SPECTRAL_PEAKS[k];
      const px = peak.fx * factor;
      const py = peak.fy * factor;
      const p = samplePower(px, py);
      const bg =
        0.125 *
        (samplePower(px + 4, py) +
          samplePower(px - 4, py) +
          samplePower(px, py + 4) +
          samplePower(px, py - 4) +
          samplePower(px + 3, py + 3) +
          samplePower(px - 3, py + 3) +
          samplePower(px + 3, py - 3) +
          samplePower(px - 3, py - 3));
      const ratio = p / (bg + 1e-6);
      score += peak.weight * Math.log1p(Math.max(0, ratio - 1.2));
    }
    return score;
  };

  // Coarse sweep 0.50 .. 1.50 and extract true local maxima
  const rawScores = new Float64Array(201);
  for (let i = 0; i <= 200; i++) {
    rawScores[i] = scoreScale(0.5 + i * 0.005);
  }
  const scores: Array<{ s: number; score: number }> = [];
  for (let i = 0; i <= 200; i++) {
    const prev = i > 0 ? rawScores[i - 1] : -Infinity;
    const next = i < 200 ? rawScores[i + 1] : -Infinity;
    if (rawScores[i] >= prev && rawScores[i] >= next) {
      scores.push({ s: 0.5 + i * 0.005, score: rawScores[i] });
    }
  }
  scores.sort((a, b) => b.score - a.score);

  const refined: number[] = [];
  for (let c = 0; c < scores.length; c++) {
    const center = scores[c].s;
    let duplicate = false;
    for (let r = 0; r < refined.length; r++) {
      if (Math.abs(refined[r] - center) < 0.05) {
        duplicate = true;
        break;
      }
    }
    if (duplicate) continue;

    let bestS = center;
    let bestScore = scores[c].score;
    for (let step = -20; step <= 20; step++) {
      const cand = center + step * 0.0005;
      if (cand < 0.48 || cand > 1.52) continue;
      const sc = scoreScale(cand);
      if (sc > bestScore) {
        bestScore = sc;
        bestS = cand;
      }
    }
    refined.push(bestS);
    if (refined.length >= 6) break;
  }

  return refined;
}

function foldResampledResidual(
  residual: Float32Array,
  weights: Float32Array,
  width: number,
  height: number,
  scale: number,
): Float32Array {
  const out = new Float32Array(TILE_DIM * TILE_DIM);
  const wSum = new Float32Array(TILE_DIM * TILE_DIM);

  const dstW = Math.floor((width - 1) / scale);
  const dstH = Math.floor((height - 1) / scale);
  if (dstW < 32 || dstH < 32) {
    return out;
  }

  for (let uy = 0; uy < dstH; uy++) {
    const sy = uy * scale;
    const y0 = Math.floor(sy);
    const ty = sy - y0;
    const y1 = y0 + 1 < height ? y0 + 1 : y0;
    const ty0 = uy & (TILE_DIM - 1);
    const dstRow = ty0 * TILE_DIM;
    const row0 = y0 * width;
    const row1 = y1 * width;

    for (let ux = 0; ux < dstW; ux++) {
      const sx = ux * scale;
      const x0 = Math.floor(sx);
      const tx = sx - x0;
      const x1 = x0 + 1 < width ? x0 + 1 : x0;
      const k00 = (1 - tx) * (1 - ty);
      const k10 = tx * (1 - ty);
      const k01 = (1 - tx) * ty;
      const k11 = tx * ty;
      const val =
        residual[row0 + x0] * k00 +
        residual[row0 + x1] * k10 +
        residual[row1 + x0] * k01 +
        residual[row1 + x1] * k11;
      const w =
        weights[row0 + x0] * k00 +
        weights[row0 + x1] * k10 +
        weights[row1 + x0] * k01 +
        weights[row1 + x1] * k11;
      const dstIdx = dstRow + (ux & (TILE_DIM - 1));
      out[dstIdx] += val;
      wSum[dstIdx] += w;
    }
  }

  for (let i = 0; i < out.length; i++) {
    if (wSum[i] > 0.05) {
      out[i] /= Math.max(wSum[i], 0.25);
    } else {
      out[i] = 0;
    }
  }
  return out;
}

function findTilePhaseCandidates(
  folded: Float32Array,
): Array<{ dx: number; dy: number; zScore: number }> {
  const n = TILE_DIM * TILE_DIM;
  const re = new Float32Array(n);
  const im = new Float32Array(n);
  re.set(folded);
  fft2d(re, im, TILE_DIM, false);

  for (let i = 0; i < n; i++) {
    const ar = re[i];
    const ai = im[i];
    const br = PILOT_FFT_RE[i];
    const bi = PILOT_FFT_IM[i];
    // F * conj(P)
    re[i] = ar * br + ai * bi;
    im[i] = ai * br - ar * bi;
  }

  fft2d(re, im, TILE_DIM, true);

  let maxVal = -Infinity;
  let bestIdx = 0;
  let sum = 0;
  let sumSq = 0;
  for (let i = 0; i < n; i++) {
    const v = re[i];
    sum += v;
    sumSq += v * v;
    if (v > maxVal) {
      maxVal = v;
      bestIdx = i;
    }
  }
  const mean = sum / n;
  const std = Math.sqrt(Math.max(1e-12, sumSq / n - mean * mean));
  const dx0 = bestIdx & (TILE_DIM - 1);
  const dy0 = bestIdx >> 8;
  const z0 = (maxVal - mean) / std;
  const out: Array<{ dx: number; dy: number; zScore: number }> = [{ dx: dx0, dy: dy0, zScore: z0 }];

  // Second well-separated peak in case a lattice sidelobe competes
  let secondVal = -Infinity;
  let secondIdx = -1;
  for (let i = 0; i < n; i++) {
    const v = re[i];
    if (v <= secondVal) continue;
    const x = i & (TILE_DIM - 1);
    const y = i >> 8;
    const adx = Math.min(Math.abs(x - dx0), TILE_DIM - Math.abs(x - dx0));
    const ady = Math.min(Math.abs(y - dy0), TILE_DIM - Math.abs(y - dy0));
    if (adx < 6 && ady < 6) continue;
    secondVal = v;
    secondIdx = i;
  }
  if (secondIdx >= 0) {
    const z1 = (secondVal - mean) / std;
    if (z1 >= 3.0) {
      out.push({ dx: secondIdx & (TILE_DIM - 1), dy: secondIdx >> 8, zScore: z1 });
    }
  }

  return out;
}

function extractPayloadFromAlignedTile(
  folded: Float32Array,
  dx: number,
  dy: number,
): Uint8Array | null {
  const llrs = new Float32Array(RS_DATA_BITS);
  for (let bitIdx = 0; bitIdx < RS_DATA_BITS; bitIdx++) {
    const mIdx = DATA_MACRO_INDICES[bitIdx];
    const mx = mIdx & (MACROS_PER_SIDE - 1);
    const my = mIdx >> 4;
    const baseX = mx * MACRO_DIM;
    const baseY = my * MACRO_DIM;

    // Integrate inner 12x12 core of each 16x16 macro-block with soft per-pixel clamp to resist UI edges
    let sum = 0;
    for (let ly = 2; ly < MACRO_DIM - 2; ly++) {
      const sy = (baseY + ly + dy) & (TILE_DIM - 1);
      const rowOff = sy * TILE_DIM;
      for (let lx = 2; lx < MACRO_DIM - 2; lx++) {
        const sx = (baseX + lx + dx) & (TILE_DIM - 1);
        const v = folded[rowOff + sx];
        sum += v > 4 ? 4 : v < -4 ? -4 : v;
      }
    }
    llrs[bitIdx] = sum * MACRO_SIGN[mIdx];
  }

  const hardBytes = new Uint8Array(RS_N);
  for (let bitIdx = 0; bitIdx < RS_DATA_BITS; bitIdx++) {
    if (llrs[bitIdx] > 0) {
      hardBytes[bitIdx >> 3] |= 1 << (7 - (bitIdx & 7));
    }
  }
  for (let i = 0; i < RS_N; i++) {
    hardBytes[i] ^= WHITENING_MASK[i];
  }

  const direct = rsDecode(hardBytes);
  if (direct !== null) {
    return new Uint8Array(direct.data);
  }

  // Chase-style soft-decision retry on up to 4 weakest bits
  const weakOrder = Array.from({ length: RS_DATA_BITS }, (_, idx) => idx).sort(
    (a, b) => Math.abs(llrs[a]) - Math.abs(llrs[b]),
  );
  const w0 = weakOrder[0];
  const w1 = weakOrder[1];
  const w2 = weakOrder[2];
  const w3 = weakOrder[3];
  for (let mask = 1; mask < 16; mask++) {
    const candidate = new Uint8Array(hardBytes);
    if (mask & 1) candidate[w0 >> 3] ^= 1 << (7 - (w0 & 7));
    if (mask & 2) candidate[w1 >> 3] ^= 1 << (7 - (w1 & 7));
    if (mask & 4) candidate[w2 >> 3] ^= 1 << (7 - (w2 & 7));
    if (mask & 8) candidate[w3 >> 3] ^= 1 << (7 - (w3 & 7));
    const decoded = rsDecode(candidate);
    if (decoded !== null && decoded.corrected <= 3) {
      return new Uint8Array(decoded.data);
    }
  }

  return null;
}

export function decodeFromImageData(img: {
  width: number;
  height: number;
  data: Uint8ClampedArray;
}): Uint8Array | null {
  const { width, height, data } = img;
  if (width < 64 || height < 64 || data.length < width * height * 4) {
    return null;
  }

  const { residual, weights } = computeCleanResidual(data, width, height);
  const scaleCandidates = estimateScaleCandidates(residual, width, height);

  const tryScale = (s: number): { decoded: Uint8Array | null; bestZ: number } => {
    if (s < 0.48 || s > 1.52) return { decoded: null, bestZ: 0 };
    const folded = foldResampledResidual(residual, weights, width, height, s);
    const phases = findTilePhaseCandidates(folded);
    let bestZ = 0;
    for (let p = 0; p < phases.length; p++) {
      const { dx, dy, zScore } = phases[p];
      if (zScore > bestZ) bestZ = zScore;
      if (zScore < 3.0) continue;
      const decoded = extractPayloadFromAlignedTile(folded, dx, dy);
      if (decoded !== null) {
        return { decoded, bestZ };
      }
    }
    return { decoded: null, bestZ };
  };

  for (let c = 0; c < scaleCandidates.length; c++) {
    const baseScale = scaleCandidates[c];
    const offsets = [0, -0.001, 0.001, -0.002, 0.002, -0.004, 0.004];
    let bestAnchor = baseScale;
    let bestAnchorZ = 0;

    for (let t = 0; t < offsets.length; t++) {
      const s = baseScale + offsets[t];
      const res = tryScale(s);
      if (res.decoded !== null) {
        return res.decoded;
      }
      if (res.bestZ > bestAnchorZ) {
        bestAnchorZ = res.bestZ;
        bestAnchor = s;
      }
    }

    // If a strong pilot pull (z >= 3.6) was detected slightly off-center (e.g. +/-0.04),
    // hill-climb the scale using pilot cross-correlation z-score until locked.
    if (bestAnchorZ >= 3.6) {
      let curS = bestAnchor;
      let curZ = bestAnchorZ;
      for (const step of [0.012, 0.006, 0.003, 0.001]) {
        for (const dir of [-1, 1]) {
          for (let iter = 0; iter < 5; iter++) {
            const candS = curS + dir * step;
            const res = tryScale(candS);
            if (res.decoded !== null) {
              return res.decoded;
            }
            if (res.bestZ > curZ + 0.05) {
              curZ = res.bestZ;
              curS = candS;
            } else {
              break;
            }
          }
        }
      }
    }
  }

  return null;
}
