import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import { initWindowLocale, syncConfigLocale } from '../shared/i18n/index.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';
import type { AppearanceUpdatedPayload, ApprovalKind, ApprovalRequestPayload, RiskLevel } from '../shared/ipc.ts';
import { createDiffView, type DiffViewHandle } from '../shared/diff_view.ts';

export const MAX_COMMAND_UTF8_BYTES = 4096;
export const UNICODE_TABLE_VERSION = '16.0.0';

export type ForbiddenUnicodeCategory = 'Cc' | 'Cf' | 'Zl' | 'Zp';

export interface ForbiddenUnicodeHit {
  index: number;
  codePoint: number;
  category: ForbiddenUnicodeCategory;
}

const FORBIDDEN_UNICODE_RANGES: ReadonlyArray<readonly [number, number, ForbiddenUnicodeCategory]> = [
  [0x0000, 0x001f, 'Cc'],
  [0x007f, 0x009f, 'Cc'],
  [0x00ad, 0x00ad, 'Cf'],
  [0x0600, 0x0605, 'Cf'],
  [0x061c, 0x061c, 'Cf'],
  [0x06dd, 0x06dd, 'Cf'],
  [0x070f, 0x070f, 'Cf'],
  [0x0890, 0x0891, 'Cf'],
  [0x08e2, 0x08e2, 'Cf'],
  [0x180e, 0x180e, 'Cf'],
  [0x200b, 0x200f, 'Cf'],
  [0x2028, 0x2028, 'Zl'],
  [0x2029, 0x2029, 'Zp'],
  [0x202a, 0x202e, 'Cf'],
  [0x2060, 0x2064, 'Cf'],
  [0x2066, 0x206f, 'Cf'],
  [0xfeff, 0xfeff, 'Cf'],
  [0xfff9, 0xfffb, 'Cf'],
  [0x110bd, 0x110bd, 'Cf'],
  [0x110cd, 0x110cd, 'Cf'],
  [0x13430, 0x1343f, 'Cf'],
  [0x1bca0, 0x1bca3, 'Cf'],
  [0x1d173, 0x1d17a, 'Cf'],
  [0xe0001, 0xe0001, 'Cf'],
  [0xe0020, 0xe007f, 'Cf'],
];

const BIDI_SHORT_NAMES: Readonly<Record<number, string>> = {
  0x00ad: 'SHY',
  0x061c: 'ALM',
  0x200b: 'ZWSP',
  0x200c: 'ZWNJ',
  0x200d: 'ZWJ',
  0x200e: 'LRM',
  0x200f: 'RLM',
  0x2028: 'LS',
  0x2029: 'PS',
  0x202a: 'LRE',
  0x202b: 'RLE',
  0x202c: 'PDF',
  0x202d: 'LRO',
  0x202e: 'RLO',
  0x2060: 'WJ',
  0x2066: 'LRI',
  0x2067: 'RLI',
  0x2068: 'FSI',
  0x2069: 'PDI',
  0xfeff: 'BOM',
};

const utf8Encoder = new TextEncoder();

export function utf8ByteLength(input: string): number {
  return utf8Encoder.encode(input).length;
}

export function classifyForbiddenUnicode(cp: number): ForbiddenUnicodeCategory | null {
  let lo = 0;
  let hi = FORBIDDEN_UNICODE_RANGES.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const [start, end, cat] = FORBIDDEN_UNICODE_RANGES[mid];
    if (cp < start) hi = mid - 1;
    else if (cp > end) lo = mid + 1;
    else return cat;
  }
  return null;
}

export function findForbiddenUnicode(
  input: string,
  allowTabAndNewlines = false,
): ForbiddenUnicodeHit | null {
  for (let i = 0; i < input.length; ) {
    const cp = input.codePointAt(i);
    if (cp === undefined) break;
    const step = cp > 0xffff ? 2 : 1;
    if (!(allowTabAndNewlines && (cp === 0x09 || cp === 0x0a || cp === 0x0d))) {
      const cat = classifyForbiddenUnicode(cp);
      if (cat) return { index: i, codePoint: cp, category: cat };
    }
    i += step;
  }
  return null;
}

export function formatCodePointMarker(cp: number): string {
  const hex = cp.toString(16).toUpperCase().padStart(4, '0');
  const tag = BIDI_SHORT_NAMES[cp];
  return tag ? `[U+${hex} ${tag}]` : `[U+${hex}]`;
}

export function validateCommandInput(
  command: string,
): { ok: true; utf8Bytes: number } | { ok: false; utf8Bytes: number; reason: string } {
  const utf8Bytes = utf8ByteLength(command);
  const hit = findForbiddenUnicode(command, false);
  if (hit) {
    const hex = hit.codePoint.toString(16).toUpperCase().padStart(4, '0');
    return {
      ok: false,
      utf8Bytes,
      reason: `命令包含禁止的不可见或控制字符 U+${hex}（${hit.category}），提交后将被直接拒绝`,
    };
  }
  if (utf8Bytes > MAX_COMMAND_UTF8_BYTES) {
    return {
      ok: false,
      utf8Bytes,
      reason: `命令超出 ${MAX_COMMAND_UTF8_BYTES} 字节上限（当前 ${utf8Bytes} 字节），提交后将被直接拒绝`,
    };
  }
  return { ok: true, utf8Bytes };
}

export interface PreviewSegment {
  kind: 'text' | 'marker';
  value: string;
}

export function renderSafePreviewSegments(
  input: string,
  allowTabAndNewlines = true,
): { segments: PreviewSegment[]; hasMarkers: boolean } {
  const segments: PreviewSegment[] = [];
  let buf = '';
  let hasMarkers = false;
  for (let i = 0; i < input.length; ) {
    const cp = input.codePointAt(i);
    if (cp === undefined) break;
    const step = cp > 0xffff ? 2 : 1;
    const ch = input.slice(i, i + step);
    const isExempt = allowTabAndNewlines && (cp === 0x09 || cp === 0x0a || cp === 0x0d);
    if (!isExempt && classifyForbiddenUnicode(cp)) {
      if (buf) {
        segments.push({ kind: 'text', value: buf });
        buf = '';
      }
      segments.push({ kind: 'marker', value: formatCodePointMarker(cp) });
      hasMarkers = true;
    } else {
      buf += ch;
    }
    i += step;
  }
  if (buf) segments.push({ kind: 'text', value: buf });
  return { segments, hasMarkers };
}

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
  if (draft !== original && (findForbiddenUnicode(draft, false) !== null || utf8ByteLength(draft) > MAX_COMMAND_UTF8_BYTES)) {
    return draft;
  }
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
  return risk === 'Red' ? '触及高危安全红线，需要你仔细确认' : '需要操作审批确认后才会执行';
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
  let activeDiffView: DiffViewHandle | null = null;
  const submitGuard = createApproveSubmitGuard();
  const unlisteners: Array<() => void> = [];
  const disposeGlisse = initGlisseGlass(document);

  const setActionButtonsDisabled = (disabled: boolean, busyBtn?: HTMLButtonElement | null) => {
    for (const b of [btnDeny, btnAllow, btnTrust, btnSimilar, btnFullAuto, btnClose]) {
      if (!b) continue;
      const busy = disabled && b === busyBtn;
      b.disabled = disabled;
      b.classList.toggle('is-busy', busy);
      b.toggleAttribute('aria-busy', busy);
    }
  };

  const syncTheme = () => {
    void ipc.getAppState().then((s) => {
      applyAppearanceToDocument(s.config.appearance, s.theme, document);
      syncConfigLocale(s.config.ui_locale);
    }).catch(() => {});
  };

  const resetFormState = () => {
    activeDiffView?.destroy();
    activeDiffView = null;
    if (techDetails) techDetails.open = false;
    if (bodyEl) bodyEl.scrollTop = 0;
    diffEl.scrollTop = 0;
    if (cmdEdit) cmdEdit.scrollTop = 0;
  };

  const makeNoticeBanner = (): HTMLDivElement => {
    const el = document.createElement('div');
    el.hidden = true;
    el.style.padding = '6px 9px';
    el.style.borderRadius = 'var(--lg-r-inner, 10px)';
    el.style.background = 'var(--kb)';
    el.style.color = 'var(--k)';
    el.style.border = '1px solid var(--kl)';
    el.style.fontSize = '12px';
    el.style.lineHeight = '1.45';
    return el;
  };

  const cmdWarnEl = makeNoticeBanner();
  if (editWrap) editWrap.appendChild(cmdWarnEl);
  const previewWarnEl = makeNoticeBanner();
  if (diffEl.parentElement) diffEl.parentElement.insertBefore(previewWarnEl, diffEl);

  const appendMarkedText = (target: HTMLElement, text: string, allowTabAndNewlines: boolean): boolean => {
    const { segments, hasMarkers } = renderSafePreviewSegments(text, allowTabAndNewlines);
    for (const seg of segments) {
      if (seg.kind === 'text') {
        target.appendChild(document.createTextNode(seg.value));
      } else {
        const badgeEl = document.createElement('span');
        badgeEl.textContent = seg.value;
        badgeEl.style.background = 'var(--kb)';
        badgeEl.style.color = 'var(--k)';
        badgeEl.style.border = '1px solid var(--kl)';
        badgeEl.style.borderRadius = '4px';
        badgeEl.style.padding = '0 4px';
        badgeEl.style.margin = '0 1px';
        badgeEl.style.fontSize = '12px';
        badgeEl.style.fontWeight = '700';
        target.appendChild(badgeEl);
      }
    }
    return hasMarkers;
  };

  const syncEdit = () => {
    if (!cur || !btnAllow) return;
    const draft = cmdEdit?.value ?? '';
    const edited = resolveCommandEdit(cur.editable_command, draft);
    const hasCmd = Boolean(cur.editable_command);
    const cmdCheck = hasCmd ? validateCommandInput(draft) : { ok: true as const, utf8Bytes: 0 };
    if (!cmdCheck.ok) {
      cmdWarnEl.hidden = false;
      cmdWarnEl.textContent = cmdCheck.reason;
    } else {
      cmdWarnEl.hidden = true;
      cmdWarnEl.textContent = '';
    }
    btnAllow.textContent = !cmdCheck.ok
      ? '命令校验未通过（点击将拒批）'
      : edited
        ? '按修改后仅本次允许'
        : '仅本次允许';
    if (hint) {
      hint.textContent = !cmdCheck.ok
        ? '含禁止字符或超出 4096 字节上限'
        : edited
          ? '已修改命令（仅本次有效）'
          : '可微调命令后单次放行';
    }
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

  const submit = (ok: boolean, grantChoice: ApproveGrantChoice = 'none', triggerBtn?: HTMLButtonElement | null) => {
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
    resetFormState();
    setActionButtonsDisabled(true, triggerBtn ?? (ok ? btnAllow : btnDeny));
    void ipc.resolveApproval(
      req.id,
      sub.approved,
      sub.remember,
      sub.editedCommand,
      sub.trustWs,
      sub.similarPrefix,
      sub.grantMode,
    )
      .then((resolved) => {
        if (sub.approved && !resolved) {
          cmdWarnEl.hidden = false;
          cmdWarnEl.textContent = '审批未通过，当前请求已被拒绝。';
        }
      })
      .catch((err) => {
        const msg = typeof err === 'string' ? err : err instanceof Error ? err.message : '';
        if (msg.includes('已拒绝') || msg.includes('拒绝')) {
          cmdWarnEl.hidden = false;
          cmdWarnEl.textContent = msg;
          return;
        }
        if (!cur) cur = req;
        cmdWarnEl.hidden = false;
        cmdWarnEl.textContent = msg ? `审批提交失败：${msg}` : '审批提交失败，请重试';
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
    title.textContent = '操作审批确认';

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
    const isCmd = isCommandApproval(req);
    if (meta && rChip) {
      meta.hidden = !hasCmd;
      rChip.textContent = hasCmd ? vm.riskReason : '';
      rChip.title = hasCmd ? vm.riskReason : '';
    }
    detail.hidden = hasCmd || (!req.detail && !rawCmd);
    detail.toggleAttribute('data-cmd', isCmd && !hasCmd);
    detail.replaceChildren();
    let sawPreviewMarkers = false;
    if (!hasCmd) {
      sawPreviewMarkers = appendMarkedText(detail, rawCmd || req.detail || '', true);
    }
    if (editWrap && cmdEdit) {
      editWrap.hidden = !hasCmd;
      editWrap.toggleAttribute('data-cmd', hasCmd && isCmd);
      cmdEdit.value = req.editable_command ?? '';
    }
    syncEdit();

    const diffRaw = req.diff_preview ?? req.verified_facts?.raw_diff ?? null;
    diffEl.replaceChildren();
    diffEl.hidden = !diffRaw;
    if (diffRaw) {
      activeDiffView = createDiffView(diffRaw, {
        defaultPath: vm.filesPreview[0] || '改动对比',
        renderSafeText: (target, text) => appendMarkedText(target, text, true),
        onMarkersDetected: (hit) => {
          if (hit) sawPreviewMarkers = true;
        },
      });
      diffEl.appendChild(activeDiffView.element);
    }
    if (sawPreviewMarkers) {
      previewWarnEl.hidden = false;
      previewWarnEl.textContent = '检测到不可见控制或双向格式字符，已以高亮标记显示，请仔细核对后再决定。';
      if (techDetails) techDetails.open = true;
    } else {
      previewWarnEl.hidden = true;
      previewWarnEl.textContent = '';
    }
  };

  cmdEdit?.addEventListener('input', syncEdit);
  btnAllow?.addEventListener('click', () => submit(true, 'none', btnAllow));
  btnTrust?.addEventListener('click', () => submit(true, 'trust_workspace', btnTrust));
  btnSimilar?.addEventListener('click', () => submit(true, 'allow_similar', btnSimilar));
  btnFullAuto?.addEventListener('click', () => submit(true, 'full_auto', btnFullAuto));
  btnDeny?.addEventListener('click', () => submit(false, 'none', btnDeny));
  btnClose?.addEventListener('click', () => submit(false, 'none', btnClose));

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
  listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    applyAppearanceToDocument(p.appearance, p.theme, document);
  }).then((u) => unlisteners.push(u)).catch(() => {});
  listenEvent<ApprovalRequestPayload>(TAURI_EVENTS.APPROVAL_REQUEST, render)
    .then((u) => unlisteners.push(u))
    .catch(() => {});
  void ipc.getPendingApproval().then((r) => { if (r) render(r); }).catch(() => {});

  addEventListener('beforeunload', () => {
    removeEventListener('keydown', onKeydown);
    activeDiffView?.destroy();
    activeDiffView = null;
    disposeGlisse();
    for (const u of unlisteners) {
      try { u(); } catch {}
    }
  });
}

if (typeof document !== 'undefined') {
  const start = () => {
    void initWindowLocale();
    installBrandGuard();
    initApproveUi();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
}
