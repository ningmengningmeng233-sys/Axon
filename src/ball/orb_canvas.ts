// Luminous WebGL1 orbs with live network-health palette & floating outer traffic-volume gauge ring
import type { BallVisualState } from './main.ts';

export type OrbSkinId = 'glass' | 'light' | 'bridge';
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

export function normalizeOrbSkin(raw: string | null | undefined): OrbSkinId {
  return raw === 'light' ? 'light' : raw === 'bridge' || raw === 'particles' ? 'bridge' : 'glass';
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
const P_FAST = p3(0x10b981, 0x0ea5e9, 0x99f6e4);
const P_MID = p3(0x2dd4bf, 0xd4a054, 0xfef3c7);
const P_SLOW = p3(0xd97742, 0xe15b64, 0xfed7aa);
const P_FLOW1 = p3(0x6366f1, 0x38bdf8, 0xe0e7ff);
const P_FLOW2 = p3(0x9333ea, 0xec4899, 0xfde68a);
const mixPal = (a: Pal3, b: Pal3, t: number): Pal3 => [mixRgb(a[0], b[0], t), mixRgb(a[1], b[1], t), mixRgb(a[2], b[2], t)];

export function computeOrbTelemetry(state: BallVisualState, latencyMs: number | null | undefined, rateTokPerMin = 0, burst = 0): OrbTelemetry {
  const netTier = classifyLatencyTier(latencyMs);
  const fix = (p: Pal3, speed: number, amp: number, fps: number, spinSec: number, auraAlpha: number, traffic: number): OrbTelemetry =>
    ({ c1: p[0], c2: p[1], c3: p[2], speed, amp, fps, spinSec, auraAlpha, netTier, traffic });
  if (state === 'off') return fix(P_OFF, 0.55, 0.85, 30, 10, 0.28, 0);
  if (state === 'starting') return fix(P_START, 1.9, 1.15, 50, 2.2, 0.42, 0.3);
  if (state === 'reconnecting') return fix(P_RECON, 1.6, 1.1, 45, 3, 0.42, 0.2);
  if (state === 'approval') return fix(P_ALERT, 2.2, 1.25, 50, 1.8, 0.5, 0.8);

  const ms = latencyMs != null && Number.isFinite(latencyMs) ? max(0, latencyMs) : 40;
  const base = ms <= 220 ? P_FAST : ms < 800 ? mixPal(P_FAST, P_MID, (ms - 220) / 580) : ms < 1500 ? mixPal(P_MID, P_SLOW, (ms - 800) / 700) : P_SLOW;
  const traffic = clamp01(log10(1 + (Number.isFinite(rateTokPerMin) ? max(0, rateTokPerMin) : 0) / 180) / 2.1 + clamp01(burst) * 0.55 + (state === 'working' ? 0.32 : 0));
  const pal = traffic <= 0.02 ? base : traffic <= 0.55 ? mixPal(base, P_FLOW1, traffic * 1.15) : mixPal(mixPal(base, P_FLOW1, 0.63), P_FLOW2, (traffic - 0.55) / 0.45);
  return fix(pal, 0.95 + traffic * 1.75, 0.95 + traffic * 0.8, traffic > 0.15 ? 55 : 36, +(6.8 - traffic * 5.2).toFixed(2), 0.34 + traffic * 0.26, traffic);
}

const VS = 'attribute vec2 P;varying vec2 U;void main(){U=P*.5+.5;gl_Position=vec4(P,0.,1.);}';
// 0: Luminous sapphire crystal; 1: Alabaster silk cloud; 2: Sculpted liquid aurora; outer r=0.935 floating traffic arc
const FS = 'precision highp float;\n#define S smoothstep\n#define V vec3\n#define X mix\n#define Z float\nvarying vec2 U;uniform Z F,O,K;uniform int M;uniform V A,B,C;uniform vec2 G;'
  + 'V h3(V p){p=fract(p*V(.1031,.11369,.13787));p+=dot(p,p.yxz+19.19);return -1.+2.*fract(V(p.x+p.y,p.x+p.z,p.y+p.z)*p.zyx);}'
  + 'Z sn(V p){V i=floor(p+(p.x+p.y+p.z)*.333333),d0=p-(i-(i.x+i.y+i.z)*.166667),e=step(V(0.),d0-d0.yzx),i1=e*(1.-e.zxy),i2=1.-e.zxy*(1.-e),d1=d0-(i1-.166667),d2=d0-(i2-.333333),d3=d0-.5;vec4 h=max(.6-vec4(dot(d0,d0),dot(d1,d1),dot(d2,d2),dot(d3,d3)),0.);return dot(vec4(31.316),h*h*h*h*vec4(dot(d0,h3(i)),dot(d1,h3(i+i1)),dot(d2,h3(i+i2)),dot(d3,h3(i+1.))));}'
  + 'Z fb(vec2 p,Z t){return .62*sn(V(p,t))+.28*sn(V(p*2.1+3.1,t*1.3))+.1*sn(V(p*4.1-2.4,t*1.6));}'
  + 'V tm(V x){return 1.-exp(-x*1.28);}'
  + 'void main(){vec2 p=(U-.5)*2.,sp0=p/.82;Z r=length(p),sr=length(sp0),sAl=1.-S(.955,1.,sr),bg=sqrt(max(1.-min(sr*sr,1.),0.));'
  + 'V col=V(0.),nm=normalize(V(sp0,bg)),L=normalize(V(-.36,.68,.64));Z nl=dot(nm,L),spc=pow(max(nl,0.),26.),rim=pow(1.-bg,2.8);'
  + 'if(sAl>.001){if(M==0){vec2 sp=sp0/(.54+bg*.54)+G*K*.14;Z t=F*.34,n1=sn(V(sp*1.4,t))*.5+.5,n2=sn(V(sp*2.2-vec2(n1,-n1)*.75,-t*.8+2.4))*.5+.5;'
  + 'V deep=X(A,B,n1)*(.38+.3*bg+.18*O)+V(.05,.09,.16),mist=X(A,C,S(.24,.86,n2))*(.36+.56*O)*(S(.18,.9,n1*n2*1.65)+.34*exp(-sr*sr*(2.8-1.2*O)));'
  + 'col=tm(deep+mist)+X(B,C,.6)*rim*.38+C*S(.1,.92,-sp0.y)*(1.-bg)*.38+V(1.)*S(.62,.97,nl)*.2+spc*.4;}'
  + 'else if(M==1){vec2 sp=sp0/(bg*.45+1.)*1.25+G*K*.15,qw=vec2(fb(sp,F*.14),fb(sp+vec2(4.2,1.9),-F*.12));'
  + 'Z f=fb(sp*1.15+qw*(.95+.48*O),F*.16)*.5+.5,f2=fb(sp*1.8-qw*.7+2.3,F*.22)*.5+.5;V base=V(.93,.95,.98);'
  + 'col=X(X(base,X(base,A,.52+.2*O),S(.26,.78,f)),X(base,B,.56+.2*O),S(.35,.84,f2)*.78);'
  + 'col=X(col,X(C,V(1.),.5),S(.62,.94,f*f2*1.65)*.46)*(.86+.2*bg)-V(.13,.16,.24)*rim*.42+V(1.)*S(.56,.97,nl)*.22+spc*.26;}'
  + 'else{vec2 sp=sp0/(.56+bg*.52)-G*K*.14;Z t=F*.48;V acc=V(0.);'
  + 'for(int i=0;i<3;i++){Z fi=Z(i),a=t*(.42+fi*.16)+fi*2.094,ca=cos(a),sa=sin(a);vec2 q=mat2(ca,-sa,sa,ca)*sp,oc=q-vec2(cos(t*.55+fi*1.9)*.34,sin(t*.48+fi*2.3)*.34);'
  + 'Z w=sin(q.x*(2.4+fi*.5)+t*(1.05+fi*.2)+sn(V(q*1.45,t*.38+fi*2.1))*(1.45+.7*O));'
  + 'acc+=(fi<.5?A:(fi<1.5?B:X(A,C,.52)))*(exp(-abs(q.y-w*.34)*(4.2-1.1*O))*.46+exp(-dot(oc,oc)*(3.4-1.*O))*.34);}'
  + 'col=tm(X(V(.07,.11,.22),X(A,B,.5)*.34,.55+.28*bg)+acc*(.72+.48*O))+X(B,C,.6)*rim*.46+C*S(.15,.92,-sp0.y)*(1.-bg)*.3+V(1.)*S(.66,.98,nl)*.18+spc*.38;}}'
  + 'Z rd=abs(r-.935),trk=1.-S(.026,.05,rd),cw=fract(atan(p.x,p.y)/6.2831853),av=S(.02,.1,O),sw=clamp(O,0.,1.);'
  + 'Z am=sw>.97?1.:S(0.,.022,cw)*(1.-S(sw-.022,sw+.01,cw)),td=abs(cw-sw),tip=exp(-min(td,1.-td)*26.)*exp(-rd*rd*520.)*S(.99,.9,sw);'
  + 'V rc=X(A,B,cw),rRGB=X(X(V(.4,.48,.6),rc,.4),X(X(rc,V(1.),.16),V(1.),tip*.78),clamp(am+tip,0.,1.));'
  + 'Z rA=clamp(max(trk*(am*.98+.26),tip*.95)*av,0.,1.);gl_FragColor=vec4(clamp(col*sAl+rRGB*rA*(1.-sAl),0.,1.),max(sAl,rA));}';

export interface OrbCanvasController {
  update: (state: BallVisualState, skin: OrbSkinId, customSkinActive: boolean) => void;
  setTelemetry: (latencyMs: number | null | undefined, rateTokPerMin?: number, burstPulse?: number) => void;
  setPointer: (nx: number, ny: number, hovering: boolean) => void;
  setDragging: (dragging: boolean) => void;
  dispose: () => void;
}

function initWebGl(canvas: HTMLCanvasElement) {
  const gl = canvas.getContext('webgl', { alpha: true, antialias: true, depth: false, stencil: false, premultipliedAlpha: true, preserveDrawingBuffer: false });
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
  const u = Object.fromEntries([...'FOKMABCG'].map((k) => [k, gl.getUniformLocation(prog, k)]));
  return { gl, prog, buf, u };
}

export function createOrbCanvasController(
  canvas: HTMLCanvasElement,
  onPaletteCss?: (c1: string, c2: string, c3: string, spinSec: number, auraAlpha: number) => void,
): OrbCanvasController {
  const g = initWebGl(canvas);
  const c2 = g ? null : canvas.getContext('2d');
  if (!g && !c2) return { update: () => {}, setTelemetry: () => {}, setPointer: () => {}, setDragging: () => {}, dispose: () => {} };

  let state: BallVisualState = 'off', skin: OrbSkinId = 'glass', custom = false, hover = false, dragging = false;
  let px = 0, py = 0, ptr = 0, lat: number | null = null, rate = 0, burst = 0;
  let raf: number | null = null, last = 0, lastCss = 0, flow = 0, cOut = 0, cSpd = 0.6, cAura = 0.3;
  const cur: [[number, number, number], [number, number, number], [number, number, number]] = [[...P_OFF[0]], [...P_OFF[1]], [...P_OFF[2]]];
  const reduced = Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches);

  const step = (dt: number, now: number, force = false) => {
    if (burst > 0) burst = max(0, burst - dt * 0.36);
    const tgt = computeOrbTelemetry(state, lat, rate, burst), k = reduced || force ? 1 : min(1, dt * 5.2);
    const pt = hover && !dragging ? 1 : 0, ot = clamp01(tgt.traffic);
    let diff = abs(ot - cOut) * 100 + abs(pt - ptr) * 100;
    const tcs = [tgt.c1, tgt.c2, tgt.c3];
    tcs.forEach((tc, i) => { for (let j = 0; j < 3; j += 1) { const d = tc[j] - cur[i][j]; diff += abs(d); cur[i][j] += d * k; } });
    cOut += (ot - cOut) * k; cSpd += (tgt.speed - cSpd) * k; cAura += (tgt.auraAlpha - cAura) * k; ptr += (pt - ptr) * min(1, dt * 6);
    const ok = diff < 0.8;
    if (ok) { tcs.forEach((tc, i) => cur[i].splice(0, 3, tc[0], tc[1], tc[2])); cOut = ot; ptr = pt; }
    if (onPaletteCss && !dragging && (force || ok || now - lastCss >= 160)) { lastCss = now; onPaletteCss(rgbHex(cur[0]), rgbHex(cur[1]), rgbHex(cur[2]), tgt.spinSec, cAura); }
    return ok;
  };

  const draw = () => {
    const dpr = min(max(devicePixelRatio || 1, 1.5), 2), sz = round(54 * dpr);
    if (canvas.width !== sz) canvas.width = canvas.height = sz;
    if (custom) { g ? (g.gl.clearColor(0, 0, 0, 0), g.gl.clear(g.gl.COLOR_BUFFER_BIT)) : c2?.clearRect(0, 0, sz, sz); return; }
    if (g) {
      const { gl, u } = g;
      gl.viewport(0, 0, sz, sz); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT);
      gl.uniform1f(u.F, flow); gl.uniform1f(u.O, cOut); gl.uniform1f(u.K, ptr);
      gl.uniform1i(u.M, skin === 'light' ? 1 : skin === 'bridge' ? 2 : 0);
      [...'ABC'].forEach((k, i) => gl.uniform3f(u[k], cur[i][0] / 255, cur[i][1] / 255, cur[i][2] / 255));
      gl.uniform2f(u.G, px, -py); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    } else if (c2) { c2.fillStyle = rgbHex(cur[0]); c2.fillRect(0, 0, sz, sz); }
  };

  const active = () => !dragging && (hover || rate > 0 || burst > 0.005 || (state !== 'off' && state !== 'ready'));
  const stop = () => { if (raf !== null) { cancelAnimationFrame(raf); raf = null; } };
  const tick = (now: number) => {
    raf = null;
    if (custom || document.hidden || dragging) return;
    const tgt = computeOrbTelemetry(state, lat, rate, burst), fps = hover ? max(tgt.fps, 48) : tgt.fps;
    let ok = false;
    if (!last || now - last >= 1000 / fps) {
      const dt = last ? min(0.1, (now - last) / 1000) : 0.016;
      ok = step(dt, now); flow += dt * cSpd * (hover ? 1.2 : 1); last = now; draw();
    }
    if (!reduced && (active() || !ok)) raf = requestAnimationFrame(tick);
  };
  const snap = () => { step(0.016, performance.now(), true); draw(); };
  const start = () => { if (custom || document.hidden || dragging) return stop(); if (reduced) return snap(); if (raf === null) { last = 0; raf = requestAnimationFrame(tick); } };
  const onVis = () => (document.hidden ? stop() : (draw(), start()));
  const EV_V = 'visibilitychange', EV_R = 'webglcontextrestored';
  document.addEventListener(EV_V, onVis); canvas.addEventListener(EV_R, draw);
  snap(); start();

  return {
    update: (s, sk, c) => { state = s; skin = sk; custom = c; if (custom) { stop(); draw(); } else { step(0.016, performance.now(), reduced); draw(); start(); } },
    setTelemetry: (l, rt, pl) => { if (l !== undefined) lat = l; if (rt !== undefined && Number.isFinite(rt)) rate = max(0, rt); if (pl !== undefined && pl < 0) burst = 0; else if (pl && pl > 0) burst = min(1, max(burst, pl)); if (!custom) reduced ? snap() : start(); },
    setPointer: (nx, ny, h) => { px = max(-1, min(1, nx)); py = max(-1, min(1, ny)); hover = h; if (!custom && !reduced) start(); },
    setDragging: (d) => { dragging = d; d ? stop() : start(); },
    dispose: () => { stop(); document.removeEventListener(EV_V, onVis); canvas.removeEventListener(EV_R, draw); if (g) { g.gl.deleteBuffer(g.buf); g.gl.deleteProgram(g.prog); } },
  };
}
