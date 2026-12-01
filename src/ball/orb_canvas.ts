// 4x supersampled (256x256) pure textless Siri / ChatGPT-Voice / Apple Liquid Glass silk crystal orb.
// Preserves all telemetry/meter exports for tests & settings while rendering a smooth optical glass jewel.
import type { BallVisualState } from './main.ts';

export type OrbSkinId = 'prism' | 'bridge' | 'plasma' | 'galaxy' | 'glass' | 'caustic' | 'light';
export const ORB_SKINS: ReadonlyArray<readonly [OrbSkinId, string, string]> = [
  ['prism', '黑曜光棱', 'Obsidian'],
  ['bridge', '彗星极光环', 'react-bits'],
  ['plasma', '特斯拉离子球', 'SHDR-13'],
  ['galaxy', '球内微缩星河', 'SHDR-32'],
  ['glass', '琉璃液珠球', 'AI-Orb'],
  ['caustic', '水波光学焦散', 'SHDR-16'],
  ['light', '量子钛金虹彩', 'SHDR-11'],
];
export type OrbMotionMode = 'breathing' | 'connecting' | 'listening' | 'weaving' | 'searching' | 'alert';
export type OrbNetTier = 'fast' | 'moderate' | 'slow';
export type Rgb = readonly [number, number, number];

export interface OrbTelemetry {
  c1: Rgb;
  c2: Rgb;
  c3: Rgb;
  speed: number;
  amp: number;
  fps: number;
  spinSec: number;
  auraAlpha: number;
  netTier: OrbNetTier;
  traffic: number;
}

export type OrbMeterMode = 'budget' | 'avg7d' | 'baseline';
export type OrbMeterTier = 'calm' | 'warm' | 'hot';

export interface OrbMeterInput {
  todayTokens: number;
  todayCostUsd: number;
  usdToCny: number;
  budgetAmount: number;
  budgetCurrency: string;
  avg7dTokens: number;
}

export interface OrbMeterState {
  mode: OrbMeterMode;
  scaleLabel: string;
  ratio: number;
  arcFill: number;
  percent: number;
  tier: OrbMeterTier;
  mainText: string;
  subText: string;
}

export function formatOrbCompactTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0';
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(n >= 10_000_000_000 ? 0 : 1)}B`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 100_000_000 ? 0 : 1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 100_000 ? 0 : 1)}K`;
  return String(Math.round(n));
}

export function computeOrbMeter(input: OrbMeterInput): OrbMeterState {
  const tok = Number.isFinite(input.todayTokens) ? Math.max(0, input.todayTokens) : 0;
  const costUsd = Number.isFinite(input.todayCostUsd) ? Math.max(0, input.todayCostUsd) : 0;
  const fx = Number.isFinite(input.usdToCny) && input.usdToCny > 0 ? input.usdToCny : 7.2;
  const budget = Number.isFinite(input.budgetAmount) ? Math.max(0, input.budgetAmount) : 0;
  const avg7d = Number.isFinite(input.avg7dTokens) ? Math.max(0, input.avg7dTokens) : 0;

  let mode: OrbMeterMode;
  let scaleLabel: string;
  let ratio: number;

  if (budget > 0) {
    mode = 'budget';
    scaleLabel = '日预算';
    const spent = input.budgetCurrency === 'CNY' ? costUsd * fx : costUsd;
    ratio = spent / budget;
  } else if (avg7d > 0) {
    mode = 'avg7d';
    scaleLabel = '近7日均';
    ratio = tok / avg7d;
  } else {
    mode = 'baseline';
    scaleLabel = '今日基准';
    ratio = tok / 500_000;
  }

  const safeRatio = Number.isFinite(ratio) ? Math.max(0, ratio) : 0;
  const percent = Math.min(999, Math.round(safeRatio * 100));
  const tier: OrbMeterTier = safeRatio >= 0.9 ? 'hot' : safeRatio >= 0.6 ? 'warm' : 'calm';
  const arcFill = tok <= 0 && costUsd <= 0 ? 0 : Math.max(0.05, Math.min(1, safeRatio));
  const mainText = formatOrbCompactTokens(tok);
  const subText = mode === 'baseline' && tok <= 0 ? '待机' : `${percent}%`;

  return { mode, scaleLabel, ratio: safeRatio, arcFill, percent, tier, mainText, subText };
}

export function normalizeOrbSkin(raw: string | null | undefined): OrbSkinId {
  if (raw === 'prism') return 'prism';
  if (raw === 'bridge' || raw === 'particles') return 'bridge';
  if (raw === 'plasma' || raw === 'galaxy' || raw === 'glass' || raw === 'caustic' || raw === 'light') return raw;
  return 'prism';
}

export function recommendedOrbSkinForTheme(presetId?: string | null): OrbSkinId {
  switch ((presetId ?? '').trim()) {
    case 'warm-carbon':
      return 'galaxy';
    case 'obsidian-prism':
      return 'prism';
    case 'daylight-crystal':
      return 'light';
    case 'smoked-glass':
      return 'glass';
    default:
      return 'prism';
  }
}

const MODES: Record<BallVisualState, OrbMotionMode> = {
  off: 'breathing', starting: 'connecting', ready: 'listening', working: 'weaving', reconnecting: 'searching', approval: 'alert',
};
export function mapStateToMotionMode(state: BallVisualState): OrbMotionMode { return MODES[state]; }
export function classifyLatencyTier(latencyMs: number | null | undefined): OrbNetTier {
  return latencyMs == null || !Number.isFinite(latencyMs) || latencyMs < 350 ? 'fast' : latencyMs < 1200 ? 'moderate' : 'slow';
}

const { max, min, round, log10, abs } = Math;
const clamp01 = (v: number) => max(0, min(1, v));
const u = (h: number): Rgb => [(h >> 16) & 255, (h >> 8) & 255, h & 255];
const p3 = (a: number, b: number, c: number): Pal3 => [u(a), u(b), u(c)];
const mixRgb = (a: Rgb, b: Rgb, t: number): [number, number, number] => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
const rgbHex = (c: Rgb) => `#${c.map((n) => round(max(0, min(255, n))).toString(16).padStart(2, '0')).join('')}`;

type Pal3 = readonly [Rgb, Rgb, Rgb];
const P_OFF = p3(0x7c8ea8, 0x6366f1, 0xcbd5e1);
const P_START = p3(0xd4a359, 0x38bdf8, 0xfef3c7);
const P_RECON = p3(0xe08a4b, 0xeab308, 0xfef08a);
const P_ALERT = p3(0xe11d48, 0xfb7185, 0xfecdd3);
const P_T0 = p3(0x10b981, 0x38bdf8, 0xa5f3fc);
const P_T1 = p3(0x22d3ee, 0x3b82f6, 0xbae6fd);
const P_T2 = p3(0x6366f1, 0xa855f7, 0xe9d5ff);
const P_T3 = p3(0xf59e0b, 0xfb923c, 0xfde68a);
const P_T4 = p3(0xf97316, 0xf43f5e, 0xfecdd3);
const mixPal = (a: Pal3, b: Pal3, t: number): Pal3 => [mixRgb(a[0], b[0], t), mixRgb(a[1], b[1], t), mixRgb(a[2], b[2], t)];

type ThemeOrbSpec = { off: Pal3; tiers: readonly [Pal3, Pal3, Pal3, Pal3, Pal3] };
const DEFAULT_SPEC: ThemeOrbSpec = { off: P_OFF, tiers: [P_T0, P_T1, P_T2, P_T3, P_T4] };
const THEME_ORB_SPECS: Readonly<Record<string, ThemeOrbSpec>> = {
  'warm-carbon': {
    off: p3(0x8e7b6b, 0xc47a5a, 0xe8d5c4),
    tiers: [
      p3(0xd97757, 0xf6bd60, 0xfde68a),
      p3(0xe08256, 0xf59e0b, 0xfef08a),
      p3(0xea733d, 0xfb923c, 0xfed7aa),
      p3(0xea580c, 0xf97316, 0xfde68a),
      p3(0xdc2626, 0xfb7185, 0xfecdd3),
    ],
  },
  'obsidian-prism': {
    off: p3(0x6e7d99, 0x669df6, 0xdbeafe),
    tiers: [
      p3(0x669df6, 0x9b72cb, 0xdbeafe),
      p3(0x4f8df7, 0x8b5cf6, 0xe0e7ff),
      p3(0x7c6df2, 0xa855f7, 0xf3e8ff),
      p3(0xd97706, 0xf59e0b, 0xfef08a),
      p3(0xf97316, 0xf43f5e, 0xfecdd3),
    ],
  },
  'daylight-crystal': {
    off: p3(0x64748b, 0x3b82f6, 0xe2e8f0),
    tiers: [
      p3(0x2563eb, 0x38bdf8, 0xe0f2fe),
      p3(0x0284c7, 0x06b6d4, 0xcffafe),
      p3(0x4f46e5, 0x7c3aed, 0xede9fe),
      p3(0xd97706, 0xfb923c, 0xfef3c7),
      p3(0xe11d48, 0xf43f5e, 0xffe4e6),
    ],
  },
  'smoked-glass': {
    off: p3(0x7c8ea8, 0x73bdf5, 0xd6e4f0),
    tiers: [
      p3(0x6ee7b7, 0x73bdf5, 0xeef5fb),
      p3(0x34d399, 0x38bdf8, 0xbae6fd),
      p3(0x6366f1, 0x818cf8, 0xe0e7ff),
      p3(0xf59e0b, 0xfb923c, 0xfde68a),
      p3(0xf97316, 0xf43f5e, 0xfecdd3),
    ],
  },
};

export function computeOrbTelemetry(state: BallVisualState, latencyMs: number | null | undefined, rateTokPerMin = 0, burst = 0, themePreset?: string | null): OrbTelemetry {
  const netTier = classifyLatencyTier(latencyMs);
  const spec = (themePreset && THEME_ORB_SPECS[themePreset.trim()]) || DEFAULT_SPEC;
  const fix = (p: Pal3, speed: number, amp: number, fps: number, spinSec: number, auraAlpha: number, traffic: number): OrbTelemetry =>
    ({ c1: p[0], c2: p[1], c3: p[2], speed, amp, fps, spinSec, auraAlpha, netTier, traffic });
  const safeRate = Number.isFinite(rateTokPerMin) ? max(0, rateTokPerMin) : 0;
  if (state === 'off' && safeRate <= 0 && burst <= 0.005) {
    return fix(spec.off, 0.55, 0.85, 30, 10, 0.28, 0);
  }
  if (state === 'starting') return fix(P_START, 1.9, 1.15, 50, 2.2, 0.42, 0.3);
  if (state === 'reconnecting') return fix(P_RECON, 1.6, 1.1, 45, 3, 0.42, 0.2);
  if (state === 'approval') return fix(P_ALERT, 2.2, 1.25, 50, 1.8, 0.5, 0.8);

  const rateNorm = log10(1 + safeRate / 1200) / log10(2501);
  const traffic = clamp01(rateNorm * 0.96 + clamp01(burst) * 0.14 + (state === 'working' ? 0.04 : 0));
  const [t0, t1, t2, t3, t4] = spec.tiers;
  const pal = traffic <= 0.28
    ? mixPal(t0, t1, traffic / 0.28)
    : traffic <= 0.55
      ? mixPal(t1, t2, (traffic - 0.28) / 0.27)
      : traffic <= 0.78
        ? mixPal(t2, t3, (traffic - 0.55) / 0.23)
        : mixPal(t3, t4, (traffic - 0.78) / 0.22);
  const workBoost = state === 'working' ? 0.55 : 0;
  return fix(
    pal,
    0.92 + traffic * 1.75 + workBoost,
    0.94 + traffic * 0.78 + (state === 'working' ? 0.12 : 0),
    traffic > 0.12 || state === 'working' ? 55 : 36,
    +(6.8 - traffic * 5.0 - (state === 'working' ? 0.6 : 0)).toFixed(2),
    0.32 + traffic * 0.28,
    traffic,
  );
}

const VS = 'attribute vec2 P;varying vec2 U;void main(){U=P*.5+.5;gl_Position=vec4(P,0.,1.);}';
const FS = `precision highp float;
varying vec2 U;
uniform float F, O, K;
uniform vec3 A, B, C;
uniform vec2 G;

vec3 h3(vec3 p) {
  p = fract(p * vec3(.1031, .11369, .13787));
  p += dot(p, p.yxz + 19.19);
  return -1.0 + 2.0 * fract(vec3(p.x + p.y, p.x + p.z, p.y + p.z) * p.zyx);
}
float sn3(vec3 p) {
  vec3 i = floor(p + (p.x + p.y + p.z) * .333333);
  vec3 d0 = p - (i - (i.x + i.y + i.z) * .166667);
  vec3 e = step(vec3(0.), d0 - d0.yzx);
  vec3 i1 = e * (1. - e.zxy);
  vec3 i2 = 1. - e.zxy * (1. - e);
  vec3 d1 = d0 - (i1 - .166667), d2 = d0 - (i2 - .333333), d3 = d0 - .5;
  vec4 h = max(.6 - vec4(dot(d0, d0), dot(d1, d1), dot(d2, d2), dot(d3, d3)), 0.);
  return dot(vec4(31.316), h * h * h * h * vec4(dot(d0, h3(i)), dot(d1, h3(i + i1)), dot(d2, h3(i + i2)), dot(d3, h3(i + 1.))));
}
mat2 rot(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }

void main() {
  vec2 p = (U - 0.5) * 2.0;
  vec2 sp = p / 0.93;
  float r = length(sp);
  float alpha = 1.0 - smoothstep(0.964, 0.996, r);
  if (alpha <= 0.001) { gl_FragColor = vec4(0.0); return; }

  float z = sqrt(max(0.0, 1.0 - min(r * r, 1.0)));
  vec3 N = normalize(vec3(sp, z));
  float fres = pow(1.0 - z, 2.65);
  float t = F * 0.44;

  vec2 tilt = G * K * 0.16;
  vec3 q = vec3(sp * 1.15 + tilt, z * 0.7);
  q.xy *= rot(t * 0.22);
  float w1 = sn3(q * 1.08 + vec3(0.0, t * 0.52, -t * 0.34));
  float w2 = sn3(q * 1.38 + vec3(w1 * 0.58, -t * 0.4, t * 0.45));
  float w3 = sn3(vec3(sp * 1.52 - tilt * 0.75, z * 0.88) + vec3(w2 * 0.48, t * 0.28, w1 * 0.36));

  float rib1 = smoothstep(-0.28, 0.66, w1 * 0.6 + w2 * 0.5);
  float rib2 = smoothstep(-0.2, 0.74, w2 * 0.52 - w3 * 0.54);
  vec2 corePos = vec2(sin(t * 0.65) * 0.2, cos(t * 0.52) * 0.18);
  float coreGlow = exp(-dot(sp - corePos, sp - corePos) * 2.2);

  vec3 base = mix(vec3(0.032, 0.042, 0.078), A * 0.24 + vec3(0.038, 0.046, 0.088), z * 0.85 + 0.15);
  vec3 silk = mix(A, B, rib1);
  silk = mix(silk, C, rib2 * 0.6 + coreGlow * 0.38);

  float silkMix = clamp((0.38 + 0.5 * rib1 + 0.3 * rib2) * (0.72 + O * 0.24), 0.0, 0.94);
  vec3 col = mix(base, silk, silkMix);

  float bottomBounce = smoothstep(0.05, 0.86, -sp.y) * smoothstep(0.98, 0.4, r) * (0.3 + 0.24 * O);
  col += mix(B, C, 0.55) * bottomBounce * 0.62;

  float rimPhase = 0.5 + 0.42 * sin(atan(sp.y, sp.x) * 2.0 + t * 1.05);
  vec3 rimCol = mix(B, C, rimPhase);
  col += rimCol * fres * 0.88;
  col += vec3(0.96, 0.98, 1.0) * pow(1.0 - z, 5.4) * 0.42;

  vec3 lightDir = normalize(vec3(-0.45, 0.64, 0.62));
  vec3 halfVec = normalize(lightDir + vec3(0.0, 0.0, 1.0));
  float specTight = pow(max(dot(N, halfVec), 0.0), 48.0);
  float specSoft = pow(max(dot(N, halfVec), 0.0), 10.0) * smoothstep(0.18, 0.68, sp.y - sp.x * 0.35);
  col += vec3(1.0) * (specTight * 0.72 + specSoft * 0.22);

  float edgeSep = smoothstep(0.89, 0.986, r);
  col = mix(col, vec3(0.05, 0.07, 0.14) * 0.5 + rimCol * 0.52, edgeSep * 0.38);

  col = col / (1.0 + col * 0.14);
  gl_FragColor = vec4(clamp(col, 0.0, 1.0) * alpha, alpha);
}`;

interface GlCtx { gl: WebGLRenderingContext; prog: WebGLProgram; buf: WebGLBuffer; u: Record<string, WebGLUniformLocation | null>; }
export interface OrbCanvasController {
  update: (state: BallVisualState, skin: OrbSkinId, custom: boolean) => void;
  setThemePreset: (presetId: string | null | undefined) => void;
  setTelemetry: (latencyMs?: number | null, rateTokPerMin?: number, pulse?: number) => void;
  setPointer: (x: number, y: number, active: boolean) => void;
  setDragging: (dragging: boolean) => void;
  dispose: () => void;
}

function initWebGl(canvas: HTMLCanvasElement): GlCtx | null {
  const gl = canvas.getContext('webgl', { alpha: true, antialias: true, premultipliedAlpha: true, preserveDrawingBuffer: false, powerPreference: 'low-power' });
  if (!gl) return null;
  const mk = (t: number, s: string) => { const x = gl.createShader(t); if (!x) return null; gl.shaderSource(x, s); gl.compileShader(x); return gl.getShaderParameter(x, gl.COMPILE_STATUS) ? x : (gl.deleteShader(x), null); };
  const vs = mk(gl.VERTEX_SHADER, VS), fs = mk(gl.FRAGMENT_SHADER, FS), prog = vs && fs ? gl.createProgram() : null;
  if (!prog || !vs || !fs) return null;
  gl.attachShader(prog, vs); gl.attachShader(prog, fs); gl.linkProgram(prog); gl.deleteShader(vs); gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) { gl.deleteProgram(prog); return null; }
  const buf = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(prog, 'P'); gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  gl.useProgram(prog);
  const u = Object.fromEntries([...'FOKABCG'].map((k) => [k, gl.getUniformLocation(prog, k)]));
  return { gl, prog, buf, u };
}

export function createOrbCanvasController(
  canvas: HTMLCanvasElement,
  onPaletteCss?: (c1: string, c2: string, c3: string, spinSec: number, auraAlpha: number) => void,
): OrbCanvasController {
  const g = initWebGl(canvas);
  const c2 = g ? null : canvas.getContext('2d');
  if (!g && !c2) return { update: () => {}, setThemePreset: () => {}, setTelemetry: () => {}, setPointer: () => {}, setDragging: () => {}, dispose: () => {} };

  let state: BallVisualState = 'off', skin: OrbSkinId = 'prism', custom = false, hover = false, dragging = false;
  let themePreset: string | null = null;
  let px = 0, py = 0, cpx = 0, cpy = 0, ptr = 0, lat: number | null = null, rate = 0, burst = 0;
  let raf: number | null = null, last = 0, lastPulseAt = 0;
  let lastCss = 0, lastCssSig = '', flow = 2.4, cOut = 0, cSpd = 0.72, cAura = 0.3, cCoast = 1, idleLeft = 3.2;
  const cur: [[number, number, number], [number, number, number], [number, number, number]] = [[...P_T0[0]], [...P_T0[1]], [...P_T0[2]]];
  const reduced = Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches);
  const isActiveState = () => state === 'starting' || state === 'reconnecting' || state === 'approval' || state === 'working';

  const step = (dt: number, now: number, force = false): number => {
    if (burst > 0) burst = max(0, burst - dt * 0.34);
    const effState: BallVisualState = state === 'off' ? 'ready' : state;
    const tgt = computeOrbTelemetry(effState, lat, rate, burst, themePreset), k = reduced || force ? 1 : min(1, dt * 5.8);
    const pt = hover && !dragging ? 1 : 0, ot = clamp01(tgt.traffic);
    const tcs = [tgt.c1, tgt.c2, tgt.c3];
    let diff = 0;
    tcs.forEach((tc, i) => {
      for (let j = 0; j < 3; j += 1) {
        const d = tc[j] - cur[i][j];
        cur[i][j] += d * k;
        diff = max(diff, abs(tc[j] - cur[i][j]));
      }
    });
    cOut += (ot - cOut) * k; cSpd += (tgt.speed - cSpd) * k; cAura += (tgt.auraAlpha - cAura) * k;
    ptr += (pt - ptr) * (force ? 1 : min(1, dt * 8));
    cpx += (px - cpx) * (force ? 1 : min(1, dt * 10)); cpy += (py - cpy) * (force ? 1 : min(1, dt * 10));
    if (onPaletteCss && !dragging && (force || now - lastCss >= 420)) {
      lastCss = now;
      const c1 = rgbHex(cur[0]), c2h = rgbHex(cur[1]), c3 = rgbHex(cur[2]);
      const sig = `${c1}|${c2h}|${c3}|${round(cAura * 32)}`;
      if (sig !== lastCssSig) { lastCssSig = sig; onPaletteCss(c1, c2h, c3, tgt.spinSec, cAura); }
    }
    return diff;
  };

  const draw = () => {
    const sz = 256;
    if (canvas.width !== sz) canvas.width = canvas.height = sz;
    if (custom) { g ? (g.gl.clearColor(0, 0, 0, 0), g.gl.clear(g.gl.COLOR_BUFFER_BIT)) : c2?.clearRect(0, 0, sz, sz); return; }
    if (g) {
      const { gl, u } = g;
      gl.viewport(0, 0, sz, sz); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT);
      gl.uniform1f(u.F, flow); gl.uniform1f(u.O, cOut); gl.uniform1f(u.K, ptr);
      [...'ABC'].forEach((k, i) => gl.uniform3f(u[k], cur[i][0] / 255, cur[i][1] / 255, cur[i][2] / 255));
      gl.uniform2f(u.G, cpx, -cpy); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    } else if (c2) { c2.fillStyle = rgbHex(cur[0]); c2.fillRect(0, 0, sz, sz); }
  };

  const stop = () => { if (raf !== null) { cancelAnimationFrame(raf); raf = null; } };
  let lastDraw = 0;
  const tick = (now: number) => {
    raf = null;
    if (custom || document.hidden || dragging) return;
    const keepAlive = hover || rate > 0 || burst > 0.005 || isActiveState();
    if (!keepAlive && idleLeft <= 0 && now - lastDraw < 48) {
      raf = requestAnimationFrame(tick);
      return;
    }
    const dt = last ? min(0.068, max(0.004, (now - last) / 1000)) : 0.016;
    last = now;
    lastDraw = now;
    step(dt, now);
    if (keepAlive) idleLeft = max(idleLeft, 3.6);
    else if (idleLeft > 0) idleLeft = max(0, idleLeft - dt);
    const tgtCoast = keepAlive ? 1 : max(0.45, min(1, idleLeft / 2.8));
    cCoast += (tgtCoast * tgtCoast * (3 - 2 * tgtCoast) - cCoast) * min(1, dt * 6);
    flow += dt * cSpd * (hover ? 1.25 : 1) * cCoast;
    draw();
    if (!reduced) {
      raf = requestAnimationFrame(tick);
    }
  };
  const snap = () => { step(0.016, performance.now(), true); draw(); };
  const start = () => { if (custom || document.hidden || dragging) return stop(); if (reduced) return snap(); if (raf === null) { last = 0; raf = requestAnimationFrame(tick); } };
  const wake = (sec = 3.2) => { idleLeft = max(idleLeft, sec); if (!custom) reduced ? snap() : start(); };
  const onVis = () => (document.hidden ? stop() : (draw(), wake(1.2)));
  const EV_V = 'visibilitychange', EV_R = 'webglcontextrestored';
  document.addEventListener(EV_V, onVis); canvas.addEventListener(EV_R, draw);
  snap(); wake(2.8);

  return {
    update: (s, sk, c) => {
      if (s === state && sk === skin && c === custom) return;
      state = s; skin = sk; custom = c;
      if (custom) { stop(); draw(); } else if (reduced) { snap(); } else { wake(2.4); }
    },
    setThemePreset: (presetId) => {
      const next = presetId?.trim() || null;
      if (next === themePreset) return;
      themePreset = next;
      if (!custom) reduced ? snap() : wake(2.4);
    },
    setTelemetry: (l, rt, pl) => {
      let changed = false;
      if (l !== undefined && l !== lat) {
        if (lat === null || l === null || abs(l - lat) >= 80) changed = true;
        lat = l;
      }
      if (rt !== undefined && Number.isFinite(rt)) {
        const nextR = max(0, rt);
        if (abs(nextR - rate) >= 60 || (nextR === 0) !== (rate === 0)) changed = true;
        rate = nextR;
      }
      const now = performance.now();
      let pulsed = false;
      if (pl && pl > 0 && now - lastPulseAt >= 260) {
        burst = min(1, max(burst, pl));
        lastPulseAt = now;
        pulsed = true;
      }
      if ((changed || pulsed) && !custom) reduced ? snap() : wake(pulsed ? 3.8 : 2.6);
    },
    setPointer: (nx, ny, h) => {
      const clx = max(-1, min(1, nx)), cly = max(-1, min(1, ny));
      if (!h && !hover) return;
      if (h && hover && abs(clx - px) < 0.015 && abs(cly - py) < 0.015) return;
      px = clx; py = cly; hover = h;
      if (!custom && !reduced) wake(h ? 2.4 : 1.8);
    },
    setDragging: (d) => { dragging = d; d ? stop() : wake(1.4); },
    dispose: () => { stop(); document.removeEventListener(EV_V, onVis); canvas.removeEventListener(EV_R, draw); if (g) { g.gl.deleteBuffer(g.buf); g.gl.deleteProgram(g.prog); } },
  };
}
