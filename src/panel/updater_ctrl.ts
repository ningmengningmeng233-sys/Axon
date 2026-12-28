import {
  formatIpcError,
  ipc,
  isTauriRuntime,
  listenEvent,
  TAURI_EVENTS,
  type UpdatePolicy,
  type UpdateStatusDto,
} from '../shared/ipc.ts';
import { byId, domBtn, domEl as mk, evOn } from '../shared/format.ts';
import {
  appearanceCtrl,
  appStore,
  DISMISSED_VER_KEY,
  homeCtrl,
  routerCtrl,
  selectById,
  settingsCtrl,
  toast,
} from './ctx.ts';

export const WHATS_NEW_SEEN_KEY = 'axon.whatsNewSeen';

const normPolicy = (val: UpdatePolicy | string | null | undefined): UpdatePolicy =>
  val === 'auto' || val === 'notify' || val === 'off' ? val : 'notify';

const fmtVer = (ver?: string | null): string => {
  const s = String(ver ?? '').trim();
  return s && !/^v/i.test(s) ? `v${s}` : s;
};

const briefNotes = (notes?: string | null): string => {
  const line = String(notes ?? '').replace(/\s+/g, ' ').trim();
  return line.length > 90 ? `${line.slice(0, 90)}…` : line;
};

const readDismissedVer = (): string | null => {
  try {
    return typeof localStorage !== 'undefined' ? localStorage.getItem(DISMISSED_VER_KEY) : null;
  } catch {
    return null;
  }
};

const saveDismissedVer = (ver: string): void => {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(DISMISSED_VER_KEY, ver);
  } catch {
    // Ignore storage errors in restricted webviews/tests.
  }
};

const readWhatsNewSeen = (): string | null => {
  try {
    return typeof localStorage !== 'undefined' ? localStorage.getItem(WHATS_NEW_SEEN_KEY) : null;
  } catch {
    return null;
  }
};

const saveWhatsNewSeen = (ver: string): void => {
  try {
    if (typeof localStorage !== 'undefined' && ver) localStorage.setItem(WHATS_NEW_SEEN_KEY, ver);
  } catch {
    // Ignore storage errors in restricted webviews/tests.
  }
};

function resolveCurrentVersion(): string {
  if (typeof __APP_VERSION__ === 'string' && __APP_VERSION__.trim()) return __APP_VERSION__.trim();
  const fromStatus = st.lastStatus?.current_version?.trim();
  if (fromStatus) return fromStatus;
  if (typeof document !== 'undefined') {
    const raw = byId('ver-label')?.textContent ?? '';
    const m = raw.match(/(?:^|\bv|\s)(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)\b/i);
    if (m) return m[1];
  }
  return '';
}

function renderWhatsNewCard(force = false): void {
  if (typeof document === 'undefined') return;
  const host = byId('whats-new-card');
  if (!host) return;
  const ver = resolveCurrentVersion();
  if (!force) {
    if (!ver || readWhatsNewSeen() === ver) {
      host.hidden = true;
      return;
    }
    const obModal = byId('onboarding-modal');
    if (obModal && obModal.hidden === false) {
      host.hidden = true;
      return;
    }
  }
  const head = mk('div', 'module-head');
  const left = mk('div', 'module-title-left');
  left.append(mk('span', 'micro-label', '新版功能速达'));
  if (ver) left.append(mk('span', 'module-meta', fmtVer(ver)));
  const dismissBtn = domBtn('mini-link', '知道了', () => {
    if (ver) saveWhatsNewSeen(ver);
    host.hidden = true;
  });
  dismissBtn.id = 'btn-whats-new-dismiss';
  head.append(left, dismissBtn);

  const actions = mk('div', 'whats-new-actions');
  const items: ReadonlyArray<readonly [string, string, () => void]> = [
    ['dreamskin', '梦境换肤 Prism', () => appearanceCtrl.openDreamSkin()],
    ['custom-plan', '添加中转站套餐', () => homeCtrl.openCustomPlanForm()],
    ['webquota', '网页额度中继', () => routerCtrl.goView('webquota')],
    ['fingerprint', '模型验真测速', () => routerCtrl.openDashboard('fingerprint')],
    ['general', '更新与语言设置', () => settingsCtrl.openSetGroup('general')],
  ];
  for (const [id, label, run] of items) {
    const btn = domBtn('whats-new-btn', label, run);
    btn.dataset.whatsNewAct = id;
    actions.append(btn);
  }
  host.replaceChildren(head, actions);
  host.hidden = false;
}

export function openWhatsNewCard(): void {
  renderWhatsNewCard(true);
  byId('whats-new-card')?.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' });
}

const st = {
  initialized: false,
  subscribed: false,
  bootChecked: false,
  busyApply: false,
  busyCheck: false,
  interactive: false,
  bypassDismiss: false,
  lastMode: 'check' as 'check' | 'apply',
  lastStatus: null as UpdateStatusDto | null,
};

function renderUpdateBanner(status: UpdateStatusDto): void {
  st.lastStatus = status;
  if (typeof document === 'undefined') return;
  const host = byId('update-banner');
  if (!host) return;

  const ver = fmtVer(status.latest_version);
  const rawVer = String(status.latest_version ?? '').trim();
  const show = (state: string, ...nodes: HTMLElement[]) => {
    host.dataset.state = state;
    host.replaceChildren(...nodes);
    host.hidden = false;
  };

  if (status.state === 'idle' || status.state === 'checking' || status.state === 'up_to_date') {
    host.hidden = true;
    host.replaceChildren();
    return;
  }

  if (status.state === 'available') {
    if (rawVer && !st.bypassDismiss && readDismissedVer() === rawVer) {
      host.hidden = true;
      return;
    }
    const textWrap = mk('div', 'update-banner-text');
    textWrap.append(mk('strong', undefined, `发现新版本 ${ver || '可用'}`));
    const note = briefNotes(status.notes);
    if (note) textWrap.append(mk('span', 'update-banner-note', note));
    const acts = mk('div', 'update-banner-actions');
    const relUrl = typeof status.release_url === 'string' && /^https:\/\/github\.com\//i.test(status.release_url)
      ? status.release_url
      : null;
    if (status.can_auto_apply === false && relUrl) {
      acts.append(
        domBtn('micro-btn b2', '前往下载新版', () => {
          void ipc.openExternalUrl(relUrl).catch((e) => toast(formatIpcError(e)));
        }),
      );
    } else {
      acts.append(
        domBtn('micro-btn b2', st.busyApply ? '正在升级…' : '一键升级', () => void runApplyUpdate(), st.busyApply),
      );
    }
    acts.append(
      domBtn('micro-btn', '稍后', () => {
        if (rawVer) saveDismissedVer(rawVer);
        st.bypassDismiss = false;
        host.hidden = true;
      }),
    );
    show(status.state, textWrap, acts);
    return;
  }

  if (status.state === 'downloading' || status.state === 'verifying' || status.state === 'ready') {
    const pct =
      status.progress_pct != null && Number.isFinite(status.progress_pct)
        ? Math.max(0, Math.min(100, Math.round(status.progress_pct)))
        : null;
    const msg =
      status.state === 'downloading'
        ? `正在下载新版本${ver ? ` ${ver}` : ''}${pct != null ? `（${pct}%）` : '…'}`
        : status.state === 'verifying'
          ? '正在校验签名与安装包完整性…'
          : `新版本${ver ? ` ${ver}` : ''}已就绪，正在重启应用…`;
    const textWrap = mk('div', 'update-banner-text');
    const bar = mk('div', 'update-banner-progress');
    const fill = mk('i');
    fill.style.width = `${status.state === 'downloading' ? (pct ?? 18) : 100}%`;
    bar.append(fill);
    textWrap.append(mk('span', undefined, msg), bar);
    show(status.state, textWrap);
    return;
  }

  if (status.state === 'rolled_back') {
    const detail = status.error ? `：${formatIpcError(status.error)}` : '，原有数据未受影响';
    const textWrap = mk('div', 'update-banner-text');
    textWrap.append(
      mk('strong', undefined, '已自动回滚'),
      mk('span', 'update-banner-note', `新版本启动未通过自检，已恢复到可用版本${detail}`),
    );
    const acts = mk('div', 'update-banner-actions');
    acts.append(domBtn('micro-btn', '知道了', () => { host.hidden = true; }));
    show(status.state, textWrap, acts);
    return;
  }

  if (status.state === 'rollback_failed') {
    const detail = status.error ? `（${formatIpcError(status.error)}）` : '';
    const textWrap = mk('div', 'update-banner-text');
    textWrap.append(
      mk('strong', undefined, '自动回滚失败，请手动恢复'),
      mk('span', 'update-banner-note', `新版本启动未通过自检且自动回滚未成功${detail}。请关闭智枢后将目录中的 Axon.exe.old 改名为 Axon.exe（data/ 数据不受影响）。`),
    );
    const acts = mk('div', 'update-banner-actions');
    acts.append(domBtn('micro-btn', '知道了', () => { host.hidden = true; }));
    show(status.state, textWrap, acts);
    return;
  }

  if (!st.interactive) {
    host.hidden = true;
    return;
  }
  const textWrap = mk('div', 'update-banner-text');
  textWrap.append(
    mk('strong', undefined, st.lastMode === 'apply' ? '升级失败' : '检查更新失败'),
    mk('span', 'update-banner-note', `${formatIpcError(status.error || '请检查网络或稍后重试')}（当前版本未改动）`),
  );
  const acts = mk('div', 'update-banner-actions');
  acts.append(
    domBtn('micro-btn b2', '重试', () => void (st.lastMode === 'apply' ? runApplyUpdate() : triggerManualUpdateCheck())),
    domBtn('micro-btn', '关闭', () => {
      st.interactive = false;
      host.hidden = true;
    }),
  );
  show(status.state, textWrap, acts);
}

async function runApplyUpdate(): Promise<void> {
  if (st.busyApply) return;
  if (!isTauriRuntime()) return toast('浏览器静态预览模式暂不支持一键升级');
  st.busyApply = true;
  st.interactive = true;
  st.bypassDismiss = true;
  st.lastMode = 'apply';
  if (st.lastStatus) renderUpdateBanner(st.lastStatus);
  try {
    const res = await ipc.applyAppUpdate();
    renderUpdateBanner(res);
    if (res.state === 'error') toast(`升级失败：${formatIpcError(res.error || '请稍后重试')}`);
    else if (res.state === 'rolled_back') toast('新版本未通过自检，已自动回滚');
    else if (res.state === 'rollback_failed') toast('新版本启动失败且自动回滚未成功，请按顶部提示手动恢复 Axon.exe.old');
    else if (res.state === 'up_to_date') toast(`当前已是最新版本（v${res.current_version}）`);
    else if (res.state === 'ready') toast('新版本校验通过，正在重启');
  } catch (err) {
    const msg = formatIpcError(err);
    renderUpdateBanner({
      state: 'error',
      current_version: st.lastStatus?.current_version ?? '',
      latest_version: st.lastStatus?.latest_version ?? null,
      error: msg,
    });
    toast(`升级失败：${msg}`);
  } finally {
    st.busyApply = false;
    if (st.lastStatus?.state === 'available') renderUpdateBanner(st.lastStatus);
  }
}

async function runUpdateCheck(manual: boolean): Promise<void> {
  if (st.busyCheck || st.busyApply) return;
  if (!isTauriRuntime()) {
    if (manual) toast('浏览器静态预览模式暂不支持检查更新');
    return;
  }
  st.busyCheck = true;
  if (manual) {
    st.interactive = true;
    st.bypassDismiss = true;
    st.lastMode = 'check';
  }
  try {
    const res = await ipc.checkAppUpdate(manual);
    renderUpdateBanner(res);
    if (!manual) return;
    if (res.state === 'up_to_date' || res.state === 'idle') toast(`当前已是最新版 ${fmtVer(res.current_version)}`.trim());
    else if (res.state === 'error') toast(`检查更新失败：${formatIpcError(res.error || '请稍后重试')}`);
    else if (res.state === 'available') toast(`发现新版本 ${fmtVer(res.latest_version)}`.trim());
  } catch (err) {
    if (!manual) return;
    const msg = formatIpcError(err);
    renderUpdateBanner({ state: 'error', current_version: st.lastStatus?.current_version ?? '', error: msg });
    toast(`检查更新失败：${msg}`);
  } finally {
    st.busyCheck = false;
  }
}

export function syncUpdatePolicyUi(policy?: UpdatePolicy): void {
  const next = normPolicy(policy);
  if (typeof document !== 'undefined') {
    const sel = selectById('sel-update-policy');
    if (sel) sel.value = next;
  }
  if (st.initialized && !st.bootChecked && policy !== undefined && isTauriRuntime()) {
    st.bootChecked = true;
    if (next !== 'off') void runUpdateCheck(false);
    queueMicrotask(() => renderWhatsNewCard(false));
  }
}

export async function triggerManualUpdateCheck(): Promise<void> {
  await runUpdateCheck(true);
}

let unlistenUpdateStatus: (() => void) | null = null;
let onboardingObserver: MutationObserver | null = null;

export function disposeUpdaterUi(): void {
  if (unlistenUpdateStatus) {
    unlistenUpdateStatus();
    unlistenUpdateStatus = null;
  }
  if (onboardingObserver) {
    onboardingObserver.disconnect();
    onboardingObserver = null;
  }
  st.subscribed = false;
}

export function initUpdaterUi(): void {
  if (typeof document === 'undefined') return;
  st.initialized = true;
  if (!st.subscribed && isTauriRuntime()) {
    st.subscribed = true;
    const listenTask = listenEvent<UpdateStatusDto>(TAURI_EVENTS.UPDATE_STATUS, (payload) => {
      if (payload && typeof payload === 'object' && typeof payload.state === 'string') renderUpdateBanner(payload);
    });
    listenTask
      .then((fn) => {
        if (!st.subscribed) { fn(); return; }
        unlistenUpdateStatus = fn;
      })
      .catch(() => { st.subscribed = false; });
    window.addEventListener('beforeunload', disposeUpdaterUi, { once: true });
    void ipc.getUpdateStatus().then((status) => {
      if (status?.state && status.state !== 'idle') renderUpdateBanner(status);
    }).catch(() => {});
  }
  const host = byId('update-banner');
  if (host) {
    evOn(host, 'keydown', (e: KeyboardEvent) => {
      if (e.key === 'Escape' && host.dataset.state === 'available') host.hidden = true;
    });
  }
  const obModal = byId('onboarding-modal');
  if (obModal && typeof MutationObserver !== 'undefined' && !onboardingObserver) {
    onboardingObserver = new MutationObserver(() => {
      if (obModal.hidden === false) {
        const card = byId('whats-new-card');
        if (card) card.hidden = true;
      }
    });
    onboardingObserver.observe(obModal, { attributes: true, attributeFilter: ['hidden'] });
  }
  const snap = appStore.get();
  if (snap) syncUpdatePolicyUi(normPolicy(snap.config.update_policy ?? snap.update_policy));
  if (!isTauriRuntime() || snap) renderWhatsNewCard(false);
}
