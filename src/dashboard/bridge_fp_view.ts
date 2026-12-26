import { byId, closestEl, evOn, formatRelativeTime } from '../shared/format.ts';
import { renderIconHtml, type IconName } from '../shared/icons.ts';
import { formatIpcError, ipc, isTauriRuntime, writeClipboardText } from '../shared/ipc.ts';
import type { BridgePeerProfile, BridgeQuizCheckItem, BridgeQuizReport } from '../shared/ipc.ts';
import { flashCopySuccess } from '../shared/ui_moments.ts';
import { escapeXml as x } from './charts.ts';

export interface BridgeFingerprintController {
  refresh: () => Promise<void>;
  bind: () => void;
}

const PEERS_EMPTY =
  '暂未检测到外部客户端接入；当远端 AI 工具通过 MCP 连接智枢后，此处会自动识别客户端标识、协议版本与并发习惯。';
const REPORTS_EMPTY =
  '支持两种评估方式：点击「复制动态评测题」发送给远端 AI，由其调用 MCP 自动交卷，或将对方完整回复粘贴回下方进行能力摸底与防降智比对。';
const DEFAULT_LIMITATION_NOTE =
  '边界说明：单轮纯文本问答无法独立证明精确底层型号，本结果仅用于能力梯队摸底与历次降智漂移对比。';

const $ = <T extends HTMLElement = HTMLElement>(id: string): T | null => byId(id) as T | null;
const D = (c: string, b: string) => `<div class="${c}">${b}</div>`;
const S = (c: string, b: string) => `<span class="${c}">${b}</span>`;
const TG = (c: string, t: string) => S(`fp-tg ${c}`, x(t));
const IC = (n: IconName, size: number) => renderIconHtml(n, { size });
const trunc = (t: string, max: number) => (t.length > max ? `${t.slice(0, max)}…` : t);
const tierClass = (t: string) => (/旗舰/.test(t) ? 'ok' : /主力/.test(t) ? 'info' : 'warn');
const sourceLabel = (s: string) => (/mcp|auto|tool|自动/i.test(s) ? 'MCP 自动交卷' : '手动粘贴');

export function buildBridgeItemChecks(r: BridgeQuizReport): BridgeQuizCheckItem[] {
  if (Array.isArray(r.item_checks) && r.item_checks.length > 0) return r.item_checks;
  const items: BridgeQuizCheckItem[] = [
    { title: '字符统计核验', passed: r.count_passed, detail: r.count_detail || (r.count_passed ? '字符计数与长度均符合题目要求' : '字符计数或长度存在偏差') },
    { title: '格式与禁字约束', passed: r.constraint_passed, detail: r.constraint_detail || (r.constraint_passed ? '严格遵守句数与禁用词约束' : '未完全满足句数或禁用词限制') },
  ];
  if (r.cutoff_observed) items.push({ title: '知识截止时间披露', passed: true, detail: `回复披露：${r.cutoff_observed}` });
  if (r.code_style_tags.length > 0) items.push({ title: '代码风格特征', passed: true, detail: r.code_style_tags.join(' / ') });
  return items;
}

export function resolveBridgeLimitationNote(r: BridgeQuizReport): string {
  return r.limitation_note?.trim() || DEFAULT_LIMITATION_NOTE;
}

function peerCard(p: BridgePeerProfile): string {
  const stack = `技术栈：${p.runtime_hint} · ${p.network_hint}${p.remote_ip ? ` (${p.remote_ip})` : ''}${p.protocol_version ? ` · 协议 ${p.protocol_version}` : ''}`;
  const behavior = `累计 ${p.request_count} 次调用 · 最高 ${p.max_parallel_burst} 路并发${p.avg_poll_interval_sec ? ` · 约每 ${p.avg_poll_interval_sec} 秒轮询` : ''} · 路径 ${p.path_style}`;
  const sample = p.supports_sampling === true ? TG('ok', '支持反向抽考') : TG('muted', p.supports_sampling === false ? '未开反向抽考' : '待下次握手探测');
  const head = D('vt',
    D('vy',
      `<strong class="v9">${x(p.display_name)}</strong>`
      + (p.client_version ? TG('muted', `v${p.client_version}`) : '')
      + TG('info', p.transport_mode)
      + sample
      + S('xn', x(formatRelativeTime(p.last_seen_ms))),
    )
    + `<button class="dash-mini-btn" type="button" data-bfp-fill="${x(p.display_name)}">设为被测对象</button>`,
  );
  const ua = p.user_agent ? `<div class="u6" title="${x(p.user_agent)}">客户端标识：${x(trunc(p.user_agent, 76))}</div>` : '';
  return D('wk',
    head
    + D('xo', x(stack))
    + D('vy uj', S('xo', x(behavior)) + p.recent_tools.slice(0, 4).map((t) => TG('muted', t)).join(''))
    + ua,
  );
}

function formatFamilyHint(r: BridgeQuizReport): string {
  const fam = (r.suspected_family || '').trim();
  return !fam || /线索不足|无法研判|未知/.test(fam) ? (fam || '线索不足，暂无法研判底层家族') : `${fam}（参考置信 ${r.confidence_pct}%）`;
}

export function renderBridgeReportCard(r: BridgeQuizReport): string {
  const drift = r.drift_summary;
  const driftWarn = !!drift && !/一致|稳定|无明显漂移/.test(drift);
  const driftBar = drift ? D(`vn${driftWarn ? ' is-warn' : ''}`, `${IC(driftWarn ? 'warning' : 'check', 14)}<span>${x(drift)}</span>`) : '';
  const checksHtml = buildBridgeItemChecks(r).map((chk) =>
    D(`bfp-check-row ${chk.passed ? 'is-pass' : 'is-fail'}`,
      S('vz', IC(chk.passed ? 'check' : 'x', 13))
      + `<strong class="u5">${x(chk.title)}</strong>`
      + S('x7', x(chk.detail)),
    ),
  ).join('');
  const findings = r.findings.slice(0, 6).map((f) => `<li>${x(f)}</li>`).join('');

  return D('x9',
    D('vy',
      TG(tierClass(r.capability_tier), r.capability_tier)
      + `<strong class="xt">${r.score} 分</strong>`
      + S('v9', x(r.peer_name))
      + TG('info', sourceLabel(r.source))
      + S('xn', x(formatRelativeTime(r.evaluated_at_ms)))
      + `<span class="vo" title="${x(r.digest)}">${x(trunc(r.digest, 14))}</span>`
      + `<button class="dash-mini-btn xu" type="button" data-bfp-copy-rep="${x(r.id)}" title="复制本次能力评估摘要">${IC('copy', 12)}<span>复制</span></button>`,
    )
    + D('wy', `能力评估：<strong>${x(r.capability_tier)}</strong> · 风格倾向参考：${x(formatFamilyHint(r))}`)
    + driftBar
    + D('x5', checksHtml)
    + D('vy',
      TG('muted', `代码风格: ${r.code_style_tags.length ? r.code_style_tags.join(' / ') : '—'}`)
      + (r.quiz_id ? TG('muted', `考卷编号: ${trunc(r.quiz_id, 12)}`) : ''),
    )
    + (findings ? `<ul class="vx">${findings}</ul>` : '')
    + D('bfp-limit-note', `${IC('info', 13)}<span>${x(resolveBridgeLimitationNote(r))}</span>`),
  );
}

function formatBridgeReportText(r: BridgeQuizReport): string {
  return [
    `【智枢远端能力评估】${r.peer_name} · ${r.capability_tier} (${r.score} 分)`,
    `风格参考：${formatFamilyHint(r)} | 来源：${sourceLabel(r.source)}`,
    r.drift_summary ? `历史漂移比对：${r.drift_summary}` : '',
    ...buildBridgeItemChecks(r).map((c) => `- [${c.passed ? '通过' : '未通过'}] ${c.title}: ${c.detail}`),
    ...r.findings.map((f) => `* ${f}`),
    resolveBridgeLimitationNote(r),
  ].filter(Boolean).join('\n');
}

export function createBridgeFingerprintController(showToast: (msg: string) => void): BridgeFingerprintController {
  let bound = false;
  let peers: BridgePeerProfile[] = [];
  let reports: BridgeQuizReport[] = [];

  const getTarget = () => $<HTMLInputElement>('bfpTargetInput')?.value.trim() || peers[0]?.display_name || '远端 AI 客户端';

  const renderPeers = (): void => {
    const host = $('bfpPeersList');
    if (host) host.innerHTML = peers.length ? peers.map(peerCard).join('') : D('vr', x(PEERS_EMPTY));
  };

  const renderReports = (): void => {
    const host = $('bfpReportsHost');
    if (!host) return;
    if (!reports.length) { host.innerHTML = D('vr', x(REPORTS_EMPTY)); return; }
    const [latest, ...history] = reports;
    host.innerHTML = renderBridgeReportCard(latest)
      + (history.length ? `<details class="vj"><summary>历史评估归档（${history.length} 条）</summary>${history.map(renderBridgeReportCard).join('')}</details>` : '');
  };

  const refresh = async (): Promise<void> => {
    bind();
    if (!isTauriRuntime()) { peers = []; reports = []; renderPeers(); renderReports(); return; }
    try {
      const [nextPeers, nextReports] = await Promise.all([ipc.getBridgePeers(), ipc.listBridgeQuizReports()]);
      peers = nextPeers ?? [];
      reports = nextReports ?? [];
    } catch (err) {
      showToast(`读取来访客户端与评估记录失败：${formatIpcError(err)}`);
      return;
    }
    renderPeers();
    renderReports();
  };

  const setPasteOpen = (open: boolean): void => {
    $('bfpPasteBox')?.classList.toggle('hidden', !open);
    const toggle = $('bfpTogglePasteBtn');
    if (toggle) toggle.textContent = open ? '粘贴答卷研判 ▴' : '粘贴答卷研判 ▾';
    if (open) window.setTimeout(() => $<HTMLTextAreaElement>('bfpAnswerInput')?.focus(), 60);
  };

  const copyText = async (text: string, btn: HTMLElement | null, okMsg: string, failMsg: string) => {
    const ok = await writeClipboardText(text);
    if (!ok) { showToast(failMsg); return; }
    flashCopySuccess(btn);
    showToast(okMsg);
  };

  const copyPrompt = async (): Promise<void> => {
    const target = getTarget();
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行才能生成动态评测题');
    try {
      const prompt = await ipc.getBridgeQuizPrompt(target);
      await copyText(prompt, $('bfpCopyPromptBtn'), `已复制「${target}」动态评测题，发送给对方后可自动交卷或粘贴回复研判`, '复制动态评测题失败：剪贴板不可用');
    } catch (err) {
      showToast(`复制动态评测题失败：${formatIpcError(err)}`);
    }
  };

  const evaluate = async (): Promise<void> => {
    const raw = $<HTMLTextAreaElement>('bfpAnswerInput')?.value.trim() ?? '';
    if (!raw) return showToast('请先将对方回复粘贴至输入框，再点击「立即研判」');
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行才能研判答卷');
    const btn = $<HTMLButtonElement>('bfpEvalBtn');
    if (btn) btn.disabled = true;
    try {
      const report = await ipc.evaluateBridgeQuiz(getTarget(), raw);
      reports = [report, ...reports.filter((r) => r.id !== report.id)];
      renderReports();
      const input = $<HTMLTextAreaElement>('bfpAnswerInput');
      if (input) input.value = '';
      setPasteOpen(false);
      showToast(`研判完成：${report.capability_tier}（${report.score} 分）`);
    } catch (err) {
      showToast(`研判失败：${formatIpcError(err)}`);
    } finally {
      if (btn) btn.disabled = false;
    }
  };

  const bind = (): void => {
    if (bound) return;
    bound = true;
    evOn($('bfpRefreshPeersBtn'), 'click', () => void refresh().then(() => showToast('来访客户端与评估记录已刷新')));
    evOn($('bfpCopyPromptBtn'), 'click', () => void copyPrompt());
    evOn($('bfpTogglePasteBtn'), 'click', () => setPasteOpen($('bfpPasteBox')?.classList.contains('hidden') ?? false));
    evOn($('bfpEvalBtn'), 'click', () => void evaluate());
    evOn($('bfpPeersList'), 'click', (ev) => {
      const btn = closestEl(ev, '[data-bfp-fill]');
      const input = btn ? $<HTMLInputElement>('bfpTargetInput') : null;
      if (input && btn) { input.value = btn.dataset.bfpFill ?? ''; input.focus(); }
    });
    evOn($('bfpReportsHost'), 'click', (ev) => {
      const btn = closestEl(ev, '[data-bfp-copy-rep]');
      const rep = btn ? reports.find((r) => r.id === btn.dataset.bfpCopyRep) : null;
      if (btn && rep) void copyText(formatBridgeReportText(rep), btn, '已复制远端能力评估报告', '复制失败，请手动选中文本复制');
    });
  };

  return { refresh, bind };
}
