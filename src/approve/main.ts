import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';
import type { AppearanceUpdatedPayload, ApprovalKind, ApprovalRequestPayload, RiskLevel } from '../shared/ipc.ts';
import { parseUnifiedDiffLines } from '../shared/diff.ts';

export function shouldAllowSessionCheckbox(riskLevel: RiskLevel, allowSessionGrant: boolean): boolean {
  return riskLevel !== 'Red' && allowSessionGrant;
}

export function isHardRedlineApproval(req: Pick<ApprovalRequestPayload, 'kind' | 'risk_level'>): boolean {
  if (req.risk_level === 'Red') return true;
  const k: ApprovalKind = req.kind;
  if (k === 'OAuthPairing' || k === 'WindowScreenshot' || k === 'ScriptWrite') return true;
  if (typeof k === 'object' && k !== null && 'PhoneSensitive' in k) return true;
  if (typeof k === 'object' && k !== null && 'Command' in k && k.Command === 'Red') return true;
  return false;
}

export function isAbsoluteRedlineApproval(
  req: Pick<ApprovalRequestPayload, 'kind' | 'risk_level' | 'verified_facts'>,
): boolean {
  const k: ApprovalKind = req.kind;
  if (k === 'OAuthPairing' || k === 'WindowScreenshot') return true;
  if (typeof k === 'object' && k !== null && 'PhoneSensitive' in k) return true;
  if (typeof k === 'object' && k !== null && 'Command' in k) {
    return k.Command === 'Red' || req.risk_level === 'Red';
  }
  return req.risk_level === 'Red' || req.verified_facts?.risk_level === 'Red';
}

export function isCommandApproval(req: Pick<ApprovalRequestPayload, 'kind' | 'editable_command' | 'verified_facts'>): boolean {
  const k = req.kind;
  if (typeof k === 'object' && k !== null && 'Command' in k) return true;
  if (typeof k === 'string' && k === 'Command') return true;
  return Boolean(req.editable_command || req.verified_facts?.raw_command);
}

export type ApprovalActionMode = 'none' | 'trust_workspace' | 'allow_similar';

export interface ApprovalActionButtonsModel {
  mode: ApprovalActionMode;
  showTrustWorkspace: boolean;
  showSimilarCommand: boolean;
  showFullAuto: boolean;
  similarPrefix: string | null;
  similarLabel: string;
}

export function resolveApprovalActionButtons(
  req: ApprovalRequestPayload,
  editedCommand: string | null,
): ApprovalActionButtonsModel {
  const showFullAuto = !editedCommand && !isAbsoluteRedlineApproval(req);
  const none: ApprovalActionButtonsModel = {
    mode: 'none',
    showTrustWorkspace: false,
    showSimilarCommand: false,
    showFullAuto,
    similarPrefix: null,
    similarLabel: '',
  };
  if (editedCommand || isHardRedlineApproval(req) || !req.allow_session_grant) {
    return none;
  }
  if (isCommandApproval(req)) {
    const prefix = typeof req.allow_similar_prefix === 'string' ? req.allow_similar_prefix.trim() : '';
    if (!prefix) {
      // Commands without a validated safe 2-word prefix NEVER fall back to whole-workspace trust.
      return none;
    }
    return {
      mode: 'allow_similar',
      showTrustWorkspace: false,
      showSimilarCommand: true,
      showFullAuto,
      similarPrefix: prefix,
      similarLabel: `允许同类命令（${prefix}）`,
    };
  }
  return {
    mode: 'trust_workspace',
    showTrustWorkspace: true,
    showSimilarCommand: false,
    showFullAuto,
    similarPrefix: null,
    similarLabel: '',
  };
}

export type ApproveGrantChoice = 'none' | 'trust_workspace' | 'allow_similar' | 'full_auto';

export interface ApproveSubmissionPayload {
  id: string;
  approved: boolean;
  remember: boolean;
  editedCommand: string | null;
  trustWs: boolean;
  similarPrefix: string | null;
  grantMode: 'deny' | 'trust_workspace' | 'allow_similar' | 'full_auto' | 'allow_edited' | 'allow_once';
}

export function resolveApproveSubmission(
  req: ApprovalRequestPayload,
  approved: boolean,
  grantChoice: ApproveGrantChoice = 'none',
  rawDraft = '',
): ApproveSubmissionPayload {
  const editedCommand = approved ? resolveCommandEdit(req.editable_command, rawDraft) : null;
  const btns = resolveApprovalActionButtons(req, editedCommand);
  const fullAuto = approved && grantChoice === 'full_auto' && btns.showFullAuto;
  const trustWs = approved && grantChoice === 'trust_workspace' && btns.showTrustWorkspace;
  const similarPrefix =
    approved && grantChoice === 'allow_similar' && btns.showSimilarCommand ? btns.similarPrefix : null;
  // Only workspace-wide trust sets remember=true; allow_similar must remain strictly prefix-scoped.
  const remember = Boolean(trustWs);
  const grantMode = !approved
    ? 'deny'
    : fullAuto
      ? 'full_auto'
      : trustWs
        ? 'trust_workspace'
        : similarPrefix
          ? 'allow_similar'
          : editedCommand
            ? 'allow_edited'
            : 'allow_once';
  return {
    id: req.id,
    approved,
    remember,
    editedCommand,
    trustWs,
    similarPrefix,
    grantMode,
  };
}

export interface ApproveSubmitGuard {
  isSubmitting: () => boolean;
  tryBegin: () => boolean;
  end: () => void;
  shouldHideWhenEmpty: () => boolean;
}

export function createApproveSubmitGuard(): ApproveSubmitGuard {
  let busy = false;
  return {
    isSubmitting: () => busy,
    tryBegin: () => {
      if (busy) return false;
      busy = true;
      return true;
    },
    end: () => {
      busy = false;
    },
    shouldHideWhenEmpty: () => !busy,
  };
}

export function resolveCommandEdit(original: string | null | undefined, draft: string): string | null {
  if (!original) return null;
  const t = draft.trim();
  return t && t !== original.trim() ? t : null;
}

export function resolveApproveKeyAction(e: {
  key: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  isComposing?: boolean;
  repeat?: boolean;
  inEditable?: boolean;
  targetTag?: string;
}): 'allow' | 'deny' | null {
  if (e.isComposing || e.repeat) return null;
  if (e.key === 'Escape') {
    const tag = (e.targetTag || '').toUpperCase();
    if (e.inEditable || tag === 'TEXTAREA' || tag === 'INPUT') return null;
    return 'deny';
  }
  if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key === 'Enter') return 'allow';
  return null;
}

export function formatAiReason(raw?: string | null): string {
  const cleaned = typeof raw === 'string' ? raw.trim() : '';
  return cleaned || 'AI 没有说明理由，请看下面的事实再决定';
}

const RISK_ZH: Record<RiskLevel, string> = { Green: '低风险', Yellow: '需要确认', Red: '高危红线' };
const REASONS: readonly [RegExp, string][] = [
  [/standard|execution/i, '会在你的电脑上运行命令'],
  [/disk|boot/i, '可能格式化磁盘或修改系统启动区'],
  [/recursive|remove-item|rm -rf/i, '会强制批量删除文件'],
  [/registry/i, '会修改系统注册表'],
  [/defender|policy/i, '会修改系统安全防护策略'],
  [/power/i, '会关机或重启电脑'],
  [/remote script/i, '会从网上下载脚本并直接运行'],
  [/encoded|obfusc/i, '命令经过编码隐藏，看不清实际动作'],
  [/sensitive|credential|outside/i, '涉及敏感目录或安全边界'],
];

const reasonZh = (detail: string, risk: RiskLevel) => {
  const raw = detail.match(/\((.+)\)\s*$/)?.[1]?.trim() ?? '';
  for (const [re, zh] of REASONS) if (re.test(raw)) return zh;
  if (raw && /[\u4e00-\u9fff]/.test(raw)) return raw;
  return risk === 'Red' ? '触及高危安全红线，需要你仔细确认' : '需要你点头确认后才会执行';
};

export interface FactsViewModel {
  actionLabel: string;
  riskLevel: RiskLevel;
  riskBadge: string;
  riskReason: string;
  filesPreview: string[];
  extraFilesText: string;
}

export function formatFactsViewModel(req: ApprovalRequestPayload): FactsViewModel {
  const vf = req.verified_facts;
  const riskLevel = vf?.risk_level ?? req.risk_level;
  const actionLabel = vf?.action_label?.trim() || req.title.replace(/\s*\[(Red|Yellow|Green)\]\s*$/i, '').trim() || '执行受控操作';
  const riskReason = vf?.risk_reason?.trim() || reasonZh(req.detail, riskLevel);
  const rawFiles = Array.isArray(vf?.files_preview) ? vf.files_preview.filter((f) => Boolean(f && f.trim())) : [];
  const filesPreview = rawFiles.slice(0, 5);
  const totalFiles = Math.max(filesPreview.length, vf?.total_files ?? rawFiles.length);
  const remaining = totalFiles - filesPreview.length;
  const extraFilesText = remaining > 0 ? `等 ${remaining} 个（共 ${totalFiles} 个）` : '';
  return {
    actionLabel,
    riskLevel,
    riskBadge: RISK_ZH[riskLevel] ?? riskLevel,
    riskReason,
    filesPreview,
    extraFilesText,
  };
}

function initApproveUi(): void {
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;
  const shell = $('approve-shell'), badge = $('risk-badge'), title = $('req-title');
  const bodyEl = $('approve-body') ?? document.querySelector<HTMLElement>('.bd');
  const aiReasonEl = $('ai-reason-text'), factAction = $('fact-action'), factRisk = $('fact-risk');
  const factFilesWrap = $('fact-files-wrap'), factFilesList = $('fact-files-list'), factFilesMore = $('fact-files-more');
  const techDetails = $<HTMLDetailsElement>('tech-details');
  const meta = $('req-meta'), rChip = $('req-reason'), hint = $('req-hint'), detail = $('req-detail'), diffEl = $('req-diff');
  const editWrap = $('cmd-edit-wrap'), cmdEdit = $<HTMLTextAreaElement>('cmd-edit');
  const btnDeny = $<HTMLButtonElement>('btn-deny');
  const btnAllow = $<HTMLButtonElement>('btn-allow');
  const btnTrust = $<HTMLButtonElement>('btn-trust');
  const btnSimilar = $<HTMLButtonElement>('btn-similar');
  const btnFullAuto = $<HTMLButtonElement>('btn-full-auto');
  const btnClose = $<HTMLButtonElement>('btn-close');
  if (!badge || !title || !aiReasonEl || !factAction || !factRisk || !detail || !diffEl) return;

  let cur: ApprovalRequestPayload | null = null;
  const submitGuard = createApproveSubmitGuard();
  const unlisteners: Array<() => void> = [];
  const disposeGlisse = initGlisseGlass(document);

  const setActionButtonsDisabled = (disabled: boolean) => {
    for (const b of [btnDeny, btnAllow, btnTrust, btnSimilar, btnFullAuto, btnClose]) {
      if (b) b.disabled = disabled;
    }
  };

  const syncTheme = () => {
    void ipc.getAppState().then((s) => {
      applyAppearanceToDocument(s.config.appearance, s.theme, document);
    }).catch(() => {});
  };

  const resetFormState = () => {
    if (techDetails) techDetails.open = false;
    if (bodyEl) bodyEl.scrollTop = 0;
    diffEl.scrollTop = 0;
    if (cmdEdit) cmdEdit.scrollTop = 0;
  };

  const syncEdit = () => {
    if (!cur || !btnAllow) return;
    const edited = resolveCommandEdit(cur.editable_command, cmdEdit?.value ?? '');
    btnAllow.textContent = edited ? '按修改后同意这一次' : '同意这一次';
    if (hint) hint.textContent = edited ? '已修改命令（仅本次有效）' : '可微调命令后单次放行';
    const btns = resolveApprovalActionButtons(cur, edited);
    if (btnTrust) {
      btnTrust.hidden = !btns.showTrustWorkspace;
      btnTrust.title = btns.showTrustWorkspace ? '记住此文件夹内的普通文件写删与安全操作' : '';
    }
    if (btnSimilar) {
      btnSimilar.hidden = !btns.showSimilarCommand;
      btnSimilar.textContent = btns.similarLabel || '允许同类命令';
      btnSimilar.title = btns.similarPrefix ? `允许同类安全命令（${btns.similarPrefix}）` : '';
    }
    if (btnFullAuto) {
      btnFullAuto.hidden = !btns.showFullAuto;
      btnFullAuto.title = btns.showFullAuto ? '本文件夹常规文件、脚本与开发命令自动放行，高危红线仍会弹窗' : '';
    }
  };

  const submit = (ok: boolean, grantChoice: ApproveGrantChoice = 'none') => {
    if (submitGuard.isSubmitting()) return;
    if (!cur) {
      if (!ok && submitGuard.shouldHideWhenEmpty()) {
        if (!submitGuard.tryBegin()) return;
        void ipc.hideApproveWindow().catch(() => {}).finally(() => {
          submitGuard.end();
        });
      }
      return;
    }
    if (!submitGuard.tryBegin()) return;
    const req = cur;
    const sub = resolveApproveSubmission(req, ok, grantChoice, cmdEdit?.value ?? '');

    cur = null;
    setActionButtonsDisabled(true);
    resetFormState();
    void ipc.resolveApproval(
      req.id,
      sub.approved,
      sub.remember,
      sub.editedCommand,
      sub.trustWs,
      sub.similarPrefix,
      sub.grantMode,
    )
      .catch(() => {
        if (!cur) cur = req;
      })
      .finally(() => {
        submitGuard.end();
        setActionButtonsDisabled(false);
        if (cur) syncEdit();
      });
  };

  const render = (req: ApprovalRequestPayload) => {
    if (cur?.id === req.id) return;
    syncTheme();
    resetFormState();
    cur = req;
    setActionButtonsDisabled(false);

    const vm = formatFactsViewModel(req);
    if (shell) shell.dataset.risk = vm.riskLevel;
    badge.textContent = vm.riskBadge;
    badge.dataset.risk = vm.riskLevel;
    badge.className = `badge risk-${vm.riskLevel.toLowerCase()}`;
    title.textContent = '需要你点头确认';

    aiReasonEl.textContent = formatAiReason(req.ai_reason);
    factAction.textContent = vm.actionLabel;
    factRisk.textContent = `${vm.riskBadge} · ${vm.riskReason}`;

    if (factFilesWrap && factFilesList && factFilesMore) {
      factFilesList.replaceChildren();
      factFilesWrap.hidden = vm.filesPreview.length === 0;
      for (const f of vm.filesPreview) {
        const li = document.createElement('li');
        li.textContent = f;
        factFilesList.appendChild(li);
      }
      factFilesMore.hidden = !vm.extraFilesText;
      factFilesMore.textContent = vm.extraFilesText;
    }

    const rawCmd = req.editable_command ?? req.verified_facts?.raw_command ?? null;
    const hasCmd = Boolean(req.editable_command);
    if (meta && rChip) {
      meta.hidden = !hasCmd;
      rChip.textContent = hasCmd ? vm.riskReason : '';
      rChip.title = hasCmd ? vm.riskReason : '';
    }
    detail.hidden = hasCmd || (!req.detail && !rawCmd);
    detail.textContent = hasCmd ? '' : (rawCmd || req.detail);
    if (editWrap && cmdEdit) { editWrap.hidden = !hasCmd; cmdEdit.value = req.editable_command ?? ''; }
    syncEdit();

    const diffRaw = req.diff_preview ?? req.verified_facts?.raw_diff ?? null;
    diffEl.replaceChildren();
    diffEl.hidden = !diffRaw;
    if (diffRaw) {
      for (const l of parseUnifiedDiffLines(diffRaw)) {
        const d = document.createElement('div');
        d.className = `diff-line diff-${l.kind}`;
        d.textContent = l.text;
        diffEl.appendChild(d);
      }
    }
  };

  cmdEdit?.addEventListener('input', syncEdit);
  btnAllow?.addEventListener('click', () => submit(true, 'none'));
  btnTrust?.addEventListener('click', () => submit(true, 'trust_workspace'));
  btnSimilar?.addEventListener('click', () => submit(true, 'allow_similar'));
  btnFullAuto?.addEventListener('click', () => submit(true, 'full_auto'));
  btnDeny?.addEventListener('click', () => submit(false));
  btnClose?.addEventListener('click', () => submit(false));

  const onKeydown = (e: KeyboardEvent) => {
    if (!cur) return;
    const active = document.activeElement;
    const target = e.target as HTMLElement | null;
    const inCmdEdit = active === cmdEdit || target === cmdEdit;
    if (e.key === 'Escape' && inCmdEdit) {
      e.preventDefault();
      cmdEdit?.blur();
      return;
    }
    const act = resolveApproveKeyAction({
      key: e.key,
      ctrlKey: e.ctrlKey,
      metaKey: e.metaKey,
      altKey: e.altKey,
      shiftKey: e.shiftKey,
      isComposing: e.isComposing,
      repeat: e.repeat,
      inEditable: inCmdEdit || target?.tagName === 'TEXTAREA' || target?.tagName === 'INPUT',
      targetTag: target?.tagName,
    });
    if (act === 'deny') { e.preventDefault(); submit(false); }
    else if (act === 'allow') { e.preventDefault(); submit(true, 'none'); }
  };
  addEventListener('keydown', onKeydown);

  syncTheme();
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    applyAppearanceToDocument(p.appearance, p.theme, document);
  }).then((u) => unlisteners.push(u)).catch(() => {});
  void listenEvent<ApprovalRequestPayload>(TAURI_EVENTS.APPROVAL_REQUEST, render)
    .then((u) => unlisteners.push(u))
    .catch(() => {});
  void ipc.getPendingApproval().then((r) => { if (r) render(r); }).catch(() => {});

  addEventListener('beforeunload', () => {
    removeEventListener('keydown', onKeydown);
    disposeGlisse();
    for (const u of unlisteners) {
      try { u(); } catch {}
    }
  });
}

if (typeof document !== 'undefined') {
  const start = () => {
    installBrandGuard();
    initApproveUi();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
}
