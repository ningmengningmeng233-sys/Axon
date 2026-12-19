// 2x DPR-aware supersampled 7-skin WebGL1 optical crystal orb engine (OKLab palette mixing + Glisse 45-deg specular rim).
// Flagship M=6 (prism): exact smoked obsidian project-icon chevron & luminous emerald diamond.
// M=0..5: six MIT-licensed open-source procedural crystal skins (bridge/plasma/galaxy/glass/caustic/light).
import type { BallVisualState } from './main.ts';

export type OrbSkinId = 'prism' | 'bridge' | 'plasma' | 'galaxy' | 'glass' | 'caustic' | 'light';
export const ORB_SKINS: ReadonlyArray<readonly [OrbSkinId, string, string]> = [
  ['prism', '黑曜光棱', '项目图标款'],
  ['bridge', '彗星极光环', 'react-bits'],
  ['plasma', '特斯拉离子球', 'SHDR-13'],
  ['galaxy', '球内微缩星河', 'SHDR-32'],
  ['glass', '琉璃液珠球', 'AI-Orb'],
  ['caustic', '水波光学焦散', 'SHDR-16'],
  ['light', '量子钛金虹彩', 'SHDR-11'],
];
const SKIN_INDEX: Record<OrbSkinId, number> = { bridge: 0, plasma: 1, galaxy: 2, glass: 3, caustic: 4, light: 5, prism: 6 };
export type Rgb = readonly [number, number, number];

export interface OrbTelemetry {
  c1: Rgb;
  c2: Rgb;
  c3: Rgb;
  speed: number;
  amp: number;
  traffic: number;
}

export type OrbMeterMode = 'budget' | 'avg7d' | 'baseline';
export type OrbMeterTier = 'calm' | 'active' | 'warm' | 'hot';
export type OrbSizeTier = 'sm' | 'md' | 'lg';

export const ORB_USAGE_TIERS: ReadonlyArray<{
  id: OrbMeterTier;
  label: string;
  range: string;
  demoRatio: number;
  dotColor: string;
}> = [
  { id: 'calm', label: '平稳', range: '<60%', demoRatio: 0.25, dotColor: '#10b981' },
  { id: 'active', label: '活跃', range: '60-90%', demoRatio: 0.72, dotColor: '#6366f1' },
  { id: 'warm', label: '偏高', range: '90-130%', demoRatio: 1.08, dotColor: '#f59e0b' },
  { id: 'hot', label: '爆表', range: '>130%', demoRatio: 1.55, dotColor: '#f43f5e' },
];

export function normalizeOrbSize(raw: string | null | undefined): OrbSizeTier {
  if (raw === 'sm' || raw === 'lg') return raw;
  return 'md';
}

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
  percent: number;
  tier: OrbMeterTier;
  mainText: string;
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
  const tier: OrbMeterTier = mode === 'budget'
    ? (safeRatio >= 1.0 ? 'hot' : safeRatio >= 0.85 ? 'warm' : safeRatio >= 0.6 ? 'active' : 'calm')
    : (safeRatio >= 1.3 ? 'hot' : safeRatio >= 0.9 ? 'warm' : safeRatio >= 0.6 ? 'active' : 'calm');
  const mainText = formatOrbCompactTokens(tok);

  return { mode, scaleLabel, ratio: safeRatio, percent, tier, mainText };
}

export function normalizeOrbSkin(raw: string | null | undefined): OrbSkinId {
  if (raw === 'prism') return 'prism';
  if (raw === 'bridge' || raw === 'particles') return 'bridge';
  if (raw === 'plasma' || raw === 'galaxy' || raw === 'glass' || raw === 'caustic' || raw === 'light') return raw;
  return 'prism';
}

const { max, min, round, log10, abs, cbrt } = Math;
const clamp01 = (v: number) => max(0, min(1, v));
const u = (h: number): Rgb => [(h >> 16) & 255, (h >> 8) & 255, h & 255];
const p3 = (a: number, b: number, c: number): Pal3 => [u(a), u(b), u(c)];
const rgbHex = (c: Rgb) => `#${c.map((n) => round(max(0, min(255, n))).toString(16).padStart(2, '0')).join('')}`;

const srgbToLin = (v: number): number => {
  const c = clamp01(v / 255);
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
};

const linToSrgb = (c: number): number => {
  const cl = clamp01(c);
  const s = cl <= 0.0031308 ? 12.92 * cl : 1.055 * (cl ** (1 / 2.4)) - 0.055;
  return clamp01(s) * 255;
};

const srgbToOklab = (rgb: Rgb): readonly [number, number, number] => {
  const r = srgbToLin(rgb[0]);
  const g = srgbToLin(rgb[1]);
  const b = srgbToLin(rgb[2]);
  const l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [
    0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
  ];
};

const oklabToSrgb = (lab: readonly [number, number, number]): [number, number, number] => {
  const [L, a, b] = lab;
  const l_ = L + 0.3963377774 * a + 0.2158037573 * b;
  const m_ = L - 0.1055613458 * a - 0.0638541728 * b;
  const s_ = L - 0.0894841775 * a - 1.2914855480 * b;
  const l = l_ * l_ * l_;
  const m = m_ * m_ * m_;
  const s = s_ * s_ * s_;
  return [
    linToSrgb(+4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
    linToSrgb(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
    linToSrgb(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
  ];
};

// Perceptually uniform OKLab interpolation prevents desaturated grey-brown mud zones.
export const mixOklab = (a: Rgb, b: Rgb, t: number): [number, number, number] => {
  const k = clamp01(t);
  if (k <= 0) return [a[0], a[1], a[2]];
  if (k >= 1) return [b[0], b[1], b[2]];
  const la = srgbToOklab(a);
  const lb = srgbToOklab(b);
  return oklabToSrgb([
    la[0] + (lb[0] - la[0]) * k,
    la[1] + (lb[1] - la[1]) * k,
    la[2] + (lb[2] - la[2]) * k,
  ]);
};

type Pal3 = readonly [Rgb, Rgb, Rgb];
const P_OFF = p3(0x7c8ea8, 0x6366f1, 0xcbd5e1);
const P_START = p3(0xf6bd60, 0x38bdf8, 0xfef3c7);
const P_RECON = p3(0xf59e0b, 0xfbbf24, 0xfef08a);
const P_ALERT = p3(0xe11d48, 0xfb7185, 0xfecdd3);
const P_T0 = p3(0x10b981, 0x38bdf8, 0xa5f3fc);
const P_T1 = p3(0x22d3ee, 0x3b82f6, 0xbae6fd);
const P_T2 = p3(0x6366f1, 0xa855f7, 0xe9d5ff);
const P_T3 = p3(0xffa928, 0xff7e47, 0xfff3b0);
const P_T4 = p3(0xf97316, 0xf43f5e, 0xfecdd3);
const mixPal = (a: Pal3, b: Pal3, t: number): Pal3 => [mixOklab(a[0], b[0], t), mixOklab(a[1], b[1], t), mixOklab(a[2], b[2], t)];
const P_U_CALM = p3(0x10b981, 0x38bdf8, 0xa5f3fc);
const P_U_ACTIVE = p3(0x3b82f6, 0x8b5cf6, 0xe0e7ff);
const P_U_WARM = p3(0xffa928, 0xff7e47, 0xfff3b0);
const P_U_HOT = p3(0xf43f5e, 0xfb7185, 0xfecdd3);

export function computeUsageColorPalette(ratio: number): { c1: Rgb; c2: Rgb; c3: Rgb; energy: number; speed: number } {
  const r = Number.isFinite(ratio) ? max(0, ratio) : 0;
  if (r <= 0.55) {
    const t = clamp01(r / 0.55);
    const pal = mixPal(P_U_CALM, P_U_ACTIVE, t * 0.28);
    return { c1: pal[0], c2: pal[1], c3: pal[2], energy: 0.14 + t * 0.22, speed: 0.85 + t * 0.45 };
  }
  if (r <= 0.92) {
    const t = clamp01((r - 0.55) / 0.37);
    const pal = mixPal(P_U_ACTIVE, P_U_WARM, t * 0.22);
    return { c1: pal[0], c2: pal[1], c3: pal[2], energy: 0.46 + t * 0.20, speed: 1.35 + t * 0.45 };
  }
  if (r <= 1.30) {
    const t = clamp01((r - 0.92) / 0.38);
    const pal = mixPal(P_U_WARM, P_U_HOT, t * 0.28);
    return { c1: pal[0], c2: pal[1], c3: pal[2], energy: 0.72 + t * 0.18, speed: 1.85 + t * 0.55 };
  }
  const t = clamp01((r - 1.30) / 0.60);
  const pal = mixPal(P_U_HOT, p3(0xe11d48, 0xf43f5e, 0xffe4e6), t * 0.55);
  return { c1: pal[0], c2: pal[1], c3: pal[2], energy: 0.92 + t * 0.08, speed: 2.45 + t * 0.65 };
}

type ThemeOrbSpec = { off: Pal3; tiers: readonly [Pal3, Pal3, Pal3, Pal3, Pal3] };
const DEFAULT_SPEC: ThemeOrbSpec = { off: P_OFF, tiers: [P_T0, P_T1, P_T2, P_T3, P_T4] };
const THEME_ORB_SPECS: Readonly<Record<string, ThemeOrbSpec>> = {
  'warm-carbon': {
    off: p3(0x9a8678, 0xd98a6c, 0xf2e4d8),
    tiers: [
      p3(0xe8835c, 0xf6bd60, 0xfef3c7),
      p3(0xef8f5e, 0xffa928, 0xfef08a),
      p3(0xf27d42, 0xfb923c, 0xfed7aa),
      p3(0xf97316, 0xff9f43, 0xfff3b0),
      p3(0xe11d48, 0xfb7185, 0xfecdd3),
    ],
  },
  'obsidian-prism': {
    off: p3(0x6e7d99, 0x669df6, 0xdbeafe),
    tiers: [
      p3(0x669df6, 0x9b72cb, 0xdbeafe),
      p3(0x4f8df7, 0x8b5cf6, 0xe0e7ff),
      p3(0x7c6df2, 0xa855f7, 0xf3e8ff),
      p3(0xffa928, 0xff7e47, 0xfff3b0),
      p3(0xf97316, 0xf43f5e, 0xfecdd3),
    ],
  },
  'daylight-crystal': {
    off: p3(0x64748b, 0x3b82f6, 0xe2e8f0),
    tiers: [
      p3(0x2563eb, 0x38bdf8, 0xe0f2fe),
      p3(0x0284c7, 0x06b6d4, 0xcffafe),
      p3(0x4f46e5, 0x7c3aed, 0xede9fe),
      p3(0xffa928, 0xfb923c, 0xfef3c7),
      p3(0xe11d48, 0xf43f5e, 0xffe4e6),
    ],
  },
  'smoked-glass': {
    off: p3(0x7c8ea8, 0x73bdf5, 0xe2eef8),
    tiers: [
      p3(0x6ee7b7, 0x73bdf5, 0xeef5fb),
      p3(0x34d399, 0x38bdf8, 0xbae6fd),
      p3(0x6366f1, 0x818cf8, 0xe0e7ff),
      p3(0xffa928, 0xff7e47, 0xfff3b0),
      p3(0xf97316, 0xf43f5e, 0xfecdd3),
    ],
  },
};

export function computeOrbTelemetry(state: BallVisualState, _latencyMs: number | null | undefined, rateTokPerMin = 0, burst = 0, themePreset?: string | null): OrbTelemetry {
  const spec = (themePreset && THEME_ORB_SPECS[themePreset.trim()]) || DEFAULT_SPEC;
  const fix = (p: Pal3, speed: number, amp: number, traffic: number): OrbTelemetry =>
    ({ c1: p[0], c2: p[1], c3: p[2], speed, amp, traffic });
  const safeRate = Number.isFinite(rateTokPerMin) ? max(0, rateTokPerMin) : 0;
  if (state === 'off' && safeRate <= 0 && burst <= 0.005) {
    return fix(spec.off, 0.55, 0.85, 0);
  }
  if (state === 'starting') return fix(P_START, 1.9, 1.15, 0.3);
  if (state === 'reconnecting') return fix(P_RECON, 1.6, 1.1, 0.2);
  if (state === 'approval') return fix(P_ALERT, 2.2, 1.25, 0.8);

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
    traffic,
  );
}

const VS = 'attribute vec2 P;varying vec2 U;void main(){U=P*.5+.5;gl_Position=vec4(P,0.,1.);}';
const FS = 'precision highp float;\n#define S smoothstep\n#define V vec3\n#define X mix\n#define Z float\nvarying vec2 U;uniform Z F,O,K;uniform int M;uniform V A,B,C;uniform vec2 G;'
  + 'Z h2(vec2 p){return fract(sin(dot(p,vec2(127.1,311.7)))*43758.5453);}'
  + 'Z n2(vec2 p){vec2 i=floor(p),f=fract(p);f*=f*(3.-2.*f);return X(X(h2(i),h2(i+vec2(1.,0.)),f.x),X(h2(i+vec2(0.,1.)),h2(i+vec2(1.,1.)),f.x),f.y);}'
  + 'Z fb2(vec2 p){Z v=0.,a=.5;for(int i=0;i<4;i++){v+=a*n2(p);p=p*2.03+vec2(11.7,7.3);a*=.5;}return v;}'
  + 'V h3(V p){p=fract(p*V(.1031,.11369,.13787));p+=dot(p,p.yxz+19.19);return -1.+2.*fract(V(p.x+p.y,p.x+p.z,p.y+p.z)*p.zyx);}'
  + 'Z sn3(V p){V i=floor(p+(p.x+p.y+p.z)*.333333),d0=p-(i-(i.x+i.y+i.z)*.166667),e=step(V(0.),d0-d0.yzx),i1=e*(1.-e.zxy),i2=1.-e.zxy*(1.-e),d1=d0-(i1-.166667),d2=d0-(i2-.333333),d3=d0-.5;vec4 h=max(.6-vec4(dot(d0,d0),dot(d1,d1),dot(d2,d2),dot(d3,d3)),0.);return dot(vec4(31.316),h*h*h*h*vec4(dot(d0,h3(i)),dot(d1,h3(i+i1)),dot(d2,h3(i+i2)),dot(d3,h3(i+1.))));}'
  + 'V t3(V x){x=clamp(x,-9.,9.);V e=exp(2.*x);return (e-1.)/(e+1.);}'
  + 'mat2 r2(Z a){Z c=cos(a),s=sin(a);return mat2(c,-s,s,c);}'
  + 'Z gD,gC,gF,cW;'
  + 'Z gal(V p,Z t,out Z arm,out Z rh){rh=length(p.xz);Z h=p.y,ph=rh>1e-4?atan(p.z,p.x):0.,lr=log(max(rh,.02));V q=p*9.;Z f=1.;for(int k=0;k<4;k++){q+=cos(q.yzx*f+t)/f;f*=1.9;}Z n=(sin(q.x)+sin(q.y)+sin(q.z))/6.+.5;arm=pow(.5+.5*cos(ph*2.-3.4*lr+(n-.5)*3.),2.2);return (exp(-rh*gF)*exp(-abs(h)/(.04*(.12+rh)))*(.08+1.6*arm)*(.25+.75*S(.35,1.,n))+exp(-dot(p,p)*40.)*gC)*gD;}'
  + 'Z stf(vec2 p,Z d,Z tw){vec2 id=floor(p),f=fract(p);Z a=0.;for(int j=-1;j<=1;j++)for(int i=-1;i<=1;i++){vec2 o=vec2(Z(i),Z(j)),c=id+o;Z h=h2(c);if(h>d)continue;Z dd=length(f-o-vec2(h2(c+1.3),h2(c+2.7))),s=.14*(.5+1.2*h2(c+8.9)*h2(c+8.9));a+=(.55+.45*sin(tw*(1.5+5.*h2(c+5.1))+h*40.))*exp(-dd*dd/(s*s))*(.4+.6*h/max(d,.001));}return a;}'
  + 'Z cNet(vec2 p,Z t){p+=cW*sin(p.yx*1.31+vec2(t*.9,-t*.7));p+=cW*.6*sin(p.yx*2.17+vec2(-t*1.3,t*1.1));p+=cW*.35*sin(p.yx*3.73+vec2(t*1.9,t*1.6));vec2 l=pow(1.-abs(sin(p)),vec2(2.4));return (l.x+l.y+2.*l.x*l.y)*.25;}'
  + 'Z cTri(V sp,Z t){V w=sp*sp;w*=w;w/=(w.x+w.y+w.z);return w.x*cNet(sp.yz*8.2,t)+w.y*cNet(sp.zx*8.2,t)+w.z*cNet(sp.xy*8.2,t);}'
  + 'Z sdBladeL(vec2 q){Z dOut=dot(q-vec2(0.,.49),vec2(-.8539,.5204));Z dIn=dot(q-vec2(0.,.125),vec2(.8575,-.5145));return max(max(dOut,dIn),max(-.30-q.y,q.x));}'
  + 'V liftVivid(V c){Z l=dot(c,V(.299,.587,.114));return clamp(X(V(l),c,1.24),0.,1.);}'
  + 'void main(){vec2 p=(U-.5)*2.,sp0=p/.94;Z sr=length(sp0),sAl=1.-S(.955,.992,sr),bg=sqrt(max(1.-min(sr*sr,1.),0.));V col=V(0.);Z oa=sAl;'
  + 'if(sAl>.001){'
  + 'if(M==0){vec2 q=sp0*1.04+G*K*.05;Z len=length(q);vec2 dir=len>1e-4?q/len:vec2(1.,0.);Z ang=atan(dir.y,dir.x),n0=sn3(V(q*.65,F*.45))*.5+.5,r0=X(.74,.82,n0),d0=abs(len-r0);'
  + 'Z v0=1./(1.+d0*10./(1.+.45*O))*S(r0*1.08,r0,len)*S(r0*.76,r0*.95,len),bd=S(.56,.78,len),cl=cos(ang+F*1.2)*.5+.5,orb=-F*.95;'
  + 'vec2 hd=vec2(cos(orb),sin(orb));Z lag=atan(hd.x*dir.y-hd.y*dir.x,dot(dir,hd)),tr=S(0.,.35,lag)*exp(-max(lag,0.)*2.4),d=distance(q,hd*r0);'
  + 'Z v1=(1.6/(1.+d*d*5.)+tr*.7)*(1.+.4*O)/(1.+d0*50.),v2=S(1.02,X(.6,1.,n0*.5),len),ht=pow(clamp(v0*v2*bd/.82,0.,1.),3.),bl=1./(1.+max(len-r0,0.)*max(len-r0,0.)*140.)*S(.35,0.,len-r0)*step(r0,len);'
  + 'V cb=liftVivid(X(A,B,cl)),rc=V(.045,.07,.14)+cb*v0*1.12;rc=(rc+cb*v1*.55+V(v1*.45))*v2*bd*(1.12+.28*O)+X(cb,V(1.),.42)*ht*.44+cb*bl*.2;'
  + 'Z cm=1.-S(r0-.02,r0+.03,len);V core=V(.045,.068,.135)*(.72+.35*bg)+cb*.14*bg;col=clamp(core*cm*.88+rc,0.,1.);oa=clamp(max(max(col.r,max(col.g,col.b))*1.25,cm*.90),0.,1.)*sAl;}'
  + 'else if(M==1){Z t=F*.72,spn=F*.16,sh=4.*(1.-.25*O),wr=.9*(1.+.55*O),cg=1.6*(1.+.8*O),ek=11.*(1.-.28*O),rad=2.6,fls=6.+1.8*O;'
  + 'V ro=V(0.,0.,7.),rd=normalize(V(sp0*.90,-2.25));Z prj=dot(-ro,rd),b2=dot(ro,ro)-prj*prj,hf=sqrt(max(rad*rad-b2,0.)),zN=prj-hf,sl=2.*hf/32.;zN+=(h2(gl_FragCoord.xy)-.5)*sl;'
  + 'V ac=V(0.),ci=liftVivid(X(C,A,.52)),ca=liftVivid(X(B,A,.3));Z T=1.;for(int i=0;i<32;i++){V q0=ro+rd*(zN+(Z(i)+.5)*sl);q0.xz=r2(spn)*q0.xz;q0.yz=r2(.4+G.y*K*.25)*q0.yz;Z rl=length(q0),rr=rl/rad;V dr=q0/max(rl,1e-4),q=dr*fls;'
  + 'q+=wr*S(0.,rad*.35,rl)*V(sin(rl*1.6-t*1.2+q.y*1.8),sin(rl*1.33+t+q.z*1.8),sin(rl*1.9-t*.7+q.x*1.8));'
  + 'Z f1=sin(q.x+t*.7)+sin(q.y*1.31-t*.5)+sin(q.z*1.13+t*.9),f2=sin(q.y*1.21+t*.6+1.7)+sin(q.z*1.43-t*.8+3.1)+sin(q.x*.87+t*.4+5.),g=1./((f1*f1+f2*f2)*sh+.06);'
  + 'g*=1.+(1.8+.6*O)*S(.55,.95,rr);V w=min((X(ci,ca,S(.1,.75,rr))+V(.009)*g)*g+ci*(cg/(rl*rl*8.+.05))+V(.02),V(40.))*sl;ac+=T*w;T*=exp(-dot(w,V(.299,.587,.114))*.012);if(T<.004)break;}'
  + 'col=t3(ac/max(ek,.01));Z lm=dot(col,V(.299,.587,.114));col=X(V(lm),col,1.3)+ca*.34*pow(1.-bg,2.4)+V(.035,.05,.10)*(1.-clamp(lm*2.,0.,1.))*.8;oa=sAl;}'
  + 'else if(M==2){Z wv=.5+.5*cos(F*1.1);gD=15.*(1.+.28*O);gC=6.*(1.+.65*O)*(1.+.22*wv);gF=1.7/(1.+.22*O*wv);'
  + 'V ro=V(0.,0.,7.),rd=normalize(V(sp0*.90,-2.25));Z tl=.86+.36*O+G.y*K*.22,ct=cos(tl),st=sin(tl),cs=cos(F*.22),sn=sin(F*.22),z=4.27,dt=5.46/28.;z+=dt*h2(gl_FragCoord.xy*.37);'
  + 'V ac=V(0.),T=V(1.),ab=V(.7,1.,1.5)*3.2,cc=X(C,V(1.,.96,.85),.55),ci=liftVivid(X(B,C,.25)),co=liftVivid(X(A,B,.35));'
  + 'for(int i=0;i<28;i++){V q=ro+rd*z;Z ev=1.-S(2.39,2.6,length(q));if(ev>.001){V g=V(q.x,q.y*ct-q.z*st,q.y*st+q.z*ct);g=V(g.x*cs-g.z*sn,g.y,g.x*sn+g.z*cs);Z arm=0.,rh=0.,d=gal(g/2.6,F*.36,arm,rh)*ev;ac+=T*d*X(X(ci,co,S(.12,.6,rh)),cc,exp(-rh*rh*24.))*(.6+.6*arm)*dt;T*=exp(-d*ab*dt);}z+=dt;if(T.g<.004)break;}'
  + 'V N=V(0.,ct,st);Z dn=dot(N,rd);if(abs(dn)>1e-4){Z th=-dot(N,ro)/dn;V q=ro+rd*th;if(th>0.&&dot(q,q)<6.08){V g=V(q.x,q.y*ct-q.z*st,q.y*st+q.z*ct)/2.6;vec2 gp=vec2(g.x*cs-g.z*sn,g.x*sn+g.z*cs);Z rh=length(gp),ph=rh>1e-4?atan(gp.y,gp.x):0.,aw=.5+.5*cos(ph*2.-3.4*log(max(rh,.02)));ac+=V(1.,.97,.9)*stf(gp*34.,.55*(.3+.7*aw),F*1.2)*1.5*exp(-rh*1.5)*(.25+.75*T.g);}}'
  + 'col=pow(clamp(t3(ac/.95),0.,1.),V(1.06));Z lm=dot(col,V(.299,.587,.114));col=X(V(lm),col,1.35)+V(.03,.045,.10)*.86+X(B,C,.5)*.42*pow(1.-bg,2.3);oa=sAl;}'
  + 'else if(M==3){vec2 q=sp0/(1.+.02*O)+G*K*.05;Z fl=F*.85,spr=.28+.15*O+.04*sin(fl*.3),ms=.16+.05*O,fd=0.;V ac=V(0.),nm=normalize(V(sp0,bg));'
  + 'for(int i=0;i<3;i++){Z fi=Z(i),ob=spr+.05*sin(fl*.37+fi*1.7);vec2 c=vec2(cos(fl*.52+fi*2.094),sin(fl*.44+fi*2.094))*ob;Z w=ms/(dot(q-c,q-c)+.032);fd+=w;ac+=w*liftVivid(fi<.5?A:(fi<1.5?B:C));}'
  + 'V lens=V(.06,.10,.19)+V(.08,.12,.22)*(1.-bg);V blob=ac/max(fd,1e-4);Z mask=S(.72,2.05,fd);col=lens*(1.-mask*.38)+blob*mask*.92+X(B,V(.62,.90,1.),.5)*S(.70,.98,sr)*S(1.,.86,sr)*.62+V(1.)*pow(max(dot(nm,normalize(V(-.42,.64,.64))),0.),44.)*.52;oa=sAl;}'
  + 'else if(M==4){V nm=V(sp0,bg);Z cr=cos(F*.16+G.x*K*.3),s2=sin(F*.16+G.x*K*.3),t=F*.72;V sp=V(nm.x*cr-nm.z*s2,nm.y,nm.x*s2+nm.z*cr);cW=.82+.32*O;'
  + 'V c=V(cTri(sp,t+.08),cTri(sp,t),cTri(sp,t-.08));Z cL=dot(c,V(.3333)),lm=clamp(dot(nm,normalize(V(-.45,.55,.7))),0.,1.);V dp=V(.045,.08,.16)+liftVivid(X(A,B,.35))*.12,sn=liftVivid(X(B,C,.65));'
  + 'col=t3(pow(max(dp*(.45+.55*lm)+(sn*cL+(c-cL)*(.7+.4*O))*(3.4+1.1*O)*(.55+.45*lm)+C*.62*pow(1.-bg,2.4),V(0.)),V(1.06)));oa=sAl;}'
  + 'else if(M==6){vec2 q=(sp0-G*K*.048)*(.96+.06*(1.-bg));V nm=normalize(V(sp0,bg));'
  + 'V base=X(V(.036,.044,.068),V(.11,.13,.18),clamp(.48+.50*nm.y,0.,1.));'
  + 'base+=liftVivid(X(A,B,.45))*pow(clamp(.52-.42*nm.y,0.,1.),1.9)*(.18+.34*O);'
  + 'Z dL=sdBladeL(q),dR=sdBladeL(vec2(-q.x,q.y));'
  + 'Z wl=1.-S(-.009,.011,dL),wr=1.-S(-.009,.011,dR),wm=clamp(max(wl,wr),0.,1.);'
  + 'Z fy=clamp((q.y+.30)/.79,0.,1.);'
  + 'V colL=V(.96,.98,1.)*(.91+.09*fy),colR=V(.66,.72,.82)*(.88+.12*fy);'
  + 'V wingCol=wl>=wr?colL:colR;'
  + 'Z wingHalo=exp(-max(min(dL,dR),0.)*14.)*.24;'
  + 'base+=X(A,B,.4)*wingHalo*(.35+.65*O);'
  + 'base=X(base,wingCol,wm*.98);'
  + 'Z dDia=(abs(q.x)/.176+abs(q.y+.280)/.196-1.)*.13;'
  + 'Z dm=1.-S(-.009,.011,dDia);'
  + 'Z pulse=.5+.5*sin(F*1.55);'
  + 'V gemCore=liftVivid(X(A,B,.36)),gemHi=X(C,V(1.),.42),gemDeep=gemCore*.72;'
  + 'V diaShade=X(gemDeep,gemHi,clamp(.52+.38*(q.y+.280)/.196-.24*q.x/.176,0.,1.));'
  + 'base+=X(gemCore,B,.45)*exp(-max(dDia,0.)*8.2)*(.38+.18*pulse+.44*O);'
  + 'base=X(base,diaShade,dm*.99);'
  + 'vec2 ld=normalize(X(vec2(cos(F*.56+.8),sin(F*.56+.8)),normalize(G+vec2(1e-4)),K*.85));'
  + 'Z da=atan(sp0.y*ld.x-sp0.x*ld.y,dot(sp0,ld));Z arc=exp(-da*da*1.75);'
  + 'V rimBase=X(A,B,.45),rimSweep=X(C,V(1.),.38);'
  + 'Z fres=pow(clamp(1.-bg,0.,1.),2.65),rimBand=S(.56,.99,sr);'
  + 'base+=rimBase*fres*rimBand*(.56+.46*O)+rimSweep*fres*rimBand*arc*(.55+.62*O);'
  + 'col=clamp(base,0.,1.);oa=sAl;}'
  + 'else{Z at=F*.72,ct=cos(at*.5+G.x*K*.3),st=sin(at*.5+G.x*K*.3),tl=sin(at*.21+1.7)*.35,cx=cos(tl),sx=sin(tl),ft=F*.32,ps=.55*(.85+.42*O),rp=.5*(.7+.8*O),rdc=1.2*(1.25-.48*O);'
  + 'V sp=V(sp0,bg)*ps,pos=V(sp.x*ct-sp.z*st,sp.y,sp.x*st+sp.z*ct);pos=V(pos.x,pos.y*cx-pos.z*sx,pos.y*sx+pos.z*cx);'
  + 'pos+=(V(fb2(pos.yz*.35+vec2(ft*.7,-ft*.4)),fb2(pos.zx*.35+vec2(-ft*.55,ft*.62)+3.7),fb2(pos.xy*.35+vec2(ft*.5,ft*.85)+7.1))-.5)*(.55*(.7+.6*O));'
  + 'Z rl=length(pos)+.001,th=acos(clamp(pos.y/rl,-1.,1.)),ph=atan(pos.z,pos.x),rh=max(2.*rl/2.5,1e-4),psi=pow(rh,rp)*exp(-rh/rdc)*pow(max(sin(th),0.),3.)*cos(ph+at*.2);'
  + 'Z pr=clamp(pow(max(psi*psi*(.85+.15*sin(ph*4.+th*2.5-at*2.))*(.65+.7*fb2(pos.xy*1.6+vec2(ft*.4,-ft*.3))),0.),.4*(1.3-.52*O))*3.2*(.75+.65*O),0.,1.);'
  + 'Z fr=pow(1.-bg,1.5),co=ph*2.+th*1.5+at*.3+pr*3.,cs=.22*(.65+.95*O);V rb=V(sin(co)*.5+.5,sin(co+cs)*.5+.5,sin(co+cs*2.)*.5+.5);rb=normalize(rb+.01)*length(rb);'
  + 'Z bf=co*3.+fr*2.4;V cb=V(sin(bf)*.5+.5,sin(bf+2.094)*.5+.5,sin(bf+4.189)*.5+.5),gc=liftVivid(X(pow(X(rb,cb,.18),V(.78)),liftVivid(X(A,B,.5)),.24+.22*O));'
  + 'V pearlBase=V(.11,.15,.25)+liftVivid(X(A,C,.5))*.18;V mc=X(pearlBase,X(V(.88,.93,.99),gc,.62),S(0.,1.,pr*.72+fr*.28));'
  + 'col=X(mc,gc,clamp(pow((.24+fr*.55+pr*.8)*(.92+.45*O),.72),0.,1.))+X(V(1.),gc,.45)*pow(max(dot(V(sp0,bg),normalize(V(-.5,.7,1.8))),0.),32.)*.42+A*fr*.20;oa=sAl;}'
  + 'V gNm=normalize(V(sp0,bg));'
  + 'Z gFres=pow(clamp(1.-bg,0.,1.),2.6);'
  + 'vec2 gDir=normalize(sp0+vec2(1e-4));'
  + 'Z gArc=pow(max(dot(gDir,vec2(-0.7071,0.7071)),0.),2.1);'
  + 'Z gBounce=pow(max(dot(gDir,vec2(0.7071,-0.7071)),0.),2.8)*.32;'
  + 'Z gEdge=S(.82,.965,sr)*(.20+.58*gArc+gBounce);'
  + 'Z gSpec=pow(max(dot(gNm,normalize(V(-.42,.66,.62))),0.),44.)*.26+pow(max(dot(gNm,normalize(V(-.42,.66,.62))),0.),12.)*S(.25,.72,sp0.y-sp0.x*.32)*.07;'
  + 'col=clamp(col+V(.93,.97,1.)*(gEdge*.38+gFres*gArc*.16+gSpec),0.,1.);}'
  + 'gl_FragColor=vec4(clamp(col,0.,1.)*oa,oa);}';

interface GlCtx { gl: WebGLRenderingContext; prog: WebGLProgram; buf: WebGLBuffer; u: Record<string, WebGLUniformLocation | null>; }
export interface OrbCanvasController {
  update: (state: BallVisualState, skin: OrbSkinId, custom: boolean) => void;
  setThemePreset: (presetId: string | null | undefined) => void;
  setUsageRatio: (ratio: number | null) => void;
  setTelemetry: (latencyMs?: number | null, rateTokPerMin?: number, pulse?: number) => void;
  setPointer: (x: number, y: number, active: boolean) => void;
  setDragging: (dragging: boolean) => void;
  setVisible?: (visible: boolean) => void;
  dispose: () => void;
}

function initWebGl(canvas: HTMLCanvasElement, preserveDrawingBuffer = false): GlCtx | null {
  const gl = canvas.getContext('webgl', { alpha: true, antialias: true, premultipliedAlpha: true, preserveDrawingBuffer, powerPreference: 'low-power' });
  if (!gl || gl.isContextLost()) return null;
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

const SKIN_SNAPSHOT_PRESETS: Record<OrbSkinId, { flow: number; energy: number; pal: Pal3 }> = {
  prism: { flow: 2.1, energy: 0.48, pal: P_U_CALM },
  bridge: { flow: 2.8, energy: 0.62, pal: P_U_CALM },
  plasma: { flow: 4.2, energy: 0.68, pal: P_U_ACTIVE },
  galaxy: { flow: 2.6, energy: 0.6, pal: p3(0x8b5cf6, 0xffa928, 0xfef3c7) },
  glass: { flow: 3.4, energy: 0.56, pal: p3(0x38bdf8, 0x8b5cf6, 0x34d399) },
  caustic: { flow: 3.1, energy: 0.64, pal: p3(0x0284c7, 0x22d3ee, 0xe0f2fe) },
  light: { flow: 2.9, energy: 0.66, pal: p3(0x6366f1, 0x38bdf8, 0xf472b6) },
};
const orbSnapshotCache = new Map<string, Partial<Record<OrbSkinId, string>>>();

// 用同一套真实 WebGL 着色器一次性离屏渲染 7 款悬浮球缩略图并立刻释放上下文（0 常驻显存占用）
export function renderOrbSkinSnapshots(
  size = 96,
  usageRatio?: number | null,
): Partial<Record<OrbSkinId, string>> {
  if (typeof document === 'undefined') return {};
  const px = Math.max(48, Math.min(256, Math.round(size)));
  const cacheKey = `${px}|${usageRatio === undefined || usageRatio === null ? 'sig' : usageRatio.toFixed(2)}`;
  const cached = orbSnapshotCache.get(cacheKey);
  if (cached) return cached;

  const canvas = document.createElement('canvas');
  canvas.width = px;
  canvas.height = px;
  const ctx = initWebGl(canvas, true);
  if (!ctx) return {};

  const out: Partial<Record<OrbSkinId, string>> = {};
  const usagePal = usageRatio !== undefined && usageRatio !== null && Number.isFinite(usageRatio)
    ? computeUsageColorPalette(usageRatio)
    : null;
  const { gl, u } = ctx;
  gl.viewport(0, 0, px, px);
  for (const [id] of ORB_SKINS) {
    const preset = SKIN_SNAPSHOT_PRESETS[id];
    const cols: Pal3 = usagePal ? [usagePal.c1, usagePal.c2, usagePal.c3] : preset.pal;
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.uniform1f(u.F, preset.flow);
    gl.uniform1f(u.O, usagePal ? max(0.38, usagePal.energy) : preset.energy);
    gl.uniform1f(u.K, 0.25);
    gl.uniform1i(u.M, SKIN_INDEX[id]);
    gl.uniform3f(u.A, cols[0][0] / 255, cols[0][1] / 255, cols[0][2] / 255);
    gl.uniform3f(u.B, cols[1][0] / 255, cols[1][1] / 255, cols[1][2] / 255);
    gl.uniform3f(u.C, cols[2][0] / 255, cols[2][1] / 255, cols[2][2] / 255);
    gl.uniform2f(u.G, 0.16, -0.14);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    try {
      out[id] = canvas.toDataURL('image/png');
    } catch {
      // ignore readback failure in restricted contexts
    }
  }
  gl.deleteBuffer(ctx.buf);
  gl.deleteProgram(ctx.prog);
  gl.getExtension('WEBGL_lose_context')?.loseContext();
  if (Object.keys(out).length > 0) orbSnapshotCache.set(cacheKey, out);
  return out;
}

export function createOrbCanvasController(
  canvas: HTMLCanvasElement,
): OrbCanvasController {
  let g = initWebGl(canvas);
  const c2 = g ? null : canvas.getContext('2d');
  if (!g && !c2) return { update: () => {}, setThemePreset: () => {}, setUsageRatio: () => {}, setTelemetry: () => {}, setPointer: () => {}, setDragging: () => {}, dispose: () => {} };

  let state: BallVisualState = 'off', skin: OrbSkinId = 'prism', custom = false, hover = false, dragging = false, visible = true;
  let themePreset: string | null = null, usageRatio: number | null = null;
  let px = 0, py = 0, cpx = 0, cpy = 0, ptr = 0, lat: number | null = null, rate = 0, burst = 0, lastRateAt = 0;
  let raf: number | null = null, idleTimer: ReturnType<typeof setTimeout> | null = null, last = 0, lastPulseAt = 0;
  let flow = 2.4, cOut = 0, cSpd = 0.72, cCoast = 1, idleLeft = 3.2;
  const cur: [[number, number, number], [number, number, number], [number, number, number]] = [[...P_T0[0]], [...P_T0[1]], [...P_T0[2]]];
  const motion = window.matchMedia?.('(prefers-reduced-motion: reduce)');
  let reduced = Boolean(motion?.matches);
  const isStreamingState = () => state === 'working';
  const isSlowActiveState = () => state === 'starting' || state === 'reconnecting' || state === 'approval';

  const step = (dt: number, force = false): number => {
    if (burst > 0) burst = max(0, burst - dt * 0.34);
    const effState: BallVisualState = state === 'off' ? 'ready' : state;
    const baseTgt = computeOrbTelemetry(effState, lat, rate, burst, usageRatio !== null ? null : themePreset);
    const uPal = usageRatio !== null && state !== 'approval' && state !== 'starting' && state !== 'reconnecting'
      ? computeUsageColorPalette(usageRatio)
      : null;
    const k = reduced || force ? 1 : min(1, dt * 6.4);
    const pt = hover && !dragging ? 1 : 0;
    const ot = uPal ? clamp01(max(uPal.energy, baseTgt.traffic * 0.85 + burst * 0.2)) : clamp01(baseTgt.traffic);
    const tcs = uPal ? [uPal.c1, uPal.c2, uPal.c3] : [baseTgt.c1, baseTgt.c2, baseTgt.c3];
    const targetSpd = uPal ? max(uPal.speed, baseTgt.speed * 0.85) : baseTgt.speed;
    let diff = 0;
    tcs.forEach((tc, i) => {
      for (let j = 0; j < 3; j += 1) {
        const d = tc[j] - cur[i][j];
        cur[i][j] += d * k;
        diff = max(diff, abs(tc[j] - cur[i][j]));
      }
    });
    cOut += (ot - cOut) * k; cSpd += (targetSpd - cSpd) * k;
    ptr += (pt - ptr) * (force ? 1 : min(1, dt * 8));
    cpx += (px - cpx) * (force ? 1 : min(1, dt * 10)); cpy += (py - cpy) * (force ? 1 : min(1, dt * 10));
    return diff;
  };

  const computeTargetPx = (): number => {
    const cssSz = Math.max(24, Math.round(canvas.clientWidth || canvas.parentElement?.clientWidth || 42));
    const dpr = Math.max(1, Math.min(3, (typeof window !== 'undefined' ? window.devicePixelRatio : 1) || 1));
    return Math.max(64, Math.min(320, Math.round(cssSz * dpr * 2)));
  };

  const draw = () => {
    const sz = computeTargetPx();
    if (canvas.width !== sz || canvas.height !== sz) {
      canvas.width = canvas.height = sz;
    }
    if (custom) { g ? (g.gl.clearColor(0, 0, 0, 0), g.gl.clear(g.gl.COLOR_BUFFER_BIT)) : c2?.clearRect(0, 0, sz, sz); return; }
    if (g) {
      const { gl, u } = g;
      gl.viewport(0, 0, sz, sz); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT);
      gl.uniform1f(u.F, flow); gl.uniform1f(u.O, cOut); gl.uniform1f(u.K, ptr);
      gl.uniform1i(u.M, SKIN_INDEX[skin] ?? 6);
      [...'ABC'].forEach((k, i) => gl.uniform3f(u[k], cur[i][0] / 255, cur[i][1] / 255, cur[i][2] / 255));
      gl.uniform2f(u.G, cpx, -cpy); gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    } else if (c2) { c2.fillStyle = rgbHex(cur[0]); c2.fillRect(0, 0, sz, sz); }
  };

  const stop = () => {
    if (raf !== null) { cancelAnimationFrame(raf); raf = null; }
    if (idleTimer !== null) { clearTimeout(idleTimer); idleTimer = null; }
  };
  const scheduleNext = (keepAlive: boolean) => {
    if (reduced || custom || document.hidden || dragging || !visible) return;
    // Once the pointer has settled the orb only needs a gentle flow.
    const steadyHover = hover && abs(ptr - 1) < 0.02;
    const throttleFlow = keepAlive && burst <= 0.005 && (steadyHover || (!hover && (rate > 0 || isStreamingState())));
    if (throttleFlow) {
      if (idleTimer === null) {
        idleTimer = setTimeout(() => {
          idleTimer = null;
          if (!reduced && !custom && !document.hidden && !dragging && visible) {
            raf = requestAnimationFrame(tick);
          }
        }, 48);
      }
    } else if (keepAlive || idleLeft > 0) {
      raf = requestAnimationFrame(tick);
    } else if (isSlowActiveState()) {
      if (idleTimer === null) {
        idleTimer = setTimeout(() => {
          idleTimer = null;
          if (!reduced && !custom && !document.hidden && !dragging && visible && isSlowActiveState()) {
            raf = requestAnimationFrame(tick);
          }
        }, 320);
      }
    } else if (idleTimer !== null) {
      clearTimeout(idleTimer);
      idleTimer = null;
    }
  };
  const tick = (now: number) => {
    raf = null;
    if (custom || document.hidden || dragging || !visible) return;
    if (rate > 0 && performance.now() - lastRateAt > 4_000) rate = 0;
    const keepAlive = hover || rate > 0 || burst > 0.005 || isStreamingState();
    const dt = last ? min(0.14, max(0.004, (now - last) / 1000)) : 0.016;
    last = now;
    const diff = step(dt);
    if (keepAlive) idleLeft = max(idleLeft, 3.6);
    else if (idleLeft > 0) {
      idleLeft = max(0, idleLeft - dt);
      if (!isSlowActiveState() && diff < 0.35 && abs(ptr - (hover && !dragging ? 1 : 0)) < 0.02) {
        idleLeft = min(idleLeft, 0.25);
      }
    }
    const tgtCoast = keepAlive ? 1 : max(0.45, min(1, idleLeft / 2.8));
    cCoast += (tgtCoast * tgtCoast * (3 - 2 * tgtCoast) - cCoast) * min(1, dt * 6);
    flow += dt * cSpd * (hover ? 1.25 : 1) * cCoast;
    draw();
    scheduleNext(keepAlive);
  };
  const snap = () => { step(0.016, true); draw(); };
  const start = () => {
    if (custom || document.hidden || dragging || !visible) return stop();
    if (reduced) return snap();
    if (idleTimer !== null) { clearTimeout(idleTimer); idleTimer = null; }
    if (raf === null) { last = 0; raf = requestAnimationFrame(tick); }
  };
  const wake = (sec = 3.2) => { if (!visible) return; idleLeft = max(idleLeft, sec); if (!custom) reduced ? snap() : start(); };
  const onMotion = () => {
    reduced = Boolean(motion?.matches);
    stop();
    if (!visible || custom || dragging || document.hidden) return;
    if (reduced) snap();
    else wake(0.8);
  };
  const onVis = () => (document.hidden ? stop() : (draw(), wake(1.2)));
  const onLost = (e: Event) => { e.preventDefault(); stop(); g = null; };
  const onRestored = () => { g = initWebGl(canvas); snap(); wake(1.6); };
  const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(() => { if (!custom && visible) draw(); }) : null;
  ro?.observe(canvas);
  const EV_V = 'visibilitychange', EV_L = 'webglcontextlost', EV_R = 'webglcontextrestored';
  motion?.addEventListener?.('change', onMotion);
  document.addEventListener(EV_V, onVis);
  canvas.addEventListener(EV_L, onLost);
  canvas.addEventListener(EV_R, onRestored);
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
    setUsageRatio: (ratio) => {
      const next = ratio === null || !Number.isFinite(ratio) ? null : max(0, ratio);
      if (next === usageRatio) return;
      usageRatio = next;
      if (!custom) reduced ? snap() : wake(2.8);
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
        if (rate > 0) lastRateAt = performance.now();
      }
      const now = performance.now();
      let pulsed = false;
      if (pl && pl > 0 && now - lastPulseAt >= 260) {
        burst = min(1, max(burst, pl));
        lastPulseAt = now;
        pulsed = true;
      }
      if ((changed || pulsed) && !custom) reduced ? snap() : wake(pulsed ? 2.0 : 1.4);
    },
    setPointer: (nx, ny, h) => {
      const clx = max(-1, min(1, nx)), cly = max(-1, min(1, ny));
      if (!h && !hover) return;
      if (h && hover && abs(clx - px) < 0.015 && abs(cly - py) < 0.015) return;
      px = clx; py = cly; hover = h;
      if (!custom && !reduced) wake(h ? 2.0 : 0.6);
    },
    setDragging: (d) => { dragging = d; d ? stop() : wake(1.4); },
    setVisible: (v) => {
      visible = Boolean(v);
      if (!visible) stop();
      else if (!custom) { snap(); wake(0.8); }
    },
    dispose: () => {
      stop();
      ro?.disconnect();
      motion?.removeEventListener?.('change', onMotion);
      document.removeEventListener(EV_V, onVis);
      canvas.removeEventListener(EV_L, onLost);
      canvas.removeEventListener(EV_R, onRestored);
      if (g) {
        g.gl.deleteBuffer(g.buf);
        g.gl.deleteProgram(g.prog);
        g.gl.getExtension('WEBGL_lose_context')?.loseContext();
        g = null;
      }
    },
  };
}
