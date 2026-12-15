import { computeCacheHitRate, middleEllipsisModel } from '../shared/analytics.ts';
import { renderBrandIconHtml } from '../shared/brand_icons.ts';
import { formatCompactTokens, formatReadableMoneyFromUsd, getVendorLabel } from '../shared/format.ts';
import { renderIconHtml, type IconName } from '../shared/icons.ts';
import { extractErrorParts, formatIpcError, ipc, isTauriRuntime } from '../shared/ipc.ts';
import type {
  DiscoveredEndpoint,
  EndpointHealthResult,
  FingerprintBaseline,
  FingerprintCheckItem,
  FingerprintReport,
  ModelUsageItem,
  MonitorSnapshot,
  SavedRelayInfo,
  SpeedTestReport,
  SpeedWindowPoint,
} from '../shared/ipc.ts';
import { flashCopySuccess } from '../shared/ui_moments.ts';
import { escapeXml as x } from './charts.ts';

export interface FingerprintController {
  render: (snapshot: MonitorSnapshot) => void;
  prefillModel: (model: string, providerHint?: string) => void;
  ensureLoaded: () => Promise<void>;
  setViewActive?: (visible: boolean) => void;
  dispose?: () => void;
  debugGetActiveSavedRelayId?: () => string;
  debugSetActiveSavedRelayId?: (id: string) => void;
  debugSetTask?: (nextTask: 'verify' | 'speed') => void;
  debugGetTask?: () => 'verify' | 'speed';
}

type Proto = 'auto' | 'openai' | 'anthropic' | 'gemini';
type RunReq = { epId: string; protocol: Proto; base_url: string; api_key: string | null; model: string; savedRelayId?: string };
type BatchItem = { label: string; report?: FingerprintReport; error?: string; errorDetail?: string | null; req?: RunReq };

export function parseSmartRelayPaste(raw: string): { baseUrl?: string; apiKey?: string; protocol?: Proto } | null {
  const txt = raw.trim();
  if (!txt || (!txt.includes('\n') && !/\s/.test(txt))) return null;
  const urlMatch = txt.match(/https?:\/\/[^\s"'`，。；;,<>]+/i);
  const keyMatch = txt.match(/\b(sk-ant-[A-Za-z0-9_-]{12,}|sk-[A-Za-z0-9_-]{12,}|AIza[0-9A-Za-z_-]{20,}|sess-[A-Za-z0-9_-]{12,})\b/)
    ?? txt.match(/(?:api[_-]?key|token|密钥)\s*[:=：]\s*["']?([A-Za-z0-9._-]{12,})["']?/i);
  const baseUrl = urlMatch?.[0]?.replace(/[.,;:'")\]}]+$/, '');
  const apiKey = keyMatch?.[1] ?? keyMatch?.[0];
  if (!baseUrl && !apiKey) return null;
  let protocol: Proto | undefined;
  if (apiKey?.startsWith('sk-ant-') || /anthropic/i.test(baseUrl ?? '')) protocol = 'anthropic';
  else if (apiKey?.startsWith('AIza') || /googleapis\.com/i.test(baseUrl ?? '')) protocol = 'gemini';
  return { baseUrl, apiKey, protocol };
}

const VM: Record<string, [string, string]> = {
  verified: ['正品一致', 'ok'],
  collected: ['基线已采', 'ok'],
  drift: ['轻度漂移', 'warn'],
  warning: ['发现异常', 'warn'],
  mismatch: ['疑似替换', 'err'],
};
const CAP: Record<string, [string, string]> = {
  pass: ['正常', 'ok'],
  verified_signed: ['完整签名', 'ok'],
  present_unsigned: ['无签名', 'info'],
  degraded_text: ['文本退化', 'warn'],
  stripped: ['能力缺失', 'err'],
  not_applicable: ['不适用', 'muted'],
  error: ['异常', 'err'],
};
const SMOOTH_CLASS: Record<string, string> = {
  丝滑: 'ok',
  平稳: 'info',
  轻微抖动: 'warn',
  明显卡顿: 'err',
};
const EP_CID: Record<string, string> = {
  'local-claude-code': 'claude',
  'local-codex': 'codex',
  'local-zcode': 'zcode',
  'local-ollama': 'ollama',
  'local-lmstudio': 'lmstudio',
};
const protoOf = (m: string, p?: string): Proto =>
  /claude|anthropic/i.test(`${m} ${p ?? ''}`) ? 'anthropic' : /gemini|google/i.test(`${m} ${p ?? ''}`) ? 'gemini' : 'openai';
const urlOf = (p: string) =>
  p === 'anthropic' ? 'https://api.anthropic.com' : p === 'gemini' ? 'https://generativelanguage.googleapis.com' : 'https://api.openai.com/v1';
const B = (attr: string, txt: string, cls = '') => `<button class="dash-mini-btn${cls}" type="button" ${attr}>${txt}</button>`;
const T = (cls: string, txt: string, icon?: IconName) =>
  `<span class="fp-tg ${cls}">${icon ? renderIconHtml(icon, { size: 12 }) : ''}${x(txt)}</span>`;
const M = (k: string, v: string, s: string) => `<div class="fp-mt"><small>${k}</small><strong>${v}</strong><span>${s}</span></div>`;
const isLocalEngine = (e: DiscoveredEndpoint) => e.id === 'local-ollama' || e.id === 'local-lmstudio';
const VENDOR_LABEL_OVERRIDES: Record<string, string> = { zcode: 'ZCode' };
const vlabel = (id: string) => VENDOR_LABEL_OVERRIDES[id.trim().toLowerCase()] ?? getVendorLabel(id);

const UUID_PREFIX_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[^:]+:(.+)$/i;

function baseModelName(raw: string): string {
  const s = raw.trim();
  const colon = s.lastIndexOf(':');
  const noPrefix = colon >= 0 ? s.slice(colon + 1) : s;
  const slash = noPrefix.lastIndexOf('/');
  return (slash >= 0 ? noPrefix.slice(slash + 1) : noPrefix).trim().toLowerCase();
}

function prettyModelName(raw: string): { display: string; originTag: string | null } {
  const s = raw.trim();
  const uuid = UUID_PREFIX_RE.exec(s);
  if (uuid) return { display: uuid[1], originTag: '自定义渠道' };
  const prefix = /^([a-z0-9_-]{2,24}):(.+)$/i.exec(s);
  if (prefix) {
    const rest = prefix[2];
    const slash = rest.lastIndexOf('/');
    return { display: slash >= 0 ? rest.slice(slash + 1) : rest, originTag: `原标识 ${prefix[1]}:` };
  }
  const org = /^([^/:]+)\/(.+)$/.exec(s);
  if (org) return { display: org[2], originTag: `来源 ${org[1]}` };
  return { display: s, originTag: null };
}

function chk(
  id: string,
  group: string,
  title: string,
  expected: string,
  actual: string,
  detail: string,
  impact: string | null = null,
): FingerprintCheckItem {
  return { id, group, title, expected, actual, impact, detail };
}

export function buildStructuredVerifyChecks(r: FingerprintReport): {
  pass: FingerprintCheckItem[];
  issue: FingerprintCheckItem[];
  uncovered: FingerprintCheckItem[];
} {
  const pass: FingerprintCheckItem[] = [];
  const issue: FingerprintCheckItem[] = [];
  const uncovered: FingerprintCheckItem[] = [];

  if (Array.isArray(r.checks) && r.checks.length > 0) {
    for (const item of r.checks) {
      (item.group === 'pass' ? pass : item.group === 'issue' ? issue : uncovered).push(item);
    }
    return { pass, issue, uncovered };
  }

  const push = (item: FingerprintCheckItem) => (item.group === 'pass' ? pass : item.group === 'issue' ? issue : uncovered).push(item);

  push(
    r.metadata.model_echo_match
      ? chk('model-echo', 'pass', '模型回显一致性', r.metadata.requested_model, r.metadata.returned_model || r.metadata.requested_model, '返回模型标识一致')
      : chk('model-echo', 'issue', '模型回显不一致', r.metadata.requested_model, r.metadata.returned_model || '未回显', '返回与请求不一致，存在路由重写风险', '扣减可信度'),
  );
  push(
    r.metadata.prompt_injection_suspected
      ? chk('prompt-injection', 'issue', '隐藏提示词注入排查', '正常模板开销', `${r.tokenizer.hi_prompt_tokens ?? '—'} tokens（偏高）`, '极简探针输入开销异常偏高', '疑似暗塞提示词')
      : chk('prompt-injection', 'pass', '隐藏提示词注入排查', '无多余注入', `${r.tokenizer.hi_prompt_tokens ?? '—'} tokens`, '未检出异常前置提示词'),
  );
  push(
    r.tokenizer.pure_delta_tokens != null
      ? chk('tokenizer-delta', 'pass', '分词器纯增量校准', r.tokenizer.family_hint || '目标家族切词特征', `Δ${r.tokenizer.pure_delta_tokens} tokens`, r.tokenizer.family_hint || '增量校验通过')
      : chk('tokenizer-delta', 'uncovered', '分词器增量核验', '返回 usage 计数', '未返回', '上游未返回 Token 统计，暂无法校验 Tokenizer'),
  );

  for (const [id, title, cap] of [
    ['cap-tool', '原生 Tool Use', r.capabilities.tool_use],
    ['cap-thinking', 'Thinking 推理签名', r.capabilities.thinking],
    ['cap-cache', 'Prompt Cache 缓存', r.capabilities.prompt_cache],
  ] as const) {
    if (!cap) continue;
    if (cap.status === 'pass' || cap.status === 'verified_signed') {
      push(chk(id, 'pass', title, '原生支持', CAP[cap.status]?.[0] ?? cap.status, cap.detail || '验证通过'));
    } else if (cap.status === 'not_applicable') {
      push(chk(id, 'uncovered', title, '适用探针', '不适用', cap.detail || '当前协议未覆盖此项'));
    } else {
      push(chk(id, 'issue', title, '原生完整支持', CAP[cap.status]?.[0] ?? cap.status, cap.detail || '实测低于原生标准', '能力降级或签名异常'));
    }
  }

  if (r.failed_requests > 0) {
    push(chk('failed-reqs', 'issue', '探针稳定性', `${r.total_requests} 题全通过`, `${r.failed_requests} 题失败`, '部分并发探针失败或超时', '影响采样完整度'));
  }
  if (r.comparison) {
    const ok = r.comparison.similarity_pct >= 75;
    push(chk('baseline-cmp', ok ? 'pass' : 'issue', ok ? '历史基线比对' : '历史基线偏移', `>= 75% (${r.comparison.baseline_name})`, `${r.comparison.similarity_pct}%`, r.comparison.summary || (ok ? '行为分布一致' : '行为分布明显偏移'), ok ? null : '疑似降智或漂移'));
  } else {
    push(chk('baseline-cmp', 'uncovered', '同系列基线对比', '已存基线档案', '暂无基线', '未存官方基线暂无法排除同系列替换，建议存为基准'));
  }
  if (r.mode === 'quick') {
    push(chk('deep-coverage', 'uncovered', '长文缓存与高轮采样', '深度模式', '快速模式', '快速模式未测长文缓存与高轮次采样，需严密核查请选深度复检'));
  }
  return { pass, issue, uncovered };
}

export function renderStructuredChecksHtml(r: FingerprintReport): string {
  const { pass, issue, uncovered } = buildStructuredVerifyChecks(r);

  const renderItem = (item: FingerprintCheckItem, kind: 'pass' | 'issue' | 'uncovered') => {
    const impactBadge = item.impact ? `<span class="fp-chk-impact">${x(item.impact)}</span>` : '';
    return (
      `<div class="fp-chk-item is-${kind}">`
      + `<div class="fp-chk-top"><strong>${x(item.title)}</strong>${impactBadge}</div>`
      + `<div class="fp-chk-kv"><span>期望：${x(item.expected)}</span><span>实测：${x(item.actual)}</span></div>`
      + `<div class="fp-chk-detail">${x(item.detail)}</div>`
      + `</div>`
    );
  };

  const renderCol = (
    kind: 'pass' | 'issue' | 'uncovered',
    heading: string,
    icon: IconName,
    items: FingerprintCheckItem[],
    emptyText: string,
  ) => (
    `<div class="fp-chk-col is-${kind}">`
    + `<div class="fp-chk-head">${renderIconHtml(icon, { size: 14 })}<span>${x(heading)}</span><span class="fp-chk-cnt">${items.length}</span></div>`
    + `<div class="fp-chk-list">${items.length ? items.map((i) => renderItem(i, kind)).join('') : `<div class="fp-chk-empty">${x(emptyText)}</div>`}</div>`
    + `</div>`
  );

  return (
    `<div class="fp-checks-grid">`
    + renderCol('pass', '通过项（核验一致）', 'check', pass, '暂无通过项记录')
    + renderCol('issue', '异常与扣分项（存在偏差）', 'warning', issue, '本次未检出异常或扣分项')
    + renderCol('uncovered', '未覆盖边界（诚实声明）', 'info', uncovered, '当前已覆盖全部常规核验维度')
    + `</div>`
  );
}

export function isRankableSpeedReport(r: SpeedTestReport): boolean {
  if (r.rankable !== true) return false;
  if (r.sample_kind !== 'complete_stream') return false;
  return (
    r.decode_tps_avg != null
    && Number.isFinite(r.decode_tps_avg)
    && r.ttft_p50_ms != null
    && Number.isFinite(r.ttft_p50_ms)
  );
}

export function shouldPromoteSpeedResult(r: SpeedTestReport | null | undefined): boolean {
  return Boolean(r && r.rankable === true && r.ttft_p50_ms != null);
}

export function rankSpeedTestReports(items: readonly SpeedTestReport[]): SpeedTestReport[] {
  return items.filter(isRankableSpeedReport).sort((a, b) => {
    const bTps = b.decode_tps_avg ?? 0;
    const aTps = a.decode_tps_avg ?? 0;
    if (bTps !== aTps) return bTps - aTps;
    const aTtft = a.ttft_p50_ms ?? Number.MAX_SAFE_INTEGER;
    const bTtft = b.ttft_p50_ms ?? Number.MAX_SAFE_INTEGER;
    if (aTtft !== bTtft) return aTtft - bTtft;
    const aStutter = a.max_stutter_ms ?? Number.MAX_SAFE_INTEGER;
    const bStutter = b.max_stutter_ms ?? Number.MAX_SAFE_INTEGER;
    if (aStutter !== bStutter) return aStutter - bStutter;
    return b.tested_at_ms - a.tested_at_ms;
  });
}

export function formatSpeedComparisonMarkdown(ranked: readonly SpeedTestReport[]): string {
  const valid = rankSpeedTestReports(ranked);
  if (!valid.length) return '';
  const lines = [
    '【智枢 SSE 流式测速横向对比榜（按输出块统计）】',
    '排名 | 站点 | 模型 | 协议 | Decode TPS (峰值) | TTFT P50 / P95 | TPOT | 抖动 / 最大停顿 | 流畅度',
    ...valid.map((r, i) => {
      const decodeTxt = r.decode_tps_avg != null ? r.decode_tps_avg.toFixed(1) : '未测';
      const peakTxt = r.peak_tps != null ? r.peak_tps.toFixed(1) : '未测';
      const p50Txt = r.ttft_p50_ms != null ? `${r.ttft_p50_ms}ms` : '未测';
      const p95Txt = r.ttft_p95_ms != null ? `${r.ttft_p95_ms}ms` : '未测';
      const tpotTxt = r.tpot_avg_ms != null ? `${r.tpot_avg_ms.toFixed(1)}ms` : '未测';
      const jitterTxt = r.itl_jitter_ms != null ? `${r.itl_jitter_ms.toFixed(1)}ms` : '未测';
      const stutterTxt = r.max_stutter_ms != null ? `${r.max_stutter_ms}ms` : '未测';
      const gradeTxt = r.smoothness_grade ?? '未评级';
      return `#${i + 1} | ${r.host_hint} | ${r.model} | ${r.protocol} | ${decodeTxt} (${peakTxt}) tok/s | ${p50Txt} / ${p95Txt} | ${tpotTxt} | ${jitterTxt} / ${stutterTxt} | ${gradeTxt}`;
    }),
  ];
  return lines.join('\n');
}

export function speedTimelineSvg(
  timeline: readonly SpeedWindowPoint[],
  opts: { width?: number; height?: number; avgTps?: number | null; peakTps?: number | null; emptyLabel?: string } = {},
): string {
  const width = Math.max(320, Math.round(opts.width ?? 640));
  const height = Math.max(140, Math.round(opts.height ?? 176));
  const padL = 46;
  const padR = 16;
  const padT = 16;
  const padB = 26;
  const plotW = Math.max(40, width - padL - padR);
  const plotH = Math.max(40, height - padT - padB);

  const valid = timeline.filter((p) => Number.isFinite(p.sec) && Number.isFinite(p.tps));
  if (!valid.length) {
    const emptyText = opts.emptyLabel || '本次未采集到完整分段流式时序（未估算曲线）';
    return (
      `<svg class="fp-speed-svg fp-speed-svg--empty" viewBox="0 0 ${width} ${height}" width="100%" role="img" aria-label="暂无流式速率曲线">`
      + `<rect x="${padL}" y="${padT}" width="${plotW}" height="${plotH}" rx="8" class="chart-empty-frame"/>`
      + `<text x="${width / 2}" y="${height / 2}" text-anchor="middle" class="chart-empty-label">${x(emptyText)}</text>`
      + `</svg>`
    );
  }

  const minSec = valid[0].sec;
  const maxSec = valid[valid.length - 1].sec;
  const secSpan = Math.max(0.5, maxSec - minSec);
  const peakVal = Math.max(
    1,
    opts.peakTps ?? 0,
    opts.avgTps ?? 0,
    ...valid.map((p) => p.tps),
  );
  const yMax = peakVal * 1.15;

  const toX = (sec: number) =>
    valid.length === 1 ? padL + plotW / 2 : padL + ((sec - minSec) / secSpan) * plotW;
  const toY = (tps: number) =>
    padT + plotH - Math.max(0, Math.min(1, tps / yMax)) * plotH;

  const coords = valid.map((p) => ({
    x: Number(toX(p.sec).toFixed(2)),
    y: Number(toY(p.tps).toFixed(2)),
    sec: p.sec,
    tps: p.tps,
  }));

  const linePath = coords.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x},${pt.y}`).join(' ');
  const baseY = Number((padT + plotH).toFixed(2));
  const areaPath =
    coords.length > 1
      ? `${linePath} L${coords[coords.length - 1].x},${baseY} L${coords[0].x},${baseY} Z`
      : '';

  const yTicks = [0, 0.5, 1].map((ratio) => {
    const val = yMax * ratio;
    const y = Number(toY(val).toFixed(2));
    return (
      `<line x1="${padL}" y1="${y}" x2="${padL + plotW}" y2="${y}" class="grid-line"/>`
      + `<text x="${padL - 6}" y="${y + 4}" text-anchor="end" class="axis-label">${Math.round(val)}</text>`
    );
  }).join('');

  const xTickIndices =
    coords.length <= 4
      ? coords.map((_, i) => i)
      : [0, Math.floor((coords.length - 1) / 3), Math.floor(((coords.length - 1) * 2) / 3), coords.length - 1];
  const seenIdx = new Set<number>();
  const xTicks = xTickIndices
    .filter((i) => {
      if (seenIdx.has(i)) return false;
      seenIdx.add(i);
      return true;
    })
    .map((i) => {
      const pt = coords[i];
      return `<text x="${pt.x}" y="${height - 6}" text-anchor="middle" class="axis-label">${pt.sec.toFixed(1)}s</text>`;
    })
    .join('');

  const avgY = opts.avgTps && opts.avgTps > 0 ? Number(toY(opts.avgTps).toFixed(2)) : null;
  const avgLine =
    avgY != null
      ? `<line x1="${padL}" y1="${avgY}" x2="${padL + plotW}" y2="${avgY}" class="fp-speed-avg-line"/>`
        + `<text x="${padL + plotW - 4}" y="${Math.max(padT + 11, avgY - 4)}" text-anchor="end" class="fp-speed-avg-lbl">均值 ${opts.avgTps!.toFixed(1)} tok/s</text>`
      : '';

  const maxPt = coords.reduce((best, pt) => (pt.tps > best.tps ? pt : best), coords[0]);
  const dots = coords
    .map((pt) => `<circle cx="${pt.x}" cy="${pt.y}" r="${pt === maxPt ? 3.8 : 2.2}" class="fp-speed-dot${pt === maxPt ? ' is-peak' : ''}"/>`)
    .join('');

  return (
    `<svg class="fp-speed-svg" viewBox="0 0 ${width} ${height}" width="100%" role="img" aria-label="1秒滑动窗口实时生成速率曲线">`
    + `<defs><linearGradient id="fpSpeedGrad" x1="0" y1="0" x2="0" y2="1">`
    + `<stop offset="0%" stop-color="var(--accent)" stop-opacity="0.34"/>`
    + `<stop offset="100%" stop-color="var(--accent)" stop-opacity="0.02"/>`
    + `</linearGradient></defs>`
    + yTicks
    + `<line x1="${padL}" y1="${baseY}" x2="${padL + plotW}" y2="${baseY}" class="axis-base"/>`
    + (areaPath ? `<path d="${areaPath}" fill="url(#fpSpeedGrad)"/>` : '')
    + avgLine
    + (coords.length > 1 ? `<path d="${linePath}" fill="none" class="fp-speed-line"/>` : '')
    + dots
    + xTicks
    + `<text x="${padL}" y="${padT - 4}" class="axis-label">tok/s (1s 滑窗)</text>`
    + `</svg>`
  );
}

export async function copyClipboardText(text: string): Promise<boolean> {
  try {
    if (isTauriRuntime() && (await ipc.copyTextClipboard(text)) === true) {
      return true;
    }
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
    return false;
  } catch {
    return false;
  }
}
const HIDDEN_STORE_KEY = 'lingohub.fp.hiddenEndpoints';
const DEAD_STATUSES = ['disabled_in_app', 'auth_failed', 'quota_exhausted', 'unreachable', 'offline_local'];
const AUTH_FAIL_RE = /401|403|invalid_api_key|invalid api key|authentication|unauthorized|expired|revoked|密钥无效|未授权|授权\s*token/i;
const QUOTA_FAIL_RE = /402|1113|1008|1005|insufficient_quota|insufficient_balance|insufficient balance|exceed quota|no resource package|quota|余额不足|欠费|无可用资源包|额度已耗尽/i;

function loadHiddenIds(): Set<string> {
  const ids = new Set<string>();
  try {
    const raw = localStorage.getItem(HIDDEN_STORE_KEY);
    if (!raw) return ids;
    const list: unknown = JSON.parse(raw);
    if (Array.isArray(list)) for (const id of list) if (typeof id === 'string') ids.add(id);
  } catch {
    return ids;
  }
  return ids;
}

export function createFingerprintController(showToast: (msg: string) => void): FingerprintController {
  let loaded = false;
  let probing = false;
  let manual = true;
  let bound = false;
  let title = '';
  let baseId = '';
  let mode: 'quick' | 'deep' = 'quick';
  let task: 'verify' | 'speed' = 'verify';
  let speedRounds: 1 | 3 = 1;
  let activeIdx = 0;
  let eps: DiscoveredEndpoint[] = [];
  let bases: FingerprintBaseline[] = [];
  let batch: BatchItem[] = [];
  let savedRelays: SavedRelayInfo[] = [];
  let manualModels: string[] = [];
  let manualModelsSource: string = '';
  const selectedManualModels = new Set<string>();
  let activeSavedRelayId = '';
  let report: FingerprintReport | null = null;
  let snap: MonitorSnapshot | null = null;
  let archiveFilter = 'all';
  const resMap = new Map<string, FingerprintReport>();
  const epModelsMap = new Map<string, string[]>();
  const epSelectedModel = new Map<string, string>();
  const healthMap = new Map<string, EndpointHealthResult>();
  const hiddenIds = loadHiddenIds();
  let checkingHealth = false;
  let probingEpId = '';
  let loadingModelsEpId = '';

  // Speed test state
  let speedBusy = false;
  let speedEpId = '';
  let speedTitle = '';
  let activeSpeedReport: SpeedTestReport | null = null;
  let speedError: { title: string; message: string; detail: string | null } | null = null;
  let speedHistory: SpeedTestReport[] = [];

  // Live elapsed timer state (0 CPU when idle, paused when off-tab)
  const timers: Record<'probe' | 'speed', { id: ReturnType<typeof setInterval> | null; start: number }> = {
    probe: { id: null, start: 0 },
    speed: { id: null, start: 0 },
  };
  let viewActive = true;
  let dirtyWhileHidden = false;
  let speedResizeTimer: ReturnType<typeof setTimeout> | null = null;
  let focusTimer: ReturnType<typeof setTimeout> | null = null;
  let speedResizeObserver: ResizeObserver | null = null;

  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;

  const copyWithFeedback = (btnId: string, text: string, okMsg: string) => {
    void (async () => {
      const ok = await copyClipboardText(text);
      if (!ok) {
        showToast('复制失败');
        return;
      }
      flashCopySuccess($(btnId));
      showToast(okMsg);
    })();
  };

  const pauseTimer = (kind: 'probe' | 'speed') => {
    const t = timers[kind];
    if (t.id !== null) {
      clearInterval(t.id);
      t.id = null;
    }
  };
  const stopTimer = (kind: 'probe' | 'speed') => {
    pauseTimer(kind);
    timers[kind].start = 0;
  };
  const syncTimerText = (kind: 'probe' | 'speed', elId: string) => {
    if (!viewActive) return;
    const t = timers[kind];
    if (!t.start) return;
    const el = $(elId);
    if (el) el.textContent = String(Math.max(0, Math.floor((Date.now() - t.start) / 1000)));
  };
  const ensureTimerTick = (kind: 'probe' | 'speed', elId: string) => {
    pauseTimer(kind);
    const t = timers[kind];
    if (!viewActive || !t.start) return;
    syncTimerText(kind, elId);
    t.id = setInterval(() => {
      syncTimerText(kind, elId);
    }, 500);
  };
  const startTimer = (kind: 'probe' | 'speed', elId: string) => {
    timers[kind].start = Date.now();
    ensureTimerTick(kind, elId);
  };
  const stopProbeTimer = () => stopTimer('probe');
  const stopSpeedTimer = () => stopTimer('speed');
  const startProbeTimer = () => startTimer('probe', 'fpProbeElapsed');
  const startSpeedTimer = () => startTimer('speed', 'fpSpeedElapsed');

  const scrollTopTo = (elId: string) => {
    if (!viewActive) return;
    $<HTMLElement>(elId)?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  };

  const isHtmlEl = (n: unknown): n is HTMLElement =>
    typeof HTMLElement !== 'undefined' ? n instanceof HTMLElement : (typeof n === 'object' && n !== null && 'classList' in n && 'dataset' in n);

  const syncTaskUi = () => {
    if (!viewActive) { dirtyWhileHidden = true; return; }
    document.querySelectorAll('[data-control="fpTask"] .seg-btn').forEach((n) => {
      if (isHtmlEl(n)) {
        const active = n.dataset.task === task;
        n.classList.toggle('active', active);
        if (typeof n.setAttribute === 'function') n.setAttribute('aria-pressed', String(active));
      }
    });
    const modeSeg = document.querySelector('[data-control="fpMode"]');
    if (isHtmlEl(modeSeg)) {
      modeSeg.classList.toggle('hidden', task !== 'verify');
      modeSeg.hidden = task !== 'verify';
    }
    const roundsSeg = document.querySelector('[data-control="fpSpeedRounds"]');
    if (isHtmlEl(roundsSeg)) {
      roundsSeg.classList.toggle('hidden', task !== 'speed');
      roundsSeg.hidden = task !== 'speed';
    }
    const runBtn = $('fpRunBtn');
    if (runBtn) {
      runBtn.classList.toggle('hidden', task !== 'verify');
      runBtn.hidden = task !== 'verify';
    }
    const speedBtn = $('fpSpeedBtn');
    if (speedBtn) {
      speedBtn.classList.toggle('hidden', task !== 'speed');
      speedBtn.hidden = task !== 'speed';
    }
    const hint = $('fpTaskHint');
    if (hint) {
      hint.textContent = task === 'speed'
        ? '仅观察到协议结束信号且至少 2 个输出块的完整流式测速参与排行；按输出块统计。'
        : '行为采样与协议核验无法直接证明底层精确型号，未覆盖项将单独列出。';
    }
  };

  const saveHiddenIds = () => {
    try { localStorage.setItem(HIDDEN_STORE_KEY, JSON.stringify([...hiddenIds])); } catch { /* 存储不可用时仅内存生效 */ }
  };
  const localRunning = (e: DiscoveredEndpoint) => !!snap?.local_runtimes?.some((r) => r.running && e.id === `local-${r.id}`);
  const localReachable = (e: DiscoveredEndpoint): boolean => {
    if (e.local_reachable != null) return e.local_reachable;
    if (isLocalEngine(e)) return localRunning(e);
    return !!e.has_key;
  };
  const healthOf = (e: DiscoveredEndpoint): { status: string; reason: string | null; latencyMs: number } => {
    const hit = healthMap.get(e.id);
    if (hit) return { status: hit.health_status, reason: hit.health_reason, latencyMs: hit.latency_ms };
    if (e.is_local && localReachable(e) === false) return { status: 'offline_local', reason: null, latencyMs: 0 };
    if (e.health_status) return { status: e.health_status, reason: e.health_reason ?? null, latencyMs: 0 };
    return { status: 'unknown', reason: null, latencyMs: 0 };
  };
  const isDeadStatus = (status: string): boolean => DEAD_STATUSES.includes(status);
  const isOauthManaged = (e: DiscoveredEndpoint): boolean => healthOf(e).status === 'oauth_managed';
  const liveApiEps = () =>
    eps.filter((e) => !hiddenIds.has(e.id) && !isOauthManaged(e) && !isDeadStatus(healthOf(e).status) && (e.is_local ? localReachable(e) === true : e.has_key));
  const visibleActiveEps = () => [
    ...liveApiEps(),
    ...eps.filter((e) => !hiddenIds.has(e.id) && isOauthManaged(e)),
  ];
  const foldedEps = () =>
    eps.filter((e) => {
      if (hiddenIds.has(e.id)) return true;
      if (!isDeadStatus(healthOf(e).status)) return false;
      return e.source_label !== '本地推理引擎';
    });
  const isDshChannel = (e: DiscoveredEndpoint) =>
    /dsh|agy-?link/i.test(`${e.app_name ?? ''} ${e.app_id ?? ''} ${e.agent_display_name ?? ''} ${e.source_label ?? ''}`);
  const groupName = (e: DiscoveredEndpoint) => (isDshChannel(e) ? 'DSH' : e.app_name?.trim() || '其他渠道');
  const iconIdFor = (e: DiscoveredEndpoint | undefined) => (e && isDshChannel(e) ? 'dsh' : e?.app_id || e?.app_name || '');
  const modelPool = (e: DiscoveredEndpoint) => epModelsMap.get(e.id) ?? e.available_models ?? [];
  const softwareName = (e: DiscoveredEndpoint) => e.app_name?.trim() || (e.app_id ? vlabel(e.app_id) : '') || e.label.split(' ')[0];
  const epTitle = (e: DiscoveredEndpoint, m: string) => `${softwareName(e)} · ${e.agent_display_name || e.label} · ${m || '自动识别模型'}`;

  const usageTokensFor = (appId: string, model: string): number => {
    const app = (appId ?? '').trim().toLowerCase();
    if (!app) return 0;
    const base = baseModelName(model);
    const raw = model.trim().toLowerCase();
    let total = 0;
    for (const m of snap?.periods.all?.models ?? []) {
      if ((m.client_id ?? '').toLowerCase() !== app) continue;
      if (m.model.trim().toLowerCase() === raw || baseModelName(m.model) === base) total += m.total_tokens;
    }
    return total;
  };

  const defaultModelFor = (e: DiscoveredEndpoint): string => {
    const pool = modelPool(e);
    const hintRaw = e.active_model_hint?.trim() || '';
    const hint = hintRaw ? pool.find((m) => m === hintRaw || baseModelName(m) === baseModelName(hintRaw)) ?? (pool.length ? '' : hintRaw) : '';
    if (hint) return hint;
    if (pool.length) {
      let best = pool[0];
      let bestTok = -1;
      for (const m of pool) {
        const t = usageTokensFor(e.app_id ?? '', m);
        if (t > bestTok) { bestTok = t; best = m; }
      }
      if (bestTok > 0) return best;
    }
    return pool[0] || hintRaw || e.model_hint;
  };
  const bestModel = (e: DiscoveredEndpoint) => epSelectedModel.get(e.id) ?? defaultModelFor(e);

  const latencyBadge = (e: DiscoveredEndpoint): string => {
    const health = healthOf(e);
    if (health.status === 'alive') return `<span class="fp-lat">● 实测可用 ${Math.max(0, Math.round(health.latencyMs))}ms</span>`;
    if (health.status === 'rate_limited') return `<span class="fp-lat is-warn">● 限流中</span>`;
    if (checkingHealth && health.status === 'unknown') return `<span class="fp-lat is-busy">实测中…</span>`;
    return '';
  };
  const statusOf = (e: DiscoveredEndpoint): [string, string, IconName?] => {
    if (e.bound_agents?.length) return ['正在使用', 'live', 'star'];
    if (e.is_local && localReachable(e) === true) return ['运行中', 'ok'];
    const route = e.route_summary ?? '';
    if (route.includes('官网直连') || route.includes('官方套餐')) return ['官网直连', 'info'];
    return ['在线中转', 'info'];
  };
  const failBadge = (e: DiscoveredEndpoint): [string, string] => {
    if (hiddenIds.has(e.id)) return ['已隐藏', 'muted'];
    switch (healthOf(e).status) {
      case 'disabled_in_app': return ['软件内已停用', 'muted'];
      case 'auth_failed': return ['未授权 / 密钥失效', 'err'];
      case 'quota_exhausted': return ['余额不足 / 已到期', 'warn'];
      case 'unreachable': return ['无法连接', 'err'];
      case 'offline_local': return ['本地未启动', 'muted'];
      default: return ['已失效', 'muted'];
    }
  };

  const epFor = (cid: string, model: string) => {
    const cLow = cid.toLowerCase();
    const mRaw = model.trim().toLowerCase();
    const mBase = baseModelName(model);
    const sameApp = (e: DiscoveredEndpoint) =>
      (e.app_id ?? '').toLowerCase() === cLow || EP_CID[e.id] === cLow || (cLow === 'zcode' && e.id.startsWith('zcode-prov-') && !e.is_local);
    const matchModel = (e: DiscoveredEndpoint): boolean => {
      if (!sameApp(e)) return false;
      const pool = modelPool(e);
      if (pool.length) return pool.some((m) => m.trim().toLowerCase() === mRaw || baseModelName(m) === mBase);
      return [e.model_hint, e.active_model_hint ?? ''].some((m) => !!(m && m.trim()) && (m.trim().toLowerCase() === mRaw || baseModelName(m) === mBase));
    };
    return visibleActiveEps().find(matchModel) ?? foldedEps().find(matchModel);
  };

  const remember = (key: string, r: FingerprintReport) => {
    if (!key) return;
    resMap.set(key.toLowerCase(), r);
    resMap.set(baseModelName(key), r);
  };
  const reportFor = (model: string) => resMap.get(model.toLowerCase()) ?? resMap.get(baseModelName(model));

  const toggleManual = (o?: boolean) => {
    manual = o ?? !manual;
    $('fpWorkbench')?.classList.toggle('hidden', !manual);
    const b = $('fpManualToggle');
    if (b) b.textContent = manual ? '收起验真台 ▴' : '展开验真台 ▾';
    if (manual) {
      scrollTopTo('fpWorkbench');
      const target = ($<HTMLInputElement>('fpBaseUrl')?.value.trim()) ? 'fpApiKey' : 'fpBaseUrl';
      if (focusTimer !== null) clearTimeout(focusTimer);
      focusTimer = setTimeout(() => {
        focusTimer = null;
        if (!viewActive) return;
        $<HTMLInputElement>(target)?.focus();
      }, 200);
    }
  };

  const paintManualChips = () => {
    const bar = $('fpModelChips');
    if (!bar) return;
    if (!manualModels.length) {
      bar.classList.add('hidden');
      bar.innerHTML = '';
      return;
    }
    bar.classList.remove('hidden');
    const top = manualModels.slice(0, 14);
    const selCount = selectedManualModels.size;
    const chips = top.map((m) => {
      const on = selectedManualModels.has(m);
      return `<button class="fp-mchip${on ? ' is-on' : ''}" type="button" data-fp-mchip="${x(m)}" title="点击勾选/取消，支持最多 6 个模型批量验真">${on ? renderIconHtml('check', { size: 12 }) : ''}${x(m)}</button>`;
    }).join('');
    const batchBtn = task === 'verify' && selCount > 1
      ? `<button id="fpBatchManualBtn" class="fp-rb fp-rb--sm" type="button" ${probing ? 'disabled' : ''}>${renderIconHtml('bolt', { size: 13 })}<span>批量验真已选 (${selCount})</span></button>`
      : '';
    const headLabel = manualModelsSource === 'static_fallback'
      ? `在线拉取失败，已提供 ${manualModels.length} 个常用兜底候选（请按实际模型名填写）`
      : manualModelsSource === 'config_cache'
        ? `在线拉取失败，已加载本地配置中的 ${manualModels.length} 个模型`
        : `共拉取 ${manualModels.length} 个模型（点选单测，或勾选多个批量验真）`;
    bar.innerHTML = `<div class="fp-chips-head"><span>${headLabel}</span>${batchBtn}</div><div class="fp-chips-list">${chips}</div>`;
  };

  const paintSavedRelays = () => {
    const bar = $('fpSavedRelaysBar');
    if (!bar) return;
    if (!savedRelays.length) {
      bar.classList.add('hidden');
      bar.innerHTML = '';
      return;
    }
    bar.classList.remove('hidden');
    const cards = savedRelays.map((r) => {
      const host = r.base_url.replace(/^https?:\/\//i, '').split('/')[0] || r.base_url;
      const vMeta = r.last_verdict ? (VM[r.last_verdict] ?? ['已测', 'info']) : null;
      const badge = vMeta && r.last_score != null
        ? T(vMeta[1], `${vMeta[0]} ${r.last_score}分`)
        : T('muted', '未复检');
      const protoTxt = r.protocol === 'anthropic' ? 'Claude' : r.protocol === 'gemini' ? 'Gemini' : r.protocol === 'openai' ? 'OpenAI' : '自动协议';
      const busy = probing && probingEpId === `saved:${r.id}`;
      const spdBusy = speedBusy && speedEpId === `saved:${r.id}`;
      return `<div class="fp-relay-card${activeSavedRelayId === r.id ? ' is-active' : ''}"><div class="fp-relay-main"><div class="fp-relay-top"><strong>${x(r.name)}</strong>${badge}<span class="fp-ot">${x(protoTxt)}</span></div><div class="fp-relay-sub"><span>${x(host)}</span> · <span>${x(r.key_masked || '加密密钥')}</span>${r.last_model || r.default_model ? ` · <span>${x(r.last_model || r.default_model)}</span>` : ''}</div></div><div class="fp-relay-acts">${B(`data-fp-sr-speed="${x(r.id)}"${speedBusy || probing ? ' disabled' : ''}`, spdBusy ? '测速中…' : '测速')}${B(`data-fp-sr-run="${x(r.id)}"${probing || speedBusy ? ' disabled' : ''}`, busy ? '复检中…' : `${renderIconHtml('bolt', { size: 13 })}<span>验真</span>`, ' fp-rb--ghost')}${B(`data-fp-sr-load="${x(r.id)}"`, '载入')}${B(`data-fp-sr-del="${x(r.id)}"`, '×', ' fp-db')}</div></div>`;
    }).join('');
    bar.innerHTML = `<div class="fp-relays-head"><span>加密收藏的中转站（系统安全凭据库加密存储）</span><span>${savedRelays.length} 站</span></div><div class="fp-relays-grid">${cards}</div>`;
  };

  const fetchModelsFor = async (ep: DiscoveredEndpoint, silent = true): Promise<string[]> => {
    if (!isTauriRuntime()) return [];
    loadingModelsEpId = ep.id;
    paintAll();
    if (!silent) showToast(`正在拉取「${ep.agent_display_name || ep.label}」模型列表…`);
    try {
      const res = await ipc.listFingerprintModels({ protocol: ep.protocol, base_url: ep.base_url, endpoint_id: ep.id, api_key: null });
      const models = res.models ?? [];
      if (models.length) {
        epModelsMap.set(ep.id, models);
        if (!epSelectedModel.get(ep.id)) epSelectedModel.set(ep.id, defaultModelFor(ep));
        ep.available_models = models;
      }
      if (!silent) showToast(models.length ? `拉取成功：共 ${models.length} 个可用模型` : res.warning || '该渠道暂未返回模型清单');
      return models;
    } catch (e) {
      if (!silent) showToast(`拉取失败：${formatIpcError(e)}`);
      return [];
    } finally {
      loadingModelsEpId = '';
      paintAll();
    }
  };

  const selHtml = (e: DiscoveredEndpoint) => {
    const pool = modelPool(e);
    if (!pool.length) return `<select class="fp-csel" data-fp-sel="${x(e.id)}"><option value="">自动查询可用模型</option></select>`;
    const cur = epSelectedModel.get(e.id) ?? defaultModelFor(e);
    const curBase = baseModelName(cur);
    const curInPool = pool.some((m) => m === cur);
    const hintBase = e.active_model_hint ? baseModelName(e.active_model_hint) : '';
    const opts = pool.map((m) => {
      const used = usageTokensFor(e.app_id ?? '', m);
      const star = hintBase && baseModelName(m) === hintBase ? '[主力] ' : '';
      const note = used > 0 ? `（已用 ${formatCompactTokens(used)}）` : '';
      const selected = m === cur || (!curInPool && baseModelName(m) === curBase) ? ' selected' : '';
      return `<option value="${x(m)}"${selected}>${x(`${star}${m}${note}`)}</option>`;
    });
    return `<select class="fp-csel" data-fp-sel="${x(e.id)}">${opts.join('')}</select>`;
  };

  const hideBtn = (e: DiscoveredEndpoint) =>
    `<button class="fp-hide-btn" type="button" data-fp-hide="${x(e.id)}" title="隐藏此配置">×</button>`;

  const channelCard = (e: DiscoveredEndpoint, cardMode: 'live' | 'oauth' | 'folded') => {
    const disp = e.agent_display_name || e.label;
    const route = `走向：${e.route_summary || e.base_url}${!e.is_local && e.key_masked ? ` · ${e.key_masked}` : ''}`;
    const binds = e.bound_agents?.length
      ? `<div class="fp-binds">${e.bound_agents.map((a, i) => T('live', i === 0 ? `绑定角色：${a}` : a)).join('')}</div>`
      : '';
    if (cardMode === 'folded') {
      const [fl, fc] = failBadge(e);
      const reason = healthOf(e).reason;
      const reasonParts = reason ? extractErrorParts(reason) : null;
      const reasonHtml = reasonParts
        ? `<span class="fp-fail-reason">${x(reasonParts.message)}</span>${reasonParts.detail ? `<details class="tech-details"><summary>技术详情</summary><pre>${x(reasonParts.detail)}</pre></details>` : ''}`
        : '';
      const acts = hiddenIds.has(e.id)
        ? B(`data-fp-unhide="${x(e.id)}"`, '恢复')
        : `${B(`data-fp-ep="${x(e.id)}"${probing || speedBusy ? ' disabled' : ''}`, probing && probingEpId === e.id ? '检测中…' : '重试')}${B(`data-fp-hide="${x(e.id)}"`, '隐藏')}`;
      return `<div class="fp-cp is-folded"><div class="fp-cph"><span class="fp-cnm">${x(disp)}</span>${T(fc, fl)}<span class="fp-cact">${acts}</span></div><span class="fp-crt">${x(route)}</span>${reasonHtml}${binds}${selHtml(e)}</div>`;
    }
    if (cardMode === 'oauth') {
      const role = e.bound_agents?.includes('dsh-agy-link') ? 'dsh-agy-link 插件' : e.bound_agents?.[0];
      const roleHtml = role ? `<div class="fp-binds">${T('info', role)}</div>` : '';
      return `<div class="fp-cp"><div class="fp-cph"><span class="fp-cnm">${x(disp)}</span>${T('info', '内置订阅')}<span class="fp-cact">${B(`data-fp-oauth-test="${x(e.id)}"`, '测同款中转')}${hideBtn(e)}</span></div><span class="fp-crt">${x(route)}</span>${roleHtml}${selHtml(e)}</div>`;
    }
    const [sl, sc, sIcon] = statusOf(e);
    const lmTxt = loadingModelsEpId === e.id ? '…' : '↻';
    const verifyTxt = probing && probingEpId === e.id ? '验真中…' : '验真';
    const speedTxt = speedBusy && speedEpId === e.id ? '测速中…' : '测速';
    return `<div class="fp-cp"><div class="fp-cph"><span class="fp-cnm">${x(disp)}</span>${T(sc, sl, sIcon)}${latencyBadge(e)}<span class="fp-cact">${B(`data-fp-lm="${x(e.id)}"${loadingModelsEpId === e.id || probing || speedBusy ? ' disabled' : ''} title="拉取最新模型列表"`, lmTxt)}${B(`data-fp-speed-ep="${x(e.id)}"${probing || speedBusy ? ' disabled' : ''} title="SSE 流式专项测速"`, speedTxt)}${B(`data-fp-ep="${x(e.id)}"${probing || speedBusy ? ' disabled' : ''}`, verifyTxt)}${hideBtn(e)}</span></div><span class="fp-crt">${x(route)}</span>${binds}${selHtml(e)}</div>`;
  };

  const paintChannels = (bar: HTMLElement) => {
    const active = visibleActiveEps();
    const folded = foldedEps();
    bar.classList.toggle('hidden', !active.length && !folded.length);
    if (!active.length && !folded.length) { bar.innerHTML = ''; return; }
    const groups = new Map<string, DiscoveredEndpoint[]>();
    for (const e of active) {
      const key = groupName(e);
      const arr = groups.get(key) ?? [];
      arr.push(e);
      groups.set(key, arr);
    }
    const liveHtml = [...groups.entries()].map(([name, list]) => {
      const used = (e: DiscoveredEndpoint) => usageTokensFor(e.app_id ?? '', bestModel(e));
      const rank = (e: DiscoveredEndpoint) =>
        e.bound_agents?.length ? 0 : healthOf(e).status === 'alive' ? 1 : 2;
      const sorted = [...list].sort((a, b) => rank(a) - rank(b) || used(b) - used(a));
      return `<div class="fp-grp"><div class="fp-gh">${renderBrandIconHtml(iconIdFor(sorted[0]) || name, { size: 15 })}<strong>${x(name)}</strong><span class="fp-gn">${sorted.length} 个可用配置</span></div><div class="fp-gg">${sorted.map((e) => channelCard(e, isOauthManaged(e) ? 'oauth' : 'live')).join('')}</div></div>`;
    }).join('');
    const names = folded.map((e) => e.agent_display_name || e.label).join('、');
    const foldedHtml = folded.length
      ? `<details class="fp-det fp-offline-det"><summary>已失效、未启动或已隐藏的配置（${folded.length} 个：${x(names)}）</summary><div class="fp-gg">${folded.map((e) => channelCard(e, 'folded')).join('')}</div></details>`
      : '';
    bar.innerHTML = liveHtml + foldedHtml;
  };

  const paintFilter = () => {
    const el = $('fpArchiveFilter');
    if (!el) return;
    const seen = new Map<string, string>();
    for (const m of snap?.periods.all?.models ?? []) if (!seen.has(m.client_id)) seen.set(m.client_id, vlabel(m.client_id));
    const pill = (id: string, label: string) => `<button class="fp-afb${archiveFilter === id ? ' is-on' : ''}" type="button" data-fp-af="${x(id)}">${x(label)}</button>`;
    el.innerHTML = [pill('all', '全部'), ...[...seen.entries()].map(([cid, label]) => pill(cid, label))].join('');
  };

  const archiveCard = (m: ModelUsageItem) => {
    const hit = Math.round(computeCacheHitRate(m as ModelUsageItem & { cache_write_tokens?: number | null }));
    const ep = epFor(m.client_id, m.model);
    const epHealth = ep ? healthOf(ep).status : 'unknown';
    const dead = !!ep && isDeadStatus(epHealth);
    const offline = !!ep && !!ep.is_local && localReachable(ep) === false;
    const r = reportFor(m.model);
    const [rl, rc] = r ? (VM[r.verdict] ?? VM.collected) : ep ? ['可自动测', 'ok'] : ['客户端托管', 'muted'];
    const pretty = prettyModelName(m.model);
    const appName = ep ? ep.app_name || vlabel(m.client_id) : vlabel(m.client_id);
    const deadLabel = epHealth === 'auth_failed' ? '密钥已失效' : epHealth === 'quota_exhausted' ? '余额不足' : '不可用';
    const attr = !ep
      ? `${x(appName)} 软件内置线路（非外置密钥）`
      : dead
        ? `在 ${x(appName)} 对应 → ${x(ep.agent_display_name || ep.label)}（${deadLabel}）`
        : offline
          ? `在 ${x(appName)} 对应 → ${x(ep.agent_display_name || ep.label)}（本地未启动）`
          : `在 ${x(appName)} 对应 → ${x(ep.agent_display_name || ep.label)}（${x(ep.route_summary || ep.base_url)}）`;
    const btn = !ep ? '测同款中转' : dead ? '测中转' : offline ? '测中转' : '一键验真';
    const tag = pretty.originTag ? ` <i class="fp-ot">${x(pretty.originTag)}</i>` : '';
    return `<div class="fp-ac"><div class="fp-ah"><span class="fp-an" title="${x(`${m.model} (${m.provider})`)}">${renderBrandIconHtml(m.model, { provider: m.provider, size: 18 })}<span class="fp-om">${x(middleEllipsisModel(pretty.display, 26))}</span></span>${B(`data-fp-m="${x(m.model)}" data-fp-p="${x(m.provider)}" data-fp-c="${x(m.client_id)}"${probing || speedBusy ? ' disabled' : ''}`, btn)}</div><div class="fp-ar${ep && !dead && !offline ? ' is-live' : ''}">${attr}</div><div class="fp-am">${x(vlabel(m.client_id))} · ${x(formatCompactTokens(m.total_tokens))} · ${x(formatReadableMoneyFromUsd(m.cost_usd, snap!.currency, snap!.usd_to_cny))}${tag}</div><div class="fp-as"><span>速度 ${m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)}ms/1k` : '—'}</span><span>缓存 ${hit}%</span>${T(rc, r ? `${rl} ${r.confidence_score}分` : rl)}</div></div>`;
  };

  const paintArchiveSection = () => {
    paintFilter();
    const ag = $('fpArchiveGrid');
    if (ag && snap) {
      const all = snap.periods.all?.models ?? [];
      const filtered = archiveFilter === 'all' ? all : all.filter((m) => m.client_id === archiveFilter);
      const list = [...filtered].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 12);
      ag.innerHTML = list.length
        ? list.map(archiveCard).join('')
        : `<div class="fp-em">${archiveFilter === 'all' ? '暂无本机模型记录，请在上方验真台填入中转站地址与密钥开始测试。' : '该软件下暂无模型记录。'}</div>`;
    }
  };

  const paintSpeedReport = () => {
    const host = $('fpSpeedHost');
    if (!host) return;
    if (!viewActive) {
      dirtyWhileHidden = true;
      return;
    }
    if (task !== 'speed') {
      host.classList.add('hidden');
      host.hidden = true;
      return;
    }
    host.hidden = false;
    const closeBtn = `<span class="fp-cact">${B('id="fpCloseSpeedBtn"', '收起')}</span>`;
    const bindClose = () => {
      $('fpCloseSpeedBtn')?.addEventListener('click', () => {
        activeSpeedReport = null;
        speedError = null;
        paintSpeedReport();
      });
    };

    if (speedBusy) {
      const elapsedSec = timers.speed.start ? Math.max(0, Math.floor((Date.now() - timers.speed.start) / 1000)) : 0;
      host.classList.remove('hidden');
      host.innerHTML = `<div class="fp-ld"><span>正在流式测速「${x(speedTitle)}」· 已用时 <strong id="fpSpeedElapsed">${elapsedSec}</strong>s · 采集 SSE 首字延迟与纯生成速率（${speedRounds} 轮，按输出块统计）…</span>${closeBtn}</div>`;
      bindClose();
      return;
    }

    if (speedError) {
      host.classList.remove('hidden');
      const detailHtml = speedError.detail
        ? `<details class="tech-details" style="flex-basis:100%"><summary>技术详情</summary><pre>${x(speedError.detail)}</pre></details>`
        : '';
      host.innerHTML = `<div class="fp-vb is-err"><div class="fp-vm"><span class="fp-vp is-err">测速失败</span><strong class="fp-vt">${x(speedError.title)}</strong></div>${closeBtn}<span class="fp-kh" style="flex-basis:100%">${x(speedError.message)}</span>${detailHtml}</div>`;
      bindClose();
      return;
    }

    if (!activeSpeedReport && !speedHistory.length) {
      host.classList.add('hidden');
      host.innerHTML = '';
      return;
    }

    host.classList.remove('hidden');
    let reportHtml = '';
    if (activeSpeedReport) {
      const r = activeSpeedReport;
      const isLegacy = !r.sample_kind && r.rankable === undefined;
      const rankable = isRankableSpeedReport(r);
      const kind = r.sample_kind || (rankable ? 'complete_stream' : 'legacy');
      const gradeCls = rankable && r.smoothness_grade ? (SMOOTH_CLASS[r.smoothness_grade] ?? 'info') : 'warn';
      const statusBadge = isLegacy
        ? '历史记录，指标不完整'
        : kind === 'non_stream'
          ? '非流式响应'
          : kind === 'timeout'
            ? '流式测速超时中断'
            : kind === 'partial_stream'
              ? (r.sample_count === 1 ? '单块流响应（样本不足）' : '流式响应中断')
              : kind === 'failed'
                ? '测速未完成'
                : `流式测速 · ${r.smoothness_grade ?? '未评级'}`;
      const roundMeta = rankable
        ? `${r.rounds_succeeded}/${r.rounds_requested} 轮完整流式`
        : '不参与排行 · 未评级';
      const svgWidth = Math.max(360, (host.clientWidth || 720) - 36);
      const curveSvg = speedTimelineSvg(r.timeline, {
        width: svgWidth,
        height: 176,
        avgTps: r.decode_tps_avg,
        peakTps: r.peak_tps,
        emptyLabel: kind === 'non_stream'
          ? '非流式整包响应，无分段流式时序（不参与排行）'
          : isLegacy
            ? '历史记录，指标不完整（未保存时序）'
            : '采样未完整结束，未生成分段速率曲线（不参与排行）',
      });

      const metricsHtml = kind === 'non_stream'
        ? (
          M('总耗时', r.total_ms != null ? `${(r.total_ms / 1000).toFixed(2)} s` : '未测', '整包返回（无分块时间戳）')
          + M('整体吞吐 Overall TPS', r.overall_tps != null ? `${r.overall_tps.toFixed(1)} tok/s` : '未测', '包含首字等待时间')
          + M('首字延迟 TTFT', '未测', '非流式响应无首块时间')
          + M('生成速度 / 停顿', '未测', '未测 Decode TPS、ITL 抖动与流畅度')
        )
        : !rankable
          ? (
            M(
              '已接收输出',
              `${r.sample_count ?? 0} 个输出块`,
              r.total_ms != null
                ? `已用时 ${(r.total_ms / 1000).toFixed(2)} s · ${r.protocol_eof_observed ? '已见结束信号' : '未见结束信号'}`
                : '数据不完整',
            )
            + M('首字延迟 TTFT', r.ttft_p50_ms != null ? `${r.ttft_p50_ms} ms` : '未测', r.ttft_p50_ms != null ? '首个输出块到达（按输出块统计）' : '未观测到有效首块')
            + M('纯生成速度 Decode TPS', '未测', r.sample_count === 1 ? '仅 1 个输出块，样本不足' : '未完整收尾，不估算纯生成速度')
            + M('卡顿与流畅度', '未评级', r.sample_count === 1 ? '单块流不估算 ITL 抖动/停顿' : '不完整轮次不评级且不参与排行')
          )
          : (
            M('首字延迟 TTFT', r.ttft_p50_ms != null ? `${r.ttft_p50_ms} ms` : '未测', `P50 · P95 ${r.ttft_p95_ms ?? r.ttft_p50_ms ?? '未测'} ms（按输出块统计）`)
            + M('纯生成速度 Decode TPS', r.decode_tps_avg != null ? `${r.decode_tps_avg.toFixed(1)} tok/s` : '未测', `峰值 ${r.peak_tps != null ? r.peak_tps.toFixed(1) : '未测'} tok/s（已扣 TTFT，按输出块统计）`)
            + M('单字间隔 TPOT', r.tpot_avg_ms != null ? `${r.tpot_avg_ms.toFixed(1)} ms/tok` : '未测', '首块至尾块平均（按输出块统计）')
            + M('块间隔抖动 ITL / Stutter', r.itl_jitter_ms != null ? `${r.itl_jitter_ms.toFixed(1)} ms` : '未测', r.max_stutter_ms != null ? `最大单次停顿 ${r.max_stutter_ms} ms（按输出块统计）` : '样本间隔不足，未估算方差')
          );

      const unratedNotice = !rankable
        ? `<div class="fp-speed-unrated">${x(isLegacy ? '历史记录，指标不完整（不参与当前排行榜）。' : r.unrated_reason || '本次采样未满足完整多块流式条件，不参与排行。')}</div>`
        : '';

      const roundsHtml =
        r.rounds.length > 1
          ? `<div class="fp-speed-rounds">${r.rounds.map((rd) => {
              if (rd.error) {
                return `<div class="fp-speed-round is-err"><span>第 ${rd.round} 轮</span><span>失败：${x(rd.error)}</span></div>`;
              }
              if (rd.rankable !== true) {
                const rdTag = rd.sample_kind === 'non_stream'
                  ? '非流式'
                  : rd.sample_kind === 'timeout'
                    ? '超时中断'
                    : rd.sample_count === 1
                      ? '单块不足'
                      : '未完整流';
                const ov = rd.overall_tps != null ? ` · 整体吞吐 ${rd.overall_tps.toFixed(1)} tok/s` : '';
                return `<div class="fp-speed-round is-err"><span>第 ${rd.round} 轮 · ${rdTag}</span><span>已收 ${rd.sample_count ?? 0} 块 · ${rd.total_ms}ms${ov} · 不参与排行</span></div>`;
              }
              return `<div class="fp-speed-round"><span>第 ${rd.round} 轮</span><span>TTFT ${rd.ttft_ms ?? '未测'}ms</span><span>Decode ${rd.decode_tps != null ? rd.decode_tps.toFixed(1) : '未测'} tok/s</span><span>峰值 ${rd.peak_tps != null ? rd.peak_tps.toFixed(1) : '未测'}</span><span>输出 ${rd.output_tokens} tok</span><span>最大停顿 ${rd.max_stutter_ms != null ? `${rd.max_stutter_ms}ms` : '未测'}</span></div>`;
            }).join('')}</div>`
          : '';
      reportHtml =
        `<div class="fp-speed-card">`
        + `<div class="fp-vb is-${gradeCls}">`
        + `<div class="fp-vm"><span class="fp-vp is-${gradeCls}">${x(statusBadge)}</span><strong class="fp-vt">${x(r.host_hint)} · ${x(r.model)}</strong><span class="fp-ot">${x(r.protocol.toUpperCase())} · ${x(roundMeta)}</span></div>`
        + `<div class="fp-va">${B('id="fpSpeedCopyBtn"', `${renderIconHtml('copy', { size: 12 })}<span>复制测速结果</span>`)}${closeBtn}</div>`
        + `</div>`
        + unratedNotice
        + `<div class="fp-mg">${metricsHtml}</div>`
        + `<div class="fp-speed-chart-box">${curveSvg}</div>`
        + roundsHtml
        + `</div>`;
    }

    const ranked = rankSpeedTestReports(speedHistory);
    let leaderboardHtml = '';
    if (ranked.length > 0) {
      const rows = ranked.map((item, idx) => {
        const cls = item.smoothness_grade ? (SMOOTH_CLASS[item.smoothness_grade] ?? 'info') : 'warn';
        const isCurrent =
          activeSpeedReport
          && isRankableSpeedReport(activeSpeedReport)
          && item.host_hint === activeSpeedReport.host_hint
          && item.model === activeSpeedReport.model
          && item.protocol === activeSpeedReport.protocol;
        return (
          `<tr class="${isCurrent ? 'is-current' : ''}">`
          + `<td class="num">#${idx + 1}</td>`
          + `<td><strong>${x(item.host_hint)}</strong><div class="fp-speed-sub">${x(middleEllipsisModel(item.model, 28))}</div></td>`
          + `<td>${x(item.protocol)}</td>`
          + `<td class="num"><strong>${item.decode_tps_avg != null ? item.decode_tps_avg.toFixed(1) : '未测'}</strong> <small>/ ${item.peak_tps != null ? item.peak_tps.toFixed(1) : '未测'}</small></td>`
          + `<td class="num">${item.ttft_p50_ms != null ? `${item.ttft_p50_ms}ms` : '未测'} <small>/ ${item.ttft_p95_ms != null ? `${item.ttft_p95_ms}ms` : '未测'}</small></td>`
          + `<td class="num">${item.tpot_avg_ms != null ? `${item.tpot_avg_ms.toFixed(1)}ms` : '未测'}</td>`
          + `<td class="num">${item.itl_jitter_ms != null ? `${item.itl_jitter_ms.toFixed(1)}ms` : '未测'} / ${item.max_stutter_ms != null ? `${item.max_stutter_ms}ms` : '未测'}</td>`
          + `<td>${T(cls, item.smoothness_grade ?? '未评级')}</td>`
          + `</tr>`
        );
      }).join('');
      leaderboardHtml =
        `<div class="fp-speed-board">`
        + `<div class="dash-section-head">`
        + `<span class="dash-section-title">多站测速横向对比榜（仅计入完整流式，已测 ${ranked.length} 站 · 按输出块统计）</span>`
        + `<div class="fp-va">${B('id="fpSpeedCompareCopyBtn"', `${renderIconHtml('copy', { size: 12 })}<span>复制对比摘要</span>`)}${B('id="fpSpeedClearHistoryBtn"', '清空对比榜')}</div>`
        + `</div>`
        + `<div class="fp-speed-table-wrap"><table class="dash-table fp-speed-table">`
        + `<thead><tr><th class="num">排名</th><th>站点 / 模型</th><th>协议</th><th class="num">Decode / 峰值 (tok/s)</th><th class="num">TTFT P50 / P95</th><th class="num">TPOT</th><th class="num">ITL 抖动 / 最大停顿</th><th>流畅度</th></tr></thead>`
        + `<tbody>${rows}</tbody>`
        + `</table></div>`
        + `</div>`;
    }

    host.innerHTML = reportHtml + leaderboardHtml;
    bindClose();

    $('fpSpeedCopyBtn')?.addEventListener('click', () => {
      if (!activeSpeedReport) return;
      const r = activeSpeedReport;
      if (!isRankableSpeedReport(r)) {
        copyWithFeedback('fpSpeedCopyBtn', [
          `【智枢测速记录（不参与排行）】${r.host_hint} · ${r.model} (${r.protocol})`,
          `状态：${r.sample_kind || '历史记录'} | 总耗时：${r.total_ms != null ? `${r.total_ms}ms` : '未测'} | 整体吞吐：${r.overall_tps != null ? `${r.overall_tps.toFixed(1)} tok/s` : '未测'}`,
          `说明：${r.unrated_reason || '指标不完整，未测 TTFT 与停顿'}`,
        ].join('\n'), '测速记录已复制');
        return;
      }
      copyWithFeedback('fpSpeedCopyBtn', [
        `【智枢 SSE 专项测速（按输出块统计）】${r.host_hint} · ${r.model} (${r.protocol})`,
        `流畅度：${r.smoothness_grade ?? '未评级'} | 完整流式：${r.rounds_succeeded}/${r.rounds_requested} 轮`,
        `TTFT：P50 ${r.ttft_p50_ms}ms / P95 ${r.ttft_p95_ms ?? r.ttft_p50_ms}ms`,
        `Decode TPS：${r.decode_tps_avg?.toFixed(1) ?? '未测'} tok/s（峰值 ${r.peak_tps?.toFixed(1) ?? '未测'} tok/s，已扣 TTFT）`,
        `TPOT：${r.tpot_avg_ms != null ? `${r.tpot_avg_ms.toFixed(1)} ms/tok` : '未测'} | ITL 抖动：${r.itl_jitter_ms != null ? `${r.itl_jitter_ms.toFixed(1)} ms` : '未测'} | 最大停顿：${r.max_stutter_ms != null ? `${r.max_stutter_ms} ms` : '未测'}`,
      ].join('\n'), '测速结果已复制');
    });

    $('fpSpeedCompareCopyBtn')?.addEventListener('click', () => {
      const txt = formatSpeedComparisonMarkdown(ranked);
      if (txt) copyWithFeedback('fpSpeedCompareCopyBtn', txt, '多站测速横向对比摘要已复制');
    });

    $('fpSpeedClearHistoryBtn')?.addEventListener('click', () => {
      speedHistory = [];
      activeSpeedReport = null;
      paintSpeedReport();
    });
  };

  const paintAll = () => {
    if (!viewActive) {
      dirtyWhileHidden = true;
      return;
    }
    syncTaskUi();
    const live = liveApiEps();
    const folded = foldedEps();
    const sum = $('fpAutoSummary');
    const ab = $<HTMLButtonElement>('fpAutoAllBtn');
    const rb = $<HTMLButtonElement>('fpRediscoverBtn');
    const bar = $('fpChannelsBar');
    const oauthCount = eps.filter((e) => !hiddenIds.has(e.id) && isOauthManaged(e)).length;
    if (sum) {
      sum.textContent = checkingHealth
        ? '正在并发探测渠道连通性，精准区分可用配置与失效配置…'
        : `已按 AI 软件分组 · ${live.length} 个可用配置支持一键验真与测速${oauthCount ? ` · ${oauthCount} 个内置订阅` : ''}${folded.length ? `（${folded.length} 个失效/停用/未启动已折叠）` : ''}`;
    }
    if (ab) {
      ab.disabled = probing || speedBusy;
      ab.innerHTML = probing
        ? '验真中…'
        : live.length
          ? `${renderIconHtml('bolt', { size: 14 })}<span>一键体检(${live.length})</span>`
          : `${renderIconHtml('bolt', { size: 14 })}<span>手动验真</span>`;
    }
    if (rb) { rb.disabled = checkingHealth || probing || speedBusy; rb.textContent = checkingHealth ? '实测中…' : '重扫实测'; }
    if (bar) paintChannels(bar);
    const bl = $('fpBaselinesList');
    if (bl) {
      bl.innerHTML = bases.length
        ? bases.map((b) => `<div class="fp-bi${b.id === baseId ? ' is-selected' : ''}"><div class="fp-bt"><span class="fp-bn">${renderBrandIconHtml(b.claimed_model, { size: 16 })}<strong>${x(b.name)}</strong></span><span class="fp-bm">${new Date(b.created_at_ms || Date.now()).toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' })}</span></div><div class="fp-ba">${B(`data-fp-u="${x(b.id)}"`, '设为基准')}${B(`data-fp-d="${x(b.id)}"`, '删除', ' fp-db')}</div></div>`).join('')
        : `<div class="fp-em">首次验真通过后自动留档，下次复检自动对比防降智。</div>`;
    }
    paintSavedRelays();
    paintManualChips();
    paintArchiveSection();
    paintReport();
    paintSpeedReport();
  };

  const copyReport = (r: FingerprintReport) => {
    const { pass, issue, uncovered } = buildStructuredVerifyChecks(r);
    copyWithFeedback('fpCopyBtn', [
      `【智枢模型验真】${r.digest}`,
      `${r.headline} (${r.confidence_score}/100)`,
      `请求:${r.metadata.requested_model} | 返回:${r.metadata.returned_model ?? '未回显'} | 耗时:${r.elapsed_ms ? `${(r.elapsed_ms / 1000).toFixed(1)}s` : `${r.metadata.ttft_ms}ms`}`,
      `通过(${pass.length}): ${pass.map((i) => i.title).join('、') || '无'}`,
      `异常(${issue.length}): ${issue.map((i) => `${i.title}(${i.actual})`).join('、') || '无'}`,
      `未覆盖(${uncovered.length}): ${uncovered.map((i) => i.title).join('、') || '无'}`,
      ...r.findings.map((f) => `- ${f}`),
    ].join('\n'), '验真报告已复制');
  };

  const saveBaseline = async (r: FingerprintReport) => {
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    try {
      const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model || r.metadata.returned_model || '模型'} (${r.host_hint})`, r);
      bases = [s, ...bases.filter((b) => b.id !== s.id)];
      baseId = s.id;
      paintAll();
      showToast('已存为基准，下次验真自动比对');
    } catch (e) { showToast(`保存失败：${formatIpcError(e)}`); }
  };

  const bindReportActions = (r: FingerprintReport) => {
    const req = batch[activeIdx]?.req;
    $('fpDeepBtn')?.addEventListener('click', () => { if (req) void runOne({ ...req, mode: 'deep', title: `${req.model || r.metadata.requested_model} 深度复检` }); });
    $('fpSaveBaselineBtn')?.addEventListener('click', () => void saveBaseline(r));
    $('fpCopyBtn')?.addEventListener('click', () => copyReport(r));
  };

  const paintReport = () => {
    const host = $('fpReportHost');
    if (!host) return;
    if (!viewActive) {
      dirtyWhileHidden = true;
      return;
    }
    if (task !== 'verify') {
      host.classList.add('hidden');
      host.hidden = true;
      return;
    }
    host.hidden = false;
    const closeBtn = `<span class="fp-cact">${B('id="fpCloseReportBtn"', '收起')}</span>`;
    const bindClose = () => {
      $('fpCloseReportBtn')?.addEventListener('click', () => { batch = []; report = null; paintReport(); });
    };
    if (probing) {
      const elapsedSec = timers.probe.start ? Math.max(0, Math.floor((Date.now() - timers.probe.start) / 1000)) : 0;
      host.classList.remove('hidden');
      host.innerHTML = `<div class="fp-ld"><span>正在验真「${x(title)}」· 已用时 <strong id="fpProbeElapsed">${elapsedSec}</strong>s · 并发执行协议/分词/工具/思考/分布探针…</span>${closeBtn}</div>`;
      bindClose();
      return;
    }
    if (!batch.length && !report) { host.classList.add('hidden'); host.innerHTML = ''; return; }
    host.classList.remove('hidden');
    const bHtml = batch.length > 1
      ? `<div class="fp-bs">${batch.map((it, i) => {
          const skipped = it.error === '本地服务未启动（已跳过）';
          const [t, c] = skipped ? ['已跳过', 'muted'] : it.error ? ['失败', 'err'] : it.report ? [`${(VM[it.report.verdict] ?? VM.collected)[0]} ${it.report.confidence_score}分`, (VM[it.report.verdict] ?? VM.collected)[1]] : ['待测', 'muted'];
          return `<button class="fp-ba2${i === activeIdx ? ' is-on' : ''}" type="button" data-fp-bi="${i}"><span>${x(it.label)}</span>${T(c, t)}</button>`;
        }).join('')}</div>`
      : '';
    const active = batch[activeIdx];
    const err = active?.error;
    if (err) {
      const isSkip = err === '本地服务未启动（已跳过）';
      const detailHtml = !isSkip && active?.errorDetail
        ? `<details class="tech-details" style="flex-basis:100%"><summary>技术详情</summary><pre>${x(active.errorDetail)}</pre></details>`
        : '';
      host.innerHTML = `${bHtml}<div class="fp-vb is-${isSkip ? 'info' : 'err'}"><div class="fp-vm"><span class="fp-vp is-${isSkip ? 'info' : 'err'}">${isSkip ? '未启动' : '连接失败'}</span><strong class="fp-vt">${x(active.label)}</strong></div>${closeBtn}<span class="fp-kh" style="flex-basis:100%">${x(err)}</span>${detailHtml}</div>`;
      bindClose();
      return;
    }
    const r = report;
    if (!r) { host.classList.add('hidden'); host.innerHTML = ''; return; }
    const [vl, vc] = VM[r.verdict] ?? VM.collected;
    const capTag = (prefix: string, cap?: { status: string; detail: string }) => {
      if (!cap) return T('muted', `${prefix}:未测`);
      const [t, c] = CAP[cap.status] ?? [cap.status, 'muted'];
      return T(c, `${prefix}:${t}`);
    };
    const inj = r.metadata.prompt_injection_suspected;
    const hiTok = r.tokenizer.hi_prompt_tokens;
    const injVal = inj ? `疑似注入提示词（输入 ${hiTok ?? '—'} tokens）` : `正常 · 无隐藏注入（仅 ${hiTok ?? '—'} tokens）`;
    const injTag = inj ? T('warn', '疑似注入') : T('ok', '无注入');
    const speed = r.metadata.tok_per_sec != null ? ` · ${Math.round(r.metadata.tok_per_sec)} tok/s` : '';
    const elapsedBadge = r.elapsed_ms != null && r.elapsed_ms > 0 ? ` · 用时 ${(r.elapsed_ms / 1000).toFixed(1)}s` : '';
    const cells = r.behavioral.map((c) => {
      const es = Object.entries(c.counts).sort((a, b) => b[1] - a[1]).slice(0, 4);
      const tot = Math.max(1, c.samples);
      const bars = es.length ? es.map(([t, n]) => { const pct = Math.round((n / tot) * 100); return `<div class="fp-dr"><span class="fp-dt">${x(t)}</span><div class="fp-dk"><div class="fp-df" style="width:${pct}%"></div></div><span class="fp-dp">${pct}%</span></div>`; }).join('') : `<div class="fp-es">无采样</div>`;
      return `<div class="fp-cc"><div class="fp-ch"><span>${x(c.title)}</span><small>${c.jsd_vs_baseline != null ? `差异 ${c.jsd_vs_baseline.toFixed(3)}` : `熵 ${c.entropy_bits.toFixed(2)}`}</small></div><div class="fp-dl">${bars}</div></div>`;
    }).join('');
    const hdrs = r.metadata.headers_observed.length ? `<div class="fp-hs">${r.metadata.headers_observed.slice(0, 6).map((h) => `<span class="fp-hc" title="${x(h.value)}">${x(h.name)}: ${x(h.value.slice(0, 22))}</span>`).join('')}</div>` : '';
    const autoHint = r.metadata.auto_resolved_model ? `<div class="fp-auto-hint">已自动匹配该渠道真实可用模型：${x(r.metadata.auto_resolved_model)}</div>` : '';
    const capsCard = `<div class="fp-mt"><small>原生能力核验</small><div class="fp-mt-tags">${capTag('工具', r.capabilities.tool_use)}${capTag('思考', r.capabilities.thinking)}${capTag('缓存', r.capabilities.prompt_cache)}</div><span>共测 ${r.total_requests} 题（${r.failed_requests} 失败）${elapsedBadge}</span></div>`;
    const checksGridHtml = renderStructuredChecksHtml(r);
    host.innerHTML =
      `${bHtml}`
      + `<div class="fp-vb is-${vc}">`
      + `<div class="fp-vm"><span class="fp-vp is-${vc}">${x(vl)} · ${r.confidence_score}分</span><strong class="fp-vt">${x(r.headline)}</strong></div>`
      + `<div class="fp-va">${r.mode === 'quick' && active?.req ? B('id="fpDeepBtn"', '深度复检') : ''}${B('id="fpSaveBaselineBtn"', '存为基准')}${B('id="fpCopyBtn"', `${renderIconHtml('copy', { size: 12 })}<span>复制报告</span>`)}${closeBtn}</div>`
      + `</div>`
      + autoHint
      + `<div class="fp-mg">`
      + M('模型与路由回显', x(r.metadata.returned_model || '未回显'), `${x(r.metadata.channel_hint)} · 首字 ${r.metadata.ttft_ms}ms${speed}`)
      + M('隐藏提示词检查', x(injVal), injTag)
      + M('分词器特征', x(r.tokenizer.pure_delta_tokens != null ? `切词 Δ${r.tokenizer.pure_delta_tokens}` : '未返回切词数'), x(r.tokenizer.family_hint || '与官方切词差异越小越可信'))
      + capsCard
      + M('前后防降智对比', r.comparison ? `相似 ${r.comparison.similarity_pct}%` : '暂无基线', r.comparison ? x(r.comparison.baseline_name) : '建议存为基准以便复检比对')
      + `</div>`
      + checksGridHtml
      + `<details class="fp-det"><summary>专业技术取证（6 组单 Token 分布、响应头与综合发现 · ${x(r.digest)}）</summary>`
      + (r.findings.length ? `<ul class="fp-fn">${r.findings.map((f) => `<li>${x(f)}</li>`).join('')}</ul>` : '')
      + `<div class="fp-cg">${cells}</div>${hdrs}</details>`;
    bindReportActions(r);
    bindClose();
  };

  const autoSave = async (r: FingerprintReport) => {
    if (!isTauriRuntime() || r.failed_requests > 0 || !r.metadata.model_echo_match || r.verdict === 'mismatch') return;
    if (bases.some((b) => b.claimed_model.toLowerCase() === r.metadata.requested_model.toLowerCase() && b.host_hint.toLowerCase() === r.host_hint.toLowerCase())) return;
    try { const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model} (${r.host_hint})`, r); bases = [s, ...bases.filter((b) => b.id !== s.id)]; } catch {}
  };

  const demoteOnProbeFailure = (epId: string, errMsg: string): boolean => {
    if (!epId) return false;
    const prev = healthMap.get(epId);
    const make = (health_status: string, health_reason: string): EndpointHealthResult => ({
      endpoint_id: epId,
      health_status,
      health_reason,
      latency_ms: prev?.latency_ms ?? 0,
      live_models: prev?.live_models ?? [],
    });
    if (AUTH_FAIL_RE.test(errMsg)) {
      healthMap.set(epId, make('auth_failed', '实测认证失败：密钥已失效或无权限'));
      return true;
    }
    if (QUOTA_FAIL_RE.test(errMsg)) {
      healthMap.set(epId, make('quota_exhausted', '实测提示余额不足或额度已耗尽'));
      return true;
    }
    return false;
  };

  const promoteOnProbeSuccess = (epId: string, ttftMs: number): boolean => {
    if (!epId) return false;
    const ep = eps.find((k) => k.id === epId);
    const wasDead = ep ? isDeadStatus(healthOf(ep).status) : false;
    const prev = healthMap.get(epId);
    const hit: EndpointHealthResult = {
      endpoint_id: epId,
      health_status: 'alive',
      health_reason: null,
      latency_ms: Math.max(0, Math.round(ttftMs || prev?.latency_ms || 0)),
      live_models: prev?.live_models?.length ? prev.live_models : ep?.available_models ?? [],
    };
    healthMap.set(epId, hit);
    if (ep) syncHealthToEndpoint(ep, hit);
    return wasDead;
  };

  const syncHealthToEndpoint = (ep: DiscoveredEndpoint, hit: EndpointHealthResult) => {
    ep.health_status = hit.health_status;
    ep.health_reason = hit.health_reason;
    if (hit.live_models?.length) {
      epModelsMap.set(ep.id, hit.live_models);
      ep.available_models = hit.live_models;
      if (!epSelectedModel.get(ep.id)) epSelectedModel.set(ep.id, defaultModelFor(ep));
    }
  };

  const runHealthCheck = async (notify = false, force = false) => {
    if (!isTauriRuntime()) return;
    checkingHealth = true;
    paintAll();
    if (notify) showToast('正在并发发送极简连通性探测，区分可用配置与失效配置…');
    try {
      const list = await ipc.checkFingerprintEndpointsHealth(force);
      for (const item of list ?? []) {
        healthMap.set(item.endpoint_id, item);
        const ep = eps.find((k) => k.id === item.endpoint_id);
        if (ep) syncHealthToEndpoint(ep, item);
      }
    } catch { /* 实测异常时保持原有展示，不打扰用户 */ }
    checkingHealth = false;
    paintAll();
    if (notify) {
      const deadCount = eps.filter((e) => !hiddenIds.has(e.id) && isDeadStatus(healthOf(e).status) && e.source_label !== '本地推理引擎').length;
      showToast(`探测完成：${liveApiEps().length} 个可用配置，${deadCount} 个失效/停用/未启动已折叠`);
    }
  };

  const runOne = async (o: RunReq & { mode: 'quick' | 'deep'; title: string }) => {
    if (probing) return showToast('正在执行模型验真，请稍候…');
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    if (task !== 'verify') {
      task = 'verify';
      syncTaskUi();
    }
    probing = true;
    probingEpId = o.epId || '';
    title = o.title;
    batch = [];
    activeIdx = 0;
    report = null;
    startProbeTimer();
    paintAll();
    scrollTopTo('fpReportHost');
    showToast(`正在验真「${o.title}」…`);
    try {
      const r = await ipc.runModelFingerprint({
        protocol: o.protocol,
        base_url: o.base_url,
        api_key: o.api_key,
        endpoint_id: o.epId || null,
        model: o.model,
        mode: o.mode,
        baseline_id: baseId || null,
      });
      report = r;
      batch = [{ label: o.title, report: r, req: { epId: o.epId, protocol: o.protocol, base_url: o.base_url, api_key: o.api_key, model: o.model } }];
      const promoted = promoteOnProbeSuccess(o.epId, r.metadata.ttft_ms);
      remember(r.metadata.returned_model || o.model || o.epId, r);
      await autoSave(r);
      const srId = o.savedRelayId || (o.epId.startsWith('saved:') ? o.epId.slice(6) : '');
      if (srId) {
        try {
          savedRelays = await ipc.recordSavedRelayResult(srId, r.verdict, r.confidence_score, r.metadata.returned_model || r.metadata.requested_model || o.model);
        } catch {}
      }
      showToast(`验真完成：${(VM[r.verdict] ?? VM.collected)[0]} (${r.confidence_score}分)${promoted ? '，已自动恢复至可用区' : ''}`);
    } catch (e) {
      const parts = extractErrorParts(e);
      batch = [{ label: o.title, error: parts.message, errorDetail: parts.detail }];
      report = null;
      const demoted = demoteOnProbeFailure(o.epId, `${parts.message}\n${parts.detail ?? ''}`);
      showToast(demoted ? '该配置余额不足或未授权，已移入底部「已失效配置」折叠区' : `验真失败：${parts.message}`);
    } finally {
      stopProbeTimer();
      probing = false;
      probingEpId = '';
      paintAll();
      scrollTopTo('fpReportHost');
    }
  };

  const runSpeedTest = async (o: {
    epId: string;
    protocol: Proto;
    base_url: string;
    api_key: string | null;
    model: string;
    title: string;
  }) => {
    if (speedBusy) return showToast('正在执行流式测速，请稍候…');
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    if (task !== 'speed') {
      task = 'speed';
      syncTaskUi();
    }
    speedBusy = true;
    speedEpId = o.epId || '';
    speedTitle = o.title;
    speedError = null;
    startSpeedTimer();
    paintAll();
    scrollTopTo('fpSpeedHost');
    showToast(`正在对「${o.title}」执行 ${speedRounds} 轮流式测速…`);
    try {
      const res = await ipc.runModelSpeedTest({
        protocol: o.protocol,
        base_url: o.base_url,
        api_key: o.api_key,
        endpoint_id: o.epId || null,
        model: o.model,
        rounds: speedRounds,
        max_tokens: 160,
      });
      activeSpeedReport = res;
      if (isRankableSpeedReport(res)) {
        speedHistory = [
          res,
          ...speedHistory.filter(
            (item) => !(item.host_hint === res.host_hint && item.model === res.model && item.protocol === res.protocol),
          ),
        ].slice(0, 12);
      }
      if (shouldPromoteSpeedResult(res) && res.ttft_p50_ms != null) {
        promoteOnProbeSuccess(o.epId, res.ttft_p50_ms);
      }
      if (isRankableSpeedReport(res)) {
        showToast(`测速完成：Decode ${res.decode_tps_avg?.toFixed(1) ?? '未测'} tok/s · TTFT ${res.ttft_p50_ms}ms · ${res.smoothness_grade ?? '未评级'}`);
      } else if (res.sample_kind === 'non_stream') {
        showToast(`已返回非流式响应（整体吞吐 ${res.overall_tps != null ? `${res.overall_tps.toFixed(1)} tok/s` : '未测'}，未测 TTFT 与停顿，不参与排行）`);
      } else {
        showToast(`测速未完整完成（${res.sample_kind === 'timeout' ? '超时中断' : '样本不足/中断'}，已保留已收数据，不参与排行）`);
      }
    } catch (e) {
      const parts = extractErrorParts(e);
      speedError = { title: o.title, message: parts.message, detail: parts.detail };
      showToast(`测速失败：${parts.message}`);
    } finally {
      stopSpeedTimer();
      speedBusy = false;
      speedEpId = '';
      paintAll();
      scrollTopTo('fpSpeedHost');
    }
  };

  const friendlyError = (e: DiscoveredEndpoint, err: unknown) => {
    const msg = formatIpcError(err);
    const local = e.is_local || isLocalEngine(e);
    return local && /(ECONNREFUSED|refused|connect|连接|拒绝|127\.0\.0\.1|localhost|not running|未启动)/i.test(msg) ? '本地服务未启动（已跳过）' : msg;
  };

  const runAll = async () => {
    if (probing) return showToast('正在执行模型验真，请稍候…');
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    if (task !== 'verify') {
      task = 'verify';
      syncTaskUi();
    }
    const live = liveApiEps();
    if (!live.length) { toggleManual(true); return showToast('暂无可用渠道，已展开手动验真台'); }
    probing = true;
    probingEpId = '';
    batch = [];
    activeIdx = 0;
    report = null;
    startProbeTimer();
    scrollTopTo('fpReportHost');
    showToast(`开始依次验真 ${live.length} 个可用配置…`);
    let demotedCount = 0;
    try {
      for (const ep of live) {
        const m = bestModel(ep) || '';
        const lbl = epTitle(ep, m);
        probingEpId = ep.id;
        title = lbl;
        paintAll();
        const req: RunReq = { epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m };
        try {
          const r = await ipc.runModelFingerprint({ protocol: ep.protocol, base_url: ep.base_url, api_key: null, endpoint_id: ep.id, model: m, mode: 'quick', baseline_id: null });
          promoteOnProbeSuccess(ep.id, r.metadata.ttft_ms);
          batch.push({ label: lbl, report: r, req });
          remember(r.metadata.returned_model || m || ep.id, r);
          await autoSave(r);
        } catch (e) {
          const parts = extractErrorParts(e);
          const msg = friendlyError(ep, e);
          batch.push({
            label: lbl,
            error: msg,
            errorDetail: msg === '本地服务未启动（已跳过）' ? null : parts.detail,
            req,
          });
          if (demoteOnProbeFailure(ep.id, `${parts.message}\n${parts.detail ?? ''}`)) demotedCount += 1;
        }
      }
      const firstOk = batch.findIndex((b) => b.report);
      activeIdx = firstOk >= 0 ? firstOk : 0;
      report = batch[activeIdx]?.report ?? null;
      const okCount = batch.filter((b) => b.report).length;
      const demotedHint = demotedCount ? `，${demotedCount} 个失效配置已自动折叠` : '';
      showToast(`一键体检完成：${okCount}/${batch.length} 渠道通过${demotedHint}`);
    } finally {
      stopProbeTimer();
      probing = false;
      probingEpId = '';
      paintAll();
      scrollTopTo('fpReportHost');
    }
  };

  const fetchManualModels = async () => {
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    const p = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'auto';
    const baseRaw = $<HTMLInputElement>('fpBaseUrl')?.value.trim() || '';
    const key = $<HTMLInputElement>('fpApiKey')?.value.trim() || null;
    const savedEp = !key && activeSavedRelayId ? `saved:${activeSavedRelayId}` : null;
    if (!baseRaw && !savedEp) return showToast('请先贴入中转站网址（如 https://api.xxx.com/v1）');
    showToast('正在自动探测协议并拉取可用模型…');
    try {
      const res = await ipc.listFingerprintModels({ protocol: p, base_url: baseRaw, api_key: key, endpoint_id: savedEp });
      const models = res.models ?? [];
      manualModels = models;
      manualModelsSource = res.source || 'live_api';
      selectedManualModels.clear();
      const mod = $<HTMLInputElement>('fpModel');
      const typedModel = mod?.value.trim() || '';
      if (typedModel && models.includes(typedModel)) {
        selectedManualModels.add(typedModel);
      } else if (models.length) {
        selectedManualModels.add(models[0]);
      }
      if (res.detected_protocol && p === 'auto') {
        const pr = $<HTMLSelectElement>('fpProtocol');
        if (pr && (res.detected_protocol === 'openai' || res.detected_protocol === 'anthropic' || res.detected_protocol === 'gemini')) {
          pr.value = res.detected_protocol;
        }
      }
      const dl = $('fpModelList');
      if (dl) dl.innerHTML = models.map((m) => `<option value="${x(m)}"></option>`).join('');
      if (mod && !typedModel && models.length) mod.value = models[0];
      paintManualChips();
      const protoLabel = res.detected_protocol === 'anthropic' ? 'Claude 接口' : res.detected_protocol === 'gemini' ? 'Gemini 接口' : 'OpenAI 兼容';
      if (models.length && manualModelsSource === 'live_api') {
        showToast(`已自动识别为 ${protoLabel} · 拉取到 ${models.length} 个模型，可勾选批量验真`);
      } else if (models.length) {
        showToast(res.warning || `在线模型列表不可用，已提供 ${models.length} 个兜底候选`);
      } else {
        showToast(res.warning || '未拉取到模型，请检查网址与密钥是否正确');
      }
    } catch (e) { showToast(`拉取失败：${formatIpcError(e)}`); }
  };

  const runManualBatch = async (modelsToTest: string[]) => {
    if (probing) return showToast('正在执行模型验真，请稍候…');
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    if (task !== 'verify') {
      task = 'verify';
      syncTaskUi();
    }
    const p = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'auto';
    const base = $<HTMLInputElement>('fpBaseUrl')?.value.trim() || '';
    const key = $<HTMLInputElement>('fpApiKey')?.value.trim() || null;
    const epId = !key && activeSavedRelayId ? `saved:${activeSavedRelayId}` : '';
    if (!base && !epId) return showToast('请先贴入中转站网址');
    const list = modelsToTest.slice(0, 6);
    probing = true;
    probingEpId = epId;
    batch = [];
    activeIdx = 0;
    report = null;
    startProbeTimer();
    paintAll();
    scrollTopTo('fpReportHost');
    showToast(`开始批量验真 ${list.length} 个模型…`);
    try {
      for (const m of list) {
        title = m;
        paintAll();
        const req: RunReq = { epId, protocol: p, base_url: base, api_key: key, model: m, savedRelayId: activeSavedRelayId || undefined };
        try {
          const r = await ipc.runModelFingerprint({ protocol: p, base_url: base, api_key: key, endpoint_id: epId || null, model: m, mode, baseline_id: baseId || null });
          batch.push({ label: m, report: r, req });
          remember(r.metadata.returned_model || m, r);
          await autoSave(r);
          if (activeSavedRelayId) {
            try { savedRelays = await ipc.recordSavedRelayResult(activeSavedRelayId, r.verdict, r.confidence_score, r.metadata.returned_model || m); } catch {}
          }
        } catch (e) {
          batch.push({ label: m, error: formatIpcError(e), req });
        }
      }
      const firstOk = batch.findIndex((b) => b.report);
      activeIdx = firstOk >= 0 ? firstOk : 0;
      report = batch[activeIdx]?.report ?? null;
      const okCount = batch.filter((b) => b.report).length;
      showToast(`批量验真完成：${okCount}/${list.length} 个模型已出报告`);
    } finally {
      stopProbeTimer();
      probing = false;
      probingEpId = '';
      paintAll();
      scrollTopTo('fpReportHost');
    }
  };

  const saveCurrentRelay = async () => {
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    const base = $<HTMLInputElement>('fpBaseUrl')?.value.trim() || '';
    const key = $<HTMLInputElement>('fpApiKey')?.value.trim() || '';
    const proto = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'auto';
    const model = $<HTMLInputElement>('fpModel')?.value.trim() || '';
    if (!base) return showToast('请先贴入中转站网址');
    if (!key && !activeSavedRelayId) return showToast('请先贴入 API 密钥再收藏');
    const defaultHost = base.replace(/^https?:\/\//i, '').split('/')[0] || '中转站';
    try {
      const wasEdit = Boolean(activeSavedRelayId);
      savedRelays = await ipc.saveRelayStation({
        id: activeSavedRelayId || null,
        name: defaultHost,
        protocol: proto,
        baseUrl: base,
        apiKey: key || null,
        defaultModel: model || null,
      });
      if (!wasEdit || !savedRelays.some((r) => r.id === activeSavedRelayId)) {
        activeSavedRelayId = savedRelays[0]?.id ?? '';
      }
      paintSavedRelays();
      showToast(`已加密收藏「${defaultHost}」，密钥由系统安全凭据库本地加密保护`);
    } catch (e) {
      showToast(`收藏失败：${formatIpcError(e)}`);
    }
  };

  const openOauthRelay = (e: DiscoveredEndpoint) => {
    activeSavedRelayId = '';
    paintSavedRelays();
    const m = bestModel(e) || e.model_hint || '';
    const p = protoOf(m, e.protocol);
    const pr = $<HTMLSelectElement>('fpProtocol'); if (pr) pr.value = p;
    const u = $<HTMLInputElement>('fpBaseUrl'); if (u && !u.value.trim()) u.value = urlOf(p);
    const mod = $<HTMLInputElement>('fpModel'); if (mod) mod.value = m;
    toggleManual(true);
    showToast(`已展开验真台（已按模型自动匹配协议，预填：${m || '自动识别'}）`);
  };

  const pickModel = (model: string, provider?: string, cid?: string) => {
    bind();
    const clean = model.trim();
    if (!clean) return;
    activeSavedRelayId = '';
    paintSavedRelays();
    const ep = cid ? epFor(cid, clean) : undefined;
    if (ep && isDeadStatus(healthOf(ep).status)) {
      toggleManual(true);
      const mod = $<HTMLInputElement>('fpModel'); if (mod) mod.value = clean;
      $('fpWorkbench')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
      return showToast(`「${clean}」原渠道已失效，已展开验真台，填入同款中转网址即可验真`);
    }
    if (ep) return void runOne({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: clean, mode: 'quick', title: epTitle(ep, clean) });
    const p = protoOf(clean, provider);
    const pr = $<HTMLSelectElement>('fpProtocol');
    const u = $<HTMLInputElement>('fpBaseUrl');
    const mod = $<HTMLInputElement>('fpModel');
    if (pr) pr.value = p;
    if (u) u.value = urlOf(p);
    if (mod) mod.value = clean;
    toggleManual(true);
    $('fpWorkbench')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    showToast(`「${clean}」为客户端托管登录；如需测第三方中转站，填好网址密钥点开始即可`);
  };

  const bind = () => {
    if (bound) return;
    bound = true;

    const speedHostEl = $('fpSpeedHost');
    if (speedHostEl && typeof ResizeObserver !== 'undefined') {
      speedResizeObserver = new ResizeObserver(() => {
        if (!viewActive || (!activeSpeedReport && !speedHistory.length)) return;
        if (speedResizeTimer !== null) clearTimeout(speedResizeTimer);
        speedResizeTimer = setTimeout(() => {
          speedResizeTimer = null;
          if (viewActive) paintSpeedReport();
        }, 120);
      });
      speedResizeObserver.observe(speedHostEl);
    }

    const bindSegKeyNav = (controlAttr: string) => {
      const groupEl = document.querySelector(`[data-control="${controlAttr}"]`);
      groupEl?.addEventListener('keydown', (e) => {
        if (typeof KeyboardEvent === 'undefined' || !(e instanceof KeyboardEvent)) return;
        const btns = Array.from(groupEl.querySelectorAll<HTMLButtonElement>('.seg-btn'));
        if (!btns.length) return;
        const idx = typeof HTMLButtonElement !== 'undefined' && e.target instanceof HTMLButtonElement ? btns.indexOf(e.target) : -1;
        if (idx < 0) return;
        const nextIdx = e.key === 'Home'
          ? 0
          : e.key === 'End'
            ? btns.length - 1
            : e.key === 'ArrowLeft'
              ? (idx - 1 + btns.length) % btns.length
              : e.key === 'ArrowRight'
                ? (idx + 1) % btns.length
                : -1;
        if (nextIdx >= 0) {
          e.preventDefault();
          btns[nextIdx].focus();
          btns[nextIdx].click();
        }
      });
    };

    $('fpAutoAllBtn')?.addEventListener('click', () => void runAll());
    $('fpManualToggle')?.addEventListener('click', () => toggleManual());
    $<HTMLSelectElement>('fpProtocol')?.addEventListener('change', (e) => {
      const u = $<HTMLInputElement>('fpBaseUrl');
      if (u && !u.value.trim() && typeof HTMLSelectElement !== 'undefined' && e.target instanceof HTMLSelectElement) u.value = urlOf(e.target.value);
    });
    document.querySelector('[data-control="fpTask"]')?.addEventListener('click', (e) => {
      const b = typeof Element !== 'undefined' && e.target instanceof Element ? e.target.closest<HTMLElement>('.seg-btn') : null;
      if (!b) return;
      const nextTask = b.dataset.task === 'speed' ? 'speed' : 'verify';
      if (nextTask === task) return;
      task = nextTask;
      syncTaskUi();
      paintManualChips();
      paintReport();
      paintSpeedReport();
    });
    document.querySelector('[data-control="fpMode"]')?.addEventListener('click', (e) => {
      const b = typeof Element !== 'undefined' && e.target instanceof Element ? e.target.closest<HTMLElement>('.seg-btn') : null;
      if (!b) return;
      mode = b.dataset.mode === 'deep' ? 'deep' : 'quick';
      document.querySelectorAll('[data-control="fpMode"] .seg-btn').forEach((n) => {
        if (isHtmlEl(n)) {
          const active = n.dataset.mode === mode;
          n.classList.toggle('active', active);
          if (typeof n.setAttribute === 'function') n.setAttribute('aria-pressed', String(active));
        }
      });
    });
    document.querySelector('[data-control="fpSpeedRounds"]')?.addEventListener('click', (e) => {
      const b = typeof Element !== 'undefined' && e.target instanceof Element ? e.target.closest<HTMLElement>('.seg-btn') : null;
      if (!b) return;
      speedRounds = b.dataset.rounds === '3' ? 3 : 1;
      document.querySelectorAll('[data-control="fpSpeedRounds"] .seg-btn').forEach((n) => {
        if (isHtmlEl(n)) {
          const active = n.dataset.rounds === String(speedRounds);
          n.classList.toggle('active', active);
          if (typeof n.setAttribute === 'function') n.setAttribute('aria-pressed', String(active));
        }
      });
    });
    bindSegKeyNav('fpTask');
    bindSegKeyNav('fpMode');
    bindSegKeyNav('fpSpeedRounds');
    syncTaskUi();
    $('fpFetchModelsBtn')?.addEventListener('click', () => void fetchManualModels());
    $('fpSaveRelayBtn')?.addEventListener('click', () => void saveCurrentRelay());

    const handleSmartPaste = (ev: ClipboardEvent) => {
      const raw = ev.clipboardData?.getData('text') ?? '';
      const parsed = parseSmartRelayPaste(raw);
      if (!parsed || (!parsed.baseUrl && !parsed.apiKey)) return;
      if (parsed.baseUrl && parsed.apiKey) {
        ev.preventDefault();
        const uEl = $<HTMLInputElement>('fpBaseUrl');
        const kEl = $<HTMLInputElement>('fpApiKey');
        const pEl = $<HTMLSelectElement>('fpProtocol');
        if (uEl) uEl.value = parsed.baseUrl;
        if (kEl) kEl.value = parsed.apiKey;
        if (pEl && parsed.protocol) pEl.value = parsed.protocol;
        activeSavedRelayId = '';
        paintSavedRelays();
        showToast('已自动识别并拆分中转站网址与密钥');
      }
    };
    $<HTMLInputElement>('fpBaseUrl')?.addEventListener('paste', handleSmartPaste);
    $<HTMLInputElement>('fpApiKey')?.addEventListener('paste', handleSmartPaste);
    $<HTMLInputElement>('fpBaseUrl')?.addEventListener('input', () => {
      if (activeSavedRelayId) {
        activeSavedRelayId = '';
        paintSavedRelays();
      }
    });
    $<HTMLInputElement>('fpModel')?.addEventListener('input', () => {
      if (activeSavedRelayId) {
        activeSavedRelayId = '';
        paintSavedRelays();
      }
    });
    $<HTMLInputElement>('fpApiKey')?.addEventListener('input', (e) => {
      const val = (e.target as HTMLInputElement).value.trim();
      if (!val && activeSavedRelayId) {
        activeSavedRelayId = '';
        paintSavedRelays();
      }
    });

    const readManualReq = () => {
      const p = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'auto';
      const baseRaw = $<HTMLInputElement>('fpBaseUrl')?.value.trim() || '';
      const keyRaw = $<HTMLInputElement>('fpApiKey')?.value.trim() || null;
      const savedEp = !keyRaw && activeSavedRelayId ? `saved:${activeSavedRelayId}` : '';
      const m = $<HTMLInputElement>('fpModel')?.value.trim() || [...selectedManualModels][0] || '';
      return { p, baseRaw, keyRaw, savedEp, m };
    };

    $('fpRunBtn')?.addEventListener('click', () => {
      if (selectedManualModels.size > 1) {
        void runManualBatch([...selectedManualModels]);
        return;
      }
      const { p, baseRaw, keyRaw, savedEp, m } = readManualReq();
      if (!baseRaw && !savedEp) return showToast('请先粘贴中转站网址（如 https://api.xxx.com/v1）');
      void runOne({
        epId: savedEp,
        protocol: p,
        base_url: baseRaw,
        api_key: keyRaw,
        model: m,
        mode,
        title: m || `${baseRaw.replace(/^https?:\/\//i, '').split('/')[0] || '中转站'}（自动选模）`,
        savedRelayId: activeSavedRelayId || undefined,
      });
    });

    $('fpSpeedBtn')?.addEventListener('click', () => {
      const { p, baseRaw, keyRaw, savedEp, m } = readManualReq();
      if (!baseRaw && !savedEp) return showToast('请先粘贴中转站网址（如 https://api.xxx.com/v1）');
      void runSpeedTest({
        epId: savedEp,
        protocol: p,
        base_url: baseRaw,
        api_key: keyRaw,
        model: m,
        title: m || `${baseRaw.replace(/^https?:\/\//i, '').split('/')[0] || '中转站'}`,
      });
    });

    $('fpModelChips')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null;
      if (el?.closest('#fpBatchManualBtn')) {
        void runManualBatch([...selectedManualModels]);
        return;
      }
      const chip = el?.closest<HTMLElement>('[data-fp-mchip]');
      if (!chip) return;
      const m = chip.dataset.fpMchip ?? '';
      if (!m) return;
      if (selectedManualModels.has(m)) {
        selectedManualModels.delete(m);
      } else {
        if (selectedManualModels.size >= 6) return showToast('单次批量验真最多勾选 6 个模型');
        selectedManualModels.add(m);
      }
      const mod = $<HTMLInputElement>('fpModel');
      if (mod) mod.value = [...selectedManualModels][0] ?? '';
      paintManualChips();
    });

    $('fpSavedRelaysBar')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null;
      const speedBtn = el?.closest<HTMLElement>('[data-fp-sr-speed]');
      if (speedBtn) {
        const sr = savedRelays.find((r) => r.id === speedBtn.dataset.fpSrSpeed);
        if (!sr) return;
        activeSavedRelayId = sr.id;
        void runSpeedTest({
          epId: `saved:${sr.id}`,
          protocol: (sr.protocol as Proto) || 'auto',
          base_url: sr.base_url,
          api_key: null,
          model: sr.default_model || sr.last_model || '',
          title: `${sr.name} · ${sr.default_model || sr.last_model || '自动选模'}`,
        });
        return;
      }
      const runBtn = el?.closest<HTMLElement>('[data-fp-sr-run]');
      if (runBtn) {
        const sr = savedRelays.find((r) => r.id === runBtn.dataset.fpSrRun);
        if (!sr) return;
        activeSavedRelayId = sr.id;
        void runOne({
          epId: `saved:${sr.id}`,
          protocol: (sr.protocol as Proto) || 'auto',
          base_url: sr.base_url,
          api_key: null,
          model: sr.default_model || sr.last_model || '',
          mode,
          title: `${sr.name} · ${sr.default_model || sr.last_model || '自动选模'}`,
          savedRelayId: sr.id,
        });
        return;
      }
      const loadBtn = el?.closest<HTMLElement>('[data-fp-sr-load]');
      if (loadBtn) {
        const sr = savedRelays.find((r) => r.id === loadBtn.dataset.fpSrLoad);
        if (!sr) return;
        activeSavedRelayId = sr.id;
        const uEl = $<HTMLInputElement>('fpBaseUrl');
        const kEl = $<HTMLInputElement>('fpApiKey');
        const pEl = $<HTMLSelectElement>('fpProtocol');
        const mEl = $<HTMLInputElement>('fpModel');
        if (uEl) uEl.value = sr.base_url;
        if (kEl) { kEl.value = ''; kEl.placeholder = `已加密保存（${sr.key_masked}，留空直接使用已存密钥）`; }
        if (pEl) pEl.value = sr.protocol || 'auto';
        if (mEl) mEl.value = sr.default_model || sr.last_model || '';
        paintSavedRelays();
        showToast(`已载入「${sr.name}」，直接点「一键验真」或「专项测速」即可`);
        return;
      }
      const delBtn = el?.closest<HTMLElement>('[data-fp-sr-del]');
      if (delBtn && isTauriRuntime()) {
        const id = delBtn.dataset.fpSrDel ?? '';
        void ipc.deleteSavedRelay(id).then((list) => {
          savedRelays = list;
          if (activeSavedRelayId === id) activeSavedRelayId = '';
          paintSavedRelays();
          showToast('已从加密收藏夹移除');
        }).catch((err) => showToast(`删除失败：${formatIpcError(err)}`));
      }
    });
    $('fpRediscoverBtn')?.addEventListener('click', () => { loaded = false; void ensureLoaded(true, true); });
    $('fpChannelsBar')?.addEventListener('change', (e) => {
      const sel = e.target instanceof Element ? e.target.closest<HTMLSelectElement>('[data-fp-sel]') : null;
      if (!sel) return;
      const id = sel.dataset.fpSel ?? '';
      if (id) epSelectedModel.set(id, sel.value);
    });
    $('fpChannelsBar')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null;
      const lm = el?.closest<HTMLElement>('[data-fp-lm]');
      if (lm) { const ep = eps.find((k) => k.id === lm.dataset.fpLm); if (ep) void fetchModelsFor(ep, false); return; }
      const hb = el?.closest<HTMLElement>('[data-fp-hide]');
      if (hb) {
        const id = hb.dataset.fpHide ?? '';
        if (id) {
          const ep = eps.find((k) => k.id === id);
          hiddenIds.add(id);
          saveHiddenIds();
          paintAll();
          showToast(`已隐藏「${ep?.agent_display_name || ep?.label || '该配置'}」，可在底部折叠区随时恢复`);
        }
        return;
      }
      const ub = el?.closest<HTMLElement>('[data-fp-unhide]');
      if (ub) {
        const id = ub.dataset.fpUnhide ?? '';
        if (id) {
          const ep = eps.find((k) => k.id === id);
          hiddenIds.delete(id);
          saveHiddenIds();
          paintAll();
          showToast(`已恢复「${ep?.agent_display_name || ep?.label || '该配置'}」`);
        }
        return;
      }
      const ot = el?.closest<HTMLElement>('[data-fp-oauth-test]');
      if (ot) { const ep = eps.find((k) => k.id === ot.dataset.fpOauthTest); if (ep) openOauthRelay(ep); return; }
      const spd = el?.closest<HTMLElement>('[data-fp-speed-ep]');
      if (spd) {
        const ep = eps.find((k) => k.id === spd.dataset.fpSpeedEp);
        if (!ep) return;
        const m = epSelectedModel.get(ep.id) ?? bestModel(ep);
        void runSpeedTest({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m, title: epTitle(ep, m) });
        return;
      }
      const b = el?.closest<HTMLElement>('[data-fp-ep]');
      if (!b) return;
      const ep = eps.find((k) => k.id === b.dataset.fpEp);
      if (!ep) return;
      const m = epSelectedModel.get(ep.id) ?? bestModel(ep);
      void runOne({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m, mode: 'quick', title: epTitle(ep, m) });
    });
    $('fpReportHost')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-bi]') : null;
      if (!b) return;
      const i = Number(b.dataset.fpBi);
      if (batch[i]) { activeIdx = i; report = batch[i].report ?? null; paintReport(); }
    });
    $('fpArchiveFilter')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-af]') : null;
      if (!b) return;
      archiveFilter = b.dataset.fpAf ?? 'all';
      paintArchiveSection();
    });
    $('fpArchiveGrid')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-m]') : null;
      if (b) pickModel(b.dataset.fpM ?? '', b.dataset.fpP ?? '', b.dataset.fpC ?? '');
    });
    $('fpBaselinesList')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null;
      const u = el?.closest<HTMLElement>('[data-fp-u]');
      const d = el?.closest<HTMLElement>('[data-fp-d]');
      if (u) {
        baseId = u.dataset.fpU ?? '';
        $('fpBaselinesList')?.querySelectorAll<HTMLElement>('.fp-bi').forEach((node) => {
          const idBtn = node.querySelector<HTMLElement>('[data-fp-u]');
          node.classList.toggle('is-selected', idBtn?.dataset.fpU === baseId);
        });
        showToast('已设为基准');
      } else if (d && isTauriRuntime()) {
        const id = d.dataset.fpD ?? '';
        void ipc.deleteFingerprintBaseline(id).then((n) => {
          bases = n;
          if (baseId === id) baseId = '';
          paintAll();
          showToast('已删除');
        }).catch((err) => showToast(`删除失败：${formatIpcError(err)}`));
      }
    });
  };

  const ensureLoaded = async (notifyHealth = false, forceHealth = false) => {
    bind();
    if (!loaded && isTauriRuntime()) {
      try {
        [eps, bases, savedRelays] = await Promise.all([
          ipc.discoverFingerprintEndpoints(),
          ipc.listFingerprintBaselines(),
          ipc.listSavedRelays().catch(() => [] as SavedRelayInfo[]),
        ]);
        loaded = true;
      } catch { eps = []; bases = []; savedRelays = []; }
      for (const e of eps) {
        if (e.available_models?.length) epModelsMap.set(e.id, e.available_models);
      }
      paintAll();
      void runHealthCheck(notifyHealth, forceHealth);
      return;
    }
    paintAll();
  };

  const dispose = () => {
    stopProbeTimer();
    stopSpeedTimer();
    if (focusTimer !== null) {
      clearTimeout(focusTimer);
      focusTimer = null;
    }
    if (speedResizeTimer !== null) {
      clearTimeout(speedResizeTimer);
      speedResizeTimer = null;
    }
    speedResizeObserver?.disconnect();
    speedResizeObserver = null;
  };

  return {
    render: (s) => {
      snap = s;
      bind();
      if (!loaded) void ensureLoaded();
      else paintAll();
    },
    prefillModel: (m, p) => {
      const f = snap?.periods.all?.models?.find((k) => k.model.toLowerCase() === m.trim().toLowerCase());
      pickModel(m, p ?? f?.provider, f?.client_id);
    },
    ensureLoaded,
    setViewActive: (visible: boolean) => {
      if (!visible) {
        viewActive = false;
        pauseTimer('probe');
        pauseTimer('speed');
        if (speedResizeTimer !== null) {
          clearTimeout(speedResizeTimer);
          speedResizeTimer = null;
        }
        return;
      }
      const wasInactive = !viewActive;
      viewActive = true;
      if (wasInactive && dirtyWhileHidden) {
        dirtyWhileHidden = false;
        paintAll();
      }
      if (probing && timers.probe.start > 0) {
        if (!wasInactive) paintReport();
        ensureTimerTick('probe', 'fpProbeElapsed');
      }
      if (speedBusy && timers.speed.start > 0) {
        if (!wasInactive) paintSpeedReport();
        ensureTimerTick('speed', 'fpSpeedElapsed');
      }
    },
    dispose,
    debugGetActiveSavedRelayId: () => activeSavedRelayId,
    debugSetActiveSavedRelayId: (id: string) => { activeSavedRelayId = id; },
    debugSetTask: (nextTask: 'verify' | 'speed') => {
      task = nextTask;
      syncTaskUi();
      paintManualChips();
      paintReport();
      paintSpeedReport();
    },
    debugGetTask: () => task,
  };
}
