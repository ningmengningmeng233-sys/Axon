import { isTauriRuntime, listenEvent, TAURI_EVENTS } from '../ipc.ts';

export type Locale = 'zh-CN' | 'en';
export const LOCALE_STORAGE_KEY = 'axon.v2.locale';
export type LocalePattern = readonly [RegExp, string | ((...args: string[]) => string)];

const CJK = /[\u3400-\u9fff\uf900-\ufaff]/;
const SKIP = new Set(['SCRIPT', 'STYLE', 'SVG', 'CODE', 'PRE']);
const ATTRS = ['placeholder', 'title', 'aria-label', 'alt'] as const;
const PM: Readonly<Record<string, string>> = { '：': ': ', '，': ', ', '。': '.', '！': '!', '？': '?', '；': '; ', '、': ', ', '…': '...', ' ｜ ': ' | ' };
const SEPS = ['\n', ' · ', ' ｜ ', ' | ', ' / ', ' — ', '；', '，', '：'] as const;
const mp = (s: string) => s.replace(/[：，。！？；、…]/g, (c) => PM[c] ?? c);

interface Pair { zh: string; en: string; }

export const normalizeLocale = (r?: string | null): Locale => (r === 'en' ? 'en' : 'zh-CN');
const stored = (): Locale => {
  try { return typeof localStorage < 'u' && localStorage.getItem(LOCALE_STORAGE_KEY) === 'en' ? 'en' : 'zh-CN'; }
  catch { return 'zh-CN'; }
};

let cur: Locale = stored();
let dict: Readonly<Record<string, string>> | null = null;
let pats: ReadonlyArray<LocalePattern> | null = null;
let loadP: Promise<void> | null = null;
let ttl: Pair | null = null;
let obs: MutationObserver | null = null;
let unsub: (() => void) | null = null;
let qd = false, busy = false, inited = false;
const subs = new Set<(l: Locale) => void>();
const tMap = new WeakMap<Node, Pair>();
const aMap = new WeakMap<Element, Record<string, Pair | undefined>>();
const dirty = new Set<Node>();

export const getLocale = (): Locale => cur;
export const onLocaleChange = (cb: (locale: Locale) => void): (() => void) => (subs.add(cb), () => { subs.delete(cb); });

export function ensureLocaleLoaded(locale: Locale): Promise<void> {
  if (locale !== 'en' || dict) return Promise.resolve();
  return (loadP ??= import('./en.ts').then((m) => { dict = m.EN_DICT; pats = m.EN_PATTERNS; }).catch((e) => { loadP = null; throw e; }));
}

function tr(raw: string, d: number): string {
  if (!raw || !dict || !CJK.test(raw) || d > 5) return raw;
  if (dict[raw] !== undefined) return dict[raw];
  const s = raw.replace(/\s+/g, ' ').trim();
  if (dict[s] !== undefined) return dict[s];
  if (pats) {
    for (const [re, rep] of pats) {
      const m = re.exec(s);
      if (!m) continue;
      const g = m.slice(1).map((x) => (x && x !== s && CJK.test(x) ? tr(x, d + 1) : (x ?? '')));
      const o = typeof rep === 'string' ? rep.replace(/\$(\d+)/g, (_, i: string) => g[Number(i) - 1] ?? '') : rep(m[0], ...g);
      if (o !== s) return CJK.test(o) ? tr(o, d + 1) : o;
    }
  }
  for (const sep of SEPS) {
    if (s.includes(sep) && !s.startsWith(sep)) {
      const ps = s.split(sep), ts = ps.map((p) => tr(p.trim(), d + 1));
      if (ts.some((p, i) => p !== ps[i].trim())) return ts.join(PM[sep] ?? sep);
    }
  }
  const pr = /^(.+?)\s*(?:（([^（）]+)）|\(([^()]+)\))$/.exec(s);
  if (pr) {
    const a = pr[1].trim(), b = (pr[2] ?? pr[3]).trim(), ta = tr(a, d + 1), tb = tr(b, d + 1);
    if (ta !== a || tb !== b) return `${ta} (${tb})`;
  }
  const ld = /^([●•·←→↑↓⇧▫⇩+\-—：:，,\s]+)(.+)$/.exec(s);
  if (ld && CJK.test(ld[2])) { const b = tr(ld[2], d + 1); if (b !== ld[2]) return mp(ld[1]) + b; }
  const tl = /^(.+?)([\s▾▴›‹↗↘*…：:。！!？?]+)$/.exec(s);
  if (tl && CJK.test(tl[1])) { const b = tr(tl[1], d + 1); if (b !== tl[1]) return b + mp(tl[2]); }
  return s;
}

export function translateText(text: string, locale: Locale = cur): string {
  if (locale !== 'en' || !text || !dict || !CJK.test(text)) return text;
  const l = /^\s*/.exec(text)?.[0] ?? '', r = /\s*$/.exec(text)?.[0] ?? '';
  const b = text.slice(l.length, text.length - r.length), o = b ? tr(b, 0) : b;
  return o === b ? text : l + o + r;
}

export function t(zhText: string, params?: Record<string, string | number>): string {
  const base = cur === 'en' ? translateText(zhText, 'en') : zhText;
  return params ? base.replace(/\{(\w+)\}/g, (m, k: string) => {
    const v = params[k];
    return v === undefined ? m : (cur === 'en' && typeof v === 'string' ? translateText(v, 'en') : String(v));
  }) : base;
}

export function applyDomLocale(root?: ParentNode): void {
  const doc = typeof document < 'u' ? document : undefined;
  const tgt = (root ?? doc) as (Node & { title?: string; body?: Node | null; documentElement?: Element | null; querySelectorAll?: (s: string) => Iterable<HTMLElement> }) | undefined;
  if (!tgt || busy || (cur === 'en' && !dict)) return;
  const en = cur === 'en';
  busy = true;
  try {
    if (typeof tgt.title === 'string') {
      if (en) {
        if (ttl?.en !== tgt.title && CJK.test(tgt.title)) { const n = translateText(tgt.title, 'en'); if (n !== tgt.title) { ttl = { zh: tgt.title, en: n }; tgt.title = n; } }
      } else if (ttl) { if (tgt.title === ttl.en) tgt.title = ttl.zh; ttl = null; }
    }
    if (en && isTauriRuntime() && doc && tgt.querySelectorAll) {
      for (const b of tgt.querySelectorAll('.brand-mark,.dash-title')) {
        if (!b.querySelector?.('[data-i18n-brand]')) { const sp = doc.createElement('span'); sp.hidden = true; sp.setAttribute('data-i18n-skip', '1'); sp.setAttribute('data-i18n-brand', '1'); sp.textContent = '智枢'; b.appendChild(sp); }
      }
    }
    const st: Node[] = [tgt.nodeType === 9 ? (tgt.body ?? tgt.documentElement ?? tgt) : tgt];
    while (st.length) {
      const nd = st.pop()!;
      if (nd.nodeType === 3) {
        const v = nd.nodeValue ?? '', p = tMap.get(nd);
        if (en) { if (p?.en !== v && CJK.test(v)) { const n = translateText(v, 'en'); if (n !== v) { tMap.set(nd, { zh: v, en: n }); nd.nodeValue = n; } } }
        else if (p) { if (v === p.en) nd.nodeValue = p.zh; tMap.delete(nd); }
      } else if (nd.nodeType === 1) {
        const el = nd as Element, tag = (el.tagName || '').toUpperCase();
        if (SKIP.has(tag) || el.getAttribute?.('data-i18n-skip') != null) continue;
        if (en) {
          for (const a of ATTRS) {
            const v = el.getAttribute?.(a);
            if (!v) continue;
            let m = aMap.get(el);
            if (m?.[a]?.en !== v && CJK.test(v)) { const n = translateText(v, 'en'); if (n !== v) { if (!m) aMap.set(el, (m = {})); m[a] = { zh: v, en: n }; el.setAttribute(a, n); } }
          }
        } else { const m = aMap.get(el); if (m) { for (const a of ATTRS) { const p = m[a]; if (p && el.getAttribute?.(a) === p.en) el.setAttribute(a, p.zh); } aMap.delete(el); } }
        if (tag === 'TEXTAREA' || tag === 'INPUT') continue;
        const ks = el.childNodes?.length ? el.childNodes : ((el as unknown as { children?: ArrayLike<Node> }).children ?? []);
        for (let i = ks.length - 1; i >= 0; i--) st.push(ks[i]);
      }
    }
    if (!en && tgt.querySelectorAll) for (const sp of tgt.querySelectorAll('[data-i18n-brand]')) sp.remove();
  } finally { busy = false; }
}

function syncObs(): void {
  if (cur !== 'en' || !dict || typeof MutationObserver > 'u' || typeof document > 'u' || !document.documentElement) { obs?.disconnect(); obs = null; dirty.clear(); return; }
  if (obs) return;
  obs = new MutationObserver((ms) => {
    if (busy || cur !== 'en') return;
    for (const m of ms) dirty.add(m.target);
    if (!qd) { qd = true; queueMicrotask(() => { qd = false; if (cur !== 'en') return void dirty.clear(); const b = Array.from(dirty); dirty.clear(); for (const n of b) applyDomLocale((n.nodeType === 3 ? n.parentNode : n) as ParentNode | undefined); }); }
  });
  obs.observe(document.documentElement, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: [...ATTRS] });
}

export async function setLocale(locale: Locale): Promise<void> {
  const next = normalizeLocale(locale);
  if (next === 'en') await ensureLocaleLoaded('en');
  cur = next;
  try { if (typeof localStorage < 'u') localStorage.setItem(LOCALE_STORAGE_KEY, next); } catch {}
  if (typeof document < 'u') { if (document.documentElement) document.documentElement.lang = next; syncObs(); applyDomLocale(document); }
  for (const cb of subs) { try { cb(next); } catch {} }
}

export function syncConfigLocale(raw?: string | null): void {
  if (raw) { const l = normalizeLocale(raw); if (l !== cur) setLocale(l).catch(() => {}); }
}

export async function initWindowLocale(initialLocale?: Locale): Promise<void> {
  const tgt = initialLocale ? normalizeLocale(initialLocale) : stored();
  if (tgt === 'en' || cur !== tgt) await setLocale(tgt);
  else if (typeof document < 'u' && document.documentElement) document.documentElement.lang = 'zh-CN';
  if (inited || typeof window > 'u') return;
  inited = true;
  const onSt = (e: StorageEvent) => { if (e.key === LOCALE_STORAGE_KEY && e.newValue) syncConfigLocale(e.newValue); };
  window.addEventListener('storage', onSt);
  listenEvent<unknown>(TAURI_EVENTS.LOCALE_CHANGED, (p) => {
    syncConfigLocale(typeof p === 'string' ? p : (p && typeof p === 'object' ? ((p as { ui_locale?: string; locale?: string }).ui_locale ?? (p as { locale?: string }).locale) : null));
  }).then((fn) => { unsub = fn; }).catch(() => {});
  window.addEventListener('beforeunload', () => {
    obs?.disconnect(); obs = null; window.removeEventListener('storage', onSt);
    if (unsub) { try { unsub(); } catch {} unsub = null; }
    inited = false;
  }, { once: true });
}
