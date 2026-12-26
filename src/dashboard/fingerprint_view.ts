import { computeCacheHitRate, middleEllipsisModel } from '../shared/analytics.ts';
import { renderBrandIconHtml } from '../shared/brand_icons.ts';
import {
  byId,
  closestEl,
  evOn,
  formatCompactTokens,
  formatReadableMoneyFromUsd,
  getVendorLabel,
  togglePressed,
} from '../shared/format.ts';
import { renderIconHtml, type IconName } from '../shared/icons.ts';
import { extractErrorParts, formatIpcError, ipc, isTauriRuntime, writeClipboardText } from '../shared/ipc.ts';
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
import { bindGroupKeyNav, flashCopySuccess } from '../shared/ui_moments.ts';
import { escapeXml as x, renderEmptyChartBoxSvg, svgLinearGrad, yAxisGridSvg } from '../shared/chart_core.ts';

const D = (c: string, b: string) => `<div class="${c}">${b}</div>`;
const S = (c: string, b: string) => `<span class="${c}">${b}</span>`;
const N = (b: string) => `<span>${b}</span>`;
const IC = (n: IconName, size = 12) => renderIconHtml(n, { size });
const B = (attr: string, txt: string, cls = '') => `<button class="dash-mini-btn${cls}" type="button" ${attr}>${txt}</button>`;
const T = (cls: string, txt: string, icon?: IconName) => S(`fp-tg ${cls}`, `${icon ? IC(icon) : ''}${x(txt)}`);
const M = (k: string, v: string, s: string) => D('x3', `<small>${k}</small><strong>${v}</strong>${N(s)}`);
const copyBtn = (id: string, label: string) => B(`id="${id}"`, `${IC('copy')}${N(label)}`);
const techDet = (detail?: string | null, flexFull = false) =>
  detail ? `<details class="tech-details"${flexFull ? ' style="flex-basis:100%"' : ''}><summary>技术详情</summary><pre>${x(detail)}</pre></details>` : '';
const fpErrBanner = (tone: string, badge: string, titleTxt: string, msg: string, closeBtn: string, detail?: string | null) =>
  D(`fp-vb is-${tone}`, `${D('uo', `${S(`wn is-${tone}`, badge)}<strong class="ur">${x(titleTxt)}</strong>`)}${closeBtn}<span class="fp-kh" style="flex-basis:100%">${x(msg)}</span>${techDet(detail, true)}`);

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

const UNTESTED = '未测', UNRATED = '未评级', BY_CHUNK = '按输出块统计', NO_RANK = '不参与排行', SKIP_LOCAL = '本地服务未启动（已跳过）', TOK_S = ' tok/s';
const SPD = 'speed', VER = 'verify', HID = 'hidden', QCK = 'quick';
const NEED_URL = '请先粘贴中转站网址（如 https://api.xxx.com/v1）';
const onClk = (target: EventTarget | null, fn: (e: MouseEvent) => void) => evOn(target, 'click', fn);
const hostOf = (url: string, fallback = url) => url.replace(/^https?:\/\//i, '').split('/')[0] || fallback;

export function parseSmartRelayPaste(raw: string): { baseUrl?: string; apiKey?: string; protocol?: Proto } | null {
  const txt = raw.trim();
  if (!txt || (!txt.includes('\n') && !/\s/.test(txt))) return null;
  const urlMatch = txt.match(/https?:\/\/[^\s"'`，。；;,<>]+/i);
  const keyMatch = txt.match(/\b(sk-ant-[A-Za-z0-9_-]{12,}|sk-[A-Za-z0-9_-]{12,}|AIza[0-9A-Za-z_-]{20,}|sess-[A-Za-z0-9_-]{12,})\b/)
    ?? txt.match(/(?:api[_-]?key|token|密钥)\s*[:=：]\s*["']?([A-Za-z0-9._-]{12,})["']?/i);
  const baseUrl = urlMatch?.[0]?.replace(/[.,;:'")\]}]+$/, '');
  const apiKey = keyMatch?.[1] ?? keyMatch?.[0];
  if (!baseUrl && !apiKey) return null;
  const protocol: Proto | undefined =
    apiKey?.startsWith('sk-ant-') || /anthropic/i.test(baseUrl ?? '') ? 'anthropic'
      : apiKey?.startsWith('AIza') || /googleapis\.com/i.test(baseUrl ?? '') ? 'gemini'
        : undefined;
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
const SMOOTH_CLASS: Record<string, string> = { 丝滑: 'ok', 平稳: 'info', 轻微抖动: 'warn', 明显卡顿: 'err' };
const EP_CID: Record<string, string> = {
  'local-claude-code': 'claude',
  'local-codex': 'codex',
  'local-zcode': 'zcode',
  'local-ollama': 'ollama',
  'local-lmstudio': 'lmstudio',
};
const FAIL_BADGE: Record<string, [string, string]> = {
  disabled_in_app: ['软件内已停用', 'muted'],
  auth_failed: ['未授权 / 密钥失效', 'err'],
  quota_exhausted: ['余额不足 / 已到期', 'warn'],
  unreachable: ['无法连接', 'err'],
  offline_local: ['本地未启动', 'muted'],
};
const ROUND_MODE: Record<string, string> = { non_stream: '非流式', timeout: '超时中断' };
const DEAD_STATUSES = Object.keys(FAIL_BADGE);

const protoOf = (m: string, p?: string): Proto =>
  /claude|anthropic/i.test(`${m} ${p ?? ''}`) ? 'anthropic' : /gemini|google/i.test(`${m} ${p ?? ''}`) ? 'gemini' : 'openai';
const urlOf = (p: string) =>
  p === 'anthropic' ? 'https://api.anthropic.com' : p === 'gemini' ? 'https://generativelanguage.googleapis.com' : 'https://api.openai.com/v1';
const isLocalEngine = (e: DiscoveredEndpoint) => e.id === 'local-ollama' || e.id === 'local-lmstudio';
const vlabel = (id: string) => (id.trim().toLowerCase() === 'zcode' ? 'ZCode' : getVendorLabel(id));
const fmtNum = (v: number | null | undefined, digits: number, suf = '') => (v != null ? `${v.toFixed(digits)}${suf}` : UNTESTED);
const fmtInt = (v: number | null | undefined, suf = '') => (v != null ? `${v}${suf}` : UNTESTED);
const UUID_PREFIX_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[^:]+:(.+)$/i;

function baseModelName(raw: string): string {
  const s = raw.trim();
  const c = s.lastIndexOf(':');
  const noP = c >= 0 ? s.slice(c + 1) : s;
  const sl = noP.lastIndexOf('/');
  return (sl >= 0 ? noP.slice(sl + 1) : noP).trim().toLowerCase();
}

function prettyModelName(raw: string): { display: string; originTag: string | null } {
  const s = raw.trim();
  const uuid = UUID_PREFIX_RE.exec(s);
  if (uuid) return { display: uuid[1], originTag: '自定义渠道' };
  const prefix = /^([a-z0-9_-]{2,24}):(.+)$/i.exec(s);
  if (prefix) {
    const rest = prefix[2];
    const sl = rest.lastIndexOf('/');
    return { display: sl >= 0 ? rest.slice(sl + 1) : rest, originTag: `原标识 ${prefix[1]}:` };
  }
  const org = /^([^/:]+)\/(.+)$/.exec(s);
  return org ? { display: org[2], originTag: `来源 ${org[1]}` } : { display: s, originTag: null };
}

const chk = (
  id: string,
  group: string,
  title: string,
  expected: string,
  actual: string,
  detail: string,
  impact: string | null = null,
): FingerprintCheckItem => ({ id, group, title, expected, actual, impact, detail });

export function buildStructuredVerifyChecks(r: FingerprintReport): {
  pass: FingerprintCheckItem[];
  issue: FingerprintCheckItem[];
  uncovered: FingerprintCheckItem[];
} {
  const pass: FingerprintCheckItem[] = [];
  const issue: FingerprintCheckItem[] = [];
  const uncovered: FingerprintCheckItem[] = [];
  const push = (it: FingerprintCheckItem) => (it.group === 'pass' ? pass : it.group === 'issue' ? issue : uncovered).push(it);

  if (Array.isArray(r.checks) && r.checks.length > 0) {
    for (const it of r.checks) push(it);
    return { pass, issue, uncovered };
  }

  const md = r.metadata;
  const tok = r.tokenizer;
  push(
    md.model_echo_match
      ? chk('model-echo', 'pass', '模型回显一致性', md.requested_model, md.returned_model || md.requested_model, '返回模型标识一致')
      : chk('model-echo', 'issue', '模型回显不一致', md.requested_model, md.returned_model || '未回显', '返回与请求不一致，存在路由重写风险', '扣减可信度'),
  );
  push(
    md.prompt_injection_suspected
      ? chk('prompt-injection', 'issue', '隐藏提示词注入排查', '正常模板开销', `${tok.hi_prompt_tokens ?? '—'} tokens（偏高）`, '极简探针输入开销异常偏高', '疑似暗塞提示词')
      : chk('prompt-injection', 'pass', '隐藏提示词注入排查', '无多余注入', `${tok.hi_prompt_tokens ?? '—'} tokens`, '未检出异常前置提示词'),
  );
  push(
    tok.pure_delta_tokens != null
      ? chk('tokenizer-delta', 'pass', '分词器纯增量校准', tok.family_hint || '目标家族切词特征', `Δ${tok.pure_delta_tokens} tokens`, tok.family_hint || '增量校验通过')
      : chk('tokenizer-delta', 'uncovered', '分词器增量核验', '返回 usage 计数', '未返回', '上游未返回 Token 统计，暂无法校验 Tokenizer'),
  );

  for (const [id, t, cap] of [
    ['cap-tool', '原生 Tool Use', r.capabilities.tool_use],
    ['cap-thinking', 'Thinking 推理签名', r.capabilities.thinking],
    ['cap-cache', 'Prompt Cache 缓存', r.capabilities.prompt_cache],
  ] as const) {
    if (!cap) continue;
    if (cap.status === 'pass' || cap.status === 'verified_signed') {
      push(chk(id, 'pass', t, '原生支持', CAP[cap.status]?.[0] ?? cap.status, cap.detail || '验证通过'));
    } else if (cap.status === 'not_applicable') {
      push(chk(id, 'uncovered', t, '适用探针', '不适用', cap.detail || '当前协议未覆盖此项'));
    } else {
      push(chk(id, 'issue', t, '原生完整支持', CAP[cap.status]?.[0] ?? cap.status, cap.detail || '实测低于原生标准', '能力降级或签名异常'));
    }
  }

  if (r.failed_requests > 0) {
    push(chk('failed-reqs', 'issue', '探针稳定性', `${r.total_requests} 题全通过`, `${r.failed_requests} 题失败`, '部分并发探针失败或超时', '影响采样完整度'));
  }
  const cmp = r.comparison;
  if (cmp) {
    const ok = cmp.similarity_pct >= 75;
    push(chk('baseline-cmp', ok ? 'pass' : 'issue', ok ? '历史基线比对' : '历史基线偏移', `>= 75% (${cmp.baseline_name})`, `${cmp.similarity_pct}%`, cmp.summary || (ok ? '行为分布一致' : '行为分布明显偏移'), ok ? null : '疑似降智或漂移'));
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
  const cols: ReadonlyArray<readonly ['pass' | 'issue' | 'uncovered', string, IconName, FingerprintCheckItem[], string]> = [
    ['pass', '通过项（核验一致）', 'check', pass, '暂无通过项记录'],
    ['issue', '异常与扣分项（存在偏差）', 'warning', issue, '本次未检出异常或扣分项'],
    ['uncovered', '未覆盖边界（诚实声明）', 'info', uncovered, '当前已覆盖全部常规核验维度'],
  ];
  return D('fp-checks-grid', cols.map(([kind, heading, icon, items, emptyText]) =>
    D(`ku is-${kind}`,
      D('kz', `${IC(icon, 14)}<span>${x(heading)}</span>${S('vp', String(items.length))}`)
      + D('xv', items.length
        ? items.map((it) => D(`wg is-${kind}`,
            D('w8', `<strong>${x(it.title)}</strong>${it.impact ? S('vh', x(it.impact)) : ''}`)
            + D('xa', `<span>期望：${x(it.expected)}</span><span>实测：${x(it.actual)}</span>`)
            + D('wj', x(it.detail)),
          )).join('')
        : D('xp', x(emptyText)),
      ),
    ),
  ).join(''));
}

export function isRankableSpeedReport(r: SpeedTestReport): boolean {
  return r.rankable === true
    && r.sample_kind === 'complete_stream'
    && r.decode_tps_avg != null && Number.isFinite(r.decode_tps_avg)
    && r.ttft_p50_ms != null && Number.isFinite(r.ttft_p50_ms);
}

export function shouldPromoteSpeedResult(r: SpeedTestReport | null | undefined): boolean {
  return Boolean(r && r.rankable === true && r.ttft_p50_ms != null);
}

export function rankSpeedTestReports(items: readonly SpeedTestReport[]): SpeedTestReport[] {
  const inf = Number.MAX_SAFE_INTEGER;
  return items.filter(isRankableSpeedReport).sort((a, b) =>
    ((b.decode_tps_avg ?? 0) - (a.decode_tps_avg ?? 0))
    || ((a.ttft_p50_ms ?? inf) - (b.ttft_p50_ms ?? inf))
    || ((a.max_stutter_ms ?? inf) - (b.max_stutter_ms ?? inf))
    || (b.tested_at_ms - a.tested_at_ms),
  );
}

export function formatSpeedComparisonMarkdown(ranked: readonly SpeedTestReport[]): string {
  const valid = rankSpeedTestReports(ranked);
  if (!valid.length) return '';
  return [
    `【智枢 SSE 流式测速横向对比榜（${BY_CHUNK}）】`,
    '排名 | 站点 | 模型 | 协议 | Decode TPS (峰值) | TTFT P50 / P95 | TPOT | 抖动 / 最大停顿 | 流畅度',
    ...valid.map((r, i) =>
      `#${i + 1} | ${r.host_hint} | ${r.model} | ${r.protocol} | ${fmtNum(r.decode_tps_avg, 1)} (${fmtNum(r.peak_tps, 1)})${TOK_S} | ${fmtInt(r.ttft_p50_ms, 'ms')} / ${fmtInt(r.ttft_p95_ms, 'ms')} | ${fmtNum(r.tpot_avg_ms, 1, 'ms')} | ${fmtNum(r.itl_jitter_ms, 1, 'ms')} / ${fmtInt(r.max_stutter_ms, 'ms')} | ${r.smoothness_grade ?? UNRATED}`,
    ),
  ].join('\n');
}

export function speedTimelineSvg(
  timeline: readonly SpeedWindowPoint[],
  opts: { width?: number; height?: number; avgTps?: number | null; peakTps?: number | null; emptyLabel?: string } = {},
): string {
  const width = Math.max(320, Math.round(opts.width ?? 640));
  const height = Math.max(140, Math.round(opts.height ?? 176));
  const padL = 46, padR = 16, padT = 16, padB = 26;
  const plotW = Math.max(40, width - padL - padR);
  const plotH = Math.max(40, height - padT - padB);

  const valid = timeline.filter((p) => Number.isFinite(p.sec) && Number.isFinite(p.tps));
  if (!valid.length) {
    return renderEmptyChartBoxSvg({
      width, height,
      message: opts.emptyLabel || '本次未采集到完整分段流式时序（未估算曲线）',
      svgClass: 'fp-speed-svg fp-speed-svg--empty',
      ariaLabel: '暂无流式速率曲线',
      rx: 8,
      frame: { x: padL, y: padT, w: plotW, h: plotH },
      includeHeight: false,
    });
  }

  const minSec = valid[0].sec;
  const secSpan = Math.max(0.5, valid[valid.length - 1].sec - minSec);
  const yMax = Math.max(1, opts.peakTps ?? 0, opts.avgTps ?? 0, ...valid.map((p) => p.tps)) * 1.15;
  const toX = (sec: number) => (valid.length === 1 ? padL + plotW / 2 : padL + ((sec - minSec) / secSpan) * plotW);
  const toY = (tps: number) => padT + plotH - Math.max(0, Math.min(1, tps / yMax)) * plotH;
  const coords = valid.map((p) => ({ x: Number(toX(p.sec).toFixed(2)), y: Number(toY(p.tps).toFixed(2)), sec: p.sec, tps: p.tps }));

  const linePath = coords.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x},${pt.y}`).join(' ');
  const baseY = Number((padT + plotH).toFixed(2));
  const areaPath = coords.length > 1 ? `${linePath} L${coords[coords.length - 1].x},${baseY} L${coords[0].x},${baseY} Z` : '';
  const yTicks = yAxisGridSvg(padL, padT, plotW, plotH, yMax, 2, (v) => String(Math.round(v)), {
    labelXOffset: 6, labelYOffset: 4, labelClass: 'axis-label', ratios: [0, 0.5, 1],
  });

  const lastI = coords.length - 1;
  const xTickIndices = [...new Set(coords.length <= 4 ? coords.map((_, i) => i) : [0, Math.floor(lastI / 3), Math.floor((lastI * 2) / 3), lastI])];
  const xTicks = xTickIndices.map((i) => `<text x="${coords[i].x}" y="${height - 6}" text-anchor="middle" class="axis-label">${coords[i].sec.toFixed(1)}s</text>`).join('');

  const avgY = opts.avgTps && opts.avgTps > 0 ? Number(toY(opts.avgTps).toFixed(2)) : null;
  const avgLine = avgY != null
    ? `<line x1="${padL}" y1="${avgY}" x2="${padL + plotW}" y2="${avgY}" class="fp-speed-avg-line"/><text x="${padL + plotW - 4}" y="${Math.max(padT + 11, avgY - 4)}" text-anchor="end" class="wu">均值 ${opts.avgTps!.toFixed(1)}${TOK_S}</text>`
    : '';
  const maxPt = coords.reduce((best, pt) => (pt.tps > best.tps ? pt : best), coords[0]);
  const dots = coords.map((pt) => `<circle cx="${pt.x}" cy="${pt.y}" r="${pt === maxPt ? 3.8 : 2.2}" class="xr${pt === maxPt ? ' is-peak' : ''}"/>`).join('');

  return `<svg class="fp-speed-svg" viewBox="0 0 ${width} ${height}" width="100%" role="img" aria-label="1秒滑动窗口实时生成速率曲线"><defs>${svgLinearGrad('fpSpeedGrad', 'x1="0" y1="0" x2="0" y2="1"', [['0%', 'var(--accent)', 0.34], ['100%', 'var(--accent)', 0.02]])}</defs>${yTicks}<line x1="${padL}" y1="${baseY}" x2="${padL + plotW}" y2="${baseY}" class="axis-base"/>${areaPath ? `<path d="${areaPath}" fill="url(#fpSpeedGrad)"/>` : ''}${avgLine}${coords.length > 1 ? `<path d="${linePath}" fill="none" class="fp-speed-line"/>` : ''}${dots}${xTicks}<text x="${padL}" y="${padT - 4}" class="axis-label">tok/s (1s 滑窗)</text></svg>`;
}

export const copyClipboardText = writeClipboardText;
const HIDDEN_STORE_KEY = 'lingohub.fp.hiddenEndpoints';
const AUTH_FAIL_RE = /401|403|invalid_api_key|invalid api key|authentication|unauthorized|expired|revoked|密钥无效|未授权|授权\s*token/i;
const QUOTA_FAIL_RE = /402|1113|1008|1005|insufficient_quota|insufficient_balance|insufficient balance|exceed quota|no resource package|quota|余额不足|欠费|无可用资源包|额度已耗尽/i;

function loadHiddenIds(): Set<string> {
  const ids = new Set<string>();
  try {
    const list: unknown = JSON.parse(localStorage.getItem(HIDDEN_STORE_KEY) || '[]');
    if (Array.isArray(list)) for (const id of list) if (typeof id === 'string') ids.add(id);
  } catch {}
  return ids;
}

export function createFingerprintController(showToast: (msg: string) => void): FingerprintController {
  let loaded = false, probing = false, manual = true, bound = false;
  let title = '', baseId = '', activeSavedRelayId = '', manualModelsSource = '', archiveFilter = 'all';
  let mode: 'quick' | 'deep' = 'quick';
  let task: 'verify' | 'speed' = 'verify';
  let speedRounds: 1 | 3 = 1;
  let activeIdx = 0;
  let eps: DiscoveredEndpoint[] = [];
  let bases: FingerprintBaseline[] = [];
  let batch: BatchItem[] = [];
  let savedRelays: SavedRelayInfo[] = [];
  let manualModels: string[] = [];
  const selectedManualModels = new Set<string>();
  let report: FingerprintReport | null = null;
  let snap: MonitorSnapshot | null = null;
  const resMap = new Map<string, FingerprintReport>();
  const epModelsMap = new Map<string, string[]>();
  const epSelectedModel = new Map<string, string>();
  const healthMap = new Map<string, EndpointHealthResult>();
  const hiddenIds = loadHiddenIds();
  let checkingHealth = false, probingEpId = '', loadingModelsEpId = '';
  let speedBusy = false, speedEpId = '', speedTitle = '';
  let activeSpeedReport: SpeedTestReport | null = null;
  let speedError: { title: string; message: string; detail: string | null } | null = null;
  let speedHistory: SpeedTestReport[] = [];

  const timers: Record<'probe' | 'speed', { id: ReturnType<typeof setInterval> | null; start: number }> = {
    probe: { id: null, start: 0 },
    speed: { id: null, start: 0 },
  };
  let viewActive = true, dirtyWhileHidden = false;
  let speedResizeTimer: ReturnType<typeof setTimeout> | null = null;
  let focusTimer: ReturnType<typeof setTimeout> | null = null;
  let speedResizeObserver: ResizeObserver | null = null;

  const $ = <T extends HTMLElement = HTMLElement>(id: string) => byId(id) as T | null;
  const inp = (id: string) => $<HTMLInputElement>(id);
  const needDesktop = (): boolean => { if (isTauriRuntime()) return true; showToast('需在桌面客户端运行'); return false; };
  const isProbingBusy = (): boolean => { if (!probing) return false; showToast('正在执行模型验真，请稍候…'); return true; };
  const copyWithFeedback = (btnId: string, text: string, okMsg: string) => {
    void copyClipboardText(text).then((ok) => {
      if (!ok) return showToast('复制失败');
      flashCopySuccess($(btnId));
      showToast(okMsg);
    });
  };

  const pauseTimer = (kind: 'probe' | 'speed') => {
    const t = timers[kind];
    if (t.id !== null) { clearInterval(t.id); t.id = null; }
  };
  const stopTimer = (kind: 'probe' | 'speed') => { pauseTimer(kind); timers[kind].start = 0; };
  const elapsedOf = (kind: 'probe' | 'speed') => (timers[kind].start ? Math.max(0, Math.floor((Date.now() - timers[kind].start) / 1000)) : 0);
  const syncTimerText = (kind: 'probe' | 'speed', elId: string) => {
    if (!viewActive || !timers[kind].start) return;
    const el = $(elId);
    if (el) el.textContent = String(elapsedOf(kind));
  };
  const ensureTimerTick = (kind: 'probe' | 'speed', elId: string) => {
    pauseTimer(kind);
    if (!viewActive || !timers[kind].start) return;
    syncTimerText(kind, elId);
    timers[kind].id = setInterval(() => syncTimerText(kind, elId), 500);
  };
  const startTimer = (kind: 'probe' | 'speed', elId: string) => { timers[kind].start = Date.now(); ensureTimerTick(kind, elId); };
  const scrollTopTo = (elId: string) => { if (viewActive) $(elId)?.scrollIntoView({ behavior: 'smooth', block: 'nearest' }); };
  const isHtmlEl = (n: unknown): n is HTMLElement =>
    typeof HTMLElement !== 'undefined' ? n instanceof HTMLElement : (typeof n === 'object' && n !== null && 'classList' in n && 'dataset' in n);

  const syncTaskUi = () => {
    if (!viewActive) { dirtyWhileHidden = true; return; }
    togglePressed(document, '[data-control="fpTask"] .seg-btn', (n) => n.dataset.task === task);
    const setVis = (el: Element | null, show: boolean) => { if (isHtmlEl(el)) { el.classList.toggle('hidden', !show); el.hidden = !show; } };
    setVis(document.querySelector('[data-control="fpMode"]'), task === 'verify');
    setVis(document.querySelector('[data-control="fpSpeedRounds"]'), task === 'speed');
    setVis($('fpRunBtn'), task === 'verify');
    setVis($('fpSpeedBtn'), task === 'speed');
    const hint = $('fpTaskHint');
    if (hint) {
      hint.textContent = task === 'speed'
        ? `仅观察到协议结束信号且至少 2 个输出块的完整流式测速参与排行；${BY_CHUNK}。`
        : '行为采样与协议核验无法直接证明底层精确型号，未覆盖项将单独列出。';
    }
  };

  const saveHiddenIds = () => { try { localStorage.setItem(HIDDEN_STORE_KEY, JSON.stringify([...hiddenIds])); } catch {} };
  const localRunning = (e: DiscoveredEndpoint) => !!snap?.local_runtimes?.some((r) => r.running && e.id === `local-${r.id}`);
  const localReachable = (e: DiscoveredEndpoint): boolean => e.local_reachable ?? (isLocalEngine(e) ? localRunning(e) : !!e.has_key);
  const healthOf = (e: DiscoveredEndpoint): { status: string; reason: string | null; latencyMs: number } => {
    const hit = healthMap.get(e.id);
    if (hit) return { status: hit.health_status, reason: hit.health_reason, latencyMs: hit.latency_ms };
    if (e.is_local && !localReachable(e)) return { status: 'offline_local', reason: null, latencyMs: 0 };
    return { status: e.health_status || 'unknown', reason: e.health_reason ?? null, latencyMs: 0 };
  };
  const isDeadStatus = (s: string) => DEAD_STATUSES.includes(s);
  const isOauthManaged = (e: DiscoveredEndpoint) => healthOf(e).status === 'oauth_managed';
  const liveApiEps = () => eps.filter((e) => !hiddenIds.has(e.id) && !isOauthManaged(e) && !isDeadStatus(healthOf(e).status) && (e.is_local ? localReachable(e) : e.has_key));
  const visibleActiveEps = () => [...liveApiEps(), ...eps.filter((e) => !hiddenIds.has(e.id) && isOauthManaged(e))];
  const foldedEps = () => eps.filter((e) => hiddenIds.has(e.id) || (isDeadStatus(healthOf(e).status) && e.source_label !== '本地推理引擎'));
  const isDshChannel = (e: DiscoveredEndpoint) => /dsh|agy-?link/i.test(`${e.app_name ?? ''} ${e.app_id ?? ''} ${e.agent_display_name ?? ''} ${e.source_label ?? ''}`);
  const groupName = (e: DiscoveredEndpoint) => (isDshChannel(e) ? 'DSH' : e.app_name?.trim() || '其他渠道');
  const iconIdFor = (e: DiscoveredEndpoint | undefined) => (e && isDshChannel(e) ? 'dsh' : e?.app_id || e?.app_name || '');
  const modelPool = (e: DiscoveredEndpoint) => epModelsMap.get(e.id) ?? e.available_models ?? [];
  const softwareName = (e: DiscoveredEndpoint) => e.app_name?.trim() || (e.app_id ? vlabel(e.app_id) : '') || e.label.split(' ')[0];
  const epTitle = (e: DiscoveredEndpoint, m: string) => `${softwareName(e)} · ${e.agent_display_name || e.label} · ${m || '自动识别模型'}`;

  const usageTokensFor = (appId: string, model: string): number => {
    const app = (appId ?? '').trim().toLowerCase();
    if (!app) return 0;
    const base = baseModelName(model), raw = model.trim().toLowerCase();
    let total = 0;
    for (const m of snap?.periods.all?.models ?? []) {
      if ((m.client_id ?? '').toLowerCase() === app && (m.model.trim().toLowerCase() === raw || baseModelName(m.model) === base)) total += m.total_tokens;
    }
    return total;
  };

  const defaultModelFor = (e: DiscoveredEndpoint): string => {
    const pool = modelPool(e);
    const hintRaw = e.active_model_hint?.trim() || '';
    const hint = hintRaw ? pool.find((m) => m === hintRaw || baseModelName(m) === baseModelName(hintRaw)) ?? (pool.length ? '' : hintRaw) : '';
    if (hint) return hint;
    if (pool.length) {
      let best = pool[0], bestTok = -1;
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
    const h = healthOf(e);
    if (h.status === 'alive') return S('vq', `● 实测可用 ${Math.max(0, Math.round(h.latencyMs))}ms`);
    if (h.status === 'rate_limited') return S('vq is-warn', '● 限流中');
    return checkingHealth && h.status === 'unknown' ? S('vq is-busy', '实测中…') : '';
  };
  const statusOf = (e: DiscoveredEndpoint): [string, string, IconName?] =>
    e.bound_agents?.length ? ['正在使用', 'live', 'star']
      : e.is_local && localReachable(e) ? ['运行中', 'ok']
        : /官网直连|官方套餐/.test(e.route_summary ?? '') ? ['官网直连', 'info'] : ['在线中转', 'info'];
  const failBadge = (e: DiscoveredEndpoint): [string, string] =>
    hiddenIds.has(e.id) ? ['已隐藏', 'muted'] : (FAIL_BADGE[healthOf(e).status] ?? ['已失效', 'muted']);

  const epFor = (cid: string, model: string) => {
    const cLow = cid.toLowerCase(), mRaw = model.trim().toLowerCase(), mBase = baseModelName(model);
    const matchModel = (e: DiscoveredEndpoint): boolean => {
      if (!((e.app_id ?? '').toLowerCase() === cLow || EP_CID[e.id] === cLow || (cLow === 'zcode' && e.id.startsWith('zcode-prov-') && !e.is_local))) return false;
      const pool = modelPool(e);
      const list = pool.length ? pool : [e.model_hint, e.active_model_hint ?? ''].filter(Boolean);
      return list.some((m) => m.trim().toLowerCase() === mRaw || baseModelName(m) === mBase);
    };
    return visibleActiveEps().find(matchModel) ?? foldedEps().find(matchModel);
  };

  const remember = (key: string, r: FingerprintReport) => {
    if (!key) return;
    resMap.set(key.toLowerCase(), r);
    resMap.set(baseModelName(key), r);
  };
  const reportFor = (model: string) => resMap.get(model.toLowerCase()) ?? resMap.get(baseModelName(model));

  const setFields = (f: { p?: string; u?: string; uIfEmpty?: boolean; k?: string; kPh?: string; m?: string }) => {
    const pEl = $<HTMLSelectElement>('fpProtocol');
    const uEl = inp('fpBaseUrl');
    const kEl = inp('fpApiKey');
    const mEl = inp('fpModel');
    if (pEl && f.p !== undefined) pEl.value = f.p;
    if (uEl && f.u !== undefined && (!f.uIfEmpty || !uEl.value.trim())) uEl.value = f.u;
    if (kEl && f.k !== undefined) kEl.value = f.k;
    if (kEl && f.kPh !== undefined) kEl.placeholder = f.kPh;
    if (mEl && f.m !== undefined) mEl.value = f.m;
  };
  const readManualReq = () => {
    const p = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'auto';
    const baseRaw = inp('fpBaseUrl')?.value.trim() || '';
    const keyRaw = inp('fpApiKey')?.value.trim() || null;
    const savedEp = !keyRaw && activeSavedRelayId ? `saved:${activeSavedRelayId}` : '';
    const m = inp('fpModel')?.value.trim() || [...selectedManualModels][0] || '';
    return { p, baseRaw, keyRaw, savedEp, m };
  };

  const toggleManual = (o?: boolean) => {
    manual = o ?? !manual;
    $('fpWorkbench')?.classList.toggle('hidden', !manual);
    const b = $('fpManualToggle');
    if (b) b.textContent = manual ? '收起验真台 ▴' : '展开验真台 ▾';
    if (manual) {
      scrollTopTo('fpWorkbench');
      const target = inp('fpBaseUrl')?.value.trim() ? 'fpApiKey' : 'fpBaseUrl';
      if (focusTimer !== null) clearTimeout(focusTimer);
      focusTimer = setTimeout(() => { focusTimer = null; if (viewActive) inp(target)?.focus(); }, 200);
    }
  };

  const paintManualChips = () => {
    const bar = $('fpModelChips');
    if (!bar) return;
    if (!manualModels.length) { bar.classList.add('hidden'); bar.innerHTML = ''; return; }
    bar.classList.remove('hidden');
    const selCount = selectedManualModels.size;
    const chips = manualModels.slice(0, 14).map((m) => {
      const on = selectedManualModels.has(m);
      return `<button class="v7${on ? ' is-on' : ''}" type="button" data-fp-mchip="${x(m)}" title="点击勾选/取消，支持最多 6 个模型批量验真">${on ? IC('check') : ''}${x(m)}</button>`;
    }).join('');
    const batchBtn = task === 'verify' && selCount > 1
      ? `<button id="fpBatchManualBtn" class="fp-rb ue" type="button" ${probing ? 'disabled' : ''}>${IC('bolt', 13)}<span>批量验真已选 (${selCount})</span></button>`
      : '';
    const headLabel = manualModelsSource === 'static_fallback'
      ? `在线拉取失败，已提供 ${manualModels.length} 个常用兜底候选（请按实际模型名填写）`
      : manualModelsSource === 'config_cache'
        ? `在线拉取失败，已加载本地配置中的 ${manualModels.length} 个模型`
        : `共拉取 ${manualModels.length} 个模型（点选单测，或勾选多个批量验真）`;
    bar.innerHTML = D('xd', `<span>${headLabel}</span>${batchBtn}`) + D('u2', chips);
  };

  const paintSavedRelays = () => {
    const bar = $('fpSavedRelaysBar');
    if (!bar) return;
    if (!savedRelays.length) { bar.classList.add('hidden'); bar.innerHTML = ''; return; }
    bar.classList.remove('hidden');
    const dis = probing || speedBusy ? ' disabled' : '';
    const cards = savedRelays.map((r) => {
      const vMeta = r.last_verdict ? (VM[r.last_verdict] ?? ['已测', 'info']) : null;
      const badge = vMeta && r.last_score != null ? T(vMeta[1], `${vMeta[0]} ${r.last_score}分`) : T('muted', '未复检');
      const protoTxt = r.protocol === 'anthropic' ? 'Claude' : r.protocol === 'gemini' ? 'Gemini' : r.protocol === 'openai' ? 'OpenAI' : '自动协议';
      const sid = `saved:${r.id}`;
      const modelTxt = r.last_model || r.default_model;
      return D(`vg${activeSavedRelayId === r.id ? ' is-active' : ''}`,
        D('wh',
          D('ww', `<strong>${x(r.name)}</strong>${badge}${S('xm', x(protoTxt))}`)
          + D('xh', `<span>${x(hostOf(r.base_url))}</span> · <span>${x(r.key_masked || '加密密钥')}</span>${modelTxt ? ` · <span>${x(modelTxt)}</span>` : ''}`),
        )
        + D('xe',
          B(`data-fp-sr-speed="${x(r.id)}"${dis}`, speedBusy && speedEpId === sid ? '测速中…' : '测速')
          + B(`data-fp-sr-run="${x(r.id)}"${dis}`, probing && probingEpId === sid ? '复检中…' : `${IC('bolt', 13)}<span>验真</span>`, ' xq')
          + B(`data-fp-sr-load="${x(r.id)}"`, '载入')
          + B(`data-fp-sr-del="${x(r.id)}"`, '×', ' fp-db'),
        ),
      );
    }).join('');
    bar.innerHTML = D('w0', `<span>加密收藏的中转站（系统安全凭据库加密存储）</span><span>${savedRelays.length} 站</span>`) + D('u9', cards);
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
    if (!pool.length) return `<select class="vi" data-fp-sel="${x(e.id)}"><option value="">自动查询可用模型</option></select>`;
    const cur = epSelectedModel.get(e.id) ?? defaultModelFor(e);
    const curBase = baseModelName(cur), curInPool = pool.includes(cur);
    const hintBase = e.active_model_hint ? baseModelName(e.active_model_hint) : '';
    const opts = pool.map((m) => {
      const used = usageTokensFor(e.app_id ?? '', m);
      const label = `${hintBase && baseModelName(m) === hintBase ? '[主力] ' : ''}${m}${used > 0 ? `（已用 ${formatCompactTokens(used)}）` : ''}`;
      return `<option value="${x(m)}"${m === cur || (!curInPool && baseModelName(m) === curBase) ? ' selected' : ''}>${x(label)}</option>`;
    }).join('');
    return `<select class="vi" data-fp-sel="${x(e.id)}">${opts}</select>`;
  };

  const hideBtn = (e: DiscoveredEndpoint) => `<button class="ky" type="button" data-fp-hide="${x(e.id)}" title="隐藏此配置">×</button>`;

  const channelCard = (e: DiscoveredEndpoint, cardMode: 'live' | 'oauth' | 'folded') => {
    const disp = e.agent_display_name || e.label;
    const route = `走向：${e.route_summary || e.base_url}${!e.is_local && e.key_masked ? ` · ${e.key_masked}` : ''}`;
    const binds = e.bound_agents?.length ? D('xk', e.bound_agents.map((a, i) => T('live', i === 0 ? `绑定角色：${a}` : a)).join('')) : '';
    const dis = probing || speedBusy ? ' disabled' : '';
    if (cardMode === 'folded') {
      const [fl, fc] = failBadge(e);
      const reason = healthOf(e).reason;
      const reasonParts = reason ? extractErrorParts(reason) : null;
      const reasonHtml = reasonParts ? `${S('w9', x(reasonParts.message))}${techDet(reasonParts.detail)}` : '';
      const acts = hiddenIds.has(e.id)
        ? B(`data-fp-unhide="${x(e.id)}"`, '恢复')
        : B(`data-fp-ep="${x(e.id)}"${dis}`, probing && probingEpId === e.id ? '检测中…' : '重试') + B(`data-fp-hide="${x(e.id)}"`, '隐藏');
      return D('xj is-folded', `${D('ug', `${S('x6', x(disp))}${T(fc, fl)}${S('xc', acts)}`)}${S('u4', x(route))}${reasonHtml}${binds}${selHtml(e)}`);
    }
    if (cardMode === 'oauth') {
      const role = e.bound_agents?.includes('dsh-agy-link') ? 'dsh-agy-link 插件' : e.bound_agents?.[0];
      return D('xj', `${D('ug', `${S('x6', x(disp))}${T('info', '内置订阅')}${S('xc', B(`data-fp-oauth-test="${x(e.id)}"`, '测同款中转') + hideBtn(e))}`)}${S('u4', x(route))}${role ? D('xk', T('info', role)) : ''}${selHtml(e)}`);
    }
    const [sl, sc, sIcon] = statusOf(e);
    const acts = B(`data-fp-lm="${x(e.id)}"${loadingModelsEpId === e.id || probing || speedBusy ? ' disabled' : ''} title="拉取最新模型列表"`, loadingModelsEpId === e.id ? '…' : '↻')
      + B(`data-fp-speed-ep="${x(e.id)}"${dis} title="SSE 流式专项测速"`, speedBusy && speedEpId === e.id ? '测速中…' : '测速')
      + B(`data-fp-ep="${x(e.id)}"${dis}`, probing && probingEpId === e.id ? '验真中…' : '验真')
      + hideBtn(e);
    return D('xj', `${D('ug', `${S('x6', x(disp))}${T(sc, sl, sIcon)}${latencyBadge(e)}${S('xc', acts)}`)}${S('u4', x(route))}${binds}${selHtml(e)}`);
  };

  const paintChannels = (bar: HTMLElement) => {
    const active = visibleActiveEps(), folded = foldedEps();
    bar.classList.toggle('hidden', !active.length && !folded.length);
    if (!active.length && !folded.length) { bar.innerHTML = ''; return; }
    const groups = new Map<string, DiscoveredEndpoint[]>();
    for (const e of active) {
      const k = groupName(e);
      (groups.get(k) ?? (groups.set(k, []), groups.get(k)!)).push(e);
    }
    const used = (e: DiscoveredEndpoint) => usageTokensFor(e.app_id ?? '', bestModel(e));
    const rank = (e: DiscoveredEndpoint) => (e.bound_agents?.length ? 0 : healthOf(e).status === 'alive' ? 1 : 2);
    const liveHtml = [...groups.entries()].map(([name, list]) => {
      const sorted = [...list].sort((a, b) => rank(a) - rank(b) || used(b) - used(a));
      return D('xf',
        D('uk', `${renderBrandIconHtml(iconIdFor(sorted[0]) || name, { size: 15 })}<strong>${x(name)}</strong>${S('um', `${sorted.length} 个可用配置`)}`)
        + D('fp-gg', sorted.map((e) => channelCard(e, isOauthManaged(e) ? 'oauth' : 'live')).join('')),
      );
    }).join('');
    const foldedHtml = folded.length
      ? `<details class="fp-det x8"><summary>已失效、未启动或已隐藏的配置（${folded.length} 个：${x(folded.map((e) => e.agent_display_name || e.label).join('、'))}）</summary>${D('fp-gg', folded.map((e) => channelCard(e, 'folded')).join(''))}</details>`
      : '';
    bar.innerHTML = liveHtml + foldedHtml;
  };

  const paintFilter = () => {
    const el = $('fpArchiveFilter');
    if (!el) return;
    const seen = new Map<string, string>();
    for (const m of snap?.periods.all?.models ?? []) if (!seen.has(m.client_id)) seen.set(m.client_id, vlabel(m.client_id));
    const pill = (id: string, label: string) => `<button class="vu${archiveFilter === id ? ' is-on' : ''}" type="button" data-fp-af="${x(id)}">${x(label)}</button>`;
    el.innerHTML = [pill('all', '全部'), ...[...seen.entries()].map(([cid, label]) => pill(cid, label))].join('');
  };

  const archiveCard = (m: ModelUsageItem) => {
    const hit = Math.round(computeCacheHitRate(m as ModelUsageItem & { cache_write_tokens?: number | null }));
    const ep = epFor(m.client_id, m.model);
    const epHealth = ep ? healthOf(ep).status : 'unknown';
    const dead = !!ep && isDeadStatus(epHealth);
    const offline = !!ep && !!ep.is_local && !localReachable(ep);
    const r = reportFor(m.model);
    const [rl, rc] = r ? (VM[r.verdict] ?? VM.collected) : ep ? ['可自动测', 'ok'] : ['客户端托管', 'muted'];
    const pretty = prettyModelName(m.model);
    const appName = ep?.app_name || vlabel(m.client_id);
    const epState = dead ? (epHealth === 'auth_failed' ? '密钥已失效' : epHealth === 'quota_exhausted' ? '余额不足' : '不可用') : offline ? '本地未启动' : x(ep?.route_summary || ep?.base_url || '');
    const attr = !ep ? `${x(appName)} 软件内置线路（非外置密钥）` : `在 ${x(appName)} 对应 → ${x(ep.agent_display_name || ep.label)}（${epState}）`;
    const btn = !ep ? '测同款中转' : dead || offline ? '测中转' : '一键验真';
    const tag = pretty.originTag ? ` <i class="xm">${x(pretty.originTag)}</i>` : '';
    return D('ut',
      D('fp-ah', `<span class="xw" title="${x(`${m.model} (${m.provider})`)}">${renderBrandIconHtml(m.model, { provider: m.provider, size: 18 })}${S('fp-om', x(middleEllipsisModel(pretty.display, 26)))}</span>${B(`data-fp-m="${x(m.model)}" data-fp-p="${x(m.provider)}" data-fp-c="${x(m.client_id)}"${probing || speedBusy ? ' disabled' : ''}`, btn)}`)
      + D(`u3${ep && !dead && !offline ? ' is-live' : ''}`, attr)
      + D('fp-am', `${x(vlabel(m.client_id))} · ${x(formatCompactTokens(m.total_tokens))} · ${x(formatReadableMoneyFromUsd(m.cost_usd, snap!.currency, snap!.usd_to_cny))}${tag}`)
      + D('uw', `<span>速度 ${m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)}ms/1k` : '—'}</span><span>缓存 ${hit}%</span>${T(rc, r ? `${rl} ${r.confidence_score}分` : rl)}`),
    );
  };

  const paintArchiveSection = () => {
    paintFilter();
    const ag = $('fpArchiveGrid');
    if (!ag || !snap) return;
    const all = snap.periods.all?.models ?? [];
    const list = [...(archiveFilter === 'all' ? all : all.filter((m) => m.client_id === archiveFilter))]
      .sort((a, b) => b.total_tokens - a.total_tokens)
      .slice(0, 12);
    ag.innerHTML = list.length
      ? list.map(archiveCard).join('')
      : D('u7', archiveFilter === 'all' ? '暂无本机模型记录，请在上方验真台填入中转站地址与密钥开始测试。' : '该软件下暂无模型记录。');
  };

  const clearHost = (host: HTMLElement) => { host.classList.add('hidden'); host.innerHTML = ''; };
  const beginHostRender = (hostId: string, expectedTask: 'verify' | 'speed', closeId: string, onClose: () => void) => {
    const host = $(hostId);
    if (!host) return null;
    if (!viewActive) { dirtyWhileHidden = true; return null; }
    if (task !== expectedTask) { host.classList.add(HID); host.hidden = true; return null; }
    host.hidden = false;
    return { host, closeBtn: S('xc', B(`id="${closeId}"`, '收起')), bindClose: () => onClk($(closeId), onClose) };
  };

  const paintSpeedReport = () => {
    const gate = beginHostRender('fpSpeedHost', SPD, 'fpCloseSpeedBtn', () => {
      activeSpeedReport = null; speedError = null; paintSpeedReport();
    });
    if (!gate) return;
    const { host, closeBtn, bindClose } = gate;

    if (speedBusy) {
      host.classList.remove(HID);
      host.innerHTML = D('wz', `<span>正在流式测速「${x(speedTitle)}」· 已用时 <strong id="fpSpeedElapsed">${elapsedOf(SPD)}</strong>s · 采集 SSE 首字延迟与纯生成速率（${speedRounds} 轮，${BY_CHUNK}）…</span>${closeBtn}`);
      return bindClose();
    }
    if (speedError) {
      host.classList.remove(HID);
      host.innerHTML = fpErrBanner('err', '测速失败', speedError.title, speedError.message, closeBtn, speedError.detail);
      return bindClose();
    }
    if (!activeSpeedReport && !speedHistory.length) return clearHost(host);

    host.classList.remove(HID);
    let reportHtml = '';
    if (activeSpeedReport) {
      const r = activeSpeedReport;
      const isLegacy = !r.sample_kind && r.rankable === undefined;
      const rankable = isRankableSpeedReport(r);
      const kind = r.sample_kind || (rankable ? 'complete_stream' : 'legacy');
      const gradeCls = rankable && r.smoothness_grade ? (SMOOTH_CLASS[r.smoothness_grade] ?? 'info') : 'warn';
      const statusMap: Record<string, string> = {
        non_stream: '非流式响应',
        timeout: '流式测速超时中断',
        partial_stream: r.sample_count === 1 ? '单块流响应（样本不足）' : '流式响应中断',
        failed: '测速未完成',
      };
      const statusBadge = isLegacy ? '历史记录，指标不完整' : (statusMap[kind] ?? `流式测速 · ${r.smoothness_grade ?? UNRATED}`);
      const roundMeta = rankable ? `${r.rounds_succeeded}/${r.rounds_requested} 轮完整流式` : `${NO_RANK} · ${UNRATED}`;
      const curveSvg = speedTimelineSvg(r.timeline, {
        width: Math.max(360, (host.clientWidth || 720) - 36),
        height: 176, avgTps: r.decode_tps_avg, peakTps: r.peak_tps,
        emptyLabel: kind === 'non_stream'
          ? `非流式整包响应，无分段流式时序（${NO_RANK}）`
          : isLegacy ? '历史记录，指标不完整（未保存时序）' : `采样未完整结束，未生成分段速率曲线（${NO_RANK}）`,
      });

      const metricsHtml = kind === 'non_stream'
        ? M('总耗时', r.total_ms != null ? `${(r.total_ms / 1000).toFixed(2)} s` : UNTESTED, '整包返回（无分块时间戳）')
          + M('整体吞吐 Overall TPS', fmtNum(r.overall_tps, 1, TOK_S), '包含首字等待时间')
          + M('首字延迟 TTFT', UNTESTED, '非流式响应无首块时间')
          + M('生成速度 / 停顿', UNTESTED, '未测 Decode TPS、ITL 抖动与流畅度')
        : !rankable
          ? M('已接收输出', `${r.sample_count ?? 0} 个输出块`, r.total_ms != null ? `已用时 ${(r.total_ms / 1000).toFixed(2)} s · ${r.protocol_eof_observed ? '已见结束信号' : '未见结束信号'}` : '数据不完整')
            + M('首字延迟 TTFT', fmtInt(r.ttft_p50_ms, ' ms'), r.ttft_p50_ms != null ? `首个输出块到达（${BY_CHUNK}）` : '未观测到有效首块')
            + M('纯生成速度 Decode TPS', UNTESTED, r.sample_count === 1 ? '仅 1 个输出块，样本不足' : '未完整收尾，不估算纯生成速度')
            + M('卡顿与流畅度', UNRATED, r.sample_count === 1 ? '单块流不估算 ITL 抖动/停顿' : `不完整轮次不评级且${NO_RANK}`)
          : M('首字延迟 TTFT', fmtInt(r.ttft_p50_ms, ' ms'), `P50 · P95 ${r.ttft_p95_ms ?? r.ttft_p50_ms ?? UNTESTED} ms（${BY_CHUNK}）`)
            + M('纯生成速度 Decode TPS', fmtNum(r.decode_tps_avg, 1, TOK_S), `峰值 ${fmtNum(r.peak_tps, 1)}${TOK_S}（已扣 TTFT，${BY_CHUNK}）`)
            + M('单字间隔 TPOT', fmtNum(r.tpot_avg_ms, 1, ' ms/tok'), `首块至尾块平均（${BY_CHUNK}）`)
            + M('块间隔抖动 ITL / Stutter', fmtNum(r.itl_jitter_ms, 1, ' ms'), r.max_stutter_ms != null ? `最大单次停顿 ${r.max_stutter_ms} ms（${BY_CHUNK}）` : '样本间隔不足，未估算方差');

      const unratedNotice = !rankable
        ? D('wo', x(isLegacy ? `历史记录，指标不完整（不参与当前排行榜）。` : r.unrated_reason || `本次采样未满足完整多块流式条件，${NO_RANK}。`))
        : '';

      const roundsHtml = r.rounds.length > 1
        ? D('x4', r.rounds.map((rd) => {
            if (rd.error) return D('kx is-err', N(`第 ${rd.round} 轮`) + N(`失败：${x(rd.error)}`));
            if (rd.rankable !== true) {
              const rdTag = ROUND_MODE[rd.sample_kind ?? ''] ?? (rd.sample_count === 1 ? '单块不足' : '未完整流');
              const ov = rd.overall_tps != null ? ` · 整体吞吐 ${rd.overall_tps.toFixed(1)}${TOK_S}` : '';
              return D('kx is-err', N(`第 ${rd.round} 轮 · ${rdTag}`) + N(`已收 ${rd.sample_count ?? 0} 块 · ${rd.total_ms}ms${ov} · ${NO_RANK}`));
            }
            return D('kx', [
              `第 ${rd.round} 轮`, `TTFT ${rd.ttft_ms ?? UNTESTED}ms`, `Decode ${fmtNum(rd.decode_tps, 1)}${TOK_S}`,
              `峰值 ${fmtNum(rd.peak_tps, 1)}`, `输出 ${rd.output_tokens} tok`, `最大停顿 ${fmtInt(rd.max_stutter_ms, 'ms')}`,
            ].map(N).join(''));
          }).join(''))
        : '';
      reportHtml = D('vd',
        D(`fp-vb is-${gradeCls}`,
          D('uo', `${S(`wn is-${gradeCls}`, x(statusBadge))}<strong class="ur">${x(r.host_hint)} · ${x(r.model)}</strong>${S('xm', `${x(r.protocol.toUpperCase())} · ${x(roundMeta)}`)}`)
          + D('uq', copyBtn('fpSpeedCopyBtn', '复制测速结果') + closeBtn),
        )
        + unratedNotice + D('uy', metricsHtml) + D('xg', curveSvg) + roundsHtml,
      );
    }

    const ranked = rankSpeedTestReports(speedHistory);
    let leaderboardHtml = '';
    if (ranked.length > 0) {
      const td = (s: string, num = false) => `<td${num ? ' class="num"' : ''}>${s}</td>`;
      const th = (s: string, num = false) => `<th${num ? ' class="num"' : ''}>${s}</th>`;
      const rows = ranked.map((it, idx) => {
        const cls = it.smoothness_grade ? (SMOOTH_CLASS[it.smoothness_grade] ?? 'info') : 'warn';
        const cur = activeSpeedReport && isRankableSpeedReport(activeSpeedReport)
          && it.host_hint === activeSpeedReport.host_hint && it.model === activeSpeedReport.model && it.protocol === activeSpeedReport.protocol;
        return `<tr class="${cur ? 'is-current' : ''}">${[
          td(`#${idx + 1}`, true),
          td(`<strong>${x(it.host_hint)}</strong>${D('uh', x(middleEllipsisModel(it.model, 28)))}`),
          td(x(it.protocol)),
          td(`<strong>${fmtNum(it.decode_tps_avg, 1)}</strong> <small>/ ${fmtNum(it.peak_tps, 1)}</small>`, true),
          td(`${fmtInt(it.ttft_p50_ms, 'ms')} <small>/ ${fmtInt(it.ttft_p95_ms, 'ms')}</small>`, true),
          td(fmtNum(it.tpot_avg_ms, 1, 'ms'), true),
          td(`${fmtNum(it.itl_jitter_ms, 1, 'ms')} / ${fmtInt(it.max_stutter_ms, 'ms')}`, true),
          td(T(cls, it.smoothness_grade ?? UNRATED)),
        ].join('')}</tr>`;
      }).join('');
      const headCols = [['排名', true], ['站点 / 模型', false], ['协议', false], ['Decode / 峰值 (tok/s)', true], ['TTFT P50 / P95', true], ['TPOT', true], ['ITL 抖动 / 最大停顿', true], ['流畅度', false]] as const;
      leaderboardHtml = D('v5',
        D('dash-section-head',
          S('dash-section-title', `多站测速横向对比榜（仅计入完整流式，已测 ${ranked.length} 站 · ${BY_CHUNK}）`)
          + D('uq', copyBtn('fpSpeedCompareCopyBtn', '复制对比摘要') + B('id="fpSpeedClearHistoryBtn"', '清空对比榜')),
        )
        + D('vw', `<table class="dash-table wa"><thead><tr>${headCols.map(([l, n]) => th(l, n)).join('')}</tr></thead><tbody>${rows}</tbody></table>`),
      );
    }

    host.innerHTML = reportHtml + leaderboardHtml;
    bindClose();

    onClk($('fpSpeedCopyBtn'), () => {
      if (!activeSpeedReport) return;
      const r = activeSpeedReport;
      const ok = isRankableSpeedReport(r);
      const lines = !ok
        ? [
            `【智枢测速记录（${NO_RANK}）】${r.host_hint} · ${r.model} (${r.protocol})`,
            `状态：${r.sample_kind || '历史记录'} | 总耗时：${fmtInt(r.total_ms, 'ms')} | 整体吞吐：${fmtNum(r.overall_tps, 1, TOK_S)}`,
            `说明：${r.unrated_reason || '指标不完整，未测 TTFT 与停顿'}`,
          ]
        : [
            `【智枢 SSE 专项测速（${BY_CHUNK}）】${r.host_hint} · ${r.model} (${r.protocol})`,
            `流畅度：${r.smoothness_grade ?? UNRATED} | 完整流式：${r.rounds_succeeded}/${r.rounds_requested} 轮`,
            `TTFT：P50 ${r.ttft_p50_ms}ms / P95 ${r.ttft_p95_ms ?? r.ttft_p50_ms}ms`,
            `Decode TPS：${fmtNum(r.decode_tps_avg, 1)}${TOK_S}（峰值 ${fmtNum(r.peak_tps, 1)}${TOK_S}，已扣 TTFT）`,
            `TPOT：${fmtNum(r.tpot_avg_ms, 1, ' ms/tok')} | ITL 抖动：${fmtNum(r.itl_jitter_ms, 1, ' ms')} | 最大停顿：${fmtInt(r.max_stutter_ms, ' ms')}`,
          ];
      copyWithFeedback('fpSpeedCopyBtn', lines.join('\n'), ok ? '测速结果已复制' : '测速记录已复制');
    });
    onClk($('fpSpeedCompareCopyBtn'), () => {
      const txt = formatSpeedComparisonMarkdown(ranked);
      if (txt) copyWithFeedback('fpSpeedCompareCopyBtn', txt, '多站测速横向对比摘要已复制');
    });
    onClk($('fpSpeedClearHistoryBtn'), () => { speedHistory = []; activeSpeedReport = null; paintSpeedReport(); });
  };

  const paintAll = () => {
    if (!viewActive) { dirtyWhileHidden = true; return; }
    syncTaskUi();
    const live = liveApiEps(), folded = foldedEps();
    const sum = $('fpAutoSummary'), ab = $<HTMLButtonElement>('fpAutoAllBtn'), rb = $<HTMLButtonElement>('fpRediscoverBtn'), bar = $('fpChannelsBar');
    const oauthCount = eps.filter((e) => !hiddenIds.has(e.id) && isOauthManaged(e)).length;
    if (sum) {
      sum.textContent = checkingHealth
        ? '正在并发探测渠道连通性，精准区分可用配置与失效配置…'
        : `已按 AI 软件分组 · ${live.length} 个可用配置支持一键验真与测速${oauthCount ? ` · ${oauthCount} 个内置订阅` : ''}${folded.length ? `（${folded.length} 个失效/停用/未启动已折叠）` : ''}`;
    }
    if (ab) {
      ab.disabled = probing || speedBusy;
      ab.innerHTML = probing ? '验真中…' : `${IC('bolt', 14)}<span>${live.length ? `一键体检(${live.length})` : '手动验真'}</span>`;
    }
    if (rb) { rb.disabled = checkingHealth || probing || speedBusy; rb.textContent = checkingHealth ? '实测中…' : '重扫实测'; }
    if (bar) paintChannels(bar);
    const bl = $('fpBaselinesList');
    if (bl) {
      bl.innerHTML = bases.length
        ? bases.map((b) => D(`xi${b.id === baseId ? ' is-selected' : ''}`,
            D('fp-bt', `${S('xx', `${renderBrandIconHtml(b.claimed_model, { size: 16 })}<strong>${x(b.name)}</strong>`)}${S('fp-bm', new Date(b.created_at_ms || Date.now()).toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' }))}`)
            + D('fp-ba', B(`data-fp-u="${x(b.id)}"`, '设为基准') + B(`data-fp-d="${x(b.id)}"`, '删除', ' fp-db')),
          )).join('')
        : D('u7', '首次验真通过后自动留档，下次复检自动对比防降智。');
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
    if (!needDesktop()) return;
    try {
      const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model || r.metadata.returned_model || '模型'} (${r.host_hint})`, r);
      bases = [s, ...bases.filter((b) => b.id !== s.id)];
      baseId = s.id;
      paintAll();
      showToast('已存为基准，下次验真自动比对');
    } catch (e) { showToast(`保存失败：${formatIpcError(e)}`); }
  };

  const paintReport = () => {
    const gate = beginHostRender('fpReportHost', 'verify', 'fpCloseReportBtn', () => { batch = []; report = null; paintReport(); });
    if (!gate) return;
    const { host, closeBtn, bindClose } = gate;
    if (probing) {
      host.classList.remove('hidden');
      host.innerHTML = D('wz', `<span>正在验真「${x(title)}」· 已用时 <strong id="fpProbeElapsed">${elapsedOf('probe')}</strong>s · 并发执行协议/分词/工具/思考/分布探针…</span>${closeBtn}`);
      return bindClose();
    }
    if (!batch.length && !report) return clearHost(host);
    host.classList.remove('hidden');
    const bHtml = batch.length > 1
      ? D('fp-bs', batch.map((it, i) => {
          const [t, c] = it.error === SKIP_LOCAL ? ['已跳过', 'muted'] : it.error ? ['失败', 'err']
            : it.report ? [`${(VM[it.report.verdict] ?? VM.collected)[0]} ${it.report.confidence_score}分`, (VM[it.report.verdict] ?? VM.collected)[1]] : ['待测', 'muted'];
          return `<button class="wi${i === activeIdx ? ' is-on' : ''}" type="button" data-fp-bi="${i}"><span>${x(it.label)}</span>${T(c, t)}</button>`;
        }).join(''))
      : '';
    const active = batch[activeIdx];
    if (active?.error) {
      const isSkip = active.error === SKIP_LOCAL;
      host.innerHTML = bHtml + fpErrBanner(isSkip ? 'info' : 'err', isSkip ? '未启动' : '连接失败', active.label, active.error, closeBtn, isSkip ? null : active.errorDetail);
      return bindClose();
    }
    const r = report;
    if (!r) return clearHost(host);
    const [vl, vc] = VM[r.verdict] ?? VM.collected;
    const capTag = (prefix: string, cap?: { status: string; detail: string }) => {
      const [t, c] = cap ? (CAP[cap.status] ?? [cap.status, 'muted']) : [UNTESTED, 'muted'];
      return T(c, `${prefix}:${t}`);
    };
    const md = r.metadata, tok = r.tokenizer;
    const inj = md.prompt_injection_suspected;
    const injVal = inj ? `疑似注入提示词（输入 ${tok.hi_prompt_tokens ?? '—'} tokens）` : `正常 · 无隐藏注入（仅 ${tok.hi_prompt_tokens ?? '—'} tokens）`;
    const speed = md.tok_per_sec != null ? ` · ${Math.round(md.tok_per_sec)}${TOK_S}` : '';
    const elapsedBadge = r.elapsed_ms ? ` · 用时 ${(r.elapsed_ms / 1000).toFixed(1)}s` : '';
    const cells = r.behavioral.map((c) => {
      const es = Object.entries(c.counts).sort((a, b) => b[1] - a[1]).slice(0, 4);
      const tot = Math.max(1, c.samples);
      const bars = es.length
        ? es.map(([t, n]) => {
            const pct = Math.round((n / tot) * 100);
            return D('ux', `${S('fp-dt', x(t))}${D('fp-dk', `<div class="fp-df" style="width:${pct}%"></div>`)}${S('fp-dp', `${pct}%`)}`);
          }).join('')
        : D('fp-es', '无采样');
      return D('uu', D('ud', `<span>${x(c.title)}</span><small>${c.jsd_vs_baseline != null ? `差异 ${c.jsd_vs_baseline.toFixed(3)}` : `熵 ${c.entropy_bits.toFixed(2)}`}</small>`) + D('fp-dl', bars));
    }).join('');
    const hdrs = md.headers_observed.length
      ? D('fp-hs', md.headers_observed.slice(0, 6).map((h) => `<span class="uc" title="${x(h.value)}">${x(h.name)}: ${x(h.value.slice(0, 22))}</span>`).join(''))
      : '';
    const capsCard = D('x3', `<small>原生能力核验</small>${D('wx', capTag('工具', r.capabilities.tool_use) + capTag('思考', r.capabilities.thinking) + capTag('缓存', r.capabilities.prompt_cache))}<span>共测 ${r.total_requests} 题（${r.failed_requests} 失败）${elapsedBadge}</span>`);

    host.innerHTML =
      bHtml
      + D(`fp-vb is-${vc}`,
          D('uo', `${S(`wn is-${vc}`, `${x(vl)} · ${r.confidence_score}分`)}<strong class="ur">${x(r.headline)}</strong>`)
          + D('uq', `${r.mode === 'quick' && active?.req ? B('id="fpDeepBtn"', '深度复检') : ''}${B('id="fpSaveBaselineBtn"', '存为基准')}${copyBtn('fpCopyBtn', '复制报告')}${closeBtn}`),
        )
      + (md.auto_resolved_model ? D('ve', `已自动匹配该渠道真实可用模型：${x(md.auto_resolved_model)}`) : '')
      + D('uy',
          M('模型与路由回显', x(md.returned_model || '未回显'), `${x(md.channel_hint)} · 首字 ${md.ttft_ms}ms${speed}`)
          + M('隐藏提示词检查', x(injVal), inj ? T('warn', '疑似注入') : T('ok', '无注入'))
          + M('分词器特征', x(tok.pure_delta_tokens != null ? `切词 Δ${tok.pure_delta_tokens}` : '未返回切词数'), x(tok.family_hint || '与官方切词差异越小越可信'))
          + capsCard
          + M('前后防降智对比', r.comparison ? `相似 ${r.comparison.similarity_pct}%` : '暂无基线', r.comparison ? x(r.comparison.baseline_name) : '建议存为基准以便复检比对'),
        )
      + renderStructuredChecksHtml(r)
      + `<details class="fp-det"><summary>专业技术取证（6 组单 Token 分布、响应头与综合发现 · ${x(r.digest)}）</summary>`
      + (r.findings.length ? `<ul class="ub">${r.findings.map((f) => `<li>${x(f)}</li>`).join('')}</ul>` : '')
      + D('fp-cg', cells) + hdrs + '</details>';

    const req = batch[activeIdx]?.req;
    onClk($('fpDeepBtn'), () => { if (req) void runOne({ ...req, mode: 'deep', title: `${req.model || r.metadata.requested_model} 深度复检` }); });
    onClk($('fpSaveBaselineBtn'), () => void saveBaseline(r));
    onClk($('fpCopyBtn'), () => copyReport(r));
    bindClose();
  };

  const autoSave = async (r: FingerprintReport) => {
    if (!isTauriRuntime() || r.failed_requests > 0 || !r.metadata.model_echo_match || r.verdict === 'mismatch') return;
    if (bases.some((b) => b.claimed_model.toLowerCase() === r.metadata.requested_model.toLowerCase() && b.host_hint.toLowerCase() === r.host_hint.toLowerCase())) return;
    try { const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model} (${r.host_hint})`, r); bases = [s, ...bases.filter((b) => b.id !== s.id)]; } catch {}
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

  const demoteOnProbeFailure = (epId: string, errMsg: string): boolean => {
    if (!epId) return false;
    const prev = healthMap.get(epId);
    const kind = AUTH_FAIL_RE.test(errMsg) ? ['auth_failed', '实测认证失败：密钥已失效或无权限']
      : QUOTA_FAIL_RE.test(errMsg) ? ['quota_exhausted', '实测提示余额不足或额度已耗尽'] : null;
    if (!kind) return false;
    healthMap.set(epId, { endpoint_id: epId, health_status: kind[0], health_reason: kind[1], latency_ms: prev?.latency_ms ?? 0, live_models: prev?.live_models ?? [] });
    return true;
  };

  const promoteOnProbeSuccess = (epId: string, ttftMs: number): boolean => {
    if (!epId) return false;
    const ep = eps.find((k) => k.id === epId);
    const wasDead = ep ? isDeadStatus(healthOf(ep).status) : false;
    const prev = healthMap.get(epId);
    const hit: EndpointHealthResult = {
      endpoint_id: epId, health_status: 'alive', health_reason: null,
      latency_ms: Math.max(0, Math.round(ttftMs || prev?.latency_ms || 0)),
      live_models: prev?.live_models?.length ? prev.live_models : ep?.available_models ?? [],
    };
    healthMap.set(epId, hit);
    if (ep) syncHealthToEndpoint(ep, hit);
    return wasDead;
  };

  const runHealthCheck = async (notify = false, force = false) => {
    if (!isTauriRuntime()) return;
    checkingHealth = true;
    paintAll();
    if (notify) showToast('正在并发发送极简连通性探测，区分可用配置与失效配置…');
    try {
      for (const item of (await ipc.checkFingerprintEndpointsHealth(force)) ?? []) {
        healthMap.set(item.endpoint_id, item);
        const ep = eps.find((k) => k.id === item.endpoint_id);
        if (ep) syncHealthToEndpoint(ep, item);
      }
    } catch {}
    checkingHealth = false;
    paintAll();
    if (notify) {
      const deadCount = eps.filter((e) => !hiddenIds.has(e.id) && isDeadStatus(healthOf(e).status) && e.source_label !== '本地推理引擎').length;
      showToast(`探测完成：${liveApiEps().length} 个可用配置，${deadCount} 个失效/停用/未启动已折叠`);
    }
  };

  const recordSavedRelay = async (srId: string | undefined, r: FingerprintReport, fallbackModel: string) => {
    if (!srId) return;
    try { savedRelays = await ipc.recordSavedRelayResult(srId, r.verdict, r.confidence_score, r.metadata.returned_model || r.metadata.requested_model || fallbackModel); } catch {}
  };

  const withProbeSession = async (epId: string, initialTitle: string, body: () => Promise<void>) => {
    if (isProbingBusy() || !needDesktop()) return;
    if (task !== 'verify') { task = 'verify'; syncTaskUi(); }
    probing = true; probingEpId = epId; title = initialTitle; batch = []; activeIdx = 0; report = null;
    startTimer('probe', 'fpProbeElapsed');
    paintAll();
    scrollTopTo('fpReportHost');
    try { await body(); } finally {
      stopTimer('probe');
      probing = false; probingEpId = '';
      paintAll();
      scrollTopTo('fpReportHost');
    }
  };

  const finishBatch = () => {
    const firstOk = batch.findIndex((b) => b.report);
    activeIdx = firstOk >= 0 ? firstOk : 0;
    report = batch[activeIdx]?.report ?? null;
  };

  const runFp = (o: RunReq, fpMode: 'quick' | 'deep', bId: string | null) =>
    ipc.runModelFingerprint({ protocol: o.protocol, base_url: o.base_url, api_key: o.api_key, endpoint_id: o.epId || null, model: o.model, mode: fpMode, baseline_id: bId });

  const runOne = (o: RunReq & { mode: 'quick' | 'deep'; title: string }) =>
    withProbeSession(o.epId || '', o.title, async () => {
      showToast(`正在验真「${o.title}」…`);
      try {
        const r = await runFp(o, o.mode, baseId || null);
        report = r;
        batch = [{ label: o.title, report: r, req: { epId: o.epId, protocol: o.protocol, base_url: o.base_url, api_key: o.api_key, model: o.model } }];
        const promoted = promoteOnProbeSuccess(o.epId, r.metadata.ttft_ms);
        remember(r.metadata.returned_model || o.model || o.epId, r);
        await autoSave(r);
        await recordSavedRelay(o.savedRelayId || (o.epId.startsWith('saved:') ? o.epId.slice(6) : ''), r, o.model);
        showToast(`验真完成：${(VM[r.verdict] ?? VM.collected)[0]} (${r.confidence_score}分)${promoted ? '，已自动恢复至可用区' : ''}`);
      } catch (e) {
        const parts = extractErrorParts(e);
        batch = [{ label: o.title, error: parts.message, errorDetail: parts.detail }];
        report = null;
        const demoted = demoteOnProbeFailure(o.epId, `${parts.message}\n${parts.detail ?? ''}`);
        showToast(demoted ? '该配置余额不足或未授权，已移入底部「已失效配置」折叠区' : `验真失败：${parts.message}`);
      }
    });

  const runSpeedTest = async (o: { epId: string; protocol: Proto; base_url: string; api_key: string | null; model: string; title: string }) => {
    if (speedBusy) return showToast('正在执行流式测速，请稍候…');
    if (!needDesktop()) return;
    if (task !== 'speed') { task = 'speed'; syncTaskUi(); }
    speedBusy = true; speedEpId = o.epId || ''; speedTitle = o.title; speedError = null;
    startTimer('speed', 'fpSpeedElapsed');
    paintAll();
    scrollTopTo('fpSpeedHost');
    showToast(`正在对「${o.title}」执行 ${speedRounds} 轮流式测速…`);
    try {
      const res = await ipc.runModelSpeedTest({
        protocol: o.protocol, base_url: o.base_url, api_key: o.api_key,
        endpoint_id: o.epId || null, model: o.model, rounds: speedRounds, max_tokens: 160,
      });
      activeSpeedReport = res;
      if (isRankableSpeedReport(res)) {
        speedHistory = [res, ...speedHistory.filter((it) => !(it.host_hint === res.host_hint && it.model === res.model && it.protocol === res.protocol))].slice(0, 12);
      }
      if (shouldPromoteSpeedResult(res) && res.ttft_p50_ms != null) promoteOnProbeSuccess(o.epId, res.ttft_p50_ms);
      showToast(
        isRankableSpeedReport(res)
          ? `测速完成：Decode ${fmtNum(res.decode_tps_avg, 1)}${TOK_S} · TTFT ${res.ttft_p50_ms}ms · ${res.smoothness_grade ?? UNRATED}`
          : res.sample_kind === 'non_stream'
            ? `已返回非流式响应（整体吞吐 ${fmtNum(res.overall_tps, 1, TOK_S)}，未测 TTFT 与停顿，${NO_RANK}）`
            : `测速未完整完成（${res.sample_kind === 'timeout' ? '超时中断' : '样本不足/中断'}，已保留已收数据，${NO_RANK}）`,
      );
    } catch (e) {
      const parts = extractErrorParts(e);
      speedError = { title: o.title, message: parts.message, detail: parts.detail };
      showToast(`测速失败：${parts.message}`);
    } finally {
      stopTimer('speed');
      speedBusy = false; speedEpId = '';
      paintAll();
      scrollTopTo('fpSpeedHost');
    }
  };

  const friendlyError = (e: DiscoveredEndpoint, err: unknown) => {
    const msg = formatIpcError(err);
    return (e.is_local || isLocalEngine(e)) && /(ECONNREFUSED|refused|connect|连接|拒绝|127\.0\.0\.1|localhost|not running|未启动)/i.test(msg) ? SKIP_LOCAL : msg;
  };

  const runAll = async () => {
    const live = liveApiEps();
    if (!live.length) { toggleManual(true); return showToast('暂无可用渠道，已展开手动验真台'); }
    await withProbeSession('', '', async () => {
      showToast(`开始依次验真 ${live.length} 个可用配置…`);
      let demotedCount = 0;
      for (const ep of live) {
        const m = bestModel(ep) || '', lbl = epTitle(ep, m);
        probingEpId = ep.id; title = lbl; paintAll();
        const req: RunReq = { epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m };
        try {
          const r = await runFp(req, 'quick', null);
          promoteOnProbeSuccess(ep.id, r.metadata.ttft_ms);
          batch.push({ label: lbl, report: r, req });
          remember(r.metadata.returned_model || m || ep.id, r);
          await autoSave(r);
        } catch (e) {
          const parts = extractErrorParts(e), msg = friendlyError(ep, e);
          batch.push({ label: lbl, error: msg, errorDetail: msg === SKIP_LOCAL ? null : parts.detail, req });
          if (demoteOnProbeFailure(ep.id, `${parts.message}\n${parts.detail ?? ''}`)) demotedCount += 1;
        }
      }
      finishBatch();
      showToast(`一键体检完成：${batch.filter((b) => b.report).length}/${batch.length} 渠道通过${demotedCount ? `，${demotedCount} 个失效配置已自动折叠` : ''}`);
    });
  };

  const fetchManualModels = async () => {
    if (!needDesktop()) return;
    const { p, baseRaw, keyRaw, savedEp } = readManualReq();
    if (!baseRaw && !savedEp) return showToast('请先贴入中转站网址（如 https://api.xxx.com/v1）');
    showToast('正在自动探测协议并拉取可用模型…');
    try {
      const res = await ipc.listFingerprintModels({ protocol: p, base_url: baseRaw, api_key: keyRaw, endpoint_id: savedEp || null });
      const models = res.models ?? [];
      manualModels = models;
      manualModelsSource = res.source || 'live_api';
      selectedManualModels.clear();
      const mod = inp('fpModel'), typed = mod?.value.trim() || '';
      if (typed && models.includes(typed)) selectedManualModels.add(typed);
      else if (models.length) selectedManualModels.add(models[0]);
      if (res.detected_protocol && p === 'auto' && /^(openai|anthropic|gemini)$/.test(res.detected_protocol)) {
        setFields({ p: res.detected_protocol });
      }
      const dl = $('fpModelList');
      if (dl) dl.innerHTML = models.map((m) => `<option value="${x(m)}"></option>`).join('');
      if (mod && !typed && models.length) mod.value = models[0];
      paintManualChips();
      const protoLabel = res.detected_protocol === 'anthropic' ? 'Claude 接口' : res.detected_protocol === 'gemini' ? 'Gemini 接口' : 'OpenAI 兼容';
      showToast(
        models.length && manualModelsSource === 'live_api'
          ? `已自动识别为 ${protoLabel} · 拉取到 ${models.length} 个模型，可勾选批量验真`
          : res.warning || (models.length ? `在线模型列表不可用，已提供 ${models.length} 个兜底候选` : '未拉取到模型，请检查网址与密钥是否正确'),
      );
    } catch (e) { showToast(`拉取失败：${formatIpcError(e)}`); }
  };

  const runManualBatch = async (modelsToTest: string[]) => {
    const { p, baseRaw: base, keyRaw: key, savedEp: epId } = readManualReq();
    if (!base && !epId) return showToast('请先贴入中转站网址');
    const list = modelsToTest.slice(0, 6);
    await withProbeSession(epId, '', async () => {
      showToast(`开始批量验真 ${list.length} 个模型…`);
      for (const m of list) {
        title = m; paintAll();
        const req: RunReq = { epId, protocol: p, base_url: base, api_key: key, model: m, savedRelayId: activeSavedRelayId || undefined };
        try {
          const r = await runFp(req, mode, baseId || null);
          batch.push({ label: m, report: r, req });
          remember(r.metadata.returned_model || m, r);
          await autoSave(r);
          await recordSavedRelay(activeSavedRelayId, r, m);
        } catch (e) { batch.push({ label: m, error: formatIpcError(e), req }); }
      }
      finishBatch();
      showToast(`批量验真完成：${batch.filter((b) => b.report).length}/${list.length} 个模型已出报告`);
    });
  };

  const saveCurrentRelay = async () => {
    if (!needDesktop()) return;
    const { p, baseRaw: base, keyRaw: key, m: model } = readManualReq();
    if (!base) return showToast('请先贴入中转站网址');
    if (!key && !activeSavedRelayId) return showToast('请先贴入 API 密钥再收藏');
    const defaultHost = hostOf(base, '中转站');
    try {
      const wasEdit = Boolean(activeSavedRelayId);
      savedRelays = await ipc.saveRelayStation({
        id: activeSavedRelayId || null, name: defaultHost, protocol: p, baseUrl: base, apiKey: key || null, defaultModel: model || null,
      });
      if (!wasEdit || !savedRelays.some((r) => r.id === activeSavedRelayId)) activeSavedRelayId = savedRelays[0]?.id ?? '';
      paintSavedRelays();
      showToast(`已加密收藏「${defaultHost}」，密钥由系统安全凭据库本地加密保护`);
    } catch (e) { showToast(`收藏失败：${formatIpcError(e)}`); }
  };

  const openOauthRelay = (e: DiscoveredEndpoint) => {
    activeSavedRelayId = '';
    paintSavedRelays();
    const m = bestModel(e) || e.model_hint || '';
    const p = protoOf(m, e.protocol);
    setFields({ p, u: urlOf(p), uIfEmpty: true, m });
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
      setFields({ m: clean });
      $('fpWorkbench')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
      return showToast(`「${clean}」原渠道已失效，已展开验真台，填入同款中转网址即可验真`);
    }
    if (ep) return void runOne({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: clean, mode: 'quick', title: epTitle(ep, clean) });
    const p = protoOf(clean, provider);
    setFields({ p, u: urlOf(p), m: clean });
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
        speedResizeTimer = setTimeout(() => { speedResizeTimer = null; if (viewActive) paintSpeedReport(); }, 120);
      });
      speedResizeObserver.observe(speedHostEl);
    }

    const bindSeg = (ctrl: string, onPick: (b: HTMLElement) => void) => {
      const el = document.querySelector(`[data-control="${ctrl}"]`);
      bindGroupKeyNav(el, '.seg-btn');
      onClk(el, (e) => { const b = closestEl(e, '.seg-btn'); if (b) onPick(b); });
    };
    onClk($('fpAutoAllBtn'), () => void runAll());
    onClk($('fpManualToggle'), () => toggleManual());
    evOn($<HTMLSelectElement>('fpProtocol'), 'change', (e) => {
      if (typeof HTMLSelectElement !== 'undefined' && e.target instanceof HTMLSelectElement) setFields({ u: urlOf(e.target.value), uIfEmpty: true });
    });
    bindSeg('fpTask', (b) => {
      const next = b.dataset.task === SPD ? SPD : VER;
      if (next === task) return;
      task = next; syncTaskUi(); paintManualChips(); paintReport(); paintSpeedReport();
    });
    bindSeg('fpMode', (b) => {
      mode = b.dataset.mode === 'deep' ? 'deep' : QCK;
      togglePressed(document, '[data-control="fpMode"] .seg-btn', (n) => n.dataset.mode === mode);
    });
    bindSeg('fpSpeedRounds', (b) => {
      speedRounds = b.dataset.rounds === '3' ? 3 : 1;
      togglePressed(document, '[data-control="fpSpeedRounds"] .seg-btn', (n) => n.dataset.rounds === String(speedRounds));
    });
    syncTaskUi();
    onClk($('fpFetchModelsBtn'), () => void fetchManualModels());
    onClk($('fpSaveRelayBtn'), () => void saveCurrentRelay());

    const handleSmartPaste = (ev: ClipboardEvent) => {
      const parsed = parseSmartRelayPaste(ev.clipboardData?.getData('text') ?? '');
      if (!parsed?.baseUrl || !parsed.apiKey) return;
      ev.preventDefault();
      setFields({ u: parsed.baseUrl, k: parsed.apiKey, p: parsed.protocol });
      activeSavedRelayId = '';
      paintSavedRelays();
      showToast('已自动识别并拆分中转站网址与密钥');
    };
    evOn(inp('fpBaseUrl'), 'paste', handleSmartPaste);
    evOn(inp('fpApiKey'), 'paste', handleSmartPaste);
    evOn(inp('fpBaseUrl'), 'input', () => { if (activeSavedRelayId) { activeSavedRelayId = ''; paintSavedRelays(); } });
    evOn(inp('fpModel'), 'input', () => { if (activeSavedRelayId) { activeSavedRelayId = ''; paintSavedRelays(); } });
    evOn(inp('fpApiKey'), 'input', (e) => { if (!(e.target as HTMLInputElement).value.trim() && activeSavedRelayId) { activeSavedRelayId = ''; paintSavedRelays(); } });

    onClk($('fpRunBtn'), () => {
      if (selectedManualModels.size > 1) return void runManualBatch([...selectedManualModels]);
      const { p, baseRaw, keyRaw, savedEp, m } = readManualReq();
      if (!baseRaw && !savedEp) return showToast(NEED_URL);
      void runOne({
        epId: savedEp, protocol: p, base_url: baseRaw, api_key: keyRaw, model: m, mode,
        title: m || `${hostOf(baseRaw, '中转站')}（自动选模）`, savedRelayId: activeSavedRelayId || undefined,
      });
    });

    onClk($('fpSpeedBtn'), () => {
      const { p, baseRaw, keyRaw, savedEp, m } = readManualReq();
      if (!baseRaw && !savedEp) return showToast(NEED_URL);
      void runSpeedTest({ epId: savedEp, protocol: p, base_url: baseRaw, api_key: keyRaw, model: m, title: m || hostOf(baseRaw, '中转站') });
    });

    onClk($('fpModelChips'), (e) => {
      if (closestEl(e, '#fpBatchManualBtn')) return void runManualBatch([...selectedManualModels]);
      const m = closestEl(e, '[data-fp-mchip]')?.dataset.fpMchip ?? '';
      if (!m) return;
      if (selectedManualModels.has(m)) selectedManualModels.delete(m);
      else if (selectedManualModels.size >= 6) return showToast('单次批量验真最多勾选 6 个模型');
      else selectedManualModels.add(m);
      setFields({ m: [...selectedManualModels][0] ?? '' });
      paintManualChips();
    });

    onClk($('fpSavedRelaysBar'), (e) => {
      const btn = closestEl(e, '[data-fp-sr-speed],[data-fp-sr-run],[data-fp-sr-load],[data-fp-sr-del]');
      if (!btn) return;
      const ds = btn.dataset;
      if (ds.fpSrDel) {
        if (!isTauriRuntime()) return;
        const id = ds.fpSrDel;
        void ipc.deleteSavedRelay(id).then((list) => {
          savedRelays = list;
          if (activeSavedRelayId === id) activeSavedRelayId = '';
          paintSavedRelays();
          showToast('已从加密收藏夹移除');
        }).catch((err) => showToast(`删除失败：${formatIpcError(err)}`));
        return;
      }
      const sr = savedRelays.find((r) => r.id === (ds.fpSrSpeed || ds.fpSrRun || ds.fpSrLoad));
      if (!sr) return;
      activeSavedRelayId = sr.id;
      const m = sr.default_model || sr.last_model || '';
      const baseReq = { epId: `saved:${sr.id}`, protocol: (sr.protocol as Proto) || 'auto', base_url: sr.base_url, api_key: null, model: m, title: `${sr.name} · ${m || '自动选模'}` };
      if (ds.fpSrSpeed) void runSpeedTest(baseReq);
      else if (ds.fpSrRun) void runOne({ ...baseReq, mode, savedRelayId: sr.id });
      else {
        setFields({ u: sr.base_url, k: '', kPh: `已加密保存（${sr.key_masked}，留空直接使用已存密钥）`, p: sr.protocol || 'auto', m });
        paintSavedRelays();
        showToast(`已载入「${sr.name}」，直接点「一键验真」或「专项测速」即可`);
      }
    });

    onClk($('fpRediscoverBtn'), () => { loaded = false; void ensureLoaded(true, true); });
    evOn($('fpChannelsBar'), 'change', (e) => {
      const sel = closestEl<HTMLSelectElement>(e, '[data-fp-sel]');
      if (sel?.dataset.fpSel) epSelectedModel.set(sel.dataset.fpSel, sel.value);
    });
    onClk($('fpChannelsBar'), (e) => {
      const btn = closestEl(e, '[data-fp-lm],[data-fp-hide],[data-fp-unhide],[data-fp-oauth-test],[data-fp-speed-ep],[data-fp-ep]');
      if (!btn) return;
      const ds = btn.dataset;
      const id = ds.fpLm || ds.fpHide || ds.fpUnhide || ds.fpOauthTest || ds.fpSpeedEp || ds.fpEp || '';
      const ep = eps.find((k) => k.id === id);
      if (ds.fpHide || ds.fpUnhide) {
        if (ds.fpHide) hiddenIds.add(id); else hiddenIds.delete(id);
        saveHiddenIds(); paintAll();
        const nm = ep?.agent_display_name || ep?.label || '该配置';
        return showToast(ds.fpHide ? `已隐藏「${nm}」，可在底部折叠区随时恢复` : `已恢复「${nm}」`);
      }
      if (!ep) return;
      if (ds.fpLm) return void fetchModelsFor(ep, false);
      if (ds.fpOauthTest) return openOauthRelay(ep);
      const m = epSelectedModel.get(ep.id) ?? bestModel(ep);
      const req = { epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m, title: epTitle(ep, m) };
      if (ds.fpSpeedEp) void runSpeedTest(req);
      else void runOne({ ...req, mode: QCK });
    });

    onClk($('fpReportHost'), (e) => {
      const b = closestEl(e, '[data-fp-bi]');
      const i = b ? Number(b.dataset.fpBi) : -1;
      if (batch[i]) { activeIdx = i; report = batch[i].report ?? null; paintReport(); }
    });
    onClk($('fpArchiveFilter'), (e) => {
      const b = closestEl(e, '[data-fp-af]');
      if (b) { archiveFilter = b.dataset.fpAf ?? 'all'; paintArchiveSection(); }
    });
    onClk($('fpArchiveGrid'), (e) => {
      const b = closestEl(e, '[data-fp-m]');
      if (b) pickModel(b.dataset.fpM ?? '', b.dataset.fpP ?? '', b.dataset.fpC ?? '');
    });
    onClk($('fpBaselinesList'), (e) => {
      const u = closestEl(e, '[data-fp-u]');
      const d = closestEl(e, '[data-fp-d]');
      if (u) {
        baseId = u.dataset.fpU ?? '';
        $('fpBaselinesList')?.querySelectorAll<HTMLElement>('.xi').forEach((node) => {
          node.classList.toggle('is-selected', node.querySelector<HTMLElement>('[data-fp-u]')?.dataset.fpU === baseId);
        });
        showToast('已设为基准');
      } else if (d && isTauriRuntime()) {
        const id = d.dataset.fpD ?? '';
        void ipc.deleteFingerprintBaseline(id).then((n) => {
          bases = n; if (baseId === id) baseId = ''; paintAll(); showToast('已删除');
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
      for (const e of eps) if (e.available_models?.length) epModelsMap.set(e.id, e.available_models);
      paintAll();
      void runHealthCheck(notifyHealth, forceHealth);
      return;
    }
    paintAll();
  };

  const dispose = () => {
    stopTimer('probe');
    stopTimer('speed');
    if (focusTimer !== null) { clearTimeout(focusTimer); focusTimer = null; }
    if (speedResizeTimer !== null) { clearTimeout(speedResizeTimer); speedResizeTimer = null; }
    speedResizeObserver?.disconnect();
    speedResizeObserver = null;
  };

  return {
    render: (s) => { snap = s; bind(); if (!loaded) void ensureLoaded(); else paintAll(); },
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
        if (speedResizeTimer !== null) { clearTimeout(speedResizeTimer); speedResizeTimer = null; }
        return;
      }
      const wasInactive = !viewActive;
      viewActive = true;
      if (wasInactive && dirtyWhileHidden) { dirtyWhileHidden = false; paintAll(); }
      if (probing && timers.probe.start > 0) { if (!wasInactive) paintReport(); ensureTimerTick('probe', 'fpProbeElapsed'); }
      if (speedBusy && timers.speed.start > 0) { if (!wasInactive) paintSpeedReport(); ensureTimerTick('speed', 'fpSpeedElapsed'); }
    },
    dispose,
    debugGetActiveSavedRelayId: () => activeSavedRelayId,
    debugSetActiveSavedRelayId: (id: string) => { activeSavedRelayId = id; },
    debugSetTask: (nextTask: 'verify' | 'speed') => {
      task = nextTask; syncTaskUi(); paintManualChips(); paintReport(); paintSpeedReport();
    },
    debugGetTask: () => task,
  };
}
