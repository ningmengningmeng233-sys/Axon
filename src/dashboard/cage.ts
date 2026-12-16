import {
  ipc,
  isTauriRuntime,
  type CageEnvironmentState,
  type CageNetworkState,
  type CageView,
} from '../shared/ipc.ts';

export interface DashboardCageController {
  setActive(active: boolean): void;
  dispose(): void;
}

export interface CageSectionOptions {
  enableP1?: boolean;
  now?: () => number;
}

const p1Compiled =
  typeof __FUSION_ENABLE_P1__ === 'boolean'
    ? __FUSION_ENABLE_P1__
    : !import.meta.env ||
      (import.meta.env.VITE_ENABLE_P1 !== false &&
        import.meta.env.VITE_ENABLE_P1 !== '0' &&
        import.meta.env.VITE_FUSION_TIER !== 'L1' &&
        import.meta.env.VITE_FUSION_TIER !== 'L2');

const CLS: Record<string, string> = { o: 'ok', w: 'warn', e: 'err', m: 'muted' };
const ENV: Record<CageEnvironmentState, string> = {
  unknown: 'm暂时无法验证',
  unavailable: 'e本机后台暂不可用',
  locked: 'w账号已锁定（请到原应用解锁）',
  missing: 'w账号尚未配置（请到原应用设置）',
  action_required: 'w请到原应用处理',
  stopped: 'm本机后台未运行',
  starting: 'm正在启动',
  running: 'o运行中',
};
const NET: Record<CageNetworkState, string> = {
  unknown: 'm暂时无法验证',
  paused: 'w已暂停',
  checking: 'w检查中',
  closed: 'm未放行',
  fault: 'e策略异常（请到原应用处理）',
  reported_open: 'o原应用报告网络已放行',
};
const EXPIRED_MSG = '放行状态已到期，已自动撤下绿灯，请重新读取';

export function isCageReportedOpen(view: CageView | null, nowMs = Date.now()): boolean {
  return Boolean(view && view.network === 'reported_open' && view.expiresAt !== null && view.expiresAt > nowMs);
}

export function computeCageOpenRemainingMs(view: CageView | null, nowMs = Date.now()): number {
  return view && view.network === 'reported_open' && view.expiresAt !== null
    ? Math.max(0, view.expiresAt - nowMs)
    : 0;
}

export function createDashboardCageSection(
  host: HTMLElement,
  opts: CageSectionOptions = {},
): DashboardCageController {
  if (!p1Compiled) {
    return { setActive() {}, dispose() {} };
  }
  const p1On = p1Compiled && (opts.enableP1 ?? true);
  const nowFn = opts.now ?? (() => Date.now());
  let disposed = false, active = false, checked = false, candidate = false, open = false, busy = false;
  let seq = 0, view: CageView | null = null, msg = '';
  let timer: ReturnType<typeof setTimeout> | null = null;

  const clearTimer = () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };

  const reset = () => {
    clearTimer();
    seq += 1;
    view = null;
    msg = '';
  };

  const tag = (packed: string, prefix = '') =>
    `<span class="fp-tg ${CLS[packed[0]] ?? 'muted'}">${prefix}${packed.slice(1)}</span>`;

  const render = () => {
    if (disposed) return;
    if (!p1On || !candidate) {
      host.hidden = true;
      host.replaceChildren();
      return;
    }
    host.hidden = false;
    const isOpen = isCageReportedOpen(view, nowFn());
    const netKey: CageNetworkState = view?.network === 'reported_open' && !isOpen ? 'closed' : (view?.network ?? 'unknown');
    host.innerHTML = `<details class="dash-panel-card fp-det cage-card"${open ? ' open' : ''}><summary class="wq-r"><span>本机环境状态（只读）</span>${isOpen ? tag(NET.reported_open) : '<span class="cage-m">按需读取</span>'}</summary><div class="fp-s"><div class="wq-r"><span class="cage-m">仅点击时读取一次，不轮询、不存盘</span><button class="dash-mini-btn" type="button" data-cage-read${busy ? ' disabled' : ''}>${busy ? '读取中…' : '读取本机状态'}</button></div>${view ? `<div class="wq-r">${tag(ENV[view.environment], '环境：')}${tag(NET[netKey])}</div>` : ''}${msg ? `<div class="cage-m">${msg}</div>` : ''}</div></details>`;
    const det = host.querySelector('details');
    if (det) det.ontoggle = () => { open = det.open; };
  };

  const probe = async () => {
    if (!p1On || checked || disposed || !isTauriRuntime()) return;
    checked = true;
    try {
      candidate = (await ipc.cageCandidate()) === true;
    } catch {
      candidate = false;
    }
    if (!disposed) render();
  };

  const readOnce = async () => {
    if (!p1On || !candidate || busy || disposed || !active || document.hidden || !isTauriRuntime()) return;
    clearTimer();
    busy = true;
    open = true;
    msg = '';
    const mySeq = ++seq;
    render();
    try {
      const next = await ipc.cageStatusOnce();
      if (disposed || mySeq !== seq || !active || document.hidden) return;
      const rem = computeCageOpenRemainingMs(next, nowFn());
      if (next.network === 'reported_open' && rem <= 0) {
        view = { ...next, network: 'closed', expiresAt: null };
        msg = EXPIRED_MSG;
      } else {
        view = next;
        if (rem > 0) {
          timer = setTimeout(() => {
            timer = null;
            if (disposed || mySeq !== seq || !view) return;
            view = { ...view, network: 'closed', expiresAt: null };
            msg = EXPIRED_MSG;
            render();
          }, rem);
        }
      }
    } catch (e) {
      if (disposed || mySeq !== seq || !active || document.hidden) return;
      const code = typeof e === 'object' && e !== null && 'code' in e ? (e as { code?: string }).code : '';
      msg = code === 'BUSY' ? '正在读取中，请稍候' : '暂时无法验证，请到原应用处理';
      view = null;
    } finally {
      if (!disposed) {
        busy = false;
        render();
      }
    }
  };

  host.onclick = (ev) => {
    if (ev.target instanceof Element && ev.target.closest('[data-cage-read]')) void readOnce();
  };

  const onVis = () => {
    if (disposed) return;
    if (document.hidden) reset();
    else if (active) void probe();
    render();
  };
  document.addEventListener('visibilitychange', onVis);
  render();

  return {
    setActive(next) {
      const eff = Boolean(next && !document.hidden);
      if (eff === active) return;
      active = eff;
      if (!active) reset();
      else void probe();
      render();
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      reset();
      document.removeEventListener('visibilitychange', onVis);
      host.onclick = null;
      host.replaceChildren();
    },
  };
}
