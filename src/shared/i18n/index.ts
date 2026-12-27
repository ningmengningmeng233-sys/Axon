import { isTauriRuntime, listenEvent, TAURI_EVENTS } from '../ipc.ts';

export type Locale = 'zh-CN' | 'en';
export const LOCALE_STORAGE_KEY = 'axon.v2.locale';
export const LOCALE_ERROR_EVENT = 'axon:locale-error';
export type LocalePattern = readonly [RegExp, string | ((...args: string[]) => string)];
export interface EnLocaleModule { readonly EN_DICT: Readonly<Record<string, string>>; readonly EN_PATTERNS: ReadonlyArray<LocalePattern>; }

const CJK = /[\u3400-\u9fff\uf900-\ufaff]/, SKIP = new Set(['SCRIPT', 'STYLE', 'SVG', 'CODE', 'PRE']), SKIP_CLS = /(?:^|\s)(?:ws-name|code-box|log-box)(?:\s|$)/;
const ATTRS = ['placeholder', 'title', 'aria-label', 'alt'] as const, SEPS = ['\n', ' · ', ' ｜ ', ' | ', ' / ', ' — ', '；', '，', '：'] as const;
const PM: Readonly<Record<string, string>> = { '：': ': ', '，': ', ', '。': '.', '！': '!', '？': '?', '；': '; ', '、': ', ', '…': '...', ' ｜ ': ' | ' };
const mp = (s: string) => s.replace(/[：，。！？；、…]/g, (c) => PM[c] ?? c);
interface Pair { zh: string; en: string; }
export const normalizeLocale = (r?: string | null): Locale => (r === 'en' ? 'en' : 'zh-CN');
const stored = (): Locale => { try { return typeof localStorage < 'u' && localStorage.getItem(LOCALE_STORAGE_KEY) === 'en' ? 'en' : 'zh-CN'; } catch { return 'zh-CN'; } };

let cur: Locale = stored(), dict: Readonly<Record<string, string>> | null = null, pats: ReadonlyArray<LocalePattern> | null = null;
let loadP: Promise<void> | null = null, loadEn: () => Promise<EnLocaleModule> = () => import('./en.ts');
let ttl: Pair | null = null, obs: MutationObserver | null = null, unsub: (() => void) | null = null, qd = false, busy = false, inited = false;
const subs = new Set<(l: Locale) => void>(), tMap = new WeakMap<Node, Pair>(), aMap = new WeakMap<Element, Record<string, Pair | undefined>>();
const dirty = new Set<Node>(), trCache = new Map<string, string>();

export const getLocale = (): Locale => cur;
export const onLocaleChange = (cb: (locale: Locale) => void): (() => void) => (subs.add(cb), () => { subs.delete(cb); });
export function setLocaleLoaderForTest(fn?: (() => Promise<EnLocaleModule>) | null): void { loadEn = fn ?? (() => import('./en.ts')); dict = null; pats = null; loadP = null; trCache.clear(); }
export function ensureLocaleLoaded(locale: Locale): Promise<void> {
  if (locale !== 'en' || dict) return Promise.resolve();
  return (loadP ??= loadEn().then((m) => { dict = m.EN_DICT; pats = m.EN_PATTERNS; trCache.clear(); }).catch((e) => { loadP = null; throw e; }));
}
const hasHit = (s: string): boolean => Boolean(dict && s && (dict[s] !== undefined || pats?.some(([re]) => re.test(s))));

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
    if (s.includes(sep) && !s.startsWith(sep) && !s.endsWith(sep)) {
      const ps = s.split(sep).map((p) => p.trim());
      if (ps.some((p) => !p)) continue;
      const ts = ps.map((p) => tr(p, d + 1));
      if (!ts.some((p, i) => p !== ps[i])) continue;
      const remCjk = ts.some((p) => CJK.test(p));
      if (((sep === '，' || sep === '；') && remCjk) || (sep === '：' && CJK.test(ts[0]))) continue;
      if (remCjk && !ps.some((p, i) => p.length >= 2 && ts[i] !== p && hasHit(p))) continue;
      return ts.join(PM[sep] ?? sep);
    }
  }
  const pr = /^(.+?)\s*(?:（([^（）]+)）|\(([^()]+)\))$/.exec(s);
  if (pr) {
    const a = pr[1].trim(), b = (pr[2] ?? pr[3]).trim(), ta = tr(a, d + 1), tb = tr(b, d + 1);
    if ((ta !== a && !CJK.test(ta)) || (tb !== b && !CJK.test(tb))) return `${ta} (${tb})`;
  }
  const ld = /^([●•·←→↑↓⇧▫⇩+\-—：:，,\s]+)(.+)$/.exec(s);
  if (ld && CJK.test(ld[2])) { const b = tr(ld[2], d + 1); if (b !== ld[2]) return mp(ld[1]) + b; }
  const tl = /^(.+?)([\s▾▴›‹↗↘*…：:。！!？?]+)$/.exec(s);
  if (tl && CJK.test(tl[1])) { const b = tr(tl[1], d + 1); if (b !== tl[1]) return b + mp(tl[2]); }
  return s;
}

export function translateText(text: string, locale: Locale = cur): string {
  if (locale !== 'en' || !text || !dict || !CJK.test(text)) return text;
  const l = /^\s*/.exec(text)?.[0] ?? '', r = /\s*$/.exec(text)?.[0] ?? '', b = text.slice(l.length, text.length - r.length);
  if (!b) return text;
  let o = trCache.get(b);
  if (o === undefined) {
    o = tr(b, 0);
    if (trCache.size >= 2000) { const k = trCache.keys().next().value; if (k !== undefined) trCache.delete(k); }
    trCache.set(b, o);
  }
  return o === b ? text : l + o + r;
}

export function t(zhText: string, params?: Record<string, string | number>): string {
  const base = cur === 'en' ? translateText(zhText, 'en') : zhText;
  return params ? base.replace(/\{(\w+)\}/g, (m, k: string) => { const v = params[k]; return v === undefined ? m : (cur === 'en' && typeof v === 'string' ? translateText(v, 'en') : String(v)); }) : base;
}
const isSkippedEl = (el: Element): boolean => {
  const tag = (el.tagName || '').toUpperCase(), cls = el.getAttribute?.('class') ?? '';
  return SKIP.has(tag) || el.getAttribute?.('data-i18n-skip') != null || Boolean(cls && SKIP_CLS.test(cls));
};

export function applyDomLocale(root?: ParentNode | null): void {
  if (root === null) return;
  const doc = typeof document < 'u' ? document : undefined;
  const tgt = (root === undefined ? doc : root) as (Node & { isConnected?: boolean; title?: string; body?: Node | null; documentElement?: Element | null; querySelectorAll?: (s: string) => Iterable<HTMLElement> }) | undefined;
  if (!tgt || busy || tgt.isConnected === false || (cur === 'en' && !dict)) return;
  for (let a = tgt.nodeType === 1 ? tgt.parentNode : null; a && a.nodeType === 1; a = a.parentNode) {
    const at = ((a as Element).tagName || '').toUpperCase();
    if (isSkippedEl(a as Element) || at === 'TEXTAREA' || at === 'INPUT') return;
  }
  const en = cur === 'en';
  busy = true;
  try {
    if (typeof tgt.title === 'string') {
      if (en) { if (ttl?.en !== tgt.title && CJK.test(tgt.title)) { const n = translateText(tgt.title, 'en'); if (n !== tgt.title) { ttl = { zh: tgt.title, en: n }; tgt.title = n; } } }
      else if (ttl) { if (tgt.title === ttl.en) tgt.title = ttl.zh; ttl = null; }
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
        if (isSkippedEl(el)) continue;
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
export const hydrateDom = applyDomLocale;

function syncObs(): void {
  if (cur !== 'en' || !dict || typeof MutationObserver > 'u' || typeof document > 'u' || !document.documentElement) { obs?.disconnect(); obs = null; dirty.clear(); return; }
  if (obs) return;
  obs = new MutationObserver((ms) => {
    if (busy || cur !== 'en') return;
    for (const m of ms) { if (m.type === 'characterData') { const p = m.target.parentNode; if (!p) continue; dirty.add(p); } else dirty.add(m.target); }
    if (!qd && dirty.size) { qd = true; queueMicrotask(() => { qd = false; if (cur !== 'en') return void dirty.clear(); const b = Array.from(dirty); dirty.clear(); for (const n of b) { const p = n.nodeType === 3 ? n.parentNode : n; if (p) applyDomLocale(p as ParentNode); } }); }
  });
  obs.observe(document.documentElement, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: [...ATTRS] });
}
function commitLocale(next: Locale): void {
  cur = next; trCache.clear();
  try { if (typeof localStorage < 'u') localStorage.setItem(LOCALE_STORAGE_KEY, next); } catch {}
  if (typeof document < 'u') { if (document.documentElement) document.documentElement.lang = next; syncObs(); applyDomLocale(document); }
  for (const cb of subs) { try { cb(next); } catch {} }
}
export async function setLocale(locale: Locale): Promise<void> {
  const next = normalizeLocale(locale);
  if (next === 'en') {
    try { await ensureLocaleLoaded('en'); }
    catch (e) { commitLocale('zh-CN'); try { if (typeof window < 'u' && typeof CustomEvent < 'u') window.dispatchEvent(new CustomEvent(LOCALE_ERROR_EVENT, { detail: { locale: 'en', error: e instanceof Error ? e.message : String(e) } })); } catch {} return; }
  }
  commitLocale(next);
}
export function syncConfigLocale(raw?: string | null): void { if (raw) { const l = normalizeLocale(raw); if (l !== cur || (l === 'en' && !dict)) void setLocale(l); } }
export async function initWindowLocale(initialLocale?: Locale): Promise<void> {
  const tgt = initialLocale ? normalizeLocale(initialLocale) : stored();
  if (tgt === 'en' || cur !== tgt) await setLocale(tgt);
  else if (typeof document < 'u' && document.documentElement) document.documentElement.lang = 'zh-CN';
  if (inited || typeof window > 'u') return;
  inited = true;
  const onSt = (e: StorageEvent) => { if (e.key === LOCALE_STORAGE_KEY && e.newValue) syncConfigLocale(e.newValue); };
  window.addEventListener('storage', onSt);
  listenEvent<unknown>(TAURI_EVENTS.LOCALE_CHANGED, (p) => syncConfigLocale(typeof p === 'string' ? p : (p && typeof p === 'object' ? ((p as { ui_locale?: string; locale?: string }).ui_locale ?? (p as { locale?: string }).locale) : null))).then((fn) => { unsub = fn; }).catch(() => {});
  window.addEventListener('beforeunload', () => { obs?.disconnect(); obs = null; window.removeEventListener('storage', onSt); if (unsub) { try { unsub(); } catch {} unsub = null; } inited = false; }, { once: true });
}
