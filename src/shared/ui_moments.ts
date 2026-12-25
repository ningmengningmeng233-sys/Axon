/* Lucian UX/UI Prompt #008,#013,#039,#046,#047,#435,#471,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
type El=HTMLElement|null;
interface RollEntry { gen: number; target: string; anims: Animation[]; }
const rollMap=new WeakMap<object,RollEntry>(), ct=new WeakMap<object,number>(), iconMap=new WeakMap<object,Node[]>();
const W=typeof window<'u'?window:null, cT=clearTimeout, N=()=>{};
const rm=()=>Boolean(W?.matchMedia?.('(prefers-reduced-motion:reduce)').matches);
const cAF=(i:number)=>{ if (i&&W?.cancelAnimationFrame) W.cancelAnimationFrame(i); };
const rAF=(f:FrameRequestCallback)=>(W?.requestAnimationFrame?W.requestAnimationFrame(f):W!.setTimeout(()=>f(Date.now()),16));
const st=(f:()=>void,ms:number)=>W!.setTimeout(f,ms);

function isPromiseLike(v: unknown): v is PromiseLike<unknown> {
  return (typeof v==='object'||typeof v==='function')&&v!==null&&'then' in v&&typeof v.then==='function';
}

function isHiddenDoc(): boolean {
  return typeof document!=='undefined'&&Boolean(document.hidden);
}

export function attachSlidingIndicator(c: El, sel: string, cls='active'): () => void {
  if (!c||!W) return N;
  c.classList.add('lg-sliding-host');
  const p=c.querySelector<HTMLElement>(':scope>.lg-sliding-pill')??document.createElement('span');
  p.className='lg-sliding-pill'; p.ariaHidden='true';
  let raf=0, disposed=false, hasPlaced=false, pendingAnim=false;
  let lastActive: HTMLElement|null=null, lastGoal='', pillAnim: Animation|null=null;
  const roContainer=typeof ResizeObserver!=='undefined'?new ResizeObserver(()=>go(false)):null;
  const roItem=typeof ResizeObserver!=='undefined'?new ResizeObserver(()=>go(false)):null;
  const sync=()=>{
    raf=0;
    if (disposed||!c.isConnected) return;
    if (!p.parentNode) c.prepend(p);
    const a=c.querySelector<HTMLElement>(`${sel}.${cls}`);
    const ar=a&&!a.hidden?a.getBoundingClientRect():null;
    if (!ar||!ar.width||!ar.height) {
      pillAnim?.cancel(); pillAnim=null;
      p.style.opacity='0'; lastGoal=''; lastActive=null; hasPlaced=false; pendingAnim=false;
      roItem?.disconnect();
      return;
    }
    const cr=c.getBoundingClientRect();
    const x=ar.left-cr.left-(c.clientLeft||0)+(c.scrollLeft||0);
    const y=ar.top-cr.top-(c.clientTop||0)+(c.scrollTop||0);
    const goal=`${x},${y},${ar.width},${ar.height}`;
    const activeChanged=a!==lastActive;
    if (activeChanged) { roItem?.disconnect(); if (a) roItem?.observe(a); }
    lastActive=a;
    if (goal===lastGoal) { pendingAnim=false; return; }
    const shouldAnim=pendingAnim&&activeChanged&&hasPlaced&&!rm()&&typeof p.animate==='function';
    pendingAnim=false;
    const oldRect=shouldAnim?p.getBoundingClientRect():null;
    pillAnim?.cancel(); pillAnim=null;
    p.style.opacity='1';
    p.style.width=`${ar.width}px`;
    p.style.height=`${ar.height}px`;
    p.style.transform=`translate(${x}px,${y}px)`;
    lastGoal=goal; hasPlaced=true;
    if (shouldAnim&&oldRect&&oldRect.width>0&&oldRect.height>0) {
      const ox=oldRect.left-cr.left-(c.clientLeft||0)+(c.scrollLeft||0);
      const oy=oldRect.top-cr.top-(c.clientTop||0)+(c.scrollTop||0);
      const dx=x-ox, stretch=Math.min(18,Math.abs(dx)*0.22);
      const midX=dx>=0?ox+dx*0.32:x+Math.abs(dx)*0.18;
      const midY=(oy+y)*0.5;
      const midW=Math.max(oldRect.width,ar.width)+stretch;
      pillAnim=p.animate(
        [
          { transform:`translate(${ox}px,${oy}px)`, width:`${oldRect.width}px`, height:`${oldRect.height}px` },
          { transform:`translate(${midX}px,${midY}px)`, width:`${midW}px`, height:`${(oldRect.height+ar.height)*0.5}px`, offset:0.38 },
          { transform:`translate(${x}px,${y}px)`, width:`${ar.width}px`, height:`${ar.height}px` },
        ],
        { duration: 320, easing: 'cubic-bezier(.34,1.38,.64,1)' },
      );
    }
  };
  const go=(animateMove:boolean)=>{
    if (disposed) return;
    if (animateMove) pendingAnim=true;
    if (!raf) raf=rAF(sync);
  };
  const onScroll=()=>go(false);
  const mo=typeof MutationObserver!=='undefined'
    ? new MutationObserver(()=>go(true))
    : null;
  roContainer?.observe(c);
  mo?.observe(c,{childList:true,subtree:true,attributes:true,attributeFilter:['class','hidden','aria-pressed','aria-current']});
  c.addEventListener('scroll',onScroll,{passive:true});
  const rmQuery=typeof W.matchMedia==='function'?W.matchMedia('(prefers-reduced-motion:reduce)'):null;
  const onRm=()=>{ if (rm()) { pillAnim?.cancel(); pillAnim=null; go(false); } };
  rmQuery?.addEventListener?.('change',onRm);
  if (typeof document!=='undefined'&&document.fonts?.ready) {
    void document.fonts.ready.then(()=>{ if (!disposed&&c.isConnected) go(false); });
  }
  go(false);
  return ()=>{
    disposed=true; cAF(raf); raf=0;
    pillAnim?.cancel(); pillAnim=null;
    roContainer?.disconnect(); roItem?.disconnect(); mo?.disconnect();
    c.removeEventListener('scroll',onScroll);
    rmQuery?.removeEventListener?.('change',onRm);
    p.remove();
  };
}

export function attachHoldToConfirm(
  b: HTMLButtonElement|null,
  opt: { durationMs?: number; holdLabel?: string; onConfirm: () => void|Promise<void> },
): () => void {
  if (!b||!W) return N;
  const dur=opt.durationMs??700, msg=opt.holdLabel??'长按以确认', fn=opt.onConfirm, cl=b.classList, ds=b.dataset;
  cl.add('lg-hold-btn'); b.style.setProperty('--lg-hold-ms',`${dur}ms`);
  let tm=0, tt=0, fired=false, busy=false, disposed=false;
  let method: ''|'pointer'|'key'='', activeId: number|string|null=null;
  const by=()=>ds.holdBypass==='1';
  const showTip=(txt:string)=>{ ds.holdTip=txt; cT(tt); tt=st(()=>{ delete ds.holdTip; },1300); };
  const cancel=(showHint=false)=>{
    const was=tm>0;
    if (tm) { cT(tm); tm=0; }
    method=''; activeId=null;
    cl.remove('is-holding');
    if (was) { cT(tt); delete ds.holdTip; }
    if (showHint&&was&&!disposed&&b.isConnected&&!b.disabled) showTip(msg);
  };
  const start=(src:'pointer'|'key', id:number|string)=>{
    if (disposed||busy||tm>0||by()||!b.isConnected||b.disabled||isHiddenDoc()) return;
    fired=false; method=src; activeId=id;
    cl.add('is-holding');
    cT(tt); ds.holdTip='松开取消';
    tm=st(()=>{
      tm=0; method=''; activeId=null; cl.remove('is-holding'); cT(tt); delete ds.holdTip;
      if (disposed||busy||!b.isConnected||b.disabled||isHiddenDoc()) return;
      fired=true; busy=true;
      const done=()=>{
        busy=false;
        if (!disposed&&b.isConnected) { cl.remove('is-hold-confirmed'); void b.offsetWidth; cl.add('is-hold-confirmed'); }
      };
      try {
        const res=fn();
        if (isPromiseLike(res)) {
          void Promise.resolve(res).then(done,()=>{ busy=false; });
        } else {
          done();
        }
      } catch (err) {
        busy=false;
        throw err;
      }
    },dur);
  };
  const ac=new AbortController(), sg={signal:ac.signal};
  const kd=(e:KeyboardEvent)=>{
    if ((e.key===' '||e.key==='Enter')&&!by()) {
      e.preventDefault();
      if (!e.repeat) start('key',e.key);
    }
  };
  b.addEventListener('pointerdown',e=>{
    if (e.button===0&&(e.isPrimary===undefined||e.isPrimary)&&!by()) start('pointer',e.pointerId);
  },sg);
  b.addEventListener('pointermove',e=>{
    if (method!=='pointer'||e.pointerId!==activeId) return;
    if (typeof document!=='undefined'&&typeof document.elementFromPoint==='function') {
      const hit=document.elementFromPoint(e.clientX,e.clientY);
      if (hit!==null&&hit!==b&&!b.contains(hit)) { cancel(true); return; }
    }
    if (typeof b.getBoundingClientRect==='function') {
      const r=b.getBoundingClientRect();
      if (r.width>0&&r.height>0&&(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)) cancel(true);
    }
  },sg);
  ['pointerup','pointerleave','pointercancel','lostpointercapture'].forEach(k=>{
    b.addEventListener(k,e=>{
      if (method!=='pointer') return;
      const pid='pointerId' in e&&typeof e.pointerId==='number'?e.pointerId:null;
      if (pid===null||pid===activeId) cancel(true);
    },sg);
  });
  b.addEventListener('keydown',kd,sg);
  b.addEventListener('keyup',e=>{ if (method==='key'&&e.key===activeId) cancel(true); },sg);
  b.addEventListener('blur',()=>cancel(false),sg);
  W.addEventListener?.('blur',()=>cancel(false),sg);
  if (typeof document!=='undefined') {
    document.addEventListener('visibilitychange',()=>{ if (document.hidden) cancel(false); },sg);
    document.addEventListener('keydown',e=>{ if (e.key==='Escape') cancel(true); },sg);
  }
  b.addEventListener('click',e=>{
    if (by()) {
      if (!busy&&!b.disabled) void fn();
      return;
    }
    e.preventDefault(); e.stopImmediatePropagation();
    if (fired) { fired=false; } else { showTip(msg); }
  },sg);
  const mo=typeof MutationObserver!=='undefined'
    ? new MutationObserver(()=>{ if (b.disabled||!b.isConnected) cancel(false); })
    : null;
  if (mo) {
    mo.observe(b,{attributes:true,attributeFilter:['disabled']});
    const host=b.parentNode??(typeof document!=='undefined'?document.body:null);
    if (host) mo.observe(host,{childList:true,subtree:true});
  }
  return ()=>{
    disposed=true; cancel(false); cT(tt); delete ds.holdTip; mo?.disconnect(); ac.abort();
  };
}

const RE=/^([^\d+-]*)([+-]?\d[\d,]*(?:\.\d+)?)(.*)$/, np=(s:string)=>+s.replace(/,/g,'');
export function animateRollingText(el: El, next: string): void {
  if (!el) return;
  const prevEntry=rollMap.get(el);
  const prevTarget=prevEntry?.target??(el.textContent??'');
  const prevVisual=el.textContent??'';
  const gen=(prevEntry?.gen??0)+1;
  if (prevEntry) {
    for (const a of prevEntry.anims) { try { a.cancel(); } catch {} }
    prevEntry.anims=[];
  }
  if (typeof el.getAnimations==='function') {
    try { for (const a of el.getAnimations({subtree:true})) a.cancel(); } catch {}
  }
  const entry: RollEntry={gen,target:next,anims:[]};
  rollMap.set(el,entry);
  el.setAttribute?.('aria-label',next);
  if (prevTarget===next&&prevVisual===next) return;

  const m1=RE.exec(prevVisual), m2=RE.exec(next);
  const canOdo=Boolean(W&&!rm()&&typeof document!=='undefined'&&typeof el.replaceChildren==='function'&&m1&&m2);
  if (!canOdo||!m1||!m2) {
    el.textContent=next;
    return;
  }
  const a=np(m1[2]), z=np(m2[2]);
  if (!Number.isFinite(a+z)||a===z) {
    el.textContent=next;
    return;
  }
  const dir=z>a?1:-1;
  const chars=Array.from(next);
  const animTargets: HTMLElement[]=[];
  const spans=chars.map((ch,idx)=>{
    const sp=document.createElement('span');
    sp.textContent=ch;
    if (/\d/.test(ch)&&prevVisual.at(idx-chars.length)!==ch&&typeof sp.animate==='function') {
      sp.className='lg-odo-ch';
      animTargets.push(sp);
    }
    return sp;
  });
  if (animTargets.length===0) {
    el.textContent=next;
    return;
  }
  el.replaceChildren(...spans);
  for (const sp of animTargets) {
    const anim=sp.animate(
      [
        { transform:`translateY(${dir*0.55}em)`, opacity:0.25 },
        { transform:'translateY(0)', opacity:1 },
      ],
      { duration:200, easing:'cubic-bezier(.2,.87,.25,1)' },
    );
    entry.anims.push(anim);
  }
  const finished=entry.anims.map(an=>an.finished).filter(Boolean);
  if (finished.length>0) {
    void Promise.allSettled(finished).then(()=>{
      if (rollMap.get(el)?.gen===gen&&el.isConnected&&el.textContent===next) {
        el.textContent=next;
      }
    });
  }
}

function makeCheckSvg(): SVGSVGElement {
  const ns='http://www.w3.org/2000/svg';
  const s=document.createElementNS(ns,'svg');
  s.setAttribute('viewBox','0 0 16 16');
  s.setAttribute('width','16');
  s.setAttribute('height','16');
  s.setAttribute('fill','none');
  s.setAttribute('stroke','currentColor');
  s.setAttribute('stroke-width','1.5');
  s.setAttribute('stroke-linecap','round');
  s.setAttribute('stroke-linejoin','round');
  s.setAttribute('aria-hidden','true');
  const p=document.createElementNS(ns,'path');
  p.setAttribute('d','m3 8.5 3.5 3.5 6.5-7');
  s.appendChild(p);
  return s;
}

function restoreCopySlot(b: HTMLElement): void {
  const slot=typeof b.querySelector==='function'?b.querySelector<HTMLElement>('.lg-copy-ico'):null;
  if (!slot) return;
  const orig=iconMap.get(slot);
  if (orig&&typeof slot.replaceChildren==='function') {
    slot.replaceChildren(...orig.map(n=>n.cloneNode(true)));
  }
}

export function flashCopySuccess(b: El, ms=1400): void {
  if (!b||!W) return;
  cT(ct.get(b));
  const l=b.classList;
  l.remove('is-copy-ok');
  const slot=typeof b.querySelector==='function'?b.querySelector<HTMLElement>('.lg-copy-ico'):null;
  if (slot&&typeof document!=='undefined'&&typeof slot.replaceChildren==='function') {
    if (!iconMap.has(slot)) iconMap.set(slot,Array.from(slot.childNodes,n=>n.cloneNode(true)));
    const origWrap=document.createElement('span');
    origWrap.className='lg-cp-orig';
    for (const n of iconMap.get(slot) ?? []) origWrap.appendChild(n.cloneNode(true));
    const okWrap=document.createElement('span');
    okWrap.className='lg-cp-ok';
    okWrap.appendChild(makeCheckSvg());
    slot.replaceChildren(origWrap,okWrap);
  }
  void b.offsetWidth;
  l.add('is-copy-ok');
  ct.set(b,st(()=>{
    l.remove('is-copy-ok');
    restoreCopySlot(b);
    ct.delete(b);
  },ms));
}

export function bindGroupKeyNav(host: Element | null, selector: string, vertical = false): void {
  host?.addEventListener('keydown', (ev) => {
    if (!(ev instanceof KeyboardEvent)) return;
    const target = ev.target instanceof HTMLButtonElement ? ev.target : null;
    if (!target) return;
    const items = Array.from(host.querySelectorAll<HTMLButtonElement>(selector)).filter((b) => !b.hidden && !b.disabled);
    const idx = items.indexOf(target);
    if (idx < 0 || items.length === 0) return;
    const prevKey = vertical ? 'ArrowUp' : 'ArrowLeft';
    const nextKey = vertical ? 'ArrowDown' : 'ArrowRight';
    const n = items.length;
    const nextIdx =
      ev.key === 'Home'
        ? 0
        : ev.key === 'End'
          ? n - 1
          : ev.key === prevKey
            ? (idx + n - 1) % n
            : ev.key === nextKey
              ? (idx + 1) % n
              : -1;
    if (nextIdx < 0) return;
    ev.preventDefault();
    items[nextIdx].focus();
    items[nextIdx].click();
  });
}
