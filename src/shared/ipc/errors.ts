const ERR_MAP: ReadonlyArray<readonly [RegExp, string]> = [
  [/FeatureUnavailable/i, '当前为 Lite 精简版，未内置此模块，请下载 Full 开箱版使用'],
  [/tokscale[\s\S]*(?:timed out|timeout)|(?:本地|历史|用量)?扫描[\s\S]*(?:timed out|timeout)/i, '本机 AI 历史扫描超时（日志体量较大），与网络无关'],
  [/econnrefused|10061|connection refused/i, '连不上目标软件，请先确认程序已打开'],
  [/getaddrinfo|eai_again|enotfound/i, '域名解析失败，请检查网络连接或代理设置'],
  [/econnreset|connection reset/i, '网络半路断开了，请稍后重试'],
  [/\b401\b|unauthorized/i, '连接密码不对或已过期，请重新复制最新地址'],
  [/\b403\b|forbidden/i, '没有访问权限或触发了安全拦截'],
  [/\b404\b|not found/i, '找不到这个地址，请检查链接是否完整'],
  [/\b429\b|rate limit|too many requests/i, '请求太频繁被暂时限流，请等几分钟再试'],
  [/\b50[023]\b|bad gateway|service unavailable/i, '对方服务暂时没响应，请稍后再试'],
  [/timed out|timeout/i, '连接超时，请检查网络或代理设置'],
  [/os error 10048|address already in use/i, '端口被其他软件占用了，换个端口或关闭重复进程'],
];

function unwrapErrorText(e: unknown): string {
  if (typeof e === 'string') return e;
  if (e instanceof Error) return e.message;
  if (e && typeof e === 'object') {
    const vals = Object.values(e).filter(
      (v): v is string => typeof v === 'string' && v.trim().length > 0,
    );
    return vals.length > 0 ? vals.join('：') : String(e);
  }
  return String(e);
}

export function extractErrorParts(e: unknown): { message: string; detail: string | null } {
  const raw = unwrapErrorText(e).trim();
  if (!raw) return { message: '操作没有成功，请重试', detail: null };
  const idx = raw.indexOf('\n[技术详情]');
  const head = (idx >= 0 ? raw.slice(0, idx) : raw).trim();
  const tail = idx >= 0 ? raw.slice(idx + 7).trim() : '';
  if (idx >= 0) {
    return { message: head || '操作没有成功，请重试', detail: tail || null };
  }
  for (const [re, msg] of ERR_MAP) {
    if (re.test(raw)) {
      return { message: msg, detail: tail || (head !== msg ? raw : null) };
    }
  }
  const hasZh = /[\u4e00-\u9fff]/.test(head);
  const looksTech =
    /\b(error|failed|exception|http\s*\d{3}|os error|eof|dns|tls|ssl|getaddrinfo|eai_again|enotfound|econnreset|etimedout|epipe|connection\s+(?:reset|refused|aborted|closed)|broken\s+pipe|socket\s+hang\s+up)\b|(?:返回|状态|错误|异常|码|status|code)\s*[:：(（]?\s*[45]\d{2}\b|\([45]\d{2}\)/i.test(head);
  if (!hasZh || looksTech) {
    return {
      message: '操作没有成功，请重试或展开下方“技术详情”查看原因',
      detail: raw,
    };
  }
  return { message: head, detail: null };
}

export function formatIpcError(e: unknown): string {
  return extractErrorParts(e).message;
}

export class FeatureUnavailableError extends Error {
  readonly code = 'FeatureUnavailable';
  readonly feature: 'agent-rules' | 'multi-instance';

  constructor(feature: 'agent-rules' | 'multi-instance', message: string) {
    super(message);
    this.name = 'FeatureUnavailableError';
    this.feature = feature;
  }
}

export function createFeatureUnavailableError(
  feature: 'agent-rules' | 'multi-instance',
): FeatureUnavailableError {
  const label = feature === 'agent-rules' ? '规则与提示词中心' : '客户端多开管理器';
  return new FeatureUnavailableError(
    feature,
    `FeatureUnavailable: 当前为 Lite 精简版，未内置「${label}」，请下载 Full 开箱版使用`,
  );
}

export function isFeatureUnavailableError(err: unknown): err is FeatureUnavailableError {
  if (err instanceof FeatureUnavailableError) return true;
  if (err && typeof err === 'object' && 'code' in err && (err as { code?: unknown }).code === 'FeatureUnavailable') {
    return true;
  }
  return typeof err === 'string' && err.includes('FeatureUnavailable');
}

export type RecoveryActionKind =
  | 'fast_scan_30d'
  | 'clear_scan_cache'
  | 'retry_scan'
  | 'retry_limit'
  | 'mute_limit_provider'
  | 'open_hub_wizard'
  | 'open_limit_config'
  | 'open_net_diag'
  | 'retry_request';

export type ActionableErrorCategory =
  | 'local_scan_timeout'
  | 'limit_probe_failed'
  | 'tunnel_error'
  | 'auth_failed'
  | 'quota_exhausted'
  | 'network_timeout'
  | 'unknown';

export interface RecoveryActionItem {
  kind: RecoveryActionKind;
  label: string;
  primary?: boolean;
}

export interface ActionableErrorHint {
  category: ActionableErrorCategory;
  title: string;
  detail: string | null;
  isNetworkIssue: boolean;
  actions: RecoveryActionItem[];
}

const ACT_FAST: RecoveryActionItem = { kind: 'fast_scan_30d', label: '极速近30天扫描', primary: true };
const ACT_CLEAR: RecoveryActionItem = { kind: 'clear_scan_cache', label: '清理扫描缓存' };
const ACT_RETRY_SCAN: RecoveryActionItem = { kind: 'retry_scan', label: '重试' };
const ACT_RETRY_LIMIT: RecoveryActionItem = { kind: 'retry_limit', label: '重测额度', primary: true };
const ACT_MUTE_LIMIT: RecoveryActionItem = { kind: 'mute_limit_provider', label: '暂不提醒' };
const ACT_WIZARD: RecoveryActionItem = { kind: 'open_hub_wizard', label: '打开连接向导', primary: true };
const ACT_DIAG: RecoveryActionItem = { kind: 'open_net_diag', label: '网络自诊' };
const ACT_RETRY: RecoveryActionItem = { kind: 'retry_request', label: '重试', primary: true };

export function classifyActionableError(
  raw: unknown,
  context?: 'scan' | 'limits' | 'tunnel' | 'fingerprint',
): ActionableErrorHint {
  const rawText = unwrapErrorText(raw).trim();
  const parts = extractErrorParts(raw);
  const mk = (
    category: ActionableErrorCategory,
    title: string,
    isNetworkIssue: boolean,
    actions: RecoveryActionItem[],
    detail: string | null = parts.detail,
  ): ActionableErrorHint => ({ category, title, detail, isNetworkIssue, actions });

  if (
    (/tokscale/i.test(rawText) && /timed out|timeout|超时/i.test(rawText)) ||
    (context === 'scan' && /timed out|timeout|超时|日志体量|扫描超时/i.test(rawText))
  ) {
    const rawDetail =
      parts.detail && parts.detail !== rawText ? `${parts.detail}；${rawText}` : (parts.detail || rawText);
    const cleanedDetail = rawDetail.replace(/网络或代理/g, '本地扫描');
    return mk(
      'local_scan_timeout',
      '本机 AI 历史扫描超时（日志体量较大），与网络无关',
      false,
      [ACT_FAST, ACT_CLEAR, ACT_RETRY_SCAN],
      '本机 AI 历史记录体积很大（例如 Antigravity 会话目录过大），扫描耗尽了超时预算，与网络无关' +
        (cleanedDetail ? `（原始信息：${cleanedDetail}）` : ''),
    );
  }
  if (/\b429\b|rate limit|too many requests|insufficient_quota|quota.*exceeded|额度不足|余额不足|限流/i.test(rawText)) {
    return mk('quota_exhausted', parts.message || '请求过于频繁或当前余额/额度不足，请稍后再试', false, [
      { kind: 'retry_request', label: '稍后重试', primary: true },
    ]);
  }
  if (/\b401\b|\b403\b|unauthorized|forbidden|invalid.*key|连接密码|凭据无效|鉴权|认证失败/i.test(rawText)) {
    const acts =
      context === 'limits'
        ? [{ kind: 'open_limit_config' as const, label: '配置凭据', primary: true }, { kind: 'retry_limit' as const, label: '重测额度' }, ACT_MUTE_LIMIT]
        : context === 'tunnel'
          ? [ACT_WIZARD]
          : [ACT_RETRY];
    return mk('auth_failed', parts.message || '连接密码或登录凭据无效，请更新后重试', false, acts);
  }
  if (context === 'limits') {
    const isTo = /timed out|timeout|超时/i.test(rawText);
    return mk(
      'limit_probe_failed',
      isTo ? '该套餐额度探测超时（接口响应较慢），不影响本机用量统计' : parts.message || '该套餐额度暂时探测失败，不影响本机用量统计',
      isTo || /econn|dns|enotfound|eai_again|socket|50[023]/i.test(rawText),
      [ACT_RETRY_LIMIT, ACT_MUTE_LIMIT],
    );
  }
  if (context === 'tunnel' || /tunnel|ngrok|cloudflare|cloudflared|tailscale|frpc|bore|隧道/i.test(rawText)) {
    return mk('tunnel_error', parts.message || '远端连接线路异常，建议打开连接向导或切换线路', true, [ACT_WIZARD, ACT_DIAG]);
  }
  if (/timed out|timeout|econnrefused|econnreset|getaddrinfo|eai_again|enotfound|socket|tls|ssl|\b50[0234]\b/i.test(rawText)) {
    return mk('network_timeout', parts.message || '网络连接超时或目标服务未响应，请检查网络或代理设置', true, [
      { kind: 'open_net_diag', label: '网络自诊', primary: true },
      { kind: 'retry_request', label: '重试' },
    ]);
  }
  return mk(
    'unknown',
    parts.message || '操作没有成功，请重试',
    false,
    context === 'scan' ? [{ kind: 'retry_scan', label: '重试', primary: true }, ACT_CLEAR] : [ACT_RETRY],
  );
}
