type El=HTMLElement|null;
const rf=new WeakMap<object,number>(), ct=new WeakMap<object,number>();
const W=typeof window<'u'?window:null, R=Math.round, cT=clearTimeout, N=()=>{};
const rm=()=>W?.matchMedia('(prefers-reduced-motion:reduce)').matches;
const cAF=(i:number)=>i&&W?.cancelAnimationFrame(i), rAF=(f:FrameRequestCallback)=>W!.requestAnimationFrame(f);
const st=(f:()=>void,ms:number)=>W!.setTimeout(f,ms);

export function attachSlidingIndicator(c: El, sel: string, cls='active'): () => void {
  if (!c||!W) return N;
  c.classList.add('lg-sliding-host');
  const p=c.querySelector<HTMLElement>(':scope>.lg-sliding-pill')??document.createElement('span');
  p.className='lg-sliding-pill'; p.ariaHidden='true';
  let raf=0, ok=!1;
  const sync=()=>{
    raf=0; p.parentNode||c.prepend(p);
    const a=c.querySelector<HTMLElement>(`${sel}.${cls}`), ar=a&&!a.hidden?a.getBoundingClientRect():null;
    if (!ar?.width||!ar.height) { p.style.opacity='0'; return; }
    const cr=c.getBoundingClientRect();
    p.style.cssText=`opacity:1;width:${R(ar.width)}px;height:${R(ar.height)}px;transform:translate(${R(ar.left-cr.left+c.scrollLeft)}px,${R(ar.top-cr.top+c.scrollTop)}px)`;
    if (!ok) { ok=!0; !rm()&&(p.offsetWidth,p.classList.add('is-ready')); }
  };
  const go=()=>{ raf||(raf=rAF(sync)); }, ro=new ResizeObserver(go), mo=new MutationObserver(go);
  ro.observe(c); mo.observe(c,{childList:!0,subtree:!0,attributes:!0,attributeFilter:['class','hidden']});
  go(); return ()=>{ cAF(raf); ro.disconnect(); mo.disconnect(); };
}

export function attachHoldToConfirm(
  b: HTMLButtonElement|null,
  opt: { durationMs?: number; holdLabel?: string; onConfirm: () => void|Promise<void> },
): () => void {
  if (!b||!W) return N;
  const dur=opt.durationMs??700, msg=opt.holdLabel??'长按以确认', fn=opt.onConfirm, cl=b.classList, ds=b.dataset;
  cl.add('lg-hold-btn'); b.style.setProperty('--lg-hold-ms',`${dur}ms`);
  let tm=0, tt=0, fired=!1;
  const by=()=>ds.holdBypass==='1', tip=()=>{ ds.holdTip=msg; cT(tt); tt=st(()=>delete ds.holdTip,1300); };
  const end=(c?:unknown)=>{ const w=tm>0; cT(tm); tm=0; cl.remove('is-holding'); c&&w&&tip(); };
  const start=()=>{ if (!b.disabled&&!tm&&!by()) { fired=!1; cl.add('is-holding'); tm=st(()=>{ fired=!0; end(0); fn(); },dur); } };
  const ac=new AbortController(), sg={signal:ac.signal};
  const kd=(e:KeyboardEvent)=>{ if ((e.key===' '||e.key==='Enter')&&!by()) e.type==='keydown'?(e.preventDefault(),!e.repeat&&start()):end(1); };
  b.addEventListener('pointerdown',e=>!e.button&&!by()&&start(),sg);
  ['pointerup','pointerleave','pointercancel','blur'].forEach(k=>b.addEventListener(k,end,sg));
  b.addEventListener('keydown',kd,sg); b.addEventListener('keyup',kd,sg);
  b.addEventListener('click',e=>{ if (by()) return void fn(); e.preventDefault(); e.stopImmediatePropagation(); fired?(fired=!1):tip(); },sg);
  return ()=>{ end(0); cT(tt); delete ds.holdTip; ac.abort(); };
}

const RE=/^([^\d+-]*)([+-]?\d[\d,]*(?:\.\d+)?)(.*)$/, np=(s:string)=>+s.replace(/,/g,'');
export function animateRollingText(el: El, next: string): void {
  if (!el||el.textContent===next) return;
  cAF(rf.get(el)??0); rf.delete(el);
  const S=(v:string)=>{ el.textContent=v; }, m1=RE.exec(el.textContent||''), m2=RE.exec(next);
  if (!W||rm()||!m1||!m2||m1[1]!==m2[1]||m1[3]!==m2[3]) return S(next);
  const a=np(m1[2]), z=np(m2[2]); if (a===z||!isFinite(a+z)) return S(next);
  const [,px,nx,sx]=m2, d0=nx.split('.')[1]?.length??0, cm=nx.includes(','), t0=Date.now();
  const s=()=>{
    const p=Math.min(1,(Date.now()-t0)/320);
    if (p>=1) { rf.delete(el); return S(next); }
    const [i,d]=(a+(z-a)*(1-(1-p)**3)).toFixed(d0).split('.');
    S(`${px}${cm?i.replace(/\B(?=(\d{3})+(?!\d))/g,','):i}${d?'.'+d:''}${sx}`); rf.set(el,rAF(s));
  };
  rf.set(el,rAF(s));
}

export function flashCopySuccess(b: El, ms=1400): void {
  if (!b||!W) return;
  cT(ct.get(b)); const l=b.classList; l.remove('is-copy-ok'); b.offsetWidth; l.add('is-copy-ok');
  ct.set(b,st(()=>{ l.remove('is-copy-ok'); ct.delete(b); },ms));
}
