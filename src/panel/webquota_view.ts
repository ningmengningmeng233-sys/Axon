import { formatCompactTokens, formatRelativeTime } from '../shared/format.ts';
import { renderIcon, type IconName } from '../shared/icons.ts';
import {
  classifyActionableError,
  createEmptyWebQuotaStatus,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type WebQuotaAntigravityTarget,
  type WebQuotaConnectResult,
  type WebQuotaKeyKind,
  type WebQuotaRevertPlan,
  type WebQuotaStatus,
  type WebQuotaTestPromptResult,
} from '../shared/ipc.ts';
import { attachHoldToConfirm, flashCopySuccess } from '../shared/ui_moments.ts';

export type WebQuotaUiState = 'loading' | 'empty' | 'error' | 'normal';

export interface WebQuotaViewOptions {
  showToast?: (message: string) => void;
  onStatusChange?: (status: WebQuotaStatus) => void;
  onOpenNetDiag?: () => void;
  onOpenGeminiWizard?: () => void;
}

export interface WebQuotaHomeCardOptions {
  onOpenManage: () => void;
  onEnableAndOpen: () => void;
  showToast?: (message: string) => void;
}

export interface WebQuotaController {
  refresh(): Promise<void>;
  dispose(): void;
}

export type WebQuotaBannerActionKind =
  | 'enable'
  | 'retry_refresh'
  | 'open_gemini'
  | 'open_extension_dir'
  | 'open_net_diag';

export interface WebQuotaBannerError {
  kind: 'no_proxy' | 'not_logged_in' | 'download_failed' | 'backoff' | 'general';
  title: string;
  detail: string | null;
  rawDetail: string | null;
  primaryAction: { kind: WebQuotaBannerActionKind; label: string };
  secondaryAction?: { kind: WebQuotaBannerActionKind; label: string };
}

function mk<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className?: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}

function createIconBadge(name: IconName, size = 14, className = 'wq-ico'): HTMLElement {
  const box = mk('span', className);
  box.appendChild(renderIcon(name, { size }));
  return box;
}

export function getVisibleRemoteUrl(
  status: Pick<WebQuotaStatus, 'remote_enabled' | 'remote_url'> | null | undefined,
): string | null {
  if (!status || !status.remote_enabled) return null;
  const raw = typeof status.remote_url === 'string' ? status.remote_url.trim() : '';
  return raw ? raw : null;
}

export function resolveWebQuotaUiState(
  status: WebQuotaStatus | null,
  loading: boolean,
  fetchError: string | null,
): WebQuotaUiState {
  if (loading && !status && !fetchError) return 'loading';
  if (fetchError) return 'error';
  if (!status) return 'empty';
  if (
    status.stage === 'error' ||
    status.stage === 'backoff' ||
    status.gateway.state === 'backoff' ||
    Boolean(status.last_error)
  ) {
    return 'error';
  }
  if (!status.enabled && (status.stage === 'not_installed' || status.stage === 'stopped' || status.accounts.length === 0)) {
    return 'empty';
  }
  return 'normal';
}

export function buildWebQuotaClientSnippet(
  client: 'cherry' | 'chatbox' | 'openai',
  localBaseUrl: string,
  model: string,
): string {
  const baseUrl = (localBaseUrl || 'http://127.0.0.1:18084/v1').replace(/\/+$/, '');
  const chosenModel = model || 'gemini-2.5-pro';
  if (client === 'cherry') {
    return JSON.stringify(
      {
        provider: 'OpenAI',
        apiHost: baseUrl,
        apiKey: '<请点上方「复制本地密钥」粘贴到这里>',
        models: [chosenModel],
      },
      null,
      2,
    );
  }
  if (client === 'chatbox') {
    return JSON.stringify(
      {
        apiMode: 'openai',
        apiHost: baseUrl.replace(/\/v1$/, ''),
        apiPath: '/v1/chat/completions',
        apiKey: '<请点上方「复制本地密钥」粘贴到这里>',
        model: chosenModel,
      },
      null,
      2,
    );
  }
  return JSON.stringify(
    {
      base_url: baseUrl,
      api_key: '<请点上方「复制本地密钥」粘贴到这里>',
      model: chosenModel,
    },
    null,
    2,
  );
}

export function classifyWebQuotaBannerError(
  status: WebQuotaStatus | null,
  fetchError: string | null,
): WebQuotaBannerError | null {
  const raw = (fetchError || status?.last_error || (status?.gateway.state === 'backoff' ? status.gateway.last_error : '') || '').trim();

  if (status && !status.proxy_ok) {
    return {
      kind: 'no_proxy',
      title: '需要能访问 gemini.google.com 的网络环境',
      detail: '未检测到可用网络代理，网页额度引擎无法连上 Google 服务。请先开启代理后重试。',
      rawDetail: raw || null,
      primaryAction: { kind: 'open_net_diag', label: '网络自诊' },
      secondaryAction: { kind: 'enable', label: '重新检测' },
    };
  }

  if (status?.stage === 'backoff' || status?.gateway.state === 'backoff') {
    const retrySecs = status.gateway.state === 'backoff' ? status.gateway.retry_in_secs : 10;
    const parts = raw ? extractErrorParts(raw) : { message: '', detail: null };
    return {
      kind: 'backoff',
      title: `引擎暂时冷却中（约 ${retrySecs} 秒后自动重连）`,
      detail: parts.message || '网关进程连续异常退出，正在按退避间隔保护性冷却。',
      rawDetail: parts.detail || raw || null,
      primaryAction: { kind: 'enable', label: '立即重试' },
      secondaryAction: { kind: 'open_net_diag', label: '网络自诊' },
    };
  }

  if (raw && /1psid|登录|cookie|session|unauthorized|未登录|没有谷歌登录/i.test(raw)) {
    return {
      kind: 'not_logged_in',
      title: '请在浏览器登录 gemini.google.com',
      detail: '尚未收到浏览器的 Google 登录状态，请在扩展里打开同步并确认网页端已登录。',
      rawDetail: extractErrorParts(raw).detail,
      primaryAction: { kind: 'open_gemini', label: '去登录 Gemini' },
      secondaryAction: { kind: 'open_extension_dir', label: '打开扩展目录' },
    };
  }

  if (raw && /下载|sha-256|sha256|release|download|github|checksum/i.test(raw)) {
    const hint = classifyActionableError(raw, 'tunnel');
    return {
      kind: 'download_failed',
      title: '网页额度引擎下载或校验失败',
      detail: hint.title || '请检查网络或代理后重新下载引擎。',
      rawDetail: hint.detail || raw,
      primaryAction: { kind: 'enable', label: '重新下载' },
      secondaryAction: { kind: 'open_net_diag', label: '网络自诊' },
    };
  }

  if (raw && /proxy|local_proxy_unreachable|代理/i.test(raw)) {
    return {
      kind: 'no_proxy',
      title: '需要能访问 gemini.google.com 的网络环境',
      detail: '本地代理端口不可达或 Google 请求超时，请先检查代理软件状态。',
      rawDetail: extractErrorParts(raw).detail || raw,
      primaryAction: { kind: 'open_net_diag', label: '网络自诊' },
      secondaryAction: { kind: 'enable', label: '重试' },
    };
  }

  if (raw) {
    const parts = extractErrorParts(raw);
    return {
      kind: 'general',
      title: parts.message || '网页额度服务遇到异常',
      detail: parts.detail,
      rawDetail: parts.detail,
      primaryAction: { kind: fetchError ? 'retry_refresh' : 'enable', label: '重试' },
      secondaryAction: { kind: 'open_net_diag', label: '网络自诊' },
    };
  }

  if (
    status &&
    status.enabled &&
    ((status.stage === 'running' && status.accounts.length === 0) ||
      (status.stage === 'reusing_external' && status.accounts.length === 0 && status.models.length === 0))
  ) {
    return {
      kind: 'not_logged_in',
      title: '请在浏览器登录 gemini.google.com',
      detail: '引擎已启动，但还没有同步到已登录的 Google 账号。请完成向导第 2 步。',
      rawDetail: null,
      primaryAction: { kind: 'open_gemini', label: '去登录 Gemini' },
      secondaryAction: { kind: 'open_extension_dir', label: '打开扩展目录' },
    };
  }

  return null;
}

function getStageBadgeInfo(status: WebQuotaStatus | null): { text: string; tone: 'ok' | 'warn' | 'err' | 'idle' } {
  if (!status || (!status.enabled && status.stage === 'not_installed')) {
    return { text: '未开启', tone: 'idle' };
  }
  switch (status.stage) {
    case 'running':
      return { text: '运行中', tone: 'ok' };
    case 'reusing_external':
      return { text: '复用本机中继', tone: 'ok' };
    case 'downloading':
      return { text: '下载引擎中', tone: 'warn' };
    case 'starting':
      return { text: '启动中', tone: 'warn' };
    case 'backoff':
      return { text: '冷却退避中', tone: 'warn' };
    case 'error':
      return { text: '异常', tone: 'err' };
    default:
      return status.enabled ? { text: '已开启', tone: 'ok' } : { text: '未开启', tone: 'idle' };
  }
}

function mkCopyButton(cls: string, label: string): HTMLButtonElement {
  const btn = mk('button', `${cls} lg-copy-btn`);
  btn.type = 'button';
  const ico = mk('span', 'lg-copy-ico');
  ico.setAttribute('aria-hidden', 'true');
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 16 16');
  svg.setAttribute('width', '14');
  svg.setAttribute('height', '14');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.5');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');
  const rect = document.createElementNS(ns, 'rect');
  rect.setAttribute('x', '5');
  rect.setAttribute('y', '5');
  rect.setAttribute('width', '9');
  rect.setAttribute('height', '9');
  rect.setAttribute('rx', '2');
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', 'M10 3Q10 2 8 2H4Q2 2 2 4V8Q2 10 3 10');
  svg.append(rect, path);
  ico.appendChild(svg);
  btn.append(ico, mk('span', undefined, label));
  return btn;
}

function announcePolite(msg: string, showToast?: (message: string) => void): void {
  if (typeof document !== 'undefined') {
    const live = document.getElementById('sr-live-polite');
    if (live) live.textContent = msg;
  }
  showToast?.(msg);
}

export function renderWebQuotaHomeCard(
  card: HTMLElement | null,
  status: WebQuotaStatus | null,
  options: WebQuotaHomeCardOptions,
): void {
  if (!card) return;
  card.replaceChildren();

  const effective = status ?? createEmptyWebQuotaStatus();
  const badgeInfo = getStageBadgeInfo(status);
  const activeAccounts = effective.accounts.filter((acc) => acc.health !== 'disabled').length;
  const isOnline = effective.stage === 'running' || effective.stage === 'reusing_external';
  const isCollapsed = !effective.enabled && !isOnline && !effective.last_error;
  card.classList.toggle('is-collapsed', isCollapsed);

  const head = mk('div', 'module-head');
  const titleLeft = mk('div', 'module-title-left');
  titleLeft.append(
    createIconBadge('gemini', 14, 'wq-brand-ico'),
    mk('span', 'micro-label', '网页额度'),
    mk('span', `wq-status-pill is-${badgeInfo.tone}`, badgeInfo.text),
  );
  if (isCollapsed) {
    titleLeft.append(mk('span', 'module-meta', '不计入上方用量'));
  }

  const headActions = mk('div', 'module-head-actions');
  if (isCollapsed) {
    const enableBtn = mk('button', 'mini-link', '开启 ›');
    enableBtn.type = 'button';
    enableBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      options.onEnableAndOpen();
    });
    headActions.appendChild(enableBtn);
    head.append(titleLeft, headActions);
    card.append(head);
    card.onclick = () => options.onOpenManage();
    return;
  }

  const manageBtn = mk('button', 'mini-link', '管理 ›');
  manageBtn.type = 'button';
  manageBtn.addEventListener('click', (ev) => {
    ev.stopPropagation();
    options.onOpenManage();
  });
  headActions.appendChild(manageBtn);
  head.append(titleLeft, headActions);

  const body = mk('div', 'wq-home-body');
  const statsRow = mk('div', 'wq-home-stats');

  const mkMetric = (label: string, value: string) => {
    const cell = mk('div', 'wq-home-metric');
    cell.append(mk('span', 'wq-home-metric-val', value), mk('span', 'wq-home-metric-lbl', label));
    return cell;
  };
  const accountsMetricValue =
    effective.stage === 'reusing_external' && activeAccounts === 0 ? '本机中继' : `${activeAccounts} 个`;
  statsRow.append(
    mkMetric('已连账号', accountsMetricValue),
    mkMetric('今日用量', formatCompactTokens(effective.today_tokens)),
    mkMetric('可用模型', `${effective.models.length} 个`),
  );

  const actionRow = mk('div', 'wq-home-actions');
  if (isOnline && effective.local_base_url) {
    const copyUrlBtn = mkCopyButton('ctrl-btn wq-btn-primary', '复制接入地址');
    copyUrlBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      if (!isTauriRuntime()) {
        announcePolite('预览模式下暂不支持剪贴板写入', options.showToast);
        return;
      }
      void ipc
        .copyTextClipboard(effective.local_base_url)
        .then((ok) => {
          if (ok) {
            flashCopySuccess(copyUrlBtn);
            announcePolite('已复制本地接入地址，进入管理页可一键复制密钥或接入软件', options.showToast);
          } else {
            copyUrlBtn.classList.remove('is-copy-ok');
            announcePolite('复制失败，请检查系统剪贴板权限', options.showToast);
          }
        })
        .catch((err: unknown) => {
          copyUrlBtn.classList.remove('is-copy-ok');
          announcePolite(formatIpcError(err), options.showToast);
        });
    });

    const copyKeyBtn = mkCopyButton('ctrl-btn', '复制密钥');
    copyKeyBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      if (!isTauriRuntime()) {
        announcePolite('预览模式下暂不支持复制密钥', options.showToast);
        return;
      }
      void ipc
        .webquotaCopyKey('local')
        .then((ok) => {
          if (ok) {
            flashCopySuccess(copyKeyBtn);
            announcePolite('本地接入密钥已复制到剪贴板', options.showToast);
          } else {
            copyKeyBtn.classList.remove('is-copy-ok');
            announcePolite('密钥暂不可用，请先启用网页额度', options.showToast);
          }
        })
        .catch((err: unknown) => {
          copyKeyBtn.classList.remove('is-copy-ok');
          announcePolite(formatIpcError(err), options.showToast);
        });
    });

    actionRow.append(copyUrlBtn, copyKeyBtn);
  } else {
    const openBtn = mk('button', 'ctrl-btn wq-btn-primary', effective.enabled ? '查看接入向导' : '开启网页额度');
    openBtn.type = 'button';
    openBtn.addEventListener('click', (ev) => {
      ev.stopPropagation();
      if (effective.enabled) options.onOpenManage();
      else options.onEnableAndOpen();
    });
    actionRow.appendChild(openBtn);
  }

  body.append(statsRow, actionRow);

  if (!effective.proxy_ok) {
    const warnStrip = mk('div', 'wq-home-warn');
    warnStrip.append(
      createIconBadge('warning', 13, 'wq-inline-ico'),
      mk('span', undefined, '需要能访问 gemini.google.com 的网络环境'),
    );
    body.appendChild(warnStrip);
  } else if (effective.last_error) {
    const warnStrip = mk('div', 'wq-home-warn');
    warnStrip.append(
      createIconBadge('warning', 13, 'wq-inline-ico'),
      mk('span', undefined, extractErrorParts(effective.last_error).message),
    );
    body.appendChild(warnStrip);
  }

  card.append(head, body);
  card.onclick = () => options.onOpenManage();
}

export function createWebQuotaView(
  host: HTMLElement,
  options: WebQuotaViewOptions = {},
): WebQuotaController {
  let disposed = false;
  let loading = false;
  let busyAction = '';
  let fetchError: string | null = null;
  let status: WebQuotaStatus | null = null;
  let testResult: WebQuotaTestPromptResult | null = null;
  let testError: string | null = null;
  let connectResult: WebQuotaConnectResult | null = null;
  let connectTargetLabel = '';
  let revertPreview: { target: WebQuotaAntigravityTarget; label: string; plan: WebQuotaRevertPlan } | null = null;
  let selectedConflictIds: Set<string> = new Set();
  let legacyRestoreArmed = false;
  let holdCleanups: Array<() => void> = [];
  let copyReqSeq = 0;

  const toast = (msg: string) => {
    announcePolite(msg, options.showToast);
  };

  const cleanupHoldHandlers = () => {
    for (const fn of holdCleanups) {
      try {
        fn();
      } catch {
        // Ignore cleanup failure on detached buttons
      }
    }
    holdCleanups = [];
  };

  const setStatus = (next: WebQuotaStatus) => {
    status = next;
    fetchError = null;
    options.onStatusChange?.(next);
  };

  const copyPlainText = async (text: string, btn: HTMLElement, successMsg: string) => {
    const seq = ++copyReqSeq;
    if (!isTauriRuntime()) {
      toast('预览模式暂不支持剪贴板写入');
      return;
    }
    try {
      const ok = await ipc.copyTextClipboard(text);
      if (seq !== copyReqSeq || disposed) return;
      if (ok) {
        flashCopySuccess(btn);
        toast(successMsg);
      } else {
        btn.classList.remove('is-copy-ok');
        toast('复制失败，请检查系统剪贴板权限');
      }
    } catch (err) {
      if (seq !== copyReqSeq || disposed) return;
      btn.classList.remove('is-copy-ok');
      toast(formatIpcError(err));
    }
  };

  const copySecretKey = async (kind: WebQuotaKeyKind, btn: HTMLElement) => {
    const seq = ++copyReqSeq;
    if (!isTauriRuntime()) {
      toast('预览模式暂不支持复制密钥');
      return;
    }
    try {
      const ok = await ipc.webquotaCopyKey(kind);
      if (seq !== copyReqSeq || disposed) return;
      if (ok) {
        flashCopySuccess(btn);
        toast(kind === 'local' ? '本地密钥已复制到剪贴板' : '远程专用密钥已复制到剪贴板');
      } else {
        btn.classList.remove('is-copy-ok');
        toast('密钥暂不可用，请先启用网页额度');
      }
    } catch (err) {
      if (seq !== copyReqSeq || disposed) return;
      btn.classList.remove('is-copy-ok');
      toast(formatIpcError(err));
    }
  };

  const runBusy = async (key: string, fn: () => Promise<void>) => {
    if (busyAction || disposed) return;
    busyAction = key;
    render();
    try {
      await fn();
    } catch (err) {
      toast(formatIpcError(err));
    } finally {
      busyAction = '';
      if (!disposed) render();
    }
  };

  const triggerBannerAction = (kind: WebQuotaBannerActionKind) => {
    if (kind === 'enable') {
      void runBusy('enable', async () => {
        const next = await ipc.webquotaEnable(true);
        setStatus(next);
        toast(next.stage === 'reusing_external' ? '已复用本机中继服务' : '网页额度引擎已启动');
      });
      return;
    }
    if (kind === 'retry_refresh') {
      void refresh();
      return;
    }
    if (kind === 'open_gemini') {
      if (!isTauriRuntime()) {
        toast('请在浏览器打开 gemini.google.com 登录 Google 账号');
        return;
      }
      void ipc.openExternalUrl('https://gemini.google.com').catch((err: unknown) => toast(formatIpcError(err)));
      return;
    }
    if (kind === 'open_extension_dir') {
      if (!isTauriRuntime()) {
        toast('扩展目录仅在桌面端打开');
        return;
      }
      void ipc.openGeminiExtensionFolder().catch((err: unknown) => toast(formatIpcError(err)));
      return;
    }
    if (kind === 'open_net_diag') {
      options.onOpenNetDiag?.();
    }
  };

  const renderErrorBanner = (banner: WebQuotaBannerError): HTMLElement => {
    const box = mk('section', `wq-error-banner is-${banner.kind}`);
    box.setAttribute('role', 'alert');

    const head = mk('div', 'wq-error-head');
    head.append(
      createIconBadge('warning', 15, 'wq-inline-ico'),
      mk('span', 'wq-error-title', banner.title),
    );
    box.appendChild(head);

    if (banner.detail) {
      box.appendChild(mk('p', 'wq-error-desc', banner.detail));
    }

    if (banner.rawDetail && banner.rawDetail !== banner.detail) {
      const det = mk('details', 'tech-details');
      det.append(mk('summary', undefined, '技术详情'), mk('pre', undefined, banner.rawDetail));
      box.appendChild(det);
    }

    const actions = mk('div', 'wq-btn-row');
    const pri = mk('button', 'ctrl-btn wq-btn-primary', banner.primaryAction.label);
    pri.type = 'button';
    pri.disabled = Boolean(busyAction);
    pri.addEventListener('click', () => triggerBannerAction(banner.primaryAction.kind));
    actions.appendChild(pri);

    if (banner.secondaryAction) {
      const sec = mk('button', 'ctrl-btn', banner.secondaryAction.label);
      sec.type = 'button';
      sec.disabled = Boolean(busyAction);
      sec.addEventListener('click', () => {
        if (banner.secondaryAction) triggerBannerAction(banner.secondaryAction.kind);
      });
      actions.appendChild(sec);
    }

    box.appendChild(actions);
    return box;
  };

  const renderWizardSection = (cur: WebQuotaStatus, expandedByDefault: boolean): HTMLElement => {
    const card = mk('section', 'subview-card wq-card');
    const head = mk('div', 'wq-card-head');
    const step1Done = cur.stage === 'running' || cur.stage === 'reusing_external';
    const step2Done =
      (cur.stage === 'reusing_external' && cur.models.length > 0) ||
      cur.extension_last_sync_ms != null ||
      cur.accounts.length > 0;
    const step3Done = Boolean(testResult?.ok);
    const doneCount = Number(step1Done) + Number(step2Done) + Number(step3Done);

    const titleWrap = mk('div', 'wq-title-group');
    titleWrap.append(
      createIconBadge('bolt', 14, 'wq-inline-ico'),
      mk('span', 'wq-card-title', '3 步快速接通向导'),
    );
    head.append(titleWrap, mk('span', 'wq-step-progress', `${doneCount}/3 完成`));
    card.appendChild(head);

    if (!cur.proxy_ok) {
      const proxyWarn = mk('div', 'wq-proxy-warning');
      proxyWarn.append(
        createIconBadge('warning', 14, 'wq-inline-ico'),
        mk('span', undefined, '需要能访问 gemini.google.com 的网络环境'),
      );
      if (options.onOpenNetDiag) {
        const diagBtn = mk('button', 'mini-link', '网络自诊 ›');
        diagBtn.type = 'button';
        diagBtn.addEventListener('click', () => options.onOpenNetDiag?.());
        proxyWarn.appendChild(diagBtn);
      }
      card.appendChild(proxyWarn);
    }

    const bodyWrap = mk('div', 'wq-wizard-steps');
    if (!expandedByDefault && doneCount === 3) {
      const details = mk('details', 'wq-guide-details');
      details.appendChild(mk('summary', undefined, '全部 3 步已就绪（点此展开复测或重装向导）'));
      details.appendChild(bodyWrap);
      card.appendChild(details);
    } else {
      card.appendChild(bodyWrap);
    }

    const mkStepRow = (
      stepNum: number,
      done: boolean,
      title: string,
      desc: string,
      actionsEl: HTMLElement,
      extraEl?: HTMLElement,
    ) => {
      const row = mk('div', `wq-step-item${done ? ' is-done' : ''}`);
      const badge = mk('span', 'wq-step-num');
      if (done) badge.appendChild(renderIcon('check', { size: 12 }));
      else badge.textContent = String(stepNum);

      const content = mk('div', 'wq-step-content');
      content.append(mk('div', 'wq-step-title', title), mk('div', 'wq-step-desc', desc));
      if (extraEl) content.appendChild(extraEl);
      content.appendChild(actionsEl);
      row.append(badge, content);
      return row;
    };

    // 第 1 步：下载并启动引擎
    const s1Actions = mk('div', 'wq-btn-row');
    const isWorking1 = busyAction === 'enable' || cur.stage === 'downloading' || cur.stage === 'starting';
    const step1BtnLabel =
      cur.stage === 'downloading'
        ? '正在下载并校验引擎…'
        : cur.stage === 'starting'
          ? '正在启动引擎…'
          : step1Done
            ? '重新检查引擎'
            : cur.stage === 'error' || cur.stage === 'backoff'
              ? '重试下载 / 启动'
              : '下载并开启引擎';
    const s1Btn = mk('button', step1Done ? 'ctrl-btn' : 'ctrl-btn wq-btn-primary', step1BtnLabel);
    s1Btn.type = 'button';
    s1Btn.disabled = Boolean(busyAction) || cur.stage === 'downloading' || cur.stage === 'starting';
    s1Btn.addEventListener('click', () => {
      if (!isTauriRuntime()) {
        toast('请在桌面客户端内开启网页额度引擎');
        return;
      }
      void runBusy('enable', async () => {
        const next = await ipc.webquotaEnable(true);
        setStatus(next);
        toast(next.stage === 'reusing_external' ? '检测到本机已有服务，已自动复用' : '引擎已就绪');
      });
    });
    s1Actions.appendChild(s1Btn);

    let s1Extra: HTMLElement | undefined;
    if (isWorking1) {
      const prog = mk('div', 'wq-progress-wrap');
      const bar = mk('div', 'wq-progress-bar');
      prog.append(bar);
      s1Extra = prog;
    }

    const step1Desc = step1Done
      ? cur.stage === 'reusing_external'
        ? `已自动复用本机运行中的上游中继（8084），并通过智枢本地端口 ${cur.relay_port || 18084} 统一代理接入，不重复启动进程。`
        : '本地网关与中继服务已就绪，严格仅监听本机 127.0.0.1。'
      : '首次使用自动下载官方网关（SHA-256 校验），不额外占桌面安装包体积。';
    bodyWrap.appendChild(mkStepRow(1, step1Done, '第 1 步：下载并启动引擎', step1Desc, s1Actions, s1Extra));

    // 第 2 步：安装或更新扩展并在浏览器登录
    const s2Actions = mk('div', 'wq-btn-row');
    const extDirBtn = mk('button', step2Done || !step1Done ? 'ctrl-btn' : 'ctrl-btn wq-btn-primary', '打开扩展目录');
    extDirBtn.type = 'button';
    extDirBtn.disabled = Boolean(busyAction);
    extDirBtn.addEventListener('click', () => {
      if (!isTauriRuntime()) {
        toast('请在桌面端打开伴侣扩展目录');
        return;
      }
      void ipc.openGeminiExtensionFolder().catch((err: unknown) => toast(formatIpcError(err)));
    });
    s2Actions.appendChild(extDirBtn);

    const openGemBtn = mk('button', 'ctrl-btn', '去登录 Gemini');
    openGemBtn.type = 'button';
    openGemBtn.addEventListener('click', () => {
      if (!isTauriRuntime()) {
        toast('请在浏览器打开 gemini.google.com 登录');
        return;
      }
      void ipc.openExternalUrl('https://gemini.google.com').catch((err: unknown) => toast(formatIpcError(err)));
    });
    s2Actions.appendChild(openGemBtn);

    if (options.onOpenGeminiWizard) {
      const guideBtn = mk('button', 'mini-link', '扩展安装说明 ›');
      guideBtn.type = 'button';
      guideBtn.addEventListener('click', () => options.onOpenGeminiWizard?.());
      s2Actions.appendChild(guideBtn);
    }

    const syncHint =
      cur.stage === 'reusing_external' && cur.accounts.length === 0
        ? '已复用本机中继服务（8084），登录态由本机原有中继管理，无需重复同步。'
        : cur.extension_last_sync_ms
          ? `最近同步：${formatRelativeTime(cur.extension_last_sync_ms)}（已连 ${cur.accounts.length} 个账号）`
          : '装好扩展后，打开 gemini.google.com 登录并开启扩展内的「网页额度同步」。';
    bodyWrap.appendChild(mkStepRow(2, step2Done, '第 2 步：安装扩展并登录 Gemini', syncHint, s2Actions));

    // 第 3 步：发一句话测通
    const s3Actions = mk('div', 'wq-btn-row');
    const testBtn = mk(
      'button',
      step1Done && step2Done && !step3Done ? 'ctrl-btn wq-btn-primary' : 'ctrl-btn',
      busyAction === 'test' ? '正在发送测试…' : '发一句话测通',
    );
    testBtn.type = 'button';
    testBtn.disabled = Boolean(busyAction) || !step1Done;
    testBtn.addEventListener('click', () => {
      if (!isTauriRuntime()) {
        toast('请在桌面端执行对话测通');
        return;
      }
      void runBusy('test', async () => {
        testError = null;
        try {
          const res = await ipc.webquotaTestPrompt();
          testResult = res;
          toast(res.ok ? `测通成功（${res.latency_ms}ms）` : '已收到回复，但内容未通过校验');
          await refresh(true);
        } catch (err) {
          testResult = null;
          testError = formatIpcError(err);
          toast(testError);
        }
      });
    });
    s3Actions.appendChild(testBtn);

    let s3Extra: HTMLElement | undefined;
    if (testResult) {
      const box = mk('div', `wq-test-result ${testResult.ok ? 'is-ok' : 'is-warn'}`);
      box.append(
        mk('span', 'wq-test-meta', `${testResult.model} · ${testResult.latency_ms}ms`),
        mk('span', 'wq-test-reply', `回复：${testResult.reply_preview || '（空）'}`),
      );
      s3Extra = box;
    } else if (testError) {
      const box = mk('div', 'wq-test-result is-warn');
      box.textContent = testError;
      s3Extra = box;
    }

    bodyWrap.appendChild(
      mkStepRow(
        3,
        step3Done,
        '第 3 步：发一句话测通',
        '发送测试指令验证链路与登录态，确认可正常拿到 Gemini 回复。',
        s3Actions,
        s3Extra,
      ),
    );

    return card;
  };

  const renderOverviewCard = (cur: WebQuotaStatus): HTMLElement => {
    const card = mk('section', 'subview-card wq-card wq-hero-card');
    const badgeInfo = getStageBadgeInfo(cur);
    const isOnline = cur.stage === 'running' || cur.stage === 'reusing_external';

    const head = mk('div', 'wq-card-head');
    const left = mk('div', 'wq-title-group');
    left.append(
      createIconBadge('gemini', 16, 'wq-brand-ico'),
      mk('span', 'wq-card-title', '网页额度服务'),
      mk('span', `wq-status-pill is-${badgeInfo.tone}`, badgeInfo.text),
    );
    const right = mk('div', 'wq-btn-row');
    const toggleBtn = mk('button', 'ctrl-btn', cur.enabled ? '停用' : '开启');
    toggleBtn.type = 'button';
    toggleBtn.disabled = Boolean(busyAction);
    toggleBtn.addEventListener('click', () => {
      if (!isTauriRuntime()) return;
      void runBusy('toggle-enable', async () => {
        const next = await ipc.webquotaEnable(!cur.enabled);
        setStatus(next);
        toast(next.enabled ? '网页额度已开启' : '网页额度已停用');
      });
    });
    const refreshBtn = mk('button', 'micro-btn', '刷新');
    refreshBtn.type = 'button';
    refreshBtn.disabled = Boolean(busyAction);
    refreshBtn.addEventListener('click', () => void refresh());
    const dashBtn = mk('button', 'mini-link', '仪表板体检 ›');
    dashBtn.type = 'button';
    dashBtn.addEventListener('click', () => {
      if (isTauriRuntime()) void ipc.openDashboardWindow('overview');
    });
    right.append(toggleBtn, refreshBtn, dashBtn);
    head.append(left, right);

    const kpiGrid = mk('div', 'wq-kpi-grid');
    const activeAccounts = cur.accounts.filter((a) => a.health !== 'disabled').length;
    const mkKpi = (lbl: string, val: string) => {
      const box = mk('div', 'wq-kpi-box');
      box.append(mk('div', 'wq-kpi-val', val), mk('div', 'wq-kpi-lbl', lbl));
      return box;
    };
    kpiGrid.append(
      mkKpi(
        '已连账号',
        cur.stage === 'reusing_external' && cur.accounts.length === 0
          ? '本机托管'
          : `${activeAccounts} / ${cur.accounts.length}`,
      ),
      mkKpi('今日用量', formatCompactTokens(cur.today_tokens)),
      mkKpi('可用模型', `${cur.models.length}`),
      mkKpi('本机端口', cur.relay_port ? String(cur.relay_port) : '—'),
    );

    const addrBar = mk('div', 'wq-endpoint-box');
    const addrText = mk('code', 'wq-code-inline', cur.local_base_url || '尚未启动本机监听地址');
    const addrActions = mk('div', 'wq-btn-row');

    const copyAddrBtn = mkCopyButton('ctrl-btn wq-btn-primary', '复制接入地址');
    copyAddrBtn.disabled = !cur.local_base_url;
    copyAddrBtn.addEventListener('click', () => {
      if (cur.local_base_url) void copyPlainText(cur.local_base_url, copyAddrBtn, '已复制本机接入地址');
    });

    const copyLocalKeyBtn = mkCopyButton('ctrl-btn', '复制本地密钥');
    copyLocalKeyBtn.disabled = !isOnline && !cur.enabled;
    copyLocalKeyBtn.addEventListener('click', () => void copySecretKey('local', copyLocalKeyBtn));

    const rotateLocalBtn = mk('button', 'ctrl-btn wq-btn-danger', '重置本地密钥');
    rotateLocalBtn.type = 'button';
    rotateLocalBtn.disabled = !cur.enabled || Boolean(busyAction);
    holdCleanups.push(
      attachHoldToConfirm(rotateLocalBtn, {
        durationMs: 700,
        holdLabel: '长按作废并重生成',
        onConfirm: () => {
          if (!isTauriRuntime()) return;
          void runBusy('rotate-local', async () => {
            const next = await ipc.webquotaRotateKey('local');
            setStatus(next);
            toast('本地密钥已重置，请重新复制或一键更新客户端配置');
          });
        },
      }),
    );

    addrActions.append(copyAddrBtn, copyLocalKeyBtn, rotateLocalBtn);
    addrBar.append(addrText, addrActions);

    card.append(head, kpiGrid, addrBar);
    return card;
  };

  const renderAccountsAndModels = (cur: WebQuotaStatus): HTMLElement => {
    const card = mk('section', 'subview-card wq-card');
    const head = mk('div', 'wq-card-head');
    const titleWrap = mk('div', 'wq-title-group');
    titleWrap.append(createIconBadge('apps', 14, 'wq-inline-ico'), mk('span', 'wq-card-title', '账号与可用模型'));
    const accSummary = cur.stage === 'reusing_external' && cur.accounts.length === 0
      ? `本机托管 · ${cur.models.length} 模型`
      : `${cur.accounts.length} 账号 · ${cur.models.length} 模型`;
    head.append(titleWrap, mk('span', 'wq-muted-meta', accSummary));
    card.appendChild(head);

    const accList = mk('div', 'wq-account-list');
    if (cur.accounts.length === 0) {
      accList.appendChild(
        mk(
          'div',
          'empty-quiet',
          cur.stage === 'reusing_external'
            ? '当前正在复用本机已有中继服务（8084），账号登录态由本机原有中继托管，下方可用模型可直接调用。'
            : '暂无已同步的谷歌账号，请在浏览器扩展开启同步后等待自动推送',
        ),
      );
    } else {
      for (const acc of cur.accounts) {
        const row = mk('div', 'wq-account-row');
        const info = mk('div', 'wq-account-info');
        info.append(
          mk('span', 'wq-account-name', acc.label || `账号 #${acc.authuser}`),
          mk('span', 'wq-account-sub', `浏览器序号 #${acc.authuser}`),
        );
        const isDisabled = acc.health === 'disabled';
        const healthTone = isDisabled ? 'idle' : acc.health === 'ok' || acc.health === 'healthy' ? 'ok' : 'warn';
        const healthText = isDisabled ? '已停用' : acc.health === 'ok' || acc.health === 'healthy' ? '健康' : acc.health || '待检测';

        const right = mk('div', 'wq-account-right');
        right.appendChild(mk('span', `wq-status-pill is-${healthTone}`, healthText));

        const sw = mk('input', 'ios-switch');
        sw.type = 'checkbox';
        sw.checked = !isDisabled;
        sw.disabled = true;
        sw.title = cur.stage === 'reusing_external'
          ? '外部只读连接模式：只读展示，不支持启停'
          : '在浏览器伴侣扩展的账号序号列表中管理启用状态';
        sw.setAttribute('aria-label', `${acc.label || acc.authuser} 状态`);
        right.appendChild(sw);

        row.append(info, right);
        accList.appendChild(row);
      }
    }
    card.appendChild(accList);

    const modelsWrap = mk('div', 'wq-models-wrap');
    modelsWrap.appendChild(mk('div', 'wq-subhead', '可用对话模型（点击复制名称）'));
    if (cur.models.length === 0) {
      modelsWrap.appendChild(mk('div', 'empty-quiet', '引擎就绪后自动拉取可用模型列表'));
    } else {
      const chips = mk('div', 'wq-model-chips');
      for (const model of cur.models) {
        const chip = mk('button', 'wq-model-chip', model);
        chip.type = 'button';
        chip.title = `点击复制模型名 ${model}`;
        chip.addEventListener('click', () => void copyPlainText(model, chip, '已复制所选模型名称'));
        chips.appendChild(chip);
      }
      modelsWrap.appendChild(chips);
    }
    card.appendChild(modelsWrap);
    return card;
  };

  const renderClientIntegration = (cur: WebQuotaStatus): HTMLElement => {
    const card = mk('section', 'subview-card wq-card');
    const head = mk('div', 'wq-card-head');
    const titleWrap = mk('div', 'wq-title-group');
    titleWrap.append(createIconBadge('link', 14, 'wq-inline-ico'), mk('span', 'wq-card-title', '一键接入客户端'));
    head.append(titleWrap, mk('span', 'wq-muted-meta', '改前自动备份'));
    card.appendChild(head);

    const agyGrid = mk('div', 'wq-agy-grid');
    const handleConnect = (target: WebQuotaAntigravityTarget, label: string) => {
      if (!isTauriRuntime()) {
        toast('请在桌面端执行一键接入');
        return;
      }
      void runBusy(`connect-${target}`, async () => {
        const res = await ipc.webquotaConnectAntigravity(target);
        connectResult = res;
        connectTargetLabel = label;
        if (revertPreview?.target === target) {
          revertPreview = null;
          selectedConflictIds = new Set();
          legacyRestoreArmed = false;
        }
        toast(
          res.backup_path
            ? `已接入 ${label}（写入 ${res.models_written.length} 个模型并保存加密回滚快照）`
            : `${label} 已是最新接入状态（无需重复写入）`,
        );
      });
    };
    const handlePreviewRevert = (target: WebQuotaAntigravityTarget, label: string) => {
      if (!isTauriRuntime()) {
        toast('请在桌面端执行移除本次接入');
        return;
      }
      void runBusy(`preview-revert-${target}`, async () => {
        const plan = await ipc.webquotaPreviewRevertAntigravity(target);
        if (!plan.can_revert && !plan.legacy_backup_only) {
          revertPreview = null;
          selectedConflictIds = new Set();
          legacyRestoreArmed = false;
          toast(`${label} 当前无可移除的本次接入条目（已保留 ${plan.to_keep_user_count} 项配置）`);
          return;
        }
        revertPreview = { target, label, plan };
        selectedConflictIds = new Set();
        legacyRestoreArmed = false;
      });
    };

    const mkTargetCard = (target: WebQuotaAntigravityTarget, title: string, desc: string, primary: boolean) => {
      const box = mk('div', 'wq-target-box');
      box.append(mk('div', 'wq-target-title', title), mk('div', 'wq-target-desc', desc));
      const row = mk('div', 'wq-btn-row');
      const connBtn = mk('button', primary ? 'ctrl-btn wq-btn-primary' : 'ctrl-btn', `一键接入 ${title}`);
      connBtn.type = 'button';
      connBtn.disabled = Boolean(busyAction) || !cur.enabled;
      connBtn.addEventListener('click', () => handleConnect(target, title));

      const revBtn = mk('button', 'ctrl-btn', '移除本次接入');
      revBtn.type = 'button';
      revBtn.disabled = Boolean(busyAction);
      revBtn.addEventListener('click', () => handlePreviewRevert(target, title));
      row.append(connBtn, revBtn);
      box.appendChild(row);
      return box;
    };

    agyGrid.append(
      mkTargetCard('lab', 'AGY Lab', '自动写入 1M 上下文与识图标记，保留现有其他模型。', true),
      mkTargetCard('original', 'Antigravity 原版', '写入原版配置文件，随时可安全移除本次接入。', false),
    );
    card.appendChild(agyGrid);

    if (revertPreview) {
      const { target, label, plan } = revertPreview;
      if (plan.legacy_backup_only) {
        const legacyBox = mk('div', 'wq-error-banner is-general');
        legacyBox.setAttribute('role', 'region');
        legacyBox.setAttribute('aria-label', `${label} 旧版备份恢复确认`);
        const legacyHead = mk('div', 'wq-error-head');
        legacyHead.append(
          createIconBadge('warning', 15, 'wq-inline-ico'),
          mk('span', 'wq-error-title', `${label} 仅检测到旧版整份备份`),
        );
        legacyBox.append(
          legacyHead,
          mk(
            'p',
            'wq-error-desc',
            '该配置缺少本次接入清单元数据，无法做安全差量移除。继续「整份恢复旧备份」将直接覆盖接入后新增或修改的全部模型，默认已禁用自动覆盖。',
          ),
        );

        const armLabel = mk('label', 'wq-switch-label');
        const armCheck = mk('input');
        armCheck.type = 'checkbox';
        armCheck.checked = legacyRestoreArmed;
        armCheck.disabled = Boolean(busyAction);
        armCheck.addEventListener('change', () => {
          legacyRestoreArmed = armCheck.checked;
          render();
        });
        armLabel.append(armCheck, mk('span', 'wq-guide-step', '我已知晓会整份覆盖当前模型配置，仍要恢复旧备份'));
        legacyBox.appendChild(armLabel);

        const legacyActions = mk('div', 'wq-btn-row');
        const restoreBtn = mk('button', 'ctrl-btn wq-btn-danger', '整份恢复旧备份');
        restoreBtn.type = 'button';
        restoreBtn.disabled = Boolean(busyAction) || !legacyRestoreArmed;
        restoreBtn.addEventListener('click', () => {
          void runBusy(`legacy-restore-${target}`, async () => {
            const ok = await ipc.webquotaRestoreLegacyBackup(target);
            revertPreview = null;
            legacyRestoreArmed = false;
            if (ok) {
              connectResult = null;
              toast(`已按你的显式确认将 ${label} 整份恢复为旧版备份`);
            } else {
              toast(`未找到 ${label} 的可用旧版备份`);
            }
          });
        });

        const cancelLegacyBtn = mk('button', 'ctrl-btn', '取消');
        cancelLegacyBtn.type = 'button';
        cancelLegacyBtn.disabled = Boolean(busyAction);
        cancelLegacyBtn.addEventListener('click', () => {
          revertPreview = null;
          legacyRestoreArmed = false;
          render();
        });
        legacyActions.append(restoreBtn, cancelLegacyBtn);
        legacyBox.appendChild(legacyActions);
        card.appendChild(legacyBox);
      } else {
        const previewBox = mk('div', 'wq-test-result is-warn');
        previewBox.setAttribute('role', 'region');
        previewBox.setAttribute('aria-label', `${label} 移除本次接入预览`);

        const summaryText = `将移除 ${plan.to_remove.length} 项，保留 ${plan.to_keep_user_count} 项，${plan.conflicts.length} 项需要确认`;
        previewBox.append(
          mk('div', 'wq-step-title', `${label} · 移除本次接入预览`),
          mk('div', 'wq-test-reply', summaryText),
        );

        if (plan.to_remove.length > 0) {
          previewBox.append(mk('div', 'wq-test-meta', `将安全移除：${plan.to_remove.join('、')}`));
        }
        if (plan.unknown_fields_preserved) {
          previewBox.append(mk('div', 'wq-test-meta', '用户新增模型与自定义字段将原样保留。'));
        }

        if (plan.conflicts.length > 0) {
          previewBox.append(
            mk('div', 'wq-guide-step', '以下受管条目在接入后被手工修改过，默认保留不覆盖；如需一并移除或还原，请勾选确认：'),
          );
          for (const conflict of plan.conflicts) {
            const row = mk('label', 'wq-switch-label');
            const cb = mk('input');
            cb.type = 'checkbox';
            cb.checked = selectedConflictIds.has(conflict.id);
            cb.disabled = Boolean(busyAction);
            cb.addEventListener('change', () => {
              if (cb.checked) selectedConflictIds.add(conflict.id);
              else selectedConflictIds.delete(conflict.id);
              render();
            });
            const labelText = conflict.model
              ? `${conflict.id}（${conflict.model}：${conflict.reason}）`
              : `${conflict.id}（${conflict.reason}）`;
            row.append(cb, mk('span', 'wq-guide-step', labelText));
            previewBox.appendChild(row);
          }
        }

        const previewActions = mk('div', 'wq-btn-row');
        const hasPendingChange = plan.to_remove.length > 0 || selectedConflictIds.size > 0;
        const confirmBtn = mk(
          'button',
          selectedConflictIds.size > 0 ? 'ctrl-btn wq-btn-danger' : 'ctrl-btn wq-btn-primary',
          '确认移除本次接入',
        );
        confirmBtn.type = 'button';
        confirmBtn.disabled = Boolean(busyAction) || !hasPendingChange;
        confirmBtn.addEventListener('click', () => {
          void runBusy(`revert-${target}`, async () => {
            const confirmed = Array.from(selectedConflictIds);
            const res = await ipc.webquotaRevertAntigravity(
              target,
              confirmed,
              plan.snapshot_token,
            );
            revertPreview = null;
            selectedConflictIds = new Set();
            if (res.legacy_backup_only) {
              toast(`${label} 仅存在旧版备份，未执行自动覆盖`);
            } else if (res.unchanged || !res.applied) {
              toast(`${label} 配置未发生变更（已保留冲突或无待移除项）`);
            } else {
              connectResult = null;
              const conflictNote =
                res.preserved_conflicts.length > 0
                  ? `，保留 ${res.preserved_conflicts.length} 项已修改冲突`
                  : '';
              toast(
                `已安全移除 ${label} 的 ${res.removed.length} 项接入（保留 ${res.kept_user_count} 项用户配置${conflictNote}）`,
              );
            }
          });
        });

        const cancelBtn = mk('button', 'ctrl-btn', '取消');
        cancelBtn.type = 'button';
        cancelBtn.disabled = Boolean(busyAction);
        cancelBtn.addEventListener('click', () => {
          revertPreview = null;
          selectedConflictIds = new Set();
          render();
        });
        previewActions.append(confirmBtn, cancelBtn);
        previewBox.appendChild(previewActions);
        card.appendChild(previewBox);
      }
    }

    if (connectResult) {
      const note = mk('div', 'wq-connect-ok');
      note.textContent = `最近已写入 ${connectTargetLabel}：${connectResult.models_written.join('、') || '默认模型'}（已自动备份并记录接入清单）`;
      card.appendChild(note);
    }

    const guidesWrap = mk('div', 'wq-guides-list');
    const firstModel = cur.models[0] || 'gemini-2.5-pro';
    const guides: ReadonlyArray<{
      id: 'cherry' | 'chatbox' | 'openai';
      title: string;
      steps: readonly string[];
    }> = [
      {
        id: 'cherry',
        title: 'Cherry Studio 接入教程',
        steps: [
          '1. 打开 Cherry Studio → 设置 → 模型服务 → 选择「OpenAI」兼容提供商。',
          `2. API 地址填：${cur.local_base_url || 'http://127.0.0.1:18084/v1'}`,
          '3. API 密钥点上方「复制本地密钥」后粘贴；模型填入上方任意可用模型名即可。',
        ],
      },
      {
        id: 'chatbox',
        title: 'Chatbox 接入教程',
        steps: [
          '1. 打开 Chatbox → 设置 → 模型提供方 → 选择「OpenAI API 兼容」。',
          `2. API 域名填：${(cur.local_base_url || 'http://127.0.0.1:18084/v1').replace(/\/v1$/, '')}，路径保持 /v1/chat/completions。`,
          '3. 密钥粘贴上方复制的「本地密钥」，即可直接对话。',
        ],
      },
      {
        id: 'openai',
        title: '通用 OpenAI 兼容软件接入',
        steps: [
          `1. Base URL：${cur.local_base_url || 'http://127.0.0.1:18084/v1'}`,
          '2. Authentication：Bearer + 上方复制的「本地密钥」。',
          `3. 推荐模型：${firstModel}（中继会自动适配上下文长度与工具调用格式）。`,
        ],
      },
    ];

    for (const g of guides) {
      const det = mk('details', 'wq-guide-details');
      det.appendChild(mk('summary', undefined, g.title));
      const body = mk('div', 'wq-guide-body');
      for (const s of g.steps) {
        body.appendChild(mk('div', 'wq-guide-step', s));
      }
      const snippet = buildWebQuotaClientSnippet(g.id, cur.local_base_url, firstModel);
      const pre = mk('pre', 'code-box wq-snippet-box', snippet);
      const copyRow = mk('div', 'wq-btn-row');
      const copyCfgBtn = mkCopyButton('ctrl-btn', '一键复制配置');
      copyCfgBtn.addEventListener('click', () =>
        void copyPlainText(snippet, copyCfgBtn, `已复制 ${g.title.replace('接入教程', '')} 配置片段，请顺手点「复制本地密钥」替换占位符`),
      );
      const copyOnlyKeyBtn = mkCopyButton('micro-btn', '复制本地密钥');
      copyOnlyKeyBtn.addEventListener('click', () => void copySecretKey('local', copyOnlyKeyBtn));
      copyRow.append(copyCfgBtn, copyOnlyKeyBtn);
      body.append(pre, copyRow);
      det.appendChild(body);
      guidesWrap.appendChild(det);
    }

    card.appendChild(guidesWrap);
    return card;
  };

  const renderRemoteSection = (cur: WebQuotaStatus): HTMLElement => {
    const card = mk('section', 'subview-card wq-card');
    const head = mk('div', 'wq-card-head');
    const titleWrap = mk('div', 'wq-title-group');
    titleWrap.append(createIconBadge('globe', 14, 'wq-inline-ico'), mk('span', 'wq-card-title', '远程访问（仅安全隧道）'));

    const toggleLabel = mk('label', 'wq-switch-label');
    const toggle = mk('input', 'ios-switch');
    toggle.type = 'checkbox';
    toggle.checked = cur.remote_enabled;
    toggle.disabled = Boolean(busyAction);
    toggle.setAttribute('aria-label', '允许远程设备访问网页额度');
    toggle.addEventListener('change', () => {
      if (!isTauriRuntime()) {
        toggle.checked = cur.remote_enabled;
        toast('请在桌面端切换远程访问');
        return;
      }
      const desired = toggle.checked;
      void runBusy('set-remote', async () => {
        const next = await ipc.webquotaSetRemote(desired);
        setStatus(next);
        toast(next.remote_enabled ? '已开启网页额度远程访问' : '已关闭网页额度远程访问');
      });
    });
    toggleLabel.append(mk('span', 'wq-muted-meta', cur.remote_enabled ? '已开启' : '已关闭'), toggle);
    head.append(titleWrap, toggleLabel);
    card.appendChild(head);

    card.appendChild(
      mk(
        'p',
        'wq-card-desc',
        '默认关闭。开启后可通过 Tailscale 等非匿名稳连线路把路径挂在现有安全端口下；匿名 Cloudflare 临时通道会自动拒绝访问。',
      ),
    );

    const visibleRemoteUrl = getVisibleRemoteUrl(cur);
    const remotePanel = mk('div', 'wq-remote-panel');
    remotePanel.hidden = !cur.remote_enabled;

    if (cur.remote_enabled) {
      if (visibleRemoteUrl) {
        const urlBox = mk('div', 'wq-endpoint-box');
        urlBox.appendChild(mk('code', 'wq-code-inline', visibleRemoteUrl));
        const copyRemoteBtn = mkCopyButton('ctrl-btn wq-btn-primary', '复制远程地址');
        copyRemoteBtn.addEventListener('click', () => {
          const seq = ++copyReqSeq;
          if (!isTauriRuntime()) {
            toast('预览模式暂不支持剪贴板写入');
            return;
          }
          void ipc
            .webquotaCopyRemoteUrl()
            .then((ok) => {
              if (seq !== copyReqSeq || disposed) return;
              if (ok) {
                flashCopySuccess(copyRemoteBtn);
                toast('完整远程接入地址（含专用密钥）已复制到剪贴板');
              } else {
                copyRemoteBtn.classList.remove('is-copy-ok');
                toast('远程地址暂不可用，请确认稳连线路在线');
              }
            })
            .catch((err: unknown) => {
              if (seq !== copyReqSeq || disposed) return;
              copyRemoteBtn.classList.remove('is-copy-ok');
              toast(formatIpcError(err));
            });
        });
        urlBox.appendChild(copyRemoteBtn);
        remotePanel.appendChild(urlBox);
      } else {
        remotePanel.appendChild(
          mk('div', 'wq-remote-hint', '远程开关已打开，但当前未检测到 Tailscale 等可用非匿名稳连线路。'),
        );
      }

      const keyActions = mk('div', 'wq-btn-row');
      const copyRemoteKeyBtn = mkCopyButton('ctrl-btn', '复制专用密钥');
      copyRemoteKeyBtn.addEventListener('click', () => void copySecretKey('remote', copyRemoteKeyBtn));

      const rotateRemoteBtn = mk('button', 'ctrl-btn wq-btn-danger', '作废并重新生成');
      rotateRemoteBtn.type = 'button';
      rotateRemoteBtn.disabled = Boolean(busyAction);
      holdCleanups.push(
        attachHoldToConfirm(rotateRemoteBtn, {
          durationMs: 750,
          holdLabel: '长按作废旧链接并重生成',
          onConfirm: () => {
            if (!isTauriRuntime()) return;
            void runBusy('rotate-remote', async () => {
              const next = await ipc.webquotaRotateKey('remote');
              setStatus(next);
              toast('远程专用密钥已作废并重新生成');
            });
          },
        }),
      );

      keyActions.append(copyRemoteKeyBtn, rotateRemoteBtn);
      remotePanel.appendChild(keyActions);
    }

    card.appendChild(remotePanel);
    return card;
  };

  const render = () => {
    if (disposed) return;
    cleanupHoldHandlers();
    host.replaceChildren();

    const uiState = resolveWebQuotaUiState(status, loading, fetchError);
    host.dataset.wqState = uiState;

    const root = mk('div', 'wq-page');
    root.dataset.wqState = uiState;

    if (uiState === 'loading') {
      const skelCard = mk('section', 'subview-card wq-card');
      skelCard.append(
        mk('div', 'wq-card-title', '正在检查网页额度引擎…'),
        mk('div', 'skeleton-line'),
        mk('div', 'skeleton-line'),
        mk('div', 'skeleton-line'),
      );
      root.appendChild(skelCard);
      host.appendChild(root);
      return;
    }

    const banner = classifyWebQuotaBannerError(status, fetchError);
    if (banner) {
      root.appendChild(renderErrorBanner(banner));
    }

    const cur = status ?? createEmptyWebQuotaStatus();

    if (uiState === 'empty') {
      const hero = mk('section', 'subview-card wq-card wq-empty-hero');
      const heroHead = mk('div', 'wq-card-head');
      const titleGroup = mk('div', 'wq-title-group');
      titleGroup.append(createIconBadge('gemini', 16, 'wq-brand-ico'), mk('span', 'wq-card-title', '用你自己的 Gemini 网页额度'));
      heroHead.append(titleGroup, mk('span', 'wq-status-pill is-idle', '未启用'));
      hero.append(
        heroHead,
        mk('p', 'wq-card-desc', '免额外买 API Key，把浏览器里已登录的 Gemini 网页额度转成本地 OpenAI 兼容接口，直接接进 Antigravity、Cherry Studio 或 Chatbox。'),
      );
      root.appendChild(hero);
      root.appendChild(renderWizardSection(cur, true));
      host.appendChild(root);
      return;
    }

    // error（有 status 时继续展示操作区以免用户被卡死）或 normal 态
    root.appendChild(renderOverviewCard(cur));

    const grid = mk('div', 'wq-main-grid');
    grid.append(
      renderWizardSection(cur, cur.accounts.length === 0 || !cur.enabled),
      renderAccountsAndModels(cur),
    );
    root.appendChild(grid);
    root.appendChild(renderClientIntegration(cur));
    root.appendChild(renderRemoteSection(cur));

    host.appendChild(root);
  };

  async function refresh(silent = false): Promise<void> {
    if (disposed) return;
    if (!silent && !status) {
      loading = true;
      render();
    }
    try {
      const next = await ipc.getWebQuotaStatus();
      if (disposed) return;
      loading = false;
      setStatus(next);
      render();
    } catch (err) {
      if (disposed) return;
      loading = false;
      fetchError = formatIpcError(err);
      render();
    }
  }

  render();

  return {
    refresh: () => refresh(false),
    dispose: () => {
      disposed = true;
      cleanupHoldHandlers();
      host.replaceChildren();
    },
  };
}
