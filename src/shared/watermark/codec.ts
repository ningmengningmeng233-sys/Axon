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
const BLOCK_DIM = 8;
const BLOCKS_PER_SIDE = TILE_DIM / BLOCK_DIM;
const TOTAL_BLOCKS = BLOCKS_PER_SIDE * BLOCKS_PER_SIDE;
const MAX_NORM_OFFSET = 3 / 255;

const RS_N = 32;
const RS_K = 20;
const RS_PARITY = RS_N - RS_K;
const RS_DATA_BITS = RS_N * 8;
const BLOCK_REPS = 3;

const PAGE_TO_CODE: Record<WatermarkPage, number> = {
  home: 0,
  trends: 1,
  dash: 2,
  verify: 3,
};

const CODE_TO_PAGE: ReadonlyArray<WatermarkPage> = ['home', 'trends', 'dash', 'verify'];

const PILOT_FREQS: ReadonlyArray<readonly [number, number, number]> = [
  [9, 7, 0.25],
  [-9, 7, 1.45],
  [5, 11, 2.65],
  [-5, 11, 0.85],
  [13, 10, 2.05],
  [-13, 10, 3.10],
  [8, 15, 1.15],
  [-8, 15, 2.35],
];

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
        for (let k = 0; k < errLoc.length; k++) {
          oldLoc[k] = gfMul(errLoc[k], invDelta);
        }
        errLoc = newLoc;
      } else {
        oldLoc = oldLoc.slice();
      }
      const scale = delta;
      for (let k = 0; k < oldLoc.length; k++) {
        if (k < errLoc.length) {
          errLoc[k] ^= gfMul(scale, oldLoc[k]);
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

    const mag = gfDiv(num, den);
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

// --- Tile Geometry, Pilot & 8x8 DCT Data Basis ---

const PILOT_BLOCK_MASK = new Uint8Array(TOTAL_BLOCKS);
const DATA_BLOCK_INDICES: number[] = [];
const BLOCK_SIGN = new Int8Array(TOTAL_BLOCKS);

(() => {
  let seed = 0x9e3779b9;
  const nextRand = (): number => {
    seed ^= seed << 13;
    seed ^= seed >>> 17;
    seed ^= seed << 5;
    return seed >>> 0;
  };

  for (let by = 0; by < BLOCKS_PER_SIDE; by++) {
    for (let bx = 0; bx < BLOCKS_PER_SIDE; bx++) {
      const idx = by * BLOCKS_PER_SIDE + bx;
      BLOCK_SIGN[idx] = (nextRand() & 1) === 0 ? 1 : -1;
      if ((bx & 1) === 0 && (by & 1) === 0) {
        PILOT_BLOCK_MASK[idx] = 1;
      } else {
        DATA_BLOCK_INDICES.push(idx);
      }
    }
  }

  // Deterministic Fisher-Yates shuffle of DATA_BLOCK_INDICES
  for (let i = DATA_BLOCK_INDICES.length - 1; i > 0; i--) {
    const j = nextRand() % (i + 1);
    const tmp = DATA_BLOCK_INDICES[i];
    DATA_BLOCK_INDICES[i] = DATA_BLOCK_INDICES[j];
    DATA_BLOCK_INDICES[j] = tmp;
  }
})();

// Precompute 8x8 differential DCT basis: D(1,2) - D(2,1)
const BASIS_DIFF = new Float32Array(BLOCK_DIM * BLOCK_DIM);
const BASIS_12 = new Float32Array(BLOCK_DIM * BLOCK_DIM);
const BASIS_21 = new Float32Array(BLOCK_DIM * BLOCK_DIM);
let BASIS_DIFF_PEAK = 0;

(() => {
  const c1 = (x: number, u: number): number => Math.cos(((2 * x + 1) * u * Math.PI) / 16);
  for (let ly = 0; ly < BLOCK_DIM; ly++) {
    for (let lx = 0; lx < BLOCK_DIM; lx++) {
      const b12 = 0.25 * c1(lx, 1) * c1(ly, 2);
      const b21 = 0.25 * c1(lx, 2) * c1(ly, 1);
      const diff = b12 - b21;
      const idx = ly * BLOCK_DIM + lx;
      BASIS_12[idx] = b12;
      BASIS_21[idx] = b21;
      BASIS_DIFF[idx] = diff;
      const absDiff = Math.abs(diff);
      if (absDiff > BASIS_DIFF_PEAK) {
        BASIS_DIFF_PEAK = absDiff;
      }
    }
  }
})();

const PILOT_TEMPLATE_256 = new Float32Array(TILE_DIM * TILE_DIM);

(() => {
  let maxAbs = 0;
  const raw = new Float32Array(TILE_DIM * TILE_DIM);
  for (let y = 0; y < TILE_DIM; y++) {
    const by = y >> 3;
    for (let x = 0; x < TILE_DIM; x++) {
      const bx = x >> 3;
      const bIdx = by * BLOCKS_PER_SIDE + bx;
      if (PILOT_BLOCK_MASK[bIdx] === 0) continue;
      let sum = 0;
      for (let k = 0; k < PILOT_FREQS.length; k++) {
        const [fx, fy, phase] = PILOT_FREQS[k];
        sum += Math.cos((2 * Math.PI * (fx * x + fy * y)) / TILE_DIM + phase);
      }
      raw[y * TILE_DIM + x] = sum;
      const a = Math.abs(sum);
      if (a > maxAbs) maxAbs = a;
    }
  }
  const norm = maxAbs > 0 ? 1 / maxAbs : 1;
  for (let i = 0; i < raw.length; i++) {
    PILOT_TEMPLATE_256[i] = raw[i] * norm;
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

  // Pilot blocks get full [-maxOffset, +maxOffset]
  for (let i = 0; i < out.length; i++) {
    const p = PILOT_TEMPLATE_256[i];
    if (p !== 0) {
      out[i] = clampOffset(p * maxOffset, maxOffset);
    }
  }

  // Data blocks: 768 blocks = 3 reps * 256 bits
  const dataScale = maxOffset / BASIS_DIFF_PEAK;
  const totalDataSlots = RS_DATA_BITS * BLOCK_REPS;
  for (let slot = 0; slot < totalDataSlots; slot++) {
    const bitIdx = slot % RS_DATA_BITS;
    const byteIdx = bitIdx >> 3;
    const bitInByte = 7 - (bitIdx & 7);
    const bitVal = (encoded[byteIdx] >>> bitInByte) & 1;
    const bitSign = bitVal === 1 ? 1 : -1;

    const bIdx = DATA_BLOCK_INDICES[slot];
    const bx = bIdx & (BLOCKS_PER_SIDE - 1);
    const by = bIdx >> 5;
    const blockSign = BLOCK_SIGN[bIdx];
    const amp = bitSign * blockSign * dataScale;

    const baseX = bx * BLOCK_DIM;
    const baseY = by * BLOCK_DIM;
    for (let ly = 0; ly < BLOCK_DIM; ly++) {
      const rowOff = (baseY + ly) * TILE_DIM + baseX;
      const bOff = ly * BLOCK_DIM;
      for (let lx = 0; lx < BLOCK_DIM; lx++) {
        out[rowOff + lx] = clampOffset(amp * BASIS_DIFF[bOff + lx], maxOffset);
      }
    }
  }

  return out;
}

function clampOffset(val: number, maxOffset: number): number {
  if (val > maxOffset) return maxOffset;
  if (val < -maxOffset) return -maxOffset;
  return val;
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

(() => {
  PILOT_FFT_RE.set(PILOT_TEMPLATE_256);
  fft2d(PILOT_FFT_RE, PILOT_FFT_IM, TILE_DIM, false);
})();

// --- Decoding Pipeline ---

function computeCleanResidual(
  data: Uint8ClampedArray,
  width: number,
  height: number,
): Float32Array {
  const n = width * height;
  const lum = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    const p = i * 4;
    lum[i] = 0.299 * data[p] + 0.587 * data[p + 1] + 0.114 * data[p + 2];
  }

  // Separable 15x15 box mean (radius = 7)
  const rad = 7;
  const tmp = new Float32Array(n);
  for (let y = 0; y < height; y++) {
    const row = y * width;
    let sum = 0;
    let count = 0;
    const initEnd = Math.min(width - 1, rad);
    for (let x = 0; x <= initEnd; x++) {
      sum += lum[row + x];
      count++;
    }
    for (let x = 0; x < width; x++) {
      if (x > rad) {
        sum -= lum[row + x - rad - 1];
        count--;
      }
      if (x > 0 && x + rad < width) {
        sum += lum[row + x + rad];
        count++;
      }
      tmp[row + x] = sum / count;
    }
  }

  const out = new Float32Array(n);
  for (let x = 0; x < width; x++) {
    let sum = 0;
    let count = 0;
    const initEnd = Math.min(height - 1, rad);
    for (let y = 0; y <= initEnd; y++) {
      sum += tmp[y * width + x];
      count++;
    }
    for (let y = 0; y < height; y++) {
      if (y > rad) {
        sum -= tmp[(y - rad - 1) * width + x];
        count--;
      }
      if (y > 0 && y + rad < height) {
        sum += tmp[(y + rad) * width + x];
        count++;
      }
      const idx = y * width + x;
      const diff = lum[idx] - sum / count;
      // Soft-gate strong UI edges & text strokes (> ~12 levels) while keeping +/-3 intact
      const weight = Math.exp(-(diff * diff) / 144);
      out[idx] = diff * weight;
    }
  }

  return out;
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

  for (let y = 0; y < copyH; y++) {
    const srcOff = (startY + y) * width + startX;
    const dstOff = y * fftN;
    for (let x = 0; x < copyW; x++) {
      // Mild edge taper only when cropping inside larger image
      re[dstOff + x] = residual[srcOff + x];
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
    let signal = 0;
    let noise = 0;
    for (let k = 0; k < PILOT_FREQS.length; k++) {
      const [fx, fy] = PILOT_FREQS[k];
      const px = fx * factor;
      const py = fy * factor;
      const p = samplePower(px, py);
      signal += p;
      // Local background ring (+/-3 bins away)
      const bg =
        0.25 *
        (samplePower(px + 3, py) +
          samplePower(px - 3, py) +
          samplePower(px, py + 3) +
          samplePower(px, py - 3));
      noise += bg;
    }
    return signal / (noise + 1e-6);
  };

  // Coarse sweep 0.50 .. 1.50
  const scores: Array<{ s: number; score: number }> = [];
  for (let i = 0; i <= 200; i++) {
    const s = 0.5 + i * 0.005;
    scores.push({ s, score: scoreScale(s) });
  }
  scores.sort((a, b) => b.score - a.score);

  const refined: number[] = [];
  for (let c = 0; c < Math.min(4, scores.length); c++) {
    const center = scores[c].s;
    let duplicate = false;
    for (let r = 0; r < refined.length; r++) {
      if (Math.abs(refined[r] - center) < 0.015) {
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
    if (refined.length >= 3) break;
  }

  return refined;
}

function foldResampledResidual(
  residual: Float32Array,
  width: number,
  height: number,
  scale: number,
): Float32Array {
  const out = new Float32Array(TILE_DIM * TILE_DIM);
  const counts = new Float32Array(TILE_DIM * TILE_DIM);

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
      const val =
        residual[row0 + x0] * (1 - tx) * (1 - ty) +
        residual[row0 + x1] * tx * (1 - ty) +
        residual[row1 + x0] * (1 - tx) * ty +
        residual[row1 + x1] * tx * ty;
      const dstIdx = dstRow + (ux & (TILE_DIM - 1));
      out[dstIdx] += val;
      counts[dstIdx] += 1;
    }
  }

  for (let i = 0; i < out.length; i++) {
    if (counts[i] > 0) {
      out[i] /= counts[i];
    }
  }
  return out;
}

function findTilePhase(folded: Float32Array): { dx: number; dy: number; zScore: number } {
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
  const variance = Math.max(1e-12, sumSq / n - mean * mean);
  const zScore = (maxVal - mean) / Math.sqrt(variance);

  return {
    dx: bestIdx & (TILE_DIM - 1),
    dy: bestIdx >> 8,
    zScore,
  };
}

function extractPayloadFromAlignedTile(
  folded: Float32Array,
  dx: number,
  dy: number,
): Uint8Array | null {
  const llrs = new Float32Array(RS_DATA_BITS);
  const totalDataSlots = RS_DATA_BITS * BLOCK_REPS;

  for (let slot = 0; slot < totalDataSlots; slot++) {
    const bIdx = DATA_BLOCK_INDICES[slot];
    const bx = bIdx & (BLOCKS_PER_SIDE - 1);
    const by = bIdx >> 5;
    const baseX = bx * BLOCK_DIM;
    const baseY = by * BLOCK_DIM;

    let c12 = 0;
    let c21 = 0;
    for (let ly = 0; ly < BLOCK_DIM; ly++) {
      const sy = (baseY + ly + dy) & (TILE_DIM - 1);
      const rowOff = sy * TILE_DIM;
      const bOff = ly * BLOCK_DIM;
      for (let lx = 0; lx < BLOCK_DIM; lx++) {
        const sx = (baseX + lx + dx) & (TILE_DIM - 1);
        const px = folded[rowOff + sx];
        const bIdxPix = bOff + lx;
        c12 += px * BASIS_12[bIdxPix];
        c21 += px * BASIS_21[bIdxPix];
      }
    }

    const diff = (c12 - c21) * BLOCK_SIGN[bIdx];
    const bitIdx = slot % RS_DATA_BITS;
    llrs[bitIdx] += diff;
  }

  const hardBytes = new Uint8Array(RS_N);
  for (let bitIdx = 0; bitIdx < RS_DATA_BITS; bitIdx++) {
    if (llrs[bitIdx] > 0) {
      hardBytes[bitIdx >> 3] |= 1 << (7 - (bitIdx & 7));
    }
  }

  const direct = rsDecode(hardBytes);
  if (direct !== null) {
    return new Uint8Array(direct.data);
  }

  // Chase-style soft-decision retry on up to 3 weakest bits
  const weakOrder = Array.from({ length: RS_DATA_BITS }, (_, idx) => idx).sort(
    (a, b) => Math.abs(llrs[a]) - Math.abs(llrs[b]),
  );
  const w0 = weakOrder[0];
  const w1 = weakOrder[1];
  const w2 = weakOrder[2];
  for (let mask = 1; mask < 8; mask++) {
    const candidate = new Uint8Array(hardBytes);
    if (mask & 1) candidate[w0 >> 3] ^= 1 << (7 - (w0 & 7));
    if (mask & 2) candidate[w1 >> 3] ^= 1 << (7 - (w1 & 7));
    if (mask & 4) candidate[w2 >> 3] ^= 1 << (7 - (w2 & 7));
    const decoded = rsDecode(candidate);
    if (decoded !== null && decoded.corrected <= 5) {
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

  const residual = computeCleanResidual(data, width, height);
  const scaleCandidates = estimateScaleCandidates(residual, width, height);

  for (let c = 0; c < scaleCandidates.length; c++) {
    const baseScale = scaleCandidates[c];
    const offsets = [0, -0.001, 0.001, -0.002, 0.002, -0.004, 0.004];
    for (let t = 0; t < offsets.length; t++) {
      const s = baseScale + offsets[t];
      if (s < 0.48 || s > 1.52) continue;
      const folded = foldResampledResidual(residual, width, height, s);
      const { dx, dy, zScore } = findTilePhase(folded);
      if (zScore < 5.0) continue;

      const decoded = extractPayloadFromAlignedTile(folded, dx, dy);
      if (decoded !== null) {
        return decoded;
      }
    }
  }

  return null;
}
