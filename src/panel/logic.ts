import { parseDateKeyUtcMs } from '../shared/analytics.ts';
import {
  DEFAULT_HOME_MODULE_PREFS,
  type ActivityEvent,
  type ActivitySessionGroup,
  type AppStateSnapshot,
  type CheckpointSummary,
  type CurrencyCode,
  type DailyUsageBucket,
  type HomeModuleId,
  type HomeModulePref,
  type MonitorSnapshot,
  type RemoteConfigState,
  type SwitchWorkspaceOutcome,
  type TokenHeatmapDay,
  type TunnelState,
  type UsagePeriodKey,
  type WindowBehavior,
  type WorkspaceRulesPayload,
} from '../shared/ipc.ts';
import {
  finiteNumber,
  formatActivityTime,
  formatCompactTokens,
  formatMoneyFromUsd,
  HOME_MODULE_META,
  normalizeHomeModules,
  normalizeListQuery,
} from '../shared/format.ts';
import { parseUnifiedDiffLines } from '../shared/diff.ts';

export { parseUnifiedDiffLines, formatCompactTokens, formatActivityTime };
export type { DiffLine } from '../shared/diff.ts';

export const PERIOD_SCOPES: ReadonlyArray<UsagePeriodKey> = ['today', 'last7d', 'last30d', 'all'];
export const PANEL_VIEWS = ['overview', 'limits', 'clients', 'heatmap', 'sessions'] as const;
export type McpCopyMode = 'url' | 'json' | 'cherry' | 'header' | 'endpoint' | 'token';

const MONTHS = ['1月', '2月', '3月', '4月', '5月', '6月', '7月', '8月', '9月', '10月', '11月', '12月'] as const;

export function formatHeroTokens(n: number): string {
  return !Number.isFinite(n) || n <= 0 ? '0' : Math.round(n).toLocaleString('en-US');
}

export function splitMcpEndpointAndToken(fullUrl: string): { endpoint: string; token: string } {
  const t = fullUrl.trim().replace(/\/+$/, '');
  const i = t.lastIndexOf('/mcp/');
  return i === -1 ? { endpoint: t, token: '' } : { endpoint: t.slice(0, i + 4), token: t.slice(i + 5) };
}

export function buildMcpConfigSnippet(url: string): string {
  return JSON.stringify({ mcpServers: { axon: { url: url.trim() } } }, null, 2);
}

export function isLocalFallbackState(
  s: { config: { tunnel_kind: string }; tunnel_state: { phase: string } } | null,
): boolean {
  return Boolean(s && s.config.tunnel_kind !== 'none' && s.tunnel_state.phase !== 'Online');
}

export function buildUniversalCopyPayload(mode: McpCopyMode, fullUrl: string): { text: string; label: string } {
  const { endpoint, token } = splitMcpEndpointAndToken(fullUrl);
  if (mode === 'json') return { text: buildMcpConfigSnippet(fullUrl), label: 'Cursor / 通用 JSON 配置' };
  if (mode === 'cherry') {
    return {
      text: JSON.stringify({ mcpServers: { axon: { type: 'streamableHttp', url: fullUrl.trim() } } }, null, 2),
      label: 'Cherry / VS Code 配置',
    };
  }
  if (mode === 'header') {
    return {
      text: token
        ? JSON.stringify({ mcpServers: { axon: { url: endpoint, headers: { Authorization: `Bearer ${token}` } } } }, null, 2)
        : '',
      label: '高级验证请求头配置',
    };
  }
  if (mode === 'endpoint') return { text: endpoint, label: '连接接口地址' };
  if (mode === 'token') return { text: token, label: '连接密码' };
  return { text: fullUrl.trim(), label: '完整连接地址' };
}

export function formatCloudConnectedBanner(wsName?: string | null): string {
  const name = (wsName ?? '').trim() || '当前文件夹';
  return `已连上 · 刚刚看了『${name}』`;
}

export function countUndoableCheckpoints(
  items: ReadonlyArray<Pick<ActivityEvent, 'ts_unix_ms' | 'checkpoint_id'>>,
  nowMs = Date.now(),
  undoneIds?: ReadonlySet<string>,
): { m5: number; m15: number } {
  let m5 = 0;
  let m15 = 0;
  for (const it of items) {
    if (!it.checkpoint_id || undoneIds?.has(it.checkpoint_id)) continue;
    const age = Math.max(0, nowMs - it.ts_unix_ms);
    if (age <= 900_000) {
      m15 += 1;
      if (age <= 300_000) m5 += 1;
    }
  }
  return { m5, m15 };
}

export function countUndoableFromDiskCheckpoints(
  checkpoints: ReadonlyArray<Pick<CheckpointSummary, 'ts_unix_secs' | 'undone'>>,
  nowMs = Date.now(),
): { m5: number; m15: number } {
  let m5 = 0;
  let m15 = 0;
  for (const cp of checkpoints) {
    if (cp.undone) continue;
    const age = Math.max(0, nowMs - cp.ts_unix_secs * 1000);
    if (age <= 900_000) {
      m15 += 1;
      if (age <= 300_000) m5 += 1;
    }
  }
  return { m5, m15 };
}

export function countCombinedUndoableCheckpoints(
  rawEvents: ReadonlyArray<Pick<ActivityEvent, 'ts_unix_ms' | 'checkpoint_id'>>,
  diskCheckpoints: ReadonlyArray<Pick<CheckpointSummary, 'id' | 'ts_unix_secs' | 'undone'>>,
  nowMs = Date.now(),
): { m5: number; m15: number } {
  const undoneIds = new Set<string>();
  for (const cp of diskCheckpoints) {
    if (cp.undone) undoneIds.add(cp.id);
  }
  const seen = new Set<string>();
  let m5 = 0;
  let m15 = 0;
  for (const ev of rawEvents) {
    const id = ev.checkpoint_id;
    if (!id || undoneIds.has(id) || seen.has(id)) continue;
    seen.add(id);
    const age = Math.max(0, nowMs - ev.ts_unix_ms);
    if (age <= 900_000) {
      m15 += 1;
      if (age <= 300_000) m5 += 1;
    }
  }
  for (const cp of diskCheckpoints) {
    if (cp.undone || seen.has(cp.id)) continue;
    seen.add(cp.id);
    const age = Math.max(0, nowMs - cp.ts_unix_secs * 1000);
    if (age <= 900_000) {
      m15 += 1;
      if (age <= 300_000) m5 += 1;
    }
  }
  return { m5, m15 };
}

export function selectDiskFallbackCheckpoints(
  checkpoints: ReadonlyArray<CheckpointSummary>,
  coveredIds: ReadonlySet<string>,
): CheckpointSummary[] {
  return checkpoints.filter((cp) => !coveredIds.has(cp.id));
}

export interface HeatmapCell {
  col: number;
  row: number;
  level: 0 | 1 | 2 | 3 | 4;
  date: string;
  tokens: number;
  costUsd: number;
  saved: number;
  calls: number;
}

export interface HeatmapModel {
  cells: HeatmapCell[];
  months: Array<{ col: number; label: string }>;
  activeDays: number;
}

export function buildHeatmapModel(
  days: ReadonlyArray<TokenHeatmapDay | DailyUsageBucket>,
  cols = 22,
  today?: { date: string; tokens: number; costUsd: number; calls: number },
): HeatmapModel {
  const totalSlots = cols * 7;
  const byDate = new Map<string, { tokens: number; costUsd: number; saved: number; calls: number }>();
  let latestDateKey = '';

  const liveDate = today && today.date.length === 10 && parseDateKeyUtcMs(today.date) !== null ? today.date : '';
  const nonnegative = (v: unknown) => Math.max(0, finiteNumber(v, 0));
  for (const raw of days) {
    if (raw?.date?.length !== 10 || parseDateKeyUtcMs(raw.date) === null || (liveDate && raw.date > liveDate)) continue;
    const tokens = nonnegative('total_tokens' in raw ? raw.total_tokens : raw.tokens);
    const costUsd = nonnegative('cost_usd' in raw ? raw.cost_usd : 0);
    const saved = nonnegative('saved_tokens' in raw ? raw.saved_tokens : 0);
    const calls = nonnegative('message_count' in raw ? raw.message_count : raw.calls);
    const prev = byDate.get(raw.date);
    if (prev) {
      prev.tokens += tokens;
      prev.costUsd += costUsd;
      prev.saved += saved;
      prev.calls += calls;
    } else {
      byDate.set(raw.date, { tokens, costUsd, saved, calls });
    }
    if (!latestDateKey || raw.date > latestDateKey) latestDateKey = raw.date;
  }

  // Today's snapshot overlaps the daily scan. Never add the two totals together.
  if (today && liveDate) {
    const existing = byDate.get(liveDate);
    byDate.set(liveDate, {
      tokens: Math.max(existing?.tokens ?? 0, nonnegative(today.tokens)),
      costUsd: Math.max(existing?.costUsd ?? 0, nonnegative(today.costUsd)),
      calls: Math.max(existing?.calls ?? 0, nonnegative(today.calls)),
      saved: existing?.saved ?? 0,
    });
    latestDateKey = liveDate;
  }
  let anchor = new Date();
  if (latestDateKey) {
    const [yy, mm, dd] = latestDateKey.split('-').map(Number);
    if (yy && mm && dd) anchor = new Date(yy, mm - 1, dd);
  }

  const normalizedDays: Array<{ date: string; tokens: number; costUsd: number; saved: number; calls: number }> = [];
  for (let i = totalSlots - 1; i >= 0; i -= 1) {
    const d = new Date(anchor.getFullYear(), anchor.getMonth(), anchor.getDate() - i);
    const iso = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
    const hit = byDate.get(iso);
    normalizedDays.push({
      date: iso,
      tokens: hit?.tokens ?? 0,
      costUsd: hit?.costUsd ?? 0,
      saved: hit?.saved ?? 0,
      calls: hit?.calls ?? 0,
    });
  }

  let maxTok = 0;
  let activeDays = 0;
  for (const d of normalizedDays) {
    const t = d.tokens > 0 ? d.tokens : 0;
    if (t > 0 || d.calls > 0 || d.costUsd > 0) activeDays += 1;
    if (t > maxTok) maxTok = t;
  }

  const cells: HeatmapCell[] = [];
  const months: Array<{ col: number; label: string }> = [];
  let lastMonth = -1;

  for (let idx = 0; idx < normalizedDays.length; idx += 1) {
    const col = Math.floor(idx / 7);
    const row = idx % 7;
    const d = normalizedDays[idx];
    const tok = d.tokens > 0 ? d.tokens : 0;
    const ratio = maxTok > 0 ? tok / maxTok : 0;
    const level: 0 | 1 | 2 | 3 | 4 = tok <= 0 ? (d.calls > 0 || d.costUsd > 0 ? 1 : 0) : ratio >= 0.72 ? 4 : ratio >= 0.42 ? 3 : ratio >= 0.16 ? 2 : 1;
    cells.push({
      col,
      row,
      level,
      date: d.date,
      tokens: tok,
      costUsd: d.costUsd,
      saved: d.saved,
      calls: d.calls,
    });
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

  const pts = points.map((p) => ({
    label: p.label || '—',
    tokens: Number.isFinite(p.tokens) && p.tokens > 0 ? p.tokens : 0,
  }));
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
  const match = (l: string) => {
    const t = l.trim();
    return Boolean(t) && !t.startsWith('#') && normalizeIgnorePattern(t) === norm;
  };
  if (!enabled) return clean(lines.filter((l) => !match(l)));
  if (lines.some(match)) return clean(lines);
  if (lines.length && !lines[lines.length - 1].trim()) lines.splice(lines.length - 1, 0, pattern);
  else lines.push(pattern);
  return clean(lines);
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
  if (!target) throw new Error('缺少目标文件夹路径');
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
  let reqSeq = 0;
  let loadedWsId = '';
  let loadingWsId = '';
  let inFlight: Promise<void> | null = null;
  const isCurrentWorkspace = (wsId: string): boolean => {
    const active = hooks.getActiveWorkspaceId();
    return !active || active === wsId;
  };
  const invalidateForWorkspace = (wsId: string): void => {
    if (loadingWsId && loadingWsId !== wsId) {
      reqSeq += 1;
      inFlight = null;
      loadingWsId = '';
    }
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
        if (seq === reqSeq) {
          inFlight = null;
          loadingWsId = '';
        }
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

const WINDOW_BEHAVIOR_CYCLE: ReadonlyArray<{
  mode: WindowBehavior;
  glyph: string;
  label: string;
  title: string;
}> = [
  { mode: 'topmost', glyph: '⇧', label: '置顶', title: '悬浮置顶（点击切普通窗口）' },
  { mode: 'normal', glyph: '▫', label: '普通', title: '普通窗口（点击切贴桌面）' },
  { mode: 'desktop', glyph: '⇩', label: '桌面', title: '贴桌面底层（点击切悬浮置顶）' },
];

export function nextWindowBehavior(current: WindowBehavior): WindowBehavior {
  if (current === 'topmost') return 'normal';
  if (current === 'normal') return 'desktop';
  return 'topmost';
}

export function getWindowBehaviorMeta(mode: WindowBehavior) {
  return WINDOW_BEHAVIOR_CYCLE.find((item) => item.mode === mode) ?? WINDOW_BEHAVIOR_CYCLE[1];
}

export function isMiniCardViewport(width: number, height: number, uiZoom = 100): boolean {
  const scale = Number.isFinite(uiZoom) && uiZoom > 0 ? uiZoom / 100 : 1;
  const physicalWidth = width * scale;
  const physicalHeight = height * scale;
  return (
    (Number.isFinite(physicalWidth) && physicalWidth > 0 && physicalWidth <= 300) ||
    (Number.isFinite(physicalHeight) && physicalHeight > 0 && physicalHeight <= 250)
  );
}

/** Rust backoff_delay_secs counts completed retries. The UI counts from one. */
export function tunnelRetryDelaySeconds(attempt: number): number {
  return [2, 5, 10][attempt - 1] ?? 30;
}

export function formatTunnelRetryStatus(state: TunnelState, countdownSec: number | null): string {
  if (state.phase !== 'DegradedReconnecting') return '';
  const suffix = countdownSec !== null && countdownSec > 0 ? ` · ${countdownSec}s 后重试` : '';
  return `断线重连 #${state.attempt}${suffix}：${state.reason}`;
}

export function groupActivitiesFallback(events: ReadonlyArray<ActivityEvent>, workspaceId: string): ActivitySessionGroup[] {
  if (!events.length) return [];
  const groups: ActivitySessionGroup[] = [];
  let current: ActivitySessionGroup | null = null;
  const sorted = [...events].sort((a, b) => b.ts_unix_ms - a.ts_unix_ms);
  for (const ev of sorted) {
    const ws = ev.workspace_id || workspaceId || 'default';
    if (!current || current.workspace_id !== ws || current.started_at_ms - ev.ts_unix_ms > 300_000) {
      current = {
        session_id: `local-${ev.id}`,
        workspace_id: ws,
        started_at_ms: ev.ts_unix_ms,
        ended_at_ms: ev.ts_unix_ms,
        total_steps: 0,
        mutating_steps: 0,
        failed_steps: 0,
        checkpoint_ids: [],
        files_touched: [],
        events: [],
      };
      groups.push(current);
    }
    current.events.push(ev);
    current.started_at_ms = Math.min(current.started_at_ms, ev.ts_unix_ms);
    current.ended_at_ms = Math.max(current.ended_at_ms, ev.ts_unix_ms);
    current.total_steps += 1;
    if (ev.checkpoint_id) {
      current.mutating_steps += 1;
      current.checkpoint_ids.push(ev.checkpoint_id);
    }
    if (ev.status === 'Failed' || ev.status === 'Denied') current.failed_steps += 1;
  }
  return groups;
}

export interface SettingsSearchItem {
  groupId: string;
  keywords: string;
}

export function computeSettingsSearchVisibility(
  query: string,
  groupItems: ReadonlyArray<SettingsSearchItem>,
): { hasQuery: boolean; matchedGroups: Set<string>; itemMatches: boolean[] } {
  const q = normalizeListQuery(query);
  if (!q) {
    return {
      hasQuery: false,
      matchedGroups: new Set(groupItems.map((item) => item.groupId)),
      itemMatches: groupItems.map(() => true),
    };
  }
  const matchedGroups = new Set<string>();
  const itemMatches = groupItems.map((item) => {
    const ok = item.keywords.toLocaleLowerCase().includes(q);
    if (ok) matchedGroups.add(item.groupId);
    return ok;
  });
  return { hasQuery: true, matchedGroups, itemMatches };
}

export function buildMiniCardViewModel(
  snapshot: MonitorSnapshot,
  period: UsagePeriodKey,
  currency: CurrencyCode,
): { tokens: string; cost: string; calls: number; clients: number } {
  const stats = snapshot.periods[period] ?? snapshot.periods.today;
  return {
    tokens: formatCompactTokens(stats.total_tokens),
    cost: formatMoneyFromUsd(stats.cost_usd, currency, snapshot.usd_to_cny),
    calls: stats.message_count,
    clients: stats.clients.length,
  };
}

export const LIMIT_PROVIDER_CATALOG: ReadonlyArray<{
  id: string;
  label: string;
  placeholder: string;
  needsBaseUrl?: boolean;
}> = [
  { id: 'claude', label: 'Claude (Anthropic)', placeholder: '登录凭证或连接密钥（优先自动读取本机）' },
  { id: 'codex', label: 'Codex (OpenAI)', placeholder: '登录凭证（默认自动读取 ~/.codex/auth.json）' },
  { id: 'antigravity', label: 'Antigravity', placeholder: '自动探测本地配额（可选填覆盖凭证）' },
  { id: 'cursor', label: 'Cursor', placeholder: '网页登录凭证（可选填）' },
  { id: 'copilot', label: 'GitHub Copilot', placeholder: 'GitHub 授权密钥 (gho_ / ghp_)' },
  { id: 'deepseek', label: 'DeepSeek', placeholder: 'DeepSeek 接口密钥 (sk-...)' },
  { id: 'minimax', label: 'MiniMax', placeholder: 'MiniMax 接口密钥或分组凭证' },
  { id: 'kimi', label: 'Kimi (Moonshot)', placeholder: 'Kimi 接口密钥或刷新凭证' },
  { id: 'zai', label: '智谱 GLM / Z.ai', placeholder: '智谱 GLM / Z.ai 接口密钥' },
  { id: 'openrouter', label: 'OpenRouter', placeholder: 'OpenRouter 接口密钥 (sk-or-...)' },
  { id: 'thirdparty', label: '第三方中转 API (NewAPI)', placeholder: '中转站接口密钥或访问凭证', needsBaseUrl: true },
];

export function isSafeHttpUrl(url: string | null | undefined): url is string {
  if (typeof url !== 'string') return false;
  const trimmed = url.trim();
  if (!trimmed || /[\s\u0000-\u001f\u007f]/.test(trimmed)) return false;
  try {
    const parsed = new URL(trimmed);
    if (parsed.username || parsed.password) return false;
    return Boolean(parsed.hostname) && (parsed.protocol === 'http:' || parsed.protocol === 'https:');
  } catch {
    return false;
  }
}

export function formatVersionBlockText(minVersion: string | null | undefined): string {
  const minStr = typeof minVersion === 'string' && minVersion.trim() ? `（最低要求 v${minVersion.trim()}）` : '';
  return `这个版本有严重问题，请下载新版${minStr}；已暂停连接云电脑，本机额度监控仍可正常使用`;
}

export function formatVersionUpdateText(latestVersion: string, releaseNotes?: string | null): string {
  const ver = latestVersion.trim();
  const rawNotes = typeof releaseNotes === 'string' ? releaseNotes.trim() : '';
  if (!rawNotes) return `发现新版本 v${ver}，建议更新以获得更稳连接体验`;
  const clipped = rawNotes.length > 90 ? `${rawNotes.slice(0, 90)}…` : rawNotes;
  return `发现新版本 v${ver}：${clipped}`;
}

export function shouldShowUpdateBanner(
  state: Pick<RemoteConfigState, 'force_blocked' | 'update_available' | 'latest_version'> | null | undefined,
  dismissedVersion: string | null | undefined,
): boolean {
  if (!state || state.force_blocked || !state.update_available) return false;
  const latest = state.latest_version?.trim();
  if (!latest) return false;
  return dismissedVersion?.trim() !== latest;
}

export const LIVE_PULSE_DECAY_MS = 25_000;
export const SNAPSHOT_RATE_DECAY_MS = 60_000;

export interface HeroRateDisplay {
  mode: 'live' | 'avg' | 'idle';
  label: string;
  text: string;
  title: string;
  liveRate: number;
}

export function resolveHeroRateDisplay(params: {
  snapshotRate: number;
  snapshotAtMs?: number;
  livePulseRate: number;
  livePulseAtMs: number;
  nowMs: number;
  period: UsagePeriodKey;
  totalTokens: number;
  activeDays: number;
  nowDate?: Date;
}): HeroRateDisplay {
  const snapAt = params.snapshotAtMs ?? 0;
  const snapFresh =
    Number.isFinite(params.snapshotRate) &&
    params.snapshotRate > 0 &&
    (snapAt <= 0 || params.nowMs - snapAt <= SNAPSHOT_RATE_DECAY_MS);
  const snapRate = snapFresh ? Math.round(params.snapshotRate) : 0;

  const pulseFresh =
    Number.isFinite(params.livePulseRate) &&
    params.livePulseRate > 0 &&
    params.livePulseAtMs > 0 &&
    params.nowMs - params.livePulseAtMs <= LIVE_PULSE_DECAY_MS;
  const pulseRate = pulseFresh ? Math.round(params.livePulseRate) : 0;

  const liveRate = Math.max(snapRate, pulseRate);
  if (liveRate > 0) {
    return {
      mode: 'live',
      label: '当前速率',
      text: `${formatCompactTokens(liveRate)} 字/分`,
      title: '实时输出速率（合并智枢 MCP、本机 AI 客户端与网页中继）',
      liveRate,
    };
  }

  const totalTokens = Number.isFinite(params.totalTokens) && params.totalTokens > 0
    ? params.totalTokens
    : 0;
  if (totalTokens > 0) {
    if (params.period === 'today') {
      const d = params.nowDate ?? new Date(params.nowMs);
      const elapsedMin = Math.max(1, d.getHours() * 60 + d.getMinutes() + (d.getSeconds() >= 30 ? 1 : 0));
      const avg = Math.round(totalTokens / elapsedMin);
      return {
        mode: 'avg',
        label: '今日均速',
        text: avg > 0 ? `${formatCompactTokens(avg)} 字/分` : '<1 字/分',
        title: '当前暂无实时流式输出，展示今日平均速率；有活跃调用时自动切回实时速率',
        liveRate: 0,
      };
    }
    const activeDays = Math.max(1, Math.round(params.activeDays || 0));
    const avg = Math.round(totalTokens / (activeDays * 1440));
    return {
      mode: 'avg',
      label: '周期均速',
      text: avg > 0 ? `${formatCompactTokens(avg)} 字/分` : '<1 字/分',
      title: '当前暂无实时流式输出，展示本周期活跃日均速；有活跃调用时自动切回实时速率',
      liveRate: 0,
    };
  }

  return {
    mode: 'idle',
    label: '当前速率',
    text: '空闲',
    title: '当前暂无活跃输出',
    liveRate: 0,
  };
}
