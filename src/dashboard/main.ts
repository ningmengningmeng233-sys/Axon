/* Lucian UX/UI Prompt #039,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import { installBrandGuard } from '../shared/brand_guard.ts';
import {
  byId,
  domEl,
  evOn,
  getUsagePeriodLabel,
  localTodayKey,
  setAttr,
} from '../shared/format.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';
import { isReducedMotion } from '../shared/glisse_glass.ts';
import {
  DEFAULT_APPEARANCE_CONFIG,
  formatIpcError,
  ipc,
  isTauriRuntime,
  listenEvent,
  TAURI_EVENTS,
  type AppearanceUpdatedPayload,
  type DashboardTabPayload,
  type MonitorSnapshot,
} from '../shared/ipc.ts';
import { installPrismPointerFx } from '../shared/prism_fx.ts';
import { applyAppearanceToDocument, syncCustomBackground } from '../shared/themes.ts';
import { attachSlidingIndicator, bindGroupKeyNav } from '../shared/ui_moments.ts';
import type { createBridgeFingerprintController } from './bridge_fp_view.ts';
import { createDashboardCageSection, type DashboardCageController } from './cage.ts';
import { bindClientsProjectsEvents, renderClients, renderProjects } from './clients_projects_view.ts';
import {
  applyCurrency,
  bindWindowChrome,
  clearToastTimer,
  dashPrefs,
  handleExport,
  hasAnyUsageData,
  hooks,
  isDashboardTab,
  isExportFormat,
  renderDashSkinMenu,
  resolveExportPeriod,
  showToast,
  state,
  syncWorkspaceMap,
} from './ctx.ts';
import type { createFingerprintController } from './fingerprint_view.ts';
import { bindOverviewEvents, disposeOverview, renderOverview, updateHeaderStatus } from './overview_view.ts';
import { bindSessionsEvents, disposeSessionHoldButtons, renderSessions } from './sessions_view.ts';
import { hideTooltip } from './tooltips.ts';
import { bindTrendsEvents, disposeTrends, renderTrends } from './trends_view.ts';
import { createDashboardWebQuotaSection, type DashboardWebQuotaController } from './webquota.ts';

export { buildDashboardErrorBannerModel, buildLimitCardErrorHint, type DashboardBannerModel } from './overview_view.ts';

type FingerprintController = ReturnType<typeof createFingerprintController>;
type BridgeFingerprintController = ReturnType<typeof createBridgeFingerprintController>;

let uiMomentDisposers: Array<() => void> = [];
let fpCtrl: FingerprintController | null = null;
let fpCtrlPromise: Promise<FingerprintController> | null = null;
let bridgeFpCtrl: BridgeFingerprintController | null = null;
let bridgeFpCtrlPromise: Promise<BridgeFingerprintController> | null = null;
let wqDashCtrl: DashboardWebQuotaController | null = null;
let cageDashCtrl: DashboardCageController | null = null;
let bridgeFpPending = false;
let sessionReloadTimer = 0;
let lastMonitorSig = '';
let pillReady = false;

function syncDashTabPill(anim: boolean): void {
  const pill = document.querySelector<HTMLElement>('.dash-tab-pill');
  const active = document.querySelector<HTMLElement>('.dash-tab.active');
  if (!pill || !active || active.offsetWidth <= 0) return;
  const off = !anim || !pillReady || isReducedMotion();
  if (off) pill.style.transition = 'none';
  pill.style.setProperty('--x', `${active.offsetLeft}px`);
  pill.style.setProperty('--w', `${active.offsetWidth}px`);
  pill.classList.add('is-ready');
  pillReady = true;
  if (off) { void pill.offsetWidth; pill.style.transition = ''; }
}

function ensureFpCtrl(): Promise<FingerprintController> {
  if (fpCtrl) return Promise.resolve(fpCtrl);
  if (!fpCtrlPromise) {
    fpCtrlPromise = import('./fingerprint_view.ts').then((m) => {
      const ctrl = m.createFingerprintController((msg) => showToast(msg));
      fpCtrl = ctrl;
      return ctrl;
    });
  }
  return fpCtrlPromise;
}

function refreshBridgeFp(): void { void ensureBridgeFpCtrl().then((ctrl) => ctrl.refresh()); }

function ensureBridgeFpCtrl(): Promise<BridgeFingerprintController> {
  if (bridgeFpCtrl) return Promise.resolve(bridgeFpCtrl);
  if (!bridgeFpCtrlPromise) {
    bridgeFpCtrlPromise = import('./bridge_fp_view.ts').then((m) => {
      const ctrl = m.createBridgeFingerprintController((msg) => showToast(msg));
      ctrl.bind();
      bridgeFpCtrl = ctrl;
      return ctrl;
    });
  }
  return bridgeFpCtrlPromise;
}

function renderAll(): void {
  hideTooltip();
  updateHeaderStatus();

  for (const tabBtn of document.querySelectorAll('.dash-tab')) {
    if (tabBtn instanceof HTMLElement) {
      const on = tabBtn.dataset.tab === state.tab;
      tabBtn.classList.toggle('active', on);
      setAttr(tabBtn, 'aria-selected', String(on));
      tabBtn.tabIndex = on ? 0 : -1;
    }
  }
  syncDashTabPill(pillReady);

  byId('overviewPane')?.classList.toggle('hidden', state.tab !== 'overview');
  byId('trendsPane')?.classList.toggle('hidden', state.tab !== 'trends');
  byId('clientsPane')?.classList.toggle('hidden', state.tab !== 'clients');
  byId('projectsPane')?.classList.toggle('hidden', state.tab !== 'projects');
  byId('fingerprintPane')?.classList.toggle('hidden', state.tab !== 'fingerprint');
  byId('sessionsPane')?.classList.toggle('hidden', state.tab !== 'sessions');

  const emptyEl = byId('dashEmpty');
  if (emptyEl) {
    const showEmpty = !hasAnyUsageData() && state.tab !== 'sessions' && state.tab !== 'fingerprint' && !state.rf && !state.sn.loading;
    emptyEl.hidden = !showEmpty;
  }

  fpCtrl?.setViewActive?.(state.tab === 'fingerprint');
  wqDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);
  cageDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);

  if (state.tab === 'overview') renderOverview();
  else if (state.tab === 'trends') renderTrends();
  else if (state.tab === 'clients') renderClients();
  else if (state.tab === 'projects') renderProjects();
  else if (state.tab === 'fingerprint') {
    if (fpCtrl) fpCtrl.render(state.sn);
    else {
      void ensureFpCtrl().then((ctrl) => {
        ctrl.setViewActive?.(state.tab === 'fingerprint');
        if (state.tab === 'fingerprint') ctrl.render(state.sn);
      });
    }
  }
  else renderSessions();
}

async function loadSessions(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    state.se = await ipc.getActivitySessions(50);
    dashPrefs.sl = 60;
    if (state.tab === 'sessions') renderSessions();
  } catch (err) {
    showToast(`读取远端任务操作记录失败：${formatIpcError(err)}`);
  }
}

async function triggerRefresh(force = true): Promise<void> {
  if (!isTauriRuntime()) {
    showToast('当前为静态预览模式，桌面运行时可触发全机扫描');
    return;
  }
  if (state.rf) return;
  state.rf = true;
  updateHeaderStatus();
  try {
    const [usageRes, limitsRes] = await Promise.allSettled([
      ipc.refreshMonitorUsage(force),
      ipc.refreshLimits(null),
    ]);
    if (usageRes.status === 'fulfilled') state.sn = usageRes.value;
    if (limitsRes.status === 'fulfilled') state.sn = { ...state.sn, limits: limitsRes.value };
    if (usageRes.status === 'rejected' && limitsRes.status === 'rejected') {
      showToast(`刷新失败：${formatIpcError(usageRes.reason)}`);
    } else {
      showToast('已更新本机 AI 用量与套餐额度');
    }
  } finally {
    state.rf = false;
    renderAll();
  }
}

function disposeAllDashboard(): void {
  disposeOverview();
  disposeTrends();
  disposeSessionHoldButtons();
  for (const dispose of uiMomentDisposers) {
    try { dispose(); } catch {}
  }
  uiMomentDisposers = [];
  fpCtrl?.dispose?.();
  wqDashCtrl?.dispose();
  wqDashCtrl = null;
  cageDashCtrl?.dispose();
  cageDashCtrl = null;
}

const openSessionsSync = () => { void loadSessions(); refreshBridgeFp(); bridgeFpPending = false; };

function bindEvents(): void {
  bindOverviewEvents();
  bindTrendsEvents();
  bindClientsProjectsEvents();
  bindSessionsEvents();
  bindWindowChrome();

  for (const btn of document.querySelectorAll('.dash-tab')) {
    evOn(btn, 'click', () => {
      if (!(btn instanceof HTMLElement)) return;
      const tab = btn.dataset.tab;
      if (!isDashboardTab(tab) || state.tab === tab) return;
      state.tab = tab;
      renderAll();
      document.querySelector('.dash-pane:not(.hidden)')?.scrollTo({ top: 0 });
      if (tab === 'sessions') openSessionsSync();
    });
  }

  evOn(byId('currencyToggle'), 'click', (ev) => {
    const target = (ev.target as HTMLElement | null)?.closest<HTMLElement>('[data-currency]');
    const next = target?.dataset.currency;
    if (next === 'CNY' || next === 'USD') void applyCurrency(next);
  });

  const exportBtn = byId('exportMenuBtn');
  const exportMenu = byId('exportMenu');
  evOn(exportBtn, 'click', (ev) => {
    ev.stopPropagation();
    state.eo = !state.eo;
    if (exportMenu) {
      exportMenu.hidden = !state.eo;
      if (state.eo) {
        let note = exportMenu.querySelector('.dash-export-period');
        if (!note) {
          note = domEl('span', 'dash-export-period');
          exportMenu.prepend(note);
        }
        const period = resolveExportPeriod();
        note.textContent = state.tab === 'trends' && period === 'all' && state.rg !== 'all'
          ? '此区间仅供看图，以下导出全部记录'
          : '导出范围 · ' + getUsagePeriodLabel(period);
        const skin = byId('dashSkinMenu');
        if (skin) skin.hidden = true;
        setAttr(byId('dashSkinBtn'), 'aria-expanded', 'false');
      }
    }
    setAttr(exportBtn, 'aria-expanded', String(state.eo));
  });

  const skinBtn = byId('dashSkinBtn');
  const skinMenu = byId('dashSkinMenu');
  evOn(skinBtn, 'click', (ev) => {
    ev.stopPropagation();
    if (!skinMenu) return;
    const willOpen = skinMenu.hidden;
    if (exportMenu) exportMenu.hidden = true;
    setAttr(exportBtn, 'aria-expanded', 'false');
    state.eo = false;
    skinMenu.hidden = !willOpen;
    setAttr(skinBtn, 'aria-expanded', String(willOpen));
  });

  evOn(exportMenu, 'click', (ev) => {
    const target = ev.target instanceof Element ? ev.target.closest('[data-export-format]') : null;
    if (!(target instanceof HTMLElement)) return;
    const fmt = target.dataset.exportFormat;
    if (isExportFormat(fmt)) void handleExport(fmt);
  });

  evOn(document, 'click', () => {
    if (state.eo) {
      state.eo = false;
      if (exportMenu) exportMenu.hidden = true;
      setAttr(exportBtn, 'aria-expanded', 'false');
    }
    if (skinMenu && !skinMenu.hidden) {
      skinMenu.hidden = true;
      setAttr(skinBtn, 'aria-expanded', 'false');
    }
  });

  evOn(byId('refreshBtn'), 'click', () => void triggerRefresh(true));
  evOn(byId('emptyScanBtn'), 'click', () => void triggerRefresh(true));
  evOn(byId('emptyLimitsBtn'), 'click', async () => {
    if (!isTauriRuntime()) return;
    state.rf = true;
    updateHeaderStatus();
    try {
      const limits = await ipc.refreshLimits(null);
      state.sn = { ...state.sn, limits };
      showToast('已刷新套餐额度');
    } catch (err) {
      showToast(`刷新额度失败：${formatIpcError(err)}`);
    } finally {
      state.rf = false;
      renderAll();
    }
  });

  let resizeTimer = 0;
  evOn(window, 'resize', () => {
    syncDashTabPill(false);
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => {
      syncDashTabPill(false);
      if (state.tab === 'overview') renderOverview();
      else if (state.tab === 'trends') renderTrends();
    }, 120);
  });
}

async function boot(): Promise<void> {
  hooks.renderAll = renderAll;
  hooks.triggerRefresh = triggerRefresh;
  hooks.loadSessions = loadSessions;
  hooks.updateHeader = updateHeaderStatus;
  hooks.openSessions = openSessionsSync;

  installBrandGuard({ brandSelector: '.dash-title', expectedTokens: ['智枢', '试验版'] });
  const overviewPane = byId('overviewPane');
  const isPublicDist = typeof __LINGO_PUBLIC_DIST__ === 'boolean' && __LINGO_PUBLIC_DIST__;
  if (!isPublicDist && overviewPane && !byId('dashWebQuotaHost')) {
    const wqHost = domEl('div');
    wqHost.id = 'dashWebQuotaHost';
    overviewPane.appendChild(wqHost);
    wqDashCtrl = createDashboardWebQuotaSection(wqHost, { showToast });
  }
  if (overviewPane && !byId('dashCageHost')) {
    const cageHost = domEl('div');
    cageHost.id = 'dashCageHost';
    cageHost.hidden = true;
    overviewPane.appendChild(cageHost);
    cageDashCtrl = createDashboardCageSection(cageHost);
  }
  bindEvents();
  const tabsEl = document.querySelector<HTMLElement>('.dash-tabs');
  const tabsRo = typeof ResizeObserver < 'u' && tabsEl ? new ResizeObserver(() => syncDashTabPill(false)) : null;
  tabsRo?.observe(tabsEl!);
  void document.fonts?.ready?.then(() => syncDashTabPill(false));
  uiMomentDisposers = [
    () => { tabsRo?.disconnect(); pillReady = false; },
    ...Array.from(document.querySelectorAll<HTMLElement>('.seg')).map((s) => attachSlidingIndicator(s, '.seg-btn', 'active')),
  ];
  bindGroupKeyNav(tabsEl, '.dash-tab');
  bindGroupKeyNav(byId('rangeSelect'), '.range-btn');
  for (const seg of document.querySelectorAll('.seg')) bindGroupKeyNav(seg, '.seg-btn');

  dashPrefs.ap = {};
  applyAppearanceToDocument(DEFAULT_APPEARANCE_CONFIG, 'obsidian', document);
  renderDashSkinMenu();
  const disposeGlisse = initGlisseGlass(document);
  const disposePrism = installPrismPointerFx(document);

  if (!isTauriRuntime()) {
    renderAll();
    evOn(window, 'beforeunload', () => {
      disposeGlisse();
      disposePrism();
      disposeAllDashboard();
    }, { once: true });
    return;
  }

  try {
    const [appState, snapshot, sessions] = await Promise.all([
      ipc.getAppState(),
      ipc.getMonitorSnapshot(),
      ipc.getActivitySessions(50),
    ]);
    dashPrefs.ap = appState.config.appearance ?? {};
    dashPrefs.sb = appState.config.show_ball ?? true;
    dashPrefs.cs = appState.config.monitor?.allow_third_party_cred_scan ?? true;
    dashPrefs.ba = appState.config.daily_budget_amount ?? 0;
    dashPrefs.bc = appState.config.daily_budget_currency === 'USD' ? 'USD' : 'CNY';
    applyAppearanceToDocument(dashPrefs.ap, appState.theme, document);
    void syncCustomBackground(dashPrefs.ap.background_image_rev ?? null, ipc.getBackgroundImage, document);
    renderDashSkinMenu();
    syncWorkspaceMap(appState);
    state.sn = snapshot;
    state.se = sessions;
  } catch (err) {
    showToast(`初始化用量统计失败：${formatIpcError(err)}`);
  }

  renderAll();

  let dirtyDash = false;
  let dirtyDashSessions = false;
  let lastDashVisibleMs = Date.now();

  const unlisteners = await Promise.all([
    listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, (snapshot) => {
      const limitsSig = snapshot.limits
        .map((l) => `${l.id}:${l.status}:${l.updated_at_ms}:${l.windows.length}:${l.unavailable_reason ?? ''}:${l.error_message ?? ''}`)
        .join(',');
      const ds = snapshot.daily_spend;
      const sig = `${snapshot.last_scan_ms}|${snapshot.currency}|${snapshot.usd_to_cny}|${snapshot.periods.all.total_tokens}|${snapshot.periods.all.cost_usd}|${snapshot.periods.today?.total_tokens ?? 0}|${snapshot.periods.today?.cost_usd ?? 0}|${snapshot.loading}|${snapshot.last_error ?? ''}|${ds?.actual_cny ?? 0}|${ds?.estimated_cny ?? 0}|${limitsSig}`;
      state.sn = snapshot;
      if (document.hidden) { dirtyDash = true; return; }
      if (sig === lastMonitorSig) return;
      lastMonitorSig = sig;
      renderAll();
    }),
    listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (payload) => {
      dashPrefs.ap = payload.appearance;
      applyAppearanceToDocument(payload.appearance, payload.theme, document);
      void syncCustomBackground(payload.appearance.background_image_rev ?? null, ipc.getBackgroundImage, document);
      if (!document.hidden) {
        renderDashSkinMenu();
        renderAll();
      } else {
        dirtyDash = true;
      }
    }),
    listenEvent<boolean>(TAURI_EVENTS.BALL_VISIBILITY, (visible) => {
      dashPrefs.sb = Boolean(visible);
      if (!document.hidden) renderDashSkinMenu();
      else dirtyDash = true;
    }),
    listenEvent<DashboardTabPayload>(TAURI_EVENTS.DASHBOARD_TAB, (payload) => {
      if (isDashboardTab(payload.tab)) {
        state.tab = payload.tab;
        if (document.hidden) {
          dirtyDash = true;
          if (payload.tab === 'sessions') {
            dirtyDashSessions = true;
            bridgeFpPending = true;
          }
          if (payload.tab === 'fingerprint' && payload.model_hint) {
            void ensureFpCtrl().then((ctrl) => ctrl.ensureLoaded().then(() => ctrl.prefillModel(payload.model_hint ?? '')));
          }
          return;
        }
        renderAll();
        document.querySelector('.dash-pane:not(.hidden)')?.scrollTo({ top: 0 });
        if (payload.tab === 'sessions') openSessionsSync();
        if (payload.tab === 'fingerprint' && payload.model_hint) {
          void ensureFpCtrl().then((ctrl) => ctrl.ensureLoaded().then(() => ctrl.prefillModel(payload.model_hint ?? '')));
        }
      }
    }),
    listenEvent(TAURI_EVENTS.ACTIVITY_EVENT, () => {
      if (state.tab === 'sessions') {
        if (document.hidden) dirtyDashSessions = true;
        else {
          window.clearTimeout(sessionReloadTimer);
          sessionReloadTimer = window.setTimeout(() => void loadSessions(), 800);
        }
      }
    }),
    listenEvent(TAURI_EVENTS.BRIDGE_FINGERPRINT_UPDATED, () => {
      if (state.tab === 'sessions' && !document.hidden) {
        refreshBridgeFp();
        bridgeFpPending = false;
      } else {
        bridgeFpPending = true;
      }
    }),
    listenEvent<string>(TAURI_EVENTS.WORKSPACE_CHANGED, () => {
      if (document.hidden) {
        dirtyDash = true;
        dirtyDashSessions = true;
        return;
      }
      void ipc.getAppState().then((appState) => {
        syncWorkspaceMap(appState);
        if (state.tab === 'sessions') renderSessions();
      }).catch(() => {});
    }),
  ]);

  let lastDashDay = localTodayKey();
  const dayTickTimer = window.setInterval(() => {
    if (document.hidden) return;
    const nowKey = localTodayKey();
    if (nowKey !== lastDashDay) {
      lastDashDay = nowKey;
      void triggerRefresh(false);
    }
  }, 60_000);
  const onVisibilityChange = () => {
    if (document.hidden) {
      fpCtrl?.setViewActive?.(false);
      wqDashCtrl?.setActive(false);
      cageDashCtrl?.setActive(false);
      return;
    }
    if (document.visibilityState === 'visible') {
      fpCtrl?.setViewActive?.(state.tab === 'fingerprint');
      wqDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);
      cageDashCtrl?.setActive(state.tab === 'overview' && !document.hidden);
      if (dirtyDash) {
        dirtyDash = false;
        renderDashSkinMenu();
        renderAll();
      }
      if (dirtyDashSessions) {
        dirtyDashSessions = false;
        if (state.tab === 'sessions') void loadSessions();
      }
      if (bridgeFpPending && state.tab === 'sessions') {
        bridgeFpPending = false;
        refreshBridgeFp();
      }
      const nowKey = localTodayKey();
      const nowMs = Date.now();
      if (nowKey !== lastDashDay || nowMs - lastDashVisibleMs >= 180_000) {
        lastDashDay = nowKey;
        lastDashVisibleMs = nowMs;
        void triggerRefresh(false);
      }
    }
  };
  evOn(document, 'visibilitychange', onVisibilityChange);
  const onError = (ev: ErrorEvent) => console.error('[LingoHub dashboard error]', ev.message);
  const onUnhandledRejection = (ev: PromiseRejectionEvent) => console.error('[LingoHub dashboard rejection]', ev.reason);
  evOn(window, 'error', onError);
  evOn(window, 'unhandledrejection', onUnhandledRejection);

  window.addEventListener(
    'beforeunload',
    () => {
      for (const unlisten of unlisteners) {
        try { unlisten(); } catch {}
      }
      window.clearInterval(dayTickTimer);
      window.clearTimeout(sessionReloadTimer);
      clearToastTimer();
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('error', onError);
      window.removeEventListener('unhandledrejection', onUnhandledRejection);
      disposeAllDashboard();
      disposeGlisse();
      disposePrism();
    },
    { once: true },
  );
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  void boot();
}
