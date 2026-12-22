import { renderIcon, type IconName } from '../shared/icons.ts';
import type { AppStateSnapshot, EnvShieldSnapshotDto, WebQuotaStatus } from '../shared/ipc.ts';
import { extractDriftAlert } from './env_shield_view.ts';

export type ToolboxCardId = 'webquota' | 'env-shield' | 'hub-wizard' | 'fingerprint' | 'undo-sessions' | 'orb-rules';
export type ToolboxTone = 'ok' | 'warn' | 'info' | 'idle';

export interface ToolboxItemState {
  id: ToolboxCardId;
  icon: IconName;
  title: string;
  shortTitle: string;
  desc: string;
  status: string;
  tone: ToolboxTone;
  tint: 'emerald' | 'teal' | 'sky' | 'indigo' | 'amber' | 'violet';
}

export interface ToolboxStateInput {
  appSnap: AppStateSnapshot | null;
  webQuota: WebQuotaStatus | null;
  envShield: EnvShieldSnapshotDto | null;
  sessionGroupsCount: number;
  undoableCount: number;
  appearanceLabel: string;
}

export interface ToolboxActions {
  onOpenWebQuota: () => void;
  onOpenEnvShield: () => void;
  onOpenHubWizard: () => void;
  onOpenFingerprint: () => void;
  onOpenSessions: () => void;
  onOpenOrbRules: () => void;
  onOpenToolboxView?: () => void;
}

const mk = <K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, txt?: string) => {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (txt !== undefined) el.textContent = txt;
  return el;
};

const CARD_META: ReadonlyArray<Omit<ToolboxItemState, 'status' | 'tone'>> = [
  { id: 'webquota', icon: 'gemini', title: '网页额度网关', shortTitle: '网页额度', desc: '把浏览器 Gemini 网页额度转为本地接口', tint: 'emerald' },
  { id: 'env-shield', icon: 'shield', title: '可信网络与沙盒', shortTitle: '可信沙盒', desc: '一账号一固定 IP 与纯净隔离防串位', tint: 'teal' },
  { id: 'hub-wizard', icon: 'tunnel', title: '跨端连接向导', shortTitle: '连接向导', desc: '微信 · Gemini · 手机 · 云电脑一步配对', tint: 'sky' },
  { id: 'fingerprint', icon: 'status', title: '模型验真与测速', shortTitle: '模型验真', desc: '核验接口真伪与实测吐字响应速度', tint: 'indigo' },
  { id: 'undo-sessions', icon: 'refresh', title: '后悔药与撤回', shortTitle: '后悔药', desc: '按任务回看 AI 每步改动并一键还原', tint: 'amber' },
  { id: 'orb-rules', icon: 'sparkle', title: '悬浮球与安全规矩', shortTitle: '悬浮球规矩', desc: '换肤、窗口层级与项目读写防线配置', tint: 'violet' },
];

export function buildToolboxItems(i: ToolboxStateInput): ToolboxItemState[] {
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

  const ph = i.appSnap?.tunnel_state.phase;
  const hubSt: [string, ToolboxTone] = i.appSnap?.kill_switched
    ? ['已断开', 'warn']
    : ph === 'Online'
      ? ['已在线', 'ok']
      : ph === 'Starting' || ph === 'Probing' || ph === 'DegradedReconnecting'
        ? ['连接中', 'warn']
        : ph === 'Error'
          ? ['需检查', 'warn']
          : ['待配对', 'idle'];

  const undoSt: [string, ToolboxTone] = i.sessionGroupsCount > 0
    ? [`${i.sessionGroupsCount} 组可回看`, 'ok']
    : i.undoableCount > 0
      ? [`${i.undoableCount} 处可还原`, 'ok']
      : ['待机', 'idle'];

  const pairs: ReadonlyArray<readonly [string, ToolboxTone]> = [
    wqSt,
    esSt,
    hubSt,
    ['辨真假 · 测速', 'info'],
    undoSt,
    [i.appearanceLabel || '默认皮肤', 'info'],
  ];
  return CARD_META.map((m, idx) => ({ ...m, status: pairs[idx][0], tone: pairs[idx][1] }));
}

const fire = (id: ToolboxCardId, a: ToolboxActions) =>
  (id === 'webquota'
    ? a.onOpenWebQuota
    : id === 'env-shield'
      ? a.onOpenEnvShield
      : id === 'hub-wizard'
        ? a.onOpenHubWizard
        : id === 'fingerprint'
          ? a.onOpenFingerprint
          : id === 'undo-sessions'
            ? a.onOpenSessions
            : a.onOpenOrbRules)();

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
): void {
  if (!listEl) return;
  const ok = items.filter((x) => x.tone === 'ok').length;
  if (metaEl) metaEl.textContent = ok > 0 ? `${ok} 项在线` : `${items.length} 项能力`;
  const existing = new Map<string, HTMLButtonElement>();
  listEl.querySelectorAll<HTMLButtonElement>('button[data-tb-id]').forEach((b) => {
    if (b.dataset.tbId) existing.set(b.dataset.tbId, b);
  });
  items.forEach((it, idx) => {
    let btn = existing.get(it.id);
    if (!btn) {
      btn = mk('button', 'tb-card');
      btn.type = 'button';
      if (it.id === 'hub-wizard') btn.id = 'btn-open-hub-wizard';
      btn.dataset.tbId = it.id;
    }
    if (!btn.dataset.tbBound) {
      btn.dataset.tbBound = '1';
      if (!(skipWizardListener && btn.id === 'btn-open-hub-wizard')) {
        btn.addEventListener('click', () => fire(it.id, actions));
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
): void {
  if (!cardEl) return;
  cardEl.replaceChildren();
  const ok = items.filter((x) => x.tone === 'ok').length;
  const head = mk('div', 'module-head');
  const left = mk('div', 'module-title-left');
  left.append(mk('span', 'micro-label', '整合工具箱'), mk('span', 'module-meta', ok > 0 ? `${ok} 项在线` : '6 项能力'));
  const allBtn = mk('button', 'mini-link', '全部 ›');
  allBtn.type = 'button';
  allBtn.addEventListener('click', () => actions.onOpenToolboxView?.());
  head.append(left, allBtn);

  const grid = mk('div', 'tb-compact-grid');
  for (const it of items) {
    const btn = mk('button', `tb-mini-card tb-t-${it.tint}`);
    btn.type = 'button';
    btn.dataset.tbId = it.id;
    btn.title = `${it.title} · ${it.desc}`;
    const ico = mk('span', 'tb-mini-ico');
    ico.append(renderIcon(it.icon, { size: 14 }));
    const cp = mk('span', 'tb-mini-copy');
    const st = mk('span', `tb-mini-st is-${it.tone}`);
    st.append(mk('span', 'tb-dot'), mk('span', 'tb-trunc', it.status));
    cp.append(mk('span', 'tb-mini-title', it.shortTitle), st);
    btn.append(ico, cp);
    btn.addEventListener('click', () => fire(it.id, actions));
    grid.append(btn);
  }
  cardEl.append(head, grid);
}

export function renderToolboxView(
  host: HTMLElement | null,
  items: ReadonlyArray<ToolboxItemState>,
  actions: ToolboxActions,
): void {
  if (!host) return;
  host.replaceChildren();
  const ok = items.filter((x) => x.tone === 'ok').length;
  const tb = mk('div', 'subview-toolbar');
  tb.append(mk('span', 'micro-label', '工具箱 · 已整合能力'), mk('span', 'module-meta', ok > 0 ? `${ok}/${items.length} 项在线` : `共 ${items.length} 项能力`));
  const grid = mk('div', 'tb-view-grid');
  for (const it of items) {
    const btn = mk('button', 'tb-card');
    btn.type = 'button';
    fillCard(btn, it);
    btn.addEventListener('click', () => fire(it.id, actions));
    grid.append(btn);
  }
  host.append(tb, grid);
}
