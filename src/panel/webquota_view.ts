import { byId, domBtn as mkBtn, domEl as mk, evOn, formatCompactTokens, formatRelativeTime, setAttr } from '../shared/format.ts';
import { renderIcon, type IconName } from '../shared/icons.ts';
import {
  createEmptyWebQuotaStatus,
  extractDriftAlert,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  writeClipboardText,
  type AccountRealQuotaDto,
  type DelegateOverviewDto,
  type DelegateTaskState,
  type DelegateTaskSummaryDto,
  type EnvShieldSnapshotDto,
  type WebQuotaAntigravityTarget,
  type WebQuotaConnectResult,
  type WebQuotaKeyKind,
  type WebQuotaRevertPlan,
  type WebQuotaStatus,
  type WebQuotaTestPromptResult,
} from '../shared/ipc.ts';
import {
  delegateCancelRejectedMessage,
  delegateCircuitNotice,
  delegateResetAcceptedMessage,
  delegateRetrySectionTitle,
  diagnoseWebQuotaConnection,
} from '../shared/conn_diagnostic.ts';
import { attachHoldToConfirm, flashCopySuccess } from '../shared/ui_moments.ts';
import { createEnvShieldSection, renderRealQuotaBarsHtml } from './env_shield_view.ts';

export type WebQuotaUiState = 'loading' | 'empty' | 'error' | 'normal';

export interface WebQuotaViewOptions {
  showToast?: (message: string) => void;
  onStatusChange?: (status: WebQuotaStatus) => void;
  onEnvShieldChange?: (snap: EnvShieldSnapshotDto) => void;
  onOpenNetDiag?: () => void;
  onOpenGeminiWizard?: () => void;
}

export interface WebQuotaHomeCardOptions {
  onOpenManage: () => void;
  onEnableAndOpen: () => void;
  showToast?: (message: string) => void;
}

export interface WebQuotaController {
  refresh(silent?: boolean): Promise<void>;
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

const DEFAULT_BASE = 'http://127.0.0.1:18084/v1';
const KEY_PLACEHOLDER = '<请点上方「复制本地密钥」粘贴到这里>';
const NO_PROXY_MSG = '需要能访问 gemini.google.com 的网络环境';
const CLIP_FAIL = '复制失败，请检查系统剪贴板权限';
const KEY_UNAVAIL = '密钥暂不可用，请先启用网页额度';

const CP = 'ctrl-btn wq-btn-primary', CD = 'ctrl-btn jj', CB = 'ctrl-btn', MB = 'micro-btn', SC = 'subview-card wq-card', WBR = 'wq-btn-row', WIC = 'wq-inline-ico', WCT = 'wq-card-title', WTG = 'wq-title-group';
const E = <K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, ...kids: Array<Node | string>): HTMLElementTagNameMap[K] => {
  const n = mk(tag, cls);
  if (kids.length) n.append(...kids);
  return n;
};
const D = (cls?: string, ...kids: Array<Node | string>) => E('div', cls, ...kids);
const S = (cls?: string, ...kids: Array<Node | string>) => E('span', cls, ...kids);
const mkPill = (tone: string, text: string) => mk('span', `wq-status-pill is-${tone}`, text);
const mkMeta = (text: string) => mk('span', 'wq-muted-meta', text);
const isExtStage = (s: Pick<WebQuotaStatus, 'stage'>) => s.stage === 'reusing_external';
const isOnlineStage = (s: Pick<WebQuotaStatus, 'stage'>) => s.stage === 'running' || isExtStage(s);
const createIconBadge = (name: IconName, size = 14, className = 'wq-ico'): HTMLElement => S(className, renderIcon(name, { size }));
const mkHead = (icon: IconName, title: string, right?: HTMLElement, size = 14, icoCls = WIC): HTMLElement =>
  D('wq-card-head', D(WTG, createIconBadge(icon, size, icoCls), mk('span', WCT, title)), ...(right ? [right] : []));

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
  const baseUrl = (localBaseUrl || DEFAULT_BASE).replace(/\/+$/, '');
  const chosenModel = model || 'gemini-2.5-pro';
  if (client === 'cherry') {
    return JSON.stringify(
      { provider: 'OpenAI', apiHost: baseUrl, apiKey: KEY_PLACEHOLDER, models: [chosenModel] },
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
        apiKey: KEY_PLACEHOLDER,
        model: chosenModel,
      },
      null,
      2,
    );
  }
  return JSON.stringify({ base_url: baseUrl, api_key: KEY_PLACEHOLDER, model: chosenModel }, null, 2);
}

export function classifyWebQuotaBannerError(
  status: WebQuotaStatus | null,
  fetchError: string | null,
): WebQuotaBannerError | null {
  const raw = (fetchError || status?.last_error || (status?.gateway.state === 'backoff' ? status.gateway.last_error : '') || '').trim();
  const parts = raw ? extractErrorParts(raw) : { message: '', detail: null };
  const isBackoff = status?.stage === 'backoff' || status?.gateway.state === 'backoff';
  const retrySecs = status?.gateway.state === 'backoff' ? status.gateway.retry_in_secs : 10;
  const missingAccount = Boolean(
    status?.enabled &&
      ((status.stage === 'running' && status.accounts.length === 0) ||
        (isExtStage(status) && status.accounts.length === 0 && status.models.length === 0)),
  );
  const diagnosed = diagnoseWebQuotaConnection({
    rawError: raw,
    cleanMessage: parts.message,
    cleanDetail: parts.detail,
    proxyOk: status ? status.proxy_ok : true,
    isBackoff,
    retrySecs,
    missingAccount,
    fetchError: Boolean(fetchError),
  });
  if (!diagnosed) return null;
  return {
    kind: diagnosed.kind,
    title: diagnosed.title,
    detail: diagnosed.detail,
    rawDetail: diagnosed.rawDetail,
    primaryAction: diagnosed.primaryAction,
    secondaryAction: diagnosed.secondaryAction,
  };
}

export function isDelegateOverviewDto(value: unknown): value is DelegateOverviewDto {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const rec = value as Record<string, unknown>;
  return (
    Array.isArray(rec.tasks) &&
    typeof rec.running_count === 'number' &&
    typeof rec.consecutive_failures === 'number' &&
    typeof rec.circuit_open === 'boolean'
  );
}

export function resolveDelegateUiState(
  overview: DelegateOverviewDto | null,
  loading: boolean,
  fetchError: string | null,
): WebQuotaUiState {
  if (loading && !overview && !fetchError) return 'loading';
  if (fetchError || overview?.circuit_open) return 'error';
  if (!overview || overview.tasks.length === 0) return 'empty';
  return 'normal';
}

export function formatElapsedMs(elapsedMs: number): string {
  if (!Number.isFinite(elapsedMs) || elapsedMs <= 0) return '0s';
  if (elapsedMs < 1000) return `${Math.round(elapsedMs)}ms`;
  const totalSecs = Math.round(elapsedMs / 1000);
  if (totalSecs < 60) return `${totalSecs}s`;
  const mins = Math.floor(totalSecs / 60);
  const secs = totalSecs % 60;
  return secs > 0 ? `${mins}m ${secs}s` : `${mins}m`;
}

const DELEGATE_STATE_BADGES: Readonly<Record<DelegateTaskState, readonly [string, 'ok' | 'warn' | 'err' | 'idle']>> = {
  running: ['运行中', 'warn'],
  done: ['已完成', 'ok'],
  partial: ['部分完成', 'warn'],
  failed: ['失败', 'err'],
  cancelled: ['已取消', 'idle'],
};

const STAGE_BADGES: Record<string, readonly [string, 'ok' | 'warn' | 'err' | 'idle']> = {
  running: ['运行中', 'ok'],
  reusing_external: ['复用本机中继', 'ok'],
  downloading: ['下载引擎中', 'warn'],
  starting: ['启动中', 'warn'],
  backoff: ['冷却退避中', 'warn'],
  error: ['异常', 'err'],
};

function getStageBadgeInfo(status: WebQuotaStatus | null): { text: string; tone: 'ok' | 'warn' | 'err' | 'idle' } {
  if (!status || (!status.enabled && status.stage === 'not_installed')) return { text: '未开启', tone: 'idle' };
  const hit = STAGE_BADGES[status.stage];
  return hit ? { text: hit[0], tone: hit[1] } : status.enabled ? { text: '已开启', tone: 'ok' } : { text: '未开启', tone: 'idle' };
}

function mkCopyButton(cls: string, label: string): HTMLButtonElement {
  const btn = mk('button', `${cls} lg-copy-btn`);
  btn.type = 'button';
  const ico = mk('span', 'lg-copy-ico');
  setAttr(ico, 'aria-hidden', 'true');
  ico.append(renderIcon('copy', { size: 14 }));
  btn.append(ico, mk('span', undefined, label));
  return btn;
}

function announcePolite(msg: string, showToast?: (message: string) => void): void {
  if (typeof document !== 'undefined') {
    const live = byId('sr-live-polite');
    if (live) live.textContent = msg;
  }
  showToast?.(msg);
}

const mkRow = (...nodes: Array<Node | string>) => D(WBR, ...nodes);
const mkCard = (cls: string, ...nodes: Array<Node | string>) => E('section', cls, ...nodes);
const mkCopyBtn = (cls: string, label: string, onClick?: (btn: HTMLButtonElement) => void) => {
  const b = mkCopyButton(cls, label);
  if (onClick) evOn(b, 'click', (ev) => { ev.stopPropagation(); onClick(b); });
  return b;
};

function execCopy(
  btn: HTMLElement,
  previewMsg: string,
  op: () => Promise<boolean>,
  okMsg: string,
  failMsg: string,
  notify: (msg: string) => void,
  isCurrent: () => boolean = () => true,
): void {
  if (!isTauriRuntime()) return notify(previewMsg);
  void op().then((ok) => {
    if (!isCurrent()) return;
    if (ok) { flashCopySuccess(btn); notify(okMsg); }
    else { btn.classList.remove('is-copy-ok'); notify(failMsg); }
  }).catch((err: unknown) => {
    if (!isCurrent()) return;
    btn.classList.remove('is-copy-ok');
    notify(formatIpcError(err));
  });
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
  const isOnline = isOnlineStage(effective);
  const isCollapsed = !effective.enabled && !isOnline && !effective.last_error;
  card.classList.toggle('is-collapsed', isCollapsed);

  const head = D('module-head',
    D('module-title-left',
      createIconBadge('gemini', 14, 'wq-brand-ico'),
      mk('span', 'micro-label', '网页额度'),
      mkPill(badgeInfo.tone, badgeInfo.text),
      ...(isCollapsed ? [mk('span', 'module-meta', '浏览器 Gemini 会员转本地 API')] : []),
    ),
    D('module-head-actions', mkBtn('mini-link', isCollapsed ? '去开启 ›' : '管理 ›', (ev) => {
      ev.stopPropagation();
      if (isCollapsed) options.onEnableAndOpen();
      else options.onOpenManage();
    })),
  );
  card.onclick = () => options.onOpenManage();
  if (isCollapsed) { card.append(head); return; }

  const mkMetric = (label: string, value: string) => D('yt', mk('span', 'zw', value), mk('span', 'jk', label));
  const notifyHome = (msg: string) => announcePolite(msg, options.showToast);
  const warnText = !effective.proxy_ok ? NO_PROXY_MSG : effective.last_error ? extractErrorParts(effective.last_error).message : '';

  card.append(head, D('jq',
    D('wq-home-stats',
      mkMetric('已连账号', isExtStage(effective) && activeAccounts === 0 ? '本机中继' : `${activeAccounts} 个`),
      mkMetric('今日用量', formatCompactTokens(effective.today_tokens)),
      mkMetric('可用模型', `${effective.models.length} 个`),
    ),
    D('ym', ...(isOnline && effective.local_base_url
      ? [
          mkCopyBtn(CP, '复制接入地址', (btn) => execCopy(btn, '预览模式下暂不支持剪贴板写入', () => writeClipboardText(effective.local_base_url), '已复制本地接入地址，进入管理页可一键复制密钥或接入软件', CLIP_FAIL, notifyHome)),
          mkCopyBtn(CB, '复制密钥', (btn) => execCopy(btn, '预览模式下暂不支持复制密钥', () => ipc.webquotaCopyKey('local'), '本地接入密钥已复制到剪贴板', KEY_UNAVAIL, notifyHome)),
        ]
      : [mkBtn(CP, effective.enabled ? '查看接入向导' : '开启网页额度', (ev) => {
          ev.stopPropagation();
          if (effective.enabled) options.onOpenManage();
          else options.onEnableAndOpen();
        })])),
    ...(warnText ? [D('z8', createIconBadge('warning', 13, WIC), mk('span', undefined, warnText))] : []),
  ));
}

export function createWebQuotaView(
  host: HTMLElement,
  options: WebQuotaViewOptions = {},
): WebQuotaController {
  let disposed = false, loading = false, busyAction = '', connectTargetLabel = '', legacyRestoreArmed = false, copyReqSeq = 0;
  let fetchError: string | null = null, status: WebQuotaStatus | null = null;
  let testResult: WebQuotaTestPromptResult | null = null, testError: string | null = null;
  let connectResult: WebQuotaConnectResult | null = null;
  let revertPreview: { target: WebQuotaAntigravityTarget; label: string; plan: WebQuotaRevertPlan } | null = null;
  let selectedConflictIds = new Set<string>();
  let realQuotas: AccountRealQuotaDto[] = [];
  let holdCleanups: Array<() => void> = [];
  let delegateOverview: DelegateOverviewDto | null = null;
  let delegateLoading = false;
  let delegateError: string | null = null;
  let delegateBusyId = '';
  let delegateReqSeq = 0;

  const toast = (msg: string) => announcePolite(msg, options.showToast);

  const delegateHost = mk('div', 'dq-host');
  const envShieldHost = mk('div', 'es-host');
  const isEnvEditing = () => {
    const ae = typeof document !== 'undefined' ? document.activeElement : null;
    return Boolean(envShieldHost.querySelector('.es-form') || (ae && envShieldHost.contains(ae)));
  };
  const envShieldCtrl = createEnvShieldSection(envShieldHost, {
    showToast: toast,
    onSnapshotChange: (s) => options.onEnvShieldChange?.(s),
    onQuotaUpdated: (qs) => {
      realQuotas = qs;
      if (!disposed && !isEnvEditing()) render();
    },
  });

  const cleanupHoldHandlers = () => {
    for (const fn of holdCleanups) {
      try {
        fn();
      } catch {
        // Ignore detached button cleanup
      }
    }
    holdCleanups = [];
  };

  const setStatus = (next: WebQuotaStatus) => {
    status = next;
    fetchError = null;
    options.onStatusChange?.(next);
  };

  const runCopy = (btn: HTMLElement, previewMsg: string, op: () => Promise<boolean>, okMsg: string, failMsg: string) => {
    const seq = ++copyReqSeq;
    execCopy(btn, previewMsg, op, okMsg, failMsg, toast, () => seq === copyReqSeq && !disposed);
  };

  const copyPlainText = (text: string, btn: HTMLElement, successMsg: string) =>
    runCopy(btn, '预览模式暂不支持剪贴板写入', () => writeClipboardText(text), successMsg, CLIP_FAIL);

  const copySecretKey = (kind: WebQuotaKeyKind, btn: HTMLElement) =>
    runCopy(
      btn,
      '预览模式暂不支持复制密钥',
      () => ipc.webquotaCopyKey(kind),
      kind === 'local' ? '本地密钥已复制到剪贴板' : '远程专用密钥已复制到剪贴板',
      KEY_UNAVAIL,
    );

  const busy = () => Boolean(busyAction);
  const runBusy = async (key: string, fn: () => Promise<void>) => {
    if (busyAction || disposed) return;
    busyAction = key;
    render();
    try { await fn(); } catch (err) { toast(formatIpcError(err)); } finally {
      busyAction = '';
      if (!disposed) render();
    }
  };
  const runDesktopBusy = (key: string, previewMsg: string, fn: () => Promise<void>) => {
    if (!isTauriRuntime()) { if (previewMsg) toast(previewMsg); return; }
    void runBusy(key, fn);
  };
  const mkHoldRotateBtn = (label: string, durationMs: number, holdLabel: string, kind: WebQuotaKeyKind, okMsg: string, disabled: boolean) => {
    const b = mkBtn(CD, label, () => {}, disabled);
    holdCleanups.push(attachHoldToConfirm(b, {
      durationMs,
      holdLabel,
      onConfirm: () => runDesktopBusy(`rotate-${kind}`, '', async () => {
        setStatus(await ipc.webquotaRotateKey(kind));
        if (kind === 'local' && connectResult && connectTargetLabel === 'AGY Lab') {
          connectResult = { ...connectResult, needs_safe_storage_key_sync: true, key_binding_state: 'rebind_required' };
        }
        toast(okMsg);
      }),
    }));
    return b;
  };
  const mkCheckRow = (text: string, checked: boolean, onChange: (checked: boolean) => void) => {
    const lbl = mk('label', 'zr');
    const cb = mk('input');
    cb.type = 'checkbox';
    cb.checked = checked;
    cb.disabled = busy();
    evOn(cb, 'change', () => onChange(cb.checked));
    lbl.append(cb, mk('span', 'zf', text));
    return lbl;
  };
  const mkErrHead = (title: string) => D('wq-error-head', createIconBadge('warning', 15, WIC), mk('span', 'wq-error-title', title));

  const openGemUrl = () => {
    if (!isTauriRuntime()) return toast('请在浏览器打开 gemini.google.com 登录');
    void ipc.openExternalUrl('https://gemini.google.com').catch((err: unknown) => toast(formatIpcError(err)));
  };

  const openExtDir = () => {
    if (!isTauriRuntime()) return toast('扩展目录仅在桌面端打开');
    void ipc.openGeminiExtensionFolder().catch((err: unknown) => toast(formatIpcError(err)));
  };

  const triggerBannerAction = (kind: WebQuotaBannerActionKind) => {
    if (kind === 'enable') {
      void runBusy('enable', async () => {
        const next = await ipc.webquotaEnable(true);
        setStatus(next);
        toast(isExtStage(next) ? '已复用本机中继服务' : '网页额度引擎已启动');
      });
    } else if (kind === 'retry_refresh') void refresh();
    else if (kind === 'open_gemini') openGemUrl();
    else if (kind === 'open_extension_dir') openExtDir();
    else if (kind === 'open_net_diag') options.onOpenNetDiag?.();
  };

  const renderErrorBanner = (banner: WebQuotaBannerError): HTMLElement => {
    const box = mkCard(`wq-error-banner wq-diag-card is-${banner.kind}`);
    const head = D(
      'wq-error-head wq-diag-head',
      createIconBadge('warning', 15, WIC),
      mk('span', 'wq-diag-tag', '当前卡点'),
      mk('span', 'wq-error-title', banner.title),
    );
    box.append(head);
    setAttr(box, 'role', 'alert');
    if (banner.detail) box.append(mk('p', 'wq-error-desc', banner.detail));
    if (banner.rawDetail && banner.rawDetail !== banner.detail) {
      const det = mk('details', 'tech-details');
      det.append(mk('summary', undefined, '技术详情'), mk('pre', undefined, banner.rawDetail));
      box.append(det);
    }
    const actions = mkRow(mkBtn(CP, banner.primaryAction.label, () => triggerBannerAction(banner.primaryAction.kind), busy()));
    if (banner.secondaryAction) {
      const secAct = banner.secondaryAction;
      actions.append(mkBtn(CB, secAct.label, () => triggerBannerAction(secAct.kind), busy()));
    }
    box.append(actions);
    return box;
  };

  const renderDelegateTaskRow = (task: DelegateTaskSummaryDto): HTMLElement => {
    const badgeMeta = DELEGATE_STATE_BADGES[task.status] ?? ['未知', 'idle'];
    const row = mk('div', 'dq-task-row');
    row.dataset.taskId = task.task_id;
    row.dataset.taskStatus = task.status;

    const head = D(
      'dq-task-head',
      D(
        'dq-task-title-wrap',
        mk('span', 'dq-task-title', task.title || task.task_id),
        mk('span', 'dq-model-chip', task.model || '默认模型'),
      ),
      D(
        'dq-task-meta',
        mkPill(badgeMeta[1], badgeMeta[0]),
        mk('span', 'dq-elapsed', formatElapsedMs(task.elapsed_ms)),
      ),
    );
    row.append(head);

    const summaryText = (task.error || task.result_preview || '').trim();
    if (summaryText) {
      row.append(mk('p', `dq-task-preview${task.error ? ' is-error' : ''}`, summaryText));
    }

    const foot = D('dq-task-foot');
    foot.append(mkMeta(task.updated_at_ms > 0 ? `更新于 ${formatRelativeTime(task.updated_at_ms)}` : '等待写入结果'));
    if (task.status === 'running') {
      const isCancelling = delegateBusyId === `cancel:${task.task_id}`;
      const cancelBtn = mkBtn(
        `${MB} dq-cancel-btn`,
        isCancelling ? '取消中…' : '取消任务',
        () => {
          if (!isTauriRuntime()) return toast('请在桌面端取消异步任务');
          if (delegateBusyId || disposed) return;
          delegateBusyId = `cancel:${task.task_id}`;
          renderDelegateCard();
          void ipc.cancelDelegateTask(task.task_id)
            .then((next) => {
              if (disposed) return;
              if (isDelegateOverviewDto(next)) delegateOverview = next;
              delegateError = null;
              toast('已发送取消任务请求');
            })
            .catch((err: unknown) => {
              if (disposed) return;
              toast(delegateCancelRejectedMessage(formatIpcError(err)));
            })
            .finally(() => {
              delegateBusyId = '';
              if (!disposed) renderDelegateCard();
            });
        },
        Boolean(delegateBusyId),
      );
      foot.append(cancelBtn);
    }
    row.append(foot);
    return row;
  };

  const renderDelegateCard = () => {
    if (disposed) return;
    delegateHost.replaceChildren();
    const uiState = resolveDelegateUiState(delegateOverview, delegateLoading, delegateError);
    delegateHost.dataset.dqState = uiState;

    const ov = delegateOverview;
    const runningCount = ov?.running_count ?? 0;
    const headPill = ov?.circuit_open
      ? mkPill('err', '已熔断')
      : runningCount > 0
        ? mkPill('warn', `运行中 ${runningCount}`)
        : mkPill('idle', '空闲');

    const card = mkCard(
      `${SC} dq-card`,
      mkHead(
        'terminal',
        '异步打工子代理',
        mkRow(
          headPill,
          mkBtn(MB, '刷新', () => { void refreshDelegate(false); }, Boolean(delegateBusyId) || delegateLoading),
        ),
      ),
    );
    card.dataset.dqState = uiState;

    if (uiState === 'loading') {
      const box = D('dq-state-box', mk('span', 'wq-muted-meta', '正在读取异步任务列表…'), ...[0, 1, 2].map(() => mk('div', 'skeleton-line')));
      card.append(box);
      delegateHost.append(card);
      return;
    }

    if (ov?.circuit_open) {
      const banner = D(
        'wq-error-banner is-backoff dq-circuit-banner',
        mkErrHead(delegateRetrySectionTitle()),
        mk('p', 'wq-error-desc', delegateCircuitNotice(ov.consecutive_failures)),
        mkRow(
          mkBtn(
            CP,
            delegateBusyId === 'reset-circuit' ? '恢复中…' : '一键恢复派活',
            () => {
              if (!isTauriRuntime()) return toast('请在桌面端恢复熔断状态');
              if (delegateBusyId || disposed) return;
              delegateBusyId = 'reset-circuit';
              renderDelegateCard();
              void ipc.resetDelegateCircuit()
                .then((next) => {
                  if (disposed) return;
                  if (isDelegateOverviewDto(next)) delegateOverview = next;
                  delegateError = null;
                  toast(delegateResetAcceptedMessage());
                })
                .catch((err: unknown) => {
                  if (disposed) return;
                  toast(formatIpcError(err));
                })
                .finally(() => {
                  delegateBusyId = '';
                  if (!disposed) renderDelegateCard();
                });
            },
            Boolean(delegateBusyId),
          ),
        ),
      );
      setAttr(banner, 'role', 'alert');
      card.append(banner);
    }

    if (delegateError && !ov) {
      const errBox = D(
        'wq-error-banner is-general dq-error-box',
        mkErrHead('无法读取异步任务状态'),
        mk('p', 'wq-error-desc', delegateError),
        mkRow(mkBtn(CP, '重试', () => { void refreshDelegate(false); }, delegateLoading)),
      );
      setAttr(errBox, 'role', 'alert');
      card.append(errBox);
      delegateHost.append(card);
      return;
    }

    if (!ov || ov.tasks.length === 0) {
      card.append(
        D(
          'dq-empty-box',
          mk('div', 'dq-empty-title', '当前暂无后台打工任务'),
          mk('p', 'wq-muted-meta', '在 IDE 中调用 gemini_dispatch 即可后台派活，超 2 分钟自动转后台运行不中断主对话。'),
        ),
      );
      delegateHost.append(card);
      return;
    }

    const list = D('dq-task-list', ...ov.tasks.slice(0, 12).map(renderDelegateTaskRow));
    card.append(list);
    delegateHost.append(card);
  };

  async function refreshDelegate(silent = false): Promise<void> {
    if (disposed || !isTauriRuntime()) {
      renderDelegateCard();
      return;
    }
    const seq = ++delegateReqSeq;
    if (!silent && !delegateOverview) {
      delegateLoading = true;
      renderDelegateCard();
    }
    try {
      const res: unknown = await ipc.listDelegateTasks();
      if (disposed || seq !== delegateReqSeq) return;
      delegateLoading = false;
      delegateError = null;
      if (isDelegateOverviewDto(res)) {
        delegateOverview = res;
      }
      renderDelegateCard();
    } catch (err) {
      if (disposed || seq !== delegateReqSeq) return;
      delegateLoading = false;
      delegateError = formatIpcError(err);
      renderDelegateCard();
    }
  }

  const renderWizardSection = (cur: WebQuotaStatus, expandedByDefault: boolean): HTMLElement => {
    const step1Done = isOnlineStage(cur);
    const step2Done = (isExtStage(cur) && cur.models.length > 0) || cur.extension_last_sync_ms != null || cur.accounts.length > 0;
    const step3Done = Boolean(testResult?.ok);
    const doneCount = Number(step1Done) + Number(step2Done) + Number(step3Done);
    const card = mkCard(SC, mkHead('bolt', '3 步快速接通向导', mk('span', 'qa', `${doneCount}/3 完成`)));

    if (!cur.proxy_ok) {
      const proxyWarn = mk('div', 'z4');
      proxyWarn.append(createIconBadge('warning', 14, WIC), mk('span', undefined, NO_PROXY_MSG));
      if (options.onOpenNetDiag) proxyWarn.append(mkBtn('mini-link', '网络自诊 ›', () => options.onOpenNetDiag?.()));
      card.append(proxyWarn);
    }

    const bodyWrap = mk('div', 'wq-wizard-steps');
    if (!expandedByDefault && doneCount === 3) {
      const details = mk('details', 'z5');
      details.append(mk('summary', undefined, '全部 3 步已就绪（点此展开复测或重装向导）'), bodyWrap);
      card.append(details);
    } else {
      card.append(bodyWrap);
    }

    const mkStepRow = (stepNum: number, done: boolean, title: string, desc: string, actionsEl: HTMLElement, extraEl?: HTMLElement) =>
      D(`wq-step-item${done ? ' is-done' : ''}`,
        done ? S('wq-step-num', renderIcon('check', { size: 12 })) : mk('span', 'wq-step-num', String(stepNum)),
        D('wq-step-content', mk('div', 'wq-step-title', title), mk('div', 'wq-step-desc', desc), ...(extraEl ? [extraEl] : []), actionsEl),
      );

    const s1Actions = mkRow(
      mkBtn(
        step1Done ? CB : CP,
        cur.stage === 'downloading' ? '正在下载并校验引擎…' : cur.stage === 'starting' ? '正在启动引擎…' : step1Done ? '重新检查引擎' : cur.stage === 'error' || cur.stage === 'backoff' ? '重试下载 / 启动' : '下载并开启引擎',
        () => runDesktopBusy('enable', '请在桌面客户端内开启网页额度引擎', async () => {
          const next = await ipc.webquotaEnable(true);
          setStatus(next);
          toast(isExtStage(next) ? '检测到本机已有服务，已自动复用' : '引擎已就绪');
        }),
        busy() || cur.stage === 'downloading' || cur.stage === 'starting',
      ),
    );

    const isWorking1 = busyAction === 'enable' || cur.stage === 'downloading' || cur.stage === 'starting';
    let s1Extra: HTMLElement | undefined;
    if (isWorking1) {
      s1Extra = mk('div', 'q9');
      s1Extra.append(mk('div', 'qe'));
    }

    const step1Desc = step1Done
      ? isExtStage(cur)
        ? `已自动复用本机运行中的上游中继（8084），并通过智枢本地端口 ${cur.relay_port || 18084} 统一代理接入，不重复启动进程。`
        : '本地网关与中继服务已就绪，严格仅监听本机 127.0.0.1。'
      : '首次使用自动下载官方网关（SHA-256 校验），不额外占桌面安装包体积。';
    bodyWrap.append(mkStepRow(1, step1Done, '第 1 步：下载并启动引擎', step1Desc, s1Actions, s1Extra));

    const s2Actions = mkRow(
      mkBtn(step2Done || !step1Done ? CB : CP, '打开扩展目录', openExtDir, busy()),
      mkBtn(CB, '去登录 Gemini', openGemUrl),
    );
    if (options.onOpenGeminiWizard) s2Actions.append(mkBtn('mini-link', '扩展安装说明 ›', () => options.onOpenGeminiWizard?.()));
    const syncHint =
      isExtStage(cur) && cur.accounts.length === 0
        ? '已复用本机中继服务（8084），登录态由本机原有中继管理，无需重复同步。'
        : cur.extension_last_sync_ms
          ? `最近同步：${formatRelativeTime(cur.extension_last_sync_ms)}（已连 ${cur.accounts.length} 个账号）`
          : '装好扩展后，打开 gemini.google.com 登录并开启扩展内的「网页额度同步」。';
    bodyWrap.append(mkStepRow(2, step2Done, '第 2 步：安装扩展并登录 Gemini', syncHint, s2Actions));

    const s3Actions = mkRow(
      mkBtn(
        step1Done && step2Done && !step3Done ? CP : CB,
        busyAction === 'test' ? '正在发送测试…' : '发一句话测通',
        () => runDesktopBusy('test', '请在桌面端执行对话测通', async () => {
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
        }),
        busy() || !step1Done,
      ),
    );

    let s3Extra: HTMLElement | undefined;
    if (testResult) {
      s3Extra = mk('div', `wq-test-result ${testResult.ok ? 'is-ok' : 'is-warn'}`);
      s3Extra.append(
        mk('span', 'wq-test-meta', `${testResult.model} · ${testResult.latency_ms}ms`),
        mk('span', 'ji', `回复：${testResult.reply_preview || '（空）'}`),
      );
    } else if (testError) {
      s3Extra = mk('div', 'wq-test-result is-warn', testError);
    }

    bodyWrap.append(mkStepRow(3, step3Done, '第 3 步：发一句话测通', '发送测试指令验证链路与登录态，确认可正常拿到 Gemini 回复。', s3Actions, s3Extra));
    return card;
  };

  const renderOverviewCard = (cur: WebQuotaStatus): HTMLElement => {
    const badgeInfo = getStageBadgeInfo(cur);
    const isOnline = isOnlineStage(cur);
    const head = mkHead('gemini', '网页额度服务', mkRow(
      mkBtn(CB, cur.enabled ? '停用' : '开启', () => runDesktopBusy('toggle-enable', '', async () => {
        const next = await ipc.webquotaEnable(!cur.enabled);
        setStatus(next);
        toast(next.enabled ? '网页额度已开启' : '网页额度已停用');
      }), busy()),
      mkBtn(MB, '刷新', () => void refresh(), busy()),
      mkBtn('mini-link', '仪表板体检 ›', () => { if (isTauriRuntime()) void ipc.openDashboardWindow('overview'); }),
    ), 16, 'wq-brand-ico');
    head.firstElementChild?.append(mkPill(badgeInfo.tone, badgeInfo.text));

    const activeAccounts = cur.accounts.filter((a) => a.health !== 'disabled').length;
    const mkKpi = (lbl: string, val: string) => D('q8', mk('div', 'jm', val), mk('div', 'ks', lbl));
    const copyAddrBtn = mkCopyBtn(CP, '复制接入地址', (b) => { if (cur.local_base_url) copyPlainText(cur.local_base_url, b, '已复制本机接入地址'); });
    copyAddrBtn.disabled = !cur.local_base_url;
    const copyLocalKeyBtn = mkCopyBtn(CB, '复制本地密钥', (b) => copySecretKey('local', b));
    copyLocalKeyBtn.disabled = !isOnline && !cur.enabled;
    return mkCard(
      `${SC} wq-hero-card`,
      head,
      mk('p', 'zl', '把浏览器里已登录的 Gemini 免费/会员额度转成本地接口，直接填进 IDE 或聊天软件。'),
      D('j4',
        mkKpi('已连账号', isExtStage(cur) && cur.accounts.length === 0 ? '本机托管' : `${activeAccounts} / ${cur.accounts.length}`),
        mkKpi('今日用量', formatCompactTokens(cur.today_tokens)),
        mkKpi('可用模型', `${cur.models.length}`),
        mkKpi('本机端口', cur.relay_port ? String(cur.relay_port) : '—'),
      ),
      D('zd',
        mk('code', 'q3', cur.local_base_url || '尚未启动本机监听地址'),
        mkRow(copyAddrBtn, copyLocalKeyBtn, mkHoldRotateBtn('重置本地密钥', 700, '长按作废并重生成', 'local', '本地密钥已重置，请重新复制或一键更新客户端配置', !cur.enabled || busy())),
        mk('div', 'wq-muted-meta', '供客户端配合 18084/v1 使用，无需登录 18083 底层后台'),
      ),
    );
  };

  const renderAccountsAndModels = (cur: WebQuotaStatus): HTMLElement => {
    const accSummary = isExtStage(cur) && cur.accounts.length === 0
      ? `本机托管 · ${cur.models.length} 模型`
      : `${cur.accounts.length} 账号 · ${cur.models.length} 模型`;
    const card = mkCard(SC, mkHead('apps', '账号与可用模型', mkRow(
      mkMeta(accSummary),
      mkBtn(MB, busyAction === 'real-quota' ? '查询中…' : '查真额度', () => runDesktopBusy('real-quota', '请在桌面端查询真实 5h / 周剩余额度', async () => {
        realQuotas = await ipc.webquotaRefreshRealQuota();
        toast('已刷新真实 5h / 周剩余额度');
      }), busy()),
    )));

    const driftAlerts = (cur.slot_alerts ?? [])
      .map((item) => ({ label: item.label, drift: extractDriftAlert(item.alert) }))
      .filter((x): x is { label: string; drift: { expected: string; observed: string } } => x.drift !== null);
    if (driftAlerts.length > 0) {
      const alertBox = mk('div', 'wq-error-banner');
      setAttr(alertBox, 'role', 'alert');
      alertBox.append(
        mk('div', 'wq-error-title', '检测到账号串位或套餐掉为免费档，已自动冻结防覆盖'),
        mk('p', 'wq-error-desc', driftAlerts.map((a) => `${a.label}（原 ${a.drift.expected} → 现 ${a.drift.observed}）`).join('；') + '，原有效凭证已保留。'),
      );
      card.append(alertBox);
    }

    const activeQuotas = realQuotas.length > 0 ? realQuotas : (cur.real_quotas ?? []);
    const accList = D('wq-account-list', ...(cur.accounts.length === 0
      ? [mk('div', 'empty-quiet', isExtStage(cur)
          ? '当前正在复用本机已有中继服务（8084），账号登录态由本机原有中继托管，下方可用模型可直接调用。'
          : '暂无已同步的谷歌账号，请在浏览器扩展开启同步后等待自动推送')]
      : cur.accounts.map((acc) => {
          const matchedQ = activeQuotas.find((q) => q.account_id === acc.authuser || (q.label && q.label === acc.label));
          const qWrap = matchedQ ? mk('div') : null;
          if (qWrap && matchedQ) qWrap.innerHTML = renderRealQuotaBarsHtml(matchedQ);
          const rawH = (acc.health || '').trim().toLowerCase();
          const isDisabled = rawH === 'disabled', isOk = rawH === 'ok' || rawH === 'healthy', isDead = rawH === 'dead';
          const pillTone = isDisabled ? 'idle' : isOk ? 'ok' : isDead ? 'err' : 'warn';
          const pillText = isDisabled ? '已停用' : isOk ? '健康' : isDead ? '失效' : (!rawH || rawH === 'unknown') ? '待测通' : acc.health;
          const roHint = isExtStage(cur) ? '外部只读连接模式：只读展示，不支持启停' : '在网页桥扩展的账号序号列表中管理启用状态';
          const roBadge = mk('span', 'wq-ro-badge', '只读');
          roBadge.title = roHint;
          const sw = mk('input', 'ios-switch');
          sw.type = 'checkbox'; sw.checked = !isDisabled; sw.disabled = true; sw.title = roHint;
          setAttr(sw, 'aria-label', `${acc.label || acc.authuser} 状态（只读，由网页桥扩展管理）`);
          return D('wq-account-row',
            D('wq-account-info', mk('span', 'wq-account-name', acc.label || `账号 #${acc.authuser}`), mk('span', 'wq-account-sub', acc.last_error ? `#${acc.authuser} · ${acc.last_error}` : `独立沙盒序号 #${acc.authuser}`), ...(qWrap ? [qWrap] : [])),
            D('yc', mkPill(pillTone, pillText), roBadge, sw),
          );
        })));
    card.append(accList, D('yu',
      mk('div', 'wq-subhead', '可用对话模型（点击复制名称）'),
      cur.models.length === 0
        ? mk('div', 'empty-quiet', '引擎就绪后自动拉取可用模型列表')
        : D('kf', ...cur.models.map((model) => {
            const chip = mkBtn('zp', model, () => void copyPlainText(model, chip, '已复制所选模型名称'));
            chip.title = `点击复制模型名 ${model}`;
            return chip;
          })),
    ));
    return card;
  };

  const renderClientIntegration = (cur: WebQuotaStatus): HTMLElement => {
    const card = mkCard(SC, mkHead('link', '一键接入客户端', mkMeta('改前自动备份')));

    const clearRevertState = () => {
      revertPreview = null;
      selectedConflictIds = new Set();
      legacyRestoreArmed = false;
    };

    const handleConnect = (target: WebQuotaAntigravityTarget, label: string) =>
      runDesktopBusy(`connect-${target}`, '请在桌面端执行一键接入', async () => {
        const res = await ipc.webquotaConnectAntigravity(target);
        connectResult = res;
        connectTargetLabel = label;
        if (revertPreview?.target === target) clearRevertState();
        toast(res.backup_path
          ? `已接入 ${label}（写入 ${res.models_written.length} 个模型并保存加密回滚快照）`
          : `${label} 已是最新接入状态（无需重复写入）`);
      });

    const handlePreviewRevert = (target: WebQuotaAntigravityTarget, label: string) =>
      runDesktopBusy(`preview-revert-${target}`, '请在桌面端执行移除本次接入', async () => {
        const plan = await ipc.webquotaPreviewRevertAntigravity(target);
        if (!plan.can_revert && !plan.legacy_backup_only) {
          clearRevertState();
          return toast(`${label} 当前无可移除的本次接入条目（已保留 ${plan.to_keep_user_count} 项配置）`);
        }
        revertPreview = { target, label, plan };
        selectedConflictIds = new Set();
        legacyRestoreArmed = false;
      });

    const mkTargetCard = (target: WebQuotaAntigravityTarget, title: string, desc: string, primary: boolean) => {
      const box = D('zo',
        mk('div', 'qi', title),
        mk('div', 'qu', desc),
        mkRow(
          mkBtn(primary ? CP : CB, `一键接入 ${title}`, () => handleConnect(target, title), busy() || !cur.enabled),
          mkBtn(CB, '移除本次接入', () => handlePreviewRevert(target, title), busy()),
        ),
      );
      box.dataset.wqTarget = target;
      return box;
    };

    card.append(D('j5',
      mkTargetCard('lab', 'AGY Lab', '按模型能力自动同步上下文与识图，首次请在客户端粘贴本地密钥加密保存。', true),
      mkTargetCard('original', 'Antigravity 原版', '写入原版配置文件，随时可安全移除本次接入。', false),
    ));

    if (revertPreview) {
      const { target, label, plan } = revertPreview;
      const cancelBtn = mkBtn(CB, '取消', () => { clearRevertState(); render(); }, busy());
      if (plan.legacy_backup_only) {
        const legacyBox = mk('div', 'wq-error-banner is-general');
        setAttr(legacyBox, 'role', 'region');
        setAttr(legacyBox, 'aria-label', `${label} 旧版备份恢复确认`);
        legacyBox.append(
          mkErrHead(`${label} 仅检测到旧版整份备份`),
          mk('p', 'wq-error-desc', '该配置缺少本次接入清单元数据，无法做安全差量移除。继续「整份恢复旧备份」将直接覆盖接入后新增或修改的全部模型，默认已禁用自动覆盖。'),
          mkCheckRow('我已知晓会整份覆盖当前模型配置，仍要恢复旧备份', legacyRestoreArmed, (v) => { legacyRestoreArmed = v; render(); }),
          mkRow(
            mkBtn(CD, '整份恢复旧备份', () => void runBusy(`legacy-restore-${target}`, async () => {
              const ok = await ipc.webquotaRestoreLegacyBackup(target);
              clearRevertState();
              if (ok) { connectResult = null; toast(`已按你的显式确认将 ${label} 整份恢复为旧版备份`); }
              else toast(`未找到 ${label} 的可用旧版备份`);
            }), busy() || !legacyRestoreArmed),
            cancelBtn,
          ),
        );
        card.append(legacyBox);
      } else {
        const previewBox = mk('div', 'wq-test-result is-warn');
        setAttr(previewBox, 'role', 'region');
        setAttr(previewBox, 'aria-label', `${label} 移除本次接入预览`);
        previewBox.append(
          mk('div', 'wq-step-title', `${label} · 移除本次接入预览`),
          mk('div', 'ji', `将移除 ${plan.to_remove.length} 项，保留 ${plan.to_keep_user_count} 项，${plan.conflicts.length} 项需要确认`),
        );
        if (plan.to_remove.length > 0) previewBox.append(mk('div', 'wq-test-meta', `将安全移除：${plan.to_remove.join('、')}`));
        if (plan.unknown_fields_preserved) previewBox.append(mk('div', 'wq-test-meta', '用户新增模型与自定义字段将原样保留。'));

        if (plan.conflicts.length > 0) {
          previewBox.append(mk('div', 'zf', '以下受管条目在接入后被手工修改过，默认保留不覆盖；如需一并移除或还原，请勾选确认：'));
          for (const c of plan.conflicts) {
            previewBox.append(mkCheckRow(
              c.model ? `${c.id}（${c.model}：${c.reason}）` : `${c.id}（${c.reason}）`,
              selectedConflictIds.has(c.id),
              (checked) => { if (checked) selectedConflictIds.add(c.id); else selectedConflictIds.delete(c.id); render(); },
            ));
          }
        }

        const hasPendingChange = plan.to_remove.length > 0 || selectedConflictIds.size > 0;
        previewBox.append(mkRow(
          mkBtn(selectedConflictIds.size > 0 ? CD : CP, '确认移除本次接入', () => void runBusy(`revert-${target}`, async () => {
            const res = await ipc.webquotaRevertAntigravity(target, Array.from(selectedConflictIds), plan.snapshot_token);
            clearRevertState();
            if (res.legacy_backup_only) toast(`${label} 仅存在旧版备份，未执行自动覆盖`);
            else if (res.unchanged || !res.applied) toast(`${label} 配置未发生变更（已保留冲突或无待移除项）`);
            else {
              connectResult = null;
              toast(`已安全移除 ${label} 的 ${res.removed.length} 项接入（保留 ${res.kept_user_count} 项用户配置${res.preserved_conflicts.length > 0 ? `，保留 ${res.preserved_conflicts.length} 项已修改冲突` : ''}）`);
            }
          }), busy() || !hasPendingChange),
          cancelBtn,
        ));
        card.append(previewBox);
      }
    }

    if (connectResult) {
      card.append(mk('div', 'qb', `最近已写入 ${connectTargetLabel}：${connectResult.models_written.join('、') || '默认模型'}（已自动备份并记录接入清单）`));
    }
    const hasCol = Boolean(connectResult?.short_id_collision_detected || revertPreview?.plan.short_id_collision_detected);
    const needKey = Boolean(connectResult?.needs_safe_storage_key_sync || revertPreview?.plan.needs_safe_storage_key_sync);
    if (hasCol || needKey) {
      card.append(D('zd',
        mk('span', 'zf', hasCol
          ? '检测到旧版短 ID 重叠，建议在 AGY Lab 重新保存模型并粘贴本地密钥。'
          : '请在 AGY Lab 模型连接中粘贴本地密钥以系统加密保存。'),
        mkCopyBtn(MB, '复制本地密钥', (b) => copySecretKey('local', b)),
      ));
    }

    const firstModel = cur.models[0] || 'gemini-2.5-pro', base = cur.local_base_url || DEFAULT_BASE;
    const guides: ReadonlyArray<readonly ['cherry' | 'chatbox' | 'openai', string, readonly string[]]> = [
      ['cherry', 'Cherry Studio 接入教程', [
        '1. 打开 Cherry Studio → 设置 → 模型服务 → 选择「OpenAI」兼容提供商。',
        `2. API 地址填：${base}`,
        '3. API 密钥点上方「复制本地密钥」后粘贴；模型填入上方任意可用模型名即可。',
      ]],
      ['chatbox', 'Chatbox 接入教程', [
        '1. 打开 Chatbox → 设置 → 模型提供方 → 选择「OpenAI API 兼容」。',
        `2. API 域名填：${base.replace(/\/v1$/, '')}，路径保持 /v1/chat/completions。`,
        '3. 密钥粘贴上方复制的「本地密钥」，即可直接对话。',
      ]],
      ['openai', '通用 OpenAI 兼容软件接入', [
        `1. Base URL：${base}`,
        '2. Authentication：Bearer + 上方复制的「本地密钥」。',
        `3. 推荐模型：${firstModel}（中继会自动适配上下文长度与工具调用格式）。`,
      ]],
    ];

    card.append(D('yv', ...guides.map(([gid, gTitle, gSteps]) => {
      const snippet = buildWebQuotaClientSnippet(gid, cur.local_base_url, firstModel);
      return E('details', 'z5',
        mk('summary', undefined, gTitle),
        D('jc',
          ...gSteps.map((s) => mk('div', 'zf', s)),
          mk('pre', 'code-box kg', snippet),
          mkRow(
            mkCopyBtn(CB, '一键复制配置', (b) => copyPlainText(snippet, b, `已复制 ${gTitle.replace('接入教程', '')} 配置片段，请顺手点「复制本地密钥」替换占位符`)),
            mkCopyBtn(MB, '复制本地密钥', (b) => copySecretKey('local', b)),
          ),
        ),
      );
    })));
    return card;
  };

  const renderRemoteSection = (cur: WebQuotaStatus): HTMLElement => {
    const toggle = mk('input', 'ios-switch');
    toggle.type = 'checkbox'; toggle.checked = cur.remote_enabled; toggle.disabled = busy();
    setAttr(toggle, 'aria-label', '允许远程设备访问网页额度');
    evOn(toggle, 'change', () => {
      if (!isTauriRuntime()) { toggle.checked = cur.remote_enabled; return toast('请在桌面端切换远程访问'); }
      const desired = toggle.checked;
      void runBusy('set-remote', async () => {
        const next = await ipc.webquotaSetRemote(desired);
        setStatus(next);
        toast(next.remote_enabled ? '已开启网页额度远程访问' : '已关闭网页额度远程访问');
      });
    });

    const visibleRemoteUrl = getVisibleRemoteUrl(cur);
    const remotePanel = D('yl', ...(cur.remote_enabled ? [
      visibleRemoteUrl
        ? D('zd', mk('code', 'q3', visibleRemoteUrl), mkCopyBtn(CP, '复制远程地址', (b) => runCopy(b, '预览模式暂不支持剪贴板写入', () => ipc.webquotaCopyRemoteUrl(), '完整远程接入地址（含专用密钥）已复制到剪贴板', '远程地址暂不可用，请确认稳连线路在线')))
        : mk('div', 'qv', '远程开关已打开，但当前未检测到 Tailscale 等可用非匿名稳连线路。'),
      mkRow(
        mkCopyBtn(CB, '复制专用密钥', (b) => copySecretKey('remote', b)),
        mkHoldRotateBtn('作废并重新生成', 750, '长按作废旧链接并重生成', 'remote', '远程专用密钥已作废并重新生成', busy()),
      ),
    ] : []));
    remotePanel.hidden = !cur.remote_enabled;

    return mkCard(
      SC,
      mkHead('globe', '远程访问（仅安全隧道）', E('label', 'zr', mkMeta(cur.remote_enabled ? '已开启' : '已关闭'), toggle)),
      mk('p', 'zl', '默认关闭。开启后可通过 Tailscale 等非匿名稳连线路把路径挂在现有安全端口下；匿名 Cloudflare 临时通道会自动拒绝访问。'),
      remotePanel,
    );
  };

  const render = () => {
    if (disposed) return;
    cleanupHoldHandlers();
    host.replaceChildren();

    const uiState = resolveWebQuotaUiState(status, loading, fetchError);
    host.dataset.wqState = uiState;

    const root = mk('div', 'kt');
    root.dataset.wqState = uiState;

    if (uiState === 'loading') {
      root.append(mkCard(SC, mk('div', WCT, '正在检查网页额度引擎…'), ...[0, 1, 2].map(() => mk('div', 'skeleton-line'))));
      host.append(root);
      return;
    }

    const banner = classifyWebQuotaBannerError(status, fetchError);
    if (banner) root.append(renderErrorBanner(banner));

    const cur = status ?? createEmptyWebQuotaStatus();

    if (uiState === 'empty') {
      root.append(
        mkCard(
          `${SC} wq-empty-hero`,
          mkHead('gemini', '用你自己的 Gemini 网页额度', mkPill('idle', '未启用'), 16, 'wq-brand-ico'),
          mk('p', 'zl', '免额外买 API Key，把浏览器里已登录的 Gemini 网页额度转成本地 OpenAI 兼容接口，直接接进 Antigravity、Cherry Studio 或 Chatbox。'),
        ),
        envShieldHost,
        delegateHost,
        renderWizardSection(cur, true),
      );
      host.append(root);
      return;
    }

    root.append(renderOverviewCard(cur), delegateHost, envShieldHost);
    const grid = mk('div', 'yi');
    grid.append(renderWizardSection(cur, cur.accounts.length === 0 || !cur.enabled), renderAccountsAndModels(cur));
    root.append(grid, renderClientIntegration(cur), renderRemoteSection(cur));
    host.append(root);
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
      void envShieldCtrl.refresh(true);
      void refreshDelegate(true);
      if (!(silent && isEnvEditing())) render();
    } catch (err) {
      if (disposed) return;
      loading = false;
      fetchError = formatIpcError(err);
      void refreshDelegate(true);
      if (!(silent && isEnvEditing())) render();
    }
  }

  renderDelegateCard();
  render();

  return {
    refresh,
    dispose: () => {
      disposed = true;
      cleanupHoldHandlers();
      envShieldCtrl.dispose();
      host.replaceChildren();
    },
  };
}
