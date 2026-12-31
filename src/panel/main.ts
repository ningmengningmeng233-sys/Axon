import { installBrandGuard } from '../shared/brand_guard.ts';
import { initWindowLocale } from '../shared/i18n/index.ts';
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
import { basenameOfPath, byId, evOn, localTodayKey } from '../shared/format.ts';
import {
  appearanceCtrl,
  appStore,
  bridgeCtrl,
  clearToastTimer,
  createInitialPanelState,
  fail,
  failMsg,
  homeCtrl,
  inputById,
  onClick,
  quotaStore,
  registerCoreCtrl,
  routerCtrl,
  setChk,
  setHid,
  settingsCtrl,
  setTxt,
  toast,
  uiStore,
  type ActivePanelView,
  type PanelCtx,
} from './ctx.ts';
import { initAppearanceCtrl } from './appearance_ctrl.ts';
import { initHomeCards } from './home_cards.ts';
import { LIVE_PULSE_DECAY_MS, SNAPSHOT_RATE_DECAY_MS } from './logic.ts';
import { initBridgeCtrl } from './bridge_ctrl.ts';
import { initSubviewRouter } from './subview_router.ts';
import { initSettingsCtrl } from './settings_ctrl.ts';
import { initUpdaterUi } from './updater_ctrl.ts';
import { initOnboarding, syncOnboardingFromSnapshot } from './onboarding.ts';
import { observeViewStageTransitions } from '../shared/motion.ts';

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
  let liveRateDecayTimer: number | null = null;
  let stateReqSeq = 0;
  let reauthNoticed = false;

  const renderSnapshot = (snap: AppStateSnapshot) => {
    appStore.set(snap);
    const cfg = snap.config;
    appearanceCtrl.applyLook(cfg.appearance ?? DEFAULT_APPEARANCE_CONFIG, snap.theme);
    settingsCtrl.renderSetSnap(snap);
    setHid('temp-dir-banner', !snap.running_in_temp);
    homeCtrl.applyMods((cfg.monitor ?? DEFAULT_MONITOR_CONFIG).home_modules ?? DEFAULT_HOME_MODULE_PREFS);
    homeCtrl.renderModPrefs();
    syncOnboardingFromSnapshot(snap);
    appearanceCtrl.syncWinBehav(cfg.window_behavior ?? 'normal');
    bridgeCtrl.renderWs(snap);
    appearanceCtrl.syncSkinUi(cfg.skin || 'prism');
    appearanceCtrl.syncBallToggle(cfg.show_ball);
    appearanceCtrl.syncBallSize(cfg.ball_size);

    const appVer = typeof __APP_VERSION__ === 'string' && __APP_VERSION__ ? __APP_VERSION__ : '2.6.0';
    const verText = snap.is_portable ? `智枢 v${appVer}（绿色便携）` : `智枢 v${appVer}`;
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
    bridgeCtrl.renderConn();
    homeCtrl.renderOver();
    homeCtrl.renderSess();
    routerCtrl.renderToolboxes();
    appearanceCtrl.syncSkinBtn();
    settingsCtrl.invRules(snap.active_workspace_id);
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

  const refreshAll = () => Promise.allSettled([refresh(), homeCtrl.refreshSess(), homeCtrl.loadCps()]);

  registerCoreCtrl({ runSnap, commit, refresh, refreshAll });
  const ctx: PanelCtx = { shell, modulesFlow, heroTokens, s, unlisteners };

  initAppearanceCtrl(ctx);
  initHomeCards(ctx);
  initBridgeCtrl(ctx);
  initSubviewRouter(ctx);
  initSettingsCtrl(ctx);
  initUpdaterUi();
  initOnboarding();
  const disposeViewMotion = observeViewStageTransitions(shell);

  const switchPanelView = (v: ActivePanelView) => routerCtrl.goView(v);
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
      appearanceCtrl.applyLook(p.appearance, p.theme);
    }
    if (dirtyMonitor) {
      dirtyMonitor = false;
      homeCtrl.renderMon(quotaStore.getSnap());
    }
    if (dirtyToken) {
      dirtyToken = false;
      homeCtrl.renderOver();
      homeCtrl.renderHeat();
    }
    if (dirtyState) {
      dirtyState = false;
      quiet(refresh());
    }
    if (dirtySessions) {
      dirtySessions = false;
      quiet(homeCtrl.refreshSess());
    }
    bridgeCtrl.renderConn();
  };

  const scheduleActivityRefresh = (withSessions: boolean) => {
    if (activityRefreshTimer !== null) window.clearTimeout(activityRefreshTimer);
    activityRefreshTimer = window.setTimeout(() => {
      activityRefreshTimer = null;
      quiet(refresh());
      if (withSessions) quiet(homeCtrl.refreshSess());
    }, 350);
  };

  const scheduleLiveRateDecay = (delayMs: number) => {
    if (liveRateDecayTimer !== null) window.clearTimeout(liveRateDecayTimer);
    liveRateDecayTimer = window.setTimeout(() => {
      liveRateDecayTimer = null;
      if (document.hidden) { dirtyToken = true; return; }
      homeCtrl.renderOver();
    }, delayMs);
  };

  const applyTokenStats = (stats: TokenStatsSnapshot, renderHeatmap: boolean) => {
    s.tok = stats;
    s.tokAtMs = Date.now();
    if ((stats?.rate_tok_per_min ?? 0) > 0) {
      scheduleLiveRateDecay(SNAPSHOT_RATE_DECAY_MS + 1_000);
    }
    if (document.hidden) { dirtyToken = true; return; }
    homeCtrl.renderOver();
    if (renderHeatmap) homeCtrl.renderHeat();
  };

  trackUnlisten(listenEvent<string>(TAURI_EVENTS.BALL_CUSTOM_SKIN, () => appearanceCtrl.syncSkinBtn()));
  trackUnlisten(listenEvent<BallStateEvent>(TAURI_EVENTS.BALL_STATE, (ev) => {
    const snap = appStore.get();
    if (ev?.skin && !document.hidden) {
      if (snap) snap.config.skin = ev.skin;
      appearanceCtrl.syncSkinUi(ev.skin);
    }
    if (
      snap &&
      (snap.kill_switched !== ev.kill_switched ||
        snap.config.skin !== ev.skin ||
        (ev.workspace_trusted !== undefined && Boolean(snap.workspace_trusted) !== ev.workspace_trusted) ||
        (ev.workspace_full_auto !== undefined && Boolean(snap.workspace_full_auto) !== ev.workspace_full_auto))
    ) {
      snap.kill_switched = ev.kill_switched;
      snap.config.skin = ev.skin;
      if (ev.workspace_trusted !== undefined) snap.workspace_trusted = ev.workspace_trusted;
      if (ev.workspace_full_auto !== undefined) snap.workspace_full_auto = ev.workspace_full_auto;
      if (document.hidden) { dirtyState = true; return; }
      bridgeCtrl.renderTun(snap.tunnel_state, ev.kill_switched, snap);
      quiet(refresh());
    }
  }));
  trackUnlisten(listenEvent<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (stats) => {
    applyTokenStats(stats, true);
  }));
  trackUnlisten(listenEvent<{ tool_id?: string; delta_tokens?: number; est_rate_tok_per_min?: number }>(
    TAURI_EVENTS.BALL_LIVE_PULSE,
    (pulse) => {
      const rate = Number(pulse?.est_rate_tok_per_min ?? 0);
      if (!Number.isFinite(rate) || rate <= 0) return;
      s.livePulseRate = Math.round(rate);
      s.livePulseAtMs = Date.now();
      scheduleLiveRateDecay(LIVE_PULSE_DECAY_MS + 500);
      if (document.hidden) { dirtyToken = true; return; }
      homeCtrl.renderOver();
    },
  ));
  trackUnlisten(listenEvent<RemoteConfigState>(TAURI_EVENTS.REMOTE_CONFIG_UPDATED, (rc) => bridgeCtrl.applyRc(rc)));
  trackUnlisten(listenEvent<void>(TAURI_EVENTS.MCP_UNAUTHORIZED, () => {
    setHid('mcp-401-banner', false);
    routerCtrl.onHub401();
    toast('检测到云电脑还在用旧地址重连，点上方按钮复制最新地址去替换');
  }));
  trackUnlisten(listenEvent<McpClientConnectedEvent>(TAURI_EVENTS.MCP_CLIENT_CONNECTED, (ev) => {
    if (!ev?.workspace_id) return;
    const snap = appStore.get();
    s.wsId = ev.workspace_id;
    s.wsName = ev.workspace_name || basenameOfPath(snap?.config.active_workspace);
    if (snap) {
      snap.last_mcp_connected = ev;
      snap.cloud_connected = true;
      snap.last_cloud_workspace_name = s.wsName;
    }
    if (!document.hidden) bridgeCtrl.renderConn();
  }));
  trackUnlisten(listenEvent<TunnelState>(TAURI_EVENTS.TUNNEL_STATE, (st) => {
    const snap = appStore.get();
    if (snap) {
      snap.tunnel_state = st;
      if (!document.hidden) bridgeCtrl.renderTun(st, snap.kill_switched, snap);
    }
    routerCtrl.onHubTun(st);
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
      if (!document.hidden) bridgeCtrl.renderConn();
    }
    if (document.hidden) { dirtyState = true; dirtySessions = true; return; }
    scheduleActivityRefresh(true);
    quiet(homeCtrl.loadCps());
  }));
  trackUnlisten(listenEvent<string>(TAURI_EVENTS.OPEN_SETTINGS, (target) => {
    settingsCtrl.closeMenus();
    if (
      target === 'hub-wizard' || target === 'hub-services' || target === 'hub-qr' ||
      target === 'hub-wechat' || target === 'hub-gemini' || target === 'hub-phone'
    ) {
      settingsCtrl.closeSetDrawer();
      settingsCtrl.closeMenuEd();
      const tab = target === 'hub-services' || target === 'hub-qr' ? 'apps'
        : target === 'hub-wechat' ? 'wechat'
        : target === 'hub-gemini' ? 'gemini'
        : target === 'hub-phone' ? 'phone'
        : 'home';
      routerCtrl.openHub(tab);
      return;
    }
    routerCtrl.closeHub();
    if (target === 'ball-menu-editor') { settingsCtrl.closeSetDrawer(); settingsCtrl.openMenuEd(); return; }
    if (target === 'pick-orb-image') { appearanceCtrl.pickOrbImg(); return; }
    settingsCtrl.closeMenuEd();
    settingsCtrl.openSetDrawer();
  }));
  trackUnlisten(listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, (snap) => {
    if (document.hidden) { quotaStore.setSnap(snap); dirtyMonitor = true; return; }
    homeCtrl.renderMon(snap);
  }));
  trackUnlisten(listenEvent<BallPrefsPayload>(TAURI_EVENTS.BALL_PREFS_UPDATED, (p) => {
    if (p?.ball_size) {
      appearanceCtrl.syncBallSize(p.ball_size);
      const snap = appStore.get();
      if (snap) snap.config.ball_size = p.ball_size;
    }
  }));
  trackUnlisten(listenEvent<boolean>(TAURI_EVENTS.BALL_VISIBILITY, (visible) => {
    const show = Boolean(visible);
    setChk(optShowBall, show);
    appearanceCtrl.syncBallToggle(show);
    const snap = appStore.get();
    if (snap) snap.config.show_ball = show;
  }));
  trackUnlisten(listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (payload) => {
    if (document.hidden) { pendingAppearance = payload; return; }
    appearanceCtrl.applyLook(payload.appearance, payload.theme);
  }));
  trackUnlisten(listenEvent<{ reason?: string }>('env-shield-tripped', (ev) => {
    toast(`通道断流保护：${ev?.reason || '出口变动'}`);
    routerCtrl.refreshWq(true);
  }));

  evOn(window, 'beforeunload', () => {
    disposeViewMotion();
    appearanceCtrl.disposeLook();
    homeCtrl.disposeHome();
    routerCtrl.disposeNav();
    bridgeCtrl.stopRec();
    clearToastTimer();
    if (tunnelRefreshTimer !== null) window.clearTimeout(tunnelRefreshTimer);
    if (activityRefreshTimer !== null) window.clearTimeout(activityRefreshTimer);
    if (dayRolloverTimer !== null) window.clearInterval(dayRolloverTimer);
    if (liveRateDecayTimer !== null) window.clearTimeout(liveRateDecayTimer);
    for (const fn of unlisteners) {
      try { fn(); } catch {}
    }
  });

  homeCtrl.applyMods(s.mods);
  homeCtrl.renderModPrefs();
  homeCtrl.renderMon(quotaStore.getSnap());
  routerCtrl.renderWqHome();
  homeCtrl.renderSess();
  routerCtrl.renderToolboxes();
  appearanceCtrl.syncWinBehav(s.wb);

  if (isTauriRuntime()) {
    void Promise.allSettled([
      refresh(),
      homeCtrl.refreshMon(false),
      routerCtrl.refreshWqHome(),
      routerCtrl.refreshHub(),
      homeCtrl.refreshSess(),
      homeCtrl.loadCps(),
      ipc.getTokenStats().then((stats) => applyTokenStats(stats, true)),
      ipc.getAutostart().then((en) => { if (optAutostart) optAutostart.checked = en; }),
      ipc.getRemoteConfigState().then((rc) => bridgeCtrl.applyRc(rc)),
    ]);

    let lastRenderedDayKey = localTodayKey();
    let lastVisibleRefreshMs = Date.now();
    dayRolloverTimer = window.setInterval(() => {
      if (document.hidden) return;
      const nowKey = localTodayKey();
      if (nowKey !== lastRenderedDayKey) {
        lastRenderedDayKey = nowKey;
        quiet(homeCtrl.refreshMon(false));
      }
    }, 60_000);
    evOn(document, 'visibilitychange', () => {
      routerCtrl.syncWqPoll();
      if (document.visibilityState !== 'visible') return bridgeCtrl.stopRec();
      if (uiStore.getView() === 'webquota') routerCtrl.refreshWq(true);
      const snap = appStore.get();
      if (snap?.tunnel_state.phase === 'DegradedReconnecting') {
        bridgeCtrl.renderTun(snap.tunnel_state, snap.kill_switched, snap);
      }
      const hadDirtyState = dirtyState;
      flushDeferredPanelUpdates();
      quiet(ipc.getTokenStats().then((stats) => applyTokenStats(stats, false)));
      const nowMs = Date.now();
      const nowKey = localTodayKey();
      if (nowKey !== lastRenderedDayKey || nowMs - lastVisibleRefreshMs >= 45_000) {
        lastRenderedDayKey = nowKey;
        lastVisibleRefreshMs = nowMs;
        quiet(homeCtrl.refreshMon(false));
        quiet(routerCtrl.refreshHub());
        if (!hadDirtyState) quiet(refresh());
      }
    });
  }

  evOn(window, 'error', (ev) => console.error('[Axon panel error]', ev.message));
  evOn(window, 'unhandledrejection', (ev) => console.error('[Axon panel rejection]', ev.reason));
}

if (typeof document !== 'undefined') {
  const start = () => {
    void initWindowLocale();
    initPanelUi();
    installBrandGuard({ brandSelector: '.brand-mark', expectedTokens: ['智枢'] });
  };
  if (document.readyState === 'loading') evOn(document, 'DOMContentLoaded', start);
  else start();
}
