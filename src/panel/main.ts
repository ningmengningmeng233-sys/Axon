import { installBrandGuard } from '../shared/brand_guard.ts';
import {
  DEFAULT_APPEARANCE_CONFIG,
  DEFAULT_HOME_MODULE_PREFS,
  DEFAULT_MONITOR_CONFIG,
  formatIpcError,
  ipc,
  isTauriRuntime,
  listenEvent,
  TAURI_EVENTS,
  type AppearanceUpdatedPayload,
  type AppStateSnapshot,
  type BallPrefsPayload,
  type BallStateEvent,
  type McpClientConnectedEvent,
  type MonitorSnapshot,
  type RemoteConfigState,
  type TokenStatsSnapshot,
  type TunnelState,
} from '../shared/ipc.ts';
import { basenameOfPath, byId, evOn, formatCompactTokens, localTodayKey } from '../shared/format.ts';
import {
  buildHeatmapModel,
  buildMcpConfigSnippet,
  buildMiniCardViewModel,
  buildTrendPaths,
  buildUniversalCopyPayload,
  completeWorkspaceSwitch,
  computeSettingsSearchVisibility,
  countCombinedUndoableCheckpoints,
  countUndoableCheckpoints,
  countUndoableFromDiskCheckpoints,
  createWorkspaceRulesLoader,
  formatActivityTime,
  formatCloudConnectedBanner,
  formatHeroTokens,
  formatTunnelRetryStatus,
  formatVersionBlockText,
  formatVersionUpdateText,
  getWindowBehaviorMeta,
  groupActivitiesFallback,
  isLocalFallbackState,
  isMiniCardViewport,
  isSafeHttpUrl,
  nextWindowBehavior,
  PANEL_VIEWS,
  parseIgnorePatternSet,
  parseUnifiedDiffLines,
  PERIOD_SCOPES,
  selectDiskFallbackCheckpoints,
  shouldShowUpdateBanner,
  splitMcpEndpointAndToken,
  toggleIgnorePresetText,
} from './logic.ts';
import {
  applyLook,
  applyMods,
  applyRc,
  classifyToastTone,
  closeHub,
  closeMenuEd,
  closeMenus,
  closeSetDrawer,
  createInitialPanelState,
  disposeHome,
  disposeLook,
  disposeNav,
  fail,
  failMsg,
  goView,
  inputById,
  invRules,
  loadCps,
  onClick,
  onHub401,
  onHubTun,
  openHub,
  openMenuEd,
  openSetDrawer,
  pickOrbImg,
  refreshHub,
  refreshMon,
  refreshSess,
  refreshWq,
  refreshWqHome,
  regCore,
  renderConn,
  renderHeat,
  renderModPrefs,
  renderMon,
  renderOver,
  renderSess,
  renderSetSnap,
  renderToolboxes,
  renderTun,
  renderWqHome,
  renderWs,
  setChk,
  setHid,
  setTxt,
  stopRec,
  syncBallSize,
  syncBallToggle,
  syncSkinBtn,
  syncSkinUi,
  syncWinBehav,
  syncWqPoll,
  toast,
  clearToastTimer,
  type ActivePanelView,
  type PanelCtx,
  appSnap,
  curView,
  monSnap,
  setAppSnap,
  setMonSnap,
} from './ctx.ts';
import { initAppearanceCtrl } from './appearance_ctrl.ts';
import { initHomeCards } from './home_cards.ts';
import { bindExtraWorkspaces, initBridgeCtrl } from './bridge_ctrl.ts';
import { initSubviewRouter } from './subview_router.ts';
import { initSettingsCtrl } from './settings_ctrl.ts';

export {
  bindExtraWorkspaces,
  buildHeatmapModel,
  buildMcpConfigSnippet,
  buildMiniCardViewModel,
  buildTrendPaths,
  buildUniversalCopyPayload,
  classifyToastTone,
  completeWorkspaceSwitch,
  computeSettingsSearchVisibility,
  countCombinedUndoableCheckpoints,
  countUndoableCheckpoints,
  countUndoableFromDiskCheckpoints,
  createWorkspaceRulesLoader,
  formatActivityTime,
  formatCloudConnectedBanner,
  formatCompactTokens,
  formatHeroTokens,
  formatTunnelRetryStatus,
  formatVersionBlockText,
  formatVersionUpdateText,
  getWindowBehaviorMeta,
  groupActivitiesFallback,
  isLocalFallbackState,
  isMiniCardViewport,
  isSafeHttpUrl,
  nextWindowBehavior,
  PANEL_VIEWS,
  parseIgnorePatternSet,
  parseUnifiedDiffLines,
  PERIOD_SCOPES,
  selectDiskFallbackCheckpoints,
  shouldShowUpdateBanner,
  splitMcpEndpointAndToken,
  toggleIgnorePresetText,
};
export type { DiffLine } from './logic.ts';

function initPanelUi(): void {
  const shell = byId('app-shell');
  const modulesFlow = byId('home-modules-flow');
  const heroTokens = byId('hero-tokens');
  if (!shell || !modulesFlow || !heroTokens) return;

  const optAutostart = inputById('opt-autostart');
  const optShowBall = inputById('opt-show-ball');
  const s = createInitialPanelState();
  const unlisteners: Array<() => void> = [];
  let tunnelRefreshTimer: number | null = null;
  let activityRefreshTimer: number | null = null;
  let dayRolloverTimer: number | null = null;
  let stateReqSeq = 0;
  let reauthNoticed = false;

  const renderSnapshot = (snap: AppStateSnapshot) => {
    setAppSnap(snap);
    const cfg = snap.config;
    applyLook(cfg.appearance ?? DEFAULT_APPEARANCE_CONFIG, snap.theme);
    renderSetSnap(snap);
    setHid('temp-dir-banner', !snap.running_in_temp);
    applyMods((cfg.monitor ?? DEFAULT_MONITOR_CONFIG).home_modules ?? DEFAULT_HOME_MODULE_PREFS);
    renderModPrefs();
    syncWinBehav(cfg.window_behavior ?? 'normal');
    renderWs(snap);
    syncSkinUi(cfg.skin || 'prism');
    syncBallToggle(cfg.show_ball);
    syncBallSize(cfg.ball_size);

    const verText = snap.is_portable ? '智枢 试验版 v2.2.0（绿色便携）' : '智枢 试验版 v2.2.0';
    setTxt('ver-label', verText);
    setTxt('sidebar-ver-label', verText);

    if (snap.needs_reauth_notice && !reauthNoticed) {
      reauthNoticed = true;
      toast('连接密码已刷新，请重新复制连接地址');
    }

    if (snap.kill_switched || (snap.tunnel_state.phase === 'Off' && snap.config.tunnel_kind !== 'none')) {
      s.wsId = null;
      s.wsName = null;
    } else if (snap.last_mcp_connected && snap.last_mcp_connected.workspace_id === snap.active_workspace_id) {
      s.wsId = snap.last_mcp_connected.workspace_id;
      s.wsName = snap.last_mcp_connected.workspace_name;
    } else if (snap.cloud_connected) {
      s.wsId = snap.active_workspace_id;
      s.wsName = snap.last_cloud_workspace_name || basenameOfPath(cfg.active_workspace);
    } else if (s.wsId && s.wsId !== snap.active_workspace_id) {
      s.wsId = null;
      s.wsName = null;
    }
    renderConn();
    renderOver();
    renderSess();
    renderToolboxes();
    syncSkinBtn();
    invRules(snap.active_workspace_id);
  };

  const commit = (snap: AppStateSnapshot) => {
    stateReqSeq += 1;
    renderSnapshot(snap);
  };

  const refresh = async () => {
    if (!isTauriRuntime()) return;
    const seq = ++stateReqSeq;
    const snap = await ipc.getAppState();
    if (seq === stateReqSeq) renderSnapshot(snap);
  };

  const runSnap = (p: Promise<AppStateSnapshot>, msg?: string, errPrefix?: string) =>
    void p.then(commit).then(() => { if (msg) toast(msg); }).catch(errPrefix ? failMsg(errPrefix) : fail);

  const refreshAll = () => Promise.allSettled([refresh(), refreshSess(), loadCps()]);

  regCore(runSnap, commit, refresh, refreshAll);
  const ctx: PanelCtx = { shell, modulesFlow, heroTokens, s, unlisteners };

  initAppearanceCtrl(ctx);
  initHomeCards(ctx);
  initBridgeCtrl(ctx);
  initSubviewRouter(ctx);
  initSettingsCtrl(ctx);

  const switchPanelView = (v: ActivePanelView) => goView(v);
  onClick('cloud-conn-banner', () => switchPanelView('sessions'));
  evOn(byId('cloud-conn-banner'), 'keydown', (e: KeyboardEvent) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      switchPanelView('sessions');
    }
  });

  const trackUnlisten = (p: Promise<() => void>) => {
    void p.then((fn) => unlisteners.push(fn)).catch(() => {});
  };
  const quiet = (p: Promise<unknown>) => { void p.catch(() => {}); };

  let dirtyMonitor = false;
  let dirtyToken = false;
  let dirtyState = false;
  let dirtySessions = false;
  let pendingAppearance: AppearanceUpdatedPayload | null = null;

  const flushDeferredPanelUpdates = () => {
    if (pendingAppearance) {
      const p = pendingAppearance;
      pendingAppearance = null;
      applyLook(p.appearance, p.theme);
    }
    if (dirtyMonitor) {
      dirtyMonitor = false;
      renderMon(monSnap);
    }
    if (dirtyToken) {
      dirtyToken = false;
      renderOver();
      renderHeat();
    }
    if (dirtyState) {
      dirtyState = false;
      quiet(refresh());
    }
    if (dirtySessions) {
      dirtySessions = false;
      quiet(refreshSess());
    }
    renderConn();
  };

  const scheduleActivityRefresh = (withSessions: boolean) => {
    if (activityRefreshTimer !== null) window.clearTimeout(activityRefreshTimer);
    activityRefreshTimer = window.setTimeout(() => {
      activityRefreshTimer = null;
      quiet(refresh());
      if (withSessions) quiet(refreshSess());
    }, 350);
  };

  trackUnlisten(listenEvent<string>(TAURI_EVENTS.BALL_CUSTOM_SKIN, () => syncSkinBtn()));
  trackUnlisten(listenEvent<BallStateEvent>(TAURI_EVENTS.BALL_STATE, (ev) => {
    if (ev?.skin && !document.hidden) {
      if (appSnap) appSnap.config.skin = ev.skin;
      syncSkinUi(ev.skin);
    }
    if (
      appSnap &&
      (appSnap.kill_switched !== ev.kill_switched ||
        appSnap.config.skin !== ev.skin ||
        (ev.workspace_trusted !== undefined && Boolean(appSnap.workspace_trusted) !== ev.workspace_trusted) ||
        (ev.workspace_full_auto !== undefined && Boolean(appSnap.workspace_full_auto) !== ev.workspace_full_auto))
    ) {
      appSnap.kill_switched = ev.kill_switched;
      appSnap.config.skin = ev.skin;
      if (ev.workspace_trusted !== undefined) appSnap.workspace_trusted = ev.workspace_trusted;
      if (ev.workspace_full_auto !== undefined) appSnap.workspace_full_auto = ev.workspace_full_auto;
      if (document.hidden) { dirtyState = true; return; }
      renderTun(appSnap.tunnel_state, ev.kill_switched, appSnap);
      quiet(refresh());
    }
  }));
  trackUnlisten(listenEvent<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (stats) => {
    s.tok = stats;
    if (document.hidden) { dirtyToken = true; return; }
    renderOver();
    renderHeat();
  }));
  trackUnlisten(listenEvent<RemoteConfigState>(TAURI_EVENTS.REMOTE_CONFIG_UPDATED, (rc) => applyRc(rc)));
  trackUnlisten(listenEvent<void>(TAURI_EVENTS.MCP_UNAUTHORIZED, () => {
    setHid('mcp-401-banner', false);
    onHub401();
    toast('检测到云电脑还在用旧地址重连，点上方按钮复制最新地址去替换');
  }));
  trackUnlisten(listenEvent<McpClientConnectedEvent>(TAURI_EVENTS.MCP_CLIENT_CONNECTED, (ev) => {
    if (!ev?.workspace_id) return;
    s.wsId = ev.workspace_id;
    s.wsName = ev.workspace_name || basenameOfPath(appSnap?.config.active_workspace);
    if (appSnap) {
      appSnap.last_mcp_connected = ev;
      appSnap.cloud_connected = true;
      appSnap.last_cloud_workspace_name = s.wsName;
    }
    if (!document.hidden) renderConn();
  }));
  trackUnlisten(listenEvent<TunnelState>(TAURI_EVENTS.TUNNEL_STATE, (st) => {
    if (appSnap) {
      appSnap.tunnel_state = st;
      if (!document.hidden) renderTun(st, appSnap.kill_switched, appSnap);
    }
    onHubTun(st);
    if (document.hidden) { dirtyState = true; return; }
    if (tunnelRefreshTimer !== null) window.clearTimeout(tunnelRefreshTimer);
    tunnelRefreshTimer = window.setTimeout(() => { tunnelRefreshTimer = null; quiet(refresh()); }, 180);
  }));
  trackUnlisten(listenEvent<unknown>(TAURI_EVENTS.ACTIVITY_EVENT, () => {
    if (document.hidden) { dirtyState = true; dirtySessions = true; return; }
    scheduleActivityRefresh(true);
  }));
  trackUnlisten(listenEvent<string>(TAURI_EVENTS.WORKSPACE_CHANGED, (wsId) => {
    s.mSeq += 1;
    s.sSeq += 1;
    s.lSeq += 1;
    if (wsId && s.wsId && wsId !== s.wsId) {
      s.wsId = null;
      s.wsName = null;
      if (!document.hidden) renderConn();
    }
    if (document.hidden) { dirtyState = true; dirtySessions = true; return; }
    scheduleActivityRefresh(true);
    quiet(loadCps());
  }));
  trackUnlisten(listenEvent<string>(TAURI_EVENTS.OPEN_SETTINGS, (target) => {
    closeMenus();
    if (
      target === 'hub-wizard' || target === 'hub-services' || target === 'hub-qr' ||
      target === 'hub-wechat' || target === 'hub-gemini' || target === 'hub-phone'
    ) {
      closeSetDrawer();
      closeMenuEd();
      const tab = target === 'hub-services' || target === 'hub-qr' ? 'apps'
        : target === 'hub-wechat' ? 'wechat'
        : target === 'hub-gemini' ? 'gemini'
        : target === 'hub-phone' ? 'phone'
        : 'home';
      openHub(tab);
      return;
    }
    closeHub();
    if (target === 'ball-menu-editor') { closeSetDrawer(); openMenuEd(); return; }
    if (target === 'pick-orb-image') { pickOrbImg(); return; }
    closeMenuEd();
    openSetDrawer();
  }));
  trackUnlisten(listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, (snap) => {
    if (document.hidden) { setMonSnap(snap); dirtyMonitor = true; return; }
    renderMon(snap);
  }));
  trackUnlisten(listenEvent<BallPrefsPayload>(TAURI_EVENTS.BALL_PREFS_UPDATED, (p) => {
    if (p?.ball_size) {
      syncBallSize(p.ball_size);
      if (appSnap) appSnap.config.ball_size = p.ball_size;
    }
  }));
  trackUnlisten(listenEvent<boolean>(TAURI_EVENTS.BALL_VISIBILITY, (visible) => {
    const show = Boolean(visible);
    setChk(optShowBall, show);
    syncBallToggle(show);
    if (appSnap) appSnap.config.show_ball = show;
  }));
  trackUnlisten(listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (payload) => {
    if (document.hidden) { pendingAppearance = payload; return; }
    applyLook(payload.appearance, payload.theme);
  }));
  trackUnlisten(listenEvent<{ reason?: string }>('env-shield-tripped', (ev) => {
    toast(`通道断流保护：${ev?.reason || '出口变动'}`);
    refreshWq(true);
  }));

  evOn(window, 'beforeunload', () => {
    disposeLook();
    disposeHome();
    disposeNav();
    stopRec();
    clearToastTimer();
    if (tunnelRefreshTimer !== null) window.clearTimeout(tunnelRefreshTimer);
    if (activityRefreshTimer !== null) window.clearTimeout(activityRefreshTimer);
    if (dayRolloverTimer !== null) window.clearInterval(dayRolloverTimer);
    for (const fn of unlisteners) {
      try { fn(); } catch {}
    }
  });

  applyMods(s.mods);
  renderModPrefs();
  renderMon(monSnap);
  renderWqHome();
  renderSess();
  renderToolboxes();
  syncWinBehav(s.wb);

  if (isTauriRuntime()) {
    void Promise.allSettled([
      refresh(),
      refreshMon(false),
      refreshWqHome(),
      refreshHub(),
      refreshSess(),
      loadCps(),
      ipc.getTokenStats().then((stats) => { s.tok = stats; renderOver(); renderHeat(); }),
      ipc.getAutostart().then((en) => { if (optAutostart) optAutostart.checked = en; }),
      ipc.getRemoteConfigState().then((rc) => applyRc(rc)),
    ]);

    let lastRenderedDayKey = localTodayKey();
    let lastVisibleRefreshMs = Date.now();
    dayRolloverTimer = window.setInterval(() => {
      if (document.hidden) return;
      const nowKey = localTodayKey();
      if (nowKey !== lastRenderedDayKey) {
        lastRenderedDayKey = nowKey;
        quiet(refreshMon(false));
      }
    }, 60_000);
    evOn(document, 'visibilitychange', () => {
      syncWqPoll();
      if (document.visibilityState !== 'visible') return stopRec();
      if (curView === 'webquota') refreshWq(true);
      if (appSnap?.tunnel_state.phase === 'DegradedReconnecting') {
        renderTun(appSnap.tunnel_state, appSnap.kill_switched, appSnap);
      }
      const hadDirtyState = dirtyState;
      flushDeferredPanelUpdates();
      const nowMs = Date.now();
      const nowKey = localTodayKey();
      if (nowKey !== lastRenderedDayKey || nowMs - lastVisibleRefreshMs >= 45_000) {
        lastRenderedDayKey = nowKey;
        lastVisibleRefreshMs = nowMs;
        quiet(refreshMon(false));
        quiet(refreshHub());
        if (!hadDirtyState) quiet(refresh());
      }
    });
  }

  evOn(window, 'error', (ev) => console.error('[LingoHub panel error]', ev.message));
  evOn(window, 'unhandledrejection', (ev) => console.error('[LingoHub panel rejection]', ev.reason));
}

if (typeof document !== 'undefined') {
  const start = () => {
    initPanelUi();
    installBrandGuard({ brandSelector: '.brand-mark', expectedTokens: ['智枢'] });
  };
  if (document.readyState === 'loading') evOn(document, 'DOMContentLoaded', start);
  else start();
}
