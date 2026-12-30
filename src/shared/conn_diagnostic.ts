// Adapted from rein1t/agy-agent-team (MIT)
// Safe structured connection diagnostics ("current bottleneck + 1 primary fix") and retry copy helpers.

export type ConnDiagnosticCategory =
  | 'cli_unavailable'
  | 'timeout'
  | 'blocked'
  | 'dns'
  | 'proxy'
  | 'tls'
  | 'credentials'
  | 'http'
  | 'json'
  | 'network'
  | 'request'
  | 'backoff'
  | 'download'
  | 'circuit_open'
  | 'general';

export type ConnDiagnosticActionKind =
  | 'enable'
  | 'retry_refresh'
  | 'open_gemini'
  | 'open_extension_dir'
  | 'open_net_diag';

export interface ConnDiagnosticAction {
  kind: ConnDiagnosticActionKind;
  label: string;
}

export interface ConnDiagnosticResult {
  category: ConnDiagnosticCategory;
  kind: 'no_proxy' | 'not_logged_in' | 'download_failed' | 'backoff' | 'general';
  title: string;
  detail: string | null;
  rawDetail: string | null;
  primaryAction: ConnDiagnosticAction;
  secondaryAction?: ConnDiagnosticAction;
}

export interface ConnDiagnosticInput {
  rawError?: string | null;
  cleanMessage?: string | null;
  cleanDetail?: string | null;
  proxyOk?: boolean;
  isBackoff?: boolean;
  retrySecs?: number;
  missingAccount?: boolean;
  fetchError?: boolean;
  payload?: Record<string, unknown> | null;
}

class ConnectionDiagnosticError extends Error {
  readonly feedback: string;
  constructor(feedback: string) {
    super('Connection diagnostic probe failed.');
    this.feedback = feedback;
  }
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function safeHttpCode(value: unknown): number | null {
  return typeof value === 'number' && Number.isInteger(value) && value >= 300 && value <= 599
    ? value
    : null;
}

function diagnosticCategoryText(category: unknown, httpStatus: unknown): string | undefined {
  switch (category) {
    case 'cli_unavailable':
      return '本机引擎组件暂不可用';
    case 'timeout':
      return '连接上游超时无响应';
    case 'blocked':
      return '请求被本机安全策略拦截';
    case 'dns':
      return '域名解析失败，请检查网络或代理';
    case 'proxy':
      return '本地代理端口未连通';
    case 'tls':
      return '安全证书握手失败';
    case 'credentials':
      return '登录状态或本地凭证已失效';
    case 'http': {
      const code = safeHttpCode(httpStatus);
      return code !== null ? `上游服务返回异常状态 HTTP ${code}` : '上游服务返回异常响应';
    }
    case 'json':
      return '返回数据格式无法识别';
    case 'network':
      return '网络连接中断';
    case 'request':
      return '请求参数校验未通过';
    default:
      return undefined;
  }
}

/** Read a safe diagnostic error from an untrusted structured error envelope. */
export function readConnectionDiagnosticError(payload: Record<string, unknown> | null): Error | undefined {
  const err = asRecord(payload?.error);
  if (err?.code !== 'TEAM_PROVIDER_REQUEST_FAILED') return undefined;
  const details = asRecord(err.details);
  const msg = diagnosticCategoryText(details?.category, details?.http_status);
  return msg === undefined ? undefined : new ConnectionDiagnosticError(msg);
}

export function connectionDiagnosticFeedback(error: unknown): string | undefined {
  return error instanceof ConnectionDiagnosticError ? error.feedback : undefined;
}

const ACT_NET_DIAG: ConnDiagnosticAction = { kind: 'open_net_diag', label: '网络自诊' };
const ACT_OPEN_GEMINI: ConnDiagnosticAction = { kind: 'open_gemini', label: '去登录 Gemini' };
const ACT_OPEN_EXT: ConnDiagnosticAction = { kind: 'open_extension_dir', label: '打开扩展目录' };
const ACT_RETRY_ENABLE: ConnDiagnosticAction = { kind: 'enable', label: '重试' };
const ACT_RETRY_NOW: ConnDiagnosticAction = { kind: 'enable', label: '立即重试' };
const ACT_RECHECK_NET: ConnDiagnosticAction = { kind: 'enable', label: '重新检测' };
const ACT_REDOWNLOAD: ConnDiagnosticAction = { kind: 'enable', label: '重新下载' };
const ACT_RETRY_REFRESH: ConnDiagnosticAction = { kind: 'retry_refresh', label: '重试' };

/** Map raw web-quota errors into a plain "current bottleneck + 1 primary fix" card model. */
export function diagnoseWebQuotaConnection(input: ConnDiagnosticInput): ConnDiagnosticResult | null {
  const raw = (input.rawError ?? '').trim();
  const detailFallback = input.cleanDetail ?? (raw || null);

  // Structured payload check (adapted from agy-agent-team connection-diagnostic.ts)
  const structuredErr = asRecord(input.payload?.error);
  if (structuredErr) {
    const details = asRecord(structuredErr.details);
    const cat = typeof details?.category === 'string' ? details.category : '';
    const msg = diagnosticCategoryText(cat, details?.http_status);
    if (msg) {
      if (cat === 'credentials') {
        return {
          category: 'credentials',
          kind: 'not_logged_in',
          title: msg,
          detail: '请重新确认浏览器已登录并开启扩展同步。',
          rawDetail: detailFallback,
          primaryAction: ACT_OPEN_GEMINI,
          secondaryAction: ACT_OPEN_EXT,
        };
      }
      if (cat === 'proxy' || cat === 'dns' || cat === 'tls' || cat === 'network' || cat === 'blocked') {
        return {
          category: cat as ConnDiagnosticCategory,
          kind: 'no_proxy',
          title: msg,
          detail: '请先运行网络自诊确认代理与本地连通状态。',
          rawDetail: detailFallback,
          primaryAction: ACT_NET_DIAG,
          secondaryAction: ACT_RETRY_NOW,
        };
      }
      return {
        category: (cat || 'general') as ConnDiagnosticCategory,
        kind: 'general',
        title: msg,
        detail: '可直接重试一次；若反复失败请运行网络自诊。',
        rawDetail: detailFallback,
        primaryAction: ACT_RETRY_NOW,
        secondaryAction: ACT_NET_DIAG,
      };
    }
  }

  if (input.proxyOk === false) {
    return {
      category: 'proxy',
      kind: 'no_proxy',
      title: '需要能访问 gemini.google.com 的网络环境',
      detail: '未检测到可用网络代理，引擎暂时无法连接上游服务。',
      rawDetail: raw || null,
      primaryAction: ACT_NET_DIAG,
      secondaryAction: ACT_RECHECK_NET,
    };
  }

  if (input.isBackoff) {
    const secs = typeof input.retrySecs === 'number' && Number.isFinite(input.retrySecs) ? Math.max(1, Math.round(input.retrySecs)) : 10;
    return {
      category: 'backoff',
      kind: 'backoff',
      title: `引擎暂时冷却中（约 ${secs} 秒后自动重连）`,
      detail: input.cleanMessage || '网关进程连续异常退出，正在保护性退避冷却。',
      rawDetail: detailFallback,
      primaryAction: ACT_RETRY_NOW,
      secondaryAction: ACT_NET_DIAG,
    };
  }

  if (raw && /登录|session|unauthorized|未登录|没有谷歌登录|cookie|凭证/i.test(raw)) {
    return {
      category: 'credentials',
      kind: 'not_logged_in',
      title: '请在浏览器登录 gemini.google.com',
      detail: '尚未同步到有效的网页登录态，请在扩展中开启同步。',
      rawDetail: input.cleanDetail ?? null,
      primaryAction: ACT_OPEN_GEMINI,
      secondaryAction: ACT_OPEN_EXT,
    };
  }

  if (raw && /下载|sha-256|sha256|release|download|github|checksum/i.test(raw)) {
    return {
      category: 'download',
      kind: 'download_failed',
      title: '网页额度引擎下载或校验失败',
      detail: input.cleanMessage || '请检查网络或代理后重新下载引擎。',
      rawDetail: detailFallback,
      primaryAction: ACT_REDOWNLOAD,
      secondaryAction: ACT_NET_DIAG,
    };
  }

  if (raw && /timeout|timed?\s*out|超时/i.test(raw)) {
    return {
      category: 'timeout',
      kind: 'general',
      title: '连接上游超时无响应',
      detail: '请检查网络是否稳定后立即重试一次。',
      rawDetail: detailFallback,
      primaryAction: ACT_RETRY_NOW,
      secondaryAction: ACT_NET_DIAG,
    };
  }

  if (raw && /dns|resolve|enotfound|解析/i.test(raw)) {
    return {
      category: 'dns',
      kind: 'no_proxy',
      title: '域名解析异常',
      detail: '无法解析目标域名，请先排查代理或 DNS 配置。',
      rawDetail: detailFallback,
      primaryAction: ACT_NET_DIAG,
      secondaryAction: ACT_RETRY_ENABLE,
    };
  }

  if (raw && /tls|ssl|cert|certificate|证书/i.test(raw)) {
    return {
      category: 'tls',
      kind: 'no_proxy',
      title: '安全证书校验失败',
      detail: 'HTTPS 握手未通过，请排查系统时间或代理证书配置。',
      rawDetail: detailFallback,
      primaryAction: ACT_NET_DIAG,
      secondaryAction: ACT_RETRY_ENABLE,
    };
  }

  if (raw && /proxy|local_proxy_unreachable|代理/i.test(raw)) {
    return {
      category: 'proxy',
      kind: 'no_proxy',
      title: '需要能访问 gemini.google.com 的网络环境',
      detail: '本地代理端口不可达或上游请求超时，请检查代理软件状态。',
      rawDetail: detailFallback,
      primaryAction: ACT_NET_DIAG,
      secondaryAction: ACT_RETRY_ENABLE,
    };
  }

  if (raw) {
    return {
      category: 'general',
      kind: 'general',
      title: input.cleanMessage || '网页额度服务遇到异常',
      detail: input.cleanDetail ?? null,
      rawDetail: input.cleanDetail ?? null,
      primaryAction: input.fetchError ? ACT_RETRY_REFRESH : ACT_RETRY_ENABLE,
      secondaryAction: ACT_NET_DIAG,
    };
  }

  if (input.missingAccount) {
    return {
      category: 'credentials',
      kind: 'not_logged_in',
      title: '请在浏览器登录 gemini.google.com',
      detail: '引擎已启动，但尚未同步到已登录的 Google 账号。请完成向导第 2 步。',
      rawDetail: null,
      primaryAction: ACT_OPEN_GEMINI,
      secondaryAction: ACT_OPEN_EXT,
    };
  }

  return null;
}

// Retry & circuit-breaker copy helpers (adapted from agy-agent-team retry-copy.ts)
export function delegateRetrySectionTitle(): string {
  return '熔断保护已触发';
}

export function delegateCircuitNotice(consecutiveFailures: number): string {
  const count = Math.max(1, Math.round(consecutiveFailures));
  return `后台任务已连续失败 ${count} 次，系统已暂停派活防止空耗。恢复前请先确认网页额度在线。`;
}

export function delegateResetAcceptedMessage(): string {
  return '已恢复异步派活熔断状态，可继续提交新任务';
}

export function delegateCancelRejectedMessage(reason?: string | null): string {
  const cleaned = typeof reason === 'string' ? reason.trim() : '';
  return cleaned || '取消任务未生效，请刷新列表后确认当前状态';
}
