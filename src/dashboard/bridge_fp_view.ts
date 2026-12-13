import { formatRelativeTime } from '../shared/format.ts';
import { renderIconHtml } from '../shared/icons.ts';
import { formatIpcError, ipc, isTauriRuntime } from '../shared/ipc.ts';
import type { BridgePeerProfile, BridgeQuizReport } from '../shared/ipc.ts';
import { escapeXml as x } from './charts.ts';

export interface BridgeFingerprintController {
  refresh: () => Promise<void>;
  bind: () => void;
}

const PEERS_EMPTY =
  '暂未抓到远端请求；任何云电脑或外部 AI 工具连上智枢后，这里会自动识别它的身份与调用习惯。';
const REPORTS_EMPTY =
  '适用于任意云电脑或远端 AI：点「一键复制盲测题」发给对方，它可直接自动提交答卷，或粘回回复立刻检测是不是真货。';

const $ = <T extends HTMLElement = HTMLElement>(id: string): T | null =>
  document.getElementById(id) as T | null;

function tierClass(tier: string): string {
  if (/旗舰/.test(tier)) return 'ok';
  if (/主力/.test(tier)) return 'info';
  return 'warn';
}

function sourceLabel(source: string): string {
  return /mcp|auto|tool|自动/i.test(source) ? 'AI 自动交卷' : '手动粘贴';
}

function samplingChip(value: boolean | null): string {
  if (value === true) return '<span class="fp-tg ok">支持反向抽考</span>';
  if (value === false) return '<span class="fp-tg muted">未开反向抽考</span>';
  return '<span class="fp-tg muted">待下次握手抓身份证</span>';
}

function truncate(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max)}…` : text;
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
    + `<div class="bfp-row">`
    + `<strong class="bfp-peer-name">${x(p.display_name)}</strong>`
    + version
    + `<span class="fp-tg info">${x(p.transport_mode)}</span>`
    + samplingChip(p.supports_sampling)
    + `<span class="bfp-time">${x(formatRelativeTime(p.last_seen_ms))}</span>`
    + `<button class="dash-mini-btn" type="button" data-bfp-fill="${x(p.display_name)}">填入盲测</button>`
    + `</div>`
    + `<div class="bfp-line">${x(stack)}</div>`
    + `<div class="bfp-row bfp-behavior"><span class="bfp-line">${x(behavior)}</span>${toolChips}</div>`
    + ua
    + `</div>`
  );
}

function reportCard(r: BridgeQuizReport): string {
  const drift = r.drift_summary;
  const driftWarn = !!drift && !/一致/.test(drift);
  const driftBar = drift
    ? `<div class="bfp-drift${driftWarn ? ' is-warn' : ''}">${renderIconHtml(driftWarn ? 'warning' : 'check', { size: 14 })}<span>${x(drift)}</span></div>`
    : '';
  const findings = r.findings
    .slice(0, 6)
    .map((f) => `<li>${x(f)}</li>`)
    .join('');
  const codeStyle = r.code_style_tags.length ? r.code_style_tags.join(' / ') : '—';

  return (
    `<div class="bfp-rep">`
    + `<div class="bfp-row">`
    + `<span class="fp-tg ${tierClass(r.capability_tier)}">${x(r.capability_tier)}</span>`
    + `<strong class="bfp-score">${r.score} 分</strong>`
    + `<span class="bfp-peer-name">${x(r.peer_name)}</span>`
    + `<span class="fp-tg info">${x(sourceLabel(r.source))}</span>`
    + `<span class="bfp-time">${x(formatRelativeTime(r.evaluated_at_ms))}</span>`
    + `<span class="bfp-digest" title="${x(r.digest)}">${x(truncate(r.digest, 14))}</span>`
    + `</div>`
    + `<div class="bfp-family">综合研判：<strong>${x(r.suspected_family)}</strong>（置信度 ${r.confidence_pct}%）</div>`
    + driftBar
    + `<div class="bfp-row">`
    + `<span class="fp-tg ${r.count_passed ? 'ok' : 'err'}">字符计数: ${r.count_passed ? '通过' : '翻车'}</span>`
    + `<span class="fp-tg ${r.constraint_passed ? 'ok' : 'err'}">禁字3句约束: ${r.constraint_passed ? '通过' : '破功'}</span>`
    + `<span class="fp-tg muted">截止日期: ${x(r.cutoff_observed || '未透露')}</span>`
    + `<span class="fp-tg muted">代码笔迹: ${x(codeStyle)}</span>`
    + `</div>`
    + (findings ? `<ul class="bfp-findings">${findings}</ul>` : '')
    + `</div>`
  );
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
    const latestHtml = reportCard(latest);
    const historyHtml = history.length
      ? `<details class="bfp-history"><summary>历史研判归档（${history.length} 条）</summary>`
        + history.map(reportCard).join('')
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
      showToast(`读取云电脑来访记录失败：${formatIpcError(err)}`);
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
      $<HTMLInputElement>('bfpTargetInput')?.value.trim() || peers[0]?.display_name || '远端云电脑 AI';
    if (!isTauriRuntime()) {
      showToast('需在桌面客户端运行才能生成盲测考卷');
      return;
    }
    try {
      const prompt = await ipc.getBridgeQuizPrompt(target);
      if (!(await ipc.copyTextClipboard(prompt)) && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(prompt);
      }
      showToast(`已复制「${target}」盲测题！直接发给对方即可（支持自动交卷，或把回复粘回来点研判）`);
    } catch (err) {
      showToast(`复制盲测考卷失败：${formatIpcError(err)}`);
    }
  };

  const evaluate = async (): Promise<void> => {
    const peerName =
      $<HTMLInputElement>('bfpTargetInput')?.value.trim() || peers[0]?.display_name || '远端云电脑 AI';
    const raw = $<HTMLTextAreaElement>('bfpAnswerInput')?.value.trim() ?? '';
    if (!raw) {
      showToast('请先把对方的回复粘贴进来，再点「立即研判」');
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
      showToast(`研判完成：${report.capability_tier}（${report.score}分）· ${report.suspected_family}`);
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
      void refresh().then(() => showToast('云电脑来访记录已刷新'));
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
  };

  return { refresh, bind };
}
