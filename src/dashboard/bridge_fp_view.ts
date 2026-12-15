import { formatRelativeTime } from '../shared/format.ts';
import { renderIconHtml } from '../shared/icons.ts';
import { formatIpcError, ipc, isTauriRuntime } from '../shared/ipc.ts';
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

const $ = <T extends HTMLElement = HTMLElement>(id: string): T | null =>
  document.getElementById(id) as T | null;

function tierClass(tier: string): string {
  if (/旗舰/.test(tier)) return 'ok';
  if (/主力/.test(tier)) return 'info';
  return 'warn';
}

function sourceLabel(source: string): string {
  return /mcp|auto|tool|自动/i.test(source) ? 'MCP 自动交卷' : '手动粘贴';
}

function samplingChip(value: boolean | null): string {
  if (value === true) return '<span class="fp-tg ok">支持反向抽考</span>';
  if (value === false) return '<span class="fp-tg muted">未开反向抽考</span>';
  return '<span class="fp-tg muted">待下次握手探测</span>';
}

function truncate(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

export function buildBridgeItemChecks(r: BridgeQuizReport): BridgeQuizCheckItem[] {
  if (Array.isArray(r.item_checks) && r.item_checks.length > 0) {
    return r.item_checks;
  }
  const items: BridgeQuizCheckItem[] = [
    {
      title: '字符统计核验',
      passed: r.count_passed,
      detail: r.count_detail || (r.count_passed ? '字符计数与长度均符合题目要求' : '字符计数或长度存在偏差'),
    },
    {
      title: '格式与禁字约束',
      passed: r.constraint_passed,
      detail: r.constraint_detail || (r.constraint_passed ? '严格遵守句数与禁用词约束' : '未完全满足句数或禁用词限制'),
    },
  ];
  if (r.cutoff_observed) {
    items.push({
      title: '知识截止时间披露',
      passed: true,
      detail: `回复披露：${r.cutoff_observed}`,
    });
  }
  if (r.code_style_tags.length > 0) {
    items.push({
      title: '代码风格特征',
      passed: true,
      detail: r.code_style_tags.join(' / '),
    });
  }
  return items;
}

export function resolveBridgeLimitationNote(r: BridgeQuizReport): string {
  const note = r.limitation_note?.trim();
  return note || DEFAULT_LIMITATION_NOTE;
}

function peerCard(p: BridgePeerProfile): string {
  const version = p.client_version ? `<span class="fp-tg muted">v${x(p.client_version)}</span>` : '';
  const stack =
    `技术栈：${p.runtime_hint} · ${p.network_hint}`
    + (p.remote_ip ? ` (${p.remote_ip})` : '')
    + (p.protocol_version ? ` · 协议 ${p.protocol_version}` : '');
  const behavior =
    `累计 ${p.request_count} 次调用 · 最高 ${p.max_parallel_burst} 路并发`
    + (p.avg_poll_interval_sec ? ` · 约每 ${p.avg_poll_interval_sec} 秒轮询` : '')
    + ` · 路径 ${p.path_style}`;
  const toolChips = p.recent_tools
    .slice(0, 4)
    .map((t) => `<span class="fp-tg muted">${x(t)}</span>`)
    .join('');
  const ua = p.user_agent
    ? `<div class="bfp-ua" title="${x(p.user_agent)}">客户端标识：${x(truncate(p.user_agent, 76))}</div>`
    : '';

  return (
    `<div class="bfp-peer">`
    + `<div class="bfp-peer-head">`
    + `<div class="bfp-row">`
    + `<strong class="bfp-peer-name">${x(p.display_name)}</strong>`
    + version
    + `<span class="fp-tg info">${x(p.transport_mode)}</span>`
    + samplingChip(p.supports_sampling)
    + `<span class="bfp-time">${x(formatRelativeTime(p.last_seen_ms))}</span>`
    + `</div>`
    + `<button class="dash-mini-btn" type="button" data-bfp-fill="${x(p.display_name)}">设为被测对象</button>`
    + `</div>`
    + `<div class="bfp-line">${x(stack)}</div>`
    + `<div class="bfp-row bfp-behavior"><span class="bfp-line">${x(behavior)}</span>${toolChips}</div>`
    + ua
    + `</div>`
  );
}

function formatFamilyHint(r: BridgeQuizReport): string {
  const fam = (r.suspected_family || '').trim();
  const isUncertain = !fam || /线索不足|无法研判|未知/.test(fam);
  return isUncertain ? (fam || '线索不足，暂无法研判底层家族') : `${fam}（参考置信 ${r.confidence_pct}%）`;
}

export function renderBridgeReportCard(r: BridgeQuizReport): string {
  const drift = r.drift_summary;
  const driftWarn = !!drift && !/一致|稳定|无明显漂移/.test(drift);
  const driftBar = drift
    ? `<div class="bfp-drift${driftWarn ? ' is-warn' : ''}">${renderIconHtml(driftWarn ? 'warning' : 'check', { size: 14 })}<span>${x(drift)}</span></div>`
    : '';
  const itemChecks = buildBridgeItemChecks(r);
  const checksHtml = itemChecks
    .map(
      (chk) =>
        `<div class="bfp-check-row ${chk.passed ? 'is-pass' : 'is-fail'}">`
        + `<span class="bfp-check-ic">${renderIconHtml(chk.passed ? 'check' : 'x', { size: 13 })}</span>`
        + `<strong class="bfp-check-t">${x(chk.title)}</strong>`
        + `<span class="bfp-check-d">${x(chk.detail)}</span>`
        + `</div>`,
    )
    .join('');
  const findings = r.findings
    .slice(0, 6)
    .map((f) => `<li>${x(f)}</li>`)
    .join('');
  const codeStyle = r.code_style_tags.length ? r.code_style_tags.join(' / ') : '—';
  const limitNote = resolveBridgeLimitationNote(r);

  return (
    `<div class="bfp-rep">`
    + `<div class="bfp-row">`
    + `<span class="fp-tg ${tierClass(r.capability_tier)}">${x(r.capability_tier)}</span>`
    + `<strong class="bfp-score">${r.score} 分</strong>`
    + `<span class="bfp-peer-name">${x(r.peer_name)}</span>`
    + `<span class="fp-tg info">${x(sourceLabel(r.source))}</span>`
    + `<span class="bfp-time">${x(formatRelativeTime(r.evaluated_at_ms))}</span>`
    + `<span class="bfp-digest" title="${x(r.digest)}">${x(truncate(r.digest, 14))}</span>`
    + `<button class="dash-mini-btn bfp-copy-rep-btn" type="button" data-bfp-copy-rep="${x(r.id)}" title="复制本次能力评估摘要">${renderIconHtml('copy', { size: 12 })}<span>复制</span></button>`
    + `</div>`
    + `<div class="bfp-family">能力评估：<strong>${x(r.capability_tier)}</strong> · 风格倾向参考：${x(formatFamilyHint(r))}</div>`
    + driftBar
    + `<div class="bfp-checks-list">${checksHtml}</div>`
    + `<div class="bfp-row">`
    + `<span class="fp-tg muted">代码风格: ${x(codeStyle)}</span>`
    + (r.quiz_id ? `<span class="fp-tg muted">考卷编号: ${x(truncate(r.quiz_id, 12))}</span>` : '')
    + `</div>`
    + (findings ? `<ul class="bfp-findings">${findings}</ul>` : '')
    + `<div class="bfp-limit-note">${renderIconHtml('info', { size: 13 })}<span>${x(limitNote)}</span></div>`
    + `</div>`
  );
}

function formatBridgeReportText(r: BridgeQuizReport): string {
  const checks = buildBridgeItemChecks(r).map((c) => `- [${c.passed ? '通过' : '未通过'}] ${c.title}: ${c.detail}`);
  return [
    `【智枢远端能力评估】${r.peer_name} · ${r.capability_tier} (${r.score} 分)`,
    `风格参考：${formatFamilyHint(r)} | 来源：${sourceLabel(r.source)}`,
    r.drift_summary ? `历史漂移比对：${r.drift_summary}` : '',
    ...checks,
    ...r.findings.map((f) => `* ${f}`),
    resolveBridgeLimitationNote(r),
  ]
    .filter(Boolean)
    .join('\n');
}

export function createBridgeFingerprintController(
  showToast: (msg: string) => void,
): BridgeFingerprintController {
  let bound = false;
  let peers: BridgePeerProfile[] = [];
  let reports: BridgeQuizReport[] = [];

  const renderPeers = (): void => {
    const host = $('bfpPeersList');
    if (!host) return;
    host.innerHTML = peers.length
      ? peers.map(peerCard).join('')
      : `<div class="bfp-empty">${x(PEERS_EMPTY)}</div>`;
  };

  const renderReports = (): void => {
    const host = $('bfpReportsHost');
    if (!host) return;
    if (!reports.length) {
      host.innerHTML = `<div class="bfp-empty">${x(REPORTS_EMPTY)}</div>`;
      return;
    }
    const [latest, ...history] = reports;
    const latestHtml = renderBridgeReportCard(latest);
    const historyHtml = history.length
      ? `<details class="bfp-history"><summary>历史评估归档（${history.length} 条）</summary>`
        + history.map(renderBridgeReportCard).join('')
        + `</details>`
      : '';
    host.innerHTML = latestHtml + historyHtml;
  };

  const refresh = async (): Promise<void> => {
    bind();
    if (!isTauriRuntime()) {
      peers = [];
      reports = [];
      renderPeers();
      renderReports();
      return;
    }
    try {
      const [nextPeers, nextReports] = await Promise.all([
        ipc.getBridgePeers(),
        ipc.listBridgeQuizReports(),
      ]);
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
    const box = $('bfpPasteBox');
    const toggle = $('bfpTogglePasteBtn');
    box?.classList.toggle('hidden', !open);
    if (toggle) toggle.textContent = open ? '粘贴答卷研判 ▴' : '粘贴答卷研判 ▾';
    if (open) window.setTimeout(() => $<HTMLTextAreaElement>('bfpAnswerInput')?.focus(), 60);
  };

  const copyPrompt = async (): Promise<void> => {
    const target =
      $<HTMLInputElement>('bfpTargetInput')?.value.trim() || peers[0]?.display_name || '远端 AI 客户端';
    if (!isTauriRuntime()) {
      showToast('需在桌面客户端运行才能生成动态评测题');
      return;
    }
    try {
      const prompt = await ipc.getBridgeQuizPrompt(target);
      let ok = (await ipc.copyTextClipboard(prompt)) === true;
      if (!ok && typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(prompt);
        ok = true;
      }
      if (!ok) {
        showToast('复制动态评测题失败：剪贴板不可用');
        return;
      }
      flashCopySuccess($('bfpCopyPromptBtn'));
      showToast(`已复制「${target}」动态评测题，发送给对方后可自动交卷或粘贴回复研判`);
    } catch (err) {
      showToast(`复制动态评测题失败：${formatIpcError(err)}`);
    }
  };

  const evaluate = async (): Promise<void> => {
    const peerName =
      $<HTMLInputElement>('bfpTargetInput')?.value.trim() || peers[0]?.display_name || '远端 AI 客户端';
    const raw = $<HTMLTextAreaElement>('bfpAnswerInput')?.value.trim() ?? '';
    if (!raw) {
      showToast('请先将对方回复粘贴至输入框，再点击「立即研判」');
      return;
    }
    if (!isTauriRuntime()) {
      showToast('需在桌面客户端运行才能研判答卷');
      return;
    }
    const btn = $<HTMLButtonElement>('bfpEvalBtn');
    if (btn) btn.disabled = true;
    try {
      const report = await ipc.evaluateBridgeQuiz(peerName, raw);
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

    $('bfpRefreshPeersBtn')?.addEventListener('click', () => {
      void refresh().then(() => showToast('来访客户端与评估记录已刷新'));
    });

    $('bfpCopyPromptBtn')?.addEventListener('click', () => void copyPrompt());

    $('bfpTogglePasteBtn')?.addEventListener('click', () => {
      const open = $('bfpPasteBox')?.classList.contains('hidden') ?? false;
      setPasteOpen(open);
    });

    $('bfpEvalBtn')?.addEventListener('click', () => void evaluate());

    $('bfpPeersList')?.addEventListener('click', (ev) => {
      const btn = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-bfp-fill]') : null;
      if (!btn) return;
      const input = $<HTMLInputElement>('bfpTargetInput');
      if (input) {
        input.value = btn.dataset.bfpFill ?? '';
        input.focus();
      }
    });

    $('bfpReportsHost')?.addEventListener('click', (ev) => {
      const btn = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-bfp-copy-rep]') : null;
      if (!btn) return;
      const rep = reports.find((r) => r.id === btn.dataset.bfpCopyRep);
      if (!rep) return;
      const text = formatBridgeReportText(rep);
      void (async () => {
        try {
          let ok = isTauriRuntime() && (await ipc.copyTextClipboard(text)) === true;
          if (!ok && typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
            await navigator.clipboard.writeText(text);
            ok = true;
          }
          if (!ok) {
            showToast('复制失败，请手动选中文本复制');
            return;
          }
          flashCopySuccess(btn);
          showToast('已复制远端能力评估报告');
        } catch {
          showToast('复制失败，请手动选中文本复制');
        }
      })();
    });
  };

  return { refresh, bind };
}
