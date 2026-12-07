import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import type { AppearanceUpdatedPayload, ApprovalRequestPayload, RiskLevel } from '../shared/ipc.ts';
import { parseUnifiedDiffLines } from '../shared/diff.ts';

export function shouldAllowSessionCheckbox(riskLevel: RiskLevel, allowSessionGrant: boolean): boolean {
  return riskLevel !== 'Red' && allowSessionGrant;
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
}): 'allow' | 'deny' | null {
  if (e.isComposing || e.repeat) return null;
  if (e.key === 'Escape') return 'deny';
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
  const aiReasonEl = $('ai-reason-text'), factAction = $('fact-action'), factRisk = $('fact-risk');
  const factFilesWrap = $('fact-files-wrap'), factFilesList = $('fact-files-list'), factFilesMore = $('fact-files-more');
  const techDetails = $<HTMLDetailsElement>('tech-details'), moreOptions = $<HTMLDetailsElement>('more-options');
  const meta = $('req-meta'), rChip = $('req-reason'), hint = $('req-hint'), detail = $('req-detail'), diffEl = $('req-diff');
  const editWrap = $('cmd-edit-wrap'), cmdEdit = $<HTMLTextAreaElement>('cmd-edit');
  const grantWrap = $('session-grant-wrap'), chkGrant = $<HTMLInputElement>('chk-session-grant');
  const btnAllow = $<HTMLButtonElement>('btn-allow'), btnTrust = $<HTMLButtonElement>('btn-trust');
  if (!badge || !title || !aiReasonEl || !factAction || !factRisk || !detail || !diffEl || !grantWrap || !chkGrant) return;

  let cur: ApprovalRequestPayload | null = null;
  const syncTheme = () => { void ipc.getAppState().then((s) => { document.documentElement.dataset.theme = s.theme === 'light' ? 'light' : 'dark'; }).catch(() => {}); };

  const resetFormState = () => {
    chkGrant.checked = false;
    if (techDetails) techDetails.open = false;
    if (moreOptions) moreOptions.open = false;
  };

  const syncEdit = () => {
    if (!cur || !btnAllow) return;
    const edited = resolveCommandEdit(cur.editable_command, cmdEdit?.value ?? '');
    btnAllow.textContent = edited ? '按修改后同意这一次' : '同意这一次';
    if (hint) hint.textContent = edited ? '已修改命令（仅本次有效）' : '可微调命令后单次放行';
    const can = !edited && shouldAllowSessionCheckbox(cur.risk_level, cur.allow_session_grant);
    grantWrap.hidden = !can;
    chkGrant.disabled = !can;
    if (!can) chkGrant.checked = false;
    if (btnTrust) btnTrust.hidden = !can;
    if (moreOptions) moreOptions.hidden = !can;
  };

  const submit = (ok: boolean, trust = false) => {
    if (!cur) { if (!ok) void ipc.hideApproveWindow().catch(() => {}); return; }
    const req = cur;
    const edited = ok ? resolveCommandEdit(req.editable_command, cmdEdit?.value ?? '') : null;
    const can = !edited && shouldAllowSessionCheckbox(req.risk_level, req.allow_session_grant);
    const trustWs = ok && trust && can;
    const remember = ok && can && (chkGrant.checked || trustWs);
    cur = null;
    resetFormState();
    void ipc.resolveApproval(req.id, ok, remember, edited, trustWs).catch(() => {
      cur = req;
    });
  };

  const render = (req: ApprovalRequestPayload) => {
    if (cur?.id === req.id) return;
    syncTheme();
    resetFormState();
    cur = req;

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
    if (meta && rChip) { meta.hidden = !hasCmd; rChip.textContent = hasCmd ? vm.riskReason : ''; }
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
  btnAllow?.addEventListener('click', () => submit(true));
  btnTrust?.addEventListener('click', () => submit(true, true));
  $('btn-deny')?.addEventListener('click', () => submit(false));
  $('btn-close')?.addEventListener('click', () => submit(false));
  addEventListener('keydown', (e) => {
    if (!cur) return;
    const act = resolveApproveKeyAction(e);
    if (act === 'deny') { e.preventDefault(); submit(false); }
    else if (act === 'allow') { e.preventDefault(); submit(true); }
  });
  syncTheme();
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    document.documentElement.dataset.theme = p.theme === 'light' ? 'light' : 'dark';
  });
  void listenEvent<ApprovalRequestPayload>(TAURI_EVENTS.APPROVAL_REQUEST, render);
  void ipc.getPendingApproval().then((r) => { if (r) render(r); }).catch(() => {});
}

if (typeof document !== 'undefined') {
  const start = () => {
    installBrandGuard();
    initApproveUi();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
}