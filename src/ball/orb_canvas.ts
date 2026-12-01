// Six MIT-licensed open-source WebGL1 orbs with live latency/traffic palette & outer traffic gauge ring:
// M=0 bridge  : DavidHDev/react-bits Orb (MIT) — iridescent aurora ring & orbiting comet
// M=1 plasma  : zzzzshawn/orbkit SHDR-13 (MIT) — 3D raymarched Tesla plasma filaments
// M=2 galaxy  : zzzzshawn/orbkit SHDR-32 (MIT) — 3D volumetric spiral galaxy & starfield
// M=3 glass   : weeeha/AI-Orb Vessel (MIT)     — liquid metaballs inside obsidian glass shell
// M=4 caustic : zzzzshawn/orbkit SHDR-16 (MIT) — triplanar sunlit water caustics with RGB dispersion
// M=5 light   : zzzzshawn/orbkit SHDR-11 (MIT) — hydrogen |psi|^2 quantum holographic titanium pearl
// M=6 prism   : LingoBall original — smoked obsidian orb with faceted chevron & emerald prism core + iridescent optics ring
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

const SKIN_INDEX: Record<OrbSkinId, number> = { bridge: 0, plasma: 1, galaxy: 2, glass: 3, caustic: 4, light: 5, prism: 6 };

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
const FS = 'precision highp float;\n#define S smoothstep\n#define V vec3\n#define X mix\n#define Z float\nvarying vec2 U;uniform Z F,O,K;uniform int M;uniform V A,B,C;uniform vec2 G;'
  + 'Z h2(vec2 p){return fract(sin(dot(p,vec2(127.1,311.7)))*43758.5453);}'
  + 'Z n2(vec2 p){vec2 i=floor(p),f=fract(p);f*=f*(3.-2.*f);return X(X(h2(i),h2(i+vec2(1.,0.)),f.x),X(h2(i+vec2(0.,1.)),h2(i+vec2(1.,1.)),f.x),f.y);}'
  + 'Z fb2(vec2 p){Z v=0.,a=.5;for(int i=0;i<4;i++){v+=a*n2(p);p=p*2.03+vec2(11.7,7.3);a*=.5;}return v;}'
  + 'V h3(V p){p=fract(p*V(.1031,.11369,.13787));p+=dot(p,p.yxz+19.19);return -1.+2.*fract(V(p.x+p.y,p.x+p.z,p.y+p.z)*p.zyx);}'
  + 'Z sn3(V p){V i=floor(p+(p.x+p.y+p.z)*.333333),d0=p-(i-(i.x+i.y+i.z)*.166667),e=step(V(0.),d0-d0.yzx),i1=e*(1.-e.zxy),i2=1.-e.zxy*(1.-e),d1=d0-(i1-.166667),d2=d0-(i2-.333333),d3=d0-.5;vec4 h=max(.6-vec4(dot(d0,d0),dot(d1,d1),dot(d2,d2),dot(d3,d3)),0.);return dot(vec4(31.316),h*h*h*h*vec4(dot(d0,h3(i)),dot(d1,h3(i+i1)),dot(d2,h3(i+i2)),dot(d3,h3(i+1.))));}'
  + 'V t3(V x){x=clamp(x,-9.,9.);V e=exp(2.*x);return (e-1.)/(e+1.);}'
  + 'mat2 r2(Z a){Z c=cos(a),s=sin(a);return mat2(c,-s,s,c);}'
  + 'Z sdSeg(vec2 p,vec2 a,vec2 b){vec2 pa=p-a,ba=b-a;Z h=clamp(dot(pa,ba)/max(dot(ba,ba),1e-5),0.,1.);return length(pa-ba*h);}'
  + 'Z gD,gC,gF,cW;'
  + 'Z gal(V p,Z t,out Z arm,out Z rh){rh=length(p.xz);Z h=p.y,ph=rh>1e-4?atan(p.z,p.x):0.,lr=log(max(rh,.02));V q=p*9.;Z f=1.;for(int k=0;k<4;k++){q+=cos(q.yzx*f+t)/f;f*=1.9;}Z n=(sin(q.x)+sin(q.y)+sin(q.z))/6.+.5;arm=pow(.5+.5*cos(ph*2.-3.4*lr+(n-.5)*3.),2.2);return (exp(-rh*gF)*exp(-abs(h)/(.04*(.12+rh)))*(.08+1.6*arm)*(.25+.75*S(.35,1.,n))+exp(-dot(p,p)*40.)*gC)*gD;}'
  + 'Z stf(vec2 p,Z d,Z tw){vec2 id=floor(p),f=fract(p);Z a=0.;for(int j=-1;j<=1;j++)for(int i=-1;i<=1;i++){vec2 o=vec2(Z(i),Z(j)),c=id+o;Z h=h2(c);if(h>d)continue;Z dd=length(f-o-vec2(h2(c+1.3),h2(c+2.7))),s=.14*(.5+1.2*h2(c+8.9)*h2(c+8.9));a+=(.55+.45*sin(tw*(1.5+5.*h2(c+5.1))+h*40.))*exp(-dd*dd/(s*s))*(.4+.6*h/max(d,.001));}return a;}'
  + 'Z cNet(vec2 p,Z t){p+=cW*sin(p.yx*1.31+vec2(t*.9,-t*.7));p+=cW*.6*sin(p.yx*2.17+vec2(-t*1.3,t*1.1));p+=cW*.35*sin(p.yx*3.73+vec2(t*1.9,t*1.6));vec2 l=pow(1.-abs(sin(p)),vec2(2.4));return (l.x+l.y+2.*l.x*l.y)*.25;}'
  + 'Z cTri(V sp,Z t){V w=sp*sp;w*=w;w/=(w.x+w.y+w.z);return w.x*cNet(sp.yz*8.2,t)+w.y*cNet(sp.zx*8.2,t)+w.z*cNet(sp.xy*8.2,t);}'
  + 'void main(){vec2 p=(U-.5)*2.,sp0=p/.82;Z r=length(p),sr=length(sp0),sAl=1.-S(.955,1.,sr),bg=sqrt(max(1.-min(sr*sr,1.),0.));V col=V(0.);Z oa=sAl;'
  + 'if(sAl>.001){if(M==0){vec2 q=sp0*1.06+G*K*.05;Z len=length(q);vec2 dir=len>1e-4?q/len:vec2(1.,0.);Z ang=atan(dir.y,dir.x),n0=sn3(V(q*.65,F*.45))*.5+.5,r0=X(.76,.84,n0),d0=abs(len-r0);'
  + 'Z v0=1./(1.+d0*10./(1.+.45*O))*S(r0*1.06,r0,len)*S(r0*.78,r0*.95,len),bd=S(.58,.80,len),cl=cos(ang+F*1.2)*.5+.5,orb=-F*.95;'
  + 'vec2 hd=vec2(cos(orb),sin(orb));Z lag=atan(hd.x*dir.y-hd.y*dir.x,dot(dir,hd)),tr=S(0.,.35,lag)*exp(-max(lag,0.)*2.4),d=distance(q,hd*r0);'
  + 'Z v1=(1.6/(1.+d*d*5.)+tr*.7)*(1.+.4*O)/(1.+d0*50.),v2=S(1.02,X(.6,1.,n0*.5),len),ht=pow(clamp(v0*v2*bd/.82,0.,1.),3.),bl=1./(1.+max(len-r0,0.)*max(len-r0,0.)*140.)*S(.35,0.,len-r0)*step(r0,len);'
  + 'V cb=X(A,B,cl),rc=X(V(.03,.05,.11),cb,v0);rc=(rc+v1)*v2*bd*(1.15+.3*O)+X(cb,V(1.),.3)*ht*.4+cb*bl*.16;'
  + 'Z cm=1.-S(r0-.02,r0+.03,len);V core=V(.035,.05,.095)*(0.7+0.35*bg)+cb*.08*bg;col=clamp(core*cm*.86+rc,0.,1.);oa=clamp(max(max(col.r,max(col.g,col.b))*1.25,cm*.84),0.,1.)*sAl;}'
  + 'else if(M==1){Z t=F*.72,spn=F*.16,sh=4.*(1.-.25*O),wr=.9*(1.+.55*O),cg=1.6*(1.+.8*O),ek=11.*(1.-.28*O),rad=2.6,fls=6.+1.8*O;'
  + 'V ro=V(0.,0.,7.),rd=normalize(V(sp0*.90,-2.25));Z prj=dot(-ro,rd),b2=dot(ro,ro)-prj*prj,hf=sqrt(max(rad*rad-b2,0.)),zN=prj-hf,sl=2.*hf/32.;zN+=(h2(gl_FragCoord.xy)-.5)*sl;'
  + 'V ac=V(0.),ci=X(C,A,.52),ca=X(B,A,.3);Z T=1.;for(int i=0;i<32;i++){V q0=ro+rd*(zN+(Z(i)+.5)*sl);q0.xz=r2(spn)*q0.xz;q0.yz=r2(.4+G.y*K*.25)*q0.yz;Z rl=length(q0),rr=rl/rad;V dr=q0/max(rl,1e-4),q=dr*fls;'
  + 'q+=wr*S(0.,rad*.35,rl)*V(sin(rl*1.6-t*1.2+q.y*1.8),sin(rl*1.33+t+q.z*1.8),sin(rl*1.9-t*.7+q.x*1.8));'
  + 'Z f1=sin(q.x+t*.7)+sin(q.y*1.31-t*.5)+sin(q.z*1.13+t*.9),f2=sin(q.y*1.21+t*.6+1.7)+sin(q.z*1.43-t*.8+3.1)+sin(q.x*.87+t*.4+5.),g=1./((f1*f1+f2*f2)*sh+.06);'
  + 'g*=1.+(1.8+.6*O)*S(.55,.95,rr);V w=min((X(ci,ca,S(.1,.75,rr))+V(.009)*g)*g+ci*(cg/(rl*rl*8.+.05))+V(.02),V(40.))*sl;ac+=T*w;T*=exp(-dot(w,V(.299,.587,.114))*.012);if(T<.004)break;}'
  + 'col=t3(ac/max(ek,.01));Z lm=dot(col,V(.299,.587,.114));col=X(V(lm),col,1.25)+ca*.34*pow(1.-bg,2.4)+V(.025,.03,.07)*(1.-clamp(lm*2.,0.,1.))*.82;oa=sAl;}'
  + 'else if(M==2){Z wv=.5+.5*cos(F*1.1);gD=15.*(1.+.28*O);gC=6.*(1.+.65*O)*(1.+.22*wv);gF=1.7/(1.+.22*O*wv);'
  + 'V ro=V(0.,0.,7.),rd=normalize(V(sp0*.90,-2.25));Z tl=.86+.36*O+G.y*K*.22,ct=cos(tl),st=sin(tl),cs=cos(F*.22),sn=sin(F*.22),z=4.27,dt=5.46/28.;z+=dt*h2(gl_FragCoord.xy*.37);'
  + 'V ac=V(0.),T=V(1.),ab=V(.7,1.,1.5)*3.2,cc=X(C,V(1.,.96,.85),.55),ci=X(B,C,.25),co=X(A,B,.35);'
  + 'for(int i=0;i<28;i++){V q=ro+rd*z;Z ev=1.-S(2.39,2.6,length(q));if(ev>.001){V g=V(q.x,q.y*ct-q.z*st,q.y*st+q.z*ct);g=V(g.x*cs-g.z*sn,g.y,g.x*sn+g.z*cs);Z arm=0.,rh=0.,d=gal(g/2.6,F*.36,arm,rh)*ev;ac+=T*d*X(X(ci,co,S(.12,.6,rh)),cc,exp(-rh*rh*24.))*(.6+.6*arm)*dt;T*=exp(-d*ab*dt);}z+=dt;if(T.g<.004)break;}'
  + 'V N=V(0.,ct,st);Z dn=dot(N,rd);if(abs(dn)>1e-4){Z th=-dot(N,ro)/dn;V q=ro+rd*th;if(th>0.&&dot(q,q)<6.08){V g=V(q.x,q.y*ct-q.z*st,q.y*st+q.z*ct)/2.6;vec2 gp=vec2(g.x*cs-g.z*sn,g.x*sn+g.z*cs);Z rh=length(gp),ph=rh>1e-4?atan(gp.y,gp.x):0.,aw=.5+.5*cos(ph*2.-3.4*log(max(rh,.02)));ac+=V(1.,.97,.9)*stf(gp*34.,.55*(.3+.7*aw),F*1.2)*1.5*exp(-rh*1.5)*(.25+.75*T.g);}}'
  + 'col=pow(clamp(t3(ac/.95),0.,1.),V(1.1));Z lm=dot(col,V(.299,.587,.114));col=X(V(lm),col,1.35)+V(.02,.025,.065)*.9+X(B,C,.5)*.42*pow(1.-bg,2.3);oa=sAl;}'
  + 'else if(M==3){vec2 q=sp0/(1.+.02*O)+G*K*.05;Z fl=F*.85,spr=.28+.15*O+.04*sin(fl*.3),ms=.155+.05*O,fd=0.;V ac=V(0.),nm=normalize(V(sp0,bg));'
  + 'for(int i=0;i<3;i++){Z fi=Z(i),ob=spr+.05*sin(fl*.37+fi*1.7);vec2 c=vec2(cos(fl*.52+fi*2.094),sin(fl*.44+fi*2.094))*ob;Z w=ms/(dot(q-c,q-c)+.034);fd+=w;ac+=w*(fi<.5?A:(fi<1.5?B:C));}'
  + 'col=X(V(.03,.04,.075),ac/max(fd,1e-4),S(.80,2.10,fd)*.96)+X(B,V(.52,.84,1.),.45)*S(.70,.98,sr)*S(1.,.86,sr)*.68+V(1.)*pow(1.-bg,7.)*.18+V(1.)*pow(max(dot(nm,normalize(V(-.4,.6,.69))),0.),44.)*.52;oa=sAl;}'
  + 'else if(M==4){V nm=V(sp0,bg);Z cr=cos(F*.16+G.x*K*.3),s2=sin(F*.16+G.x*K*.3),t=F*.72;V sp=V(nm.x*cr-nm.z*s2,nm.y,nm.x*s2+nm.z*cr);cW=.82+.32*O;'
  + 'V c=V(cTri(sp,t+.08),cTri(sp,t),cTri(sp,t-.08));Z cL=dot(c,V(.3333)),lm=clamp(dot(nm,normalize(V(-.45,.55,.7))),0.,1.);V dp=X(A,B,.35)*.30+V(.02,.02,.04),sn=X(B,C,.65);'
  + 'col=t3(pow(max(dp*(.35+.6*lm)+(sn*cL+(c-cL)*(.65+.4*O))*(3.4+1.1*O)*(.55+.45*lm)+C*.62*pow(1.-bg,2.4),V(0.)),V(1.1)));oa=sAl;}'
  + 'else if(M==6){vec2 q=(sp0-G*K*.055)*(.91+.14*(1.-bg));V nm=normalize(V(sp0,bg));Z tO=X(.68,1.,S(.06,.55,O));'
  + 'V base=X(V(.020,.024,.038),V(.052,.064,.102),clamp(.48+.46*nm.y,0.,1.));'
  + 'Z neb=fb2(sp0*2.1+vec2(F*.16,-F*.11));V nebC=X(X(V(.12,.22,.46),V(.30,.17,.46),neb),X(A,B,neb),tO*.92);'
  + 'base+=nebC*pow(clamp(.56-.44*nm.y,0.,1.),1.9)*(.28+.46*O);'
  + 'Z dl=sdSeg(q,vec2(0.,.36),vec2(-.33,-.18)),dr=sdSeg(q,vec2(0.,.36),vec2(.33,-.18));'
  + 'Z wl=1.-S(.050,.078,dl),wr=1.-S(.050,.078,dr),wm=max(wl,wr),wg=exp(-min(dl,dr)*14.)*.20;'
  + 'Z fy=S(-.28,.30,q.y);V wc=(V(.90,.94,1.)*wl+V(.54,.62,.76)*wr)/max(wl+wr,1e-3);'
  + 'base+=X(V(.42,.62,.96),X(A,C,.35),tO*.88)*wg*(.75+.45*O);base=X(base,wc*(.66+.32*fy),wm*.86);'
  + 'Z dd=abs(q.x)+abs(q.y+.20),dm=1.-S(.090,.128,dd),dCore=exp(-dd*22.);'
  + 'V dia=X(V(.36,.92,.78),X(A,B,.45),tO*.96);base+=dia*exp(-dd*7.2)*(.48+.66*O)+X(V(.92,1.,.97),C,tO*.62)*dCore*.62;base=X(base,X(dia,V(1.),.32),dm*.90);'
  + 'Z ang=atan(sp0.y,sp0.x);vec2 ld=normalize(X(vec2(cos(F*.44+.6),sin(F*.44+.6)),normalize(G+vec2(1e-4)),K*.88));'
  + 'Z da=atan(sp0.y*ld.x-sp0.x*ld.y,dot(sp0,ld)),da2=atan(sin(da-2.1),cos(da-2.1));'
  + 'Z arc=exp(-da*da*1.45),arc2=exp(-da2*da2*2.6)*.42;'
  + 'Z tc=X(.78,1.,S(.03,.24,O));V c1=X(V(.12,.76,.82),A,tc),c2=X(V(.28,.56,.96),B,tc),c3=X(V(.46,.48,.90),C,tc);'
  + 'V p1=X(V(1.,1.,1.),c1,S(0.,.85,abs(da))),p2=X(p1,c2,S(.60,1.50,abs(da)));'
  + 'V pc=X(p2,c3,S(1.25,2.15,abs(da)))*(.86+.44*O)*(.84+.16*S(-.2,.8,sin(ang-F*.35)));'
  + 'Z frRim=pow(clamp(1.-bg,0.,1.),2.7)*S(.52,.988,sr),glRim=pow(clamp(1.-bg,0.,1.),1.6)*S(.40,.95,sr)*.30;'
  + 'base+=X(V(.26,.32,.44),A,.48*tO)*frRim*.36+pc*(frRim*1.18*(arc+arc2)+glRim*(arc+arc2));'
  + 'Z cres=S(.46,.88,nm.y*.85-nm.x*.55)*pow(clamp(1.-bg,0.,1.),2.1)*S(.58,.93,sr);base+=X(V(.88,.94,1.),C,tO*.35)*cres*.26;'
  + 'col=clamp(base,0.,1.);oa=sAl;}'
  + 'else{Z at=F*.72,ct=cos(at*.5+G.x*K*.3),st=sin(at*.5+G.x*K*.3),tl=sin(at*.21+1.7)*.35,cx=cos(tl),sx=sin(tl),ft=F*.32,ps=.55*(.85+.42*O),rp=.5*(.7+.8*O),rdc=1.2*(1.25-.48*O);'
  + 'V sp=V(sp0,bg)*ps,pos=V(sp.x*ct-sp.z*st,sp.y,sp.x*st+sp.z*ct);pos=V(pos.x,pos.y*cx-pos.z*sx,pos.y*sx+pos.z*cx);'
  + 'pos+=(V(fb2(pos.yz*.35+vec2(ft*.7,-ft*.4)),fb2(pos.zx*.35+vec2(-ft*.55,ft*.62)+3.7),fb2(pos.xy*.35+vec2(ft*.5,ft*.85)+7.1))-.5)*(.55*(.7+.6*O));'
  + 'Z rl=length(pos)+.001,th=acos(clamp(pos.y/rl,-1.,1.)),ph=atan(pos.z,pos.x),rh=max(2.*rl/2.5,1e-4),psi=pow(rh,rp)*exp(-rh/rdc)*pow(max(sin(th),0.),3.)*cos(ph+at*.2);'
  + 'Z pr=clamp(pow(max(psi*psi*(.85+.15*sin(ph*4.+th*2.5-at*2.))*(.65+.7*fb2(pos.xy*1.6+vec2(ft*.4,-ft*.3))),0.),.4*(1.3-.52*O))*3.2*(.75+.65*O),0.,1.);'
  + 'Z fr=pow(1.-bg,1.5),co=ph*2.+th*1.5+at*.3+pr*3.,cs=.22*(.65+.95*O);V rb=V(sin(co)*.5+.5,sin(co+cs)*.5+.5,sin(co+cs*2.)*.5+.5);rb=normalize(rb+.01)*length(rb);'
  + 'Z bf=co*3.+fr*2.4;V cb=V(sin(bf)*.5+.5,sin(bf+2.094)*.5+.5,sin(bf+4.189)*.5+.5),gc=X(pow(X(rb,cb,.14),V(.8)),X(A,B,.5),.18+.22*O);'
  + 'V mc=X(V(.04,.06,.12),X(V(.9,.92,.95),gc,.72),S(0.,1.,pr*.7+fr*.3));col=X(mc,gc,clamp(pow((.28+fr*.6+pr*.8)*(.95+.5*O),.7),0.,1.))+X(V(1.),gc,.55)*pow(max(dot(V(sp0,bg),normalize(V(1.,1.,2.))),0.),32.)*.48+A*fr*.22;oa=sAl;}}'
  + 'Z dR=abs(r-.925),rM=1.-S(.036,.048,dR),rHalo=exp(-dR*26.)*(.22+.20*K),pr=clamp(.10+O*.90,.10,1.),pa=mod(atan(p.x,p.y),6.2831853)/6.2831853,ha=pr*6.2831853;'
  + 'vec2 hp=vec2(sin(ha),cos(ha))*.925;Z hd=length(p-hp),sc=1.-S(.034,.048,length(p-vec2(0.,.925))),ec=1.-S(.044,.062,hd),inArc=max(step(pa,pr)*rM,max(sc,ec));'
  + 'Z tipGlow=(1.-S(.016,.058,hd))*.95+exp(-hd*14.)*(.42+.24*K),arcGrad=clamp(pa/max(pr,.01),0.,1.);'
  + 'V trkCol=X(V(.36,.40,.48),A,.22)*(.88+.22*K),arcCol=X(X(A,B,arcGrad),C,pow(arcGrad,2.2))*(1.06+.24*K),rCol=X(trkCol,arcCol,inArc)+X(C,V(1.),.72)*tipGlow*.55;'
  + 'Z ringSolid=clamp(max(rM*.36,inArc*.96),0.,1.),ringBloom=clamp(rHalo*(.16+.54*inArc)+tipGlow*.64,0.,1.),fAl=clamp(max(oa,max(ringSolid,ringBloom)),0.,1.);'
  + 'V outC=X(col*oa,rCol*ringSolid,ringSolid)+(arcCol*rHalo*(.14+.42*inArc)+X(C,V(1.),.72)*tipGlow*.62)*(1.-oa*.65);'
  + 'gl_FragColor=vec4(clamp(outC,0.,fAl),fAl);}';

export interface OrbCanvasController {
  update: (state: BallVisualState, skin: OrbSkinId, customSkinActive: boolean) => void;
  setThemePreset: (presetId: string | null | undefined) => void;
  setTelemetry: (latencyMs: number | null | undefined, rateTokPerMin?: number, burstPulse?: number) => void;
  setPointer: (nx: number, ny: number, hovering: boolean) => void;
  setDragging: (dragging: boolean) => void;
  dispose: () => void;
}

function initWebGl(canvas: HTMLCanvasElement) {
  const gl = canvas.getContext('webgl', { alpha: true, antialias: true, depth: false, stencil: false, premultipliedAlpha: true, preserveDrawingBuffer: true });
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
  if (!g && !c2) return { update: () => {}, setThemePreset: () => {}, setTelemetry: () => {}, setPointer: () => {}, setDragging: () => {}, dispose: () => {} };

  let state: BallVisualState = 'off', skin: OrbSkinId = 'prism', custom = false, hover = false, dragging = false;
  let themePreset: string | null = null;
  let px = 0, py = 0, cpx = 0, cpy = 0, ptr = 0, lat: number | null = null, rate = 0, burst = 0;
  let raf: number | null = null, last = 0, lastPulseAt = 0;
  let lastCss = 0, lastCssSig = '', flow = 2.4, cOut = 0, cSpd = 0.6, cAura = 0.3, cCoast = 1, idleLeft = 3.2;
  const cur: [[number, number, number], [number, number, number], [number, number, number]] = [[...P_OFF[0]], [...P_OFF[1]], [...P_OFF[2]]];
  const reduced = Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches);
  const isActiveState = () => state === 'starting' || state === 'reconnecting' || state === 'approval' || state === 'working';

  const step = (dt: number, now: number, force = false): number => {
    if (burst > 0) burst = max(0, burst - dt * 0.36);
    const tgt = computeOrbTelemetry(state, lat, rate, burst, themePreset), k = reduced || force ? 1 : min(1, dt * 6.5);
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
    diff = max(diff, abs(ot - cOut) * 100, abs(pt - ptr) * 100, (abs(px - cpx) + abs(py - cpy)) * (hover ? 40 : 0));
    if (onPaletteCss && !dragging && (force || now - lastCss >= 420)) {
      lastCss = now;
      const c1 = rgbHex(cur[0]), c2h = rgbHex(cur[1]), c3 = rgbHex(cur[2]);
      const sig = `${c1}|${c2h}|${c3}|${round(cAura * 32)}`;
      if (sig !== lastCssSig) { lastCssSig = sig; onPaletteCss(c1, c2h, c3, tgt.spinSec, cAura); }
    }
    return diff;
  };

  const draw = () => {
    const dpr = min(max(devicePixelRatio || 1, 1), 1.5), sz = round(54 * dpr);
    if (canvas.width !== sz) canvas.width = canvas.height = sz;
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

  const stop = () => { if (raf !== null) { cancelAnimationFrame(raf); raf = null; } };
  // Full native VSync when traffic/hover/active; gentle ~16fps ambient breathing float at idle (never freezes dead!)
  let lastDraw = 0;
  const tick = (now: number) => {
    raf = null;
    if (custom || document.hidden || dragging) return;
    const keepAlive = hover || rate > 0 || burst > 0.005 || isActiveState();
    if (!keepAlive && idleLeft <= 0 && now - lastDraw < 62) {
      raf = requestAnimationFrame(tick);
      return;
    }
    const dt = last ? min(0.068, max(0.004, (now - last) / 1000)) : 0.016;
    last = now;
    lastDraw = now;
    const diff = step(dt, now);
    if (keepAlive) idleLeft = max(idleLeft, 3.6);
    else if (idleLeft > 0) idleLeft = max(0, idleLeft - dt);
    const tgtCoast = keepAlive ? 1 : max(0.32, min(1, idleLeft / 2.8));
    cCoast += (tgtCoast * tgtCoast * (3 - 2 * tgtCoast) - cCoast) * min(1, dt * 6);
    flow += dt * cSpd * (hover ? 1.2 : 1) * cCoast;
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
      if (pl !== undefined && pl < 0) {
        if (burst > 0) changed = true;
        burst = 0;
      } else if (pl && pl > 0) {
        if (hover || now - lastPulseAt >= 8000) {
          lastPulseAt = now;
          burst = min(1, max(burst, pl));
          changed = true;
          pulsed = true;
        }
      }
      if (changed && !custom) wake(pulsed ? 1.8 : 1.2);
    },
    setPointer: (nx, ny, h) => {
      const clx = max(-1, min(1, nx)), cly = max(-1, min(1, ny));
      if (!h && !hover) return;
      if (h && hover && abs(clx - px) < 0.015 && abs(cly - py) < 0.015) return;
      px = clx; py = cly; hover = h;
      if (!custom && !reduced) wake(h ? 2.2 : 1.8);
    },
    setDragging: (d) => { dragging = d; d ? stop() : wake(1.4); },
    dispose: () => { stop(); document.removeEventListener(EV_V, onVis); canvas.removeEventListener(EV_R, draw); if (g) { g.gl.deleteBuffer(g.buf); g.gl.deleteProgram(g.prog); } },
  };
}
