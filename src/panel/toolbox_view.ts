import { renderIcon, type IconName } from '../shared/icons.ts';
import type {
  AppStateSnapshot,
  EnvShieldSnapshotDto,
  HubSnapshot,
  SlotSyncAlertDto,
  WebQuotaStatus,
} from '../shared/ipc.ts';

function extractDriftAlert(a: SlotSyncAlertDto | null | undefined): { expected: string; observed: string } | null {
  if (!a || typeof a !== 'object') return null;
  if ('kind' in a && a.kind === 'IdentityOrTierDrift') return { expected: a.expected, observed: a.observed };
  if ('IdentityOrTierDrift' in a && a.IdentityOrTierDrift) return a.IdentityOrTierDrift;
  return null;
}

export type ToolboxCardId =
  | 'local-gateways'
  | 'webquota'
  | 'env-shield'
  | 'hub-wizard'
  | 'fingerprint'
  | 'watchdog'
  | 'undo-sessions'
  | 'orb-rules';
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
}

export interface ToolboxActions {
  onOpenLocalGateways: () => void;
  onOpenWebQuota: () => void;
  onOpenEnvShield: () => void;
  onOpenHubWizard: () => void;
  onOpenFingerprint: () => void;
  onToggleWatchdog: () => void;
  onOpenSessions: () => void;
  onOpenOrbRules: () => void;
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

const CARDS: ReadonlyArray<readonly [ToolboxCardId, IconName, string, string, string, ToolboxTint]> = [
  ['local-gateways', 'apps', '本机网关（hark 等）', 'hark 网关', '统一看 hark / pak / cmdc / C1 / Magpie 启停与号池', 'sky'],
  ['webquota', 'gemini', '白嫖网页版额度', '网页额度', '把浏览器 Gemini 免费/会员额度转给 IDE 直接调', 'emerald'],
  ['env-shield', 'shield', '账号防封与沙盒', '防封沙盒', '每个 AI 账号锁独立住宅 IP 与干净浏览器防串号', 'teal'],
  ['hub-wizard', 'tunnel', '手机与云电脑远程连', '远程连接', '用微信 / 手机 / 云端 AI 远程操作你这台电脑', 'sky'],
  ['fingerprint', 'status', '模型验真与测速', '模型验真', '揪出中转站掺水假模型，顺手测真实吐字速度', 'indigo'],
  ['watchdog', 'bolt', 'AI 完工叫我', '完工提醒', 'AI 跑长任务完成后自动弹窗和响铃叫你回来', 'emerald'],
  ['undo-sessions', 'refresh', '后悔药与撤回', '后悔药', 'AI 改坏文件别慌，按步骤对比并一键退回修改前', 'amber'],
  ['orb-rules', 'sparkle', '外观换肤与 AI 禁区', '皮肤与禁区', '换 3D 悬浮球皮肤 · 设绝不让 AI 碰的敏感文件', 'violet'],
];

export function buildToolboxItems(i: ToolboxStateInput): ToolboxItemState[] {
  const gw = (i.hubSnap?.services ?? []).filter((s) => s.profile.kind !== 'builtin_mcp' && s.local_online);
  const harkOn = gw.some((s) => s.profile.id === 'hark-gateway');
  const gwSt: [string, ToolboxTone] = harkOn
    ? [gw.length > 1 ? `hark 等 ${gw.length} 项在线` : 'hark 在线', 'ok']
    : gw.length > 0
      ? [`${gw.length} 项在线`, 'ok']
      : ['未启动', 'idle'];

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

  const pairs: ReadonlyArray<readonly [string, ToolboxTone]> = [
    gwSt,
    wqSt,
    esSt,
    hubSt,
    ['辨真假 · 测速', 'info'],
    (i.appSnap?.config?.task_watchdog_enabled ?? true) ? ['已开启', 'ok'] : ['已关闭', 'idle'],
    i.sessionGroupsCount > 0
      ? [`${i.sessionGroupsCount} 组可回看`, 'ok']
      : i.undoableCount > 0
        ? [`${i.undoableCount} 处可还原`, 'ok']
        : ['待机', 'idle'],
    [i.appearanceLabel || '默认皮肤', 'info'],
  ];
  return CARDS.map(([id, icon, title, shortTitle, desc, tint], idx) => ({
    id, icon, title, shortTitle, desc, tint, status: pairs[idx][0], tone: pairs[idx][1],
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
  if (items.some((x) => x.id === 'env-shield' && x.tone === 'warn')) issues.push(['env-shield', '防封沙盒需留意']);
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
  (id === 'local-gateways'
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
    const kb = mkBtn('tb-cmdk-btn', 'Ctrl+K');
    kb.addEventListener('click', () => actions.onOpenCmdK?.());
    right.append(kb);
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
  left.append(mk('span', 'micro-label', '工具箱 · 8 大常用能力'));
  if (actions.onOpenCmdK) {
    const kb = mkBtn('tb-cmdk-btn', 'Ctrl+K');
    kb.addEventListener('click', () => actions.onOpenCmdK?.());
    left.append(kb);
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

  const close = () => {
    if (!openState) return;
    openState = false;
    if (backdrop) backdrop.hidden = true;
    prevFocus?.focus?.();
    prevFocus = null;
  };

  const renderList = () => {
    if (!list) return;
    list.replaceChildren();
    if (filtered.length === 0) {
      list.append(mk('div', 'cmdk-empty', '没有匹配的快捷指令'));
      return;
    }
    if (activeIdx >= filtered.length) activeIdx = 0;
    filtered.forEach((it, idx) => {
      const row = mkBtn(`cmdk-item${idx === activeIdx ? ' is-active' : ''}`);
      const ico = mk('span', 'cmdk-ico');
      ico.append(renderIcon(it.icon, { size: 14 }));
      const cp = mk('span', 'cmdk-copy');
      cp.append(mk('span', 'cmdk-title', it.title), mk('span', 'cmdk-desc', it.desc));
      row.append(ico, cp);
      if (it.badge) row.append(mk('span', 'cmdk-badge', it.badge));
      row.addEventListener('mouseenter', () => {
        activeIdx = idx;
        list?.querySelectorAll('.cmdk-item').forEach((n, j) => n.classList.toggle('is-active', j === idx));
      });
      row.addEventListener('click', () => { close(); it.run(); });
      list!.append(row);
    });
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
      input.placeholder = '搜 hark / C1 / Magpie / 网页额度 / 防封 / 验真 / 换肤…';
      input.autocomplete = 'off';
      top.append(sIco, input, mk('kbd', 'cmdk-esc', 'Esc'));
      list = mk('div', 'cmdk-list');
      panel.append(top, list);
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
          renderList();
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
    renderList();
    backdrop.hidden = false;
    input?.focus?.();
  };

  return { open, close, toggle: () => (openState ? close() : open()), isOpen: () => openState };
}
