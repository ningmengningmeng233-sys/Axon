// 宽窗规则与提示词中心（按需懒加载，适配 1140×760 与最小 780×540）。
// 严守 P0-07（无统计可打开、切页不回跳、统计刷新禁覆盖编辑器、关闭前草稿冲刷 ACK + IME 保护 + 20s 隐藏恢复）
// 与 DESIGN.md（de-ai-ui + impeccable Operate 模式）。
import { HAS_FEAT_MULTI_INSTANCE } from '../shared/channel.ts';
import { createDiffView, type DiffViewHandle } from '../shared/diff_view.ts';
import { domBtn, domEl, setAttr } from '../shared/format.ts';
import {
  extractErrorParts,
  formatIpcError,
  ipc,
  isFeatureUnavailableError,
  isTauriRuntime,
  type AgentRuleBackupItemDto,
  type AgentRuleCommitResultDto,
  type AgentRuleDraftCloseAckReq,
  type AgentRuleDraftCloseAckResp,
  type AgentRuleDraftSyncAckDto,
  type AgentRuleDraftSyncReq,
  type AgentRuleLoadStatus,
  type AgentRulePlanAction,
  type AgentRulePresetDirDto,
  type AgentRulePresetMetaDto,
  type AgentRulePreviewPlanDto,
  type AgentRuleReadTargetDto,
  type AgentRuleScanHitDto,
  type AgentRuleScope,
  type AgentRulesStateDto,
  type AgentRuleTargetDto,
  type DashboardCloseCheckPayload,
  type DashboardRulesNavHintDto,
  type MultiInstanceSummaryDto,
} from '../shared/ipc.ts';
import { animateSection } from '../shared/motion.ts';
import {
  renderSafePlainText,
  scanInvisibleUnicode,
  utf8ByteLength,
  type InvisibleUnicodeHit,
} from '../shared/safe_text.ts';

export interface AgentRulesViewOptions {
  showToast: (msg: string) => void;
}

export interface AgentRulesController {
  setViewActive: (active: boolean) => void;
  consumeNavHint: () => Promise<void>;
  applyNavHint: (hint: DashboardRulesNavHintDto) => Promise<void>;
  handleCloseCheck: (payload: DashboardCloseCheckPayload) => Promise<void>;
  onWindowReopen: () => Promise<void>;
  dispose: () => void;
}

export interface DraftSyncTransport {
  syncDraft: (req: AgentRuleDraftSyncReq) => Promise<AgentRuleDraftSyncAckDto>;
  closeAck: (req: AgentRuleDraftCloseAckReq) => Promise<AgentRuleDraftCloseAckResp>;
  clearDraft: (req: { session_id: string; version: number }) => Promise<boolean>;
}

export type DraftSyncState = 'idle' | 'pending' | 'syncing' | 'synced' | 'error';

export interface ExternalDriftCheckResult {
  drifted: boolean;
  planInvalidated: boolean;
  draftContent: string;
  diskContent: string;
  diskSha256: string | null;
}

export interface CloseCheckOutcome {
  allowed: boolean;
  reason: string;
  ackVersion: number;
}

/**
 * 规则编辑草稿防丢状态机（单调版本、过期回执拦截、IME 组字保护、关闭前冲刷 ACK、外改双保留）。
 * 纯 TypeScript、零构造函数参数属性，供 UI 与单元测试直接共用。
 */
export class DraftSessionManager {
  sessionId: string;
  targetKey: string;
  content: string;
  baseSha256: string | null;
  version: number;
  lastAckVersion: number;
  dirty: boolean;
  imeComposing: boolean;
  persistEnabled: boolean;
  activePlanId: string | null;
  syncState: DraftSyncState;
  lastError: string | null;
  private transport: DraftSyncTransport;
  private debounceMs: number;
  private debounceTimer: ReturnType<typeof setTimeout> | null;
  private onStateChange: (() => void) | null;

  constructor(
    transport: DraftSyncTransport,
    opts?: {
      sessionId?: string;
      debounceMs?: number;
      onStateChange?: () => void;
    },
  ) {
    this.transport = transport;
    this.sessionId = opts?.sessionId ?? `rules-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    this.targetKey = '';
    this.content = '';
    this.baseSha256 = null;
    this.version = 0;
    this.lastAckVersion = 0;
    this.dirty = false;
    this.imeComposing = false;
    this.persistEnabled = false;
    this.activePlanId = null;
    this.syncState = 'idle';
    this.lastError = null;
    this.debounceMs = opts?.debounceMs ?? 320;
    this.debounceTimer = null;
    this.onStateChange = opts?.onStateChange ?? null;
  }

  private emit(): void {
    this.onStateChange?.();
  }

  private clearTimer(): void {
    if (this.debounceTimer !== null) {
      clearTimeout(this.debounceTimer);
      this.debounceTimer = null;
    }
  }

  openTarget(targetKey: string, initialContent: string, baseSha256: string | null): void {
    this.clearTimer();
    this.targetKey = targetKey;
    this.content = initialContent;
    this.baseSha256 = baseSha256;
    this.dirty = false;
    this.activePlanId = null;
    this.syncState = 'idle';
    this.lastError = null;
    this.emit();
    // 裁决 6 第 1 条：进入可编辑态先建立后端会话登记，确保任意首字符或 IME 组字关闭必走 close-check
    void this.registerSession();
  }

  private async registerSession(): Promise<void> {
    if (!this.targetKey) return;
    const reqVersion = this.version;
    try {
      const ack = await this.transport.syncDraft({
        session_id: this.sessionId,
        target_key: this.targetKey,
        version: reqVersion,
        content: this.content,
        dirty: this.dirty,
        ime_composing: this.imeComposing,
        persist_enabled: this.persistEnabled,
      });
      this.applySyncAck(ack);
    } catch {
      // 会话预登记失败不覆盖用户当前编辑，后续首次键入/关窗握手仍会重同步
    }
  }

  restoreFromBackendDraft(
    sessionId: string,
    targetKey: string,
    version: number,
    content: string,
    dirty: boolean,
    persistEnabled: boolean,
    baseSha256: string | null,
  ): void {
    this.clearTimer();
    this.sessionId = sessionId || this.sessionId;
    this.targetKey = targetKey;
    this.version = Math.max(this.version, version);
    this.lastAckVersion = Math.max(this.lastAckVersion, version);
    this.content = content;
    this.dirty = dirty;
    this.persistEnabled = persistEnabled;
    this.baseSha256 = baseSha256;
    this.activePlanId = null;
    this.syncState = dirty ? 'synced' : 'idle';
    this.lastError = null;
    this.emit();
  }

  setActivePlanId(planId: string | null): void {
    this.activePlanId = planId;
    this.emit();
  }

  setImeComposing(composing: boolean): void {
    const prev = this.imeComposing;
    this.imeComposing = composing;
    this.emit();
    // 裁决 6：进入 IME 组字态立即零延迟通知后端置保护，防首次组字未上屏即关窗丢稿
    if (composing && !prev && this.targetKey) {
      void this.flushNow();
    }
  }

  onEdit(nextContent: string): number {
    const wasDirty = this.dirty;
    this.version += 1;
    this.content = nextContent;
    this.dirty = true;
    this.activePlanId = null;
    this.syncState = 'pending';
    this.lastError = null;
    this.emit();
    // 裁决 6：clean -> dirty 首次跃迁立即零延迟同步，消除 320ms 防抖窗口内关窗丢稿竞态
    if (!wasDirty && this.targetKey) {
      void this.flushNow();
    } else {
      this.scheduleSync();
    }
    return this.version;
  }

  setPersistEnabled(enabled: boolean): void {
    this.persistEnabled = enabled;
    this.emit();
    if (this.dirty || this.targetKey) {
      void this.flushNow();
    }
  }

  private scheduleSync(): void {
    this.clearTimer();
    const targetVer = this.version;
    this.debounceTimer = setTimeout(() => {
      this.debounceTimer = null;
      if (this.version !== targetVer) return;
      void this.flushNow();
    }, this.debounceMs);
  }

  /** 应用后端回执：严格拒绝旧会话与旧版本回执，绝不覆盖更新的编辑态。 */
  applySyncAck(ack: AgentRuleDraftSyncAckDto): boolean {
    if (ack.session_id !== this.sessionId) return false;
    if (ack.ack_version < this.lastAckVersion) return false;
    if (!ack.accepted) {
      this.syncState = 'error';
      this.emit();
      return false;
    }
    this.lastAckVersion = ack.ack_version;
    if (this.lastAckVersion >= this.version) {
      this.syncState = this.dirty ? 'synced' : 'idle';
      this.lastError = null;
    } else {
      // 回执对应旧版本，仍有更新的未确认编辑，保持 pending + dirty
      this.syncState = 'pending';
    }
    this.emit();
    return true;
  }

  async flushNow(): Promise<AgentRuleDraftSyncAckDto | null> {
    this.clearTimer();
    if (!this.targetKey) return null;
    const reqVersion = this.version;
    this.syncState = 'syncing';
    this.emit();
    try {
      const ack = await this.transport.syncDraft({
        session_id: this.sessionId,
        target_key: this.targetKey,
        version: reqVersion,
        content: this.content,
        dirty: this.dirty,
        ime_composing: this.imeComposing,
        persist_enabled: this.persistEnabled,
      });
      this.applySyncAck(ack);
      return ack;
    } catch (err) {
      this.syncState = 'error';
      this.lastError = formatIpcError(err);
      this.emit();
      return null;
    }
  }

  /**
   * 响应 dashboard://close-check：
   * 1) IME 组字中直接拒绝隐藏；
   * 2) 脏稿立即冲刷同步并核对版本号 >= 当前版本；
   * 3) 任何失败均回执 allow_hide: false 保窗不丢稿。
   */
  async handleCloseCheck(closeReqId: string): Promise<CloseCheckOutcome> {
    if (this.imeComposing) {
      const reason = 'ime_composing';
      try {
        await this.transport.closeAck({
          close_req_id: closeReqId,
          session_id: this.sessionId,
          ack_version: this.lastAckVersion,
          allow_hide: false,
          reason,
        });
      } catch {}
      return { allowed: false, reason, ackVersion: this.lastAckVersion };
    }

    if (!this.dirty) {
      try {
        await this.transport.closeAck({
          close_req_id: closeReqId,
          session_id: this.sessionId,
          ack_version: this.lastAckVersion,
          allow_hide: true,
          reason: 'clean',
        });
      } catch {}
      return { allowed: true, reason: 'clean', ackVersion: this.lastAckVersion };
    }

    const ack = await this.flushNow();
    const ok = Boolean(ack && ack.accepted && ack.ack_version >= this.version && this.lastAckVersion >= this.version);
    const ackVer = ok ? this.lastAckVersion : this.lastAckVersion;
    try {
      await this.transport.closeAck({
        close_req_id: closeReqId,
        session_id: this.sessionId,
        ack_version: ackVer,
        allow_hide: ok,
        reason: ok ? 'flushed' : 'sync_failed',
      });
    } catch {
      return { allowed: false, reason: 'ack_failed', ackVersion: ackVer };
    }
    return { allowed: ok, reason: ok ? 'flushed' : 'sync_failed', ackVersion: ackVer };
  }

  /** 窗口重开或重查磁盘：强制废止旧 planId；若外部已改且当前有未保存草稿，保留双方文本。 */
  checkExternalDrift(diskSha256: string | null, diskContent: string): ExternalDriftCheckResult {
    const hadPlan = this.activePlanId !== null;
    this.activePlanId = null;
    const drifted = this.dirty && this.baseSha256 !== null && diskSha256 !== this.baseSha256;
    if (!this.dirty && diskSha256 !== this.baseSha256) {
      this.content = diskContent;
      this.baseSha256 = diskSha256;
    }
    this.emit();
    return {
      drifted,
      planInvalidated: hadPlan,
      draftContent: this.content,
      diskContent,
      diskSha256,
    };
  }

  async markApplied(newSha256: string | null, appliedContent: string): Promise<void> {
    this.clearTimer();
    const ver = this.version;
    this.baseSha256 = newSha256;
    this.content = appliedContent;
    this.dirty = false;
    this.activePlanId = null;
    this.syncState = 'idle';
    this.lastError = null;
    this.emit();
    try {
      await this.transport.clearDraft({ session_id: this.sessionId, version: ver });
    } catch {}
  }

  async discardDraft(diskContent: string, diskSha256: string | null): Promise<void> {
    this.clearTimer();
    const ver = this.version;
    this.content = diskContent;
    this.baseSha256 = diskSha256;
    this.dirty = false;
    this.activePlanId = null;
    this.syncState = 'idle';
    this.lastError = null;
    this.emit();
    try {
      await this.transport.clearDraft({ session_id: this.sessionId, version: ver });
    } catch {}
  }

  dispose(): void {
    this.clearTimer();
  }
}

export function formatBytesReadable(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

export function computeBudgetPct(byteLen: number, softBudgetBytes: number): number {
  if (softBudgetBytes <= 0) return 0;
  return Math.min(100, Math.round((byteLen / softBudgetBytes) * 100));
}

const SCOPE_LABELS: Readonly<Record<AgentRuleScope | 'all', string>> = {
  all: '全部',
  global: '全局',
  workspace: '工作区',
  instance: '多开实例',
  custom: '自定义',
};

const LOAD_STATUS_META: Readonly<Record<AgentRuleLoadStatus, readonly [string, 'ok' | 'info' | 'warn' | 'idle']>> = {
  written: ['已写入', 'ok'],
  expected_load: ['预计加载', 'info'],
  possibly_shadowed: ['可能被遮蔽', 'warn'],
  unverified: ['未实机验证', 'idle'],
  missing: ['尚未创建', 'idle'],
};

const BLOCK_STATUS_LABEL: Readonly<Record<string, string>> = {
  none: '无托管区块',
  clean: '托管区块完整',
  corrupted: '托管区块损坏',
  nested: '检测到嵌套标记',
  missing_end: '缺少结束标记',
  missing_begin: '缺少起始标记',
  drifted: '托管区块已被外部修改',
};

export function createAgentRulesController(
  host: HTMLElement,
  opts: AgentRulesViewOptions,
): AgentRulesController {
  let disposed = false;
  let initialized = false;
  let loading = false;
  let errorBox: { message: string; detail: string | null; liteBlocked?: boolean } | null = null;

  let rulesState: AgentRulesStateDto | null = null;
  let instanceSummaries: MultiInstanceSummaryDto[] = [];
  let selectedTargetId: string | null = null;
  let checkedTargetIds = new Set<string>();
  let currentRead: AgentRuleReadTargetDto | null = null;

  let scopeFilter: AgentRuleScope | 'all' = 'all';
  let searchQuery = '';
  let syncAction: AgentRulePlanAction = 'sync_managed';
  let auxTab: 'presets' | 'backups' = 'presets';

  let activePreview: AgentRulePreviewPlanDto | null = null;
  let activeDiffHandle: DiffViewHandle | null = null;
  let commitResult: AgentRuleCommitResultDto | null = null;
  let externalDrift: ExternalDriftCheckResult | null = null;
  let imeBlockNotice: string | null = null;

  let backups: AgentRuleBackupItemDto[] = [];
  let presetPreviewText: { preset: AgentRulePresetMetaDto; content: string; page: number; totalPages: number } | null = null;

  // 自定义路径与扫描折叠区
  let customPanelOpen = false;
  let scanPanelOpen = false;
  let scanningId: string | null = null;
  let scanHits: AgentRuleScanHitDto[] = [];
  let scanMetaText = '';

  // 手动冲突修复起止字节
  let repairStartText = '';
  let repairEndText = '';

  // 持久 DOM 引用（编辑输入时绝不重建 textarea！）
  let rootEl: HTMLElement | null = null;
  let sidebarListEl: HTMLElement | null = null;
  let editorHeaderEl: HTMLElement | null = null;
  let editorMetaBarEl: HTMLElement | null = null;
  let editorWarningsEl: HTMLElement | null = null;
  let textareaEl: HTMLTextAreaElement | null = null;
  let editorActionsEl: HTMLElement | null = null;
  let previewHostEl: HTMLElement | null = null;
  let auxBodyEl: HTMLElement | null = null;
  let statusBannerEl: HTMLElement | null = null;

  const draftMgr = new DraftSessionManager(
    {
      syncDraft: (req) => ipc.agentRulesDraftSync(req),
      closeAck: (req) => ipc.agentRulesDraftCloseAck(req),
      clearDraft: (req) => ipc.agentRulesDraftClear(req),
    },
    {
      onStateChange: () => {
        updateEditorMetricsOnly();
      },
    },
  );

  const getSelectedTarget = (): AgentRuleTargetDto | null =>
    (rulesState?.targets ?? []).find((t) => t.target_id === selectedTargetId) ?? null;

  const getInstanceBadgeText = (target: AgentRuleTargetDto): string | null => {
    if (target.instance_display_index) return `#${target.instance_display_index}`;
    if (!target.instance_id) return null;
    const hit = instanceSummaries.find((s) => s.instance_id === target.instance_id);
    return hit ? `#${hit.display_index}` : null;
  };

  const renderInvisibleWarning = (hits: ReadonlyArray<InvisibleUnicodeHit>, total: number): HTMLElement => {
    const box = domEl('div', 'ar-uc-warn');
    box.setAttribute('role', 'alert');
    box.append(
      domEl(
        'div',
        'ar-uc-warn-title',
        `检测到 ${total} 处不可见或双向控制字符（Cc/Cf/Zl/Zp），写入前请仔细核对`,
      ),
    );
    const chips = domEl('div', 'ar-uc-chips');
    for (const h of hits.slice(0, 12)) {
      const ch = domEl('span', 'ar-uc-chip', `L${h.line}:${h.column} ${h.marker}`);
      setAttr(ch, 'data-i18n-skip', '1');
      chips.append(ch);
    }
    box.append(chips);
    return box;
  };

  /** 仅原地更新计数、软预算、不可见字符告警与草稿状态，绝不触碰 textarea DOM（防丢焦点与打断输入法）。 */
  const updateEditorMetricsOnly = () => {
    if (!editorMetaBarEl || !editorWarningsEl) return;
    const target = getSelectedTarget();
    const text = draftMgr.content;
    const bytes = utf8ByteLength(text);
    const chars = text.length;
    const lines = text ? text.split(/\r?\n/).length : 0;
    const softBudget = target?.soft_budget_bytes ?? 32768;
    const maxBytes = rulesState?.max_file_bytes ?? 524288;
    const pct = computeBudgetPct(bytes, softBudget);
    const overSoft = bytes > softBudget;
    const overHard = bytes > maxBytes;

    editorMetaBarEl.replaceChildren();
    const metrics = domEl('div', 'ar-metrics');
    metrics.append(
      domEl('span', `ar-metric ${overHard ? 'is-err' : overSoft ? 'is-warn' : ''}`, `${formatBytesReadable(bytes)} / ${formatBytesReadable(softBudget)}`),
      domEl('span', 'ar-metric', `${chars} 字符`),
      domEl('span', 'ar-metric', `${lines} 行`),
    );

    const barWrap = domEl('div', 'ar-budget-track');
    const barFill = domEl('div', `ar-budget-fill ${overHard ? 'is-err' : overSoft ? 'is-warn' : ''}`);
    barFill.style.width = `${pct}%`;
    barWrap.append(barFill);

    const syncTagText = draftMgr.imeComposing
      ? '输入法组字中（已锁定窗口防丢稿）'
      : draftMgr.syncState === 'syncing'
        ? '草稿保护同步中…'
        : draftMgr.syncState === 'error'
          ? `草稿同步异常：${draftMgr.lastError ?? '请勿关闭'}`
          : draftMgr.dirty
            ? `未保存草稿 · v${draftMgr.version}（已保护）`
            : '与磁盘基线一致';
    const syncTone =
      draftMgr.syncState === 'error'
        ? 'is-err'
        : draftMgr.imeComposing || draftMgr.dirty
          ? 'is-warn'
          : 'is-ok';

    editorMetaBarEl.append(
      metrics,
      barWrap,
      domEl('span', `ar-badge ${syncTone}`, syncTagText),
    );

    // 警告条（不可见字符 / IME 暂缓隐藏提示 / 超 512 KiB 拦截 / MDC 静态告警）
    editorWarningsEl.replaceChildren();
    if (imeBlockNotice) {
      const imeBox = domEl('div', 'ar-inline-banner is-warn', imeBlockNotice);
      editorWarningsEl.append(imeBox);
    }
    if (overHard) {
      editorWarningsEl.append(
        domEl('div', 'ar-inline-banner is-err', `正文超过单文件 512 KiB 硬上限（当前 ${formatBytesReadable(bytes)}），请精简后再预览写入`),
      );
    }
    const scan = scanInvisibleUnicode(text);
    if (scan.total > 0) {
      editorWarningsEl.append(renderInvisibleWarning(scan.hits, scan.total));
    }
    if (currentRead?.mdc_meta) {
      const mdc = currentRead.mdc_meta;
      const mdcCard = domEl('div', `ar-mdc-bar ${mdc.static_verdict === 'unverifiable' ? 'is-warn' : ''}`);
      const parts: string[] = [];
      if (mdc.description) parts.push(`说明: ${mdc.description}`);
      if (mdc.globs && mdc.globs.length > 0) parts.push(`作用范围: ${mdc.globs.join(', ')}`);
      if (typeof mdc.always_apply === 'boolean') parts.push(`alwaysApply: ${String(mdc.always_apply)}`);
      const summaryTxt = parts.length > 0 ? parts.join(' · ') : '已保留原始 YAML Frontmatter 字节';
      const head = domEl(
        'strong',
        undefined,
        mdc.static_verdict === 'unverifiable'
          ? 'MDC 元数据无法静态判断（已停止自动转换，仅允许只读预览或另存）'
          : 'MDC Frontmatter 元数据',
      );
      const body = domEl('span', 'ar-muted', summaryTxt);
      setAttr(body, 'data-i18n-skip', '1');
      mdcCard.append(head, body);
      if (mdc.notes && mdc.notes.length > 0) {
        mdcCard.append(domEl('span', 'ar-muted', mdc.notes.join('；')));
      }
      editorWarningsEl.append(mdcCard);
    }
  };

  const renderStatusBanner = () => {
    if (!statusBannerEl) return;
    statusBannerEl.replaceChildren();
    statusBannerEl.hidden = true;

    if (errorBox) {
      statusBannerEl.hidden = false;
      const box = domEl('div', 'ar-banner is-err');
      box.setAttribute('role', 'alert');
      box.append(
        domEl('strong', undefined, errorBox.liteBlocked ? 'Full 开箱版专属能力' : '读取规则状态失败'),
        domEl('span', undefined, errorBox.message),
      );
      if (!errorBox.liteBlocked) {
        box.append(domBtn('dash-mini-btn', '重试', () => void loadState()));
      }
      statusBannerEl.append(box);
      return;
    }

    // 未结事务恢复条
    const pendingTxs = rulesState?.pending_transactions ?? [];
    if (pendingTxs.length > 0) {
      statusBannerEl.hidden = false;
      for (const tx of pendingTxs) {
        const bar = domEl('div', 'ar-banner is-warn');
        bar.append(
          domEl('strong', undefined, '检测到未完成的多文件写入事务'),
          domEl('span', undefined, tx.summary || `已提交 ${tx.committed_count}/${tx.total_targets}，失败 ${tx.failed_count}`),
        );
        const acts = domEl('div', 'ar-row');
        acts.append(
          domBtn('dash-mini-btn', '安全回滚未外改项', async () => {
            try {
              const res = await ipc.agentRulesRecoverTransaction(tx.tx_id, 'rollback_safe');
              opts.showToast(res.message || `已安全回滚 ${res.restored_count} 项`);
              await loadState();
            } catch (err) {
              opts.showToast(`事务回滚失败：${formatIpcError(err)}`);
            }
          }),
          domBtn('dash-mini-btn', '忽略此事务', async () => {
            try {
              await ipc.agentRulesRecoverTransaction(tx.tx_id, 'dismiss');
              opts.showToast('已忽略未结事务记录');
              await loadState();
            } catch (err) {
              opts.showToast(`操作失败：${formatIpcError(err)}`);
            }
          }),
        );
        bar.append(acts);
        statusBannerEl.append(bar);
      }
    }

    // 外部修改冲突双保留横幅
    if (externalDrift?.drifted) {
      statusBannerEl.hidden = false;
      const cBar = domEl('div', 'ar-banner is-conflict');
      cBar.append(
        domEl('strong', undefined, '检测到磁盘文件已被外部修改（已废止旧写入计划并保留双方正文）'),
        domEl('span', undefined, '你的当前草稿未丢失，可先对比磁盘最新版本后再决定重新预览或放弃草稿。'),
      );
      const acts = domEl('div', 'ar-row');
      acts.append(
        domBtn('dash-mini-btn', '查看磁盘原文', () => {
          if (!previewHostEl || !externalDrift) return;
          const wrap = domEl('div', 'ar-conflict-compare');
          const mkPane = (title: string, txt: string) => {
            const p = domEl('div', 'ar-conflict-col');
            p.append(domEl('strong', 'ar-sec-sub', title));
            const pre = domEl('pre', 'ar-plain-pre');
            setAttr(pre, 'data-i18n-skip', '1');
            renderSafePlainText(pre, txt);
            p.append(pre);
            return p;
          };
          wrap.append(
            mkPane('磁盘最新正文', externalDrift.diskContent),
            mkPane('你的当前草稿', externalDrift.draftContent),
          );
          previewHostEl.replaceChildren(wrap);
        }),
        domBtn('dash-mini-btn', '采用磁盘版本并放弃草稿', async () => {
          if (!externalDrift) return;
          await draftMgr.discardDraft(externalDrift.diskContent, externalDrift.diskSha256);
          if (textareaEl) textareaEl.value = externalDrift.diskContent;
          externalDrift = null;
          renderStatusBanner();
          updateEditorMetricsOnly();
          opts.showToast('已加载磁盘最新版本');
        }),
      );
      cBar.append(acts);
      statusBannerEl.append(cBar);
    }
  };

  const renderSidebar = () => {
    if (!sidebarListEl) return;
    sidebarListEl.replaceChildren();

    const targets = (rulesState?.targets ?? []).filter((t) => {
      if (scopeFilter !== 'all' && t.scope !== scopeFilter) return false;
      if (searchQuery.trim()) {
        const q = searchQuery.trim().toLowerCase();
        const hay = `${t.label} ${t.agent_label} ${t.path}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    if (loading && !rulesState) {
      const sk = domEl('div', 'ar-side-empty');
      sk.append(domEl('span', 'ar-muted', '正在发现本机规则目标…'), domEl('div', 'diff-skeleton-line'), domEl('div', 'diff-skeleton-line'));
      sidebarListEl.append(sk);
      return;
    }

    if (targets.length === 0) {
      const emp = domEl('div', 'ar-side-empty');
      emp.append(
        domEl('span', 'ar-muted', '当前筛选下暂无规则目标'),
        domBtn('dash-mini-btn', '+ 注册自定义路径', () => { customPanelOpen = true; renderAuxOrModals(); }),
      );
      sidebarListEl.append(emp);
      return;
    }

    for (const target of targets) {
      const row = domEl('div', `ar-target-item${target.target_id === selectedTargetId ? ' is-active' : ''}`);
      row.dataset.targetId = target.target_id;

      const chk = document.createElement('input');
      chk.type = 'checkbox';
      chk.className = 'ar-target-chk';
      chk.checked = checkedTargetIds.has(target.target_id);
      chk.setAttribute('aria-label', `勾选目标 ${target.label}`);
      chk.addEventListener('click', (e) => e.stopPropagation());
      chk.addEventListener('change', () => {
        if (chk.checked) checkedTargetIds.add(target.target_id);
        else checkedTargetIds.delete(target.target_id);
        draftMgr.setActivePlanId(null);
        activePreview = null;
        renderEditorActions();
        renderPreviewPanel();
      });

      const body = domEl('button', 'ar-target-btn');
      body.type = 'button';
      body.addEventListener('click', () => void selectTarget(target.target_id));

      const top = domEl('div', 'ar-target-top');
      const nameEl = domEl('span', 'ar-target-name', target.label);
      setAttr(nameEl, 'data-i18n-skip', '1');
      top.append(nameEl);

      const instTag = getInstanceBadgeText(target);
      if (instTag) {
        top.append(domEl('span', 'ar-badge is-info ar-num', instTag));
      }

      const [stText, stTone] = LOAD_STATUS_META[target.load_status] ?? ['未实机验证', 'idle'];
      const meta = domEl('div', 'ar-target-meta');
      meta.append(
        domEl('span', `ar-badge is-${stTone}`, stText),
        domEl('span', 'ar-muted ar-num', formatBytesReadable(target.byte_len)),
      );
      if (target.is_custom) {
        const rmBtn = domBtn('ar-inline-rm', '移除', async (e) => {
          e.stopPropagation();
          try {
            await ipc.agentRulesRemoveCustomTarget(target.target_id);
            opts.showToast('已解除自定义目标登记（磁盘文件未删除）');
            await loadState();
          } catch (err) {
            opts.showToast(`移除目标失败：${formatIpcError(err)}`);
          }
        });
        meta.append(rmBtn);
      }

      const pathEl = domEl('div', 'ar-target-path', target.path);
      setAttr(pathEl, 'data-i18n-skip', '1');
      pathEl.title = target.path;

      body.append(top, meta, pathEl);
      row.append(chk, body);
      sidebarListEl.append(row);
    }
  };

  const renderEditorHeader = () => {
    if (!editorHeaderEl) return;
    editorHeaderEl.replaceChildren();
    const target = getSelectedTarget();
    if (!target) {
      editorHeaderEl.append(domEl('span', 'ar-muted', '请在左侧选择一个规则目标开始查看或编辑'));
      return;
    }

    const left = domEl('div', 'ar-ed-title-col');
    const titleRow = domEl('div', 'ar-row');
    const tName = domEl('strong', 'dash-section-title', target.label);
    setAttr(tName, 'data-i18n-skip', '1');
    const [stText, stTone] = LOAD_STATUS_META[currentRead?.load_status ?? target.load_status] ?? ['未实机验证', 'idle'];
    titleRow.append(
      tName,
      domEl('span', `ar-badge is-${stTone}`, stText),
      domEl('span', 'ar-badge is-idle', BLOCK_STATUS_LABEL[currentRead?.managed_block_status ?? target.managed_block_status] ?? '托管状态未知'),
    );
    const pathEl = domEl('div', 'ar-ed-path', target.path);
    setAttr(pathEl, 'data-i18n-skip', '1');
    pathEl.title = target.path;
    left.append(titleRow, pathEl);
    if (currentRead?.load_notes && currentRead.load_notes.length > 0) {
      left.append(domEl('div', 'ar-muted', currentRead.load_notes.join(' · ')));
    }

    const right = domEl('div', 'ar-ed-controls');
    const modeSel = document.createElement('select');
    modeSel.className = 'fp-in ar-mode-sel';
    modeSel.setAttribute('aria-label', '写入模式');
    for (const [k, lb] of [
      ['sync_managed', '托管区块同步（推荐）'],
      ['sync_mirror', '整文件镜像覆盖'],
      ['withdraw_managed', '撤回托管区块'],
    ] as const) {
      const o = document.createElement('option');
      o.value = k;
      o.textContent = lb;
      if (k === syncAction) o.selected = true;
      modeSel.append(o);
    }
    modeSel.addEventListener('change', () => {
      syncAction = modeSel.value as AgentRulePlanAction;
      draftMgr.setActivePlanId(null);
      activePreview = null;
      renderEditorActions();
      renderPreviewPanel();
    });

    const persistLabel = domEl('label', 'ar-persist-toggle');
    persistLabel.title = '默认仅内存防丢保护；勾选后才将未保存草稿原子写入本地 data 目录（不进入日志与发行包）';
    const persistChk = document.createElement('input');
    persistChk.type = 'checkbox';
    persistChk.checked = draftMgr.persistEnabled;
    persistChk.addEventListener('change', () => {
      draftMgr.setPersistEnabled(persistChk.checked);
      opts.showToast(
        persistChk.checked
          ? '已开启跨进程草稿恢复（仅本地受限存储）'
          : '已关闭跨进程草稿落盘，仅保留内存防丢保护',
      );
    });
    persistLabel.append(persistChk, domEl('span', undefined, '跨进程恢复草稿'));

    right.append(modeSel, persistLabel);
    editorHeaderEl.append(left, right);
  };

  const renderEditorActions = () => {
    if (!editorActionsEl) return;
    editorActionsEl.replaceChildren();
    const targetIds = checkedTargetIds.size > 0
      ? Array.from(checkedTargetIds)
      : selectedTargetId
        ? [selectedTargetId]
        : [];
    const mdcBlocked = currentRead?.mdc_meta?.static_verdict === 'unverifiable' && syncAction !== 'sync_mirror';
    const overHard = utf8ByteLength(draftMgr.content) > (rulesState?.max_file_bytes ?? 524288);

    const previewBtn = domBtn(
      'dash-mini-btn ar-btn-preview',
      `预览差异（${targetIds.length} 目标）`,
      () => void runPreviewPlan(targetIds),
      targetIds.length === 0 || overHard || mdcBlocked,
    );
    const commitBtn = domBtn(
      'fp-rb ar-btn-commit',
      '确认写入',
      () => void runCommitPlan(),
      !activePreview || !activePreview.can_commit || !draftMgr.activePlanId,
    );
    const reloadBtn = domBtn('dash-mini-btn', '重新读取磁盘', () => {
      if (selectedTargetId) void selectTarget(selectedTargetId, true);
    }, !selectedTargetId);
    const discardBtn = domBtn('dash-mini-btn', '放弃草稿', async () => {
      if (!currentRead) return;
      await draftMgr.discardDraft(currentRead.content, currentRead.sha256);
      if (textareaEl) textareaEl.value = currentRead.content;
      externalDrift = null;
      activePreview = null;
      renderStatusBanner();
      renderPreviewPanel();
      opts.showToast('已恢复为磁盘基线正文');
    }, !draftMgr.dirty);

    editorActionsEl.append(previewBtn, commitBtn, reloadBtn, discardBtn);
  };

  const renderPreviewPanel = () => {
    if (!previewHostEl) return;
    activeDiffHandle?.destroy();
    activeDiffHandle = null;
    previewHostEl.replaceChildren();

    // 批量提交结果（含 Partial Success）
    if (commitResult) {
      const box = domEl('section', `ar-result-box is-${commitResult.overall}`);
      box.append(
        domEl(
          'strong',
          'ar-sec-sub',
          commitResult.overall === 'ok'
            ? '写入完成'
            : commitResult.overall === 'partial'
              ? '部分目标写入成功（Partial Success）'
              : '写入未完成',
        ),
        domEl('div', 'ar-muted', commitResult.message),
      );
      const list = domEl('div', 'ar-res-list');
      for (const r of commitResult.results) {
        const row = domEl('div', `ar-res-row is-${r.status}`);
        const lbl = domEl('span', undefined, r.label);
        setAttr(lbl, 'data-i18n-skip', '1');
        row.append(
          lbl,
          domEl('span', 'ar-badge is-idle', r.status === 'committed' ? '已写入' : r.status === 'skipped' ? '已跳过' : r.status === 'conflict' ? '冲突未写' : '失败'),
        );
        if (r.error) row.append(domEl('span', 'ar-muted', r.error));
        list.append(row);
      }
      box.append(list);
      if (commitResult.recoverable) {
        const txId = commitResult.tx_id;
        box.append(
          domBtn('dash-mini-btn', '安全回滚本次未外改项', async () => {
            try {
              const rec = await ipc.agentRulesRecoverTransaction(txId, 'rollback_safe');
              opts.showToast(rec.message || `已安全回滚 ${rec.restored_count} 项`);
              commitResult = null;
              await loadState();
            } catch (err) {
              opts.showToast(`回滚失败：${formatIpcError(err)}`);
            }
          }),
        );
      }
      previewHostEl.append(box);
    }

    if (!activePreview) return;

    const head = domEl('div', 'ar-preview-head');
    head.append(
      domEl('strong', 'ar-sec-sub', `一次性写入预演（${activePreview.targets.length} 个物理目标）`),
      domEl(
        'span',
        `ar-badge ${activePreview.has_conflicts ? 'is-warn' : 'is-ok'}`,
        activePreview.has_conflicts ? '存在冲突，需先手动处理' : '校验通过，可确认写入',
      ),
    );
    previewHostEl.append(head);

    for (const w of activePreview.warnings) {
      previewHostEl.append(domEl('div', 'ar-inline-banner is-warn', w));
    }

    // 合并所有目标的 unified_diff 交给共享 createDiffView 渲染（复用 diff_view.ts + safe_text.ts）
    const combinedDiff = activePreview.targets
      .map((t) => t.unified_diff)
      .filter((d) => d.trim().length > 0)
      .join('\n');

    activeDiffHandle = createDiffView(combinedDiff, {
      defaultPath: getSelectedTarget()?.path ?? '规则改动预览',
      renderSafeText: renderSafePlainText,
      onMarkersDetected: (hit) => {
        if (hit) opts.showToast('差异预览中检测到不可见控制字符，已展开高亮标记');
      },
    });
    previewHostEl.append(activeDiffHandle.element);

    // 三方冲突与手动圈定修复区间
    const conflictTargets = activePreview.targets.filter((t) => t.conflict);
    if (conflictTargets.length > 0) {
      for (const ct of conflictTargets) {
        const cf = ct.conflict!;
        const cfBox = domEl('section', 'ar-conflict-box');
        cfBox.append(
          domEl('strong', 'ar-sec-sub', `托管区块冲突：${ct.label}`),
          domEl('div', 'ar-muted', cf.reason),
        );
        const cols = domEl('div', 'ar-conflict-compare');
        const addCol = (title: string, text: string) => {
          const c = domEl('div', 'ar-conflict-col');
          c.append(domEl('span', 'ar-muted', title));
          const pre = domEl('pre', 'ar-plain-pre');
          setAttr(pre, 'data-i18n-skip', '1');
          renderSafePlainText(pre, text);
          c.append(pre);
          cols.append(c);
        };
        if (cf.baseline_text) addCol('历史基线', cf.baseline_text);
        addCol('磁盘当前内容', cf.disk_text);
        addCol('草稿预期内容', cf.draft_text);
        cfBox.append(cols);

        if (cf.can_manual_repair) {
          const repRow = domEl('div', 'ar-row');
          const sInp = document.createElement('input');
          sInp.type = 'number';
          sInp.min = '0';
          sInp.className = 'fp-in ar-num-in';
          sInp.placeholder = '起始字节';
          sInp.value = repairStartText || String(cf.suggested_span?.start_byte ?? 0);
          sInp.addEventListener('input', () => { repairStartText = sInp.value; });

          const eInp = document.createElement('input');
          eInp.type = 'number';
          eInp.min = '0';
          eInp.className = 'fp-in ar-num-in';
          eInp.placeholder = '结束字节';
          eInp.value = repairEndText || String(cf.suggested_span?.end_byte ?? utf8ByteLength(cf.disk_text));
          eInp.addEventListener('input', () => { repairEndText = eInp.value; });

          const repBtn = domBtn('dash-mini-btn', '按手动圈定区间重新预览修复', async () => {
            const start = Math.max(0, Number.parseInt(sInp.value, 10) || 0);
            const end = Math.max(start, Number.parseInt(eInp.value, 10) || start);
            await runPreviewPlan([ct.target_id], 'repair_managed', { start_byte: start, end_byte: end });
          });
          repRow.append(sInp, eInp, repBtn);
          cfBox.append(repRow);
        }
        previewHostEl.append(cfBox);
      }
    }
  };

  const renderAuxPanel = () => {
    if (!auxBodyEl) return;
    auxBodyEl.replaceChildren();

    if (auxTab === 'presets') {
      const dirs: AgentRulePresetDirDto[] = rulesState?.preset_dirs ?? [];
      const presets: AgentRulePresetMetaDto[] = rulesState?.presets ?? [];

      const dirRow = domEl('div', 'ar-aux-toolbar');
      const dirInp = document.createElement('input');
      dirInp.type = 'text';
      dirInp.className = 'fp-in';
      dirInp.placeholder = '添加本地预设目录路径…';
      setAttr(dirInp, 'data-i18n-skip', '1');
      const addDirBtn = domBtn('dash-mini-btn', '添加目录', async () => {
        if (!dirInp.value.trim() || !isTauriRuntime()) return;
        try {
          await ipc.agentRulesPresetAction({ action: 'add_dir', dir_path: dirInp.value.trim() });
          dirInp.value = '';
          opts.showToast('已添加本地预设目录');
          await loadState();
        } catch (err) {
          opts.showToast(`添加预设目录失败：${formatIpcError(err)}`);
        }
      });
      const saveAsBtn = domBtn('dash-mini-btn', '草稿另存为预设', async () => {
        if (!isTauriRuntime() || !draftMgr.content.trim()) return;
        const name = `${getSelectedTarget()?.agent_id ?? 'rules'}-${new Date().toISOString().slice(0, 10)}.md`;
        try {
          await ipc.agentRulesPresetAction({ action: 'save_as', name, content: draftMgr.content });
          opts.showToast(`已另存预设「${name}」`);
          await loadState();
        } catch (err) {
          opts.showToast(`另存预设失败：${formatIpcError(err)}`);
        }
      });
      dirRow.append(dirInp, addDirBtn, saveAsBtn);
      auxBodyEl.append(dirRow);

      if (dirs.length > 0) {
        const dList = domEl('div', 'ar-dir-chips');
        for (const d of dirs) {
          const ch = domEl('span', 'ar-dir-chip');
          const lb = domEl('span', undefined, `${d.label} (${d.file_count})`);
          setAttr(lb, 'data-i18n-skip', '1');
          ch.append(lb);
          if (!d.builtin) {
            ch.append(
              domBtn('ar-inline-rm', '×', async () => {
                try {
                  await ipc.agentRulesPresetAction({ action: 'remove_dir', dir_id: d.dir_id });
                  await loadState();
                } catch (err) {
                  opts.showToast(`移除目录失败：${formatIpcError(err)}`);
                }
              }),
            );
          }
          dList.append(ch);
        }
        auxBodyEl.append(dList);
      }

      if (presets.length === 0) {
        auxBodyEl.append(domEl('div', 'ar-side-empty ar-muted', '暂无本地预设文件，可添加本机提示词目录或将当前草稿另存为预设'));
      } else {
        const list = domEl('div', 'ar-preset-list');
        for (const p of presets) {
          const row = domEl('div', 'ar-preset-row');
          const info = domEl('div', 'ar-preset-info');
          const nm = domEl('strong', 'ar-preset-name', p.name);
          setAttr(nm, 'data-i18n-skip', '1');
          info.append(nm, domEl('span', 'ar-muted ar-num', formatBytesReadable(p.byte_len)));
          const acts = domEl('div', 'ar-row');
          acts.append(
            domBtn('dash-mini-btn', '预览', async () => {
              try {
                const res = await ipc.agentRulesPresetAction({ action: 'read_page', preset_id: p.preset_id, page: 1, page_size: 4096 });
                presetPreviewText = {
                  preset: p,
                  content: res.page_content ?? '',
                  page: res.page ?? 1,
                  totalPages: res.total_pages ?? 1,
                };
                renderAuxPanel();
              } catch (err) {
                opts.showToast(`读取预设失败：${formatIpcError(err)}`);
              }
            }),
            domBtn('dash-mini-btn', '载入草稿', async () => {
              try {
                const res = await ipc.agentRulesPresetAction({ action: 'read_page', preset_id: p.preset_id, page: 1, page_size: 524288 });
                const content = res.page_content ?? '';
                if (textareaEl) textareaEl.value = content;
                draftMgr.onEdit(content);
                renderEditorActions();
                opts.showToast(`已将预设「${p.name}」载入草稿`);
              } catch (err) {
                opts.showToast(`载入预设失败：${formatIpcError(err)}`);
              }
            }),
            domBtn('dash-mini-btn', '删', async () => {
              try {
                await ipc.agentRulesPresetAction({ action: 'delete', preset_id: p.preset_id });
                opts.showToast('已删除本地预设');
                await loadState();
              } catch (err) {
                opts.showToast(`删除预设失败：${formatIpcError(err)}`);
              }
            }),
          );
          row.append(info, acts);
          list.append(row);
        }
        auxBodyEl.append(list);
      }

      if (presetPreviewText) {
        const pv = domEl('div', 'ar-preset-preview');
        pv.append(domEl('strong', 'ar-sec-sub', `预设预览 · ${presetPreviewText.preset.name} (${presetPreviewText.page}/${presetPreviewText.totalPages})`));
        const pre = domEl('pre', 'ar-plain-pre');
        setAttr(pre, 'data-i18n-skip', '1');
        renderSafePlainText(pre, presetPreviewText.content);
        pv.append(pre);
        auxBodyEl.append(pv);
      }
      return;
    }

    // 历史快照（最近 30 份）
    if (backups.length === 0) {
      auxBodyEl.append(domEl('div', 'ar-side-empty ar-muted', '当前目标暂无历史快照，首次写入后将自动保留最近 30 份'));
      return;
    }
    const bList = domEl('div', 'ar-preset-list');
    for (const bk of backups) {
      const row = domEl('div', 'ar-preset-row');
      const info = domEl('div', 'ar-preset-info');
      const ts = new Date(bk.created_at_ms).toLocaleString();
      info.append(
        domEl('strong', 'ar-preset-name ar-num', ts),
        domEl('span', 'ar-muted ar-num', `${bk.sha256.slice(0, 8)} · ${formatBytesReadable(bk.byte_len)}`),
      );
      if (bk.protected_by_tx) info.append(domEl('span', 'ar-badge is-warn', '事务保护'));
      const restoreBtn = domBtn('dash-mini-btn', '对比并预演还原', async () => {
        if (!selectedTargetId || !isTauriRuntime()) return;
        try {
          const plan = await ipc.agentRulesPreviewRestore(selectedTargetId, bk.backup_id);
          activePreview = plan;
          draftMgr.setActivePlanId(plan.plan_id);
          renderEditorActions();
          renderPreviewPanel();
          opts.showToast('已生成还原差异预览，核对后点「确认写入」执行还原');
        } catch (err) {
          opts.showToast(`生成还原预览失败：${formatIpcError(err)}`);
        }
      });
      row.append(info, restoreBtn);
      bList.append(row);
    }
    auxBodyEl.append(bList);
  };

  const renderAuxOrModals = () => {
    const toolHost = rootEl?.querySelector<HTMLElement>('.ar-side-tools-host');
    if (!toolHost) return;
    toolHost.replaceChildren();

    if (customPanelOpen) {
      const box = domEl('div', 'ar-tool-card');
      box.append(domEl('strong', 'ar-sec-sub', '注册自定义规则路径（.md / .txt / .mdc）'));
      const pInp = document.createElement('input');
      pInp.type = 'text';
      pInp.className = 'fp-in';
      pInp.placeholder = '输入完整文件路径（拒绝受保护目录与符号链接）';
      setAttr(pInp, 'data-i18n-skip', '1');
      const lInp = document.createElement('input');
      lInp.type = 'text';
      lInp.className = 'fp-in';
      lInp.placeholder = '显示名称（可选）';
      setAttr(lInp, 'data-i18n-skip', '1');
      const row = domEl('div', 'ar-row');
      row.append(
        domBtn('dash-mini-btn', '取消', () => { customPanelOpen = false; renderAuxOrModals(); }),
        domBtn('fp-rb', '注册目标', async () => {
          if (!pInp.value.trim() || !isTauriRuntime()) return;
          try {
            const added = await ipc.agentRulesRegisterCustomTarget({
              path: pInp.value.trim(),
              label: lInp.value.trim() || null,
            });
            customPanelOpen = false;
            opts.showToast(`已注册自定义目标「${added.label}」`);
            await loadState();
            await selectTarget(added.target_id, true);
          } catch (err) {
            opts.showToast(`注册失败：${formatIpcError(err)}`);
          }
        }),
      );
      box.append(pInp, lInp, row);
      toolHost.append(box);
    }

    if (scanPanelOpen) {
      const box = domEl('div', 'ar-tool-card');
      box.append(domEl('strong', 'ar-sec-sub', '有界工作区扫描（仅只读发现，不授写权）'));
      const rInp = document.createElement('input');
      rInp.type = 'text';
      rInp.className = 'fp-in';
      rInp.placeholder = '扫描根目录路径（跳过 node_modules/.git/target/dist）';
      setAttr(rInp, 'data-i18n-skip', '1');
      const depthSel = document.createElement('select');
      depthSel.className = 'fp-in';
      for (const d of [1, 2, 3, 4, 5]) {
        const o = document.createElement('option');
        o.value = String(d);
        o.textContent = `最大深度 ${d}`;
        if (d === 3) o.selected = true;
        depthSel.append(o);
      }
      const row = domEl('div', 'ar-row');
      row.append(
        domBtn('dash-mini-btn', '关闭', () => { scanPanelOpen = false; renderAuxOrModals(); }),
        scanningId
          ? domBtn('dash-mini-btn', '取消扫描', async () => {
              if (!scanningId) return;
              try { await ipc.agentRulesCancelScan(scanningId); } catch {}
              scanningId = null;
              renderAuxOrModals();
            })
          : domBtn('fp-rb', '开始扫描', async () => {
              if (!rInp.value.trim() || !isTauriRuntime()) return;
              const sid = `scan-${Date.now()}`;
              scanningId = sid;
              scanHits = [];
              scanMetaText = '正在有界扫描（上限 200 项 / 5 秒）…';
              renderAuxOrModals();
              try {
                const res = await ipc.agentRulesScanWorkspace([rInp.value.trim()], sid, Number(depthSel.value) || 3);
                scanHits = res.hits;
                scanMetaText = `找到 ${res.hits.length} 项（${res.elapsed_ms} ms${res.truncated ? ' · 已达上限' : ''}${res.cancelled ? ' · 已取消' : ''}${res.timed_out ? ' · 已超时' : ''}）`;
              } catch (err) {
                scanMetaText = `扫描失败：${formatIpcError(err)}`;
              } finally {
                scanningId = null;
                renderAuxOrModals();
              }
            }),
      );
      box.append(rInp, depthSel, row);
      if (scanMetaText) box.append(domEl('div', 'ar-muted ar-num', scanMetaText));
      if (scanHits.length > 0) {
        const ul = domEl('div', 'ar-scan-hits');
        for (const h of scanHits.slice(0, 30)) {
          const hr = domEl('div', 'ar-scan-hit');
          const hp = domEl('span', 'ar-target-path', h.path);
          setAttr(hp, 'data-i18n-skip', '1');
          hr.append(
            hp,
            h.already_registered
              ? domEl('span', 'ar-badge is-ok', '已登记')
              : domBtn('dash-mini-btn', '登记为目标', async () => {
                  try {
                    await ipc.agentRulesRegisterCustomTarget({ path: h.path });
                    opts.showToast('已登记扫描命中的规则文件');
                    await loadState();
                  } catch (err) {
                    opts.showToast(`登记失败：${formatIpcError(err)}`);
                  }
                }),
          );
          ul.append(hr);
        }
        box.append(ul);
      }
      toolHost.append(box);
    }
  };

  const runPreviewPlan = async (
    targetIds: string[],
    overrideAction?: AgentRulePlanAction,
    repairSpan?: { start_byte: number; end_byte: number } | null,
  ) => {
    if (!isTauriRuntime()) return opts.showToast('预览写入计划需在桌面端运行');
    try {
      commitResult = null;
      const plan = await ipc.agentRulesPreviewPlan({
        action: overrideAction ?? syncAction,
        target_ids: targetIds,
        draft_content: draftMgr.content,
        repair_span: repairSpan ?? null,
      });
      activePreview = plan;
      draftMgr.setActivePlanId(plan.plan_id);
      renderEditorActions();
      renderPreviewPanel();
    } catch (err) {
      opts.showToast(`生成写入预演失败：${formatIpcError(err)}`);
    }
  };

  const runCommitPlan = async () => {
    const planId = draftMgr.activePlanId;
    if (!planId || !isTauriRuntime()) return;
    try {
      // 严守契约：仅提交一次性 plan_id，绝不夹带可变正文
      const res = await ipc.agentRulesCommitPlan(planId);
      commitResult = res;
      activePreview = null;
      const primaryRes = res.results.find((r) => r.target_id === selectedTargetId);
      if (res.overall === 'ok') {
        await draftMgr.markApplied(primaryRes?.new_sha256 ?? null, draftMgr.content);
        opts.showToast(res.message || '规则已安全写入并完成校验');
      } else {
        draftMgr.setActivePlanId(null);
        opts.showToast(res.message || '部分目标写入失败，请查看明细');
      }
      await loadState(true);
      if (selectedTargetId) await loadBackups(selectedTargetId);
      renderEditorActions();
      renderPreviewPanel();
    } catch (err) {
      opts.showToast(`提交写入失败：${formatIpcError(err)}`);
    }
  };

  const loadBackups = async (targetId: string) => {
    if (!isTauriRuntime()) return;
    try {
      backups = await ipc.agentRulesListBackups(targetId);
      if (auxTab === 'backups') renderAuxPanel();
    } catch {
      backups = [];
    }
  };

  const selectTarget = async (targetId: string, forceReload = false) => {
    if (!forceReload && selectedTargetId === targetId && currentRead) return;
    selectedTargetId = targetId;
    checkedTargetIds = new Set([targetId]);
    activePreview = null;
    commitResult = null;
    externalDrift = null;
    renderSidebar();
    renderEditorHeader();
    renderPreviewPanel();

    if (!isTauriRuntime()) return;
    try {
      const read = await ipc.agentRulesReadTarget(targetId);
      if (disposed || selectedTargetId !== targetId) return;
      currentRead = read;
      // 仅当不是正在恢复该目标的脏草稿时重置草稿基线
      if (!draftMgr.dirty || draftMgr.targetKey !== targetId || forceReload) {
        draftMgr.openTarget(targetId, read.content, read.sha256);
        if (textareaEl) textareaEl.value = read.content;
      }
      renderEditorHeader();
      updateEditorMetricsOnly();
      renderEditorActions();
      void loadBackups(targetId);
    } catch (err) {
      opts.showToast(`读取目标规则失败：${formatIpcError(err)}`);
    }
  };

  const loadState = async (preserveEditor = false) => {
    if (disposed) return;
    if (!isTauriRuntime()) {
      renderSidebar();
      renderEditorHeader();
      updateEditorMetricsOnly();
      renderEditorActions();
      renderAuxPanel();
      return;
    }
    if (!preserveEditor) loading = true;
    errorBox = null;
    renderStatusBanner();
    renderSidebar();
    try {
      const [st, instRes] = await Promise.all([
        ipc.agentRulesGetState(),
        HAS_FEAT_MULTI_INSTANCE ? ipc.multiInstanceListSummary().catch(() => []) : Promise.resolve([]),
      ]);
      if (disposed) return;
      rulesState = st;
      instanceSummaries = instRes;
      draftMgr.persistEnabled = st.draft_persist_enabled;

      // 首次加载时恢复后端保存的活跃草稿（如 20 秒隐藏恢复或跨进程重启恢复）
      if (!preserveEditor && st.draft && st.draft.dirty) {
        draftMgr.restoreFromBackendDraft(
          st.draft.session_id,
          st.draft.target_key,
          st.draft.version,
          st.draft.content,
          st.draft.dirty,
          st.draft.persist_enabled,
          st.draft.base_sha256 ?? null,
        );
        selectedTargetId = st.draft.target_key;
        checkedTargetIds = new Set([st.draft.target_key]);
        if (textareaEl) textareaEl.value = st.draft.content;
      } else if (!selectedTargetId && st.targets.length > 0) {
        selectedTargetId = st.targets[0].target_id;
        checkedTargetIds = new Set([selectedTargetId]);
      }

      renderStatusBanner();
      renderSidebar();
      renderAuxPanel();
      if (!preserveEditor && selectedTargetId) {
        await selectTarget(selectedTargetId, !draftMgr.dirty);
      } else {
        renderEditorHeader();
        updateEditorMetricsOnly();
        renderEditorActions();
      }
    } catch (err) {
      if (disposed) return;
      if (isFeatureUnavailableError(err)) {
        errorBox = { message: err.message, detail: null, liteBlocked: true };
      } else {
        const parts = extractErrorParts(err);
        errorBox = { message: parts.message, detail: parts.detail };
      }
      renderStatusBanner();
    } finally {
      loading = false;
      renderSidebar();
    }
  };

  const applyNavHint = async (hint: DashboardRulesNavHintDto): Promise<void> => {
    if (!rulesState) await loadState();
    const targets = rulesState?.targets ?? [];
    const target =
      (hint.resolved_target_id ? targets.find((t) => t.target_id === hint.resolved_target_id) : null) ??
      (hint.target_id ? targets.find((t) => t.target_id === hint.target_id) : null) ??
      (hint.instance_id ? targets.find((t) => t.instance_id === hint.instance_id) : null);
    if (target) {
      if (target.scope === 'instance') scopeFilter = 'all';
      await selectTarget(target.target_id, false);
      opts.showToast(`已定位至规则目标「${target.label}」（仅导航，未修改文件）`);
    } else if (hint.instance_id) {
      opts.showToast('未找到该多开实例对应的规则文件，可在左侧手动选择或注册路径');
    }
  };

  const mountShell = () => {
    host.replaceChildren();
    rootEl = domEl('div', 'ar-shell');
    statusBannerEl = domEl('div', 'ar-status-banners');
    statusBannerEl.hidden = true;

    const layout = domEl('div', 'ar-layout');

    // 左栏：目标侧栏
    const sidebar = domEl('aside', 'ar-sidebar');
    const sideHead = domEl('div', 'ar-side-head');
    sideHead.append(domEl('span', 'dash-section-title', '规则目标'));
    const sideBtns = domEl('div', 'ar-row');
    sideBtns.append(
      domBtn('dash-mini-btn', '+ 路径', () => { customPanelOpen = !customPanelOpen; renderAuxOrModals(); }),
      domBtn('dash-mini-btn', '扫描', () => { scanPanelOpen = !scanPanelOpen; renderAuxOrModals(); }),
    );
    sideHead.append(sideBtns);

    const searchInp = document.createElement('input');
    searchInp.type = 'search';
    searchInp.className = 'dash-search-input ar-side-search';
    searchInp.placeholder = '筛选 Agent、作用域或路径…';
    searchInp.addEventListener('input', () => { searchQuery = searchInp.value; renderSidebar(); });

    const scopeBar = domEl('div', 'ar-scope-pills');
    for (const sc of ['all', 'global', 'workspace', 'instance', 'custom'] as const) {
      const b = domBtn(`ar-scope-btn${sc === scopeFilter ? ' is-active' : ''}`, SCOPE_LABELS[sc], () => {
        scopeFilter = sc;
        scopeBar.querySelectorAll('.ar-scope-btn').forEach((n) => n.classList.remove('is-active'));
        b.classList.add('is-active');
        renderSidebar();
      });
      scopeBar.append(b);
    }

    const sideToolsHost = domEl('div', 'ar-side-tools-host');
    sidebarListEl = domEl('div', 'ar-target-list');
    sidebar.append(sideHead, searchInp, scopeBar, sideToolsHost, sidebarListEl);

    // 右栏：主编辑 + Diff + 预设/历史
    const mainCol = domEl('div', 'ar-main');
    const editorCard = domEl('section', 'dash-panel-card ar-editor-card');
    editorHeaderEl = domEl('div', 'ar-ed-header');
    editorMetaBarEl = domEl('div', 'ar-ed-metabar');
    editorWarningsEl = domEl('div', 'ar-ed-warnings');

    textareaEl = document.createElement('textarea');
    textareaEl.id = 'agentRulesEditor';
    textareaEl.className = 'ar-editor-ta';
    textareaEl.spellcheck = false;
    textareaEl.placeholder = '在此编辑纯文本规则或提示词正文（正文绝不触发界面翻译，自动监测不可见字符与字节预算）…';
    // 严守 Pitfall #19：用户规则正文绝不参与 i18n DOM 翻译
    setAttr(textareaEl, 'data-i18n-skip', '1');
    textareaEl.addEventListener('compositionstart', () => {
      draftMgr.setImeComposing(true);
    });
    textareaEl.addEventListener('compositionend', () => {
      draftMgr.setImeComposing(false);
      imeBlockNotice = null;
      if (textareaEl) {
        draftMgr.onEdit(textareaEl.value);
        renderEditorActions();
      }
    });
    textareaEl.addEventListener('input', () => {
      if (!textareaEl) return;
      draftMgr.onEdit(textareaEl.value);
      activePreview = null;
      renderEditorActions();
      renderPreviewPanel();
    });

    editorActionsEl = domEl('div', 'ar-ed-actions');
    editorCard.append(editorHeaderEl, editorMetaBarEl, editorWarningsEl, textareaEl, editorActionsEl);

    previewHostEl = domEl('div', 'ar-preview-host');

    const auxCard = domEl('section', 'dash-panel-card ar-aux-card');
    const auxTabs = domEl('div', 'ar-aux-tabs');
    const btnPresets = domBtn('dash-mini-btn is-active', '本地预设库', () => {
      auxTab = 'presets';
      btnPresets.classList.add('is-active');
      btnBackups.classList.remove('is-active');
      renderAuxPanel();
      if (auxBodyEl) animateSection(auxBodyEl, true, 165);
    });
    const btnBackups = domBtn('dash-mini-btn', '历史快照（30）', () => {
      auxTab = 'backups';
      btnBackups.classList.add('is-active');
      btnPresets.classList.remove('is-active');
      if (selectedTargetId) void loadBackups(selectedTargetId);
      renderAuxPanel();
      if (auxBodyEl) animateSection(auxBodyEl, false, 165);
    });
    auxTabs.append(btnPresets, btnBackups);
    auxBodyEl = domEl('div', 'ar-aux-body');
    auxCard.append(auxTabs, auxBodyEl);

    mainCol.append(editorCard, previewHostEl, auxCard);
    layout.append(sidebar, mainCol);
    rootEl.append(statusBannerEl, layout);
    host.append(rootEl);
  };

  mountShell();

  return {
    setViewActive: (active: boolean) => {
      if (active && !initialized) {
        initialized = true;
        void loadState(false);
      }
    },
    consumeNavHint: async () => {
      if (!isTauriRuntime()) return;
      try {
        const hint = await ipc.consumeDashboardRulesNav();
        if (hint) await applyNavHint(hint);
      } catch (err) {
        opts.showToast(`读取定向导航失败：${formatIpcError(err)}`);
      }
    },
    applyNavHint,
    handleCloseCheck: async (payload: DashboardCloseCheckPayload) => {
      const outcome = await draftMgr.handleCloseCheck(payload.close_req_id);
      if (!outcome.allowed && outcome.reason === 'ime_composing') {
        imeBlockNotice = '检测到正在使用输入法组字，已暂缓隐藏窗口以防丢稿，请完成输入后再关闭。';
        updateEditorMetricsOnly();
      } else if (!outcome.allowed) {
        imeBlockNotice = '最新草稿尚未同步确认，已保持窗口开启防止丢稿，请稍后重试。';
        updateEditorMetricsOnly();
      }
    },
    onWindowReopen: async () => {
      if (!selectedTargetId || !isTauriRuntime()) return;
      try {
        const fresh = await ipc.agentRulesReadTarget(selectedTargetId);
        if (disposed) return;
        currentRead = fresh;
        const drift = draftMgr.checkExternalDrift(fresh.sha256, fresh.content);
        if (drift.planInvalidated) {
          activePreview = null;
          renderPreviewPanel();
        }
        if (drift.drifted) {
          externalDrift = drift;
          renderStatusBanner();
          opts.showToast('磁盘规则已被外部修改，已保留双方正文并废止旧计划');
        } else if (!draftMgr.dirty && textareaEl && textareaEl.value !== fresh.content) {
          textareaEl.value = fresh.content;
        }
        renderEditorHeader();
        updateEditorMetricsOnly();
        renderEditorActions();
      } catch {}
    },
    dispose: () => {
      disposed = true;
      draftMgr.dispose();
      activeDiffHandle?.destroy();
      activeDiffHandle = null;
      host.replaceChildren();
    },
  };
}
