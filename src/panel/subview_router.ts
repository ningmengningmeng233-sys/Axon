import { toggleDeepItemExpanded } from '../shared/analytics.ts';
import type { EnginesCenterController } from './engines_view.ts';
import type { HubTabId, HubWizardController } from './hub_wizard.ts';
import {
  buildToolboxHealth,
  buildToolboxItems,
  createCommandPalette,
  fireToolboxCard,
  pulseCmdkKeycaps,
  renderToolboxHomeCard,
  renderToolboxRail,
  renderToolboxView,
  syncCmdkKeycapButton,
  type CommandPaletteItem,
  type ToolboxStateInput,
} from './toolbox_view.ts';
import type { MultiInstanceController } from './multi_instance_view.ts';
import type { WebQuotaController } from './webquota_view.ts';
import { type IconName } from '../shared/icons.ts';
import { ipc, isTauriRuntime, type DashboardTab, type TunnelState } from '../shared/ipc.ts';
import { basenameOfPath, byId, domBtn, domEl, evOn, setAttr } from '../shared/format.ts';
import { THEME_PRESETS } from '../shared/themes.ts';
import { groupActivitiesFallback } from './logic.ts';
import {
  appearanceCtrl,
  appStore,
  bridgeCtrl,
  buttonById,
  coreCtrl,
  fail,
  failMsg,
  homeCtrl,
  inputById,
  isActivePanelView,
  loadLazy,
  onClick,
  PANEL_VIEW_LABELS,
  PANEL_VIEW_ORDER,
  quotaStore,
  registerRouterCtrl,
  setChk,
  settingsCtrl,
  setTxt,
  toast,
  uiStore,
  type ActivePanelView,
  type PanelCtx,
} from './ctx.ts';

import {
  getToolboxCmdkKeywords,
  HAS_FEAT_MULTI_INSTANCE,
  HAS_FEAT_RULES,
} from '../shared/channel.ts';

export type WebQuotaMod = typeof import('./webquota_view.ts');
export type AnalyticsMod = typeof import('./analytics_views.ts');
export type MultiInstanceMod = typeof import('./multi_instance_view.ts');

export function initSubviewRouter(ctx: PanelCtx): void {
  const { modulesFlow, s } = ctx;
  const viewSwitcherMenu = byId('view-switcher-menu');
  const btnViewMenu = buttonById('btn-view-menu');
  const diagOutput = byId('diag-output');
  const optTaskWatchdog = inputById('opt-task-watchdog');

  let webquotaPollTimer: number | null = null;
  let envShieldSpotlightTimer: number | null = null;
  let webQuotaView: WebQuotaController | null = null;
  let webQuotaModPromise: Promise<WebQuotaMod | null> | null = null;
  let multiInstView: MultiInstanceController | null = null;
  let multiInstModPromise: Promise<MultiInstanceMod | null> | null = null;
  let multiInstStats = { running: 0, total: 0 };
  let analyticsModPromise: Promise<AnalyticsMod | null> | null = null;
  let hubWizard: HubWizardController | null = null;
  let hubWizardPromise: Promise<HubWizardController> | null = null;
  let pendingHub401 = false;
  let enginesCenter: EnginesCenterController | null = null;
  let enginesCenterPromise: Promise<EnginesCenterController | null> | null = null;
  let enginesAutoScanned = false;
  let webquotaReqSeq = 0;
  let hubSnapReqSeq = 0;
  let watchdogBusy = false;

  const ensureWebQuotaMod = () =>
    loadLazy(() => webQuotaModPromise, (p) => { webQuotaModPromise = p; }, () => import('./webquota_view.ts'), '加载网页额度模块失败', failMsg);
  const ensureAnalyticsViews = () =>
    loadLazy(() => analyticsModPromise, (p) => { analyticsModPromise = p; }, () => import('./analytics_views.ts'), '加载用量分析模块失败', failMsg);
  const withAnalytics = (fn: (m: AnalyticsMod) => void): void => {
    void ensureAnalyticsViews().then((m) => { if (m) fn(m); });
  };

  const runExportDiagnosticBundle = async () => {
    if (!isTauriRuntime()) return toast('仅桌面端支持导出脱敏诊断包');
    toast('正在打包脱敏诊断信息…');
    try {
      const res = await ipc.exportDiagnosticBundle(diagOutput?.textContent || null);
      const kb = Math.max(1, Math.round(res.size_bytes / 1024));
      toast(`已导出诊断包 ${res.filename}（${kb} KB），已在文件夹中定位`);
    } catch (err) {
      failMsg('导出脱敏诊断包失败')(err);
    }
  };

  const ensureEnginesCenter = (forceRefresh = false) => {
    const host = byId('engine-center-host');
    if (!host) return;
    const shouldForce = forceRefresh || (!enginesAutoScanned && !enginesCenter?.getSnapshot());
    if (shouldForce) enginesAutoScanned = true;
    if (enginesCenter) {
      void enginesCenter.refresh(shouldForce);
      return;
    }
    if (!enginesCenterPromise) {
      enginesCenterPromise = import('./engines_view.ts')
        .then(({ createEnginesCenterController }) => {
          const ctrl = createEnginesCenterController(host, {
            showToast: toast,
            getNetDiagNote: () => diagOutput?.textContent || null,
            onExportBundle: runExportDiagnosticBundle,
          });
          enginesCenter = ctrl;
          return ctrl;
        })
        .catch((err) => {
          enginesCenterPromise = null;
          failMsg('加载引擎中心失败')(err);
          return null;
        });
    }
    void enginesCenterPromise.then((ctrl) => ctrl?.refresh(shouldForce));
  };

  const ensureHubWizard = (): Promise<HubWizardController> => {
    if (hubWizard) return Promise.resolve(hubWizard);
    if (!hubWizardPromise) {
      hubWizardPromise = import('./hub_wizard.ts')
        .then(({ initHubWizard }) => {
          const ctrl = initHubWizard({
            showToast: toast,
            onRefreshMainState: () => coreCtrl.refresh(),
            onSnapshot: (snap) => { s.hub = snap; renderAllToolboxes(); },
            getAppState: () => appStore.get(),
            isCloudBlocked: () => Boolean(s.rc?.force_blocked),
            getRemoteConfig: () => s.rc,
            bindOpenTrigger: false,
            onOpen: () => { settingsCtrl.closeMenus(); settingsCtrl.closeMenuEd(); settingsCtrl.closeSetDrawer(); },
          });
          hubWizard = ctrl;
          if (pendingHub401) ctrl.onUnauthorized();
          return ctrl;
        })
        .catch((err) => { hubWizardPromise = null; throw err; });
    }
    return hubWizardPromise;
  };

  const openHubWizard = (tab: HubTabId = 'home') => {
    void ensureHubWizard().then((ctrl) => ctrl.open(tab)).catch(failMsg('打开连接向导失败'));
  };

  const openDashboard = (tab: DashboardTab = 'overview', modelHint?: string) => {
    if (!isTauriRuntime()) return toast('用量统计需在桌面端运行');
    void ipc.openDashboardWindow(tab, modelHint ?? null).catch(failMsg('打开用量统计失败'));
  };

  const openAgentRules = (instanceId: string | null = null, targetId: string | null = null) => {
    const snap = appStore.get();
    const enabled = HAS_FEAT_RULES && snap?.feat_agent_rules !== false;
    if (!enabled) {
      toast('当前为 Lite 精简版，未内置规则与提示词中心，请下载 Full 开箱版使用');
      return;
    }
    if (!isTauriRuntime()) return toast('规则与提示词中心需在桌面端运行');
    void ipc
      .openDashboardRules({ instance_id: instanceId, target_id: targetId })
      .catch(failMsg('打开规则与提示词中心失败'));
  };

  const renderMultiInstanceLiteGuide = (host: HTMLElement) => {
    host.replaceChildren();
    const box = domEl('section', 'home-card mi-lite-guide');
    const title = domEl('div', 'mi-lite-title', '客户端多开管理器 · Full 开箱版专属');
    const desc = domEl(
      'p',
      'mi-lite-desc',
      '当前运行的 Lite 精简版为严守 6 MiB 体积上限未内置多开管理器。下载 Full 开箱版即可获得 16 款 AI 客户端隔离多开、桌面快捷启动与 ZCode 防串号修复。',
    );
    const acts = domEl('div', 'mi-lite-actions');
    const backBtn = domBtn('micro-btn', '返回工具箱', () => switchPanelView('toolbox'));
    acts.append(backBtn);
    box.append(title, desc, acts);
    host.append(box);
  };

  const ensureMultiInstanceView = async (): Promise<MultiInstanceController | null> => {
    const host = byId('panel-multi-instance-view');
    if (!host) return null;
    const snap = appStore.get();
    if (!HAS_FEAT_MULTI_INSTANCE || snap?.feat_multi_instance === false) {
      renderMultiInstanceLiteGuide(host);
      return null;
    }
    if (multiInstView) return multiInstView;
    const mod = await loadLazy(
      () => multiInstModPromise,
      (p) => { multiInstModPromise = p; },
      () => import('./multi_instance_view.ts'),
      '加载多开管理器模块失败',
      failMsg,
    );
    if (!mod) return null;
    if (!multiInstView) {
      multiInstView = mod.createMultiInstanceView(host, {
        showToast: toast,
        onOpenInstanceRules: (instanceId) => openAgentRules(instanceId, null),
        onStatsChange: (running, total) => {
          multiInstStats = { running, total };
          renderAllToolboxes();
        },
        getRulesEnabled: () => HAS_FEAT_RULES && appStore.get()?.feat_agent_rules !== false,
      });
    }
    return multiInstView;
  };

  const toggleWatchdogInline = () => {
    if (watchdogBusy) return;
    const snap = appStore.get();
    const cur = snap?.config.task_watchdog_enabled ?? true;
    const next = !cur;
    const msg = next ? '已开启「AI 完工提醒」' : '已关闭「AI 完工提醒」';
    if (!isTauriRuntime()) {
      if (snap) snap.config.task_watchdog_enabled = next;
      setChk(optTaskWatchdog, next);
      renderAllToolboxes();
      toast(msg);
      return;
    }
    watchdogBusy = true;
    void ipc.saveSettings({ task_watchdog_enabled: next }).then((nextSnap) => {
      coreCtrl.commit(nextSnap);
      toast(msg);
    }).catch(failMsg('切换完工提醒失败')).finally(() => { watchdogBusy = false; });
  };

  const refreshHubSnapSilent = async () => {
    if (!isTauriRuntime()) return;
    const seq = ++hubSnapReqSeq;
    try {
      const snap = await ipc.getHubSnapshot(false);
      if (seq !== hubSnapReqSeq) return;
      s.hub = snap;
      renderAllToolboxes();
    } catch {}
  };

  const openWebQuotaSpotlight = (selector: string) => {
    switchPanelView('webquota');
    const spotlight = () => {
      const card = byId('panel-webquota-view')?.querySelector<HTMLElement>(selector);
      if (!card) return;
      card.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
      card.classList.remove('is-spotlight');
      void card.offsetWidth;
      card.classList.add('is-spotlight');
      if (envShieldSpotlightTimer !== null) window.clearTimeout(envShieldSpotlightTimer);
      envShieldSpotlightTimer = window.setTimeout(() => {
        card.classList.remove('is-spotlight');
        envShieldSpotlightTimer = null;
      }, 1650);
    };
    void ensureWebQuotaView().then(() => window.requestAnimationFrame(() => window.setTimeout(spotlight, 60)));
  };

  const getToolboxInput = (): ToolboxStateInput => {
    const presetMeta = THEME_PRESETS.find((p) => p.id === s.app.theme_preset) ?? THEME_PRESETS[0];
    const snap = appStore.get();
    const rawEvents = snap?.recent_activities ?? [];
    const groupsCount = s.sess.length > 0 ? s.sess.length : groupActivitiesFallback(rawEvents, snap?.active_workspace_id ?? '').length;
    return {
      appSnap: snap,
      hubSnap: s.hub,
      webQuota: s.wq,
      envShield: s.es,
      sessionGroupsCount: groupsCount,
      undoableCount: s.cps.filter((c) => !c.undone).length,
      appearanceLabel: presetMeta.label,
      instancesRunningCount: multiInstStats.running,
      instancesTotalCount: multiInstStats.total,
      featAgentRules: HAS_FEAT_RULES && snap?.feat_agent_rules !== false,
      featMultiInstance: HAS_FEAT_MULTI_INSTANCE && snap?.feat_multi_instance !== false,
    };
  };

  const getToolboxActions = () => ({
    onOpenDreamSkin: () => appearanceCtrl.openDreamSkin(),
    onOpenAgyLab: () => openWebQuotaSpotlight('[data-wq-target="lab"]'),
    onOpenLocalGateways: () => openHubWizard('apps'),
    onOpenWebQuota: () => switchPanelView('webquota'),
    onOpenEnvShield: () => openWebQuotaSpotlight('.es-card'),
    onOpenHubWizard: () => openHubWizard('home'),
    onOpenFingerprint: () => openDashboard('fingerprint'),
    onToggleWatchdog: () => toggleWatchdogInline(),
    onOpenSessions: () => switchPanelView('sessions'),
    onOpenOrbRules: () => settingsCtrl.openSetGroup('window'),
    onOpenAgentRules: () => openAgentRules(null, null),
    onOpenMultiInstance: () => switchPanelView('multi-instance'),
    onOpenToolboxView: () => switchPanelView('toolbox'),
    onOpenApprovals: () => { if (isTauriRuntime()) void ipc.focusApprovalWindow().catch(fail); },
    onOpenCmdK: () => cmdPalette.open(),
  });

  const cmdPalette = createCommandPalette((): CommandPaletteItem[] => {
    const tbItems = buildToolboxItems(getToolboxInput());
    const a = getToolboxActions();
    const kw = getToolboxCmdkKeywords();
    const isLight = s.app.theme_preset === 'daylight-crystal';
    const snap = appStore.get();
    return [
      ...tbItems.map((it) => ({
        id: it.id, icon: it.icon, title: it.title, desc: it.desc, keywords: kw[it.id] ?? '', badge: it.status,
        run: () => fireToolboxCard(it.id, a),
      })),
      {
        id: 'toggle-full-auto', icon: 'bolt', title: '切换全自动模式',
        desc: snap?.workspace_full_auto ? '已开启 · 点击关闭' : '关闭中 · 点击开启免常规弹窗',
        keywords: 'full auto 审批', badge: snap?.workspace_full_auto ? '开启' : '关闭',
        run: () => byId('btn-ws-full-auto')?.click(),
      },
      {
        id: 'toggle-theme', icon: 'sparkle',
        title: isLight ? '切到深色皮肤（黑曜光学）' : '切到浅色皮肤（白昼冷晶）',
        desc: '一键切换亮暗皮肤', keywords: 'theme skin dark light 亮暗 换肤',
        run: () => appearanceCtrl.applyPreset(THEME_PRESETS.find((p) => p.id === (isLight ? 'obsidian-prism' : 'daylight-crystal')) ?? THEME_PRESETS[0]),
      },
      {
        id: 'open-dashboard', icon: 'chart', title: '打开用量统计仪表板',
        desc: '热力图、趋势、验真与账单导出', keywords: 'dashboard',
        run: () => openDashboard('overview'),
      },
      {
        id: 'engine-versions', icon: 'apps', title: '内置引擎版本与升级',
        desc: '检查并 SHA-256 校验升级 tokscale / 网关 / mihomo / cloudflared',
        keywords: 'engine version tokscale mihomo cloudflared 升级 崩溃',
        run: () => { settingsCtrl.openSetGroup('general'); ensureEnginesCenter(true); },
      },
      {
        id: 'export-diag-bundle', icon: 'shield', title: '一键导出脱敏诊断包',
        desc: '打包系统环境、引擎版本、崩溃与脱敏日志并打开文件夹',
        keywords: 'diagnostic bundle export crash log 诊断 排障 崩溃',
        run: () => void runExportDiagnosticBundle(),
      },
      ...(['home', 'tools', 'projects', 'models', 'trends'] as const).map((v) => ({
        id: `view-${v}`,
        icon: (v === 'trends' ? 'chart' : v === 'projects' ? 'folder' : 'apps') as IconName,
        title: `切到「${PANEL_VIEW_LABELS[v]}」`,
        desc: '切换主面板视图',
        keywords: v,
        run: () => switchPanelView(v),
      })),
    ];
  });

  const renderAllToolboxes = () => {
    const tbInput = getToolboxInput();
    const items = buildToolboxItems(tbInput);
    const health = buildToolboxHealth(tbInput, items);
    const actions = getToolboxActions();
    renderToolboxRail(byId('toolbox-rail-list'), byId('tb-rail-meta'), items, actions, true, health);
    renderToolboxHomeCard(byId('card-toolbox'), items, actions, health);
    if (uiStore.getView() === 'toolbox') renderToolboxView(byId('panel-toolbox-view'), items, actions, health);
  };

  const ensureWebQuotaView = async (): Promise<WebQuotaController | null> => {
    if (webQuotaView) return webQuotaView;
    const webquotaStage = byId('panel-webquota-view');
    if (!webquotaStage) return null;
    const mod = await ensureWebQuotaMod();
    if (!mod) return null;
    if (!webQuotaView) {
      webQuotaView = mod.createWebQuotaView(webquotaStage, {
        showToast: toast,
        onStatusChange: (next) => { s.wq = next; renderHomeWebQuotaCard(); },
        onEnvShieldChange: (next) => { s.es = next; renderAllToolboxes(); },
        onOpenNetDiag: () => settingsCtrl.openSetGroup('bridge'),
        onOpenGeminiWizard: () => openHubWizard('gemini'),
      });
    }
    return webQuotaView;
  };

  const renderHomeWebQuotaCard = () => {
    void ensureWebQuotaMod().then((mod) => {
      mod?.renderWebQuotaHomeCard(byId('card-webquota'), s.wq, {
        onOpenManage: () => switchPanelView('webquota'),
        onEnableAndOpen: () => {
          switchPanelView('webquota');
          if (isTauriRuntime()) {
            void ipc.webquotaEnable(true).then((next) => {
              s.wq = next;
              renderHomeWebQuotaCard();
              void ensureWebQuotaView().then((v) => v?.refresh());
            }).catch(failMsg('开启网页额度失败'));
          }
        },
        showToast: toast,
      });
    });
    renderAllToolboxes();
  };

  const refreshHomeWebQuota = async () => {
    const seq = ++webquotaReqSeq;
    try {
      const [wqRes, esRes] = await Promise.allSettled([ipc.getWebQuotaStatus(), ipc.envShieldSnapshot()]);
      if (seq !== webquotaReqSeq) return;
      if (wqRes.status === 'fulfilled') s.wq = wqRes.value;
      if (esRes.status === 'fulfilled') s.es = esRes.value;
      renderHomeWebQuotaCard();
    } catch {}
  };

  const syncWebQuotaPolling = () => {
    const shouldPoll = isTauriRuntime() && !document.hidden && uiStore.getView() === 'webquota';
    if (!shouldPoll) {
      if (webquotaPollTimer !== null) { window.clearInterval(webquotaPollTimer); webquotaPollTimer = null; }
      return;
    }
    if (webquotaPollTimer === null) {
      webquotaPollTimer = window.setInterval(() => {
        if (!document.hidden && uiStore.getView() === 'webquota') void webQuotaView?.refresh(true);
      }, 5000);
    }
  };

  const openTrendsWithContext = () => {
    const per = quotaStore.getPeriod();
    s.tv = {
      ...s.tv,
      days: per === 'last30d' || per === 'month' ? 30 : per === 'all' ? 90 : 7,
    };
    switchPanelView('trends');
  };

  const currentWorkspaceMetaLabel = () => {
    const snap = appStore.get();
    const wsPath = snap?.config.active_workspace;
    if (!wsPath) return '未选工作区';
    return `${basenameOfPath(wsPath)}${snap?.active_workspace_readonly ? ' · 只读' : ''}`;
  };

  const renderActiveSubview = () => {
    const curView = uiStore.getView();
    const stages: Array<[string, ActivePanelView]> = [
      ['panel-tools-view', 'tools'],
      ['panel-projects-view', 'projects'],
      ['panel-models-view', 'models'],
      ['panel-trends-view', 'trends'],
      ['panel-sessions-view', 'sessions'],
      ['panel-webquota-view', 'webquota'],
      ['panel-multi-instance-view', 'multi-instance'],
      ['panel-toolbox-view', 'toolbox'],
    ];

    modulesFlow.hidden = curView !== 'home';
    for (const [id, view] of stages) {
      const stage = byId(id);
      if (stage) stage.hidden = curView !== view;
    }

    setTxt('view-cycle-label', PANEL_VIEW_LABELS[curView]);
    const cycleIcon = byId('view-cycle-icon');
    const srcSvg = viewSwitcherMenu?.querySelector(`[data-panel-view="${curView}"] svg`);
    if (cycleIcon && srcSvg) {
      const cloned = srcSvg.cloneNode(true) as SVGElement;
      setAttr(cloned, 'width', '12');
      setAttr(cloned, 'height', '12');
      cycleIcon.replaceChildren(cloned);
    }

    document.querySelectorAll<HTMLButtonElement>('[data-panel-view]').forEach((btn) => {
      const active = btn.dataset.panelView === curView;
      btn.classList.toggle('active', active);
      setAttr(btn, 'aria-selected', String(active));
      if (btn.classList.contains('quick-pill')) btn.hidden = active;
    });

    bridgeCtrl.syncBridge();

    if (curView === 'trends') {
      withAnalytics(({ renderTrendsCompareView }) => {
        if (uiStore.getView() !== 'trends') return;
        renderTrendsCompareView(byId('panel-trends-view'), quotaStore.getSnap(), quotaStore.getCurrency(), s.tv, {
          onChangeDays: (days) => { s.tv = { ...s.tv, days }; renderActiveSubview(); },
          onChangeMetric: (metric) => { s.tv = { ...s.tv, metric }; renderActiveSubview(); },
          onChangeChartMode: (chartMode) => { s.tv = { ...s.tv, chartMode }; renderActiveSubview(); },
          onOpenWideDashboard: () => openDashboard('trends'),
          onForceScan: () => homeCtrl.forceScan(),
          workspaceLabel: currentWorkspaceMetaLabel(),
        });
      });
    } else if (curView === 'tools') {
      withAnalytics(({ renderToolsDeepView }) => {
        if (uiStore.getView() !== 'tools') return;
        const snap = quotaStore.getSnap();
        const per = quotaStore.getPeriod();
        renderToolsDeepView(byId('panel-tools-view'), snap, per, quotaStore.getCurrency(), s.tl, {
          onChangePeriod: (period) => { s.uPer = true; quotaStore.setPeriod(period); homeCtrl.renderOver(); homeCtrl.renderCli(); renderActiveSubview(); },
          onChangeSort: (sortBy) => { s.tl = { ...s.tl, sortBy }; renderActiveSubview(); },
          onToggleExpand: (clientId) => {
            const latestSnap = quotaStore.getSnap();
            const latestPer = quotaStore.getPeriod();
            const count = (latestSnap.periods[latestPer] ?? latestSnap.periods.today).clients.length;
            const next = toggleDeepItemExpanded(clientId, count, s.tl.expandedToolId, s.tl.collapsedToolIds);
            s.tl = { ...s.tl, expandedToolId: next.expandedId, collapsedToolIds: next.collapsedIds };
            renderActiveSubview();
          },
          onOpenWideDashboard: () => openDashboard('clients'),
        });
      });
    } else if (curView === 'projects') {
      withAnalytics(({ renderProjectsDeepView }) => {
        if (uiStore.getView() !== 'projects') return;
        const snap = quotaStore.getSnap();
        const per = quotaStore.getPeriod();
        renderProjectsDeepView(byId('panel-projects-view'), snap, per, quotaStore.getCurrency(), s.pj, {
          onChangePeriod: (period) => { s.uPer = true; quotaStore.setPeriod(period); homeCtrl.renderOver(); homeCtrl.renderCli(); renderActiveSubview(); },
          onChangeSort: (sortBy) => { s.pj = { ...s.pj, sortBy }; renderActiveSubview(); },
          onToggleExpand: (projectKey) => {
            const latestSnap = quotaStore.getSnap();
            const latestPer = quotaStore.getPeriod();
            const count = ((latestSnap.periods[latestPer] ?? latestSnap.periods.today).projects ?? []).length;
            const next = toggleDeepItemExpanded(projectKey, count, s.pj.expandedProjectKey, s.pj.collapsedProjectKeys);
            s.pj = { ...s.pj, expandedProjectKey: next.expandedId, collapsedProjectKeys: next.collapsedIds };
            renderActiveSubview();
          },
          onOpenWideDashboard: () => openDashboard('projects'),
          onForceScan: () => homeCtrl.forceScan(),
        });
      });
    } else if (curView === 'models') {
      withAnalytics(({ renderModelsDeepView }) => {
        if (uiStore.getView() !== 'models') return;
        renderModelsDeepView(byId('panel-models-view'), quotaStore.getSnap(), quotaStore.getPeriod(), quotaStore.getCurrency(), s.md, {
          onChangePeriod: (period) => { s.uPer = true; quotaStore.setPeriod(period); homeCtrl.renderOver(); homeCtrl.renderCli(); renderActiveSubview(); },
          onChangeSort: (sortBy) => { s.md = { ...s.md, sortBy }; renderActiveSubview(); },
          onOpenWideDashboard: () => openDashboard('clients'),
          onOpenFingerprint: (model) => openDashboard('fingerprint', model),
        });
      });
    } else if (curView === 'sessions') {
      homeCtrl.renderSess();
    } else if (curView === 'multi-instance') {
      void ensureMultiInstanceView().then((v) => { if (uiStore.getView() === 'multi-instance') void v?.refresh(); });
    } else if (curView === 'toolbox') {
      renderAllToolboxes();
    }
  };

  const switchPanelView = (view: ActivePanelView) => {
    const activePanelView = view;
    uiStore.setView(activePanelView);
    settingsCtrl.closeSetDrawer();
    homeCtrl.renderMonBar();
    renderActiveSubview();
    syncWebQuotaPolling();
    if (activePanelView === 'webquota') {
      void ensureWebQuotaView().then((v) => { if (uiStore.getView() === 'webquota') v?.refresh(); });
    }
    document.querySelectorAll<HTMLElement>('.view-stage').forEach((el) => { el.scrollTop = 0; });
    window.scrollTo?.(0, 0);
  };

  onClick('btn-quick-fingerprint', () => openDashboard('fingerprint'));
  onClick('btn-clients-dashboard', () => switchPanelView('tools'));
  onClick('btn-heatmap-compare', openTrendsWithContext);
  onClick('btn-sessions-dashboard', () => { bridgeCtrl.syncBridge(); switchPanelView('sessions'); });
  onClick('hero-delta-badge', openTrendsWithContext);
  onClick('btn-footer-dashboard', () => {
    const tabMap: Record<ActivePanelView, DashboardTab> = {
      home: 'overview',
      tools: 'clients',
      projects: 'projects',
      models: 'clients',
      trends: 'trends',
      sessions: 'sessions',
      webquota: 'overview',
      'multi-instance': 'rules',
      toolbox: 'overview',
    };
    const nextTab = tabMap[uiStore.getView()];
    if (nextTab === 'rules') openAgentRules(null, null);
    else openDashboard(nextTab);
  });

  onClick('btn-view-cycle', () => {
    const idx = PANEL_VIEW_ORDER.indexOf(uiStore.getView());
    settingsCtrl.closeMenus();
    switchPanelView(PANEL_VIEW_ORDER[(idx + 1) % PANEL_VIEW_ORDER.length]);
  });
  if (btnViewMenu) evOn(btnViewMenu, 'click', (ev) => {
    ev.stopPropagation();
    const willOpen = viewSwitcherMenu?.hidden ?? false;
    settingsCtrl.closeMenus();
    if (viewSwitcherMenu) viewSwitcherMenu.hidden = !willOpen;
    setAttr(btnViewMenu, 'aria-expanded', String(willOpen));
    btnViewMenu.classList.toggle('is-open', willOpen);
  });
  onClick('btn-bridge-toggle', (ev) => {
    ev.stopPropagation();
    bridgeCtrl.syncBridge();
    buttonById('btn-tunnel-toggle')?.focus();
  });
  document.querySelectorAll<HTMLButtonElement>('[data-panel-view]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const v = btn.dataset.panelView;
      if (!isActivePanelView(v)) return;
      settingsCtrl.closeMenus();
      switchPanelView(v);
    });
  });
  const heatmapWrap = byId('heatmap-wrap');
  evOn(heatmapWrap, 'click', () => openDashboard('overview'));
  evOn(heatmapWrap, 'keydown', (ev) => {
    if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); openDashboard('overview'); }
  });

  onClick('pending-approvals-badge', () => { if (isTauriRuntime()) void ipc.focusApprovalWindow().catch(fail); });
  syncCmdkKeycapButton(byId('btn-open-cmdk'));
  onClick('btn-open-cmdk', () => { pulseCmdkKeycaps(byId('btn-open-cmdk')); cmdPalette.open(); });
  onClick('btn-open-hub-wizard', () => openHubWizard('home'));

  registerRouterCtrl({
    withAnalytics,
    renderToolboxes: renderAllToolboxes,
    renderWqHome: renderHomeWebQuotaCard,
    refreshWqHome: refreshHomeWebQuota,
    refreshHub: refreshHubSnapSilent,
    syncWqPoll: syncWebQuotaPolling,
    refreshWq: (silent = true) => { void webQuotaView?.refresh(silent); },
    openTrends: openTrendsWithContext,
    renderSub: renderActiveSubview,
    goView: switchPanelView,
    openDashboard,
    openAgentRules,
    openHub: openHubWizard,
    closeHub: () => { hubWizard?.close(); },
    isHubOpen: () => Boolean(hubWizard?.isOpen()),
    onHubTun: (st: TunnelState) => { hubWizard?.onTunnelState(st); },
    onHubRc: () => { hubWizard?.onRemoteConfigUpdated(); },
    onHub401: () => { pendingHub401 = true; hubWizard?.onUnauthorized(); },
    ensureEng: ensureEnginesCenter,
    exportDiag: runExportDiagnosticBundle,
    cmdToggle: () => { pulseCmdkKeycaps(); cmdPalette.toggle(); },
    cmdIsOpen: () => cmdPalette.isOpen(),
    cmdClose: () => cmdPalette.close(),
    disposeNav: () => {
      if (webquotaPollTimer !== null) window.clearInterval(webquotaPollTimer);
      if (envShieldSpotlightTimer !== null) window.clearTimeout(envShieldSpotlightTimer);
      webQuotaView?.dispose();
      multiInstView?.dispose();
    },
  });
}
