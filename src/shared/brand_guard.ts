import { isTauriRuntime } from './ipc.ts';

export interface BrandGuardOptions {
  brandSelector?: string;
  expectedTokens?: readonly string[];
}

let installed = false;

export function installBrandGuard(opts: BrandGuardOptions = {}): void {
  if (typeof document === 'undefined' || typeof window === 'undefined') return;
  const isProd = Boolean((import.meta as { env?: { PROD?: boolean } }).env?.PROD);
  if (!isProd || !isTauriRuntime()) return;

  if (!installed) {
    installed = true;
    window.addEventListener(
      'contextmenu',
      (ev) => {
        const target = ev.target;
        if (
          target instanceof HTMLInputElement ||
          target instanceof HTMLTextAreaElement ||
          (target instanceof HTMLElement && target.isContentEditable)
        ) {
          return;
        }
        ev.preventDefault();
      },
      true,
    );

    window.addEventListener(
      'keydown',
      (ev) => {
        const k = ev.key.toUpperCase();
        const ctrl = ev.ctrlKey || ev.metaKey;
        const blocked =
          k === 'F12' ||
          (ev.metaKey && ev.altKey && (k === 'I' || k === 'J' || k === 'C' || k === 'U')) ||
          (ctrl && ev.shiftKey && (k === 'I' || k === 'J' || k === 'C' || k === 'K')) ||
          (ctrl && (k === 'U' || k === 'S' || k === 'P'));
        if (blocked) {
          ev.preventDefault();
          ev.stopPropagation();
        }
      },
      true,
    );
  }

  const { brandSelector, expectedTokens } = opts;
  if (!brandSelector || !expectedTokens || expectedTokens.length === 0) return;

  const verifyBrand = (): boolean => {
    const node = document.querySelector(brandSelector);
    const txt = (node?.textContent || '').trim();
    const valid = Boolean(node) && expectedTokens.every((t) => txt.includes(t));
    if (!valid && document.body) {
      const lock = document.createElement('div');
      lock.style.cssText =
        'position:fixed;inset:0;z-index:999999;display:flex;align-items:center;justify-content:center;padding:20px;background:#0e0e11;color:#f4f4f6;font:600 13px/1.6 system-ui,sans-serif;text-align:center;';
      lock.textContent = '智枢 试验版完整性校验失败：禁止篡改或去除软件标识';
      document.body.replaceChildren(lock);
      return false;
    }
    return true;
  };

  if (verifyBrand() && typeof MutationObserver !== 'undefined') {
    const obs = new MutationObserver(() => {
      if (!verifyBrand()) obs.disconnect();
    });
    obs.observe(document.documentElement, {
      subtree: true,
      childList: true,
      characterData: true,
    });
  }
}
