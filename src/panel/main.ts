import {
  createOrbCanvasController,
  normalizeOrbSize,
  normalizeOrbSkin,
  ORB_SKINS,
  ORB_USAGE_TIERS,
  renderOrbSkinSnapshots,
  type OrbCanvasController,
  type OrbMeterTier,
  type OrbSizeTier,
  type OrbSkinId,
} from '../ball/orb_canvas.ts';
import {
  computePeriodComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
  localTodayKey,
  middleEllipsisModel,
} from '../shared/analytics.ts';
import {
  appendTokenSplitRail,
  renderHomeTrendSpline,
  renderModelsDeepView,
  renderModelSubRows,
  renderProjectsDeepView,
  renderToolsDeepView,
  renderTrendsCompareView,
  resolveUsageViewState,
  toggleDeepItemExpanded,
  type ModelsViewState,
  type ProjectsViewState,
  type ToolsViewState,
  type TrendsViewState,
} from './analytics_views.ts';
import type { HubTabId, HubWizardController } from './hub_wizard.ts';
import type { EnginesCenterController } from './engines_view.ts';
import {
  buildToolboxHealth,
  buildToolboxItems,
  createCommandPalette,
  fireToolboxCard,
  renderToolboxHomeCard,
  renderToolboxRail,
  renderToolboxView,
  type CommandPaletteItem,
  type ToolboxStateInput,
} from './toolbox_view.ts';
import {
  createWebQuotaView,
  renderWebQuotaHomeCard,
  type WebQuotaController,
} from './webquota_view.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';
import { renderIcon, renderIconHtml, type IconName } from '../shared/icons.ts';
import {
  askConfirm,
  classifyActionableError,
  createEmptyMonitorSnapshot,
  DEFAULT_APPEARANCE_CONFIG,
  DEFAULT_HOME_MODULE_PREFS,
  DEFAULT_MONITOR_CONFIG,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  listenEvent,
  TAURI_EVENTS,
  type ActivityEvent,
  type ActivitySessionGroup,
  type AppearanceConfig,
  type AppearanceUpdatedPayload,
  type AppStateSnapshot,
  type BallPrefsPayload,
  type BallStateEvent,
  type CheckpointSummary,
  type CurrencyCode,
  type EnvShieldSnapshotDto,
  type ExportFormat,
  type HomeModuleId,
  type HomeModulePref,
  type HubSnapshot,
  type LimitProviderStatus,
  type McpClientConnectedEvent,
  type MonitorConfig,
  type MonitorSnapshot,
  type RecoveryActionKind,
  type RemoteConfigState,
  type SwitchWorkspaceOutcome,
  type TokenStatsSnapshot,
  type TunnelKind,
  type TunnelState,
  type UsagePeriodKey,
  type WebQuotaStatus,
  type WindowBehavior,
  type WindowsBackdrop,
  type WorkspaceRulesPayload,
} from '../shared/ipc.ts';
import {
  animateRollingText,
  attachHoldToConfirm,
  attachSlidingIndicator,
  flashCopySuccess,
} from '../shared/ui_moments.ts';
import {
  createVerticalDragSnapshot,
  edgeScrollDelta,
  formatCompactTokens,
  formatMoneyFromUsd,
  formatReadableMoneyFromUsd,
  formatRelativeTime,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getRateHeatColor,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
  HOME_MODULE_META,
  normalizeHomeModules,
  reorderHomeModules,
  resolveVerticalDrag,
  resolveWorkspaceLabel,
} from '../shared/format.ts';
import {
  applyAppearanceToDocument,
  clearBackgroundCache,
  primeBackgroundCache,
  syncCustomBackground,
  THEME_PRESETS,
  type ThemePreset,
} from '../shared/themes.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { installPrismPointerFx } from '../shared/prism_fx.ts';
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
  tunnelRetryDelaySeconds,
  formatVersionBlockText,
  formatVersionUpdateText,
  getWindowBehaviorMeta,
  groupActivitiesFallback,
  isLocalFallbackState,
  isMiniCardViewport,
  isSafeHttpUrl,
  LIMIT_PROVIDER_CATALOG,
  nextWindowBehavior,
  PANEL_VIEWS,
  parseIgnorePatternSet,
  parseUnifiedDiffLines,
  PERIOD_SCOPES,
  selectDiskFallbackCheckpoints,
  shouldShowUpdateBanner,
  splitMcpEndpointAndToken,
  toggleIgnorePresetText,
  type McpCopyMode,
  type SettingsSearchItem,
} from './logic.ts';

export {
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

const CUSTOM_SKIN_KEY = 'lingoball.v2.customSkinDataUrl';
const DISMISSED_VER_KEY = 'lingohub.v2.dismissedVer';
const TOOL_LABELS: Readonly<Record<string, string>> = {
  workspace_info: '文件夹信息',
  list_directory: '查看文件夹',
  find_files: '找文件',
  search_text: '搜文本',
  read_file: '读文件',
  read_files: '批量读',
  write_file: '写文件',
  edit_file: '改文件',
  write_binary_file: '写二进制',
  delete_path: '删文件',
  move_path: '移文件',
  run_command: '跑命令',
  manage_job: '后台任务',
};
const STATUS_LABELS: Readonly<Record<string, string>> = {
  Running: '执行中',
  Success: '成功',
  Denied: '已拒绝',
  Unchanged: '未变更',
  Failed: '失败',
};

const CH_META: ReadonlyArray<readonly [TunnelKind, string, string]> = [
  ['ngrok', '固定域名', '固定域名 · 连接密码'],
  ['cloudflare', '免注册线路', '10 秒就通'],
  ['tailscale', 'Tailscale', '本机稳定直连'],
  ['custom', '自建', '自定义中转地址'],
  ['none', '本机', '仅本机使用'],
];

type ActivePanelView = 'home' | 'tools' | 'projects' | 'models' | 'trends' | 'sessions' | 'webquota' | 'toolbox';

const PANEL_VIEW_ORDER: readonly ActivePanelView[] = [
  'home',
  'tools',
  'projects',
  'models',
  'trends',
  'sessions',
  'webquota',
  'toolbox',
];

const PANEL_VIEW_LABELS: Readonly<Record<ActivePanelView, string>> = {
  home: '主页',
  tools: '软件',
  projects: '项目',
  models: '模型',
  trends: '趋势',
  sessions: '记录',
  webquota: '网页额度',
  toolbox: '工具箱',
};

function isActivePanelView(value: string | undefined): value is ActivePanelView {
  return Boolean(value && value in PANEL_VIEW_LABELS);
}

function mkBtn(className: string, text?: string, disabled = false): HTMLButtonElement {
  const b = mk('button', className, text);
  b.type = 'button';
  if (disabled) b.disabled = true;
  return b;
}
const evOn = (el: EventTarget | null | undefined, ev: string, fn: (e: any) => void): void => { el?.addEventListener(ev, fn as EventListener); };

function mk<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}

function byId(id: string): HTMLElement | null {
  return document.getElementById(id);
}

function inputById(id: string): HTMLInputElement | null {
  const el = document.getElementById(id);
  return el instanceof HTMLInputElement ? el : null;
}

function selectById(id: string): HTMLSelectElement | null {
  const el = document.getElementById(id);
  return el instanceof HTMLSelectElement ? el : null;
}

function textareaById(id: string): HTMLTextAreaElement | null {
  const el = document.getElementById(id);
  return el instanceof HTMLTextAreaElement ? el : null;
}

function buttonById(id: string): HTMLButtonElement | null {
  const el = document.getElementById(id);
  return el instanceof HTMLButtonElement ? el : null;
}

function basenameOf(p: string | null | undefined): string {
  if (!p) return '未选文件夹';
  const clean = p.replace(/[\\/]+$/, '');
  const idx = Math.max(clean.lastIndexOf('/'), clean.lastIndexOf('\\'));
  return idx >= 0 ? clean.slice(idx + 1) || clean : clean;
}

export function bindExtraWorkspaces(
  addButton: HTMLButtonElement | null,
  bar: HTMLElement | null,
  refreshState: () => Promise<void>,
  showToast: (msg: string) => void,
  failMsg: (prefix: string) => (err: unknown) => void,
) {
  const change = async (button: HTMLButtonElement, path?: string) => {
    if (button.disabled) return;
    button.disabled = true;
    try {
      if (path === undefined) {
        if (!(await ipc.addWorkspaceFolder())) return;
        showToast('已添加同时授权目录（连接地址不变）');
      } else {
        await ipc.removeWorkspaceFolder(path);
        showToast('已移除授权目录');
      }
      await refreshState().catch(failMsg('刷新目录失败'));
    } catch (err) {
      failMsg(path === undefined ? '添加目录失败' : '移除目录失败')(err);
    } finally {
      button.disabled = false;
    }
  };
  addButton?.addEventListener('click', () => change(addButton));

  // 后台状态刷新时保留原按钮的焦点和操作中的禁用状态。
  let displayed: readonly string[] = [];
  return (paths: readonly string[] = []) => {
    if (!bar || (paths.length === displayed.length && paths.every((p, i) => p === displayed[i]))) return;
    displayed = paths;
    bar.hidden = paths.length === 0;
    bar.replaceChildren();
    if (bar.hidden) return;
    bar.append(mk('span', 'ws-extra-label', '同时授权：'));
    for (const path of paths) {
      const chip = mk('span', 'ws-exc-chip');
      chip.title = path;
      const remove = mkBtn('ws-exc-revoke', '×');
      remove.setAttribute('aria-label', `移除授权目录 ${path}`);
      evOn(remove, 'click', () => change(remove, path));
      chip.append(mk('span', 'ws-exc-text', basenameOf(path)), remove);
      bar.append(chip);
    }
  };
}

function isTunnelKind(value: string | undefined): value is TunnelKind {
  return value === 'ngrok' || value === 'cloudflare' || value === 'tailscale' || value === 'custom' || value === 'none';
}

function isUsagePeriodKey(value: string | undefined): value is UsagePeriodKey {
  return value === 'today' || value === 'week' || value === 'last7d' || value === 'month' || value === 'last30d' || value === 'all';
}

function isWindowBehavior(value: string | undefined): value is WindowBehavior {
  return value === 'topmost' || value === 'normal' || value === 'desktop';
}

function isExportFormat(value: string | undefined): value is ExportFormat {
  return value === 'csv' || value === 'json' || value === 'html';
}

function isCopyMode(value: string | undefined): value is McpCopyMode {
  return value === 'url' || value === 'json' || value === 'cherry' || value === 'header' || value === 'endpoint' || value === 'token';
}

export function classifyToastTone(msg: string): 'ok' | 'warn' | 'err' | 'info' {
  if (/失败|错误|不可|无法|拒绝|未通过|过期|异常|超时/.test(msg)) return 'err';
  if (/只读|注意|未找到|暂未|至少|请先|没有可|暂不|暂无/.test(msg)) return 'warn';
  if (/已(开启|切|复|完|添|移|撤|还|收|保|清|刷|设|断|恢|显|隐|更|授|连|启)/.test(msg)) return 'ok';
  return 'info';
}

function initPanelUi(): void {
  const shell = byId('app-shell');
  const modulesFlow = byId('home-modules-flow');
  const heroTokens = byId('hero-tokens');
  if (!shell || !modulesFlow || !heroTokens) return;

  const setTxt = (id: string, value: string) => {
    const el = byId(id);
    if (el && el.textContent !== value) el.textContent = value;
  };
  const setHid = (id: string, hidden: boolean) => {
    const el = byId(id);
    if (el) el.hidden = hidden;
  };
  const setChk = (el: HTMLInputElement | null, checked: boolean) => {
    if (el) el.checked = checked;
  };
  const onClick = (id: string, fn: (ev: MouseEvent) => void) => {
    byId(id)?.addEventListener('click', fn);
  };

  const chQuickMenu = byId('ch-quick-menu');
  const statusPillBtn = buttonById('status-latency-pill');
  const copyPresetMenu = byId('copy-preset-menu');
  const btnCopyMenu = buttonById('btn-copy-menu');
  const wsSelectMenu = byId('ws-select-menu');
  const wsSelectTrigger = buttonById('ws-select-trigger');
  const viewSwitcherMenu = byId('view-switcher-menu');
  const btnViewMenu = buttonById('btn-view-menu');
  const wsMoreMenu = byId('ws-more-menu');
  const btnWsMore = buttonById('btn-ws-more');
  const skinPickerPopover = byId('skin-picker-popover');
  const btnSkinPicker = buttonById('btn-skin-picker');
  const settingsDrawer = byId('settings-drawer');
  const toastBar = byId('toast-bar');
  const btnTunnelToggle = buttonById('btn-tunnel-toggle');
  const btnWsTrust = buttonById('btn-ws-trust');
  const btnWsFullAuto = buttonById('btn-ws-full-auto');
  const btnWsReadonly = buttonById('btn-ws-readonly');
  const heatmapWrap = byId('heatmap-wrap');
  const heatmapTip = byId('heatmap-tip');
  const rawLogBox = byId('raw-log-box');
  const diagOutput = byId('diag-output');
  const btnCopyClash = buttonById('btn-copy-clash');
  const btnSaveRules = buttonById('btn-save-rules');
  const rulesIgnoreInput = textareaById('rules-ignore-input');
  const rulesMdInput = textareaById('rules-md-input');

  const inputNgrokToken = inputById('input-ngrok-token');
  const inputNgrokDomain = inputById('input-ngrok-domain');
  const selProxyMode = selectById('sel-proxy-mode');
  const chkCfNamed = inputById('chk-cf-named');
  const inputCfToken = inputById('input-cf-token');
  const inputCfPublicUrl = inputById('input-cf-public-url');
  const inputCustomUrl = inputById('input-custom-url');
  const inputCustomCfg = inputById('input-custom-cfg');

  const inputToggleShortcut = inputById('input-toggle-shortcut');
  const optAutostart = inputById('opt-autostart');
  const optKeepAwake = inputById('opt-keep-awake');
  const selDefaultPeriod = selectById('sel-default-period');
  const selCurrency = selectById('sel-currency');
  const selRefreshInterval = selectById('sel-refresh-interval');
  const selRelayPercent = selectById('sel-relay-percent');
  const optCredScan = inputById('opt-cred-scan');
  const optEdgeDock = inputById('opt-edge-dock');
  const selEdgeDockSide = selectById('sel-edge-dock-side');
  const optShowBall = inputById('opt-show-ball');
  const optTaskWatchdog = inputById('opt-task-watchdog');
  const optTaskWatchdogSound = inputById('opt-task-watchdog-sound');
  const inputDailyBudget = inputById('input-daily-budget');
  const selBudgetCurrency = selectById('sel-budget-currency');
  const optEdgePeek = inputById('opt-edge-peek');
  const optHideFs = inputById('opt-hide-fs');
  const optStealth = inputById('opt-stealth');
  const optAutoConnect = inputById('opt-auto-connect');
  const optAutoReconnect = inputById('opt-auto-reconnect');
  const optAutoRo = inputById('opt-auto-ro');
  const optAutoWrite = inputById('opt-auto-write');

  const sliderGlassOpacity = inputById('slider-glass-opacity');
  const sliderGlassBlur = inputById('slider-glass-blur');
  const sliderUiZoom = inputById('slider-ui-zoom');
  const selWindowsBackdrop = selectById('sel-windows-backdrop');
  const inputAccentColor = inputById('input-accent-color');
  const inputBgImage = inputById('input-bg-image');
  const sliderBgOpacity = inputById('slider-bg-opacity');
  const settingsSearchInput = inputById('settings-search-input');
  const btnClearSearch = buttonById('btn-clear-search');
  const selExportPeriod = selectById('sel-export-period');

  let currentSnap: AppStateSnapshot | null = null;
  let currentRemoteConfig: RemoteConfigState | null = null;
  let currentMonitor: MonitorSnapshot = createEmptyMonitorSnapshot('CNY');
  let monitorHydrated = false;
  let currentSessions: ActivitySessionGroup[] = [];
  let currentCheckpoints: CheckpointSummary[] = [];
  let cloudConnWsId: string | null = null;
  let cloudConnWsName: string | null = null;
  let currentTokenStats: TokenStatsSnapshot | null = null;
  let currentPeriod: UsagePeriodKey = 'today';
  let currentCurrency: CurrencyCode = 'CNY';
  let currentAppearance: AppearanceConfig = { ...DEFAULT_APPEARANCE_CONFIG };
  let currentModulePrefs: HomeModulePref[] = DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m }));
  let currentWindowBehavior: WindowBehavior = 'normal';
  let activePanelView: ActivePanelView = 'home';
  let bridgeBarExpanded = true;
  let trendsViewState: TrendsViewState = { days: 14, metric: 'tokens', chartMode: 'area' };
  let toolsViewState: ToolsViewState = { sortBy: 'tokens', expandedToolId: null, collapsedToolIds: new Set() };
  let projectsViewState: ProjectsViewState = { sortBy: 'tokens', expandedProjectKey: null, collapsedProjectKeys: new Set() };
  let modelsViewState: ModelsViewState = { sortBy: 'tokens' };

  let expandedClientId: string | null = null;
  let expandedSessionId: string | null = null;
  let expandedCredProviderId: string | null = null;
  let userSelectedPeriod = false;
  let lastClashRules = '';
  let toastTimer: number | null = null;
  let appearanceSaveTimer: number | null = null;
  let reconnectTimer: number | null = null;
  let reconnectNextAtMs: number | null = null;
  let reconnectKey = '';
  let bannerKey = '';
  let tunnelRefreshTimer: number | null = null;
  let activityRefreshTimer: number | null = null;
  let dayRolloverTimer: number | null = null;
  let webquotaPollTimer: number | null = null;
  let envShieldSpotlightTimer: number | null = null;
  let currentWebQuota: WebQuotaStatus | null = null;
  let currentEnvShield: EnvShieldSnapshotDto | null = null;
  let currentHubSnap: HubSnapshot | null = null;
  let webQuotaView: WebQuotaController | null = null;
  let stateReqSeq = 0;
  let currencyReqSeq = 0;
  let monitorReqSeq = 0;
  let monitorScanInFlight = false;
  let sessionsReqSeq = 0;
  let limitsReqSeq = 0;
  let webquotaReqSeq = 0;
  let hubSnapReqSeq = 0;
  let watchdogBusy = false;
  let copyOpSeq = 0;
  let sessionsStageHoldDisposers: Array<() => void> = [];
  const disposeSessionsStageHolds = () => {
    for (const fn of sessionsStageHoldDisposers) {
      try { fn(); } catch {}
    }
    sessionsStageHoldDisposers = [];
  };
  let domainDirty = false;
  let cfUrlDirty = false;
  let customUrlDirty = false;
  let customCfgDirty = false;
  let rulesDirty = false;
  let reauthNoticed = false;
  let dragActive = false;
  let hubWizard: HubWizardController | null = null;
  let hubWizardPromise: Promise<HubWizardController> | null = null;
  let pendingHub401 = false;
  let openHubWizard: (tab?: HubTabId) => void = () => {};
  let enginesCenter: EnginesCenterController | null = null;
  let enginesCenterPromise: Promise<EnginesCenterController | null> | null = null;
  const runExportDiagnosticBundle = async () => {
    if (!isTauriRuntime()) return showToast('仅桌面端支持导出脱敏诊断包');
    showToast('正在打包脱敏诊断信息…');
    try {
      const res = await ipc.exportDiagnosticBundle(diagOutput?.textContent || null);
      const kb = Math.max(1, Math.round(res.size_bytes / 1024));
      showToast(`已导出诊断包 ${res.filename}（${kb} KB），已在文件夹中定位`);
    } catch (err) {
      failMsg('导出脱敏诊断包失败')(err);
    }
  };
  const ensureEnginesCenter = (forceRefresh = false) => {
    const host = byId('engine-center-host');
    if (!host) return;
    if (enginesCenter) {
      void enginesCenter.refresh(forceRefresh);
      return;
    }
    if (!enginesCenterPromise) {
      enginesCenterPromise = import('./engines_view.ts')
        .then(({ createEnginesCenterController }) => {
          const ctrl = createEnginesCenterController(host, {
            showToast,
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
    void enginesCenterPromise.then((ctrl) => ctrl?.refresh(forceRefresh));
  };
  let disposeGlisse: () => void = () => {};
  let disposePrism: () => void = () => {};
  let lastSettingsTriggerEl: HTMLElement | null = null;
  let lastMenuEditorTriggerEl: HTMLElement | null = null;
  const unlisteners: Array<() => void> = [];
  const renderTechErrorBox = (host: HTMLElement, mainText: string, detailText: string | null) => {
    host.replaceChildren(mk('span', undefined, mainText));
    if (detailText) {
      const det = mk('details', 'tech-details');
      det.append(mk('summary', undefined, '技术详情'), mk('pre', undefined, detailText));
      host.append(det);
    }
  };
  const trackUnlisten = (p: Promise<() => void>) => {
    void p.then((fn) => unlisteners.push(fn)).catch(() => {});
  };

  const showToast = (msg: string) => {
    if (!toastBar) return;
    toastBar.dataset.tone = classifyToastTone(msg);
    toastBar.textContent = msg;
    toastBar.hidden = false;
    toastBar.classList.remove('is-in');
    void toastBar.offsetWidth;
    toastBar.classList.add('is-in');
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toastBar.hidden = true;
      toastBar.classList.remove('is-in');
    }, 2600);
  };
  const failMsg = (prefix: string) => (err: unknown) => showToast(`${prefix}：${formatIpcError(err)}`);
  const fail = (err: unknown) => showToast(formatIpcError(err));

  const closeMenus = () => {
    for (const m of [chQuickMenu, copyPresetMenu, wsSelectMenu, wsMoreMenu, viewSwitcherMenu, skinPickerPopover]) {
      if (m) m.hidden = true;
    }
    for (const b of [statusPillBtn, btnCopyMenu, wsSelectTrigger, btnWsMore, btnViewMenu, btnSkinPicker]) {
      b?.setAttribute('aria-expanded', 'false');
    }
    btnViewMenu?.classList.remove('is-open');
  };

  const syncMiniCardMode = () => {
    const w = shell.clientWidth || window.innerWidth;
    const h = shell.clientHeight || window.innerHeight;
    const mini = isMiniCardViewport(w, h, currentAppearance.ui_zoom);
    shell.classList.toggle('is-mini-card', mini);
    shell.dataset.bp = w < 400 ? 'xs' : w < 570 ? 'sm' : w < 760 ? 'md' : w < 900 ? 'lg' : 'xl';
    shell.classList.toggle('is-narrow-panel', w < 760);
    shell.classList.toggle('is-wide-panel', w >= 760);
    shell.classList.toggle('is-xl-panel', w >= 900);
  };
  syncMiniCardMode();
  window.addEventListener('resize', syncMiniCardMode);
  if (typeof ResizeObserver !== 'undefined') {
    const shellRo = new ResizeObserver(() => {
      syncMiniCardMode();
      syncSettingsSplitState(activeSettingsGroup);
    });
    shellRo.observe(shell);
    unlisteners.push(() => shellRo.disconnect());
  }

  // 初始化 4 套精品皮肤：设置页 2×2 大卡片 + 标题栏快捷浮层
  const applyPreset = (preset: ThemePreset) => {
    const next: AppearanceConfig = {
      ...currentAppearance,
      theme_preset: preset.id,
      glass_opacity: preset.defaultOpacity,
      glass_blur: preset.defaultBlur,
      accent_color: null,
    };
    previewAndSaveAppearance(next, preset.baseTheme);
    closeMenus();
  };

  const presetChipsWrap = byId('theme-preset-chips');
  if (presetChipsWrap) {
    for (const preset of THEME_PRESETS) {
      const card = mkBtn('theme-preset-card');
      card.dataset.presetId = preset.id;

      const preview = mk('span', 'theme-card-preview');
      preview.style.background =
        preset.surfaceStyle === 'glass'
          ? `linear-gradient(135deg, ${preset.colors.bg}, ${preset.surface.popover})`
          : preset.surface.card;
      preview.style.borderColor = preset.surface.cardBorder;
      const horizonA = mk('span', 'theme-card-horizon');
      horizonA.style.background = preset.surface.horizonA;
      const horizonB = mk('span', 'theme-card-horizon');
      horizonB.style.background = preset.surface.horizonB;
      const dot = mk('span', 'theme-card-dot');
      dot.style.background = preset.colors.accent;
      dot.style.boxShadow = `0 0 8px ${preset.colors.accent}`;
      preview.append(horizonA, horizonB, dot);

      const head = mk('span', 'theme-card-head');
      head.append(
        mk('span', 'theme-card-name', preset.label),
        mk('span', 'theme-card-material', preset.surfaceStyle === 'optical' ? '光学' : '玻璃'),
      );

      card.append(preview, head, mk('span', 'theme-card-tagline', preset.tagline));
      evOn(card, 'click', () => applyPreset(preset));
      presetChipsWrap.append(card);
    }
  }

  let skinBallToggleBtn: HTMLButtonElement | null = null;
  let skinBallStatePill: HTMLElement | null = null;
  const syncSkinBallToggle = (show: boolean): void => {
    if (skinBallToggleBtn) skinBallToggleBtn.classList.toggle('is-on', show);
    if (skinBallStatePill) skinBallStatePill.textContent = show ? '已开启' : '已隐藏';
  };

  const ORB_SKIN_DEFS: ReadonlyArray<readonly [string, string, string]> = [
    ['prism', '黑曜光棱', '图标'],
    ['bridge', '彗星极光', '极光'],
    ['plasma', '特斯拉离子', '离子'],
    ['galaxy', '微缩星河', '星河'],
    ['glass', '琉璃液珠', '琉璃'],
    ['caustic', '水波焦散', '焦散'],
    ['light', '钛金虹彩', '钛金'],
  ];
  const UPLOAD_ORB_SVG = '<svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2.2" y="3" width="11.6" height="10" rx="2"></rect><circle cx="5.8" cy="6.4" r="1.1"></circle><path d="M13.5 10.5l-3.1-3-3.5 3.5-1.5-1.4-2.8 2.6"></path></svg>';
  let orbThumbsHydrated = false;
  const hydrateOrbSkinThumbnails = (): void => {
    if (orbThumbsHydrated) return;
    const snapshots = renderOrbSkinSnapshots(96);
    if (Object.keys(snapshots).length === 0) return;
    orbThumbsHydrated = true;
    document.querySelectorAll<HTMLElement>('[data-orb-thumb]').forEach((slot) => {
      const id = normalizeOrbSkin(slot.dataset.orbThumb);
      const url = snapshots[id];
      if (!url) return;
      const img = document.createElement('img');
      img.className = 'orb-thumb-img';
      img.src = url;
      img.alt = '';
      img.draggable = false;
      slot.replaceChildren(img);
    });
  };
  const customOrbImgInput = byId('input-custom-orb-img') as HTMLInputElement | null;
  const orbPreviewStage = byId('orb-preview-stage');
  let orbPreviewCanvas = byId('orb-preview-canvas') as HTMLCanvasElement | null;
  const orbPreviewImg = byId('orb-preview-img') as HTMLImageElement | null;
  const orbUsageDemoWrap = byId('orb-usage-demo');

  const PREVIEW_TIER_DESC: Record<OrbMeterTier, string> = {
    calm: '试色：平稳（<60%）· 翡翠青光，轻盈呼吸',
    active: '试色：活跃（60-90%）· 电光紫蓝，流畅跃动',
    warm: '试色：偏高（90-130%）· 琥珀金预警，光流加速',
    hot: '试色：爆表（>130%）· 绯红警示，高能沸腾',
  };
  let previewOrb: OrbCanvasController | null = null;
  let activeOrbSkinId: OrbSkinId = 'prism';
  let hoveredOrbSkinId: OrbSkinId | null = null;
  let previewDemoTier: OrbMeterTier = 'calm';
  let currentBallSize: OrbSizeTier = 'md';

  const disposePreviewOrb = (): void => {
    if (!previewOrb) return;
    previewOrb.dispose();
    previewOrb = null;
    if (orbPreviewCanvas?.parentElement) {
      const fresh = document.createElement('canvas');
      fresh.id = 'orb-preview-canvas';
      fresh.className = orbPreviewCanvas.className;
      fresh.width = 256;
      fresh.height = 256;
      fresh.hidden = orbPreviewCanvas.hidden;
      fresh.setAttribute('aria-hidden', 'true');
      orbPreviewCanvas.replaceWith(fresh);
      orbPreviewCanvas = fresh;
    }
  };

  const syncOrbPreviewStage = (): void => {
    const targetSkin = hoveredOrbSkinId ?? activeOrbSkinId;
    const customUrl = localStorage.getItem(CUSTOM_SKIN_KEY);
    const showCustom = Boolean(customUrl) && hoveredOrbSkinId === null;
    const meta = ORB_SKINS.find(([id]) => id === targetSkin) ?? ORB_SKINS[0];
    const tierMeta = ORB_USAGE_TIERS.find((t) => t.id === previewDemoTier) ?? ORB_USAGE_TIERS[0];

    setTxt('orb-preview-name', showCustom ? '自定义图片' : meta[1]);
    setTxt('orb-preview-tag', showCustom ? '本地 256×256' : meta[2]);
    setTxt('orb-preview-desc', showCustom ? '已应用自定义图片（点右侧“恢复内置”可看变色效果）' : PREVIEW_TIER_DESC[previewDemoTier]);

    if (orbPreviewImg && orbPreviewCanvas) {
      if (showCustom && customUrl) {
        orbPreviewImg.src = customUrl;
        orbPreviewImg.hidden = false;
        orbPreviewCanvas.hidden = true;
      } else {
        orbPreviewImg.hidden = true;
        orbPreviewImg.removeAttribute('src');
        orbPreviewCanvas.hidden = false;
      }
    }

    const drawerVisible = Boolean(settingsDrawer && !settingsDrawer.hidden);
    if (drawerVisible) hydrateOrbSkinThumbnails();
    if (!drawerVisible || showCustom || !orbPreviewCanvas) {
      if (!drawerVisible) disposePreviewOrb();
      return;
    }
    if (!previewOrb) {
      previewOrb = createOrbCanvasController(orbPreviewCanvas);
    }
    previewOrb.update('working', targetSkin, false);
    previewOrb.setUsageRatio(tierMeta.demoRatio);
    previewOrb.setTelemetry(42, Math.round(tierMeta.demoRatio * 360_000), 0.72);
  };

  const syncOrbUsageDemoButtons = (): void => {
    orbUsageDemoWrap?.querySelectorAll<HTMLButtonElement>('.orb-tier-btn').forEach((btn) => {
      const on = btn.dataset.tier === previewDemoTier;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-pressed', String(on));
    });
  };

  if (orbUsageDemoWrap) {
    for (const tier of ORB_USAGE_TIERS) {
      const on = tier.id === previewDemoTier;
      const btn = mkBtn(`orb-tier-btn${on ? ' active' : ''}`);
      btn.dataset.tier = tier.id;
      btn.setAttribute('aria-pressed', String(on));
      btn.style.setProperty('--tier-dot', tier.dotColor);
      btn.title = `预览今日用量达到 ${tier.range} 时的悬浮球变色效果`;
      const dot = mk('span', 'orb-tier-dot');
      btn.append(dot, mk('span', '', tier.label), mk('span', 'orb-tier-range', tier.range));
      evOn(btn, 'click', () => {
        previewDemoTier = tier.id;
        syncOrbUsageDemoButtons();
        syncOrbPreviewStage();
      });
      orbUsageDemoWrap.append(btn);
    }
  }

  orbPreviewStage?.addEventListener('pointermove', (e) => {
    if (!previewOrb) return;
    const r = orbPreviewStage.getBoundingClientRect();
    previewOrb.setPointer(((e.clientX - r.left) / Math.max(1, r.width) - 0.5) * 2, ((e.clientY - r.top) / Math.max(1, r.height) - 0.5) * 2, true);
  });
  evOn(orbPreviewStage, 'pointerleave', () => {
    previewOrb?.setPointer(0, 0, false);
  });

  if (settingsDrawer && typeof MutationObserver !== 'undefined') {
    const obs = new MutationObserver(() => {
      if (settingsDrawer.hidden) disposePreviewOrb();
      else syncOrbPreviewStage();
    });
    obs.observe(settingsDrawer, { attributes: true, attributeFilter: ['hidden'] });
  }
  window.addEventListener('beforeunload', () => {
    disposePreviewOrb();
    disposeGlisse();
    disposePrism();
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    if (appearanceSaveTimer !== null) window.clearTimeout(appearanceSaveTimer);
    if (reconnectTimer !== null) window.clearInterval(reconnectTimer);
    if (tunnelRefreshTimer !== null) window.clearTimeout(tunnelRefreshTimer);
    if (activityRefreshTimer !== null) window.clearTimeout(activityRefreshTimer);
    if (dayRolloverTimer !== null) window.clearInterval(dayRolloverTimer);
    if (webquotaPollTimer !== null) window.clearInterval(webquotaPollTimer);
    if (envShieldSpotlightTimer !== null) window.clearTimeout(envShieldSpotlightTimer);
    disposeSessionsStageHolds();
    webQuotaView?.dispose();
    for (const fn of unlisteners) {
      try {
        fn();
      } catch {}
    }
  });

  const syncBallSizeUi = (raw?: string | null): void => {
    currentBallSize = normalizeOrbSize(raw);
    document.querySelectorAll<HTMLButtonElement>('#seg-ball-size [data-ball-size]').forEach((btn) => {
      const on = btn.dataset.ballSize === currentBallSize;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-pressed', String(on));
    });
  };
  document.querySelectorAll<HTMLButtonElement>('#seg-ball-size [data-ball-size]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const sz = normalizeOrbSize(btn.dataset.ballSize);
      const label = sz === 'sm' ? '小巧' : sz === 'lg' ? '醒目' : '标准';
      syncBallSizeUi(sz);
      if (currentSnap) currentSnap.config.ball_size = sz;
      saveLegacySettings({ ball_size: sz }, `悬浮球已切为「${label}」尺寸`);
    });
  });

  const syncActiveOrbSkinUi = (skinId: string): void => {
    const active = normalizeOrbSkin(skinId);
    activeOrbSkinId = active;
    const hasCustom = Boolean(localStorage.getItem(CUSTOM_SKIN_KEY));
    document.querySelectorAll<HTMLButtonElement>('.skin-card[data-skin], .orb-swatch-btn[data-skin]').forEach((btn) => {
      btn.classList.toggle('active', !hasCustom && btn.dataset.skin === active);
    });
    document.querySelectorAll<HTMLButtonElement>('[data-skin-upload]').forEach((btn) => {
      btn.classList.toggle('active', hasCustom);
    });
    syncOrbPreviewStage();
  };

  const selectBuiltinOrbSkin = (id: string, name: string): void => {
    localStorage.removeItem(CUSTOM_SKIN_KEY);
    syncCustomSkinButton();
    syncActiveOrbSkinUi(id);
    if (currentSnap) currentSnap.config.skin = id;
    void ipc.clearBallCustomSkin().catch(failMsg('清除自定义悬浮球皮肤失败'));
    saveLegacySettings({ skin: id }, `已切换悬浮球「${name}」`);
  };

  let lastOrbPickerAt = 0;
  const triggerCustomOrbImagePicker = (): void => {
    if (!customOrbImgInput) return;
    const now = Date.now();
    if (now - lastOrbPickerAt < 1500) return;
    lastOrbPickerAt = now;
    customOrbImgInput.value = '';
    customOrbImgInput.click();
  };

  customOrbImgInput?.addEventListener('change', () => {
    const file = customOrbImgInput.files?.[0];
    if (!file) return;
    if (!/^image\/(png|jpeg|webp)$/i.test(file.type)) {
      showToast('请选择 PNG / JPG / WebP 图片');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const rawUrl = typeof reader.result === 'string' ? reader.result : '';
      if (!rawUrl) return;
      const imgEl = new Image();
      imgEl.onload = () => {
        try {
          const size = 256;
          const cv = document.createElement('canvas');
          cv.width = size;
          cv.height = size;
          const ctx = cv.getContext('2d');
          if (!ctx) return;
          const side = Math.min(imgEl.naturalWidth || size, imgEl.naturalHeight || size);
          const sx = Math.max(0, Math.round(((imgEl.naturalWidth || size) - side) / 2));
          const sy = Math.max(0, Math.round(((imgEl.naturalHeight || size) - side) / 2));
          ctx.drawImage(imgEl, sx, sy, side, side, 0, 0, size, size);
          const dataUrl = cv.toDataURL('image/png');
          localStorage.setItem(CUSTOM_SKIN_KEY, dataUrl);
          syncCustomSkinButton();
          syncActiveOrbSkinUi(currentSnap?.config.skin ?? 'prism');
          void ipc.setBallCustomSkin(dataUrl).then(() => {
            showToast('已更换自定义悬浮球图片');
          }).catch(fail);
        } catch (e) {
          showToast(`处理图片失败：${formatIpcError(e)}`);
        }
      };
      imgEl.src = rawUrl;
    };
    reader.readAsDataURL(file);
  });

  if (skinPickerPopover) {
    for (const preset of THEME_PRESETS) {
      const item = mkBtn('skin-option');
      item.dataset.presetId = preset.id;

      const swatch = mk('span', 'skin-option-swatch');
      swatch.style.setProperty('--skin-bg', preset.surface.floor);
      swatch.style.setProperty('--skin-accent', preset.colors.accent);

      const text = mk('span', 'skin-option-text');
      text.append(
        mk('span', 'skin-option-name', preset.label),
        mk('span', 'skin-option-tagline', preset.tagline),
      );

      const checkEl = mk('span', 'skin-option-check');
      checkEl.append(renderIcon('check', { size: 12 }));
      item.append(swatch, text, checkEl);
      evOn(item, 'click', (ev) => {
        ev.stopPropagation();
        applyPreset(preset);
      });
      skinPickerPopover.append(item);
    }

    skinPickerPopover.append(mk('div', 'skin-menu-divider'));
    const orbHead = mk('div', 'skin-menu-subhead');
    const previewJumpBtn = mkBtn('skin-menu-preview-link', '放大预览与试色 ›');
    evOn(previewJumpBtn, 'click', (ev) => {
      ev.stopPropagation();
      closeMenus();
      openSettingsGroup('window');
      window.setTimeout(() => {
        syncOrbPreviewStage();
        byId('orb-preview-studio')?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }, 90);
    });
    orbHead.append(mk('span', '', '悬浮球皮肤'), previewJumpBtn);
    skinPickerPopover.append(orbHead);

    const orbRow = mk('div', 'skin-orb-row');
    for (const [id, name, shortName] of ORB_SKIN_DEFS) {
      const btn = mkBtn('orb-swatch-btn');
      btn.dataset.skin = id;
      btn.title = id === 'prism' ? `${name}（项目图标款）` : name;
      const dot = mk('span', 'orb-swatch-dot');
      dot.dataset.orbThumb = id;
      btn.append(dot, mk('span', 'orb-swatch-lb', shortName));
      evOn(btn, 'click', (ev) => {
        ev.stopPropagation();
        selectBuiltinOrbSkin(id, name);
      });
      orbRow.append(btn);
    }
    const popUploadBtn = mkBtn('orb-swatch-btn');
    popUploadBtn.dataset.skinUpload = '1';
    popUploadBtn.title = '选择电脑里的图片作为悬浮球皮肤';
    const upDot = mk('span', 'orb-swatch-dot orb-swatch-upload');
    upDot.innerHTML = UPLOAD_ORB_SVG;
    popUploadBtn.append(upDot, mk('span', 'orb-swatch-lb', '选图'));
    evOn(popUploadBtn, 'click', (ev) => {
      ev.stopPropagation();
      closeMenus();
      triggerCustomOrbImagePicker();
    });
    orbRow.append(popUploadBtn);
    skinPickerPopover.append(orbRow);

    skinPickerPopover.append(mk('div', 'skin-menu-divider'));
    skinBallToggleBtn = mk('button', 'skin-ball-toggle is-on');
    skinBallToggleBtn.type = 'button';
    skinBallStatePill = mk('span', 'skin-ball-state', '已开启');
    skinBallToggleBtn.append(mk('span', '', '桌面悬浮球'), skinBallStatePill);
    evOn(skinBallToggleBtn, 'click', (ev) => {
      ev.stopPropagation();
      const cur = currentSnap?.config.show_ball ?? (optShowBall?.checked ?? true);
      const next = !cur;
      setChk(optShowBall, next);
      syncSkinBallToggle(next);
      if (currentSnap) currentSnap.config.show_ball = next;
      void ipc.saveSettings({ show_ball: next }).then(() => {
        showToast(next ? '已显示桌面悬浮球' : '已隐藏桌面悬浮球，可随时在皮肤菜单或托盘打开');
      }).catch((e: unknown) => {
        setChk(optShowBall, cur);
        syncSkinBallToggle(cur);
        if (currentSnap) currentSnap.config.show_ball = cur;
        showToast(`切换悬浮球失败：${formatIpcError(e)}`);
      });
    });
    skinPickerPopover.append(skinBallToggleBtn);
  }

  btnSkinPicker?.addEventListener('click', (ev) => {
    ev.stopPropagation();
    if (!skinPickerPopover) return;
    const willOpen = skinPickerPopover.hidden;
    closeMenus();
    if (willOpen) hydrateOrbSkinThumbnails();
    skinPickerPopover.hidden = !willOpen;
    btnSkinPicker.setAttribute('aria-expanded', String(willOpen));
  });

  // 初始化 7 款悬浮球皮肤 + 本地选图卡片（4×2 对齐网格，悬停即联动上方 104×104 高清大球预览）
  const skinGrid = byId('skin-grid');
  if (skinGrid) {
    for (const [id, name] of ORB_SKIN_DEFS) {
      const card = mkBtn('skin-card');
      card.dataset.skin = id;
      card.title = id === 'prism' ? '黑曜光棱（项目图标同款 · 悬停放大预览）' : `${name}（悬停放大预览）`;
      const orbEl = mk('span', 'skin-orb');
      orbEl.dataset.orbThumb = id;
      card.append(orbEl, mk('span', 'skin-name', name));
      evOn(card, 'pointerenter', () => {
        hoveredOrbSkinId = normalizeOrbSkin(id);
        syncOrbPreviewStage();
      });
      evOn(card, 'focus', () => {
        hoveredOrbSkinId = normalizeOrbSkin(id);
        syncOrbPreviewStage();
      });
      evOn(card, 'click', () => {
        hoveredOrbSkinId = null;
        selectBuiltinOrbSkin(id, name);
      });
      skinGrid.append(card);
    }
    evOn(skinGrid, 'pointerleave', () => {
      if (hoveredOrbSkinId !== null) {
        hoveredOrbSkinId = null;
        syncOrbPreviewStage();
      }
    });
    const imgCard = mkBtn('skin-card');
    imgCard.dataset.skinUpload = '1';
    imgCard.title = '选择电脑里的图片作为悬浮球皮肤';
    const imgOrb = mk('span', 'skin-orb skin-orb-upload');
    imgOrb.innerHTML = UPLOAD_ORB_SVG;
    imgCard.append(imgOrb, mk('span', 'skin-name', '本地选图'));
    evOn(imgCard, 'click', () => triggerCustomOrbImagePicker());
    skinGrid.append(imgCard);
  }
  window.setTimeout(hydrateOrbSkinThumbnails, 220);

  const syncAppearanceControls = (appearance: AppearanceConfig) => {
    currentAppearance = appearance;
    const presetMeta = THEME_PRESETS.find((p) => p.id === appearance.theme_preset) ?? THEME_PRESETS[0];
    setTxt('summary-appearance', presetMeta.label);
    document
      .querySelectorAll<HTMLButtonElement>('.theme-preset-card, .skin-option')
      .forEach((chip) => {
        chip.classList.toggle('active', chip.dataset.presetId === appearance.theme_preset);
      });
    const isOptical = presetMeta.surfaceStyle === 'optical';
    if (sliderGlassOpacity) {
      sliderGlassOpacity.value = String(appearance.glass_opacity);
      sliderGlassOpacity.disabled = isOptical;
      sliderGlassOpacity.title = isOptical ? '当前光学皮肤为固定材质光泽，无需手调透明度' : '';
    }
    setTxt('val-glass-opacity', `${appearance.glass_opacity}%`);
    if (sliderGlassBlur) {
      sliderGlassBlur.value = String(appearance.glass_blur);
      sliderGlassBlur.disabled = isOptical;
      sliderGlassBlur.title = isOptical ? '当前光学皮肤为固定锐利材质，无需调模糊度' : '';
    }
    setTxt('val-glass-blur', `${appearance.glass_blur}px`);
    if (sliderUiZoom) sliderUiZoom.value = String(appearance.ui_zoom);
    setTxt('val-ui-zoom', `${appearance.ui_zoom}%`);
    if (selWindowsBackdrop) selWindowsBackdrop.value = appearance.windows_backdrop;
    if (inputAccentColor) inputAccentColor.value = appearance.accent_color ?? presetMeta.colors.accent;
    setHid('btn-clear-bg-image', !appearance.background_image_rev);
    setHid('bg-opacity-row', !appearance.background_image_rev);
    if (sliderBgOpacity) sliderBgOpacity.value = String(appearance.background_opacity);
    setTxt('val-bg-opacity', `${appearance.background_opacity}%`);
  };

  let onThemePaletteChanged: (() => void) | null = null;
  const applyAndSyncAppearance = (partial: Partial<AppearanceConfig>, themeHint?: AppStateSnapshot['theme']) => {
    const resolved = applyAppearanceToDocument(partial, themeHint, document);
    if (isTauriRuntime()) {
      void syncCustomBackground(resolved.background_image_rev, ipc.getBackgroundImage, document);
    }
    syncAppearanceControls(resolved);
    syncMiniCardMode();
    onThemePaletteChanged?.();
    return resolved;
  };

  const previewAndSaveAppearance = (patch: Partial<AppearanceConfig>, themeHint?: AppStateSnapshot['theme']) => {
    const next = applyAndSyncAppearance({ ...currentAppearance, ...patch }, themeHint);
    if (appearanceSaveTimer !== null) window.clearTimeout(appearanceSaveTimer);
    appearanceSaveTimer = window.setTimeout(() => {
      if (!isTauriRuntime()) return;
      void ipc.updateAppearance(next).then(commitSnapshot).catch(failMsg('保存外观失败'));
    }, 120);
  };

  applyAndSyncAppearance(DEFAULT_APPEARANCE_CONFIG, 'obsidian');
  disposePrism = installPrismPointerFx(document);
  disposeGlisse = initGlisseGlass(document);

  // 模块显隐与顺序渲染
  const applyHomeModulesLayout = (prefs: ReadonlyArray<HomeModulePref>) => {
    currentModulePrefs = normalizeHomeModules(prefs);
    const visibleCount = currentModulePrefs.filter((m) => m.visible).length;
    setTxt('summary-modules', `${visibleCount}/${currentModulePrefs.length} 显示`);
    for (const pref of currentModulePrefs) {
      const card = modulesFlow.querySelector<HTMLElement>(`.home-card[data-module-id="${pref.id}"]`);
      if (!card) continue;
      card.hidden = !pref.visible;
      modulesFlow.append(card);
    }
    const webquotaCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="webquota"]');
    if (webquotaCard) {
      webquotaCard.hidden = false;
      const limitsCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="limits"]');
      if (limitsCard && limitsCard.nextSibling) {
        modulesFlow.insertBefore(webquotaCard, limitsCard.nextSibling);
      } else if (limitsCard) {
        modulesFlow.append(webquotaCard);
      } else {
        modulesFlow.prepend(webquotaCard);
      }
    }
    const toolboxCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="toolbox"]');
    if (toolboxCard) {
      toolboxCard.hidden = false;
      if (webquotaCard && webquotaCard.nextSibling) {
        modulesFlow.insertBefore(toolboxCard, webquotaCard.nextSibling);
      } else if (webquotaCard) {
        modulesFlow.append(toolboxCard);
      } else {
        modulesFlow.prepend(toolboxCard);
      }
    }
  };

  const persistModulePrefs = (next: HomeModulePref[]) => {
    applyHomeModulesLayout(next);
    renderModulePrefsList();
    if (!isTauriRuntime()) return;
    void ipc.updateMonitorConfig({ home_modules: next }).then(commitSnapshot).catch(failMsg('保存模块布局失败'));
  };

  const renderModulePrefsList = () => {
    const list = byId('module-pref-list');
    if (!list || dragActive) return;
    list.replaceChildren();
    currentModulePrefs.forEach((pref, idx) => {
      const meta = HOME_MODULE_META.find((m) => m.id === pref.id);
      const row = mk('div', `module-pref-row${pref.visible ? '' : ' is-hidden'}`);
      row.dataset.moduleId = pref.id;

      const handle = mk('span', 'module-drag-handle', '⋮⋮');
      handle.title = '按住上下拖拽排序';

      const cb = mk('input');
      cb.type = 'checkbox';
      cb.checked = pref.visible;
      cb.title = `显示或隐藏「${meta?.label ?? pref.id}」`;
      evOn(cb, 'change', () => {
        const next = currentModulePrefs.map((item) =>
          item.id === pref.id ? { ...item, visible: cb.checked } : item,
        );
        if (next.every((item) => !item.visible)) {
          cb.checked = true;
          showToast('至少保留 1 个首页模块可见');
          return;
        }
        persistModulePrefs(next);
      });

      const label = mk('span', 'module-pref-label', meta?.label ?? pref.id);
      label.title = meta?.desc ?? '';

      const upBtn = mkBtn('micro-btn', '↑', idx === 0);
      upBtn.title = '上移';
      evOn(upBtn, 'click', () => {
        const next = [...currentModulePrefs];
        const [item] = next.splice(idx, 1);
        next.splice(idx - 1, 0, item);
        persistModulePrefs(next);
      });

      const downBtn = mkBtn('micro-btn', '↓', idx === currentModulePrefs.length - 1);
      downBtn.title = '下移';
      evOn(downBtn, 'click', () => {
        const next = [...currentModulePrefs];
        const [item] = next.splice(idx, 1);
        next.splice(idx + 1, 0, item);
        persistModulePrefs(next);
      });

      handle.addEventListener('pointerdown', (ev) => {
        if (ev.button !== 0) return;
        ev.preventDefault();
        const rows = Array.from(list.querySelectorAll<HTMLElement>('.module-pref-row'));
        const metrics = rows.map((el) => {
          const rect = el.getBoundingClientRect();
          return { id: el.dataset.moduleId ?? '', top: rect.top, height: rect.height };
        });
        const snapshot = createVerticalDragSnapshot(metrics, pref.id, ev.clientY - row.getBoundingClientRect().top);
        if (snapshot.sourceIndex < 0) return;

        dragActive = true;
        list.classList.add('drag-active');
        row.classList.add('dragging');
        handle.setPointerCapture(ev.pointerId);
        const startY = ev.clientY;
        let lastOrder = snapshot.rows.map((r) => r.id);
        const scroller = byId('settings-drawer-body');

        const onMove = (moveEv: PointerEvent) => {
          const dy = moveEv.clientY - startY;
          row.style.setProperty('--drag-y', `${dy}px`);
          const res = resolveVerticalDrag(snapshot, dy);
          lastOrder = res.order;
          rows.forEach((el, rIdx) => {
            if (rIdx !== snapshot.sourceIndex) {
              el.style.setProperty('--drag-shift', `${res.shifts[rIdx] ?? 0}px`);
            }
          });
          if (scroller) {
            const box = scroller.getBoundingClientRect();
            const delta = edgeScrollDelta({ pointerY: moveEv.clientY, top: box.top, bottom: box.bottom });
            if (delta !== 0) scroller.scrollTop += delta;
          }
        };

        const cleanup = () => {
          dragActive = false;
          list.classList.remove('drag-active');
          row.classList.remove('dragging');
          rows.forEach((el) => {
            el.style.removeProperty('--drag-y');
            el.style.removeProperty('--drag-shift');
          });
          handle.removeEventListener('pointermove', onMove);
          handle.removeEventListener('pointerup', onUp);
          handle.removeEventListener('pointercancel', onUp);
          const next = reorderHomeModules(currentModulePrefs, lastOrder);
          persistModulePrefs(next);
        };

        const onUp = () => cleanup();
        handle.addEventListener('pointermove', onMove);
        handle.addEventListener('pointerup', onUp);
        handle.addEventListener('pointercancel', onUp);
      });

      row.append(handle, cb, label, upBtn, downBtn);
      list.append(row);
    });
  };

  // 渲染 22 周发光热力图
  const renderHeatmap = () => {
    if (!heatmapWrap) return;
    const cols = 22;
    const cell = 12;
    const gap = 3;
    const pitch = cell + gap;
    const width = cols * cell + (cols - 1) * gap;
    const gridH = 7 * cell + 6 * gap;
    const totalH = gridH + 17;
    const source = currentMonitor.daily_history.length > 0
      ? currentMonitor.daily_history
      : (currentTokenStats?.heatmap ?? []);
    const today = currentMonitor.periods.today;
    const model = buildHeatmapModel(source, cols, {
      date: localTodayKey(),
      tokens: today?.total_tokens ?? 0,
      costUsd: today?.cost_usd ?? 0,
      calls: today?.message_count ?? 0,
    });
    if (heatmapTip) heatmapTip.hidden = true;
    setTxt('heatmap-meta', model.activeDays > 0 ? `近 22 周 · ${model.activeDays} 天活跃` : '近 22 周 · 暂无活跃');

    const rects = model.cells
      .map(
        (c) =>
          `<rect class="heat lvl-${c.level}" x="${c.col * pitch}" y="${c.row * pitch}" width="${cell}" height="${cell}" rx="2.5" data-date="${c.date}" data-tok="${c.tokens}" data-cost="${c.costUsd}" data-calls="${c.calls}"></rect>`,
      )
      .join('');
    const labels = model.months
      .map((m) => `<text class="heat-month" x="${m.col * pitch}" y="${gridH + 14}">${m.label}</text>`)
      .join('');
    const defs =
      '<defs><filter id="homeHeatGlow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="2.2" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>';
    heatmapWrap.innerHTML = `<svg class="heatmap-svg" viewBox="0 0 ${width} ${totalH}" aria-label="22 周活跃热力图">${defs}${rects}${labels}</svg>`;
  };

  heatmapWrap?.addEventListener('pointermove', (ev) => {
    if (!heatmapTip) return;
    const target = ev.target;
    if (!(target instanceof SVGElement) || !target.classList.contains('heat')) {
      heatmapTip.hidden = true;
      return;
    }
    const date = target.dataset.date ?? '';
    const tok = Number(target.dataset.tok || 0);
    const cost = Number(target.dataset.cost || 0);
    const calls = Number(target.dataset.calls || 0);
    const moneyText = cost > 0 ? ` · ${formatMoneyFromUsd(cost, currentCurrency, currentMonitor.usd_to_cny)}` : '';
    heatmapTip.textContent =
      tok > 0 || calls > 0 || cost > 0 ? `${date} · ${formatCompactTokens(tok)} 字数${moneyText} · ${calls}次` : `${date} · 无用量`;
    heatmapTip.hidden = false;
    const { offsetWidth: w, offsetHeight: h } = heatmapTip;
    const x = Math.max(10, Math.min(window.innerWidth - w - 10, ev.clientX - w / 2));
    const y = ev.clientY > h + 18 ? ev.clientY - h - 8 : Math.max(8, Math.min(ev.clientY + 12, window.innerHeight - h - 8));
    heatmapTip.style.left = `${x}px`;
    heatmapTip.style.top = `${y}px`;
  });
  evOn(heatmapWrap, 'pointerleave', () => {
    if (heatmapTip) heatmapTip.hidden = true;
  });

  const mkBusyBtn = (label: string, primary: boolean, onClick: () => unknown, row?: HTMLElement): HTMLButtonElement => {
    const b = mkBtn(primary ? 'mini-link err-act-primary' : 'mini-link', label);
    evOn(b, 'click', async () => {
      if (row?.getAttribute('aria-busy') === 'true') return;
      row?.setAttribute('aria-busy', 'true');
      const btns = row ? Array.from(row.querySelectorAll('button')) : [b];
      btns.forEach((btn) => { btn.disabled = true; });
      try {
        await onClick();
      } finally {
        row?.removeAttribute('aria-busy');
        btns.forEach((btn) => { btn.disabled = false; });
      }
    });
    return b;
  };

  // 渲染 4 态监控提示栏 & 5 张首页卡
  const executeRecoveryAction = async (kind: RecoveryActionKind, providerId?: string) => {
    if (!isTauriRuntime()) {
      showToast('预览模式暂不支持该修复操作');
      return;
    }
    const handlers: Partial<Record<RecoveryActionKind, () => Promise<void> | void>> = {
      fast_scan_30d: async () => {
        renderMonitorSnapshot(await ipc.setMonitorFastScanMode(true));
        showToast('已开启极速近 30 天扫描模式');
      },
      clear_scan_cache: async () => {
        renderMonitorSnapshot(await ipc.clearTokscaleCache());
        showToast('已清理扫描缓存并完成重扫');
      },
      retry_scan: () => triggerForceScan(),
      retry_request: () => triggerForceScan(),
      retry_limit: async () => {
        currentMonitor = { ...currentMonitor, limits: await ipc.refreshLimits(providerId ?? null) };
        renderLimitsCard();
        renderLimitCredsList();
        showToast('已完成套餐额度重测');
      },
      mute_limit_provider: async () => {
        if (!providerId) return;
        const snap = await ipc.muteLimitProvider(providerId, true);
        if (currentSnap?.config.monitor) {
          const prev = currentSnap.config.monitor.muted_limit_providers ?? [];
          if (!prev.includes(providerId)) currentSnap.config.monitor.muted_limit_providers = [...prev, providerId];
        }
        renderMonitorSnapshot(snap);
        showToast('已暂不提醒该套餐额度告警');
      },
      open_hub_wizard: () => openHubWizard('home'),
      open_limit_config: () => openSettingsGroup('monitor'),
      open_net_diag: () => openSettingsGroup('bridge'),
    };
    try {
      await handlers[kind]?.();
    } catch (err) {
      failMsg('执行修复操作失败')(err);
    }
  };

  const renderMonitorStatusBar = () => {
    const bar = byId('monitor-status-bar');
    const retryBtn = buttonById('btn-monitor-retry');
    const actEl = byId('monitor-status-actions');
    const refreshBtn = buttonById('btn-refresh-monitor');
    const scanBadge = byId('title-scan-indicator');
    if (refreshBtn) refreshBtn.classList.toggle('is-refreshing', currentMonitor.loading);
    if (scanBadge) {
      scanBadge.hidden = !currentMonitor.loading;
      scanBadge.title = currentMonitor.tokscale_available
        ? '正在后台扫描本机 AI 工具与套餐额度…'
        : '正在自动下载并校验全机 AI 扫描引擎，完成后立即开扫…';
    }
    if (!bar) return;
    if (activePanelView === 'webquota') {
      bar.hidden = true;
      return;
    }

    if (!isTauriRuntime()) {
      if (actEl) {
        actEl.replaceChildren();
        actEl.hidden = true;
      }
      bar.hidden = false;
      bar.className = 'monitor-status-bar';
      setTxt('monitor-status-text', '静态浏览器预览模式（连接桌面内核后显示本机实扫数据）');
      if (retryBtn) retryBtn.hidden = true;
      return;
    }
    if (currentMonitor.loading) {
      // 扫描态收拢到标题栏固定徽标；无真实错误时立即清掉旧告警，有真实错误时保留恢复按钮不清空
      if (!currentMonitor.last_error) {
        bar.hidden = true;
        bar.className = 'monitor-status-bar';
        if (actEl) {
          actEl.replaceChildren();
          actEl.hidden = true;
        }
        if (retryBtn) retryBtn.hidden = true;
      }
      return;
    }
    if (actEl) {
      actEl.replaceChildren();
      actEl.hidden = true;
    }
    // 仅当用量扫描真实失败或引擎不可用（排除首次启动尚未拿到内核快照的短暂状态）时才显示全局告警
    const hasCachedTotals = Boolean(currentMonitor.periods?.today?.total_tokens || currentMonitor.daily_history?.length);
    const engineMissingAfterBoot = monitorHydrated && !currentMonitor.tokscale_available && !hasCachedTotals;
    if (currentMonitor.last_error || engineMissingAfterBoot) {
      bar.hidden = false;
      bar.className = 'monitor-status-bar is-offline';
      const txtEl = byId('monitor-status-text');
      if (currentMonitor.last_error) {
        const hint = classifyActionableError(currentMonitor.last_error, 'scan');
        if (txtEl) renderTechErrorBox(txtEl, hint.title, hint.detail);
        if (actEl && hint.actions.length > 0) {
          actEl.hidden = false;
          for (const act of hint.actions) {
            actEl.append(mkBusyBtn(act.label, Boolean(act.primary), () => executeRecoveryAction(act.kind), actEl));
          }
        }
        if (retryBtn) retryBtn.hidden = true;
      } else {
        if (txtEl) txtEl.textContent = '本机 AI 扫描引擎尚未就绪，请点击右侧重试';
        if (retryBtn) retryBtn.hidden = false;
      }
      return;
    }
    if (currentMonitor.scan_fallback_note) {
      bar.hidden = false;
      bar.className = 'monitor-status-bar is-fallback-note';
      setTxt('monitor-status-text', currentMonitor.scan_fallback_note);
      if (retryBtn) retryBtn.hidden = true;
      return;
    }
    bar.hidden = true;
  };

  const syncCurrencyToggle = () => {
    const wrap = byId('btn-toggle-currency');
    if (wrap) {
      wrap.querySelectorAll<HTMLButtonElement>('[data-currency]').forEach((btn) => {
        const on = btn.dataset.currency === currentCurrency;
        btn.classList.toggle('active', on);
        btn.setAttribute('aria-pressed', String(on));
      });
    }
    if (selCurrency) selCurrency.value = currentCurrency;
  };

  const renderOverviewCard = () => {
    const viewState = resolveUsageViewState(currentMonitor, currentPeriod);
    const stats = currentMonitor.periods[currentPeriod] ?? currentMonitor.periods.today;
    const mcpScope = currentTokenStats?.today;
    const totalTokens =
      viewState.kind === 'ready' || viewState.kind === 'error_with_snapshot' || viewState.kind === 'loading'
        ? (stats.total_tokens > 0 ? stats.total_tokens : (currentPeriod === 'today' ? (mcpScope?.total_tokens ?? 0) : 0))
        : 0;
    const savedTokens = currentMonitor.kpis.lingoball_saved_tokens || (mcpScope?.saved_tokens ?? 0);
    const mcpCalls = currentMonitor.kpis.lingoball_calls || (mcpScope?.call_count ?? 0);
    const rate = Math.round(currentTokenStats?.rate_tok_per_min ?? 0);

    const refreshBtn = buttonById('btn-refresh-monitor');
    if (refreshBtn) refreshBtn.disabled = currentMonitor.loading;

    const mainRow = byId('overview-main-row');
    const subMeta = byId('hero-sub-meta');
    const emptyBox = byId('overview-empty-state');
    const snapTimeEl = byId('hero-snapshot-time');

    if (snapTimeEl) {
      snapTimeEl.replaceChildren();
      if (viewState.kind === 'error_with_snapshot') {
        snapTimeEl.hidden = false;
        snapTimeEl.className = 'hero-snapshot-time is-stale';
        const d = new Date(viewState.lastScanMs);
        const stamp = viewState.lastScanMs > 0
          ? `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`
          : '上次快照';
        snapTimeEl.append(mk('span', undefined, `上次采集于 ${stamp} · 本次刷新失败`));
        const rescanBtn = mkBtn('mini-link', '重新扫描');
        evOn(rescanBtn, 'click', () => triggerForceScan());
        snapTimeEl.append(rescanBtn);
      } else if (viewState.kind === 'loading' && viewState.hasSnapshot) {
        snapTimeEl.hidden = false;
        snapTimeEl.className = 'hero-snapshot-time is-updating';
        snapTimeEl.textContent = '数据更新中…';
      } else {
        snapTimeEl.hidden = true;
      }
    }

    const showEmptyOnly =
      viewState.kind === 'uncollected' ||
      viewState.kind === 'error_no_snapshot' ||
      (viewState.kind === 'loading' && !viewState.hasSnapshot);

    if (mainRow) mainRow.hidden = showEmptyOnly;
    if (subMeta) subMeta.hidden = showEmptyOnly;

    if (emptyBox) {
      emptyBox.replaceChildren();
      emptyBox.hidden = !showEmptyOnly;
      if (viewState.kind === 'uncollected') {
        emptyBox.append(mk('span', 'overview-empty-msg', '尚未采集本机 AI 用量，首次扫描后将展示各应用用量与费用'));
        const scanBtn = mkBtn('ctrl-btn ctrl-accent', '立即扫描');
        evOn(scanBtn, 'click', () => triggerForceScan());
        emptyBox.append(scanBtn);
      } else if (viewState.kind === 'loading' && !viewState.hasSnapshot) {
        emptyBox.append(
          mk('span', 'overview-empty-msg', '正在扫描本机 AI 工具与历史记录…'),
          mk('div', 'skeleton-line'),
        );
      } else if (viewState.kind === 'error_no_snapshot') {
        const hint = classifyActionableError(currentMonitor.last_error ?? '', 'scan');
        emptyBox.append(mk('span', 'overview-empty-msg', hint.title || '暂时无法读取用量，且无历史快照'));
        const acts = mk('div', 'ctrl-actions');
        const retryBtn = mkBtn('ctrl-btn ctrl-accent', '重试');
        evOn(retryBtn, 'click', () => triggerForceScan());
        const detailBtn = mkBtn('mini-link', '查看详情');
        evOn(detailBtn, 'click', () => openSettingsGroup('monitor'));
        acts.append(retryBtn, detailBtn);
        emptyBox.append(acts);
      }
    }

    if (!showEmptyOnly) {
      const heroText = formatHeroTokens(totalTokens);
      animateRollingText(heroTokens, heroText);
      heroTokens.title = `${heroText} Tokens`;
      heroTokens.classList.toggle('is-long', heroText.length >= 10 && heroText.length < 13);
      heroTokens.classList.toggle('is-xl', heroText.length >= 13);
      const heroCost = formatReadableMoneyFromUsd(stats.cost_usd, currentCurrency, currentMonitor.usd_to_cny);
      animateRollingText(byId('hero-cost'), heroCost);

      const deltaBtn = buttonById('hero-delta-badge');
      if (deltaBtn) {
        const todayStats = currentMonitor.periods.today;
        const cmp = computePeriodComparison(
          currentMonitor.daily_history,
          currentPeriod,
          todayStats?.total_tokens ?? 0,
          todayStats?.cost_usd ?? 0,
          localTodayKey(),
        );
        if (currentPeriod === 'all') {
          deltaBtn.hidden = cmp.activeDays <= 0;
          deltaBtn.className = 'delta-badge is-neutral';
          deltaBtn.textContent = `日均 ${formatCompactTokens(cmp.dailyAvgTokens)}`;
          deltaBtn.title = `全量日均 ${formatMoneyFromUsd(cmp.dailyAvgCostUsd, currentCurrency, currentMonitor.usd_to_cny)} · 点击进入趋势对比`;
        } else {
          const badge = formatDeltaBadgeText(cmp.deltaPercent, cmp.previousLabel);
          deltaBtn.hidden = !badge.text;
          deltaBtn.className = `delta-badge is-${badge.direction}`;
          deltaBtn.textContent = badge.text;
          deltaBtn.title = `${cmp.previousLabel}：${formatCompactTokens(cmp.previousTokens)} (${formatMoneyFromUsd(cmp.previousCostUsd, currentCurrency, currentMonitor.usd_to_cny)}) · 点击查看详细对比`;
        }
      }
      const rateSourceText = currentMonitor.rate_source === 'live' ? '实时汇率' : currentMonitor.rate_source === 'cached' ? '缓存汇率' : '参考汇率';
      setTxt('hero-rate-badge', currentCurrency === 'CNY' ? `${rateSourceText} 1$=${currentMonitor.usd_to_cny.toFixed(2)}¥` : 'USD 计价');
      const rateColor = getRateHeatColor(rate, document.documentElement.dataset.theme === 'light');
      const heroRateEl = byId('hero-rate');
      if (heroRateEl) {
        heroRateEl.textContent = `${formatCompactTokens(rate)} 字/分`;
        heroRateEl.style.color = rate > 0 ? rateColor : '';
      }
      const savedBadge = byId('etag-saved-badge');
      if (savedBadge) {
        savedBadge.hidden = savedTokens <= 0;
        savedBadge.textContent = savedTokens > 0 ? `智枢帮你省了 ${formatCompactTokens(savedTokens)} 字数` : '';
      }

      const hitPct = Math.round(Math.max(0, Math.min(1, stats.cache_hit_ratio)) * 100);
      setTxt(
        'hero-sub-meta',
        viewState.kind === 'empty_zero'
          ? `${getUsagePeriodLabel(currentPeriod)} · 已完成采集，本周期暂无调用 · 可切换周期查看`
          : `${getUsagePeriodLabel(currentPeriod)} · ${stats.message_count} 次调用 · 缓存命中 ${hitPct}% · 智枢 ${mcpCalls} 次`,
      );
    }

    const tr = byId('title-rate');
    if (tr) {
      tr.hidden = rate <= 0;
      tr.textContent = `${formatCompactTokens(rate)}/分`;
      tr.style.color = rate > 0 ? getRateHeatColor(rate, document.documentElement.dataset.theme === 'light') : '';
    }

    syncCurrencyToggle();

    document.querySelectorAll<HTMLButtonElement>('.period-pill[data-period]').forEach((btn) => {
      const on = btn.dataset.period === currentPeriod;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-pressed', String(on));
    });
  };

  const renderLimitsCard = () => {
    const list = byId('limits-list');
    if (!list) return;
    list.replaceChildren();

    if (currentMonitor.loading && currentMonitor.limits.length === 0) {
      setTxt('limits-meta', '探测中…');
      list.append(mk('div', 'skeleton-line'), mk('div', 'skeleton-line'));
      return;
    }

    const cardEl = byId('card-limits');
    const mutedIds = new Set(currentSnap?.config.monitor?.muted_limit_providers ?? []);
    const activeLimits = currentMonitor.limits.filter(
      (p) =>
        !(mutedIds.has(p.id) && p.status !== 'ok') &&
        (p.status !== 'unconfigured' || p.windows.length > 0 || Boolean(p.unavailable_reason)),
    );
    setTxt('limits-meta', activeLimits.length > 0 ? `${activeLimits.length} 家已接入 · 按最快用完排序` : '未配置');
    if (cardEl) cardEl.classList.toggle('is-compact-empty', activeLimits.length === 0);

    if (activeLimits.length === 0) {
      const strip = mk('div', 'limits-empty-strip');
      const allowScan = currentSnap?.config.monitor?.allow_third_party_cred_scan ?? true;
      strip.append(
        mk(
          'span',
          'limits-empty-txt',
          allowScan ? '暂未接入套餐额度 · 点击配置或自动探测' : '已关闭本机额度读取 · 只在自己电脑查余额，绝不上传或保存任何账号密码',
        ),
      );
      if (!allowScan && isTauriRuntime()) {
        const allowBtn = mkBtn('mini-link', '授权读取额度');
        evOn(allowBtn, 'click', () => {
          void ipc
            .updateMonitorConfig({ allow_third_party_cred_scan: true })
            .then(commitSnapshot)
            .then(() => {
              showToast('已授权扫描本机 AI 客户端额度');
              triggerForceScan();
            })
            .catch(fail);
        });
        strip.append(allowBtn);
      }
      const goBtn = mkBtn('mini-link', '探测 / 配置 ›');
      evOn(goBtn, 'click', () => openSettingsGroup('monitor'));
      strip.append(goBtn);
      list.append(strip);
      return;
    }

    for (const provider of activeLimits) {
      const card = mk('div', 'limit-provider-card');
      const head = mk('div', 'limit-provider-head');
      const left = mk('div', 'limit-provider-left');
      const icon = createBrandIconElement(provider.id, { label: provider.label, size: 18 });
      const name = mk('span', 'limit-provider-name', provider.label || getVendorLabel(provider.id));
      name.title = provider.label || provider.id;
      left.append(icon, name);
      if (provider.plan_label) left.append(mk('span', 'limit-plan-tag', provider.plan_label));

      const isUnavail = provider.status === 'unavailable' || Boolean(provider.unavailable_reason);
      const statusLabel = isUnavail
        ? '暂不可查'
        : provider.status === 'ok'
          ? '实时'
          : provider.status === 'cached'
            ? '离线缓存'
            : provider.status === 'error'
              ? '异常'
              : '未配置';
      const statusTag = mk('span', `limit-status-tag ${isUnavail ? 'cached' : provider.status}`, statusLabel);
      const tipMsg = provider.unavailable_reason || provider.error_message;
      if (tipMsg) statusTag.title = tipMsg;
      head.append(left, statusTag);
      card.append(head);

      if (provider.windows.length === 0 && (isUnavail || provider.error_message)) {
        const rawErr = provider.error_message || provider.unavailable_reason || '这个渠道暂时查不到余额';
        const hint = classifyActionableError(rawErr, 'limits');
        const box = mk('div', 'small muted');
        if (isUnavail && !provider.error_message) {
          box.textContent = rawErr;
          box.title = rawErr;
        } else {
          renderTechErrorBox(box, hint.title, hint.detail);
        }
        card.append(box);
        if (isTauriRuntime()) {
          const inlineActs = mk('div', 'limit-inline-actions');
          inlineActs.append(
            mkBusyBtn('重测', false, () => executeRecoveryAction('retry_limit', provider.id), inlineActs),
            mkBusyBtn('暂不提醒', false, () => executeRecoveryAction('mute_limit_provider', provider.id), inlineActs),
          );
          card.append(inlineActs);
        }
      } else {
        for (const win of provider.windows) {
          const item = mk('div', 'limit-window-item');
          const row = mk('div', 'limit-window-row');
          const resetInfo = win.reset_at_unix ? formatResetCountdown(win.reset_at_unix, win.reset_text) : win.reset_text;
          const lbl = mk('span', 'limit-window-lbl', `${win.label} · ${resetInfo}`);
          lbl.title = `${win.label} (${resetInfo})`;
          const rem = Math.max(0, Math.min(100, Math.round(win.remaining_percent)));
          const valParts = [`余 ${rem}%`];
          if (win.balance_text) valParts.push(win.balance_text);
          if (win.burn_rate_per_hour != null && win.burn_rate_per_hour > 0 && win.remaining_percent > 0) {
            const etaHrs = win.remaining_percent / win.burn_rate_per_hour;
            if (etaHrs < 48) {
              valParts.push(etaHrs < 1 ? `约 ${Math.max(1, Math.round(etaHrs * 60))}m 耗尽` : `约 ${etaHrs.toFixed(1)}h 耗尽`);
            }
          }
          row.append(lbl, mk('span', 'limit-window-val', valParts.join(' · ')));

          const track = mk('div', 'limit-track');
          const fill = mk('div', `limit-fill ${rem <= 15 ? 'danger' : rem <= 35 ? 'warn' : 'good'}`);
          fill.style.width = `${rem}%`;
          fill.style.background = getQuotaRemainingGradient(rem, document.documentElement.dataset.theme === 'light');
          track.append(fill);
          item.append(row, track);
          card.append(item);
        }
      }
      list.append(card);
    }
  };

  const renderClientsCard = () => {
    const chipsWrap = byId('local-runtimes-chips');
    if (chipsWrap) {
      chipsWrap.replaceChildren();
      for (const rt of currentMonitor.local_runtimes) {
        const chip = mk('span', `runtime-chip${rt.running ? '' : ' off'}`, `${rt.label}${rt.running ? ` (${rt.loaded_models.length})` : ''}`);
        chip.title = rt.running ? `运行中模型：${rt.loaded_models.join(', ') || '已就绪'}` : `${rt.label} 未运行`;
        chipsWrap.append(chip);
      }
    }

    const list = byId('clients-list');
    if (!list) return;
    list.replaceChildren();

    if (currentMonitor.loading && currentMonitor.periods[currentPeriod].clients.length === 0) {
      setTxt('clients-meta', '扫描中…');
      list.append(mk('div', 'skeleton-line'), mk('div', 'skeleton-line'));
      return;
    }

    const stats = currentMonitor.periods[currentPeriod] ?? currentMonitor.periods.today;
    const clients = stats.clients;
    setTxt('clients-meta', `${clients.length} 个工具 · ${stats.models.length} 模型`);

    if (clients.length === 0) {
      const empty = mk('div', 'empty-card');
      empty.append(mk('span', undefined, '当前周期暂无 AI 工具调用记录'));
      const actions = mk('div', 'ctrl-actions');
      const scanBtn = mkBtn('ctrl-btn ctrl-accent', '立即扫描');
      evOn(scanBtn, 'click', () => triggerForceScan());
      actions.append(scanBtn);
      empty.append(actions);
      list.append(empty);
      return;
    }

    const totalTok = Math.max(1, stats.total_tokens);
    const maxClientTok = Math.max(1, ...clients.map((c) => c.total_tokens));

    for (const client of clients) {
      const isExp = expandedClientId === client.id;
      const color = getVendorColor(client.id);
      const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
      const head = mk('div', 'bd-head');
      const left = mk('div', 'bd-name');
      const icon = createBrandIconElement(client.id, { label: client.label, size: 20 });
      const labelEl = mk('span', 'bd-title', client.label || getVendorLabel(client.id));
      labelEl.title = `${client.label} (${client.id}) · 来源: ${client.source}`;
      left.append(icon, labelEl);
      if (client.models.length > 0) {
        left.append(mk('span', 'bd-raw', `${client.models.length}模型`));
      }

      const pct = Math.round((client.total_tokens / totalTok) * 100);
      const metrics = mk('div', 'bd-metrics');
      metrics.append(
        mk('span', 'bd-val', formatCompactTokens(client.total_tokens)),
        mk('span', 'bd-sub', `${formatReadableMoneyFromUsd(client.cost_usd, currentCurrency, currentMonitor.usd_to_cny)} · ${pct}%`),
      );
      head.append(left, metrics);

      const bar = mk('div', 'bar');
      const fill = mk('div', 'bar-fill');
      fill.style.setProperty('--bar-scale', String(Math.max(0.03, client.total_tokens / maxClientTok)));
      fill.style.background = getUsageIntensityGradient(
        client.total_tokens / totalTok,
        document.documentElement.dataset.theme === 'light',
        client.total_tokens,
        currentPeriod,
      );
      bar.append(fill);

      const acc = mk('div', 'row-accordion');
      const inner = mk('div', 'row-accordion-inner');
      const content = mk('div', 'acc-content');

      appendTokenSplitRail(content, color, computeToolTokenSplit(client));
      renderModelSubRows(
        content,
        client.models,
        currentCurrency,
        currentMonitor.usd_to_cny,
        8,
        (model) =>
          `${model.provider} / ${model.model} | 输入 ${formatHeroTokens(model.input_tokens)} · 输出 ${formatHeroTokens(model.output_tokens)} · 缓存 ${formatHeroTokens(model.cache_read_tokens)}`,
        true,
      );

      inner.append(content);
      acc.append(inner);
      row.append(head, bar, acc);
      evOn(row, 'click', () => {
        expandedClientId = expandedClientId === client.id ? null : client.id;
        renderClientsCard();
      });
      list.append(row);
    }
  };

  const renderCloudConnBanner = () => {
    const banner = byId('cloud-conn-banner');
    if (!banner) return;
    const tunnelAlive =
      !currentSnap?.kill_switched &&
      (currentSnap?.tunnel_state.phase !== 'Off' || currentSnap?.config.tunnel_kind === 'none');
    const sameWs =
      !cloudConnWsId ||
      !currentSnap?.active_workspace_id ||
      cloudConnWsId === currentSnap.active_workspace_id;
    if (cloudConnWsName && tunnelAlive && sameWs) {
      banner.replaceChildren(
        mk('span', 'cloud-conn-txt', formatCloudConnectedBanner(cloudConnWsName)),
        mk('span', 'cloud-conn-cta', '查看/撤回 ›'),
      );
      banner.hidden = false;
    } else {
      banner.hidden = true;
      banner.replaceChildren();
    }
  };

  const executeTimedUndo = async (mins: 5 | 15, skipConfirm = false) => {
    const undo = countCombinedUndoableCheckpoints(currentSnap?.recent_activities ?? [], currentCheckpoints);
    const cnt = mins === 5 ? undo.m5 : undo.m15;
    if (cnt <= 0) {
      showToast(`最近 ${mins} 分钟内没有可恢复的改动`);
      return;
    }
    if (
      !skipConfirm &&
      !(await askConfirm(`确定要撤回最近 ${mins} 分钟内的全部 AI 改动吗？当前文件里的新改动会被恢复为修改前版本。`, '确认撤回'))
    ) {
      return;
    }
    try {
      const restored = await ipc.undoCheckpoint(undefined, mins);
      showToast(`已撤回 ${restored.length} 项改动`);
      await Promise.allSettled([refreshState(), refreshSessions(), loadCheckpoints()]);
    } catch (err) {
      fail(err);
    }
  };

  const renderSessionsCard = () => {
    const rawEvents = currentSnap?.recent_activities ?? [];
    const groups = currentSessions.length > 0
      ? currentSessions
      : groupActivitiesFallback(rawEvents, currentSnap?.active_workspace_id ?? '');

    const undoneIds = new Set(currentCheckpoints.filter((c) => c.undone).map((c) => c.id));
    const undo = countCombinedUndoableCheckpoints(rawEvents, currentCheckpoints);
    const coveredCpIds = new Set<string>();
    for (const g of groups) {
      for (const id of g.checkpoint_ids) coveredCpIds.add(id);
      for (const ev of g.events) {
        if (ev.checkpoint_id) coveredCpIds.add(ev.checkpoint_id);
      }
    }
    const diskFallback = selectDiskFallbackCheckpoints(currentCheckpoints, coveredCpIds);

    setTxt(
      'sessions-meta',
      groups.length > 0 ? `${groups.length} 组` : diskFallback.length > 0 ? `${diskFallback.length} 条可还原` : '0 组',
    );
    setTxt('btn-undo-5m', undo.m5 ? `撤回 5m (${undo.m5})` : '撤回 5m');
    setTxt('btn-undo-15m', undo.m15 ? `15m (${undo.m15})` : '15m');
    const b5 = buttonById('btn-undo-5m');
    const b15 = buttonById('btn-undo-15m');
    if (b5) b5.dataset.holdBypass = undo.m5 <= 0 ? '1' : '0';
    if (b15) b15.dataset.holdBypass = undo.m15 <= 0 ? '1' : '0';

    const populateSessionsList = (list: HTMLElement | null, maxGroups: number) => {
      if (!list) return;
      list.replaceChildren();
      if (groups.length === 0 && diskFallback.length === 0) {
        list.append(mk('div', 'empty-quiet', '暂无远端会话记录 · 连上 AI 后自动按任务归组'));
        return;
      }

      for (const group of groups.slice(0, maxGroups)) {
        const isExp = expandedSessionId === group.session_id;
        const card = mk('div', `session-card${isExp ? ' expanded' : ''}`);
        const head = mk('div', 'session-head');

        const main = mk('div', 'session-main');
        const wsLabel = resolveWorkspaceLabel(group.workspace_id, currentSnap);
        const titleText = `${wsLabel} · ${group.total_steps} 步${group.mutating_steps > 0 ? ` (${group.mutating_steps} 处改动)` : ''}`;
        const titleEl = mk('span', 'session-title', titleText);
        titleEl.title = [wsLabel, ...group.files_touched].join('\n');

        const timeRange = `${formatActivityTime(group.started_at_ms, true)}–${formatActivityTime(group.ended_at_ms, true)}`;
        const filesSummary = group.files_touched.length > 0 ? ` · ${group.files_touched.slice(0, 2).map(basenameOf).join(', ')}` : '';
        const subEl = mk('span', 'session-sub', `${timeRange}${filesSummary}${group.failed_steps > 0 ? ` · ${group.failed_steps} 失败` : ''}`);
        subEl.title = group.files_touched.join(', ');
        main.append(titleEl, subEl);

        const actions = mk('div', 'session-actions');
        const activeCpIds = group.checkpoint_ids.filter((id) => !undoneIds.has(id));
        if (group.checkpoint_ids.length > 0) {
          const rbBtn = mk(
            'button',
            'micro-btn',
            activeCpIds.length > 0 ? `整段撤回 (${activeCpIds.length})` : '已整段撤回',
          );
          rbBtn.type = 'button';
          rbBtn.disabled = activeCpIds.length === 0;
          evOn(rbBtn, 'click', async (ev) => {
            ev.stopPropagation();
            if (!(await askConfirm(`确定要一次撤回这 ${activeCpIds.length} 处改动，把文件恢复到操作前的样子吗？`, '确认撤回'))) return;
            void ipc
              .rollbackSession(activeCpIds)
              .then((res) => {
                showToast(
                  res.errors.length > 0
                    ? `已撤回 ${res.restored} 处，${res.errors.length} 项失败：${formatIpcError(res.errors[0])}`
                    : `已整段撤回 ${res.restored} 处改动`,
                );
                return Promise.allSettled([refreshState(), refreshSessions(), loadCheckpoints()]);
              })
              .catch(failMsg('整段撤回失败'));
          });
          actions.append(rbBtn);
        }
        head.append(main, actions);
        evOn(head, 'click', () => {
          expandedSessionId = expandedSessionId === group.session_id ? null : group.session_id;
          renderSessionsCard();
        });

        const acc = mk('div', 'row-accordion');
        const inner = mk('div', 'row-accordion-inner');
        const content = mk('div', 'acc-content');

        for (const step of group.events) {
          const stepEl = mk('div', 'session-step');
          const stepHead = mk('div', 'session-step-head');
          const left = mk('span', undefined, `${TOOL_LABELS[step.tool] ?? step.tool} · ${STATUS_LABELS[step.status] ?? step.status} · ${formatActivityTime(step.ts_unix_ms)}`);
          stepHead.append(left);
          if (step.checkpoint_id) {
            const cid = step.checkpoint_id;
            const isUndone = undoneIds.has(cid);
            const undoStep = mkBtn('micro-btn', isUndone ? '已还原' : '撤销', isUndone);
            evOn(undoStep, 'click', async (ev) => {
              ev.stopPropagation();
              if (!(await askConfirm('确定要把这步改动恢复到修改前的样子吗？当前文件里的新改动会被覆盖。', '确认撤回'))) return;
              void ipc
                .undoCheckpoint(cid)
                .then((restored) => {
                  showToast(`已撤销 ${restored.length} 个文件改动`);
                  return Promise.allSettled([refreshState(), refreshSessions(), loadCheckpoints()]);
                })
                .catch(failMsg('撤销失败'));
            });
            stepHead.append(undoStep);
          }
          const sumEl = mk('div', 'small', step.summary);
          sumEl.title = step.summary;
          stepEl.append(stepHead, sumEl);

          if (step.diff_preview) {
            const diffBox = mk('div', 'diff-box');
            for (const dl of parseUnifiedDiffLines(step.diff_preview).slice(0, 12)) {
              diffBox.append(mk('div', `diff-line diff-${dl.kind}`, dl.text));
            }
            stepEl.append(diffBox);
          }
          content.append(stepEl);
        }

        inner.append(content);
        acc.append(inner);
        card.append(head, acc);
        list.append(card);
      }

      if (diskFallback.length > 0) {
        if (groups.length > 0) {
          list.append(mk('div', 'sessions-section-sep', '本机文件改前备份（可随时还原）'));
        }
        for (const cp of diskFallback.slice(0, Math.max(5, maxGroups))) {
          const card = mk('div', 'session-card');
          const head = mk('div', 'session-head');
          const main = mk('div', 'session-main');
          const opLabel = cp.op === 'delete' ? '删掉的' : cp.op === 'move' ? '移动的' : '改过的';
          const titleEl = mk('span', 'session-title', `${opLabel} ${cp.target_name}`);
          titleEl.title = cp.target_path;
          const subEl = mk(
            'span',
            'session-sub',
            `${formatRelativeTime(cp.ts_unix_secs * 1000)}${cp.undone ? ' · 已还原' : ' · 来自本机备份'}`,
          );
          main.append(titleEl, subEl);
          const actions = mk('div', 'session-actions');
          const btn = mkBtn('micro-btn', cp.undone ? '已还原' : '还原', cp.undone);
          evOn(btn, 'click', async (ev) => {
            ev.stopPropagation();
            if (!(await askConfirm(`确定要把「${cp.target_name}」恢复到 AI 改之前的样子吗？当前文件里的新改动会被覆盖。`, '确认还原'))) return;
            void ipc
              .undoCheckpoint(cp.id)
              .then(() => {
                showToast(`已还原「${cp.target_name}」`);
                return Promise.allSettled([refreshState(), refreshSessions(), loadCheckpoints()]);
              })
              .catch(failMsg('还原失败'));
          });
          actions.append(btn);
          head.append(main, actions);
          card.append(head);
          list.append(card);
        }
      }
    };

    populateSessionsList(byId('sessions-list'), 6);

    const sessionsStage = byId('panel-sessions-view');
    if (sessionsStage) {
      disposeSessionsStageHolds();
    }
    if (sessionsStage && activePanelView === 'sessions') {
      sessionsStage.replaceChildren();
      const tb = mk('div', 'subview-toolbar');
      const summaryText = groups.length > 0
        ? `远端会话与评估 · ${groups.length} 组`
        : diskFallback.length > 0
          ? `本机备份还原 · ${diskFallback.length} 条`
          : '远端会话与评估 · 0 组';
      const leftMeta = mk('span', 'micro-label', summaryText);
      const acts = mk('div', 'card-toolbar-actions');
      for (const mins of [5, 15] as const) {
        const count = mins === 5 ? undo.m5 : undo.m15;
        const b = mkBtn('micro-btn', count ? `撤回 ${mins}m (${count})` : `撤回 ${mins}m`);
        b.dataset.holdBypass = count <= 0 ? '1' : '0';
        sessionsStageHoldDisposers.push(
          attachHoldToConfirm(b, {
            durationMs: 700,
            holdLabel: '长按以撤回',
            onConfirm: () => executeTimedUndo(mins, true),
          }),
        );
        acts.append(b);
      }
      tb.append(leftMeta, acts);
      const fullList = mk('div', 'sessions-list');
      populateSessionsList(fullList, 24);
      sessionsStage.append(tb, fullList);
    }
  };

  const syncBridgeBarVisibility = () => {
    const bar = byId('bridge-bar');
    const btn = buttonById('btn-bridge-toggle');
    if (bar) bar.hidden = false;
    if (btn) {
      btn.setAttribute('aria-expanded', 'true');
      btn.classList.add('is-open');
    }
  };

    const toggleWatchdogInline = () => {
      if (watchdogBusy) return;
      const cur = currentSnap?.config.task_watchdog_enabled ?? true;
      const next = !cur;
      const msg = next ? '已开启「AI 完工提醒」' : '已关闭「AI 完工提醒」';
      if (!isTauriRuntime()) {
        if (currentSnap) currentSnap.config.task_watchdog_enabled = next;
        setChk(optTaskWatchdog, next);
        renderAllToolboxes();
        showToast(msg);
        return;
      }
      watchdogBusy = true;
      void ipc
        .saveSettings({ task_watchdog_enabled: next })
        .then((s) => {
          commitSnapshot(s);
          showToast(msg);
        })
        .catch(failMsg('切换完工提醒失败'))
        .finally(() => {
          watchdogBusy = false;
        });
    };

    const refreshHubSnapSilent = async () => {
      if (!isTauriRuntime()) return;
      const seq = ++hubSnapReqSeq;
      try {
        const snap = await ipc.getHubSnapshot(false);
        if (seq !== hubSnapReqSeq) return;
        currentHubSnap = snap;
        renderAllToolboxes();
      } catch {
        // Non-blocking startup / background hub snapshot check
      }
    };

    const getToolboxInput = (): ToolboxStateInput => {
      const presetMeta = THEME_PRESETS.find((p) => p.id === currentAppearance.theme_preset) ?? THEME_PRESETS[0];
      const rawEvents = currentSnap?.recent_activities ?? [];
      const groupsCount = currentSessions.length > 0
        ? currentSessions.length
        : groupActivitiesFallback(rawEvents, currentSnap?.active_workspace_id ?? '').length;
      const undoableCount = currentCheckpoints.filter((c) => !c.undone).length;
      return {
        appSnap: currentSnap,
        hubSnap: currentHubSnap,
        webQuota: currentWebQuota,
        envShield: currentEnvShield,
        sessionGroupsCount: groupsCount,
        undoableCount,
        appearanceLabel: presetMeta.label,
      };
    };

    const getToolboxActions = () => ({
      onOpenLocalGateways: () => openHubWizard('apps'),
      onOpenWebQuota: () => switchPanelView('webquota'),
      onOpenEnvShield: () => openEnvShieldSpotlight(),
      onOpenHubWizard: () => openHubWizard('home'),
      onOpenFingerprint: () => openDashboard('fingerprint'),
      onToggleWatchdog: () => toggleWatchdogInline(),
      onOpenSessions: () => switchPanelView('sessions'),
      onOpenOrbRules: () => openSettingsGroup('window'),
      onOpenToolboxView: () => switchPanelView('toolbox'),
      onOpenApprovals: () => {
        if (isTauriRuntime()) void ipc.focusApprovalWindow().catch(fail);
      },
      onOpenCmdK: () => cmdPalette.open(),
    });

    const cmdPalette = createCommandPalette((): CommandPaletteItem[] => {
      const tbItems = buildToolboxItems(getToolboxInput());
      const a = getToolboxActions();
      const kw: Record<string, string> = {
        'local-gateways': 'gateway 代理 端口 18080 3425',
        webquota: 'webquota',
        'env-shield': 'env shield 可信网络',
        'hub-wizard': 'hub wizard tailscale muse 配对',
        fingerprint: 'fingerprint',
        watchdog: 'watchdog 开关',
        'undo-sessions': 'undo sessions 记录',
        'orb-rules': 'orb rules 规矩 ignore 窗口',
      };
      const isLight = currentAppearance.theme_preset === 'daylight-crystal';
      return [
        ...tbItems.map((it) => ({
          id: it.id, icon: it.icon, title: it.title, desc: it.desc, keywords: kw[it.id] ?? '', badge: it.status,
          run: () => fireToolboxCard(it.id, a),
        })),
        {
          id: 'toggle-full-auto', icon: 'bolt', title: '切换全自动放行',
          desc: currentSnap?.workspace_full_auto ? '已开启 · 点击关闭' : '关闭中 · 点击开启免常规弹窗',
          keywords: 'full auto 审批', badge: currentSnap?.workspace_full_auto ? '开启' : '关闭',
          run: () => btnWsFullAuto?.click(),
        },
        {
          id: 'toggle-theme', icon: 'sparkle',
          title: isLight ? '切到深色皮肤（黑曜光学）' : '切到浅色皮肤（白昼冷晶）',
          desc: '一键切换亮暗皮肤', keywords: 'theme skin dark light 亮暗 换肤',
          run: () => applyPreset(THEME_PRESETS.find((p) => p.id === (isLight ? 'obsidian-prism' : 'daylight-crystal')) ?? THEME_PRESETS[0]),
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
          run: () => {
            openSettingsGroup('general');
            ensureEnginesCenter(true);
          },
        },
        {
          id: 'export-diag-bundle', icon: 'shield', title: '一键导出脱敏诊断包',
          desc: '打包系统环境、引擎版本、崩溃与脱敏日志并打开文件夹',
          keywords: 'diagnostic bundle export crash log 诊断 排障 崩溃',
          run: () => void runExportDiagnosticBundle(),
        },
        ...(['home', 'tools', 'projects', 'models', 'trends'] as const).map((v) => ({
          id: `view-${v}`, icon: (v === 'trends' ? 'chart' : v === 'projects' ? 'folder' : 'apps') as IconName,
          title: `切到「${PANEL_VIEW_LABELS[v]}」`, desc: '切换主面板视图', keywords: v,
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
      if (activePanelView === 'toolbox') {
        renderToolboxView(byId('panel-toolbox-view'), items, actions, health);
      }
    };

    const openEnvShieldSpotlight = () => {
      switchPanelView('webquota');
      const spotlight = () => {
        const card = byId('panel-webquota-view')?.querySelector<HTMLElement>('.es-card');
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
      window.requestAnimationFrame(() => window.setTimeout(spotlight, 60));
    };

  const renderHomeWebQuotaCard = () => {
    renderWebQuotaHomeCard(byId('card-webquota'), currentWebQuota, {
      onOpenManage: () => switchPanelView('webquota'),
      onEnableAndOpen: () => {
        switchPanelView('webquota');
        if (isTauriRuntime()) {
          void ipc
            .webquotaEnable(true)
            .then((next) => {
              currentWebQuota = next;
              renderHomeWebQuotaCard();
              void webQuotaView?.refresh();
            })
            .catch(failMsg('开启网页额度失败'));
        }
      },
      showToast,
    });
    renderAllToolboxes();
  };

  const refreshHomeWebQuota = async () => {
    const seq = ++webquotaReqSeq;
    try {
      const [wqRes, esRes] = await Promise.allSettled([
        ipc.getWebQuotaStatus(),
        ipc.envShieldSnapshot(),
      ]);
      if (seq !== webquotaReqSeq) return;
      if (wqRes.status === 'fulfilled') currentWebQuota = wqRes.value;
      if (esRes.status === 'fulfilled') currentEnvShield = esRes.value;
      renderHomeWebQuotaCard();
    } catch {
      // Ignore transient startup status check errors
    }
  };

  const syncWebQuotaPolling = () => {
    const shouldPoll =
      isTauriRuntime() && !document.hidden && activePanelView === 'webquota';
    if (!shouldPoll) {
      if (webquotaPollTimer !== null) {
        window.clearInterval(webquotaPollTimer);
        webquotaPollTimer = null;
      }
      return;
    }
    if (webquotaPollTimer === null) {
      webquotaPollTimer = window.setInterval(() => {
        if (!document.hidden && activePanelView === 'webquota') {
          void webQuotaView?.refresh(true);
        }
      }, 5000);
    }
  };

  const openTrendsWithContext = () => {
    const days: 7 | 14 | 30 | 90 =
      currentPeriod === 'last30d' || currentPeriod === 'month'
        ? 30
        : currentPeriod === 'all'
          ? 90
          : 7;
    trendsViewState = { ...trendsViewState, days };
    switchPanelView('trends');
  };

  const currentWorkspaceMetaLabel = () => {
    const wsPath = currentSnap?.config.active_workspace;
    if (!wsPath) return '未选工作区';
    return `${basenameOf(wsPath)}${currentSnap?.active_workspace_readonly ? ' · 只读' : ''}`;
  };

  const renderActiveSubview = () => {
    const stages: Array<[string, ActivePanelView]> = [
      ['panel-tools-view', 'tools'],
      ['panel-projects-view', 'projects'],
      ['panel-models-view', 'models'],
      ['panel-trends-view', 'trends'],
      ['panel-sessions-view', 'sessions'],
      ['panel-webquota-view', 'webquota'],
      ['panel-toolbox-view', 'toolbox'],
    ];

    modulesFlow.hidden = activePanelView !== 'home';
    for (const [id, view] of stages) {
      const stage = byId(id);
      if (stage) stage.hidden = activePanelView !== view;
    }

    setTxt('view-cycle-label', PANEL_VIEW_LABELS[activePanelView]);
    const cycleIcon = byId('view-cycle-icon');
    const srcSvg = viewSwitcherMenu?.querySelector(`[data-panel-view="${activePanelView}"] svg`);
    if (cycleIcon && srcSvg) {
      const cloned = srcSvg.cloneNode(true) as SVGElement;
      cloned.setAttribute('width', '12');
      cloned.setAttribute('height', '12');
      cycleIcon.replaceChildren(cloned);
    }

    document.querySelectorAll<HTMLButtonElement>('[data-panel-view]').forEach((btn) => {
      const active = btn.dataset.panelView === activePanelView;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-selected', String(active));
      if (btn.classList.contains('quick-pill')) btn.hidden = active;
    });

    syncBridgeBarVisibility();

    if (activePanelView === 'trends') {
      renderTrendsCompareView(byId('panel-trends-view'), currentMonitor, currentCurrency, trendsViewState, {
        onChangeDays: (days) => {
          trendsViewState = { ...trendsViewState, days };
          renderActiveSubview();
        },
        onChangeMetric: (metric) => {
          trendsViewState = { ...trendsViewState, metric };
          renderActiveSubview();
        },
        onChangeChartMode: (chartMode) => {
          trendsViewState = { ...trendsViewState, chartMode };
          renderActiveSubview();
        },
        onOpenWideDashboard: () => openDashboard('trends'),
        onForceScan: () => triggerForceScan(),
        workspaceLabel: currentWorkspaceMetaLabel(),
      });
    } else if (activePanelView === 'tools') {
      renderToolsDeepView(byId('panel-tools-view'), currentMonitor, currentPeriod, currentCurrency, toolsViewState, {
        onChangePeriod: (period) => {
          userSelectedPeriod = true;
          currentPeriod = period;
          renderOverviewCard();
          renderClientsCard();
          renderActiveSubview();
        },
        onChangeSort: (sortBy) => {
          toolsViewState = { ...toolsViewState, sortBy };
          renderActiveSubview();
        },
        onToggleExpand: (clientId) => {
          const count = (currentMonitor.periods[currentPeriod] ?? currentMonitor.periods.today).clients.length;
          const next = toggleDeepItemExpanded(
            clientId,
            count,
            toolsViewState.expandedToolId,
            toolsViewState.collapsedToolIds,
          );
          toolsViewState = {
            ...toolsViewState,
            expandedToolId: next.expandedId,
            collapsedToolIds: next.collapsedIds,
          };
          renderActiveSubview();
        },
        onOpenWideDashboard: () => openDashboard('clients'),
      });
    } else if (activePanelView === 'projects') {
      renderProjectsDeepView(byId('panel-projects-view'), currentMonitor, currentPeriod, currentCurrency, projectsViewState, {
        onChangePeriod: (period) => {
          userSelectedPeriod = true;
          currentPeriod = period;
          renderOverviewCard();
          renderClientsCard();
          renderActiveSubview();
        },
        onChangeSort: (sortBy) => {
          projectsViewState = { ...projectsViewState, sortBy };
          renderActiveSubview();
        },
        onToggleExpand: (projectKey) => {
          const count = ((currentMonitor.periods[currentPeriod] ?? currentMonitor.periods.today).projects ?? []).length;
          const next = toggleDeepItemExpanded(
            projectKey,
            count,
            projectsViewState.expandedProjectKey,
            projectsViewState.collapsedProjectKeys,
          );
          projectsViewState = {
            ...projectsViewState,
            expandedProjectKey: next.expandedId,
            collapsedProjectKeys: next.collapsedIds,
          };
          renderActiveSubview();
        },
        onOpenWideDashboard: () => openDashboard('projects'),
        onForceScan: () => triggerForceScan(),
      });
    } else if (activePanelView === 'models') {
      renderModelsDeepView(byId('panel-models-view'), currentMonitor, currentPeriod, currentCurrency, modelsViewState, {
        onChangePeriod: (period) => {
          userSelectedPeriod = true;
          currentPeriod = period;
          renderOverviewCard();
          renderClientsCard();
          renderActiveSubview();
        },
        onChangeSort: (sortBy) => {
          modelsViewState = { ...modelsViewState, sortBy };
          renderActiveSubview();
        },
        onOpenWideDashboard: () => openDashboard('clients'),
        onOpenFingerprint: (model) => openDashboard('fingerprint', model),
      });
    } else if (activePanelView === 'sessions') {
      renderSessionsCard();
    } else if (activePanelView === 'toolbox') {
      renderAllToolboxes();
    }
  };

  const openSettingsDrawer = () => {
    if (!settingsDrawer) return;
    if (settingsDrawer.hidden && document.activeElement instanceof HTMLElement) {
      lastSettingsTriggerEl = document.activeElement;
    }
    settingsDrawer.hidden = false;
    syncSettingsSplitState(activeSettingsGroup);
    byId('btn-close-drawer')?.focus();
  };

  const closeSettingsDrawer = () => {
    if (!settingsDrawer || settingsDrawer.hidden) return;
    settingsDrawer.hidden = true;
    if (lastSettingsTriggerEl?.isConnected) {
      lastSettingsTriggerEl.focus();
      lastSettingsTriggerEl = null;
    }
  };

  const switchPanelView = (view: ActivePanelView) => {
    activePanelView = view;
    closeSettingsDrawer();
    renderMonitorStatusBar();
    renderActiveSubview();
    syncWebQuotaPolling();
    if (view === 'webquota') {
      void webQuotaView?.refresh();
    }
    document.querySelectorAll<HTMLElement>('.view-stage').forEach((el) => {
      el.scrollTop = 0;
    });
    window.scrollTo?.(0, 0);
  };

  // 设置页：额度凭据列表
  const renderLimitCredsList = () => {
    const wrap = byId('limit-creds-list');
    if (!wrap) return;
    wrap.replaceChildren();

    const statusById = new Map(currentMonitor.limits.map((l) => [l.id, l]));
    for (const item of LIMIT_PROVIDER_CATALOG) {
      const live = statusById.get(item.id);
      const isExp = expandedCredProviderId === item.id;
      const box = mk('div', 'limit-cred-item');

      const head = mk('div', 'limit-cred-head');
      const left = mk('div', 'bd-name');
      const icon = createBrandIconElement(item.id, { label: item.label, size: 18 });
      left.append(icon, mk('span', 'small bold', item.label));

      const sourceLabel =
        live?.credential_source === 'local_auto'
          ? '本地探测'
          : live?.credential_source === 'imported'
            ? '已导入'
            : live?.credential_source === 'manual'
              ? '已配置'
              : '未配置';
      head.append(left, mk('span', 'limit-status-tag', `${sourceLabel} ▾`));
      evOn(head, 'click', () => {
        expandedCredProviderId = expandedCredProviderId === item.id ? null : item.id;
        renderLimitCredsList();
      });
      box.append(head);

      if (isExp) {
        const form = mk('div', 'limit-cred-form');
        const secretInput = mk('input');
        secretInput.type = 'password';
        secretInput.placeholder = item.placeholder;
        const baseUrlStorageKey = `lingohub.v2.limitBaseUrl.${item.id}`;
        let baseUrlInput: HTMLInputElement | null = null;
        if (item.needsBaseUrl) {
          baseUrlInput = mk('input');
          baseUrlInput.type = 'text';
          baseUrlInput.placeholder = '接口网址（如 https://api.example.com）';
          try {
            baseUrlInput.value = localStorage.getItem(baseUrlStorageKey) ?? '';
          } catch {}
          form.append(baseUrlInput);
        }
        form.append(secretInput);

        const row = mk('div', 'row-actions');
        const saveBtn = mkBtn('btn-pri', '加密保存');
        evOn(saveBtn, 'click', () => {
          const secret = secretInput.value.trim();
          if (!secret) {
            showToast('请先输入凭据密钥；如需删除请点击「清除」');
            secretInput.focus();
            return;
          }
          const baseUrl = baseUrlInput?.value.trim() || null;
          try {
            if (baseUrl) localStorage.setItem(baseUrlStorageKey, baseUrl);
            else localStorage.removeItem(baseUrlStorageKey);
          } catch {}
          void ipc
            .setLimitCredential(item.id, secret, baseUrl)
            .then((limits) => {
              currentMonitor = { ...currentMonitor, limits };
              renderLimitsCard();
              renderLimitCredsList();
              showToast(`${item.label} 凭据已加密保存并刷新`);
            })
            .catch(failMsg('保存凭据失败'));
        });
        const clearBtn = mkBtn('micro-btn', '清除');
        evOn(clearBtn, 'click', () => {
          try {
            localStorage.removeItem(baseUrlStorageKey);
          } catch {}
          void ipc
            .setLimitCredential(item.id, '', null)
            .then((limits) => {
              currentMonitor = { ...currentMonitor, limits };
              renderLimitsCard();
              renderLimitCredsList();
              showToast(`已清除 ${item.label} 手动凭据`);
            })
            .catch(failMsg('清除凭据失败'));
        });
        row.append(saveBtn, clearBtn);
        form.append(row);
        box.append(form);
      }
      wrap.append(box);
    }
  };

  const renderMonitorSnapshot = (snap: MonitorSnapshot) => {
    monitorHydrated = true;
    currentMonitor = snap;
    if (snap.currency) currentCurrency = snap.currency;
    syncCurrencyToggle();
    renderMonitorStatusBar();
    renderOverviewCard();
    renderLimitsCard();
    renderClientsCard();
    renderHeatmap();
    renderHomeTrendSpline(
      byId('home-trend-plot'),
      byId('home-trend-meta'),
      byId('home-trend-dates'),
      currentMonitor,
      currentCurrency,
      openTrendsWithContext,
    );
    renderLimitCredsList();
    renderActiveSubview();

    const tokText = snap.tokscale_available
      ? `本地用量扫描引擎 ${snap.tokscale_version ?? '已就绪'}`
      : '首次扫描将自动下载校验本地用量扫描引擎';
    const rtNames = snap.local_runtimes.filter((r) => r.running).map((r) => r.label);
    setTxt('scan-engine-status', `${tokText}${rtNames.length ? ` · 运行中: ${rtNames.join(' / ')}` : ''}`);
  };
  onThemePaletteChanged = () => {
    renderOverviewCard();
    renderLimitsCard();
    renderClientsCard();
    renderHeatmap();
    renderActiveSubview();
    renderAllToolboxes();
  };

  const applyCurrency = (next: CurrencyCode) => {
    currentCurrency = next;
    syncCurrencyToggle();
    renderOverviewCard();
    renderClientsCard();
    renderHeatmap();
    renderHomeTrendSpline(
      byId('home-trend-plot'),
      byId('home-trend-meta'),
      byId('home-trend-dates'),
      currentMonitor,
      currentCurrency,
      openTrendsWithContext,
    );
    renderActiveSubview();
    if (isTauriRuntime()) {
      const reqSeq = ++currencyReqSeq;
      void ipc
        .updateMonitorConfig({ currency: currentCurrency })
        .then((snap) => {
          if (reqSeq === currencyReqSeq) commitSnapshot(snap);
        })
        .catch(fail);
    }
  };

  // 隧道与桥接条渲染
  const renderTunnelStatus = (st: TunnelState, kill: boolean, snap: AppStateSnapshot | null) => {
    if (reconnectTimer !== null) {
      window.clearInterval(reconnectTimer);
      reconnectTimer = null;
    }
    const ph = st.phase;
    const busy = ph === 'Online' || ph === 'Starting' || ph === 'Probing' || ph === 'DegradedReconnecting';
    const netCls = ph === 'Online' ? (st.latency_ms >= 1200 ? ' net-slow' : st.latency_ms >= 350 ? ' net-mid' : '') : '';

    const dot = byId('live-dot');
    if (dot) {
      dot.className = kill || ph === 'Error' ? 'live-dot error' : ph === 'Online' ? `live-dot on${netCls}` : busy ? 'live-dot starting' : 'live-dot';
    }

    const cfgK = snap?.config.tunnel_kind ?? 'cloudflare';
    const runK = busy && snap?.active_tunnel_kind ? snap.active_tunnel_kind : cfgK;
    const lbl = CH_META.find((m) => m[0] === runK)?.[1] ?? '固定域名';

    // A heartbeat or a background refresh can replay the same retry. Keep its
    // deadline, the disclosure's open state and the user's target under the pointer.
    const rec = ph === 'DegradedReconnecting' && !kill;
    const retryKey = rec ? `${runK}/${st.attempt}` : '';
    if (reconnectKey !== retryKey) {
      reconnectKey = retryKey;
      reconnectNextAtMs = rec ? Date.now() + tunnelRetryDelaySeconds(st.attempt) * 1000 : null;
    }
    const remainingSeconds = () => reconnectNextAtMs === null ? null
      : Math.max(0, Math.ceil((reconnectNextAtMs - Date.now()) / 1000));
    const err = byId('err-banner');
    const isError = ph === 'Error' && !kill;
    const issue = rec ? st.reason : isError ? st.message : '';
    const parts = extractErrorParts(issue);
    const retryText = (seconds: number | null) => rec
      ? formatTunnelRetryStatus({ ...st, reason: parts.message }, seconds)
      : '';
    const nextBannerKey = rec || isError
      ? JSON.stringify([ph, runK, issue, isError ? st.suggestion : '', Boolean(snap?.has_ngrok_token)])
      : '';
    if (err && bannerKey !== nextBannerKey) {
      bannerKey = nextBannerKey;
      err.hidden = !nextBannerKey;
      err.className = rec ? 'err-banner warn' : 'err-banner';
      if (!nextBannerKey) {
        err.replaceChildren();
      } else {
        const message = isError
          ? `${parts.message}${st.suggestion ? `：${st.suggestion}` : ''}`
          : retryText(remainingSeconds());
        renderTechErrorBox(err, message, parts.detail);
        const actRow = mk('div', 'err-banner-actions');
        const addBtn = (text: string, primary: boolean, onClick: () => void | Promise<unknown>) =>
          actRow.append(mkBusyBtn(text, primary, onClick, actRow));
        const switchAndConnect = (nextKind: TunnelKind, labelText: string) => {
          if (currentRemoteConfig?.force_blocked) {
            showToast('当前版本过旧，已暂停开启新的云电脑连接');
            return;
          }
          showToast(`正在切换至${labelText}并连接…`);
          return ipc
            .startTunnel(nextKind)
            .then(async (nextSt) => {
              await refreshState();
              if (nextSt.phase === 'Online') copyTextWithToast(activeMcpUrl(), `已连上${labelText}并复制地址`, false);
            })
            .catch(failMsg('连接失败'));
        };
        if (runK === 'tailscale') {
          addBtn('打开并连接 Tailscale', true, () => {
            return ipc
              .hubHelperAction('tailscale_launch_gui')
              .then((r) => showToast(r.message))
              .catch(failMsg('启动 Tailscale 失败'));
          });
          addBtn('改用免注册线路并连接', false, () => switchAndConnect('cloudflare', '免注册线路'));
        } else if (runK === 'cloudflare') {
          if (snap?.has_ngrok_token) {
            addBtn('改用固定域名连接', true, () => switchAndConnect('ngrok', '固定域名'));
          }
          addBtn('改用 Tailscale 连接', !snap?.has_ngrok_token, () => switchAndConnect('tailscale', 'Tailscale'));
          addBtn('网络自诊', false, () => openSettingsGroup('bridge'));
        } else if (runK === 'ngrok') {
          addBtn('改用免注册线路并连接', true, () => switchAndConnect('cloudflare', '免注册线路'));
          addBtn('网络自诊', false, () => openSettingsGroup('bridge'));
        } else {
          addBtn('改用免注册线路并连接', true, () => switchAndConnect('cloudflare', '免注册线路'));
        }
        addBtn('打开连接向导', false, () => openHubWizard('home'));
        if (actRow.childElementCount > 0) err.append(actRow);
      }
    }

    const retryCaption = rec ? err?.firstElementChild : null;
    const updateStatusText = () => {
      const countdown = remainingSeconds();
      const statusText = kill
        ? '● 已断开 (只让 AI 看)'
        : ph === 'Online'
          ? `● ${lbl} · ${st.latency_ms}ms`
          : ph === 'Starting'
            ? `● ${lbl} 连接中…`
            : ph === 'Probing'
              ? `● ${lbl} 测速中…`
              : ph === 'DegradedReconnecting'
                ? `● 重连 #${st.attempt}${countdown ? ` (${countdown}s)` : ''}`
                : ph === 'Error'
                  ? `● ${lbl} 出错`
                  : `${lbl} · 未连接`;

      if (statusPillBtn) {
        statusPillBtn.className = kill ? 'ctrl-status killed' : ph === 'Online' ? `ctrl-status online${netCls}` : 'ctrl-status';
        const caption = `${statusText} ▾`;
        if (statusPillBtn.textContent !== caption) statusPillBtn.textContent = caption;
      }
      setTxt('mini-status-chip', statusText.replace(/^●\s*/, ''));

      if (retryCaption) {
        const text = retryText(countdown);
        if (retryCaption.textContent !== text) retryCaption.textContent = text;
      }
      if (!countdown && reconnectTimer !== null) {
        window.clearInterval(reconnectTimer);
        reconnectTimer = null;
      }
    };
    updateStatusText();
    if (rec && remainingSeconds() && !document.hidden) {
      reconnectTimer = window.setInterval(updateStatusText, 1000);
    }

    const wsLabel = basenameOf(snap?.config.active_workspace);
    const chipText = kill
      ? '已断开'
      : ph === 'Online'
        ? '已连接'
        : ph === 'Starting' || ph === 'Probing'
          ? '连接中'
          : ph === 'DegradedReconnecting'
            ? `重连#${st.attempt}`
            : ph === 'Error'
              ? '连接出错'
              : '未连接';
    setTxt('bridge-chip-label', chipText);
    const chipBtn = buttonById('btn-bridge-toggle');
    if (chipBtn) chipBtn.title = `${lbl} · ${wsLabel} · 云电脑连接状态`;

    if (btnTunnelToggle) {
      const blocked = Boolean(currentRemoteConfig?.force_blocked) && !busy;
      btnTunnelToggle.textContent = busy ? '停止' : blocked ? '需更新' : '开始连接';
      btnTunnelToggle.dataset.busy = busy ? '1' : '0';
      if (busy) btnTunnelToggle.disabled = false;
      btnTunnelToggle.title = blocked ? '当前版本过旧，已暂停开启新的云电脑连接，请先在顶部下载新版' : '';
    }
    const bk = buttonById('btn-kill-switch');
    if (bk) {
      bk.classList.toggle('active', kill);
      bk.dataset.holdBypass = kill ? '1' : '0';
      bk.textContent = kill ? '已断开 · 点此恢复' : '断开';
      bk.title = kill ? '已断开 · 点此恢复云电脑连接 (Ctrl+Shift+Alt+X)' : '长按立刻断开云端连接 (Ctrl+Shift+Alt+X)';
    }

    const pendingCount = snap?.pending_approvals_count ?? 0;
    const pendingBtn = buttonById('pending-approvals-badge');
    if (pendingBtn) {
      pendingBtn.hidden = pendingCount <= 0;
      pendingBtn.textContent = `待确认 ${pendingCount}`;
    }
    renderAllToolboxes();
  };

  const syncCustomSkinButton = () => setHid('btn-clear-custom-skin', !localStorage.getItem(CUSTOM_SKIN_KEY));
  const updateTunnelSubBoxes = (kind: TunnelKind) => {
    for (const k of ['ngrok', 'cloudflare', 'custom']) setHid(`box-${k}`, kind !== k);
  };

  const renderWindowBehaviorIcon = (behavior: WindowBehavior): SVGSVGElement => {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('width', '13');
    svg.setAttribute('height', '13');
    svg.innerHTML =
      behavior === 'topmost'
        ? '<path d="M12 19V5M6 11l6-6 6 6M5 3h14"/>'
        : behavior === 'desktop'
          ? '<path d="M12 5v14M6 13l6 6 6-6M5 21h14"/>'
          : '<rect x="4" y="5" width="16" height="14" rx="2"/><path d="M4 9.5h16"/>';
    return svg;
  };

  const syncWindowBehaviorUi = (behavior: WindowBehavior) => {
    currentWindowBehavior = behavior;
    const meta = getWindowBehaviorMeta(behavior);
    const btn = buttonById('btn-window-behavior');
    if (btn) {
      btn.replaceChildren(renderWindowBehaviorIcon(behavior));
      btn.title = meta.title;
      btn.classList.toggle('is-active', behavior !== 'normal');
    }
    setTxt('summary-window', meta.label);
    document.querySelectorAll<HTMLButtonElement>('[data-win-behavior]').forEach((b) => {
      const on = b.dataset.winBehavior === behavior;
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', String(on));
    });
  };

  const syncRulesSaveBtn = () => {
    if (!btnSaveRules) return;
    const ready = Boolean(currentSnap?.active_workspace_id && rulesLoader.getLoadedWsId() === currentSnap.active_workspace_id);
    btnSaveRules.disabled = !ready;
    btnSaveRules.textContent = rulesDirty ? '保存项目规矩 *' : '保存项目规矩';
  };

  const syncRulePresetCheckboxes = () => {
    const activeSet = parseIgnorePatternSet(rulesIgnoreInput?.value ?? '');
    document.querySelectorAll<HTMLInputElement>('.ignore-preset-cb').forEach((cb) => {
      cb.checked = activeSet.has(cb.value);
    });
  };

  const renderRulesPayload = (payload: WorkspaceRulesPayload) => {
    if (rulesIgnoreInput) rulesIgnoreInput.value = payload.ignore_text;
    if (rulesMdInput) rulesMdInput.value = payload.rules_text;
    setTxt('rules-active-source', payload.active_rules_source ?? '未配置');
    rulesDirty = false;
    syncRulePresetCheckboxes();
    syncRulesSaveBtn();
  };

  const rulesLoader = createWorkspaceRulesLoader({
    getWorkspaceRules: ipc.getWorkspaceRules,
    saveWorkspaceRules: ipc.saveWorkspaceRules,
    getActiveWorkspaceId: () => currentSnap?.active_workspace_id ?? '',
    onRender: renderRulesPayload,
    onError: (e) => {
      syncRulesSaveBtn();
      failMsg('读取规矩失败')(e);
    },
  });

  const completeSwitchWithConfirm = async (
    res: Parameters<typeof completeWorkspaceSwitch>[0],
    fallbackPath: string | null,
  ): Promise<boolean> => {
    if (!res) return false;
    if (res.switched) return true;
    if (!res.requires_job_confirm) return false;
    const ok = await askConfirm(
      `当前文件夹仍有 ${res.active_job_count} 个后台任务在运行，切换将终止这些任务，确定继续？`,
      '确认切换',
    );
    if (!ok) return false;
    const done = await completeWorkspaceSwitch(res, fallbackPath, ipc.switchWorkspace, () => true);
    return Boolean(done);
  };

  const renderExtraWorkspaces = bindExtraWorkspaces(
    buttonById('btn-add-ws'), byId('ws-extra-bar'), () => refreshState(), showToast, failMsg,
  );

  const renderSnapshot = (snap: AppStateSnapshot) => {
    currentSnap = snap;
    const cfg = snap.config;

    const appearance = cfg.appearance ?? DEFAULT_APPEARANCE_CONFIG;
    applyAndSyncAppearance(appearance, snap.theme);

    const monitorCfg: MonitorConfig = cfg.monitor ?? DEFAULT_MONITOR_CONFIG;
    const normPeriod = (p?: string): UsagePeriodKey =>
      p === 'week' ? 'last7d' : p === 'month' ? 'last30d' : isUsagePeriodKey(p) ? p : 'today';
    const defPeriod = normPeriod(monitorCfg.default_period);
    currentCurrency = monitorCfg.currency ?? 'CNY';
    if (!userSelectedPeriod) {
      currentPeriod = defPeriod;
    }
    syncCurrencyToggle();
    if (selDefaultPeriod) selDefaultPeriod.value = defPeriod;
    if (selRefreshInterval) selRefreshInterval.value = String(monitorCfg.refresh_interval_sec ?? 60);
    if (selRelayPercent) selRelayPercent.value = String(monitorCfg.relay_price_percent ?? 100);
    setChk(optCredScan, monitorCfg.allow_third_party_cred_scan ?? true);
    if (selExportPeriod) selExportPeriod.value = defPeriod === 'today' ? 'last30d' : defPeriod;

    setHid('temp-dir-banner', !snap.running_in_temp);

    applyHomeModulesLayout(monitorCfg.home_modules ?? DEFAULT_HOME_MODULE_PREFS);
    renderModulePrefsList();

    syncWindowBehaviorUi(cfg.window_behavior ?? 'normal');
    if (inputToggleShortcut) inputToggleShortcut.value = cfg.toggle_panel_shortcut || 'Ctrl+Shift+Space';
    setTxt('summary-general', cfg.toggle_panel_shortcut || 'Ctrl+Shift+Space');
    setChk(optKeepAwake, cfg.keep_awake_on_tunnel ?? true);
    setChk(optEdgeDock, Boolean(cfg.edge_dock_enabled));
    setHid('edge-dock-side-row', !cfg.edge_dock_enabled);
    if (selEdgeDockSide) selEdgeDockSide.value = cfg.edge_dock_side ?? 'right';

    renderTunnelStatus(snap.tunnel_state, snap.kill_switched, snap);

    setTxt('ws-name', basenameOf(cfg.active_workspace));
    const wsPathEl = byId('ws-path');
    if (wsPathEl) {
      wsPathEl.textContent = cfg.active_workspace ?? '未选给 AI 的文件夹';
      wsPathEl.title = cfg.active_workspace ?? '';
    }
    const bridgeBarEl = byId('bridge-bar');
    if (bridgeBarEl) {
      bridgeBarEl.classList.toggle('is-no-workspace', !cfg.active_workspace);
      bridgeBarEl.classList.toggle('is-disconnected', snap.tunnel_state.phase !== 'Online' && cfg.tunnel_kind !== 'none');
    }
    const pickWsBtn = buttonById('btn-pick-ws');
    if (pickWsBtn) pickWsBtn.classList.toggle('ctrl-accent', !cfg.active_workspace);
    const openWsBtn = buttonById('btn-open-ws');
    if (openWsBtn) openWsBtn.disabled = !cfg.active_workspace;

    const setPill = (el: HTMLElement | null, on: boolean, onLabel: string, offLabel: string, cls: string) => {
      if (!el) return;
      el.textContent = on ? onLabel : offLabel;
      el.setAttribute('aria-pressed', String(on));
      el.classList.toggle(cls, on);
    };
    setPill(btnWsTrust, Boolean(snap.workspace_trusted), '不问直接改', '改文件前先问我', 'is-tr');
    const isReadonly = Boolean(snap.active_workspace_readonly);
    const isFullAuto = Boolean(snap.workspace_full_auto) && !isReadonly;
    if (btnWsFullAuto) {
      btnWsFullAuto.setAttribute('aria-pressed', String(isFullAuto));
      btnWsFullAuto.classList.toggle('is-fa', isFullAuto);
      btnWsFullAuto.disabled = isReadonly;
      const faTitle = byId('fa-pill-title');
      const faDesc = byId('fa-pill-desc');
      if (faTitle) faTitle.textContent = isFullAuto ? '全自动放行 · 已开启' : '全自动放行';
      if (faDesc) {
        faDesc.textContent = isReadonly
          ? '只读模式下不可开启'
          : isFullAuto
            ? '常规改写与命令自动放行 · 仅拦红线'
            : '关闭中 · 常规命令与改动会先问你';
      }
      btnWsFullAuto.title = isReadonly
        ? '只读模式下不可开启全自动放行'
        : isFullAuto
          ? '已开启全自动放行（点击切回先问我）'
          : '点击开启全自动放行（高危红线仍会弹窗）';
    }
    setPill(btnWsReadonly, isReadonly, '只让 AI 看', '允许 AI 改文件', 'is-ro');

    const extras = cfg.extra_workspaces ?? [];
    renderExtraWorkspaces(extras);
    if (wsSelectMenu) {
      wsSelectMenu.replaceChildren();
      for (const bm of cfg.recent_workspaces) {
        const isCur = bm.path === cfg.active_workspace;
        const btn = mkBtn(`ws-menu-item${isCur ? ' active' : ''}`);
        const top = mk('div', 'ws-menu-top');
        top.append(
          mk('span', 'ws-menu-name', `${basenameOf(bm.path)}${bm.read_only ? ' · 只让 AI 看' : ''}`),
          mk('small', undefined, isCur ? '当前' : extras.includes(bm.path) ? '同时授权中' : ''),
        );
        btn.append(top, mk('span', 'ws-menu-path', bm.path));
        evOn(btn, 'click', () => {
          closeMenus();
          if (isCur) return;
          void ipc
            .switchWorkspace(bm.path, false)
            .then(async (res) => {
              if (await completeSwitchWithConfirm(res, bm.path)) {
                showToast('已切换给 AI 的文件夹');
                await refreshState();
              }
            })
            .catch(failMsg('切换失败'));
        });
        wsSelectMenu.append(btn);
      }
      const addBtn = mkBtn('ws-menu-add', '+ 选择其他文件夹…');
      evOn(addBtn, 'click', () => {
        closeMenus();
        byId('btn-pick-ws')?.click();
      });
      wsSelectMenu.append(addBtn);
    }

    const wsExcBar = byId('ws-exceptions-bar');
    if (wsExcBar) {
      wsExcBar.replaceChildren();
      const prefixes = cfg.workspace_policies?.[snap.active_workspace_id]?.allowed_command_prefixes ?? [];
      const showTrustExc = Boolean(snap.workspace_trusted) && !snap.workspace_full_auto;
      wsExcBar.hidden = !showTrustExc && prefixes.length === 0;
      if (snap.workspace_trusted && !snap.workspace_full_auto) {
        const chip = mk('span', 'ws-exc-chip ws-exc-trust');
        const revBtn = mkBtn('ws-exc-revoke', '收回');
        evOn(revBtn, 'click', () => {
          void ipc.setWorkspaceTrust(false).then(() => {
            showToast('已收回「始终允许此文件夹」');
            return refreshState();
          }).catch(fail);
        });
        chip.append(mk('span', undefined, '例外：始终允许此文件夹'), revBtn);
        wsExcBar.append(chip);
      }
      for (const prefix of prefixes) {
        const chip = mk('span', 'ws-exc-chip ws-exc-cmd');
        const lbl = mk('span', undefined, `放行命令：${prefix}`);
        lbl.title = prefix;
        const revBtn = mkBtn('ws-exc-revoke', '收回');
        evOn(revBtn, 'click', () => {
          void ipc
            .revokeCommandPrefix(snap.active_workspace_id, prefix)
            .then((ok) => {
              showToast(ok ? `已收回「${prefix}」自动放行` : '未找到该放行规则');
              return refreshState();
            })
            .catch(fail);
        });
        chip.append(lbl, revBtn);
        wsExcBar.append(chip);
      }
    }

    let legacyImported = false;
    try {
      legacyImported = localStorage.getItem('lingohub.v2.legacyImported') === '1';
    } catch {}
    setHid('legacy-banner', snap.has_ngrok_token || snap.has_cf_token || legacyImported);
    document.querySelectorAll<HTMLInputElement>('input[name="tunnel"]').forEach((r) => {
      r.checked = r.value === cfg.tunnel_kind;
    });
    document.querySelectorAll<HTMLButtonElement>('.ch-menu-item').forEach((b) => {
      b.classList.toggle('active', b.dataset.ch === cfg.tunnel_kind);
    });
    updateTunnelSubBoxes(cfg.tunnel_kind);

    if (inputNgrokToken) inputNgrokToken.placeholder = snap.has_ngrok_token ? '已保存（更换才填）' : '粘贴固定线路连接密码';
    if (inputNgrokDomain && !domainDirty) inputNgrokDomain.value = cfg.ngrok_domain ?? '';
    if (selProxyMode && typeof cfg.proxy_mode === 'string') selProxyMode.value = cfg.proxy_mode;
    setChk(chkCfNamed, cfg.cf_named_tunnel);
    setHid('cf-token-row', !cfg.cf_named_tunnel);
    if (inputCfToken) inputCfToken.placeholder = snap.has_cf_token ? '已保存' : '备用线路连接密码';
    if (inputCfPublicUrl && !cfUrlDirty) inputCfPublicUrl.value = cfg.custom_tunnel_url ?? '';
    if (inputCustomUrl && !customUrlDirty) inputCustomUrl.value = cfg.custom_tunnel_url ?? '';
    if (inputCustomCfg && !customCfgDirty) inputCustomCfg.value = cfg.custom_tunnel_config ?? '';

    const activeSkin = cfg.skin || 'prism';
    syncActiveOrbSkinUi(activeSkin);

    setChk(optAutoRo, snap.auto_approve_readonly_cmds);
    setChk(optAutoWrite, snap.auto_approve_normal_writes);
    setChk(optAutoConnect, cfg.auto_connect);
    setChk(optAutoReconnect, cfg.auto_reconnect_tunnel ?? true);
    setChk(optShowBall, cfg.show_ball);
    syncSkinBallToggle(cfg.show_ball);
    syncBallSizeUi(cfg.ball_size);
    setChk(optTaskWatchdog, cfg.task_watchdog_enabled ?? true);
    setChk(optTaskWatchdogSound, cfg.task_watchdog_sound ?? true);
    if (inputDailyBudget && document.activeElement !== inputDailyBudget) {
      inputDailyBudget.value = cfg.daily_budget_amount && cfg.daily_budget_amount > 0 ? String(cfg.daily_budget_amount) : '';
    }
    if (selBudgetCurrency) {
      selBudgetCurrency.value = cfg.daily_budget_currency === 'USD' ? 'USD' : 'CNY';
    }
    renderMenuShortcutsEditor(cfg.ball_menu_shortcuts);
    setChk(optEdgePeek, cfg.stealth.edge_peek);
    setChk(optHideFs, cfg.stealth.hide_fullscreen);
    setChk(optStealth, cfg.stealth.capture_stealth);

    const verText = snap.is_portable ? '智枢 试验版 v2.2.0（绿色便携）' : '智枢 试验版 v2.2.0';
    setTxt('ver-label', verText);
    setTxt('sidebar-ver-label', verText);

    const oauthList = byId('oauth-client-list');
    if (oauthList) {
      oauthList.replaceChildren();
      for (const client of snap.oauth_clients) {
        const li = mk('li', 'row-between');
        const revBtn = mkBtn('micro-btn', '吊销');
        evOn(revBtn, 'click', () => {
          void ipc.revokeOAuthClient(client.client_id).then(refreshState).catch(fail);
        });
        li.append(mk('span', 'small', `${client.name} (${client.read_only ? '只让 AI 看' : '允许 AI 改文件'})`), revBtn);
        oauthList.append(li);
      }
    }

    if (snap.needs_reauth_notice && !reauthNoticed) {
      reauthNoticed = true;
      showToast('连接密码已刷新，请重新复制连接地址');
    }

    if (snap.kill_switched || (snap.tunnel_state.phase === 'Off' && snap.config.tunnel_kind !== 'none')) {
      cloudConnWsId = null;
      cloudConnWsName = null;
    } else if (snap.last_mcp_connected && snap.last_mcp_connected.workspace_id === snap.active_workspace_id) {
      cloudConnWsId = snap.last_mcp_connected.workspace_id;
      cloudConnWsName = snap.last_mcp_connected.workspace_name;
    } else if (snap.cloud_connected) {
      cloudConnWsId = snap.active_workspace_id;
      cloudConnWsName = snap.last_cloud_workspace_name || basenameOf(cfg.active_workspace);
    } else if (cloudConnWsId && cloudConnWsId !== snap.active_workspace_id) {
      cloudConnWsId = null;
      cloudConnWsName = null;
    }
    renderCloudConnBanner();

    renderOverviewCard();
    renderSessionsCard();
    renderAllToolboxes();
    syncCustomSkinButton();

    const wsChanged = snap.active_workspace_id !== rulesLoader.getLoadedWsId();
    rulesLoader.invalidateForWorkspace(snap.active_workspace_id);
    if (wsChanged) {
      rulesDirty = false;
      syncRulesSaveBtn();
    }
  };

  const commitSnapshot = (snap: AppStateSnapshot) => {
    stateReqSeq += 1;
    renderSnapshot(snap);
  };

  const refreshState = async () => {
    if (!isTauriRuntime()) return;
    const seq = ++stateReqSeq;
    const snap = await ipc.getAppState();
    if (seq === stateReqSeq) renderSnapshot(snap);
  };

  const refreshSessions = async () => {
    if (!isTauriRuntime()) return;
    const reqSeq = ++sessionsReqSeq;
    const reqWsId = currentSnap?.active_workspace_id ?? '';
    try {
      const [sessRes, cpRes] = await Promise.allSettled([
        ipc.getActivitySessions(20),
        ipc.listRecentCheckpoints(20),
      ]);
      if (reqSeq !== sessionsReqSeq) return;
      if (reqWsId && currentSnap?.active_workspace_id && currentSnap.active_workspace_id !== reqWsId) return;
      if (sessRes.status === 'fulfilled') currentSessions = sessRes.value;
      if (cpRes.status === 'fulfilled') {
        currentCheckpoints = cpRes.value;
        renderCheckpoints(currentCheckpoints);
      }
      renderSessionsCard();
      renderAllToolboxes();
    } catch {
      if (reqSeq === sessionsReqSeq) {
        renderSessionsCard();
        renderAllToolboxes();
      }
    }
  };

  const refreshMonitor = async (force = false) => {
    if (!isTauriRuntime()) return;
    if (force && monitorScanInFlight) return;
    const reqSeq = ++monitorReqSeq;
    const reqWsId = currentSnap?.active_workspace_id ?? '';
    if (force) monitorScanInFlight = true;
    try {
      if (force) {
        currentMonitor = { ...currentMonitor, loading: true };
        renderMonitorStatusBar();
        renderOverviewCard();
        const snap = await ipc.refreshMonitorUsage(true);
        if (reqSeq !== monitorReqSeq) return;
        if (reqWsId && currentSnap?.active_workspace_id && currentSnap.active_workspace_id !== reqWsId) return;
        renderMonitorSnapshot(snap);
      } else {
        const snap = await ipc.getMonitorSnapshot();
        if (reqSeq !== monitorReqSeq) return;
        if (reqWsId && currentSnap?.active_workspace_id && currentSnap.active_workspace_id !== reqWsId) return;
        renderMonitorSnapshot(snap);
      }
    } catch (err) {
      if (reqSeq !== monitorReqSeq) return;
      currentMonitor = { ...currentMonitor, loading: false, last_error: formatIpcError(err) };
      renderMonitorStatusBar();
      renderOverviewCard();
    } finally {
      if (force) monitorScanInFlight = false;
    }
  };

  const triggerForceScan = () => {
    if (!isTauriRuntime()) {
      showToast('浏览器预览模式无法执行本机扫描');
      return;
    }
    if (monitorScanInFlight) return;
    void refreshMonitor(true);
    const limSeq = ++limitsReqSeq;
    const reqWsId = currentSnap?.active_workspace_id ?? '';
    void ipc
      .refreshLimits(null)
      .then((limits) => {
        if (limSeq !== limitsReqSeq) return;
        if (reqWsId && currentSnap?.active_workspace_id && currentSnap.active_workspace_id !== reqWsId) return;
        currentMonitor = { ...currentMonitor, limits };
        renderLimitsCard();
        renderLimitCredsList();
        showToast('已完成全机 AI 用量与额度刷新');
      })
      .catch(failMsg('额度刷新失败'));
  };

  const refreshLogs = async () => {
    if (!rawLogBox) return;
    if (!isTauriRuntime()) {
      rawLogBox.textContent = '浏览器静态预览模式无运行日志';
      return;
    }
    try {
      const lines = await ipc.getRecentLogs();
      rawLogBox.textContent = lines.length > 0 ? lines.join('\n') : '暂无运行日志';
      rawLogBox.scrollTop = rawLogBox.scrollHeight;
    } catch (e) {
      rawLogBox.textContent = `加载日志失败：${formatIpcError(e)}`;
    }
  };

  const activeMcpUrl = () => currentSnap?.mcp_endpoint_url || currentSnap?.mcp_local_url || '';
  const writeClipboard = async (text: string): Promise<boolean> => {
    if (isTauriRuntime()) {
      try {
        if (await ipc.copyTextClipboard(text)) return true;
      } catch {}
    }
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
    return false;
  };
  const announceCopyStatus = (msg: string) => {
    const live = byId('sr-live-polite');
    if (live) live.textContent = msg;
    showToast(msg);
  };
  const copyTextWithToast = (text: string, okMsg: string, warnLocal = true, btn?: HTMLElement | null) => {
    if (!text) return announceCopyStatus('连接地址尚未就绪');
    const seq = ++copyOpSeq;
    const suffix = warnLocal && isLocalFallbackState(currentSnap) ? '（本机地址，点「开始连接」才有公网）' : '';
    void writeClipboard(text)
      .then((ok) => {
        if (seq !== copyOpSeq) return;
        if (ok) {
          if (btn) flashCopySuccess(btn);
          announceCopyStatus(`${okMsg}${suffix}`);
        } else {
          btn?.classList.remove('is-copy-ok');
          announceCopyStatus('复制失败，请检查系统剪贴板权限');
        }
      })
      .catch(() => {
        if (seq !== copyOpSeq) return;
        btn?.classList.remove('is-copy-ok');
        announceCopyStatus('复制失败，请检查系统剪贴板权限');
      });
  };

  // 设置手风琴与桌面左右分栏 + 搜索（窄屏展开集合与宽屏选中组独立维护）
  let activeSettingsGroup = 'general';
  const narrowExpandedGroups = new Set<string>(['general']);
  let preSearchNarrowSnapshot: Set<string> | null = null;
  let lastSearchWasActive = false;
  const isDesktopSettingsSplit = () => {
    const w = shell.clientWidth || (typeof window !== 'undefined' ? window.innerWidth : 0);
    return w >= 760;
  };

  const setGroupExpanded = (groupEl: Element, expanded: boolean) => {
    groupEl.classList.toggle('expanded', expanded);
    const btn = groupEl.querySelector('.settings-section-toggle');
    btn?.setAttribute('aria-expanded', String(expanded));
    const body = groupEl.querySelector('.accordion-animated-container');
    body?.classList.toggle('hidden', !expanded);
  };

  const syncSettingsSplitState = (groupId: string) => {
    activeSettingsGroup = groupId;
    document.querySelectorAll<HTMLButtonElement>('.settings-nav-item[data-settings-nav]').forEach((nav) => {
      const on = nav.dataset.settingsNav === groupId;
      nav.classList.toggle('active', on);
      nav.setAttribute('aria-current', on ? 'page' : 'false');
    });
    const isSearching = Boolean(settingsDrawer?.classList.contains('is-searching'));
    if (isSearching) return;
    const wide = isDesktopSettingsSplit();
    document.querySelectorAll<HTMLElement>('.settings-collapsible-group').forEach((group) => {
      const gid = group.dataset.settingsGroup ?? '';
      const active = gid === groupId;
      group.classList.toggle('is-nav-active', active);
      group.hidden = false;
      setGroupExpanded(group, wide ? active : narrowExpandedGroups.has(gid));
    });
    if (settingsDrawer && !settingsDrawer.hidden && groupId === 'general') {
      ensureEnginesCenter(false);
    }
  };
  syncSettingsSplitState(activeSettingsGroup);

  document.querySelectorAll<HTMLButtonElement>('.settings-nav-item[data-settings-nav]').forEach((nav) => {
    evOn(nav, 'click', () => {
      const gid = nav.dataset.settingsNav;
      if (!gid) return;
      if (settingsSearchInput && settingsSearchInput.value) {
        settingsSearchInput.value = '';
        applySettingsSearch('');
      }
      syncSettingsSplitState(gid);
      const body = byId('settings-drawer-body');
      if (body) body.scrollTop = 0;
    });
  });

  const openSettingsGroup = (groupId: string) => {
    closeMenus();
    closeMenuEditorModal();
    hubWizard?.close();
    if (settingsSearchInput && settingsSearchInput.value) {
      settingsSearchInput.value = '';
      applySettingsSearch('');
    }
    narrowExpandedGroups.add(groupId);
    openSettingsDrawer();
    syncSettingsSplitState(groupId);
    const target = document.querySelector(`.settings-collapsible-group[data-settings-group="${groupId}"]`);
    if (target instanceof HTMLElement) target.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  };

  document.querySelectorAll('.settings-collapsible-group .settings-section-toggle').forEach((btn) => {
    evOn(btn, 'click', () => {
      const isSearching = Boolean(settingsDrawer?.classList.contains('is-searching'));
      if (isDesktopSettingsSplit() && !isSearching) return;
      const group = btn.closest('.settings-collapsible-group');
      if (!(group instanceof HTMLElement)) return;
      const expanded = !group.classList.contains('expanded');
      setGroupExpanded(group, expanded);
      if (!isSearching) {
        const gid = group.dataset.settingsGroup ?? '';
        if (gid) {
          if (expanded) narrowExpandedGroups.add(gid);
          else narrowExpandedGroups.delete(gid);
        }
      }
    });
  });

  const applySettingsSearch = (rawQuery: string) => {
    const drawerBody = byId('settings-drawer-body');
    const prevScrollTop = drawerBody?.scrollTop ?? 0;
    const keepSearchFocus = document.activeElement === settingsSearchInput;

    const items = Array.from(document.querySelectorAll<HTMLElement>('[data-search-item]'));
    const searchItems: SettingsSearchItem[] = items.map((el) => ({
      groupId: el.dataset.searchItem ?? '',
      keywords: `${el.dataset.searchKeywords ?? ''} ${el.textContent ?? ''}`,
    }));
    const res = computeSettingsSearchVisibility(rawQuery, searchItems);

    if (res.hasQuery && !lastSearchWasActive) {
      preSearchNarrowSnapshot = new Set(narrowExpandedGroups);
      lastSearchWasActive = true;
    }

    if (btnClearSearch) btnClearSearch.hidden = !res.hasQuery;
    settingsDrawer?.classList.toggle('is-searching', res.hasQuery);

    items.forEach((el, idx) => {
      const hit = res.itemMatches[idx];
      el.hidden = !hit;
      el.classList.toggle('is-search-hit', res.hasQuery && hit);
    });
    document.querySelectorAll<HTMLElement>('.settings-collapsible-group').forEach((group) => {
      const gid = group.dataset.settingsGroup ?? '';
      const matched = res.matchedGroups.has(gid);
      group.hidden = !matched;
      if (res.hasQuery && matched) setGroupExpanded(group, true);
    });
    if (!res.hasQuery) {
      if (lastSearchWasActive) {
        if (preSearchNarrowSnapshot) {
          narrowExpandedGroups.clear();
          for (const gid of preSearchNarrowSnapshot) narrowExpandedGroups.add(gid);
          preSearchNarrowSnapshot = null;
        }
        lastSearchWasActive = false;
      }
      syncSettingsSplitState(activeSettingsGroup);
    }
    setHid('settings-search-empty', res.matchedGroups.size > 0);
    if (drawerBody) drawerBody.scrollTop = prevScrollTop;
    if (keepSearchFocus && settingsSearchInput && document.activeElement !== settingsSearchInput) {
      settingsSearchInput.focus({ preventScroll: true });
    }
  };

  window.addEventListener('resize', () => syncSettingsSplitState(activeSettingsGroup));

  settingsSearchInput?.addEventListener('input', () => applySettingsSearch(settingsSearchInput.value));
  evOn(btnClearSearch, 'click', () => {
    if (settingsSearchInput) settingsSearchInput.value = '';
    applySettingsSearch('');
    settingsSearchInput?.focus({ preventScroll: true });
  });

  // 标题栏与桥接条事件绑定
  onClick('btn-window-behavior', () => {
    const next = nextWindowBehavior(currentWindowBehavior);
    syncWindowBehaviorUi(next);
    const meta = getWindowBehaviorMeta(next);
    showToast(`窗口模式：${meta.label}`);
    if (isTauriRuntime()) {
      void ipc.setWindowBehavior(next).then(commitSnapshot).catch(failMsg('切换窗口模式失败'));
    }
  });

  document.querySelectorAll<HTMLButtonElement>('[data-win-behavior]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const mode = btn.dataset.winBehavior;
      if (!isWindowBehavior(mode)) return;
      syncWindowBehaviorUi(mode);
      if (isTauriRuntime()) {
        void ipc.setWindowBehavior(mode).then(commitSnapshot).catch(failMsg('切换窗口模式失败'));
      }
    });
  });

  const openDashboard = (
    tab: 'overview' | 'trends' | 'clients' | 'projects' | 'fingerprint' | 'sessions' = 'overview',
    modelHint?: string,
  ) => {
    if (!isTauriRuntime()) {
      showToast('用量统计需在桌面端运行');
      return;
    }
    void ipc.openDashboardWindow(tab, modelHint ?? null).catch(failMsg('打开用量统计失败'));
  };

  onClick('btn-clients-dashboard', () => switchPanelView('tools'));
  onClick('btn-heatmap-compare', openTrendsWithContext);
  onClick('btn-sessions-dashboard', () => {
    bridgeBarExpanded = true;
    syncBridgeBarVisibility();
    switchPanelView('sessions');
  });
  onClick('hero-delta-badge', openTrendsWithContext);
  onClick('btn-footer-dashboard', () => {
    const tabMap: Record<ActivePanelView, 'overview' | 'trends' | 'clients' | 'projects' | 'sessions'> = {
      home: 'overview',
      tools: 'clients',
      projects: 'projects',
      models: 'clients',
      trends: 'trends',
      sessions: 'sessions',
      webquota: 'overview',
      toolbox: 'overview',
    };
    openDashboard(tabMap[activePanelView]);
  });

  onClick('btn-view-cycle', () => {
    const idx = PANEL_VIEW_ORDER.indexOf(activePanelView);
    const next = PANEL_VIEW_ORDER[(idx + 1) % PANEL_VIEW_ORDER.length];
    closeMenus();
    switchPanelView(next);
  });
  btnViewMenu?.addEventListener('click', (ev) => {
    ev.stopPropagation();
    const willOpen = viewSwitcherMenu?.hidden ?? false;
    closeMenus();
    if (viewSwitcherMenu) viewSwitcherMenu.hidden = !willOpen;
    btnViewMenu.setAttribute('aria-expanded', String(willOpen));
    btnViewMenu.classList.toggle('is-open', willOpen);
  });
  onClick('btn-bridge-toggle', (ev) => {
    ev.stopPropagation();
    bridgeBarExpanded = true;
    syncBridgeBarVisibility();
    btnTunnelToggle?.focus();
  });
  document.querySelectorAll<HTMLButtonElement>('[data-panel-view]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const v = btn.dataset.panelView;
      if (!isActivePanelView(v)) return;
      closeMenus();
      switchPanelView(v);
    });
  });
  evOn(heatmapWrap, 'click', () => openDashboard('overview'));
  evOn(heatmapWrap, 'keydown', (ev) => {
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      openDashboard('overview');
    }
  });

  onClick('btn-settings-drawer', () => {
    closeMenus();
    closeMenuEditorModal();
    hubWizard?.close();
    if (settingsDrawer?.hidden) openSettingsDrawer();
    else closeSettingsDrawer();
  });
  onClick('btn-close-drawer', () => closeSettingsDrawer());
  onClick('btn-min-panel', () => {
    closeMenus();
    if (isTauriRuntime()) void ipc.minimizeMainWindow().catch(() => {});
  });
  onClick('btn-close-panel', () => {
    closeMenus();
    if (isTauriRuntime()) void ipc.hideMainWindow().catch(() => {});
  });
  onClick('pending-approvals-badge', () => {
    if (isTauriRuntime()) void ipc.focusApprovalWindow().catch(fail);
  });

  const bindMenu = (btnId: string, menu: HTMLElement | null, btn?: HTMLElement | null, checkEmpty = false) => {
    onClick(btnId, (e) => {
      e.stopPropagation();
      if (!menu || (checkEmpty && menu.childElementCount === 0)) return;
      const wasOpen = !menu.hidden;
      closeMenus();
      menu.hidden = wasOpen;
      btn?.setAttribute('aria-expanded', String(!wasOpen));
    });
  };

  bindMenu('status-latency-pill', chQuickMenu, statusPillBtn);
  bindMenu('btn-copy-menu', copyPresetMenu, btnCopyMenu);
  bindMenu('ws-select-trigger', wsSelectMenu, wsSelectTrigger, true);
  bindMenu('btn-ws-more', wsMoreMenu, btnWsMore);

  onClick('btn-copy-mcp', () =>
    copyTextWithToast(activeMcpUrl(), '已复制完整连接地址', true, byId('btn-copy-mcp')),
  );

  document.querySelectorAll<HTMLButtonElement>('.copy-preset-btn').forEach((btn) => {
    evOn(btn, 'click', () => {
      const mode = btn.dataset.copyMode;
      closeMenus();
      if (!isCopyMode(mode)) return;
      const url = activeMcpUrl();
      if (!url) return showToast('请先点击「开始连接」');
      const payload = buildUniversalCopyPayload(mode, url);
      if (!payload.text) return showToast('当前地址里没有连接密码');
      copyTextWithToast(payload.text, `已复制${payload.label}`, mode !== 'token');
    });
  });

  onClick('btn-quick-oauth', () => {
    closeMenus();
    void ipc
      .startOAuthPairing(300)
      .then((r) => {
        setTxt('oauth-pin-badge', `配对码: ${r.pin} (${r.expires_in_secs}s)`);
        setHid('oauth-pin-badge', false);
        const ep = splitMcpEndpointAndToken(activeMcpUrl()).endpoint;
        if (ep) void writeClipboard(ep).catch(() => {});
        showToast(`5 分钟配对码 ${r.pin}（已复制连接地址）`);
      })
      .catch(failMsg('开启配对失败'));
  });

  const getDismissedVer = (): string | null => {
    try {
      return localStorage.getItem(DISMISSED_VER_KEY);
    } catch {
      return null;
    }
  };
  const setDismissedVer = (ver: string): void => {
    try {
      localStorage.setItem(DISMISSED_VER_KEY, ver);
    } catch {}
  };

  const applyRemoteConfigState = (rc: RemoteConfigState) => {
    currentRemoteConfig = rc;
    const blockBanner = byId('version-block-banner');
    const blockText = byId('version-block-text');
    const blockDlBtn = buttonById('btn-ver-block-dl');
    if (blockBanner) blockBanner.hidden = !rc.force_blocked;
    if (blockText) blockText.textContent = formatVersionBlockText(rc.min_version);
    if (blockDlBtn) blockDlBtn.hidden = !isSafeHttpUrl(rc.download_url);

    const updBanner = byId('version-update-banner');
    const updText = byId('version-update-text');
    const updDlBtn = buttonById('btn-ver-upd-dl');
    const showUpd = shouldShowUpdateBanner(rc, getDismissedVer());
    if (updBanner) updBanner.hidden = !showUpd;
    if (updText && rc.latest_version) {
      updText.textContent = formatVersionUpdateText(rc.latest_version, rc.release_notes);
    }
    if (updDlBtn) updDlBtn.hidden = !isSafeHttpUrl(rc.download_url);

    if (currentSnap) {
      renderTunnelStatus(currentSnap.tunnel_state, currentSnap.kill_switched, currentSnap);
    }
    hubWizard?.onRemoteConfigUpdated();
  };

  const openRemoteDownload = () => {
    const url = currentRemoteConfig?.download_url;
    if (!isSafeHttpUrl(url)) {
      showToast('暂未配置安全的下载地址，请联系提供方获取新版');
      return;
    }
    void ipc.openExternalUrl(url).catch(fail);
  };
  onClick('btn-ver-block-dl', openRemoteDownload);
  onClick('btn-ver-upd-dl', openRemoteDownload);
  onClick('btn-ver-upd-dismiss', () => {
    const ver = currentRemoteConfig?.latest_version?.trim();
    if (ver) setDismissedVer(ver);
    setHid('version-update-banner', true);
  });

  onClick('btn-tunnel-toggle', () => {
    if (!btnTunnelToggle) return;
    const isBusy = btnTunnelToggle.dataset.busy === '1';
    if (!isBusy && currentRemoteConfig?.force_blocked) {
      showToast('当前版本过旧，已暂停开启新的云电脑连接，请先在顶部下载新版');
      return;
    }
    if (isBusy) {
      btnTunnelToggle.disabled = true;
      void ipc
        .stopTunnel()
        .then(refreshState)
        .then(() => showToast('已断开连接'))
        .catch(fail)
        .finally(() => {
          btnTunnelToggle.disabled = false;
        });
      return;
    }
    btnTunnelToggle.disabled = true;
    const checkedTunnel = document.querySelector<HTMLInputElement>('input[name="tunnel"]:checked')?.value;
    const kind = isTunnelKind(checkedTunnel) ? checkedTunnel : currentSnap?.config.tunnel_kind ?? 'cloudflare';
    // 允许用户在连接/测速阶段立刻点「停止」取消，避免按钮被长连接锁死 30 秒
    const unlockTimer = window.setTimeout(() => {
      if (btnTunnelToggle) btnTunnelToggle.disabled = false;
    }, 350);
    void ipc
      .startTunnel(kind)
      .then(async (ts) => {
        await refreshState();
        if (ts.phase === 'Online') copyTextWithToast(activeMcpUrl(), '已连上并复制连接地址', false);
      })
      .catch(failMsg('连接失败'))
      .finally(() => {
        window.clearTimeout(unlockTimer);
        btnTunnelToggle.disabled = false;
      });
  });

  const killBtn = buttonById('btn-kill-switch');
  if (killBtn) {
    unlisteners.push(
      attachHoldToConfirm(killBtn, {
        durationMs: 700,
        holdLabel: '长按以断开',
        onConfirm: () => {
          killBtn.disabled = true;
          const killed = Boolean(currentSnap?.kill_switched);
          return (killed ? ipc.releaseKillSwitch() : ipc.triggerKillSwitch())
            .then(refreshState)
            .then(() => showToast(killed ? '已恢复云电脑连接' : '已断开，AI 暂时无法操作电脑'))
            .catch(fail)
            .finally(() => {
              killBtn.disabled = false;
            });
        },
      }),
    );
  }

  onClick('btn-pick-ws', () => {
    void ipc
      .pickWorkspaceFolder()
      .then(async (r) => {
        if (await completeSwitchWithConfirm(r, null)) {
          monitorReqSeq += 1;
          sessionsReqSeq += 1;
          limitsReqSeq += 1;
          showToast('已切换给 AI 的文件夹');
          await refreshState();
        }
      })
      .catch(failMsg('选择文件夹失败'));
  });
  onClick('btn-open-ws', () => void ipc.openPathInExplorer('workspace').catch(fail));
  onClick('btn-ws-trust', () => {
    void ipc
      .setWorkspaceTrust(!(currentSnap?.workspace_trusted ?? false))
      .then((ok) => {
        showToast(ok ? '已切为「不问直接改」（高危红线仍弹窗）' : '已切为「改文件前先问我」');
        return refreshState();
      })
      .catch(fail);
  });
  evOn(btnWsFullAuto, 'click', () => {
    if (currentSnap?.active_workspace_readonly) {
      showToast('只读模式下不可开启全自动放行');
      return;
    }
    const next = !(currentSnap?.workspace_full_auto ?? false);
    void ipc
      .setWorkspaceFullAuto(next)
      .then((ok) => {
        showToast(ok ? '已开启「全自动放行」（高危红线仍弹窗）' : '已切回「先问我」');
        return refreshState();
      })
      .catch(fail);
  });
  onClick('btn-ws-readonly', () => {
    const nextRo = !(currentSnap?.active_workspace_readonly ?? false);
    void ipc
      .toggleWorkspaceReadonly(nextRo)
      .then(() => {
        showToast(nextRo ? '已设为「只让 AI 看」' : '已设为「允许 AI 改文件」');
        return refreshState();
      })
      .catch(fail);
  });

  // 引导条与卡片交互
  onClick('btn-monitor-retry', triggerForceScan);
  onClick('btn-refresh-monitor', triggerForceScan);
  onClick('btn-force-scan', triggerForceScan);

  onClick('btn-refresh-limits', () => {
    if (!isTauriRuntime()) return;
    const limSeq = ++limitsReqSeq;
    const reqWsId = currentSnap?.active_workspace_id ?? '';
    void ipc
      .refreshLimits(null)
      .then((limits) => {
        if (limSeq !== limitsReqSeq) return;
        if (reqWsId && currentSnap?.active_workspace_id && currentSnap.active_workspace_id !== reqWsId) return;
        currentMonitor = { ...currentMonitor, limits };
        renderLimitsCard();
        renderLimitCredsList();
        showToast('套餐额度已刷新');
      })
      .catch(failMsg('刷新额度失败'));
  });
  onClick('btn-config-limits', () => openSettingsGroup('monitor'));

  document.querySelectorAll<HTMLButtonElement>('.period-pill[data-period]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const p = btn.dataset.period;
      if (!isUsagePeriodKey(p)) return;
      userSelectedPeriod = true;
      currentPeriod = p;
      renderOverviewCard();
      renderClientsCard();
      renderActiveSubview();
    });
  });

  onClick('btn-toggle-currency', (ev) => {
    const target = (ev.target as HTMLElement | null)?.closest<HTMLElement>('[data-currency]');
    const next = target?.dataset.currency;
    if (next !== 'CNY' && next !== 'USD') return;
    if (next === currentCurrency) return;
    applyCurrency(next);
  });

  for (const mins of [5, 15] as const) {
    const undoBtn = buttonById(`btn-undo-${mins}m`);
    if (undoBtn) {
      unlisteners.push(
        attachHoldToConfirm(undoBtn, {
          durationMs: 700,
          holdLabel: '长按以撤回',
          onConfirm: () => executeTimedUndo(mins, true),
        }),
      );
    }
  }

  unlisteners.push(
    attachSlidingIndicator(byId('period-tabs'), '.period-pill', 'active'),
    attachSlidingIndicator(byId('btn-toggle-currency'), '.currency-seg-btn', 'active'),
    attachSlidingIndicator(byId('window-behavior-seg'), '.seg-btn', 'active'),
    attachSlidingIndicator(byId('seg-ball-size'), '.seg-btn', 'active'),
    attachSlidingIndicator(byId('settings-nav-list'), '.settings-nav-item', 'active'),
  );

  const bindGroupKeyNav = (host: HTMLElement | null, selector: string, vertical = false) => {
    host?.addEventListener('keydown', (ev) => {
      const target = ev.target instanceof HTMLButtonElement ? ev.target : null;
      if (!target) return;
      const items = Array.from(host.querySelectorAll<HTMLButtonElement>(selector)).filter((b) => !b.hidden && !b.disabled);
      const idx = items.indexOf(target);
      if (idx < 0 || items.length === 0) return;
      const prevKey = vertical ? 'ArrowUp' : 'ArrowLeft';
      const nextKey = vertical ? 'ArrowDown' : 'ArrowRight';
      const n = items.length;
      const nextIdx =
        ev.key === 'Home'
          ? 0
          : ev.key === 'End'
            ? n - 1
            : ev.key === prevKey
              ? (idx + n - 1) % n
              : ev.key === nextKey
                ? (idx + 1) % n
                : -1;
      if (nextIdx < 0) return;
      ev.preventDefault();
      items[nextIdx].focus();
      items[nextIdx].click();
    });
  };
  bindGroupKeyNav(byId('period-tabs'), '.period-pill');
  bindGroupKeyNav(byId('btn-toggle-currency'), '.currency-seg-btn');
  bindGroupKeyNav(byId('window-behavior-seg'), '.seg-btn');
  bindGroupKeyNav(byId('seg-ball-size'), '.seg-btn');
  bindGroupKeyNav(byId('orb-usage-demo'), '.orb-tier-btn');
  bindGroupKeyNav(byId('settings-nav-list'), '.settings-nav-item', true);

  // 设置项绑定
  onClick('btn-save-shortcut', () => {
    const val = inputToggleShortcut?.value.trim() || 'Ctrl+Shift+Space';
    void ipc
      .setToggleShortcut(val)
      .then((snap) => {
        commitSnapshot(snap);
        showToast(`全局呼出快捷键已设为 ${val}`);
      })
      .catch(failMsg('快捷键设置失败'));
  });

  selDefaultPeriod?.addEventListener('change', () => {
    const val = selDefaultPeriod.value;
    if (!isUsagePeriodKey(val)) return;
    currentPeriod = val;
    renderOverviewCard();
    renderClientsCard();
    if (isTauriRuntime()) void ipc.updateMonitorConfig({ default_period: val }).then(commitSnapshot).catch(fail);
  });

  selCurrency?.addEventListener('change', () => {
    const val: CurrencyCode = selCurrency.value === 'USD' ? 'USD' : 'CNY';
    applyCurrency(val);
  });

  selRefreshInterval?.addEventListener('change', () => {
    const sec = Number(selRefreshInterval.value) || 60;
    if (isTauriRuntime()) void ipc.updateMonitorConfig({ refresh_interval_sec: sec }).then(commitSnapshot).catch(fail);
  });
  selRelayPercent?.addEventListener('change', () => {
    const pct = Number(selRelayPercent.value) || 100;
    if (isTauriRuntime()) {
      void ipc
        .updateMonitorConfig({ relay_price_percent: pct })
        .then(commitSnapshot)
        .then(() => {
          showToast(`已调整费用折算比例为 ${pct}%`);
          return refreshMonitor(false);
        })
        .catch(fail);
    }
  });
  optCredScan?.addEventListener('change', () => {
    const allow = optCredScan.checked;
    if (isTauriRuntime()) {
      void ipc
        .updateMonitorConfig({ allow_third_party_cred_scan: allow })
        .then(commitSnapshot)
        .then(() => {
          showToast(allow ? '已允许扫描本机 AI 客户端额度' : '已关闭本机额度读取');
          if (allow) triggerForceScan();
          else {
            void ipc
              .refreshLimits(null)
              .then((limits) => {
                currentMonitor = { ...currentMonitor, limits };
                renderLimitsCard();
                renderLimitCredsList();
              })
              .catch(fail);
          }
        })
        .catch(fail);
    }
  });

  optEdgeDock?.addEventListener('change', () => {
    const enabled = optEdgeDock.checked;
    setHid('edge-dock-side-row', !enabled);
    const side: 'left' | 'right' = selEdgeDockSide?.value === 'left' ? 'left' : 'right';
    if (isTauriRuntime()) {
      void ipc.setEdgeDock(enabled, side).then(commitSnapshot).then(() => showToast(enabled ? '已开启侧边停靠条' : '已关闭侧边停靠条')).catch(fail);
    }
  });

  selEdgeDockSide?.addEventListener('change', () => {
    const side: 'left' | 'right' = selEdgeDockSide.value === 'left' ? 'left' : 'right';
    if (isTauriRuntime()) void ipc.setEdgeDock(optEdgeDock?.checked ?? false, side).then(commitSnapshot).catch(fail);
  });

  sliderGlassOpacity?.addEventListener('input', () => {
    previewAndSaveAppearance({ glass_opacity: Number(sliderGlassOpacity.value) });
  });
  sliderGlassBlur?.addEventListener('input', () => {
    previewAndSaveAppearance({ glass_blur: Number(sliderGlassBlur.value) });
  });
  sliderUiZoom?.addEventListener('input', () => {
    previewAndSaveAppearance({ ui_zoom: Number(sliderUiZoom.value) });
  });
  selWindowsBackdrop?.addEventListener('change', () => {
    const val: WindowsBackdrop = selWindowsBackdrop.value === 'blur' ? 'blur' : 'acrylic';
    previewAndSaveAppearance({ windows_backdrop: val });
  });
  inputAccentColor?.addEventListener('input', () => {
    previewAndSaveAppearance({ accent_color: inputAccentColor.value });
  });
  onClick('btn-reset-accent', () => {
    previewAndSaveAppearance({ accent_color: null });
  });
  sliderBgOpacity?.addEventListener('input', () => {
    previewAndSaveAppearance({ background_opacity: Number(sliderBgOpacity.value) });
  });
  const compressBgImage = (file: File): Promise<string> =>
    new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onerror = () => reject(new Error('读取图片失败'));
      reader.onload = () => {
        if (typeof reader.result !== 'string') return reject(new Error('图片格式无效'));
        const src = reader.result;
        const img = new Image();
        img.onerror = () => reject(new Error('图片解码失败'));
        img.onload = () => {
          const maxEdge = 1280;
          const scale = Math.min(1, maxEdge / Math.max(1, img.width, img.height));
          const w = Math.max(1, Math.round(img.width * scale));
          const h = Math.max(1, Math.round(img.height * scale));
          const cv = document.createElement('canvas');
          cv.width = w;
          cv.height = h;
          const ctx = cv.getContext('2d');
          if (!ctx) return resolve(src);
          ctx.drawImage(img, 0, 0, w, h);
          const out = cv.toDataURL('image/webp', 0.82);
          resolve(out.startsWith('data:image/webp') ? out : cv.toDataURL('image/jpeg', 0.82));
        };
        img.src = src;
      };
      reader.readAsDataURL(file);
    });

  inputBgImage?.addEventListener('click', () => {
    if (inputBgImage) inputBgImage.value = '';
  });
  inputBgImage?.addEventListener('change', () => {
    const file = inputBgImage.files?.[0];
    inputBgImage.value = '';
    if (!file) return;
    if (file.size > 12 * 1024 * 1024) {
      showToast('原图请控制在 12MB 以内');
      return;
    }
    void compressBgImage(file)
      .then((dataUrl) => {
        if (dataUrl.length > 740 * 1024) {
          showToast('压缩后体积仍偏大，请换一张简洁点的图片');
          return;
        }
        if (!isTauriRuntime()) return;
        void ipc
          .setBackgroundImage(dataUrl)
          .then((snap) => {
            const rev = snap.config.appearance.background_image_rev;
            if (rev) primeBackgroundCache(rev, dataUrl);
            commitSnapshot(snap);
            showToast('已压缩并应用背景图');
          })
          .catch(failMsg('保存背景图失败'));
      })
      .catch(failMsg('处理背景图失败'));
  });
  onClick('btn-clear-bg-image', () => {
    if (inputBgImage) inputBgImage.value = '';
    clearBackgroundCache();
    if (!isTauriRuntime()) return;
    void ipc
      .setBackgroundImage(null)
      .then((snap) => {
        commitSnapshot(snap);
        showToast('已清除自定义背景图');
      })
      .catch(failMsg('清除背景图失败'));
  });

  onClick('btn-reset-modules', () => {
    persistModulePrefs(DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m })));
    showToast('已恢复默认模块排序');
  });

  // 隧道配置 & 规矩 & 日志 & 账单导出
  const saveLegacySettings = (p: Parameters<typeof ipc.saveSettings>[0], msg?: string) => {
    if (!isTauriRuntime()) return;
    void ipc
      .saveSettings(p)
      .then((s) => {
        commitSnapshot(s);
        if (msg) showToast(msg);
      })
      .catch(fail);
  };

  const needsCreds = (k: TunnelKind): boolean => {
    if (!currentSnap) return false;
    if (k === 'ngrok') return !currentSnap.has_ngrok_token;
    if (k === 'cloudflare') {
      return currentSnap.config.cf_named_tunnel && (!currentSnap.has_cf_token || !currentSnap.config.custom_tunnel_url);
    }
    return k === 'custom' && !currentSnap.config.custom_tunnel_url;
  };

  const selectTunnelKind = (kind: TunnelKind, autoReconnect = true) => {
    closeMenus();
    updateTunnelSubBoxes(kind);
    const lbl = CH_META.find((m) => m[0] === kind)?.[1] ?? kind;
    if (needsCreds(kind)) {
      void ipc
        .saveSettings({ tunnel_kind: kind })
        .then((s) => {
          commitSnapshot(s);
          openSettingsGroup('bridge');
          showToast(`请先填写 ${lbl} 凭证`);
        })
        .catch(fail);
      return;
    }
    if (autoReconnect && btnTunnelToggle?.dataset.busy === '1' && currentSnap?.active_tunnel_kind !== kind) {
      if (currentRemoteConfig?.force_blocked) {
        showToast('当前版本过旧，已暂停开启新的云电脑连接，请先在顶部下载新版');
        return;
      }
      btnTunnelToggle.disabled = true;
      showToast(`正在热切至 ${lbl}…`);
      void ipc
        .startTunnel(kind)
        .then(async (ts) => {
          await refreshState();
          if (ts.phase === 'Online') copyTextWithToast(activeMcpUrl(), `已切至 ${lbl} 并复制地址`, false);
        })
        .catch(failMsg('切换失败'))
        .finally(() => {
          btnTunnelToggle.disabled = false;
        });
      return;
    }
    saveLegacySettings({ tunnel_kind: kind }, `已选 ${lbl}，点「开始连接」即连`);
  };

  document.querySelectorAll<HTMLInputElement>('input[name="tunnel"]').forEach((r) => {
    evOn(r, 'change', () => {
      if (r.checked && isTunnelKind(r.value)) selectTunnelKind(r.value, false);
    });
  });

  if (chQuickMenu) {
    for (const [k, label, desc] of CH_META) {
      const m = mkBtn('ch-menu-item');
      m.dataset.ch = k;
      m.append(mk('span', undefined, label), mk('small', undefined, desc));
      evOn(m, 'click', () => selectTunnelKind(k, true));
      chQuickMenu.append(m);
    }
  }

  evOn(inputNgrokDomain, 'input', () => { domainDirty = true; });
  evOn(inputCfPublicUrl, 'input', () => { cfUrlDirty = true; });
  evOn(inputCustomUrl, 'input', () => { customUrlDirty = true; });
  evOn(inputCustomCfg, 'input', () => { customCfgDirty = true; });

  onClick('btn-save-ngrok', () => {
    const pm = selProxyMode?.value;
    const proxyMode = pm === 'direct' || pm === 'system' ? pm : 'auto';
    saveLegacySettings(
      {
        tunnel_kind: 'ngrok',
        ngrok_authtoken: inputNgrokToken?.value.trim() || null,
        ngrok_domain: inputNgrokDomain?.value.trim() ?? '',
        proxy_mode: proxyMode,
      },
      '固定域名线路已保存',
    );
    if (inputNgrokToken) inputNgrokToken.value = '';
    domainDirty = false;
  });

  chkCfNamed?.addEventListener('change', () => {
    setHid('cf-token-row', !chkCfNamed.checked);
    saveLegacySettings({ cf_named_tunnel: chkCfNamed.checked });
  });
  onClick('btn-save-cf', () => {
    const cfHost = inputCfPublicUrl?.value.trim() || '';
    const normCfUrl = cfHost ? (cfHost.startsWith('http://') || cfHost.startsWith('https://') ? cfHost : `https://${cfHost}`) : null;
    saveLegacySettings(
      {
        tunnel_kind: 'cloudflare',
        cf_named_tunnel: chkCfNamed?.checked ?? true,
        cloudflare_token: inputCfToken?.value.trim() || null,
        custom_tunnel_url: normCfUrl,
      },
      '免注册线路已保存',
    );
    if (inputCfToken) inputCfToken.value = '';
    cfUrlDirty = false;
  });
  onClick('btn-save-custom', () => {
    saveLegacySettings(
      {
        tunnel_kind: 'custom',
        custom_tunnel_url: inputCustomUrl?.value.trim() ?? '',
        custom_tunnel_config: inputCustomCfg?.value.trim() ?? '',
      },
      '自建中转已保存',
    );
    customUrlDirty = false;
    customCfgDirty = false;
  });

  const presetsGrid = byId('ignore-presets-grid');
  if (presetsGrid) {
    for (const pat of ['node_modules/', 'target/', 'dist/', '.git/', '.venv/', '*.log', '*.sqlite', 'secrets/']) {
      const lbl = mk('label', 'preset-chip');
      const cb = mk('input', 'ignore-preset-cb');
      cb.type = 'checkbox';
      cb.value = pat;
      evOn(cb, 'change', () => {
        if (rulesIgnoreInput) rulesIgnoreInput.value = toggleIgnorePresetText(rulesIgnoreInput.value, cb.value, cb.checked);
        rulesDirty = true;
        syncRulesSaveBtn();
      });
      lbl.append(cb, mk('span', undefined, pat));
      presetsGrid.append(lbl);
    }
  }
  evOn(rulesIgnoreInput, 'input', () => {
    rulesDirty = true;
    syncRulePresetCheckboxes();
    syncRulesSaveBtn();
  });
  evOn(rulesMdInput, 'input', () => {
    rulesDirty = true;
    syncRulesSaveBtn();
  });
  byId('rules-accordion')?.addEventListener('toggle', (ev) => {
    const details = ev.currentTarget;
    if (details instanceof HTMLDetailsElement && details.open && isTauriRuntime()) {
      void rulesLoader.load(!rulesDirty);
    }
  });
  onClick('btn-save-rules', () => {
    if (!btnSaveRules || btnSaveRules.disabled) return;
    btnSaveRules.disabled = true;
    void rulesLoader
      .save(rulesIgnoreInput?.value ?? '', rulesMdInput?.value ?? '')
      .then((p) => {
        if (p) showToast('已保存项目规矩');
      })
      .catch(failMsg('保存失败'))
      .finally(syncRulesSaveBtn);
  });

  document.querySelectorAll<HTMLButtonElement>('.export-btn').forEach((btn) => {
    evOn(btn, 'click', () => {
      const fmt = btn.dataset.exportFormat;
      const periodVal = selExportPeriod?.value;
      if (!isExportFormat(fmt) || !isUsagePeriodKey(periodVal)) return;
      if (!isTauriRuntime()) {
        showToast('账单导出需在桌面运行时使用');
        return;
      }
      void ipc
        .exportUsageReport(fmt, periodVal)
        .then((res) => {
          if (res.saved_path) showToast(`已导出 ${fmt.toUpperCase()} 账单至 ${basenameOf(res.saved_path)}`);
        })
        .catch(failMsg('导出失败'));
    });
  });

  onClick('btn-clear-custom-skin', () => {
    localStorage.removeItem(CUSTOM_SKIN_KEY);
    syncCustomSkinButton();
    syncActiveOrbSkinUi(currentSnap?.config.skin ?? 'prism');
    void ipc.clearBallCustomSkin().catch(failMsg('清除自定义皮肤失败'));
    showToast('已恢复内置皮肤');
  });
  onClick('btn-import-legacy', () => {
    void ipc
      .applyLegacyImport()
      .then((o) => {
        domainDirty = false;
        try {
          localStorage.setItem('lingohub.v2.legacyImported', '1');
        } catch {}
        commitSnapshot(o.snapshot);
        const p = [o.workspace_applied && '文件夹', o.tunnel_applied && '连接线路', o.secrets_imported && '连接密码'].filter(Boolean);
        const msg = p.length ? `已导入：${p.join('、')}` : '未发现需覆盖项';
        setTxt('legacy-preview', msg);
        showToast(msg);
      })
      .catch(failMsg('导入失败'));
  });
  onClick('btn-run-diag', () => {
    const wrap = byId('diag-output-wrap');
    if (wrap) wrap.hidden = false;
    if (diagOutput) {
      diagOutput.textContent = '正在检查本机代理与网络连通性…';
    }
    void ipc
      .runNetDiag()
      .then((r) => {
        lastClashRules = r.suggested_clash_rules;
        if (wrap && diagOutput) {
          wrap.hidden = false;
          const okDirect = r.tcp_443_direct_ms != null;
          const okProxy = r.tcp_443_proxy_ms != null;
          const summary = okDirect || okProxy
            ? (r.clash_fake_ip_detected ? '网络通畅（检测到代理虚拟网卡模式，如连接不稳定建议开启直连规则）' : '网络连接正常')
            : '网络连通异常，请检查本机网络或代理设置后重试';
          const detailText = [
            `系统代理：${r.system_proxy ?? '无'}`,
            `代理虚拟网卡模式：${r.clash_fake_ip_detected ? '已命中' : '未命中'}`,
            `直连延迟：${r.tcp_443_direct_ms ?? '-'}ms ｜ 代理延迟：${r.tcp_443_proxy_ms ?? '-'}ms`,
            lastClashRules,
          ]
            .filter(Boolean)
            .join('\n');
          diagOutput.replaceChildren();
          renderTechErrorBox(diagOutput, summary, detailText);
        }
        if (btnCopyClash) btnCopyClash.hidden = !lastClashRules;
      })
      .catch(fail);
  });
  onClick('btn-copy-clash', () => {
    if (lastClashRules) copyTextWithToast(lastClashRules, '已复制代理直连规则', false, byId('btn-copy-clash'));
  });

  byId('log-details')?.addEventListener('toggle', (ev) => {
    const details = ev.currentTarget;
    if (details instanceof HTMLDetailsElement && details.open) void refreshLogs();
  });
  onClick('btn-refresh-logs', () => void refreshLogs());
  onClick('btn-open-log-dir', () => void ipc.openPathInExplorer('logs').catch(fail));
  onClick('btn-copy-diag', () => {
    if (!isTauriRuntime()) return showToast('仅桌面端支持导出诊断摘要');
    void ipc
      .exportRedactedDiagnostics(diagOutput?.textContent || null)
      .then((text) => copyTextWithToast(text, '已复制脱敏诊断摘要（所有密码均已隐藏）', false, byId('btn-copy-diag')))
      .catch(failMsg('生成诊断摘要失败'));
  });
  onClick('btn-export-diag-bundle', () => void runExportDiagnosticBundle());
  onClick('btn-check-update', () => {
    if (!isTauriRuntime()) return;
    void ipc
      .checkAppUpdate()
      .then(async (res) => {
        void ipc.getRemoteConfigState().then(applyRemoteConfigState).catch(() => {});
        if (res.has_update && res.latest_version) {
          if (isSafeHttpUrl(res.release_url)) {
            if (await askConfirm(`发现新版本 ${res.latest_version}（当前 ${res.current_version}），是否打开下载页？`, '打开下载页')) {
              void ipc.openExternalUrl(res.release_url).catch(fail);
            }
          } else {
            showToast(`发现新版本 ${res.latest_version}，但暂未提供安全下载地址`);
          }
        } else {
          showToast(res.notes || `当前已是最新版 ${res.current_version}`);
        }
      })
      .catch(failMsg('检查更新失败'));
  });

  const renderCheckpoints = (items: CheckpointSummary[]) => {
    const box = byId('checkpoint-undo-list');
    if (!box) return;
    box.replaceChildren();
    if (!items.length) {
      box.append(mk('div', 'muted small', '暂无 AI 修改可还原记录'));
      return;
    }
    for (const cp of items) {
      const row = mk('div', 'checkpoint-undo-row');
      const left = mk('div', 'min-w-0');
      const title = mk('div', 'small bold', `${cp.op === 'delete' ? '删除' : '修改'} ${cp.target_name}`);
      const sub = mk('div', 'muted small', `${formatRelativeTime(cp.ts_unix_secs * 1000)}${cp.undone ? ' · 已还原' : ''}`);
      sub.title = cp.target_path;
      left.append(title, sub);
      const btn = mkBtn('micro-btn', cp.undone ? '已还原' : '还原', cp.undone);
      evOn(btn, 'click', async () => {
        if (!(await askConfirm(`确定要将「${cp.target_name}」恢复到此前的备份版本吗？`, '确认还原'))) return;
        void ipc
          .undoCheckpoint(cp.id)
          .then(() => {
            showToast(`已还原「${cp.target_name}」`);
            void loadCheckpoints();
            void refreshState();
          })
          .catch(failMsg('还原失败'));
      });
      row.append(left, btn);
      box.append(row);
    }
  };
  const loadCheckpoints = async (showError = false) => {
    if (!isTauriRuntime()) return;
    try {
      currentCheckpoints = await ipc.listRecentCheckpoints(20);
      renderCheckpoints(currentCheckpoints);
      renderSessionsCard();
    } catch (err) {
      const box = byId('checkpoint-undo-list');
      if (box) {
        box.replaceChildren(mk('div', 'muted small', `加载还原点失败：${formatIpcError(err)}`));
      }
      if (showError) failMsg('加载还原点列表失败')(err);
    }
  };
  byId('checkpoints-details')?.addEventListener('toggle', (ev) => {
    if (ev.currentTarget instanceof HTMLDetailsElement && ev.currentTarget.open) void loadCheckpoints(true);
  });
  onClick('btn-refresh-checkpoints', () => void loadCheckpoints(true));
  onClick('btn-move-to-desktop', () => {
    void ipc
      .copyPortableToDesktop()
      .then((dest) => {
        setHid('temp-dir-banner', true);
        showToast(`已复制到桌面文件夹：${dest}，下次从桌面启动即可保住配置`);
      })
      .catch(failMsg('复制到桌面失败'));
  });
  onClick('btn-401-copy-latest', () => {
    setHid('mcp-401-banner', true);
    copyTextWithToast(activeMcpUrl(), '已复制最新连接地址，去云电脑粘贴替换即可', false);
  });
  onClick('btn-401-dismiss', () => setHid('mcp-401-banner', true));

  const bindBoolCfg = (el: HTMLInputElement | null, key: 'auto_approve_readonly_cmds' | 'auto_approve_normal_writes' | 'auto_connect' | 'show_ball' | 'task_watchdog_enabled' | 'task_watchdog_sound' | 'keep_awake_on_tunnel') => {
    el?.addEventListener('change', () => saveLegacySettings({ [key]: el.checked }));
  };
  bindBoolCfg(optKeepAwake, 'keep_awake_on_tunnel');
  bindBoolCfg(optAutoRo, 'auto_approve_readonly_cmds');
  bindBoolCfg(optAutoWrite, 'auto_approve_normal_writes');
  bindBoolCfg(optAutoConnect, 'auto_connect');
  bindBoolCfg(optShowBall, 'show_ball');
  bindBoolCfg(optTaskWatchdog, 'task_watchdog_enabled');
  bindBoolCfg(optTaskWatchdogSound, 'task_watchdog_sound');
  const commitBudget = () => {
    const raw = Number(inputDailyBudget?.value ?? 0);
    const amount = Number.isFinite(raw) && raw > 0 ? Math.round(raw) : 0;
    const cur = selBudgetCurrency?.value === 'USD' ? 'USD' : 'CNY';
    saveLegacySettings({ daily_budget_amount: amount, daily_budget_currency: cur });
  };
  evOn(inputDailyBudget, 'change', commitBudget);
  evOn(selBudgetCurrency, 'change', commitBudget);

  type MenuShortcutItem = { id: string; label: string; kind: 'builtin' | 'url' | 'path' | 'snippet'; target: string };
  const MAX_MENU_SHORTCUTS = 6;
  const DEFAULT_MENU_SHORTCUTS: MenuShortcutItem[] = [
    { id: 'dash', label: '用量统计', kind: 'builtin', target: 'open_dashboard' },
    { id: 'bridge', label: '开始/停止连接', kind: 'builtin', target: 'toggle_tunnel' },
    { id: 'orb_skin', label: '换球皮肤', kind: 'builtin', target: 'open_orb_skin' },
    { id: 'watchdog', label: '完工提醒', kind: 'builtin', target: 'toggle_watchdog' },
  ];
  const CONTROL_CENTER_LIBRARY: ReadonlyArray<{ target: string; label: string; desc: string }> = [
    { target: 'toggle_tunnel', label: '开始/停止连接', desc: '一键开始或断开云电脑连接' },
    { target: 'open_hub_wizard', label: '连接向导', desc: '云电脑/手机/本机软件' },
    { target: 'open_qr_popup', label: '手机扫码', desc: '离线生成直连二维码' },
    { target: 'toggle_kill_switch', label: '一键断开', desc: '立刻断开云端连接' },
    { target: 'copy_bridge', label: '复制连接地址', desc: '一键复制给云电脑' },
    { target: 'open_dashboard', label: '用量统计', desc: '看趋势与明细' },
    { target: 'open_fingerprint_tab', label: '模型验真', desc: '检测模型接口真伪与速率' },
    { target: 'open_orb_skin', label: '换球皮肤', desc: '右键直选 7 款球与大小' },
    { target: 'toggle_watchdog', label: '完工提醒', desc: '一键静音或开启' },
    { target: 'toggle_panel', label: '打开主面板', desc: '呼出智枢主窗' },
    { target: 'open_workspace', label: '打开文件夹', desc: '打开给 AI 的文件夹' },
    { target: 'refresh_stats', label: '刷新用量', desc: '同步本地记录' },
  ];
  const CC_ICON_MAP: Readonly<Record<string, IconName>> = {
    open_dashboard: 'apps',
    open_fingerprint_tab: 'shield',
    open_orb_skin: 'sparkle',
    toggle_tunnel: 'bolt',
    open_hub_wizard: 'tunnel',
    open_qr_popup: 'qr',
    toggle_kill_switch: 'stop',
    copy_bridge: 'link',
    toggle_watchdog: 'status',
    toggle_panel: 'terminal',
    open_workspace: 'folder',
    refresh_stats: 'refresh',
  };
  const ccIconSvg = (item: Pick<MenuShortcutItem, 'kind' | 'target'>): string =>
    renderIconHtml(
      item.kind === 'url' ? 'globe' : item.kind === 'path' ? 'folder' : (CC_ICON_MAP[item.target] ?? 'info'),
      { size: 14, className: 'cc-ico' },
    );

  const menuEditorModal = byId('menu-editor-modal');
  const ccUrlDrawer = byId('cc-url-drawer');
  const btnCcToggleUrl = byId('btn-cc-toggle-url');
  let currentMenuShortcuts: MenuShortcutItem[] = [...DEFAULT_MENU_SHORTCUTS];

  const openMenuEditorModal = () => {
    closeMenus();
    renderMenuShortcutsEditor();
    if (menuEditorModal) {
      if (menuEditorModal.hidden && document.activeElement instanceof HTMLElement) {
        lastMenuEditorTriggerEl = document.activeElement;
      }
      menuEditorModal.hidden = false;
      byId('btn-close-menu-editor')?.focus();
    }
  };
  const closeMenuEditorModal = () => {
    if (menuEditorModal && !menuEditorModal.hidden) {
      menuEditorModal.hidden = true;
      if (lastMenuEditorTriggerEl?.isConnected) {
        lastMenuEditorTriggerEl.focus();
        lastMenuEditorTriggerEl = null;
      }
    } else if (menuEditorModal) {
      menuEditorModal.hidden = true;
    }
    if (ccUrlDrawer) ccUrlDrawer.hidden = true;
    btnCcToggleUrl?.classList.remove('is-open');
  };

  const saveMenuShortcuts = (next: MenuShortcutItem[]) => {
    currentMenuShortcuts = next.slice(0, MAX_MENU_SHORTCUTS);
    renderMenuShortcutsEditor(currentMenuShortcuts);
    saveLegacySettings({ ball_menu_shortcuts: currentMenuShortcuts });
  };

  function renderMenuShortcutsEditor(items?: MenuShortcutItem[]) {
    if (Array.isArray(items)) currentMenuShortcuts = items.slice(0, MAX_MENU_SHORTCUTS);
    setTxt('ball-menu-shortcuts-count', `已选 ${currentMenuShortcuts.length} 项`);
    setTxt('cc-count-pill', `${currentMenuShortcuts.length} / ${MAX_MENU_SHORTCUTS}`);

    const activeGrid = byId('cc-active-grid');
    if (activeGrid) {
      activeGrid.replaceChildren();
      if (currentMenuShortcuts.length === 0) {
        activeGrid.append(mk('div', 'cc-active-empty', '还没有快捷项，点击下方工具即可快速加入'));
      } else {
        currentMenuShortcuts.forEach((item, idx) => {
          const tile = mk('div', 'cc-active-tile');
          tile.title = item.kind === 'builtin' ? item.label : `${item.label}（${item.target}）`;
          const ico = mk('span', 'cc-tile-icon');
          ico.innerHTML = ccIconSvg(item);
          const lb = mk('span', 'cc-tile-label', item.label);
          const ctrls = mk('div', 'cc-tile-ctrls');
          if (idx > 0) {
            const left = mkBtn('cc-mini-act', '‹');
            left.title = '前移';
            evOn(left, 'click', () => {
              const copy = [...currentMenuShortcuts];
              [copy[idx - 1], copy[idx]] = [copy[idx], copy[idx - 1]];
              saveMenuShortcuts(copy);
            });
            ctrls.append(left);
          }
          if (idx < currentMenuShortcuts.length - 1) {
            const right = mkBtn('cc-mini-act', '›');
            right.title = '后移';
            evOn(right, 'click', () => {
              const copy = [...currentMenuShortcuts];
              [copy[idx + 1], copy[idx]] = [copy[idx], copy[idx + 1]];
              saveMenuShortcuts(copy);
            });
            ctrls.append(right);
          }
          const del = mkBtn('cc-mini-act is-del', '×');
          del.title = '从右键菜单移除';
          evOn(del, 'click', () => {
            saveMenuShortcuts(currentMenuShortcuts.filter((_, i) => i !== idx));
          });
          ctrls.append(del);
          tile.append(ico, lb, ctrls);
          activeGrid.append(tile);
        });
      }
    }

    const libGrid = byId('cc-library-grid');
    if (libGrid) {
      libGrid.replaceChildren();
      for (const tool of CONTROL_CENTER_LIBRARY) {
        const selectedIdx = currentMenuShortcuts.findIndex((x) => x.kind === 'builtin' && x.target === tool.target);
        const isSelected = selectedIdx >= 0;
        const card = mkBtn(`cc-lib-card${isSelected ? ' is-selected' : ''}`);
        const ico = mk('span', 'cc-tile-icon');
        ico.innerHTML = ccIconSvg({ kind: 'builtin', target: tool.target });
        const text = mk('span', 'cc-lib-text');
        text.append(mk('span', 'cc-lib-name', tool.label), mk('span', 'cc-lib-desc', tool.desc));
        const badge = mk('span', 'cc-lib-badge', isSelected ? undefined : '+');
        if (isSelected) badge.append(renderIcon('check', { size: 12 }));
        card.append(ico, text, badge);
        evOn(card, 'click', () => {
          if (isSelected) {
            saveMenuShortcuts(currentMenuShortcuts.filter((_, i) => i !== selectedIdx));
            return;
          }
          if (currentMenuShortcuts.length >= MAX_MENU_SHORTCUTS) {
            showToast(`右键菜单最多放 ${MAX_MENU_SHORTCUTS} 项，点上方 × 移除后再加`);
            return;
          }
          saveMenuShortcuts([
            ...currentMenuShortcuts,
            { id: `b_${tool.target.slice(0, 12)}_${Date.now().toString(36).slice(-3)}`, label: tool.label, kind: 'builtin', target: tool.target },
          ]);
        });
        libGrid.append(card);
      }
    }
  }

  onClick('btn-open-menu-editor', openMenuEditorModal);
  onClick('btn-close-menu-editor', closeMenuEditorModal);
  onClick('btn-reset-menu-shortcuts', () => {
    saveMenuShortcuts([...DEFAULT_MENU_SHORTCUTS]);
    showToast('已恢复默认 4 项实用快捷菜单');
  });

  const pickLocalShortcut = (mode: 'app' | 'folder') => {
    if (currentMenuShortcuts.length >= MAX_MENU_SHORTCUTS) {
      showToast(`右键菜单最多放 ${MAX_MENU_SHORTCUTS} 项，请先点 × 移除一项`);
      return;
    }
    void ipc.pickShortcutTarget(mode).then((picked) => {
      if (!picked) return;
      saveMenuShortcuts([
        ...currentMenuShortcuts,
        { id: `p_${Date.now().toString(36)}`, label: picked.label, kind: 'path', target: picked.path },
      ]);
      showToast(`已加入「${picked.label}」`);
    }).catch(fail);
  };
  onClick('btn-cc-pick-app', () => pickLocalShortcut('app'));
  onClick('btn-cc-pick-folder', () => pickLocalShortcut('folder'));

  btnCcToggleUrl?.addEventListener('click', () => {
    if (!ccUrlDrawer) return;
    const willOpen = ccUrlDrawer.hidden;
    ccUrlDrawer.hidden = !willOpen;
    btnCcToggleUrl.classList.toggle('is-open', willOpen);
    if (willOpen) (byId('input-cc-url-label') as HTMLInputElement | null)?.focus();
  });

  document.querySelectorAll<HTMLButtonElement>('.cc-preset-chip').forEach((chip) => {
    evOn(chip, 'click', () => {
      const lb = chip.dataset.urlLabel ?? '';
      const href = chip.dataset.urlHref ?? '';
      const lbIn = byId('input-cc-url-label') as HTMLInputElement | null;
      const hrefIn = byId('input-cc-url-href') as HTMLInputElement | null;
      if (lbIn) lbIn.value = lb;
      if (hrefIn) hrefIn.value = href;
    });
  });

  onClick('btn-cc-save-url', () => {
    if (currentMenuShortcuts.length >= MAX_MENU_SHORTCUTS) {
      showToast(`右键菜单最多放 ${MAX_MENU_SHORTCUTS} 项，请先点 × 移除一项`);
      return;
    }
    const lbIn = byId('input-cc-url-label') as HTMLInputElement | null;
    const hrefIn = byId('input-cc-url-href') as HTMLInputElement | null;
    const label = (lbIn?.value ?? '').trim();
    let href = (hrefIn?.value ?? '').trim();
    if (!href) return showToast('请先粘贴或点选一个网址');
    if (!/^https?:\/\//i.test(href)) href = `https://${href}`;
    const finalLabel = label || href.replace(/^https?:\/\/(www\.)?/i, '').split('/')[0].slice(0, 12);
    saveMenuShortcuts([
      ...currentMenuShortcuts,
      { id: `u_${Date.now().toString(36)}`, label: finalLabel, kind: 'url', target: href },
    ]);
    if (lbIn) lbIn.value = '';
    if (hrefIn) hrefIn.value = '';
    if (ccUrlDrawer) ccUrlDrawer.hidden = true;
    btnCcToggleUrl?.classList.remove('is-open');
    showToast(`已加入网址「${finalLabel}」`);
  });

  optAutoReconnect?.addEventListener('change', () => {
    if (isTauriRuntime()) void ipc.setAutoReconnectTunnel(optAutoReconnect.checked).then(commitSnapshot).catch(fail);
  });
  optAutostart?.addEventListener('change', () => {
    void ipc
      .setAutostart(optAutostart.checked)
      .then((en) => {
        optAutostart.checked = en;
        showToast(en ? '已开启自启' : '已关闭自启');
      })
      .catch(fail);
  });
  const syncStealth = () => {
    void ipc
      .setBallStealthOptions({
        edge_peek: optEdgePeek?.checked ?? false,
        hide_fullscreen: optHideFs?.checked ?? true,
        capture_stealth: optStealth?.checked ?? false,
        smart_avoid: currentSnap?.config.stealth.smart_avoid ?? true,
      })
      .catch(fail);
  };
  for (const el of [optEdgePeek, optHideFs, optStealth]) evOn(el, 'change', syncStealth);

  onClick('btn-start-oauth', () => {
    void ipc
      .startOAuthPairing(300)
      .then((r) => {
        setTxt('oauth-pin-badge', `配对码: ${r.pin} (${r.expires_in_secs}s)`);
        setHid('oauth-pin-badge', false);
      })
      .catch(fail);
  });
  for (const id of ['link-open-log', 'sidebar-link-open-log']) {
    onClick(id, (e) => {
      e.preventDefault();
      void ipc.openPathInExplorer('logs').catch(fail);
    });
  }
  for (const id of ['link-reset-token', 'sidebar-link-reset-token']) {
    onClick(id, async (e) => {
      e.preventDefault();
      if (await askConfirm('重置后旧连接地址立刻失效，确定继续？', '确认重置')) {
        void ipc.resetMcpToken().then((s) => {
          commitSnapshot(s);
          showToast('连接密码已重置');
        }).catch(fail);
      }
    });
  }
  for (const id of ['link-quit', 'sidebar-link-quit']) {
    onClick(id, (e) => {
      e.preventDefault();
      void ipc.quitApp();
    });
  }

  evOn(document, 'click', closeMenus);
  window.addEventListener('blur', closeMenus);
  document.querySelector('.titlebar')?.addEventListener('pointerdown', (ev) => {
    if (ev.target instanceof Element && ev.target.closest('.skin-picker-wrap')) return;
    closeMenus();
  });
  onClick('btn-open-cmdk', () => cmdPalette.open());
  onClick('cloud-conn-banner', () => switchPanelView('sessions'));
  evOn(byId('cloud-conn-banner'), 'keydown', (e: KeyboardEvent) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      switchPanelView('sessions');
    }
  });
  evOn(window, 'keydown', (e: KeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      closeMenus();
      cmdPalette.toggle();
      return;
    }
    if (e.key !== 'Escape') return;
    if (cmdPalette.isOpen()) {
      cmdPalette.close();
      return;
    }
    if (hubWizard?.isOpen()) {
      hubWizard.close();
      return;
    }
    if (menuEditorModal && !menuEditorModal.hidden) {
      closeMenuEditorModal();
      return;
    }
    closeMenus();
    closeSettingsDrawer();
  });
  window.addEventListener('storage', (e) => {
    if (e.key === CUSTOM_SKIN_KEY) syncCustomSkinButton();
  });

  // 实时事件监听（窗口隐藏时零 DOM/SVG 重绘，切回可见瞬间同步刷新）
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
      applyAndSyncAppearance(p.appearance, p.theme);
    }
    if (dirtyMonitor) {
      dirtyMonitor = false;
      renderMonitorSnapshot(currentMonitor);
    }
    if (dirtyToken) {
      dirtyToken = false;
      renderOverviewCard();
      renderHeatmap();
    }
    if (dirtyState) {
      dirtyState = false;
      quiet(refreshState());
    }
    if (dirtySessions) {
      dirtySessions = false;
      quiet(refreshSessions());
    }
    renderCloudConnBanner();
  };

  trackUnlisten(listenEvent<string>(TAURI_EVENTS.BALL_CUSTOM_SKIN, () => syncCustomSkinButton()));
  trackUnlisten(listenEvent<BallStateEvent>(TAURI_EVENTS.BALL_STATE, (ev) => {
    if (ev?.skin && !document.hidden) {
      if (currentSnap) currentSnap.config.skin = ev.skin;
      syncActiveOrbSkinUi(ev.skin);
    }
    if (
      currentSnap &&
      (currentSnap.kill_switched !== ev.kill_switched ||
        currentSnap.config.skin !== ev.skin ||
        (ev.workspace_trusted !== undefined && Boolean(currentSnap.workspace_trusted) !== ev.workspace_trusted) ||
        (ev.workspace_full_auto !== undefined && Boolean(currentSnap.workspace_full_auto) !== ev.workspace_full_auto))
    ) {
      currentSnap.kill_switched = ev.kill_switched;
      currentSnap.config.skin = ev.skin;
      if (ev.workspace_trusted !== undefined) currentSnap.workspace_trusted = ev.workspace_trusted;
      if (ev.workspace_full_auto !== undefined) currentSnap.workspace_full_auto = ev.workspace_full_auto;
      if (document.hidden) {
        dirtyState = true;
        return;
      }
      renderTunnelStatus(currentSnap.tunnel_state, ev.kill_switched, currentSnap);
      quiet(refreshState());
    }
  }));
  trackUnlisten(listenEvent<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (stats) => {
    currentTokenStats = stats;
    if (document.hidden) {
      dirtyToken = true;
      return;
    }
    renderOverviewCard();
    renderHeatmap();
  }));
  const ensureHubWizard = (): Promise<HubWizardController> => {
    if (hubWizard) return Promise.resolve(hubWizard);
    if (!hubWizardPromise) {
      hubWizardPromise = import('./hub_wizard.ts')
        .then(({ initHubWizard }) => {
          const ctrl = initHubWizard({
            showToast,
            onRefreshMainState: refreshState,
            onSnapshot: (snap) => {
              currentHubSnap = snap;
              renderAllToolboxes();
            },
            getAppState: () => currentSnap,
            isCloudBlocked: () => Boolean(currentRemoteConfig?.force_blocked),
            getRemoteConfig: () => currentRemoteConfig,
            bindOpenTrigger: false,
            onOpen: () => {
              closeMenus();
              closeMenuEditorModal();
              closeSettingsDrawer();
            },
          });
          hubWizard = ctrl;
          if (pendingHub401) ctrl.onUnauthorized();
          return ctrl;
        })
        .catch((err) => {
          hubWizardPromise = null;
          throw err;
        });
    }
    return hubWizardPromise;
  };
  openHubWizard = (tab: HubTabId = 'home') => {
    void ensureHubWizard()
      .then((ctrl) => ctrl.open(tab))
      .catch(failMsg('打开连接向导失败'));
  };
  onClick('btn-open-hub-wizard', () => openHubWizard('home'));

  trackUnlisten(listenEvent<RemoteConfigState>(TAURI_EVENTS.REMOTE_CONFIG_UPDATED, (rc) => {
    applyRemoteConfigState(rc);
  }));

  trackUnlisten(listenEvent<void>(TAURI_EVENTS.MCP_UNAUTHORIZED, () => {
    setHid('mcp-401-banner', false);
    pendingHub401 = true;
    hubWizard?.onUnauthorized();
    showToast('检测到云电脑还在用旧地址重连，点上方按钮复制最新地址去替换');
  }));

  trackUnlisten(listenEvent<McpClientConnectedEvent>(TAURI_EVENTS.MCP_CLIENT_CONNECTED, (ev) => {
    if (!ev?.workspace_id) return;
    cloudConnWsId = ev.workspace_id;
    cloudConnWsName = ev.workspace_name || basenameOf(currentSnap?.config.active_workspace);
    if (currentSnap) {
      currentSnap.last_mcp_connected = ev;
      currentSnap.cloud_connected = true;
      currentSnap.last_cloud_workspace_name = cloudConnWsName;
    }
    if (!document.hidden) renderCloudConnBanner();
  }));

  trackUnlisten(listenEvent<TunnelState>(TAURI_EVENTS.TUNNEL_STATE, (st) => {
    if (currentSnap) {
      currentSnap.tunnel_state = st;
      if (!document.hidden) {
        renderTunnelStatus(st, currentSnap.kill_switched, currentSnap);
      }
    }
    hubWizard?.onTunnelState(st);
    if (document.hidden) {
      dirtyState = true;
      return;
    }
    if (tunnelRefreshTimer !== null) window.clearTimeout(tunnelRefreshTimer);
    tunnelRefreshTimer = window.setTimeout(() => {
      tunnelRefreshTimer = null;
      quiet(refreshState());
    }, 180);
  }));
  const scheduleActivityRefresh = (withSessions: boolean) => {
    if (activityRefreshTimer !== null) window.clearTimeout(activityRefreshTimer);
    activityRefreshTimer = window.setTimeout(() => {
      activityRefreshTimer = null;
      quiet(refreshState());
      if (withSessions) quiet(refreshSessions());
    }, 350);
  };
  trackUnlisten(listenEvent<ActivityEvent>(TAURI_EVENTS.ACTIVITY_EVENT, () => {
    if (document.hidden) {
      dirtyState = true;
      dirtySessions = true;
      return;
    }
    scheduleActivityRefresh(true);
  }));
  trackUnlisten(listenEvent<string>(TAURI_EVENTS.WORKSPACE_CHANGED, (wsId) => {
    monitorReqSeq += 1;
    sessionsReqSeq += 1;
    limitsReqSeq += 1;
    if (wsId && cloudConnWsId && wsId !== cloudConnWsId) {
      cloudConnWsId = null;
      cloudConnWsName = null;
      if (!document.hidden) renderCloudConnBanner();
    }
    if (document.hidden) {
      dirtyState = true;
      dirtySessions = true;
      return;
    }
    scheduleActivityRefresh(true);
    quiet(loadCheckpoints());
  }));

  trackUnlisten(listenEvent<string>(TAURI_EVENTS.OPEN_SETTINGS, (target) => {
    closeMenus();
    if (
      target === 'hub-wizard' ||
      target === 'hub-services' ||
      target === 'hub-qr' ||
      target === 'hub-wechat' ||
      target === 'hub-gemini' ||
      target === 'hub-phone'
    ) {
      closeSettingsDrawer();
      closeMenuEditorModal();
      const tab =
        target === 'hub-services' || target === 'hub-qr'
          ? 'apps'
          : target === 'hub-wechat'
            ? 'wechat'
            : target === 'hub-gemini'
              ? 'gemini'
              : target === 'hub-phone'
                ? 'phone'
                : 'home';
      hubWizard?.open(tab);
      return;
    }
    hubWizard?.close();
    if (target === 'ball-menu-editor') {
      closeSettingsDrawer();
      openMenuEditorModal();
      return;
    }
    if (target === 'pick-orb-image') {
      triggerCustomOrbImagePicker();
      return;
    }
    closeMenuEditorModal();
    openSettingsDrawer();
  }));
  trackUnlisten(listenEvent<MonitorSnapshot>(TAURI_EVENTS.MONITOR_UPDATED, (snap) => {
    if (document.hidden) {
      currentMonitor = snap;
      dirtyMonitor = true;
      return;
    }
    renderMonitorSnapshot(snap);
  }));
  trackUnlisten(listenEvent<BallPrefsPayload>(TAURI_EVENTS.BALL_PREFS_UPDATED, (p) => {
    if (p?.ball_size) {
      syncBallSizeUi(p.ball_size);
      if (currentSnap) currentSnap.config.ball_size = p.ball_size;
    }
  }));
  trackUnlisten(listenEvent<boolean>(TAURI_EVENTS.BALL_VISIBILITY, (visible) => {
    const show = Boolean(visible);
    setChk(optShowBall, show);
    syncSkinBallToggle(show);
    if (currentSnap) currentSnap.config.show_ball = show;
  }));
  trackUnlisten(listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (payload) => {
    if (document.hidden) {
      pendingAppearance = payload;
      return;
    }
    applyAndSyncAppearance(payload.appearance, payload.theme);
  }));

  trackUnlisten(listenEvent<{ reason?: string }>('env-shield-tripped', (ev) => {
    showToast(`通道断流保护：${ev?.reason || '出口变动'}`);
    void webQuotaView?.refresh(true);
  }));

  const webquotaStage = byId('panel-webquota-view');
  if (webquotaStage) {
    webQuotaView = createWebQuotaView(webquotaStage, {
      showToast,
      onStatusChange: (next) => {
        currentWebQuota = next;
        renderHomeWebQuotaCard();
      },
      onEnvShieldChange: (next) => {
        currentEnvShield = next;
        renderAllToolboxes();
      },
      onOpenNetDiag: () => openSettingsGroup('bridge'),
      onOpenGeminiWizard: () => hubWizard?.open('gemini'),
    });
  }

  // 初始渲染（支持无 Tauri 静态预览零报错）
  applyHomeModulesLayout(currentModulePrefs);
  renderModulePrefsList();
  renderMonitorSnapshot(currentMonitor);
  renderHomeWebQuotaCard();
  renderSessionsCard();
  renderAllToolboxes();
  syncWindowBehaviorUi(currentWindowBehavior);

  if (isTauriRuntime()) {
    void Promise.allSettled([
      refreshState(),
      refreshMonitor(false),
      refreshHomeWebQuota(),
      refreshHubSnapSilent(),
      refreshSessions(),
      loadCheckpoints(),
      ipc.getTokenStats().then((stats) => {
        currentTokenStats = stats;
        renderOverviewCard();
        renderHeatmap();
      }),
      ipc.getAutostart().then((en) => {
        if (optAutostart) optAutostart.checked = en;
      }),
      ipc.getRemoteConfigState().then(applyRemoteConfigState),
    ]);

    let lastRenderedDayKey = localTodayKey();
    let lastVisibleRefreshMs = Date.now();
    dayRolloverTimer = window.setInterval(() => {
      if (document.hidden) return;
      const nowKey = localTodayKey();
      if (nowKey !== lastRenderedDayKey) {
        lastRenderedDayKey = nowKey;
        quiet(refreshMonitor(false));
      }
    }, 60_000);
    document.addEventListener('visibilitychange', () => {
      syncWebQuotaPolling();
      if (document.visibilityState !== 'visible') {
        if (reconnectTimer !== null) window.clearInterval(reconnectTimer);
        reconnectTimer = null;
        return;
      }
      if (activePanelView === 'webquota') {
        void webQuotaView?.refresh(true);
      }
      if (currentSnap?.tunnel_state.phase === 'DegradedReconnecting') {
        renderTunnelStatus(currentSnap.tunnel_state, currentSnap.kill_switched, currentSnap);
      }
      const hadDirtyState = dirtyState;
      flushDeferredPanelUpdates();
      const nowMs = Date.now();
      const nowKey = localTodayKey();
      if (nowKey !== lastRenderedDayKey || nowMs - lastVisibleRefreshMs >= 45_000) {
        lastRenderedDayKey = nowKey;
        lastVisibleRefreshMs = nowMs;
        quiet(refreshMonitor(false));
        quiet(refreshHubSnapSilent());
        if (!hadDirtyState) quiet(refreshState());
      }
    });
  }

  window.addEventListener('error', (ev) => {
    console.error('[LingoHub panel error]', ev.message);
  });
  window.addEventListener('unhandledrejection', (ev) => {
    console.error('[LingoHub panel rejection]', ev.reason);
  });
}

if (typeof document !== 'undefined') {
  const start = () => {
    initPanelUi();
    installBrandGuard({ brandSelector: '.brand-mark', expectedTokens: ['智枢'] });
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
}
