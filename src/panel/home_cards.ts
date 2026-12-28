/* Lucian UX/UI Prompt #008,#013,#039,#046,#047,#435,#471,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import {
  formatIpcError,
  ipc,
  isTauriRuntime,
  type CurrencyCode,
  type MonitorSnapshot,
} from '../shared/ipc.ts';
import { attachHoldToConfirm } from '../shared/ui_moments.ts';
import { byId, evOn } from '../shared/format.ts';
import { disposeHomeTrendLite, renderHomeTrendLite } from './home_trend_lite.ts';
import { createHomeCardsOrder } from './home_cards_order.ts';
import { createHomeCardsRenderer } from './home_cards_render.ts';
import { createHomeLimitsController } from './home_cards_limits.ts';
import { createHomeSessionsController } from './home_cards_sessions.ts';
import { createHomeCredsForm } from './home_creds_form.ts';
import { createHomeCustomPlansController } from './home_custom_plans.ts';
import {
  appStore,
  buttonById,
  coreCtrl,
  fail,
  isStale,
  isUsagePeriodKey,
  onClick,
  quotaStore,
  registerHomeCtrl,
  routerCtrl,
  settingsCtrl,
  setTxt,
  toast,
  type PanelCtx,
} from './ctx.ts';

export {
  applyCustomPlanPreset,
  applyTestResultToDraft,
  buildCustomPlanId,
  createEmptyCustomPlan,
  isSafeConsoleUrl,
  OPENDESIGN_DASHBOARD_URL,
  type CustomPlanPresetId,
} from './home_custom_plans.ts';

export function initHomeCards(ctx: PanelCtx): void {
  const { s } = ctx;

  let monitorHydrated = false;
  let homeTrendDirty = false;
  let currencyReqSeq = 0;
  let monitorScanInFlight = false;

  const paintHomeTrend = () => {
    if (orderCtrl.isHeatmapHidden()) {
      homeTrendDirty = true;
      return;
    }
    homeTrendDirty = false;
    renderHomeTrendLite(
      byId('home-trend-plot'),
      byId('home-trend-meta'),
      byId('home-trend-dates'),
      quotaStore.getSnap(),
      quotaStore.getCurrency(),
      () => routerCtrl.openTrends(),
    );
  };

  const orderCtrl = createHomeCardsOrder(ctx, () => {
    if (homeTrendDirty) paintHomeTrend();
  });

  const customPlansCtrl = createHomeCustomPlansController({
    renderLimitsCard: () => limitsCtrl.renderLimitsCard(),
  });

  const credsFormCtrl = createHomeCredsForm({
    renderLimitsCard: () => limitsCtrl.renderLimitsCard(),
    renderCustomPlansHost: (wrap) => customPlansCtrl.renderCustomPlansHost(wrap),
  });

  const limitsCtrl = createHomeLimitsController(ctx, {
    triggerForceScan: () => triggerForceScan(),
    renderMonitorSnapshot: (snap) => renderMonitorSnapshot(snap),
    renderLimitCredsList: () => credsFormCtrl.renderLimitCredsList(),
    openExternalSafe: (url) => customPlansCtrl.openExternalSafe(url),
    pruneBrowserPushCache: (planId) => customPlansCtrl.pruneBrowserPushCache(planId),
  });

  const renderer = createHomeCardsRenderer(ctx, {
    isMonitorHydrated: () => monitorHydrated,
    triggerForceScan: () => triggerForceScan(),
    executeRecoveryAction: (kind, providerId) => limitsCtrl.executeRecoveryAction(kind, providerId),
  });

  const sessionsCtrl = createHomeSessionsController(ctx);

  const renderMonitorSnapshot = (snap: MonitorSnapshot) => {
    monitorHydrated = true;
    quotaStore.setSnap(snap);
    if (snap.currency) quotaStore.setCurrency(snap.currency);
    renderer.syncCurrencyToggle();
    renderer.renderMonitorStatusBar();
    renderer.renderOverviewCard();
    limitsCtrl.renderLimitsCard();
    renderer.renderClientsCard();
    renderer.renderHeatmap();
    paintHomeTrend();
    credsFormCtrl.renderLimitCredsList();
    routerCtrl.renderSub();

    const tokText = snap.tokscale_available
      ? `本地用量扫描引擎 ${snap.tokscale_version ?? '已就绪'}`
      : '首次扫描将自动下载校验本地用量扫描引擎';
    const rtNames = snap.local_runtimes.filter((r) => r.running).map((r) => r.label);
    setTxt('scan-engine-status', `${tokText}${rtNames.length ? ` · 运行中: ${rtNames.join(' / ')}` : ''}`);
  };

  const applyCurrency = (next: CurrencyCode) => {
    quotaStore.setCurrency(next);
    renderer.syncCurrencyToggle();
    renderer.renderOverviewCard();
    renderer.renderClientsCard();
    renderer.renderHeatmap();
    paintHomeTrend();
    routerCtrl.renderSub();
    if (isTauriRuntime()) {
      const reqSeq = ++currencyReqSeq;
      void ipc.updateMonitorConfig({ currency: quotaStore.getCurrency() }).then((snap) => {
        if (reqSeq === currencyReqSeq) coreCtrl.commit(snap);
      }).catch(fail);
    }
  };

  const refreshMonitor = async (force = false) => {
    if (!isTauriRuntime()) return;
    if (force && monitorScanInFlight) return;
    const reqSeq = ++s.mSeq;
    const reqWsId = appStore.get()?.active_workspace_id ?? '';
    if (force) monitorScanInFlight = true;
    try {
      if (force) {
        quotaStore.setSnap({ ...quotaStore.getSnap(), loading: true });
        renderer.renderMonitorStatusBar();
        renderer.renderOverviewCard();
        const snap = await ipc.refreshMonitorUsage(true);
        if (reqSeq !== s.mSeq || isStale(reqWsId)) return;
        renderMonitorSnapshot(snap);
      } else {
        const snap = await ipc.getMonitorSnapshot();
        if (reqSeq !== s.mSeq || isStale(reqWsId)) return;
        renderMonitorSnapshot(snap);
      }
    } catch (err) {
      if (reqSeq !== s.mSeq) return;
      quotaStore.setSnap({ ...quotaStore.getSnap(), loading: false, last_error: formatIpcError(err) });
      renderer.renderMonitorStatusBar();
      renderer.renderOverviewCard();
    } finally {
      if (force) monitorScanInFlight = false;
    }
  };

  const triggerForceScan = () => {
    if (!isTauriRuntime()) return toast('浏览器预览模式无法执行本机扫描');
    if (monitorScanInFlight) return;
    void refreshMonitor(true);
    limitsCtrl.refreshAllLimits('已完成全机 AI 用量与额度刷新', '额度刷新失败');
  };

  onClick('btn-monitor-retry', triggerForceScan);
  onClick('btn-refresh-monitor', triggerForceScan);
  onClick('btn-force-scan', triggerForceScan);
  onClick('btn-refresh-limits', () => {
    if (isTauriRuntime()) limitsCtrl.refreshAllLimits('套餐额度已刷新', '刷新额度失败');
  });
  const openAddCustomPlan = () => {
    settingsCtrl.openSetGroup('monitor');
    credsFormCtrl.renderLimitCredsList();
    customPlansCtrl.openCreateForm();
    window.setTimeout(() => {
      byId('custom-plans-section')?.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
    }, 90);
  };

  onClick('btn-add-custom-plan', openAddCustomPlan);
  onClick('btn-config-limits', () => settingsCtrl.openSetGroup('monitor'));

  document.querySelectorAll<HTMLButtonElement>('.period-pill[data-period]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const p = btn.dataset.period;
      if (!isUsagePeriodKey(p)) return;
      s.uPer = true;
      quotaStore.setPeriod(p);
      renderer.renderOverviewCard();
      renderer.renderClientsCard();
      routerCtrl.renderSub();
    });
  });

  onClick('btn-toggle-currency', (ev) => {
    const target = (ev.target as HTMLElement | null)?.closest<HTMLElement>('[data-currency]');
    const next = target?.dataset.currency;
    if ((next === 'CNY' || next === 'USD') && next !== quotaStore.getCurrency()) applyCurrency(next);
  });

  for (const mins of [5, 15] as const) {
    const undoBtn = buttonById(`btn-undo-${mins}m`);
    if (undoBtn) {
      ctx.unlisteners.push(
        attachHoldToConfirm(undoBtn, {
          durationMs: 700,
          holdLabel: '长按以撤回',
          onConfirm: () => sessionsCtrl.executeTimedUndo(mins, true),
        }),
      );
    }
  }

  evOn(byId('checkpoints-details'), 'toggle', (ev) => {
    if (ev.currentTarget instanceof HTMLDetailsElement && ev.currentTarget.open) void sessionsCtrl.loadCheckpoints(true);
  });
  onClick('btn-refresh-checkpoints', () => void sessionsCtrl.loadCheckpoints(true));

  if (isTauriRuntime()) void customPlansCtrl.loadCustomPlans();

  const disposeHome = () => {
    sessionsCtrl.dispose();
    disposeHomeTrendLite(byId('home-trend-plot'));
    credsFormCtrl.dispose();
  };

  registerHomeCtrl({
    applyMods: orderCtrl.applyHomeModulesLayout,
    renderModPrefs: orderCtrl.renderModulePrefsList,
    renderHeat: renderer.renderHeatmap,
    renderMonBar: renderer.renderMonitorStatusBar,
    syncCur: renderer.syncCurrencyToggle,
    renderOver: renderer.renderOverviewCard,
    renderLim: limitsCtrl.renderLimitsCard,
    renderCli: renderer.renderClientsCard,
    renderSess: sessionsCtrl.renderSessionsCard,
    renderCreds: credsFormCtrl.renderLimitCredsList,
    openCustomPlanForm: openAddCustomPlan,
    renderMon: renderMonitorSnapshot,
    applyCur: applyCurrency,
    refreshMon: refreshMonitor,
    refreshSess: sessionsCtrl.refreshSessions,
    forceScan: triggerForceScan,
    loadCps: sessionsCtrl.loadCheckpoints,
    disposeHome,
  });
}
