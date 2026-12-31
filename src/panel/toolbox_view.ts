/* Lucian UX/UI Prompt #008,#013,#039,#046,#047,#435,#471,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import {
  formatLocalGatewaysBadge,
  getLocalGatewaysCardDesc,
  getToolboxCmdkPlaceholder,
  HAS_FEAT_MULTI_INSTANCE,
  HAS_FEAT_RULES,
} from '../shared/channel.ts';
import { renderIcon, type IconName } from '../shared/icons.ts';
import {
  extractDriftAlert,
  type AppStateSnapshot,
  type EnvShieldSnapshotDto,
  type HubSnapshot,
  type WebQuotaStatus,
} from '../shared/ipc.ts';

export type ToolboxCardId =
  | 'dreamskin'
  | 'agy-lab'
  | 'local-gateways'
  | 'webquota'
  | 'env-shield'
  | 'hub-wizard'
  | 'fingerprint'
  | 'watchdog'
  | 'undo-sessions'
  | 'orb-rules'
  | 'agent-rules'
  | 'multi-instance';
export type ToolboxTone = 'ok' | 'warn' | 'info' | 'idle';
export type ToolboxHealthTarget = 'approvals' | 'hub-wizard' | 'webquota' | 'env-shield' | null;
type ToolboxTint = 'emerald' | 'teal' | 'sky' | 'indigo' | 'amber' | 'violet';

export interface ToolboxItemState {
  id: ToolboxCardId;
  icon: IconName;
  title: string;
  shortTitle: string;
  desc: string;
  status: string;
  tone: ToolboxTone;
  tint: ToolboxTint;
}

export interface ToolboxHealthSummary {
  tone: 'ok' | 'warn' | 'idle';
  label: string;
  title: string;
  target: ToolboxHealthTarget;
  issueCount: number;
}

export interface ToolboxStateInput {
  appSnap: AppStateSnapshot | null;
  hubSnap?: HubSnapshot | null;
  webQuota: WebQuotaStatus | null;
  envShield: EnvShieldSnapshotDto | null;
  sessionGroupsCount: number;
  undoableCount: number;
  appearanceLabel: string;
  instancesRunningCount?: number;
  instancesTotalCount?: number;
  featAgentRules?: boolean;
  featMultiInstance?: boolean;
}

export interface ToolboxActions {
  onOpenDreamSkin?: () => void;
  onOpenAgyLab?: () => void;
  onOpenLocalGateways: () => void;
  onOpenWebQuota: () => void;
  onOpenEnvShield: () => void;
  onOpenHubWizard: () => void;
  onOpenFingerprint: () => void;
  onToggleWatchdog: () => void;
  onOpenSessions: () => void;
  onOpenOrbRules: () => void;
  onOpenAgentRules?: () => void;
  onOpenMultiInstance?: () => void;
  onOpenToolboxView?: () => void;
  onOpenApprovals?: () => void;
  onOpenCmdK?: () => void;
}

export interface CommandPaletteItem {
  id: string;
  icon: IconName;
  title: string;
  desc: string;
  keywords: string;
  badge?: string;
  run: () => void;
}

export interface CommandPaletteController {
  open: () => void;
  close: () => void;
  toggle: () => void;
  isOpen: () => boolean;
}

const mk = <K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, txt?: string) => {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (txt !== undefined) el.textContent = txt;
  return el;
};

const mkBtn = (cls: string, txt?: string) => {
  const b = mk('button', cls, txt);
  b.type = 'button';
  return b;
};

const isMac = () => typeof navigator !== 'undefined' && /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || '');
function fillKeycaps(btn: HTMLButtonElement): void {
  const mac = isMac();
  btn.title = mac ? '快捷指令面板 (⌘K)' : '快捷指令面板 (Ctrl+K)';
  btn.setAttribute('aria-keyshortcuts', mac ? 'Meta+K' : 'Control+K');
  const k1 = mk('kbd', mac ? 'tb-keycap' : 'tb-keycap is-wide'), k2 = mk('kbd', 'tb-keycap');
  k1.append(mk('span', 'tb-keytop', mac ? '⌘' : 'Ctrl')); k2.append(mk('span', 'tb-keytop', 'K'));
  btn.replaceChildren(k1, k2);
}
export function mkCmdkKeycapBtn(onClick: () => void): HTMLButtonElement {
  const btn = mkBtn('tb-cmdk-btn'); fillKeycaps(btn);
  btn.addEventListener('click', () => { pulseCmdkKeycaps(btn); onClick(); });
  return btn;
}
export function syncCmdkKeycapButton(btn: HTMLElement | null): void {
  if (btn && btn.tagName === 'BUTTON') fillKeycaps(btn as HTMLButtonElement);
}
export function pulseCmdkKeycaps(target?: HTMLElement | null): void {
  const btn = target ?? (typeof document !== 'undefined' ? document.getElementById('btn-open-cmdk') : null);
  if (!btn || typeof window === 'undefined') return;
  const caps = Array.from(btn.querySelectorAll<HTMLElement>('.tb-keycap'));
  btn.classList.add('is-hit'); caps.forEach((c) => c.classList.add('is-down'));
  window.setTimeout(() => caps.forEach((c) => c.classList.remove('is-down')), 150);
  window.setTimeout(() => btn.classList.remove('is-hit'), 360);
}

const CARDS: ReadonlyArray<readonly [ToolboxCardId, IconName, string, string, string, ToolboxTint]> = [
  ['dreamskin', 'sparkle', '梦境换肤 Prism', '梦境换肤', '多软件动态壁纸、液态玻璃与护眼换肤工作台', 'violet'],
  ['agy-lab', 'apps', 'AGY Lab 接入', 'AGY Lab', '一键接入网页额度到 AGY Lab 并核对客户端版本', 'emerald'],
  ['local-gateways', 'apps', '本地网关', '本地网关', getLocalGatewaysCardDesc(), 'sky'],
  ['webquota', 'gemini', '网页额度中继', '网页额度', '将浏览器 Gemini 网页额度转为本地 API 供 IDE 调用', 'emerald'],
  ['env-shield', 'shield', '环境隔离与沙盒', '环境隔离', '为各 AI 账号分配独立网络出口与隔离浏览器环境', 'teal'],
  ['hub-wizard', 'tunnel', '远程连接', '远程连接', '通过微信、手机或云端环境安全接入本机', 'sky'],
  ['fingerprint', 'status', '模型校验与测速', '模型校验', '检测中转接口模型一致性与实测生成速度', 'indigo'],
  ['watchdog', 'bolt', '任务完成提醒', '完成提醒', '长任务结束后自动推送桌面通知与提示音', 'emerald'],
  ['undo-sessions', 'refresh', '变更历史与撤回', '变更撤回', '按步骤对比文件改动，随时一键恢复至修改前', 'amber'],
  ['orb-rules', 'sparkle', '外观与访问规则', '外观与规则', '自定义界面主题、悬浮球样式与敏感路径保护规则', 'violet'],
  ['agent-rules', 'terminal', '规则与提示词中心', '规则中心', '统一编辑多 Agent 全局与工作区规则、预设库与快照回滚', 'sky'],
  ['multi-instance', 'apps', '客户端多开管理器', '多开管理', '为 16 款 AI IDE 与 CLI 创建隔离账号实例与桌面快启', 'teal'],
];

export function buildToolboxItems(i: ToolboxStateInput): ToolboxItemState[] {
  const gw = (i.hubSnap?.services ?? []).filter((s) => s.profile.kind !== 'builtin_mcp' && s.local_online);
  const gwSt: [string, ToolboxTone] = formatLocalGatewaysBadge(gw);
  const ds = i.hubSnap?.services.find((s) => s.profile.id === 'dreamskin-prism');
  const dsSt: [string, ToolboxTone] = ds?.local_online
    ? ['运行中 · 17420', 'ok']
    : ds?.detected_path
      ? ['一键打开', 'info']
      : ['按需启动', 'idle'];

  const wq = i.webQuota;
  const wqAcc = wq ? wq.accounts.filter((a) => a.health !== 'disabled').length : 0;
  const wqSt: [string, ToolboxTone] = !wq
    ? ['未启用', 'idle']
    : wq.stage === 'running' || wq.stage === 'reusing_external'
      ? [wqAcc > 0 ? `运行中 · ${wqAcc} 账号` : '运行中 · 中继', 'ok']
      : wq.stage === 'error' || wq.stage === 'backoff' || wq.last_error || (wq.enabled && !wq.proxy_ok)
        ? ['需排查', 'warn']
        : wq.stage === 'downloading' || wq.stage === 'starting'
          ? ['启动中', 'info']
          : ['未启用', 'idle'];

  const es = i.envShield;
  const esWarn = Boolean(
    es &&
      (es.tripped_reason ||
        es.slots.some((s) => extractDriftAlert(s.active_alert) !== null) ||
        es.host_checks?.some((x) => !x.passed) ||
        es.phone_checks?.some((x) => !x.passed)),
  );
  const esSt: [string, ToolboxTone] = esWarn
    ? ['需留意', 'warn']
    : es?.enabled && es.protected_channels > 0
      ? ['保护中', 'ok']
      : ['按需开启', 'idle'];

  const ph = i.appSnap?.tunnel_state?.phase;
  const hubSt: [string, ToolboxTone] = i.appSnap?.kill_switched
    ? ['已断开', 'warn']
    : ph === 'Online'
      ? ['已在线', 'ok']
      : ph === 'Starting' || ph === 'Probing' || ph === 'DegradedReconnecting'
        ? ['连接中', 'warn']
        : ph === 'Error'
          ? ['需检查', 'warn']
          : ['待配对', 'idle'];

  const agySt: [string, ToolboxTone] =
    wq && (wq.stage === 'running' || wq.stage === 'reusing_external')
      ? ['可一键接入', 'ok']
      : ['一键接入', 'info'];

  const rulesEnabled = i.featAgentRules ?? i.appSnap?.feat_agent_rules ?? HAS_FEAT_RULES;
  const multiEnabled = i.featMultiInstance ?? i.appSnap?.feat_multi_instance ?? HAS_FEAT_MULTI_INSTANCE;
  const rulesSt: [string, ToolboxTone] = rulesEnabled ? ['宽窗编辑', 'info'] : ['Full 开箱版', 'idle'];
  const runningInst = i.instancesRunningCount ?? 0;
  const totalInst = i.instancesTotalCount ?? 0;
  const multiSt: [string, ToolboxTone] = !multiEnabled
    ? ['Full 开箱版', 'idle']
    : runningInst > 0
      ? [`运行中 · ${runningInst} 实例`, 'ok']
      : totalInst > 0
        ? [`已建 ${totalInst} 实例`, 'info']
        : ['16 款适配', 'idle'];

  const pairs: Record<ToolboxCardId, readonly [string, ToolboxTone]> = {
    dreamskin: dsSt,
    'agy-lab': agySt,
    'local-gateways': gwSt,
    webquota: wqSt,
    'env-shield': esSt,
    'hub-wizard': hubSt,
    fingerprint: ['校验 · 测速', 'info'],
    watchdog: (i.appSnap?.config?.task_watchdog_enabled ?? true) ? ['已开启', 'ok'] : ['已关闭', 'idle'],
    'undo-sessions':
      i.sessionGroupsCount > 0
        ? [`${i.sessionGroupsCount} 组可回看`, 'ok']
        : i.undoableCount > 0
          ? [`${i.undoableCount} 处可还原`, 'ok']
          : ['待机', 'idle'],
    'orb-rules': [i.appearanceLabel || '默认皮肤', 'info'],
    'agent-rules': rulesSt,
    'multi-instance': multiSt,
  };
  return CARDS.map(([id, icon, title, shortTitle, desc, tint]) => ({
    id, icon, title, shortTitle, desc, tint, status: pairs[id][0], tone: pairs[id][1],
  }));
}

export function buildToolboxHealth(
  i: ToolboxStateInput,
  items: ReadonlyArray<ToolboxItemState>,
): ToolboxHealthSummary {
  const issues: Array<readonly [Exclude<ToolboxHealthTarget, null>, string]> = [];
  const p = i.appSnap?.pending_approvals_count ?? 0;
  if (p > 0) issues.push(['approvals', `${p} 项待确认`]);
  const ph = i.appSnap?.tunnel_state?.phase;
  if (i.appSnap?.kill_switched || ph === 'Error' || ph === 'DegradedReconnecting') {
    issues.push(['hub-wizard', i.appSnap?.kill_switched ? '远程连接已断开' : '远程隧道异常']);
  }
  if (items.some((x) => x.id === 'webquota' && x.tone === 'warn')) issues.push(['webquota', '网页额度需排查']);
  if (items.some((x) => x.id === 'env-shield' && x.tone === 'warn')) issues.push(['env-shield', '环境隔离需留意']);
  if (issues.length > 0) {
    return {
      tone: 'warn',
      label: `${issues.length} 项需处理 · 点击排查`,
      title: issues.map((x) => x[1]).join('；'),
      target: issues[0][0],
      issueCount: issues.length,
    };
  }
  const ok = items.filter((x) => x.tone === 'ok').length;
  return {
    tone: ok > 0 ? 'ok' : 'idle',
    label: ok > 0 ? `${ok} 项在线 · 状态良好` : `${items.length} 项能力 · 状态良好`,
    title: '状态良好',
    target: null,
    issueCount: 0,
  };
}

export const fireToolboxCard = (id: ToolboxCardId, a: ToolboxActions): void =>
  (id === 'dreamskin'
    ? (a.onOpenDreamSkin ?? a.onOpenLocalGateways)
    : id === 'agy-lab'
      ? (a.onOpenAgyLab ?? a.onOpenWebQuota)
      : id === 'local-gateways'
        ? a.onOpenLocalGateways
        : id === 'webquota'
          ? a.onOpenWebQuota
          : id === 'env-shield'
            ? a.onOpenEnvShield
            : id === 'hub-wizard'
              ? a.onOpenHubWizard
              : id === 'fingerprint'
                ? a.onOpenFingerprint
                : id === 'watchdog'
                  ? a.onToggleWatchdog
                  : id === 'undo-sessions'
                    ? a.onOpenSessions
                    : id === 'agent-rules'
                      ? (a.onOpenAgentRules ?? a.onOpenOrbRules)
                      : id === 'multi-instance'
                        ? (a.onOpenMultiInstance ?? a.onOpenToolboxView ?? a.onOpenOrbRules)
                        : a.onOpenOrbRules)();

const defHealth = (items: ReadonlyArray<ToolboxItemState>): ToolboxHealthSummary => {
  const ok = items.filter((x) => x.tone === 'ok').length;
  return { tone: ok > 0 ? 'ok' : 'idle', label: ok > 0 ? `${ok} 项在线 · 状态良好` : `${items.length} 项能力`, title: '', target: null, issueCount: 0 };
};

function applyHealthPill(el: HTMLElement, h: ToolboxHealthSummary, a: ToolboxActions): void {
  el.className = `tb-health-pill is-${h.tone}`;
  el.textContent = h.label;
  el.title = h.title;
  const host = el as HTMLElement & { _tbFix?: () => void };
  host._tbFix = h.target
    ? () => (h.target === 'approvals' ? (a.onOpenApprovals ?? a.onOpenHubWizard) : h.target === 'hub-wizard' ? a.onOpenHubWizard : h.target === 'webquota' ? a.onOpenWebQuota : a.onOpenEnvShield)()
    : undefined;
  if (!el.dataset.tbHealthBound) {
    el.dataset.tbHealthBound = '1';
    el.addEventListener('click', () => host._tbFix?.());
  }
}

function fillCard(btn: HTMLButtonElement, it: ToolboxItemState): void {
  btn.className = `tb-card tb-t-${it.tint}`;
  btn.dataset.tbId = it.id;
  btn.title = `${it.title} · ${it.status}`;
  const pill = btn.querySelector<HTMLElement>('.tb-pill');
  if (pill) {
    pill.className = `tb-pill is-${it.tone}`;
    const txt = pill.lastElementChild;
    if (txt && txt.textContent !== it.status) txt.textContent = it.status;
    return;
  }
  btn.replaceChildren();
  const ico = mk('span', 'tb-ico');
  ico.append(renderIcon(it.icon, { size: 15 }));
  const body = mk('span', 'tb-body');
  const top = mk('span', 'tb-top');
  const p = mk('span', `tb-pill is-${it.tone}`);
  p.append(mk('span', 'tb-dot'), mk('span', undefined, it.status));
  top.append(mk('span', 'tb-title', it.title), p);
  body.append(top, mk('span', 'tb-desc', it.desc));
  btn.append(ico, body);
}

export function renderToolboxRail(
  listEl: HTMLElement | null,
  metaEl: HTMLElement | null,
  items: ReadonlyArray<ToolboxItemState>,
  actions: ToolboxActions,
  skipWizardListener = false,
  health?: ToolboxHealthSummary,
): void {
  if (!listEl) return;
  if (metaEl) applyHealthPill(metaEl, health ?? defHealth(items), actions);
  const existing = new Map<string, HTMLButtonElement>();
  listEl.querySelectorAll<HTMLButtonElement>('button[data-tb-id]').forEach((b) => {
    if (b.dataset.tbId) existing.set(b.dataset.tbId, b);
  });
  items.forEach((it, idx) => {
    let btn = existing.get(it.id);
    if (!btn) {
      btn = mkBtn('tb-card');
      if (it.id === 'hub-wizard') btn.id = 'btn-open-hub-wizard';
      btn.dataset.tbId = it.id;
    }
    if (!btn.dataset.tbBound) {
      btn.dataset.tbBound = '1';
      if (!(skipWizardListener && btn.id === 'btn-open-hub-wizard')) {
        btn.addEventListener('click', () => fireToolboxCard(it.id, actions));
      }
    }
    fillCard(btn, it);
    if (listEl.children[idx] !== btn) listEl.insertBefore(btn, listEl.children[idx] ?? null);
  });
}

export function renderToolboxHomeCard(
  cardEl: HTMLElement | null,
  items: ReadonlyArray<ToolboxItemState>,
  actions: ToolboxActions,
  health?: ToolboxHealthSummary,
): void {
  if (!cardEl) return;
  cardEl.replaceChildren();
  const head = mk('div', 'module-head');
  const left = mk('div', 'module-title-left');
  const pill = mkBtn('tb-health-pill');
  applyHealthPill(pill, health ?? defHealth(items), actions);
  left.append(mk('span', 'micro-label', '整合工具箱'), pill);
  const right = mk('div', 'module-head-actions');
  if (actions.onOpenCmdK) {
    right.append(mkCmdkKeycapBtn(() => actions.onOpenCmdK?.()));
  }
  const allBtn = mkBtn('mini-link', '全部 ›');
  allBtn.addEventListener('click', () => actions.onOpenToolboxView?.());
  right.append(allBtn);
  head.append(left, right);

  const grid = mk('div', 'tb-compact-grid');
  for (const it of items) {
    const btn = mkBtn(`tb-mini-card tb-t-${it.tint}`);
    btn.dataset.tbId = it.id;
    btn.title = `${it.title} · ${it.desc}`;
    const ico = mk('span', 'tb-mini-ico');
    ico.append(renderIcon(it.icon, { size: 14 }));
    const cp = mk('span', 'tb-mini-copy');
    const st = mk('span', `tb-mini-st is-${it.tone}`);
    st.append(mk('span', 'tb-dot'), mk('span', 'tb-trunc', it.status));
    cp.append(mk('span', 'tb-mini-title', it.shortTitle), st);
    btn.append(ico, cp);
    btn.addEventListener('click', () => fireToolboxCard(it.id, actions));
    grid.append(btn);
  }
  cardEl.append(head, grid);
}

export function renderToolboxView(
  host: HTMLElement | null,
  items: ReadonlyArray<ToolboxItemState>,
  actions: ToolboxActions,
  health?: ToolboxHealthSummary,
): void {
  if (!host) return;
  host.replaceChildren();
  const tb = mk('div', 'subview-toolbar');
  const left = mk('div', 'module-title-left');
  left.append(mk('span', 'micro-label', `工具箱 · ${items.length} 大常用能力`));
  if (actions.onOpenCmdK) {
    left.append(mkCmdkKeycapBtn(() => actions.onOpenCmdK?.()));
  }
  const pill = mkBtn('tb-health-pill');
  applyHealthPill(pill, health ?? defHealth(items), actions);
  tb.append(left, pill);
  const grid = mk('div', 'tb-view-grid');
  for (const it of items) {
    const btn = mkBtn('tb-card');
    fillCard(btn, it);
    btn.addEventListener('click', () => fireToolboxCard(it.id, actions));
    grid.append(btn);
  }
  host.append(tb, grid);
}

export function filterCommandItems(items: ReadonlyArray<CommandPaletteItem>, query: string): CommandPaletteItem[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return terms.length === 0
    ? [...items]
    : items.filter((it) => {
        const hay = `${it.title} ${it.desc} ${it.keywords}`.toLowerCase();
        return terms.every((t) => hay.includes(t));
      });
}

function appendHighlighted(host: HTMLElement, text: string, terms: readonly string[]): void {
  if (!terms.length || !text) { host.textContent = text; return; }
  const low = text.toLowerCase(), spans: Array<[number, number]> = [];
  for (const t of terms) {
    for (let p = 0; t && p < low.length; ) {
      const i = low.indexOf(t, p);
      if (i < 0) break;
      spans.push([i, i + t.length]); p = i + t.length;
    }
  }
  if (!spans.length) { host.textContent = text; return; }
  spans.sort((a, b) => a[0] - b[0]);
  let cur = 0;
  for (const [a, b] of spans) {
    const s = Math.max(cur, a);
    if (s >= b) continue;
    if (s > cur) host.append(mk('span', undefined, text.slice(cur, s)));
    host.append(mk('mark', undefined, text.slice(s, b)));
    cur = b;
  }
  if (cur < text.length) host.append(mk('span', undefined, text.slice(cur)));
}

export function createCommandPalette(
  getItems: () => CommandPaletteItem[],
  mount: HTMLElement = document.body,
): CommandPaletteController {
  let openState = false;
  let activeIdx = 0;
  let filtered: CommandPaletteItem[] = [];
  let prevFocus: HTMLElement | null = null;
  let backdrop: HTMLElement | null = null;
  let input: HTMLInputElement | null = null;
  let list: HTMLElement | null = null;
  let hl: HTMLElement | null = null;

  const close = () => {
    if (!openState) return;
    openState = false;
    if (backdrop) backdrop.hidden = true;
    prevFocus?.focus?.();
    prevFocus = null;
  };

  const syncHighlight = (instant = false) => {
    if (!list) return;
    const rows = Array.from(list.querySelectorAll<HTMLElement>('.cmdk-item'));
    rows.forEach((n, j) => {
      const on = j === activeIdx;
      n.classList.toggle('is-active', on);
      n.setAttribute('aria-selected', String(on));
    });
    if (!hl) return;
    const target = rows[activeIdx];
    if (!target) {
      hl.style.opacity = '0';
      return;
    }
    hl.style.opacity = '1';
    const top = (typeof target.offsetTop === 'number' ? target.offsetTop : 0) + 6;
    const height = typeof target.offsetHeight === 'number' && target.offsetHeight > 0 ? target.offsetHeight : 44;
    if (instant) hl.style.transition = 'none';
    hl.style.setProperty('--y', `${top}px`);
    hl.style.setProperty('--h', `${height}px`);
    if (instant) {
      void hl.offsetWidth;
      hl.style.transition = '';
    }
  };

  const renderList = () => {
    if (!list) return;
    list.replaceChildren();
    if (filtered.length === 0) {
      if (hl) hl.style.opacity = '0';
      list.append(mk('div', 'cmdk-empty', '没有匹配的快捷指令'));
      return;
    }
    if (activeIdx >= filtered.length) activeIdx = 0;
    const terms = (input?.value ?? '').trim().toLowerCase().split(/\s+/).filter(Boolean);
    filtered.forEach((it, idx) => {
      const row = mkBtn(`cmdk-item${idx === activeIdx ? ' is-active' : ''}`);
      row.setAttribute('role', 'option');
      row.setAttribute('aria-selected', String(idx === activeIdx));
      const ico = mk('span', 'cmdk-ico');
      ico.append(renderIcon(it.icon, { size: 14 }));
      const cp = mk('span', 'cmdk-copy');
      const titleEl = mk('span', 'cmdk-title');
      appendHighlighted(titleEl, it.title, terms);
      const descEl = mk('span', 'cmdk-desc');
      appendHighlighted(descEl, it.desc, terms);
      cp.append(titleEl, descEl);
      row.append(ico, cp);
      if (it.badge) row.append(mk('span', 'cmdk-badge', it.badge));
      row.addEventListener('mouseenter', () => {
        if (activeIdx === idx) return;
        activeIdx = idx;
        syncHighlight(false);
      });
      row.addEventListener('click', () => { close(); it.run(); });
      list!.append(row);
    });
    syncHighlight(true);
  };

  const open = () => {
    if (!backdrop) {
      backdrop = mk('div', 'cmdk-backdrop');
      backdrop.id = 'cmdk-palette';
      backdrop.hidden = true;
      const panel = mk('div', 'cmdk-panel');
      panel.setAttribute('role', 'dialog');
      panel.setAttribute('aria-modal', 'true');
      const top = mk('div', 'cmdk-head');
      const sIco = mk('span', 'cmdk-search-ico');
      sIco.append(renderIcon('search', { size: 14 }));
      input = mk('input', 'cmdk-input');
      input.type = 'text';
      input.placeholder = getToolboxCmdkPlaceholder();
      input.autocomplete = 'off';
      top.append(sIco, input, mk('kbd', 'cmdk-esc', 'Esc'));
      const body = mk('div', 'cmdk-body');
      hl = mk('span', 'cmdk-hl');
      hl.setAttribute('aria-hidden', 'true');
      list = mk('div', 'cmdk-list');
      list.setAttribute('role', 'listbox');
      body.append(hl, list);
      const foot = mk('div', 'cmdk-foot');
      foot.setAttribute('aria-hidden', 'true');
      const addHint = (keyTxt: string, label: string) => {
        const sp = mk('span', 'cmdk-fh');
        sp.append(mk('kbd', 'cmdk-fk', keyTxt), mk('span', undefined, label));
        foot.append(sp);
      };
      addHint('↑↓', '移动');
      addHint('↵', '执行');
      addHint('Esc', '关闭');
      panel.append(top, body, foot);
      backdrop.append(panel);
      backdrop.addEventListener('click', (e) => { if (e.target === backdrop) close(); });
      input.addEventListener('input', () => {
        activeIdx = 0;
        filtered = filterCommandItems(getItems(), input?.value ?? '');
        renderList();
      });
      input.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') { e.preventDefault(); close(); }
        else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          if (!filtered.length) return;
          e.preventDefault();
          activeIdx = (activeIdx + (e.key === 'ArrowDown' ? 1 : filtered.length - 1)) % filtered.length;
          syncHighlight(false);
          list?.children[activeIdx]?.scrollIntoView?.({ block: 'nearest' });
        } else if (e.key === 'Enter' && filtered.length) {
          e.preventDefault();
          const picked = filtered[activeIdx] ?? filtered[0];
          close();
          picked?.run();
        }
      });
      mount.append(backdrop);
    }
    prevFocus = (document.activeElement as HTMLElement | null) ?? null;
    openState = true;
    activeIdx = 0;
    if (input) input.value = '';
    filtered = filterCommandItems(getItems(), '');
    backdrop.hidden = false;
    renderList();
    input?.focus?.();
  };

  return { open, close, toggle: () => (openState ? close() : open()), isOpen: () => openState };
}
