/* Lucian UX/UI Prompt #008,#013,#039,#046,#047,#435,#471,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import type { AnalyticsMod } from './subview_router.ts';
import type {
  ModelsViewState,
  ProjectsViewState,
  ToolsViewState,
  TrendsViewState,
} from './analytics_views.ts';
import type { HubTabId } from './hub_wizard.ts';
import type {
  ActivitySessionGroup,
  AppearanceConfig,
  AppStateSnapshot,
  CheckpointSummary,
  CurrencyCode,
  DashboardTab,
  EnvShieldSnapshotDto,
  ExportFormat,
  HomeModulePref,
  HubSnapshot,
  MonitorSnapshot,
  RemoteConfigState,
  TokenStatsSnapshot,
  TunnelKind,
  TunnelState,
  UsagePeriodKey,
  WebQuotaStatus,
  WindowBehavior,
} from '../shared/ipc.ts';
import {
  askConfirm,
  createEmptyMonitorSnapshot,
  DEFAULT_APPEARANCE_CONFIG,
  DEFAULT_HOME_MODULE_PREFS,
  formatIpcError,
  ipc,
} from '../shared/ipc.ts';
import { byId, domBtn, domEl as mk, evOn, setAttr } from '../shared/format.ts';
import type { ThemePreset } from '../shared/themes.ts';
import type { McpCopyMode } from './logic.ts';

export const CUSTOM_SKIN_KEY = 'axon.v2.customSkinDataUrl';
export const DISMISSED_VER_KEY = 'axon.v2.dismissedVer';

export const TOOL_LABELS: Readonly<Record<string, string>> = {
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

export const CH_META: ReadonlyArray<readonly [TunnelKind, string, string]> = [
  ['ngrok', '固定域名', '固定域名 · 连接密码'],
  ['cloudflare', '免注册线路', '10 秒就通'],
  ['tailscale', 'Tailscale', '本机稳定直连'],
  ['custom', '自建', '自定义中转地址'],
  ['none', '本机', '仅本机使用'],
];

export type ActivePanelView =
  | 'home'
  | 'tools'
  | 'projects'
  | 'models'
  | 'trends'
  | 'sessions'
  | 'webquota'
  | 'multi-instance'
  | 'toolbox';

export const PANEL_VIEW_ORDER: readonly ActivePanelView[] = [
  'home',
  'tools',
  'projects',
  'models',
  'trends',
  'sessions',
  'webquota',
  'multi-instance',
  'toolbox',
];

export const PANEL_VIEW_LABELS: Readonly<Record<ActivePanelView, string>> = {
  home: '主页',
  tools: '软件',
  projects: '项目',
  models: '模型',
  trends: '趋势',
  sessions: '记录',
  webquota: '网页额度',
  'multi-instance': '多开管理',
  toolbox: '工具箱',
};

export function isActivePanelView(value: string | undefined): value is ActivePanelView {
  return Boolean(value && value in PANEL_VIEW_LABELS);
}

export function isTunnelKind(value: string | undefined): value is TunnelKind {
  return value === 'ngrok' || value === 'cloudflare' || value === 'tailscale' || value === 'custom' || value === 'none';
}

export function isUsagePeriodKey(value: string | undefined): value is UsagePeriodKey {
  return value === 'today' || value === 'week' || value === 'last7d' || value === 'month' || value === 'last30d' || value === 'all';
}

export function isWindowBehavior(value: string | undefined): value is WindowBehavior {
  return value === 'topmost' || value === 'normal' || value === 'desktop';
}

export function isExportFormat(value: string | undefined): value is ExportFormat {
  return value === 'csv' || value === 'json' || value === 'html';
}

export function isCopyMode(value: string | undefined): value is McpCopyMode {
  return value === 'url' || value === 'json' || value === 'cherry' || value === 'header' || value === 'endpoint' || value === 'token';
}

export function mkBtn(className: string, text?: string, disabled = false): HTMLButtonElement {
  return domBtn(className, text, undefined, disabled);
}

export function inputById(id: string): HTMLInputElement | null {
  const el = byId(id);
  return el instanceof HTMLInputElement ? el : null;
}

export function selectById(id: string): HTMLSelectElement | null {
  const el = byId(id);
  return el instanceof HTMLSelectElement ? el : null;
}

export function textareaById(id: string): HTMLTextAreaElement | null {
  const el = byId(id);
  return el instanceof HTMLTextAreaElement ? el : null;
}

export function buttonById(id: string): HTMLButtonElement | null {
  const el = byId(id);
  return el instanceof HTMLButtonElement ? el : null;
}

export function setTxt(id: string, value: string): void {
  const el = byId(id);
  if (el && el.textContent !== value) el.textContent = value;
}

export function setHid(id: string, hidden: boolean): void {
  const el = byId(id);
  if (el) el.hidden = hidden;
}

export function setChk(el: HTMLInputElement | null, checked: boolean): void {
  if (el) el.checked = checked;
}

export function onClick(id: string, fn: (ev: MouseEvent) => void): void {
  evOn(byId(id), 'click', fn);
}

export function renderTechErrorBox(host: HTMLElement, mainText: string, detailText: string | null): void {
  host.replaceChildren(mk('span', undefined, mainText));
  if (detailText) {
    const det = mk('details', 'tech-details');
    det.append(mk('summary', undefined, '技术详情'), mk('pre', undefined, detailText));
    host.append(det);
  }
}

export function mkBusyBtn(label: string, primary: boolean, onPress: () => unknown, row?: HTMLElement): HTMLButtonElement {
  const b = mkBtn(primary ? 'mini-link err-act-primary' : 'mini-link', label);
  evOn(b, 'click', async () => {
    if (row?.getAttribute('aria-busy') === 'true') return;
    setAttr(row, 'aria-busy', 'true');
    const btns = row ? Array.from(row.querySelectorAll('button')) : [b];
    btns.forEach((btn) => { btn.disabled = true; });
    try {
      await onPress();
    } finally {
      row?.removeAttribute('aria-busy');
      btns.forEach((btn) => { btn.disabled = false; });
    }
  });
  return b;
}

export function loadLazy<T>(
  get: () => Promise<T | null> | null,
  set: (p: Promise<T | null> | null) => void,
  load: () => Promise<T>,
  errLabel: string,
  failMsgFn: (prefix: string) => (err: unknown) => void,
): Promise<T | null> {
  return (
    get() ??
    (() => {
      const p = load().catch((err) => {
        set(null);
        failMsgFn(errLabel)(err);
        return null;
      });
      set(p);
      return p;
    })()
  );
}

export interface PanelState {
  rc: RemoteConfigState | null;
  sess: ActivitySessionGroup[];
  cps: CheckpointSummary[];
  wsId: string | null;
  wsName: string | null;
  tok: TokenStatsSnapshot | null;
  tokAtMs: number;
  livePulseRate: number;
  livePulseAtMs: number;
  app: AppearanceConfig;
  mods: HomeModulePref[];
  wb: WindowBehavior;
  tv: TrendsViewState;
  tl: ToolsViewState;
  pj: ProjectsViewState;
  md: ModelsViewState;
  uPer: boolean;
  wq: WebQuotaStatus | null;
  es: EnvShieldSnapshotDto | null;
  hub: HubSnapshot | null;
  mSeq: number;
  sSeq: number;
  lSeq: number;
  dDirty: boolean;
}

export interface PanelCtx {
  shell: HTMLElement;
  modulesFlow: HTMLElement;
  heroTokens: HTMLElement;
  s: PanelState;
  unlisteners: Array<() => void>;
}

export function createInitialPanelState(): PanelState {
  return {
    rc: null,
    sess: [],
    cps: [],
    wsId: null,
    wsName: null,
    tok: null,
    tokAtMs: 0,
    livePulseRate: 0,
    livePulseAtMs: 0,
    app: { ...DEFAULT_APPEARANCE_CONFIG },
    mods: DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m })),
    wb: 'normal',
    tv: { days: 14, metric: 'tokens', chartMode: 'area' },
    tl: { sortBy: 'tokens', expandedToolId: null, collapsedToolIds: new Set() },
    pj: { sortBy: 'tokens', expandedProjectKey: null, collapsedProjectKeys: new Set() },
    md: { sortBy: 'tokens' },
    uPer: false,
    wq: null,
    es: null,
    hub: null,
    mSeq: 0,
    sSeq: 0,
    lSeq: 0,
    dDirty: false,
  };
}

// ── Domain State Stores (zero `export let`) ──

const appData: { snap: AppStateSnapshot | null } = { snap: null };
export const appStore = {
  get: (): AppStateSnapshot | null => appData.snap,
  set: (v: AppStateSnapshot | null): void => { appData.snap = v; },
};

const quotaData: { snap: MonitorSnapshot; period: UsagePeriodKey; currency: CurrencyCode } = {
  snap: createEmptyMonitorSnapshot('CNY'),
  period: 'today',
  currency: 'CNY',
};
export const quotaStore = {
  getSnap: (): MonitorSnapshot => quotaData.snap,
  setSnap: (v: MonitorSnapshot): void => { quotaData.snap = v; },
  getPeriod: (): UsagePeriodKey => quotaData.period,
  setPeriod: (v: UsagePeriodKey): void => { quotaData.period = v; },
  getCurrency: (): CurrencyCode => quotaData.currency,
  setCurrency: (v: CurrencyCode): void => { quotaData.currency = v; },
};

const uiData: { view: ActivePanelView } = { view: 'home' };
export const uiStore = {
  getView: (): ActivePanelView => uiData.view,
  setView: (v: ActivePanelView): void => { uiData.view = v; },
};

// ── Toast Stack ──

interface ToastItem { el: HTMLElement; tm: number | null; t0: number; left: number; gone: boolean; }
const toastQueue: ToastItem[] = [];
const toastState: { open: boolean; paused: boolean; leaveTm: number | null } = {
  open: false,
  paused: false,
  leaveTm: null,
};

export function clearToastTimer(): void {
  if (toastState.leaveTm !== null) { window.clearTimeout(toastState.leaveTm); toastState.leaveTm = null; }
  for (const t of toastQueue) { if (t.tm !== null) window.clearTimeout(t.tm); t.gone = true; t.el.remove(); }
  toastQueue.length = 0; toastState.open = false; toastState.paused = false;
  const host = byId('toast-bar');
  if (host) { host.hidden = true; host.classList.remove('is-paused'); }
}

export function classifyToastTone(msg: string): 'ok' | 'warn' | 'err' | 'info' {
  if (/失败|错误|不可|无法|拒绝|未通过|过期|异常|超时/.test(msg)) return 'err';
  if (/只读|注意|未找到|暂未|至少|请先|没有可|暂不|暂无/.test(msg)) return 'warn';
  if (/已(开启|切|复|完|添|移|撤|还|收|保|清|刷|设|断|恢|显|隐|更|授|连|启)/.test(msg)) return 'ok';
  return 'info';
}

const TOAST_ICONS: Readonly<Record<'ok' | 'warn' | 'err' | 'info', string>> = {
  ok: 'm6 12.5 4 4 8-9', warn: 'M12 8v5M12 16.5h.01', err: 'M8 8l8 8M16 8l-8 8', info: 'M12 11v5.5M12 7.5h.01',
};
function mkToastSvg(d: string, cls?: string): SVGSVGElement {
  const ns = 'http://www.w3.org/2000/svg', s = document.createElementNS(ns, 'svg'), p = document.createElementNS(ns, 'path');
  s.setAttribute('viewBox', '0 0 24 24'); s.setAttribute('aria-hidden', 'true');
  if (cls) s.setAttribute('class', cls);
  p.setAttribute('d', d); s.appendChild(p); return s;
}
function layoutToasts(host: HTMLElement): void {
  const live = toastQueue.filter((t) => !t.gone), n = live.length;
  live.forEach((t, k) => {
    const i = n - 1 - k, h = t.el.offsetHeight || 40;
    t.el.style.setProperty('--ty', `${toastState.open ? -i * (h + 8) : -i * 9}px`);
    t.el.style.setProperty('--ts', (toastState.open ? 1 : 1 - i * 0.045).toFixed(3));
    t.el.style.setProperty('--to', i < 3 ? '1' : '0');
    t.el.style.zIndex = String(20 - i);
    t.el.classList.toggle('is-back', !toastState.open && i > 0);
  });
  host.hidden = n === 0;
}
function dismissToast(t: ToastItem, host: HTMLElement): void {
  if (t.gone) return;
  t.gone = true;
  if (t.tm !== null) { window.clearTimeout(t.tm); t.tm = null; }
  t.el.style.pointerEvents = 'none';
  t.el.classList.remove('is-in');
  t.el.classList.add('is-out');
  const fin = () => { t.el.remove(); const i = toastQueue.indexOf(t); if (i >= 0) toastQueue.splice(i, 1); layoutToasts(host); };
  if (window.matchMedia?.('(prefers-reduced-motion:reduce)').matches) fin(); else window.setTimeout(fin, 180);
  layoutToasts(host);
}
function startToastTimer(t: ToastItem, host: HTMLElement): void {
  if (t.tm !== null) window.clearTimeout(t.tm);
  t.t0 = Date.now();
  if (!toastState.paused) t.tm = window.setTimeout(() => dismissToast(t, host), t.left);
}

export function toast(msg: string): void {
  const host = byId('toast-bar');
  if (!host) return;
  host.className = `toast-stack${toastState.paused ? ' is-paused' : ''}`;
  if (!host.dataset.stackBound) {
    host.dataset.stackBound = '1';
    const setOpen = (v: boolean) => {
      if (toastState.open === v) return;
      toastState.open = v; toastState.paused = v; host.classList.toggle('is-paused', v);
      for (const it of toastQueue) {
        if (it.gone) continue;
        if (v) { if (it.tm !== null) { window.clearTimeout(it.tm); it.tm = null; } it.left = Math.max(600, it.left - (Date.now() - it.t0)); }
        else startToastTimer(it, host);
      }
      layoutToasts(host);
    };
    evOn(host, 'pointerenter', () => { if (toastState.leaveTm !== null) { window.clearTimeout(toastState.leaveTm); toastState.leaveTm = null; } setOpen(true); });
    evOn(host, 'pointerleave', () => { if (toastState.leaveTm !== null) window.clearTimeout(toastState.leaveTm); toastState.leaveTm = window.setTimeout(() => { if (!host.contains(document.activeElement)) setOpen(false); }, 120); });
    evOn(host, 'focusin', () => setOpen(true));
    evOn(host, 'focusout', (e: FocusEvent) => { if (!host.contains(e.relatedTarget as Node | null)) setOpen(false); });
  }
  const tone = classifyToastTone(msg), life = tone === 'err' ? 4200 : 3000;
  const el = mk('div', 'toast has-ic is-in');
  el.dataset.tone = tone; setAttr(el, 'role', 'status');
  const ic = mk('span', `toast-ic is-${tone}`); setAttr(ic, 'aria-hidden', 'true');
  ic.append(mkToastSvg(TOAST_ICONS[tone], tone === 'ok' ? 'toast-chk' : undefined));
  const x = mkBtn('toast-x'); setAttr(x, 'aria-label', '关闭提示'); x.append(mkToastSvg('M6 6l12 12M18 6 6 18'));
  const pb = mk('span', 'toast-pb'), pbI = mk('i'); setAttr(pb, 'aria-hidden', 'true');
  pbI.style.animationDuration = `${life}ms`; pb.append(pbI);
  el.append(ic, mk('span', 'toast-tx', msg), x, pb);
  const item: ToastItem = { el, tm: null, t0: Date.now(), left: life, gone: false };
  evOn(x, 'click', (e) => { e.stopPropagation(); dismissToast(item, host); });
  evOn(el, 'click', () => dismissToast(item, host));
  toastQueue.push(item); host.append(el);
  const live = toastQueue.filter((it) => !it.gone);
  if (live.length > 3) dismissToast(live[0], host);
  startToastTimer(item, host); layoutToasts(host);
}

export function fail(err: unknown): void { toast(formatIpcError(err)); }
export function failMsg(prefix: string): (err: unknown) => void {
  return (err: unknown) => toast(`${prefix}：${formatIpcError(err)}`);
}

export function isStale(reqWsId: string): boolean {
  const activeWsId = appStore.get()?.active_workspace_id;
  return Boolean(reqWsId && activeWsId && activeWsId !== reqWsId);
}
export async function confirmUndo(ev: MouseEvent, msg: string, title: string, op: () => Promise<void>, errPrefix: string): Promise<void> {
  ev.stopPropagation();
  if (!(await askConfirm(msg, title))) return;
  void op().then(() => coreCtrl.refreshAll()).catch(failMsg(errPrefix));
}

// ── Domain Controller Registries (init-order independent, safe defaults) ──

function assignCtrl<T extends object>(target: T, patch: Partial<T>): void {
  for (const key of Object.keys(patch) as Array<keyof T>) {
    const val = patch[key];
    if (val !== undefined) target[key] = val;
  }
}

const noop = (): void => {};
const noopAsync = async (): Promise<void> => {};

export interface CoreCtrl {
  runSnap: (p: Promise<AppStateSnapshot>, msg?: string, errPrefix?: string) => void;
  commit: (snap: AppStateSnapshot) => void;
  refresh: () => Promise<void>;
  refreshAll: () => Promise<PromiseSettledResult<unknown>[]>;
}
const defaultCoreCtrl = (): CoreCtrl => ({
  runSnap: (p) => { void p.catch(noop); },
  commit: noop,
  refresh: noopAsync,
  refreshAll: async () => [],
});
export const coreCtrl: CoreCtrl = defaultCoreCtrl();
export function registerCoreCtrl(patch: Partial<CoreCtrl>): void { assignCtrl(coreCtrl, patch); }

export interface AppearanceCtrl {
  applyLook: (partial: Partial<AppearanceConfig>, themeHint?: AppStateSnapshot['theme']) => AppearanceConfig;
  applyPreset: (preset: ThemePreset) => void;
  syncSkinUi: (skinId: string) => void;
  syncSkinBtn: () => void;
  syncBallSize: (raw?: string | null) => void;
  syncBallToggle: (show: boolean) => void;
  syncWinBehav: (behavior: WindowBehavior) => void;
  pickOrbImg: () => void;
  openDreamSkin: () => void;
  disposeLook: () => void;
}
const defaultAppearanceCtrl = (): AppearanceCtrl => ({
  applyLook: (partial) => ({ ...DEFAULT_APPEARANCE_CONFIG, ...partial }),
  applyPreset: noop,
  syncSkinUi: noop,
  syncSkinBtn: noop,
  syncBallSize: noop,
  syncBallToggle: noop,
  syncWinBehav: noop,
  pickOrbImg: noop,
  openDreamSkin: noop,
  disposeLook: noop,
});
export const appearanceCtrl: AppearanceCtrl = defaultAppearanceCtrl();
export function registerAppearanceCtrl(patch: Partial<AppearanceCtrl>): void { assignCtrl(appearanceCtrl, patch); }

export interface HomeCtrl {
  applyMods: (prefs: ReadonlyArray<HomeModulePref>) => void;
  renderModPrefs: () => void;
  renderHeat: () => void;
  renderMonBar: () => void;
  syncCur: () => void;
  renderOver: () => void;
  renderLim: () => void;
  renderCli: () => void;
  renderSess: () => void;
  renderCreds: () => void;
  openCustomPlanForm: () => void;
  renderMon: (snap: MonitorSnapshot) => void;
  applyCur: (next: CurrencyCode) => void;
  refreshMon: (force?: boolean) => Promise<void>;
  refreshSess: () => Promise<void>;
  forceScan: () => void;
  loadCps: (showError?: boolean) => Promise<void>;
  disposeHome: () => void;
}
const defaultHomeCtrl = (): HomeCtrl => ({
  applyMods: noop,
  renderModPrefs: noop,
  renderHeat: noop,
  renderMonBar: noop,
  syncCur: noop,
  renderOver: noop,
  renderLim: noop,
  renderCli: noop,
  renderSess: noop,
  renderCreds: noop,
  openCustomPlanForm: noop,
  renderMon: noop,
  applyCur: noop,
  refreshMon: noopAsync,
  refreshSess: noopAsync,
  forceScan: noop,
  loadCps: noopAsync,
  disposeHome: noop,
});
export const homeCtrl: HomeCtrl = defaultHomeCtrl();
export function registerHomeCtrl(patch: Partial<HomeCtrl>): void { assignCtrl(homeCtrl, patch); }

export interface BridgeCtrl {
  renderConn: () => void;
  renderTun: (st: TunnelState, kill: boolean, snap: AppStateSnapshot | null) => void;
  stopRec: () => void;
  syncBridge: () => void;
  renderWs: (snap: AppStateSnapshot) => void;
  copyWithToast: (text: string, okMsg: string, warnLocal?: boolean, btn?: HTMLElement | null) => void;
  applyRc: (rc: RemoteConfigState) => void;
  saveCfg: (p: Parameters<typeof ipc.saveSettings>[0], msg?: string) => void;
}
const defaultBridgeCtrl = (): BridgeCtrl => ({
  renderConn: noop,
  renderTun: noop,
  stopRec: noop,
  syncBridge: noop,
  renderWs: noop,
  copyWithToast: noop,
  applyRc: noop,
  saveCfg: noop,
});
export const bridgeCtrl: BridgeCtrl = defaultBridgeCtrl();
export function registerBridgeCtrl(patch: Partial<BridgeCtrl>): void { assignCtrl(bridgeCtrl, patch); }

export interface RouterCtrl {
  withAnalytics: (fn: (m: AnalyticsMod) => void) => void;
  renderToolboxes: () => void;
  renderWqHome: () => void;
  refreshWqHome: () => Promise<void>;
  refreshHub: () => Promise<void>;
  syncWqPoll: () => void;
  refreshWq: (silent?: boolean) => void;
  openTrends: () => void;
  renderSub: () => void;
  goView: (view: ActivePanelView) => void;
  openDashboard: (tab?: DashboardTab, modelHint?: string) => void;
  openAgentRules: (instanceId?: string | null, targetId?: string | null) => void;
  openHub: (tab?: HubTabId) => void;
  closeHub: () => void;
  isHubOpen: () => boolean;
  onHubTun: (st: TunnelState) => void;
  onHubRc: () => void;
  onHub401: () => void;
  ensureEng: (forceRefresh?: boolean) => void;
  exportDiag: () => Promise<void>;
  cmdToggle: () => void;
  cmdIsOpen: () => boolean;
  cmdClose: () => void;
  disposeNav: () => void;
}
const defaultRouterCtrl = (): RouterCtrl => ({
  withAnalytics: noop,
  renderToolboxes: noop,
  renderWqHome: noop,
  refreshWqHome: noopAsync,
  refreshHub: noopAsync,
  syncWqPoll: noop,
  refreshWq: noop,
  openTrends: noop,
  renderSub: noop,
  goView: noop,
  openDashboard: noop,
  openAgentRules: noop,
  openHub: noop,
  closeHub: noop,
  isHubOpen: () => false,
  onHubTun: noop,
  onHubRc: noop,
  onHub401: noop,
  ensureEng: noop,
  exportDiag: noopAsync,
  cmdToggle: noop,
  cmdIsOpen: () => false,
  cmdClose: noop,
  disposeNav: noop,
});
export const routerCtrl: RouterCtrl = defaultRouterCtrl();
export function registerRouterCtrl(patch: Partial<RouterCtrl>): void { assignCtrl(routerCtrl, patch); }

export interface SettingsCtrl {
  closeMenus: () => void;
  openSetDrawer: () => void;
  closeSetDrawer: () => void;
  syncSetSplit: (groupId?: string) => void;
  openSetGroup: (groupId: string) => void;
  openMenuEd: () => void;
  closeMenuEd: () => void;
  renderSetSnap: (snap: AppStateSnapshot) => void;
  invRules: (wsId: string) => void;
}
const defaultSettingsCtrl = (): SettingsCtrl => ({
  closeMenus: noop,
  openSetDrawer: noop,
  closeSetDrawer: noop,
  syncSetSplit: noop,
  openSetGroup: noop,
  openMenuEd: noop,
  closeMenuEd: noop,
  renderSetSnap: noop,
  invRules: noop,
});
export const settingsCtrl: SettingsCtrl = defaultSettingsCtrl();
export function registerSettingsCtrl(patch: Partial<SettingsCtrl>): void { assignCtrl(settingsCtrl, patch); }

export function resetPanelCtrls(): void {
  assignCtrl(coreCtrl, defaultCoreCtrl());
  assignCtrl(appearanceCtrl, defaultAppearanceCtrl());
  assignCtrl(homeCtrl, defaultHomeCtrl());
  assignCtrl(bridgeCtrl, defaultBridgeCtrl());
  assignCtrl(routerCtrl, defaultRouterCtrl());
  assignCtrl(settingsCtrl, defaultSettingsCtrl());
}
