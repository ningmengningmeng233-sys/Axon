import { formatIpcError, ipc, listenEvent, TAURI_EVENTS, warmIpc } from '../shared/ipc.ts';
import type {
  ActivityEvent,
  AppStateSnapshot,
  BallStateEvent,
  SwitchWorkspaceOutcome,
  ThemeMode,
  TokenHeatmapDay,
  TokenScopeStats,
  TokenStatsSnapshot,
  TunnelKind,
  TunnelState,
  WorkspaceRulesPayload,
} from '../shared/ipc.ts';
import { parseUnifiedDiffLines } from '../shared/diff.ts';

export { parseUnifiedDiffLines };
export type { DiffLine } from '../shared/diff.ts';

export const PERIOD_SCOPES = ['session', 'today', 'total'] as const;
export type PeriodScope = (typeof PERIOD_SCOPES)[number];

export const PANEL_VIEWS = ['overview', 'tokens', 'activity', 'channel', 'rules'] as const;
export type PanelView = (typeof PANEL_VIEWS)[number];

export type McpCopyMode = 'url' | 'json' | 'cherry' | 'header' | 'endpoint' | 'token';

const VIEW_TITLES: Record<PanelView, string> = {
  overview: '概览',
  tokens: '用量明细',
  activity: '活动与撤回',
  channel: '通道与自诊',
  rules: '项目规矩',
};
const PERIOD_LABELS: Record<PeriodScope, string> = { session: '本次会话', today: '今日', total: '累计总览' };
const VIEW_ICONS: Record<PanelView | 'settings', string> = {
  overview: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8"/><path d="M3 10a2 2 0 0 1 .71-1.53l7-6a2 2 0 0 1 2.58 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>',
  tokens: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 7h14"/><path d="M5 12h10"/><path d="M5 17h7"/><circle cx="18" cy="17" r="1.5" fill="currentColor" stroke="none"/></svg>',
  activity: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 6h14"/><path d="M5 11h10"/><path d="M5 16h7"/><path d="M16 15h3v3"/><path d="m19 15-5 5"/></svg>',
  channel: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="2"/><path d="M16.24 7.76a6 6 0 0 1 0 8.48"/><path d="M7.76 16.24a6 6 0 0 1 0-8.48"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/><path d="M4.93 19.07a10 10 0 0 1 0-14.14"/></svg>',
  rules: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3 5 6v6c0 5 3.5 8 7 9 3.5-1 7-4 7-9V6l-7-3z"/><path d="m9 12 2 2 4-4"/></svg>',
  settings: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9.67 4.14a2.34 2.34 0 0 1 4.66 0 2.34 2.34 0 0 0 3.32 1.91 2.34 2.34 0 0 1 2.33 4.03 2.34 2.34 0 0 0 0 3.84 2.34 2.34 0 0 1-2.33 4.03 2.34 2.34 0 0 0-3.32 1.91 2.34 2.34 0 0 1-4.66 0 2.34 2.34 0 0 0-3.32-1.91 2.34 2.34 0 0 1-2.33-4.03 2.34 2.34 0 0 0 0-3.84 2.34 2.34 0 0 1 2.33-4.03 2.34 2.34 0 0 0 3.32-1.91"/><circle cx="12" cy="12" r="3"/></svg>',
};

const CUSTOM_SKIN_KEY = 'lingoball.v2.customSkinDataUrl';
const TOOL_LABELS: Record<string, string> = {
  workspace_info: '工作区', list_directory: '列目录', find_files: '找文件', search_text: '搜文本',
  read_file: '读文件', read_files: '批量读', write_file: '写文件', edit_file: '改文件',
  write_binary_file: '写二进制', delete_path: '删文件', move_path: '移文件', run_command: '跑命令', manage_job: '后台任务',
};
const STATUS_LABELS: Record<string, string> = { Running: '执行中', Success: '成功', Denied: '已拒绝', Unchanged: '未变更', Failed: '失败' };
const BAR_COLORS = ['var(--blue)', 'var(--ok)', 'var(--orange)', 'var(--purple)', 'var(--yellow)'];
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const maskMcpUrl = (url: string) => url.replace(/(\/mcp\/)(.{4}).*$/, '$1$2••••••••');

export const formatCompactTokens = (n: number) =>
  !Number.isFinite(n) || n <= 0 ? '0' : n >= 1e6 ? `${(n / 1e6).toFixed(1).replace(/\.0$/, '')}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1).replace(/\.0$/, '')}K` : Math.round(n).toLocaleString('en-US');
export const formatHeroTokens = (n: number) => (!Number.isFinite(n) || n <= 0 ? '0' : Math.round(n).toLocaleString('en-US'));
export const splitMcpEndpointAndToken = (fullUrl: string) => {
  const t = fullUrl.trim().replace(/\/+$/, ''), i = t.lastIndexOf('/mcp/');
  return i === -1 ? { endpoint: t, token: '' } : { endpoint: t.slice(0, i + 4), token: t.slice(i + 5) };
};
export const buildMcpConfigSnippet = (url: string) => JSON.stringify({ mcpServers: { lingoball: { url: url.trim() } } }, null, 2);
export const isLocalFallbackState = (s: Pick<AppStateSnapshot, 'config' | 'tunnel_state'> | null) =>
  Boolean(s && s.config.tunnel_kind !== 'none' && s.tunnel_state.phase !== 'Online');

export function buildUniversalCopyPayload(mode: McpCopyMode, fullUrl: string): { text: string; label: string } {
  const { endpoint, token } = splitMcpEndpointAndToken(fullUrl);
  if (mode === 'json') return { text: buildMcpConfigSnippet(fullUrl), label: 'Cursor / 通用 JSON 配置' };
  if (mode === 'cherry') return { text: JSON.stringify({ mcpServers: { lingoball: { type: 'streamableHttp', url: fullUrl.trim() } } }, null, 2), label: 'Cherry / VS Code 配置' };
  if (mode === 'header') return { text: token ? JSON.stringify({ mcpServers: { lingoball: { url: endpoint, headers: { Authorization: `Bearer ${token}` } } } }, null, 2) : '', label: 'Bearer 鉴权头配置' };
  if (mode === 'endpoint') return { text: endpoint, label: '接口地址（/mcp）' };
  if (mode === 'token') return { text: token, label: '访问令牌（Token）' };
  return { text: fullUrl.trim(), label: '完整 MCP 地址' };
}

export function formatActivityTime(tsUnixMs: number, short = false): string {
  if (!Number.isFinite(tsUnixMs) || tsUnixMs <= 0) return '--:--';
  const d = new Date(tsUnixMs), p = (n: number) => String(n).padStart(2, '0');
  return short ? `${p(d.getHours())}:${p(d.getMinutes())}` : `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export function countUndoableCheckpoints(
  items: ReadonlyArray<Pick<ActivityEvent, 'ts_unix_ms' | 'checkpoint_id'>>,
  nowMs = Date.now(),
): { m5: number; m15: number } {
  let m5 = 0, m15 = 0;
  for (const it of items) {
    if (!it.checkpoint_id) continue;
    const age = Math.max(0, nowMs - it.ts_unix_ms);
    if (age <= 900_000) { m15 += 1; if (age <= 300_000) m5 += 1; }
  }
  return { m5, m15 };
}

export function buildHeatmapModel(
  days: ReadonlyArray<TokenHeatmapDay>,
  cols = 22,
): { cells: Array<{ col: number; row: number; level: 0 | 1 | 2 | 3 | 4; date: string; tokens: number; saved: number; calls: number }>; months: Array<{ col: number; label: string }>; activeDays: number } {
  const totalSlots = cols * 7;
  let list: TokenHeatmapDay[];
  if (days.length > 0) {
    list = days.slice(-totalSlots);
  } else {
    const today = new Date();
    list = [];
    for (let i = totalSlots - 1; i >= 0; i -= 1) {
      const d = new Date(today.getFullYear(), today.getMonth(), today.getDate() - i);
      const iso = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
      list.push({ date: iso, tokens: 0, saved_tokens: 0, calls: 0, weekday: d.getDay() });
    }
  }

  let maxTok = 0, activeDays = 0;
  for (const d of list) {
    const t = Number.isFinite(d.tokens) && d.tokens > 0 ? d.tokens : 0;
    if (t > 0) activeDays += 1;
    if (t > maxTok) maxTok = t;
  }

  const cells: Array<{ col: number; row: number; level: 0 | 1 | 2 | 3 | 4; date: string; tokens: number; saved: number; calls: number }> = [];
  const months: Array<{ col: number; label: string }> = [];
  let lastMonth = -1;
  const pad = Math.max(0, totalSlots - list.length);

  for (let idx = 0; idx < list.length; idx += 1) {
    const slot = pad + idx;
    const col = Math.floor(slot / 7);
    const row = slot % 7;
    const d = list[idx];
    const tok = Number.isFinite(d.tokens) && d.tokens > 0 ? d.tokens : 0;
    const ratio = maxTok > 0 ? tok / maxTok : 0;
    const level: 0 | 1 | 2 | 3 | 4 = tok <= 0 ? 0 : ratio >= 0.72 ? 4 : ratio >= 0.42 ? 3 : ratio >= 0.16 ? 2 : 1;
    cells.push({ col, row, level, date: d.date, tokens: tok, saved: d.saved_tokens || 0, calls: d.calls || 0 });
    const m = Number(d.date.slice(5, 7)) - 1;
    if (row === 0 && m >= 0 && m < 12 && m !== lastMonth) {
      if (months.length === 0 || col - months[months.length - 1].col >= 3) {
        months.push({ col, label: MONTHS[m] });
        lastMonth = m;
      }
    }
  }
  return { cells, months, activeDays };
}

export function buildTrendPaths(
  points: Array<{ label: string; tokens: number }>,
  width = 324,
  height = 60,
): { linePath: string; areaPath: string; peak: number; labels: [string, string, string] } {
  const [padL, padT, plotW, plotH] = [2, 6, Math.max(1, width - 4), Math.max(1, height - 10)];
  const baseY = padT + plotH;
  const f = (n: number) => n.toFixed(1);
  const close = (lp: string, x1: number, x2: number) => `${lp} L${f(x2)} ${f(baseY)} L${f(x1)} ${f(baseY)} Z`;

  if (!points.length) {
    const lp = `M${f(padL)} ${f(baseY)} L${f(padL + plotW)} ${f(baseY)}`;
    return { linePath: lp, areaPath: close(lp, padL, padL + plotW), peak: 0, labels: ['—', '—', '—'] };
  }

  const pts = points.map((p) => ({ label: p.label || '—', tokens: Number.isFinite(p.tokens) && p.tokens > 0 ? p.tokens : 0 }));
  const peak = pts.reduce((m, p) => (p.tokens > m ? p.tokens : m), 0);
  const scale = peak || 1;

  if (pts.length === 1) {
    const y = peak ? padT + (1 - pts[0].tokens / scale) * plotH : baseY;
    const lp = `M${f(padL)} ${f(y)} L${f(padL + plotW)} ${f(y)}`;
    const l = pts[0].label;
    return { linePath: lp, areaPath: close(lp, padL, padL + plotW), peak, labels: [l, l, l] };
  }

  const cs = pts.map((p, i) => ({
    x: padL + (i / (pts.length - 1)) * plotW,
    y: peak ? padT + (1 - p.tokens / scale) * plotH : baseY,
  }));
  let lp = `M${f(cs[0].x)} ${f(cs[0].y)}`;
  for (let i = 0; i < cs.length - 1; i += 1) {
    const [p0, p1, p2, p3] = [cs[Math.max(0, i - 1)], cs[i], cs[i + 1], cs[Math.min(cs.length - 1, i + 2)]];
    const clampY = (v: number) => Math.min(baseY, Math.max(padT, v));
    lp += ` C${f(p1.x + (p2.x - p0.x) / 6)} ${f(clampY(p1.y + (p2.y - p0.y) / 6))}, ${f(p2.x - (p3.x - p1.x) / 6)} ${f(clampY(p2.y - (p3.y - p1.y) / 6))}, ${f(p2.x)} ${f(p2.y)}`;
  }
  return {
    linePath: lp,
    areaPath: close(lp, cs[0].x, cs[cs.length - 1].x),
    peak,
    labels: [pts[0].label, pts[(pts.length - 1) >> 1].label, pts[pts.length - 1].label],
  };
}

function normalizeIgnorePattern(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith('#')) return trimmed;
  if (/^\/+$/.test(trimmed)) return '/';
  return trimmed.replace(/\/+$/, '');
}

class NormalizedIgnoreSet extends Set<string> {
  override has(value: string): boolean {
    const norm = normalizeIgnorePattern(value);
    if (!norm || norm.startsWith('#')) return false;
    return super.has(norm);
  }
}

export function parseIgnorePatternSet(ignoreText: string): Set<string> {
  const out = new NormalizedIgnoreSet();
  for (const raw of ignoreText.split(/\r?\n/)) {
    const norm = normalizeIgnorePattern(raw);
    if (norm && !norm.startsWith('#')) out.add(norm);
  }
  return out;
}

export function toggleIgnorePresetText(ignoreText: string, pattern: string, enabled: boolean): string {
  const norm = normalizeIgnorePattern(pattern);
  if (!norm || norm.startsWith('#')) return ignoreText;
  const lines = ignoreText ? ignoreText.split(/\r?\n/) : [];
  const clean = (arr: string[]) => arr.join('\n').replace(/^\n+/, '').replace(/\n{3,}/g, '\n\n');
  const match = (l: string) => { const t = l.trim(); return Boolean(t) && !t.startsWith('#') && normalizeIgnorePattern(t) === norm; };
  if (!enabled) return clean(lines.filter((l) => !match(l)));
  if (lines.some(match)) return clean(lines);
  if (lines.length && !lines[lines.length - 1].trim()) lines.splice(lines.length - 1, 0, pattern);
  else lines.push(pattern);
  return clean(lines);
}

function emptyScopeStats(): TokenScopeStats {
  return { total_tokens: 0, read_context: 0, cmd_output: 0, tool_args: 0, saved_tokens: 0, call_count: 0, tools: [], trend: [] };
}

function emptyTokenStats(): TokenStatsSnapshot {
  return { session: emptyScopeStats(), today: emptyScopeStats(), total: emptyScopeStats(), heatmap: [], rate_tok_per_min: 0, updated_at_ms: 0 };
}

function basenameOf(p: string | null | undefined): string {
  if (!p) return '未选择工作区';
  const clean = p.replace(/[\\/]+$/, '');
  const idx = Math.max(clean.lastIndexOf('/'), clean.lastIndexOf('\\'));
  return idx >= 0 ? clean.slice(idx + 1) || clean : clean;
}

function mk<K extends keyof HTMLElementTagNameMap>(tag: K, className?: string, text?: string): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}

export async function completeWorkspaceSwitch(
  initial: SwitchWorkspaceOutcome | null,
  fallbackPath: string | null,
  switchWorkspace: (newRoot: string, terminateOldJobs: boolean) => Promise<SwitchWorkspaceOutcome>,
  confirmTerminate: (activeJobCount: number) => boolean,
): Promise<SwitchWorkspaceOutcome | null> {
  if (!initial) return null;
  if (initial.switched) return initial;
  if (!initial.requires_job_confirm) return null;
  const target = initial.target_path || fallbackPath;
  if (!target) throw new Error('缺少目标工作区路径');
  if (!confirmTerminate(initial.active_job_count)) return null;
  const next = await switchWorkspace(target, true);
  return next.switched ? next : null;
}

export interface WorkspaceRulesLoaderHooks {
  getWorkspaceRules: () => Promise<WorkspaceRulesPayload>;
  saveWorkspaceRules: (ignoreText: string, rulesText: string) => Promise<WorkspaceRulesPayload>;
  getActiveWorkspaceId: () => string;
  onRender: (payload: WorkspaceRulesPayload) => void;
  onError?: (err: unknown) => void;
}

export interface WorkspaceRulesLoader {
  load: (force?: boolean) => Promise<void>;
  save: (ignoreText: string, rulesText: string) => Promise<WorkspaceRulesPayload | null>;
  invalidateForWorkspace: (wsId: string) => void;
  getLoadedWsId: () => string;
}

export function createWorkspaceRulesLoader(hooks: WorkspaceRulesLoaderHooks): WorkspaceRulesLoader {
  let reqSeq = 0, loadedWsId = '', loadingWsId = '';
  let inFlight: Promise<void> | null = null;
  const isCurrentWorkspace = (wsId: string): boolean => { const active = hooks.getActiveWorkspaceId(); return !active || active === wsId; };
  const invalidateForWorkspace = (wsId: string): void => {
    if (loadingWsId && loadingWsId !== wsId) { reqSeq += 1; inFlight = null; loadingWsId = ''; }
  };
  const load = (force = false): Promise<void> => {
    const wsId = hooks.getActiveWorkspaceId();
    if (!force && wsId && loadedWsId === wsId) return Promise.resolve();
    if (!force && wsId && inFlight && loadingWsId === wsId) return inFlight;
    const seq = ++reqSeq;
    loadingWsId = wsId;
    const p = (async () => {
      try {
        const payload = await hooks.getWorkspaceRules();
        if (seq !== reqSeq || !isCurrentWorkspace(payload.workspace_id)) return;
        loadedWsId = payload.workspace_id;
        hooks.onRender(payload);
      } catch (err) {
        if (seq === reqSeq) hooks.onError?.(err);
      } finally {
        if (seq === reqSeq) { inFlight = null; loadingWsId = ''; }
      }
    })();
    inFlight = p;
    return p;
  };
  const save = async (ignoreText: string, rulesText: string): Promise<WorkspaceRulesPayload | null> => {
    const seq = ++reqSeq;
    inFlight = null;
    loadingWsId = '';
    const payload = await hooks.saveWorkspaceRules(ignoreText, rulesText);
    if (seq !== reqSeq || !isCurrentWorkspace(payload.workspace_id)) return null;
    loadedWsId = payload.workspace_id;
    hooks.onRender(payload);
    return payload;
  };
  return { load, save, invalidateForWorkspace, getLoadedWsId: () => loadedWsId };
}

function initPanelUi(): void {
  warmIpc();
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;
  const $$ = <T extends Element = Element>(sel: string) => document.querySelectorAll<T>(sel);
  const on = (id: string, ev: string, fn: (e: Event) => void) => $(id)?.addEventListener(ev, fn);
  const setTxt = (id: string, v: string) => { const el = $(id); if (el) el.textContent = v; };
  const setHid = (id: string, h: boolean) => { const el = $(id); if (el) el.hidden = h; };
  const setChk = (el: HTMLInputElement | null, v: boolean) => { if (el) el.checked = v; };

  const heroTokens = $('hero-tokens');
  const topToolsList = $('top-tools-list');
  const activityList = $('activity-list');
  if (!heroTokens || !topToolsList || !activityList) return;

  $$<HTMLElement>('[data-icon]').forEach((el) => {
    const k = el.dataset.icon as keyof typeof VIEW_ICONS | undefined;
    if (k && VIEW_ICONS[k]) el.innerHTML = VIEW_ICONS[k];
  });

  const tabsNav = document.querySelector<HTMLElement>('.tabs');
  const [chQuickMenu, statusPillBtn, copyPresetMenu, wsSelectMenu, viewSwitcherMenu, settingsDrawer, toastBar, btnCopyMenu, btnViewSwitcher, btnWsTrust, btnWsReadonly, rawLogBox, diagOutput, heatmapWrap, heatmapTip, tokensBreakdownList] =
    ['ch-quick-menu', 'status-latency-pill', 'copy-preset-menu', 'ws-select-menu', 'view-switcher-menu', 'settings-drawer', 'toast-bar', 'btn-copy-menu', 'btn-view-switcher', 'btn-ws-trust', 'btn-ws-readonly', 'raw-log-box', 'diag-output', 'heatmap-wrap', 'heatmap-tip', 'tokens-breakdown-list'].map((id) => $(id));
  const btnTunnelToggle = $<HTMLButtonElement>('btn-tunnel-toggle');
  const btnSaveRules = $<HTMLButtonElement>('btn-save-rules');
  const btnCopyClash = $<HTMLButtonElement>('btn-copy-clash');
  const rulesIgnoreInput = $<HTMLTextAreaElement>('rules-ignore-input');
  const rulesMdInput = $<HTMLTextAreaElement>('rules-md-input');
  const inputNgrokToken = $<HTMLInputElement>('input-ngrok-token');
  const inputNgrokDomain = $<HTMLInputElement>('input-ngrok-domain');
  const selProxyMode = $<HTMLSelectElement>('sel-proxy-mode');
  const chkCfNamed = $<HTMLInputElement>('chk-cf-named');
  const inputCfToken = $<HTMLInputElement>('input-cf-token');
  const inputCustomUrl = $<HTMLInputElement>('input-custom-url');
  const inputCustomCfg = $<HTMLInputElement>('input-custom-cfg');
  const logDetails = $<HTMLDetailsElement>('log-details');

  const addSwitch = (parentId: string, id: string, label: string): HTMLInputElement | null => {
    const p = $(parentId);
    if (!p) return null;
    const row = mk('label', 'ios-row'), inp = mk('input', 'ios-switch');
    inp.id = id; inp.type = 'checkbox';
    row.append(mk('span', undefined, label), inp);
    p.appendChild(row);
    return inp;
  };
  const CH_META: ReadonlyArray<readonly [TunnelKind, string, string, string]> = [
    ['ngrok', 'ngrok', '固定域名·Token', '固定域名；延迟高可换节点或改直连'],
    ['cloudflare', 'CF', '免费免注册', '免注册自动下载，切换自动重连'],
    ['tailscale', 'Tailscale', '本机零配置', '需本机已登录并开 Funnel'],
    ['custom', '自建', 'frpc/bore/URL', '填公网地址或 frpc.toml'],
    ['none', '本机', '127.0.0.1 <5ms', '仅本机直连，适合本机客户端'],
  ];
  const [optAutoRo, optAutoWrite, optAutostart, optAutoConnect, optShowBall, optEdgePeek, optHideFs, optStealth] = ([
    ['perm-switches', 'opt-auto-ro', '低危只读命令自动放行'],
    ['perm-switches', 'opt-auto-write', '普通文件修改自动放行'],
    ['gen-switches', 'opt-autostart', '开机自动运行'],
    ['gen-switches', 'opt-auto-connect', '启动时自动开启通道'],
    ['gen-switches', 'opt-show-ball', '桌面显示悬浮球'],
    ['gen-switches', 'opt-edge-peek', '贴边闲置 3 秒半隐'],
    ['gen-switches', 'opt-hide-fs', '全屏时自动躲避'],
    ['gen-switches', 'opt-stealth', '录屏 / 会议防窥隐身'],
  ] as const).map(([p, id, l]) => addSwitch(p, id, l));

  let currentSnap: AppStateSnapshot | null = null;
  let currentStats: TokenStatsSnapshot = emptyTokenStats();
  let currentPeriod: PeriodScope = 'session';
  let currentView: PanelView = 'overview';
  let expandedTool: string | null = null;
  let userToggledTool = false;
  let lastClashRules = '';
  let toastTimer: number | null = null;
  let stateReqSeq = 0;
  let domainDirty = false, customUrlDirty = false, customCfgDirty = false, rulesDirty = false, reauthNoticed = false;

  inputNgrokDomain?.addEventListener('input', () => { domainDirty = true; });
  inputCustomUrl?.addEventListener('input', () => { customUrlDirty = true; });
  inputCustomCfg?.addEventListener('input', () => { customCfgDirty = true; });

  const showToast = (msg: string) => {
    if (!toastBar) return;
    toastBar.textContent = msg; toastBar.hidden = false;
    if (toastTimer !== null) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { toastBar.hidden = true; }, 2600);
  };
  const failMsg = (p: string) => (e: unknown) => showToast(`${p}：${formatIpcError(e)}`);
  const fail = (e: unknown) => showToast(formatIpcError(e));
  const closeMenus = () => {
    for (const m of [chQuickMenu, copyPresetMenu, wsSelectMenu, viewSwitcherMenu]) if (m) m.hidden = true;
    for (const b of [statusPillBtn, btnCopyMenu, btnViewSwitcher]) b?.setAttribute('aria-expanded', 'false');
  };

  const applyTheme = (theme: ThemeMode) => {
    const norm: ThemeMode = theme === 'light' ? 'light' : theme === 'obsidian' ? 'obsidian' : 'dark';
    document.documentElement.dataset.theme = norm;
    $$<HTMLButtonElement>('[data-theme-choice]').forEach((b) => b.classList.toggle('active', b.dataset.themeChoice === norm));
  };

  const syncRulesSaveBtn = () => {
    if (!btnSaveRules) return;
    const ready = Boolean(currentSnap?.active_workspace_id && rulesLoader.getLoadedWsId() === currentSnap.active_workspace_id);
    btnSaveRules.disabled = !ready;
    btnSaveRules.textContent = rulesDirty ? '保存项目规矩 *' : '保存项目规矩';
  };

  const syncRulePresetCheckboxes = () => {
    const activeSet = parseIgnorePatternSet(rulesIgnoreInput?.value ?? '');
    $$<HTMLInputElement>('.ignore-preset-cb').forEach((cb) => { cb.checked = activeSet.has(cb.value); });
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
    onError: (e) => { syncRulesSaveBtn(); failMsg('读取规矩失败')(e); },
  });

  const confirmJobSwitch = (activeJobs: number) =>
    typeof window.confirm !== 'function' ||
    window.confirm(`当前工作区仍有 ${activeJobs} 个后台任务在运行，切换将终止这些任务，确定继续？`);

  const syncViewIcon = (view: PanelView) => {
    const slot = $('view-switcher-icon');
    if (slot) slot.innerHTML = VIEW_ICONS[view];
    setTxt('view-switcher-label', VIEW_TITLES[view]);
  };

  const selectView = (view: PanelView) => {
    currentView = view;
    closeMenus();
    if (settingsDrawer && !settingsDrawer.hidden) settingsDrawer.hidden = true;
    $$<HTMLElement>('[data-view-panel]').forEach((p) => {
      const m = p.dataset.viewPanel === view;
      p.hidden = !m;
      p.classList.toggle('active', m);
    });
    $$<HTMLElement>('.view-menu-item').forEach((el) => el.classList.toggle('active', el.dataset.view === view));
    syncViewIcon(view);
    if (view === 'rules') {
      syncRulesSaveBtn();
      void rulesLoader.load(!rulesDirty);
    }
  };

  const renderHeatmap = () => {
    if (!heatmapWrap) return;
    const cols = 22, cell = 12, gap = 3, pitch = cell + gap;
    const width = cols * cell + (cols - 1) * gap;
    const gridH = 7 * cell + 6 * gap;
    const totalH = gridH + 13;
    const model = buildHeatmapModel(currentStats.heatmap ?? [], cols);
    setTxt('heatmap-meta', model.activeDays > 0 ? `近 22 周 · ${model.activeDays} 天活跃` : '近 22 周');

    const rects = model.cells
      .map((c) => `<rect class="heat lvl-${c.level}" x="${c.col * pitch}" y="${c.row * pitch}" width="${cell}" height="${cell}" rx="2.5" data-date="${c.date}" data-tok="${c.tokens}" data-sav="${c.saved}" data-calls="${c.calls}"></rect>`)
      .join('');
    const labels = model.months
      .map((m) => `<text class="heat-month" x="${m.col * pitch}" y="${gridH + 10}">${m.label}</text>`)
      .join('');
    heatmapWrap.innerHTML = `<svg class="heatmap-svg" viewBox="0 0 ${width} ${totalH}" aria-label="22 周活跃热力图">${rects}${labels}</svg>`;
  };

  heatmapWrap?.addEventListener('pointermove', (e) => {
    if (!heatmapTip) return;
    const t = e.target as SVGElement | null;
    if (!t || !t.classList.contains('heat')) { heatmapTip.hidden = true; return; }
    const d = t.dataset.date ?? '', tok = Number(t.dataset.tok || 0), sav = Number(t.dataset.sav || 0), calls = Number(t.dataset.calls || 0);
    heatmapTip.textContent = tok > 0 ? `${d} · ${formatCompactTokens(tok)} tok · ${calls}次${sav > 0 ? ` · 省 ${formatCompactTokens(sav)}` : ''}` : `${d} · 无调用`;
    heatmapTip.hidden = false;
    const x = Math.min(window.innerWidth - heatmapTip.offsetWidth - 10, Math.max(10, e.clientX - heatmapTip.offsetWidth / 2));
    const y = Math.max(10, e.clientY - 34);
    heatmapTip.style.left = `${x}px`;
    heatmapTip.style.top = `${y}px`;
  });
  heatmapWrap?.addEventListener('pointerleave', () => { if (heatmapTip) heatmapTip.hidden = true; });

  const renderTokensView = (scope: TokenScopeStats) => {
    setTxt('tokens-period-tag', PERIOD_LABELS[currentPeriod]);
    setTxt('tokens-hero-total', formatHeroTokens(scope.total_tokens));
    setTxt('tokens-hero-calls', `${scope.call_count} calls`);
    const gross = scope.total_tokens + scope.saved_tokens;
    const savePct = gross > 0 ? Math.round((scope.saved_tokens / gross) * 100) : 0;
    setTxt('tokens-save-rate', scope.saved_tokens > 0 ? `ETag 已省 ${formatCompactTokens(scope.saved_tokens)} (${savePct}%)` : 'ETag 已省 0');

    const splitBar = $('tokens-split-bar'), splitLegend = $('tokens-split-legend');
    const parts = [
      { label: '读取', val: scope.read_context, color: 'var(--blue)' },
      { label: '命令', val: scope.cmd_output, color: 'var(--orange)' },
      { label: '入参', val: scope.tool_args, color: 'var(--purple)' },
    ];
    const sum = Math.max(1, scope.total_tokens);
    if (splitBar) {
      splitBar.replaceChildren();
      for (const p of parts) {
        if (p.val <= 0) continue;
        const seg = mk('div', 'split-seg');
        seg.style.width = `${(p.val / sum) * 100}%`;
        seg.style.background = p.color;
        splitBar.appendChild(seg);
      }
    }
    if (splitLegend) {
      splitLegend.replaceChildren();
      for (const p of parts) {
        const item = mk('span', 'split-legend-item');
        const dot = mk('span', 'dot-mark'); dot.style.background = p.color;
        item.append(dot, mk('span', undefined, `${p.label} ${formatCompactTokens(p.val)}`));
        splitLegend.appendChild(item);
      }
    }

    if (!tokensBreakdownList) return;
    tokensBreakdownList.replaceChildren();
    if (scope.tools.length === 0) {
      tokensBreakdownList.appendChild(mk('div', 'empty-quiet', '当前周期暂无 MCP 工具调用记录'));
      return;
    }
    if (!userToggledTool && (!expandedTool || !scope.tools.some((t) => t.name === expandedTool))) {
      expandedTool = scope.tools[0].name;
    }

    scope.tools.forEach((tool, idx) => {
      const color = BAR_COLORS[idx % BAR_COLORS.length];
      const isExp = expandedTool === tool.name;
      const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
      const head = mk('div', 'bd-head');
      const left = mk('div', 'bd-name');
      const dot = mk('span', 'dot-mark'); dot.style.background = color;
      left.append(dot, mk('span', 'bd-title', TOOL_LABELS[tool.name] ?? tool.name), mk('span', 'bd-raw', tool.name));
      const metrics = mk('div', 'bd-metrics');
      const pct = Math.round(Math.max(0, Math.min(1, tool.share)) * 100);
      metrics.append(
        mk('span', 'bd-val', `${formatHeroTokens(tool.tokens)}`),
        mk('span', 'bd-sub', `${tool.calls} 次 · ${pct}%${tool.saved_tokens > 0 ? ` · 省 ${formatCompactTokens(tool.saved_tokens)}` : ''}`),
      );
      head.append(left, metrics);

      const bar = mk('div', 'bar'), fill = mk('div', 'bar-fill');
      fill.style.setProperty('--bar-scale', String(Math.max(0.03, Math.min(1, tool.share))));
      fill.style.background = color;
      bar.appendChild(fill);

      const acc = mk('div', 'row-accordion'), inner = mk('div', 'row-accordion-inner'), content = mk('div', 'acc-content');
      const rc = tool.read_context ?? 0, co = tool.cmd_output ?? 0, ta = tool.tool_args ?? 0;
      const tGross = tool.tokens + tool.saved_tokens;
      const hitPct = tGross > 0 ? Math.round((tool.saved_tokens / tGross) * 100) : 0;
      const avg = tool.calls > 0 ? Math.round(tool.tokens / tool.calls) : 0;
      const addAcc = (lbl: string, val: string, ok = false) => {
        const r = mk('div', 'acc-row');
        r.append(mk('span', 'acc-lbl', lbl), mk('span', ok ? 'acc-val ok' : 'acc-val', val));
        content.appendChild(r);
      };
      addAcc('读取上下文', formatHeroTokens(rc));
      addAcc('命令输出', formatHeroTokens(co));
      addAcc('工具入参', formatHeroTokens(ta));
      addAcc('ETag 缓存省流', tool.saved_tokens > 0 ? `${formatHeroTokens(tool.saved_tokens)} (命中 ${hitPct}%)` : '0', tool.saved_tokens > 0);
      addAcc('单次均值', `${formatHeroTokens(avg)} tok/次`);
      inner.appendChild(content);
      acc.appendChild(inner);

      row.append(head, bar, acc);
      row.addEventListener('click', () => {
        userToggledTool = true;
        expandedTool = expandedTool === tool.name ? null : tool.name;
        renderTokensView(currentStats[currentPeriod]);
      });
      tokensBreakdownList.appendChild(row);
    });
  };

  const renderTokenStats = () => {
    const scope = currentStats[currentPeriod];
    const rate = Math.round(currentStats.rate_tok_per_min || 0);
    const gross = scope.total_tokens + scope.saved_tokens;
    const savePct = gross > 0 ? Math.round((scope.saved_tokens / gross) * 100) : 0;

    heroTokens.textContent = formatHeroTokens(scope.total_tokens);
    setTxt('hero-rate', `${formatCompactTokens(rate)} tok/m`);
    const tr = $('title-rate');
    if (tr) { tr.hidden = rate <= 0; tr.textContent = `${formatCompactTokens(rate)}/m`; }
    setTxt('etag-saved-badge', scope.saved_tokens > 0 ? `ETag 已省 ${formatCompactTokens(scope.saved_tokens)} (${savePct}%)` : 'ETag 已省 0');
    setTxt('hero-breakdown', `读取 ${formatCompactTokens(scope.read_context)} · 命令 ${formatCompactTokens(scope.cmd_output)} · 入参 ${formatCompactTokens(scope.tool_args)}`);
    setTxt('tools-meta', `${scope.call_count} calls ›`);

    topToolsList.replaceChildren();
    const topTools = scope.tools.slice(0, 3);
    if (topTools.length === 0) {
      topToolsList.appendChild(mk('div', 'empty-quiet', '暂无工具调用 · 连接 AI 后实时统计'));
    } else {
      topTools.forEach((tool, idx) => {
        const row = mk('div', 'home-tool-row');
        const dot = mk('span', 'dot-mark'); dot.style.background = BAR_COLORS[idx % BAR_COLORS.length];
        const pct = Math.round(Math.max(0, Math.min(1, tool.share)) * 100);
        row.append(
          dot,
          mk('span', 'home-tool-name', `${TOOL_LABELS[tool.name] ?? tool.name} · ${tool.calls}次`),
          mk('span', 'home-tool-val', formatCompactTokens(tool.tokens)),
          mk('span', 'home-tool-pct', `${pct}%`),
        );
        row.addEventListener('click', () => { userToggledTool = true; expandedTool = tool.name; selectView('tokens'); renderTokensView(currentStats[currentPeriod]); });
        topToolsList.appendChild(row);
      });
    }

    renderHeatmap();

    const trend = buildTrendPaths(scope.trend);
    setTxt('trend-peak', `Peak ${formatCompactTokens(trend.peak)}`);
    $('trend-area-path')?.setAttribute('d', trend.peak > 0 ? trend.areaPath : '');
    const lineEl = $('trend-line-path');
    if (lineEl) { lineEl.setAttribute('d', trend.linePath); lineEl.classList.toggle('is-flat', trend.peak <= 0); }
    $('trend-labels')?.replaceChildren(...trend.labels.map((l) => mk('span', undefined, l)));

    renderTokensView(scope);
  };

  const renderTunnelStatus = (st: TunnelState, kill: boolean, snap: AppStateSnapshot | null) => {
    const ph = st.phase, busy = ph === 'Online' || ph === 'Starting' || ph === 'Probing' || ph === 'DegradedReconnecting';
    const netCls = ph === 'Online' ? (st.latency_ms >= 1200 ? ' net-slow' : st.latency_ms >= 350 ? ' net-mid' : '') : '';
    const dot = $('live-dot');
    if (dot) dot.className = kill || ph === 'Error' ? 'live-dot error' : ph === 'Online' ? `live-dot on${netCls}` : busy ? 'live-dot starting' : 'live-dot';

    const cfgK = snap?.config.tunnel_kind ?? 'cloudflare', runK = busy && snap?.active_tunnel_kind ? snap.active_tunnel_kind : cfgK;
    const lbl = CH_META.find((m) => m[0] === runK)?.[1] ?? 'ngrok', cfgLbl = CH_META.find((m) => m[0] === cfgK)?.[1] ?? cfgK;
    const statusText = kill ? '● 已熔断 (只读)'
      : ph === 'Online' ? `● ${lbl} · ${st.latency_ms}ms`
      : ph === 'Starting' ? `● ${lbl} 启动中…`
      : ph === 'Probing' ? `● ${lbl} 探活中…`
      : ph === 'DegradedReconnecting' ? `● 重连 #${st.attempt}`
      : ph === 'Error' ? `● ${lbl} 出错` : `${lbl} · 未启动`;
    if (statusPillBtn) {
      statusPillBtn.className = kill ? 'ctrl-status killed' : ph === 'Online' ? `ctrl-status online${netCls}` : 'ctrl-status';
      statusPillBtn.textContent = `${statusText} ▾`;
    }
    const err = $('err-banner');
    if (err) {
      const rec = ph === 'DegradedReconnecting';
      err.hidden = ph !== 'Error' && !rec;
      err.className = rec ? 'err-banner warn' : 'err-banner';
      err.textContent = ph === 'Error' ? `${st.message}${st.suggestion ? `：${st.suggestion}` : ''}` : rec ? `自动重连 #${st.attempt}：${st.reason}` : '';
    }
    if (btnTunnelToggle) { btnTunnelToggle.textContent = busy ? '停止' : '启动'; btnTunnelToggle.dataset.busy = busy ? '1' : '0'; }
    const bk = $('btn-kill-switch');
    if (bk) { bk.classList.toggle('active', kill); bk.textContent = kill ? '解除' : '熔断'; }

    const pending = busy && snap?.active_tunnel_kind && snap.active_tunnel_kind !== cfgK ? `（已选 ${cfgLbl}，停止后生效）` : '';
    setTxt('channel-mode-label', `${statusText.replace(/^●\s*/, '')}${pending}`);
    setTxt('channel-latency-label', ph === 'Online' ? `${st.latency_ms}ms` : '—');
    const tok = snap?.mcp_local_url ? splitMcpEndpointAndToken(snap.mcp_local_url).token : '';
    const rawUrl = (ph === 'Online' || ph === 'Probing') && tok ? `${st.public_url.replace(/\/+$/, '')}/mcp/${tok}` : snap?.mcp_endpoint_url || snap?.mcp_local_url || '';
    setTxt('channel-endpoint-preview', rawUrl ? maskMcpUrl(rawUrl) : '通道未启动');
  };

  const renderActivities = (items: ActivityEvent[]) => {
    activityList.replaceChildren();
    const badge = $('activity-badge');
    if (badge) { badge.hidden = items.length === 0; badge.textContent = String(items.length); }
    setTxt('btn-goto-activity', items.length ? `全部 (${items.length}) ›` : '全部 ›');

    const undo = countUndoableCheckpoints(items);
    setTxt('undo-hint', undo.m5 ? `最近 5m 有 ${undo.m5} 处改动可撤回` : undo.m15 ? `最近 15m 有 ${undo.m15} 处改动可撤回` : '改错文件可随时一键撤回');
    setTxt('btn-undo-5m', undo.m5 ? `撤回 5m (${undo.m5})` : '撤回 5m');
    setTxt('btn-undo-15m', undo.m15 ? `15m (${undo.m15})` : '15m');

    const mkUndoBtn = (cid: string) => {
      const b = mk('button', 'micro-btn', '撤销');
      b.type = 'button';
      b.addEventListener('click', (e) => {
        e.stopPropagation();
        void ipc.undoCheckpoint(cid).then((r) => { showToast(`已撤销 ${r.length} 个文件改动`); return refreshState(); }).catch(failMsg('撤销失败'));
      });
      return b;
    };

    const miniList = $('recent-mini-list');
    if (miniList) {
      miniList.replaceChildren();
      if (!items.length) {
        miniList.appendChild(mk('li', 'empty-quiet', '等待 AI 操作…'));
      } else {
        for (const item of items.slice(0, 3)) {
          const li = mk('li', 'recent-mini-row');
          li.append(
            mk('span', 'act-time', formatActivityTime(item.ts_unix_ms, true)),
            mk('span', 'act-tool', TOOL_LABELS[item.tool] ?? item.tool),
            mk('span', 'act-sum', item.summary),
          );
          if (item.checkpoint_id) li.appendChild(mkUndoBtn(item.checkpoint_id));
          miniList.appendChild(li);
        }
      }
    }

    if (items.length === 0) {
      activityList.appendChild(mk('li', 'empty-quiet', '暂无记录，AI 操作后将实时显示'));
      return;
    }
    for (const item of items) {
      const li = mk('li', 'activity-item');
      const head = mk('div', 'activity-head');
      const titleWrap = mk('span', 'act-head-left');
      titleWrap.append(
        mk('strong', undefined, `${TOOL_LABELS[item.tool] ?? item.tool} · ${STATUS_LABELS[item.status] ?? item.status}`),
        mk('span', 'act-time', formatActivityTime(item.ts_unix_ms)),
      );
      head.appendChild(titleWrap);
      if (item.checkpoint_id) head.appendChild(mkUndoBtn(item.checkpoint_id));
      li.append(head, mk('div', 'muted small', item.summary));
      if (item.diff_preview) {
        const diffBox = mk('div', 'diff-box');
        for (const dl of parseUnifiedDiffLines(item.diff_preview).slice(0, 14)) {
          diffBox.appendChild(mk('div', `diff-line diff-${dl.kind}`, dl.text));
        }
        li.appendChild(diffBox);
      }
      activityList.appendChild(li);
    }
  };

  const syncCustomSkinButton = () => setHid('btn-clear-custom-skin', !localStorage.getItem(CUSTOM_SKIN_KEY));
  const updateTunnelSubBoxes = (kind: TunnelKind) => { for (const k of ['ngrok', 'cloudflare', 'custom']) setHid(`box-${k}`, kind !== k); };

  const renderSnapshot = (snap: AppStateSnapshot) => {
    currentSnap = snap;
    const cfg = snap.config;
    applyTheme(snap.theme);
    renderTunnelStatus(snap.tunnel_state, snap.kill_switched, snap);

    setTxt('ws-name', basenameOf(cfg.active_workspace));
    setTxt('ws-path', cfg.active_workspace ?? '未选择工作文件夹');
    const setPill = (el: HTMLElement | null, on: boolean, a: string, b: string, cls: string) => {
      if (!el) return; el.textContent = on ? a : b; el.setAttribute('aria-pressed', String(on)); el.classList.toggle(cls, on);
    };
    setPill(btnWsTrust, Boolean(snap.workspace_trusted), '免审', '护航', 'is-tr');
    setPill(btnWsReadonly, snap.active_workspace_readonly, '只读', '读写', 'is-ro');

    if (wsSelectMenu) {
      wsSelectMenu.replaceChildren();
      for (const bm of cfg.recent_workspaces) {
        const isCur = bm.path === cfg.active_workspace;
        const btn = mk('button', `ws-menu-item${isCur ? ' active' : ''}`);
        const top = mk('div', 'ws-menu-top');
        top.append(mk('span', 'ws-menu-name', `${basenameOf(bm.path)}${bm.read_only ? ' · 只读' : ''}`), mk('small', undefined, isCur ? '✓ 当前' : ''));
        btn.append(top, mk('span', 'ws-menu-path', bm.path));
        btn.addEventListener('click', () => {
          closeMenus();
          if (isCur) return;
          void ipc.switchWorkspace(bm.path, false).then(async (res) => {
            if (await completeWorkspaceSwitch(res, bm.path, ipc.switchWorkspace, confirmJobSwitch)) { showToast('工作区已切换'); await refreshState(); }
          }).catch(failMsg('切换失败'));
        });
        wsSelectMenu.appendChild(btn);
      }
      const addBtn = mk('button', 'ws-menu-add', '+ 选择其他工作文件夹…');
      addBtn.addEventListener('click', () => { closeMenus(); $('btn-pick-ws')?.click(); });
      wsSelectMenu.appendChild(addBtn);
    }

    setHid('legacy-banner', snap.has_ngrok_token && snap.tunnel_state.phase === 'Online');
    $$<HTMLInputElement>('input[name="tunnel"]').forEach((r) => { r.checked = r.value === cfg.tunnel_kind; });
    $$<HTMLButtonElement>('.ch-pill,.ch-menu-item').forEach((b) => b.classList.toggle('active', b.dataset.ch === cfg.tunnel_kind));
    setTxt('channel-guide', CH_META.find((m) => m[0] === cfg.tunnel_kind)?.[3] ?? '');
    updateTunnelSubBoxes(cfg.tunnel_kind);

    if (inputNgrokToken) inputNgrokToken.placeholder = snap.has_ngrok_token ? '已保存（更换才填）' : '粘贴 ngrok Authtoken';
    if (inputNgrokDomain && !domainDirty) inputNgrokDomain.value = cfg.ngrok_domain ?? '';
    if (selProxyMode && typeof cfg.proxy_mode === 'string') selProxyMode.value = cfg.proxy_mode;
    setChk(chkCfNamed, cfg.cf_named_tunnel);
    setHid('cf-token-row', !cfg.cf_named_tunnel);
    if (inputCfToken) inputCfToken.placeholder = snap.has_cf_token ? '已保存' : 'Cloudflare Token';
    if (inputCustomUrl && !customUrlDirty) inputCustomUrl.value = cfg.custom_tunnel_url ?? '';
    if (inputCustomCfg && !customCfgDirty) inputCustomCfg.value = cfg.custom_tunnel_config ?? '';

    const activeSkin = cfg.skin || 'glass';
    $$<HTMLButtonElement>('.skin-card').forEach((c) => c.classList.toggle('active', c.dataset.skin === activeSkin));

    for (const [el, v] of [
      [optAutoRo, snap.auto_approve_readonly_cmds], [optAutoWrite, snap.auto_approve_normal_writes],
      [optAutoConnect, cfg.auto_connect], [optShowBall, cfg.show_ball],
      [optEdgePeek, cfg.stealth.edge_peek], [optHideFs, cfg.stealth.hide_fullscreen], [optStealth, cfg.stealth.capture_stealth],
    ] as const) setChk(el, v);

    setTxt('ver-label', snap.is_portable ? '灵桥小球 v2.0.0（便携版）' : '灵桥小球 v2.0.0');

    const oauthList = $('oauth-client-list');
    if (oauthList) {
      oauthList.replaceChildren();
      for (const client of snap.oauth_clients) {
        const li = mk('li', 'row-between');
        const revBtn = mk('button', 'micro-btn', '吊销');
        revBtn.type = 'button';
        revBtn.addEventListener('click', () => { void ipc.revokeOAuthClient(client.client_id).then(refreshState).catch(fail); });
        li.append(mk('span', 'small', `${client.name} (${client.read_only ? '只读' : '读写'})`), revBtn);
        oauthList.appendChild(li);
      }
    }

    if (snap.needs_reauth_notice && !reauthNoticed) { reauthNoticed = true; showToast('凭证已刷新，请重新复制 MCP 地址'); }
    renderActivities(snap.recent_activities);
    syncCustomSkinButton();
    const wsChanged = snap.active_workspace_id !== rulesLoader.getLoadedWsId();
    rulesLoader.invalidateForWorkspace(snap.active_workspace_id);
    if (wsChanged) {
      rulesDirty = false;
      syncRulesSaveBtn();
      if (currentView === 'rules') void rulesLoader.load(false);
    }
  };

  const commitSnapshot = (snap: AppStateSnapshot) => { stateReqSeq += 1; renderSnapshot(snap); };
  const refreshState = async () => { const seq = ++stateReqSeq; const snap = await ipc.getAppState(); if (seq === stateReqSeq) renderSnapshot(snap); };
  const refreshLogs = async () => {
    if (!rawLogBox) return;
    try { const lines = await ipc.getRecentLogs(); rawLogBox.textContent = lines.length > 0 ? lines.join('\n') : '暂无运行日志'; rawLogBox.scrollTop = rawLogBox.scrollHeight; }
    catch (e) { rawLogBox.textContent = `加载日志失败：${formatIpcError(e)}`; }
  };

  const activeMcpUrl = () => currentSnap?.mcp_endpoint_url || currentSnap?.mcp_local_url || '';
  const copyTextWithToast = (text: string, okMsg: string, warnLocal = true) => {
    if (!text) return showToast('MCP 地址尚未就绪');
    const suffix = warnLocal && isLocalFallbackState(currentSnap) ? '（本机地址，点「启动」才有公网）' : '';
    void navigator.clipboard.writeText(text).then(() => showToast(`${okMsg}${suffix}`)).catch(() => showToast('剪贴板写入失败'));
  };

  $$<HTMLButtonElement>('.tab[data-period]').forEach((btn, idx) => {
    btn.addEventListener('click', () => {
      const period = btn.dataset.period as PeriodScope | undefined;
      if (!period || !PERIOD_SCOPES.includes(period)) return;
      currentPeriod = period;
      tabsNav?.style.setProperty('--period-index', String(idx));
      $$<HTMLButtonElement>('.tab[data-period]').forEach((el) => el.classList.toggle('active', el.dataset.period === period));
      renderTokenStats();
    });
  });

  const bindMenu = (btnId: string, menu: HTMLElement | null, btn?: HTMLElement | null, checkEmpty = false) => {
    on(btnId, 'click', (e) => {
      e.stopPropagation();
      if (!menu || (checkEmpty && menu.childElementCount === 0)) return;
      const h = !menu.hidden;
      closeMenus();
      menu.hidden = h;
      btn?.setAttribute('aria-expanded', String(!h));
    });
  };
  on('btn-close-panel', 'click', () => { closeMenus(); void ipc.hideMainWindow().catch(() => {}); });
  on('hero-open-tokens', 'click', () => selectView('tokens'));
  on('btn-goto-tokens', 'click', () => selectView('tokens'));
  on('btn-goto-activity', 'click', () => selectView('activity'));
  $$<HTMLButtonElement>('[data-back-home]').forEach((b) => b.addEventListener('click', () => selectView('overview')));
  bindMenu('status-latency-pill', chQuickMenu, statusPillBtn);
  on('btn-copy-mcp', 'click', () => copyTextWithToast(activeMcpUrl(), '已复制完整 MCP 地址'));
  bindMenu('btn-copy-menu', copyPresetMenu, btnCopyMenu);

  $$<HTMLButtonElement>('.copy-preset-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      const mode = btn.dataset.copyMode as McpCopyMode | undefined;
      closeMenus();
      if (!mode) return;
      const url = activeMcpUrl();
      if (!url) return showToast('请先等待本机端点就绪');
      const payload = buildUniversalCopyPayload(mode, url);
      if (!payload.text) return showToast('当前地址中未包含访问令牌');
      copyTextWithToast(payload.text, `已复制${payload.label}`, mode !== 'token');
    });
  });

  on('btn-quick-oauth', 'click', () => {
    closeMenus();
    void ipc.startOAuthPairing(300).then((r) => {
      setTxt('oauth-pin-badge', `PIN: ${r.pin} (${r.expires_in_secs}s)`);
      setHid('oauth-pin-badge', false);
      const ep = splitMcpEndpointAndToken(activeMcpUrl()).endpoint;
      if (ep) void navigator.clipboard.writeText(ep).catch(() => {});
      showToast(`OAuth 配对码 ${r.pin}（5分钟有效，已复制 /mcp 地址）`);
    }).catch(failMsg('开启配对失败'));
  });
  on('btn-tunnel-toggle', 'click', () => {
    if (!btnTunnelToggle) return;
    btnTunnelToggle.disabled = true;
    const p = btnTunnelToggle.dataset.busy === '1'
      ? ipc.stopTunnel().then(refreshState).then(() => showToast('已停止通道')).catch(fail)
      : ipc.startTunnel((document.querySelector<HTMLInputElement>('input[name="tunnel"]:checked')?.value as TunnelKind) ?? currentSnap?.config.tunnel_kind ?? 'ngrok')
          .then(async (ts) => { await refreshState(); if (ts.phase === 'Online') copyTextWithToast(activeMcpUrl(), '通道上线并已复制 MCP URL', false); })
          .catch(failMsg('启动失败'));
    void p.finally(() => { btnTunnelToggle.disabled = false; });
  });
  on('btn-kill-switch', 'click', () => {
    const k = Boolean(currentSnap?.kill_switched);
    void (k ? ipc.releaseKillSwitch() : ipc.triggerKillSwitch()).then(refreshState).then(() => showToast(k ? '已解除熔断' : '已熔断保护')).catch(fail);
  });
  bindMenu('ws-select-trigger', wsSelectMenu, undefined, true);
  on('btn-pick-ws', 'click', () => void ipc.pickWorkspaceFolder().then(async (r) => {
    if (await completeWorkspaceSwitch(r, null, ipc.switchWorkspace, confirmJobSwitch)) { showToast('已切换工作文件夹'); await refreshState(); }
  }).catch(failMsg('选择目录失败')));
  on('btn-open-ws', 'click', () => void ipc.openPathInExplorer('workspace').catch(fail));
  on('btn-ws-trust', 'click', () => void ipc.setWorkspaceTrust(!(currentSnap?.workspace_trusted ?? false)).then((ok) => { showToast(ok ? '已开启免审（红线仍弹窗）' : '已恢复审批护航'); return refreshState(); }).catch(fail));
  on('btn-ws-readonly', 'click', () => { const n = !(currentSnap?.active_workspace_readonly ?? false); void ipc.toggleWorkspaceReadonly(n).then(() => { showToast(n ? '已锁定只读' : '已恢复读写'); return refreshState(); }).catch(fail); });
  bindMenu('btn-view-switcher', viewSwitcherMenu, btnViewSwitcher);
  $$<HTMLButtonElement>('.view-menu-item[data-view]').forEach((el) => el.addEventListener('click', () => { const v = el.dataset.view as PanelView | undefined; if (v && PANEL_VIEWS.includes(v)) selectView(v); }));
  on('btn-settings-drawer', 'click', () => { closeMenus(); if (settingsDrawer) settingsDrawer.hidden = !settingsDrawer.hidden; });
  on('btn-close-drawer', 'click', () => { if (settingsDrawer) settingsDrawer.hidden = true; });
  on('btn-open-tunnel-settings', 'click', () => { if (settingsDrawer) settingsDrawer.hidden = false; $('tunnel-config-sec')?.scrollIntoView({ behavior: 'smooth' }); });
  document.addEventListener('click', closeMenus);
  addEventListener('blur', closeMenus);
  document.querySelector('.titlebar')?.addEventListener('pointerdown', closeMenus);
  addEventListener('keydown', (e) => { if (e.key === 'Escape') { closeMenus(); if (settingsDrawer) settingsDrawer.hidden = true; } });

  const presetsGrid = $('ignore-presets-grid');
  if (presetsGrid) {
    for (const pat of ['node_modules/', 'target/', 'dist/', '.git/', '.venv/', '*.log', '*.sqlite', 'secrets/']) {
      const lbl = mk('label', 'preset-chip'), cb = mk('input', 'ignore-preset-cb');
      cb.type = 'checkbox'; cb.value = pat;
      cb.addEventListener('change', () => { if (rulesIgnoreInput) rulesIgnoreInput.value = toggleIgnorePresetText(rulesIgnoreInput.value, cb.value, cb.checked); rulesDirty = true; syncRulesSaveBtn(); });
      lbl.append(cb, mk('span', undefined, pat));
      presetsGrid.appendChild(lbl);
    }
  }
  rulesIgnoreInput?.addEventListener('input', () => { rulesDirty = true; syncRulePresetCheckboxes(); syncRulesSaveBtn(); });
  rulesMdInput?.addEventListener('input', () => { rulesDirty = true; syncRulesSaveBtn(); });
  on('btn-save-rules', 'click', () => {
    if (!btnSaveRules || btnSaveRules.disabled) return;
    btnSaveRules.disabled = true;
    void rulesLoader.save(rulesIgnoreInput?.value ?? '', rulesMdInput?.value ?? '').then((p) => { if (p) showToast('已保存项目规矩'); }).catch(failMsg('保存失败')).finally(syncRulesSaveBtn);
  });

  const saveCfg = (p: Parameters<typeof ipc.saveSettings>[0], msg?: string) =>
    void ipc.saveSettings(p).then((s) => { commitSnapshot(s); if (msg) showToast(msg); }).catch(fail);
  $$<HTMLButtonElement>('[data-theme-choice]').forEach((b) => {
    b.addEventListener('click', () => {
      const t = (b.dataset.themeChoice || 'dark') as ThemeMode;
      applyTheme(t);
      saveCfg({ theme: t });
    });
  });

  const skinGrid = $('skin-grid');
  if (skinGrid) {
    for (const [id, name] of [
      ['bridge', '彗星极光环'], ['plasma', '特斯拉离子球'], ['galaxy', '球内微缩星河'],
      ['glass', '琉璃液珠球'], ['caustic', '水波光学焦散'], ['light', '量子钛金虹彩'],
    ] as const) {
      const card = mk('button', 'skin-card');
      card.dataset.skin = id;
      card.append(mk('span', `skin-orb orb-p-${id}`), mk('span', 'skin-name', name));
      card.addEventListener('click', () => { localStorage.removeItem(CUSTOM_SKIN_KEY); syncCustomSkinButton(); saveCfg({ skin: id }, `已切换「${name}」`); });
      skinGrid.appendChild(card);
    }
  }
  on('btn-clear-custom-skin', 'click', () => { localStorage.removeItem(CUSTOM_SKIN_KEY); syncCustomSkinButton(); void ipc.clearBallCustomSkin().catch(() => {}); showToast('已恢复内置皮肤'); });

  const needsCreds = (k: TunnelKind): boolean => {
    if (!currentSnap) return false;
    if (k === 'ngrok') return !currentSnap.has_ngrok_token;
    if (k === 'cloudflare') return currentSnap.config.cf_named_tunnel && (!currentSnap.has_cf_token || !currentSnap.config.custom_tunnel_url);
    return k === 'custom' && !currentSnap.config.custom_tunnel_url;
  };
  const selectTunnelKind = (kind: TunnelKind, autoReconnect = true) => {
    closeMenus();
    updateTunnelSubBoxes(kind);
    const lbl = CH_META.find((m) => m[0] === kind)?.[1] ?? kind;
    if (needsCreds(kind)) {
      void ipc.saveSettings({ tunnel_kind: kind }).then((s) => { commitSnapshot(s); if (settingsDrawer) settingsDrawer.hidden = false; $('tunnel-config-sec')?.scrollIntoView({ behavior: 'smooth' }); showToast(`请先填写 ${lbl} 凭证`); }).catch(fail);
      return;
    }
    if (autoReconnect && btnTunnelToggle?.dataset.busy === '1' && currentSnap?.active_tunnel_kind !== kind) {
      btnTunnelToggle.disabled = true;
      showToast(`正在热切至 ${lbl}…`);
      void ipc.startTunnel(kind).then(async (ts) => { await refreshState(); if (ts.phase === 'Online') copyTextWithToast(activeMcpUrl(), `已切至 ${lbl} 并复制地址`, false); }).catch(failMsg('切换失败')).finally(() => { btnTunnelToggle.disabled = false; });
      return;
    }
    saveCfg({ tunnel_kind: kind }, `已选 ${lbl}，点「启动」即连`);
  };
  $$<HTMLInputElement>('input[name="tunnel"]').forEach((r) => r.addEventListener('change', () => { if (r.checked) selectTunnelKind(r.value as TunnelKind, false); }));
  const chPills = $('ch-pills');
  for (const [k, label, desc] of CH_META) {
    if (chPills) { const b = mk('button', 'ch-pill', label); b.dataset.ch = k; b.addEventListener('click', () => selectTunnelKind(k, true)); chPills.appendChild(b); }
    if (chQuickMenu) { const m = mk('button', 'ch-menu-item'); m.dataset.ch = k; m.append(mk('span', undefined, label), mk('small', undefined, desc)); m.addEventListener('click', () => selectTunnelKind(k, true)); chQuickMenu.appendChild(m); }
  }

  on('btn-save-ngrok', 'click', () => {
    saveCfg({ tunnel_kind: 'ngrok', ngrok_authtoken: inputNgrokToken?.value.trim() || null, ngrok_domain: inputNgrokDomain?.value.trim() ?? '', proxy_mode: (selProxyMode?.value ?? 'auto') as 'auto' | 'direct' | 'system' }, 'ngrok 已保存');
    if (inputNgrokToken) inputNgrokToken.value = ''; domainDirty = false;
  });
  chkCfNamed?.addEventListener('change', () => { setHid('cf-token-row', !chkCfNamed.checked); saveCfg({ cf_named_tunnel: chkCfNamed.checked }); });
  on('btn-save-cf', 'click', () => { saveCfg({ tunnel_kind: 'cloudflare', cf_named_tunnel: chkCfNamed?.checked ?? true, cloudflare_token: inputCfToken?.value.trim() || null }, 'Cloudflare 已保存'); if (inputCfToken) inputCfToken.value = ''; });
  on('btn-save-custom', 'click', () => { saveCfg({ tunnel_kind: 'custom', custom_tunnel_url: inputCustomUrl?.value.trim() ?? '', custom_tunnel_config: inputCustomCfg?.value.trim() ?? '' }, '自建中转已保存'); customUrlDirty = customCfgDirty = false; });

  on('btn-import-legacy', 'click', () => void ipc.applyLegacyImport().then((o) => {
    domainDirty = false; commitSnapshot(o.snapshot);
    const p = [o.workspace_applied && '目录', o.tunnel_applied && '隧道', o.secrets_imported && '凭证'].filter(Boolean);
    const msg = p.length ? `已导入：${p.join('、')}` : '未发现需覆盖项';
    setTxt('legacy-preview', msg); showToast(msg);
  }).catch(failMsg('导入失败')));
  on('btn-run-diag', 'click', () => {
    if (diagOutput) { diagOutput.hidden = false; diagOutput.textContent = '检测代理与 443 连通性…'; }
    void ipc.runNetDiag().then((r) => {
      lastClashRules = r.suggested_clash_rules;
      if (diagOutput) { diagOutput.hidden = false; diagOutput.textContent = [`代理：${r.system_proxy ?? '无'}`, `Fake-IP：${r.clash_fake_ip_detected ? '命中' : '未命中'}`, `443 直连：${r.tcp_443_direct_ms ?? '-'}ms ｜ 代理：${r.tcp_443_proxy_ms ?? '-'}ms`, lastClashRules].filter(Boolean).join('\n'); }
      if (btnCopyClash) btnCopyClash.hidden = !lastClashRules;
    }).catch(fail);
  });
  on('btn-copy-clash', 'click', () => { if (lastClashRules) copyTextWithToast(lastClashRules, '已复制 Clash DIRECT', false); });
  for (const m of [5, 15] as const) on(`btn-undo-${m}m`, 'click', () => void ipc.undoCheckpoint(undefined, m).then((l) => { showToast(`已撤回 ${l.length} 项改动`); return refreshState(); }).catch(fail));
  logDetails?.addEventListener('toggle', () => { if (logDetails.open) void refreshLogs(); });
  on('btn-refresh-logs', 'click', () => void refreshLogs());
  for (const [el, k] of [[optAutoRo, 'auto_approve_readonly_cmds'], [optAutoWrite, 'auto_approve_normal_writes'], [optAutoConnect, 'auto_connect'], [optShowBall, 'show_ball']] as const)
    el?.addEventListener('change', () => saveCfg({ [k]: el.checked }));
  optAutostart?.addEventListener('change', () => void ipc.setAutostart(optAutostart.checked).then((en) => { optAutostart.checked = en; showToast(en ? '已开启自启' : '已关闭自启'); }).catch(fail));
  const syncStealth = () => void ipc.setBallStealthOptions({ edge_peek: optEdgePeek?.checked ?? false, hide_fullscreen: optHideFs?.checked ?? true, capture_stealth: optStealth?.checked ?? false }).catch(fail);
  for (const el of [optEdgePeek, optHideFs, optStealth]) el?.addEventListener('change', syncStealth);
  on('btn-start-oauth', 'click', () => void ipc.startOAuthPairing(300).then((r) => { setTxt('oauth-pin-badge', `PIN: ${r.pin} (${r.expires_in_secs}s)`); setHid('oauth-pin-badge', false); }).catch(fail));
  on('link-open-log', 'click', (e) => { e.preventDefault(); void ipc.openPathInExplorer('logs').catch(fail); });
  on('link-reset-token', 'click', (e) => { e.preventDefault(); if (confirm('重置后旧 MCP 地址立刻失效，确定继续？')) void ipc.resetMcpToken().then((s) => { commitSnapshot(s); showToast('MCP 令牌已重置'); }).catch(fail); });
  on('link-quit', 'click', (e) => { e.preventDefault(); void ipc.quitApp(); });

  const q = (p: Promise<unknown>) => { void p.catch(() => {}); };
  addEventListener('storage', (e) => { if (e.key === CUSTOM_SKIN_KEY) syncCustomSkinButton(); });
  void listenEvent<string>(TAURI_EVENTS.BALL_CUSTOM_SKIN, () => syncCustomSkinButton());
  void listenEvent<BallStateEvent>(TAURI_EVENTS.BALL_STATE, (ev) => {
    if (currentSnap && (currentSnap.kill_switched !== ev.kill_switched || currentSnap.config.skin !== ev.skin || (ev.workspace_trusted !== undefined && Boolean(currentSnap.workspace_trusted) !== ev.workspace_trusted))) {
      currentSnap.kill_switched = ev.kill_switched;
      currentSnap.config.skin = ev.skin;
      if (ev.workspace_trusted !== undefined) currentSnap.workspace_trusted = ev.workspace_trusted;
      renderTunnelStatus(currentSnap.tunnel_state, ev.kill_switched, currentSnap);
      q(refreshState());
    }
  });
  void listenEvent<TokenStatsSnapshot>(TAURI_EVENTS.TOKEN_STATS, (stats) => { currentStats = stats; renderTokenStats(); });
  void listenEvent<TunnelState>(TAURI_EVENTS.TUNNEL_STATE, (st) => {
    if (currentSnap) { currentSnap.tunnel_state = st; renderTunnelStatus(st, currentSnap.kill_switched, currentSnap); }
    q(refreshState());
  });
  void listenEvent<ActivityEvent>(TAURI_EVENTS.ACTIVITY_EVENT, () => q(refreshState()));
  void listenEvent<string>(TAURI_EVENTS.WORKSPACE_CHANGED, () => q(refreshState()));

  syncViewIcon('overview');
  renderTokenStats();
  void Promise.allSettled([
    refreshState(),
    ipc.getTokenStats().then((stats) => { currentStats = stats; renderTokenStats(); }),
    ipc.getAutostart().then((en) => { if (optAutostart) optAutostart.checked = en; }),
  ]);
}

if (typeof document !== 'undefined') {
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', initPanelUi);
  else initPanelUi();
}
